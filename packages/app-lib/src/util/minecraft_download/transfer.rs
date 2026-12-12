//! Verified, identity-encoded transfers. Workers own independent file handles and never
//! call the user's FnMut; this future is the only progress/journal coordinator.
use super::{journal::{self, Journal, Range}, transport::{RequestContext, ResponseLease, Transport}, types::{ContentKind, Failure, FailureKind, Integrity, Route}};
use crate::util::{content_hash::{hash_file, temporary_file}, fetch::{DownloadedFile, FetchProgressFn, FetchSemaphore, sha1_file_async}};
use futures::{stream::FuturesUnordered, StreamExt};
use reqwest::{header::{self, HeaderMap, HeaderValue}, StatusCode};
use std::{future::Future, path::Path, sync::atomic::{AtomicU64, Ordering}, time::Duration};
use tokio::{fs::{self, OpenOptions}, io::{AsyncSeekExt, AsyncWriteExt}, sync::{mpsc, Semaphore}};

const RANGE_MIN: u64 = 4 * 1024 * 1024;
const JSON_LIMIT: u64 = 32 * 1024 * 1024;
const COMMIT_BYTES: u64 = 1024 * 1024;
const IDLE: Duration = Duration::from_secs(30);
static VALIDATORS: Semaphore = Semaphore::const_new(2);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AttemptMode {
	Resumable,
	Recovery,
}

impl AttemptMode {
	fn uses_ranges(self, integrity: &Integrity) -> bool {
		self == Self::Resumable && integrity.resumable() && integrity.size.is_some_and(|size| size >= RANGE_MIN)
	}

	fn fresh_pool(self) -> bool { self == Self::Recovery }
}

pub struct Receipt {
	pub file: DownloadedFile,
	pub authority: String,
	pub elapsed: Duration,
	pub network_bytes: u64,
	pub resumed_bytes: u64,
}
fn protocol(message: impl Into<String>) -> Failure { Failure::new(FailureKind::Protocol, message) }
fn range_unsupported(message: impl Into<String>) -> Failure { Failure::new(FailureKind::RangeUnsupported, message) }
fn invalid(message: impl Into<String>) -> Failure { Failure::new(FailureKind::Integrity, message) }
fn network(error: impl std::fmt::Display) -> Failure { Failure::new(FailureKind::Network, error.to_string()) }

/// The timeout and elapsed capture are INSIDE download_step: its pre/post-pause
/// checkpoints, disk writes, callbacks and journal syncs are not network time.
async fn network_step<F: Future>(future: F) -> Result<(F::Output, Duration), Failure> {
	crate::install::control::network_step(IDLE, future).await.map_err(Failure::cancelled)?
		.ok_or_else(|| network("download idle for 30 active seconds"))
}
async fn checkpoint() -> Result<(), Failure> {
	crate::install::control::download_step(async {}).await.map_err(Failure::cancelled)
}
fn identity_headers() -> HeaderMap {
	let mut headers = HeaderMap::new();
	headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
	headers
}
fn range_headers(start: u64, end: u64, validator: Option<&HeaderValue>) -> HeaderMap {
	let mut headers = identity_headers();
	headers.insert(header::RANGE, HeaderValue::from_str(&format!("bytes={start}-{}", end - 1)).expect("numeric range"));
	if let Some(validator) = validator { headers.insert(header::IF_RANGE, validator.clone()); }
	headers
}
fn identity(headers: &HeaderMap) -> bool {
	headers.get_all(header::CONTENT_ENCODING).iter().all(|value| value.to_str().is_ok_and(|value| value.eq_ignore_ascii_case("identity")))
}
fn strong_etag(headers: &HeaderMap) -> Option<HeaderValue> {
	let value = headers.get(header::ETAG)?;
	let text = value.to_str().ok()?;
	// RFC 9110 entity-tag, not Last-Modified or a weak tag.
	(text.len() >= 2 && text.starts_with('"') && text.ends_with('"')
		&& text.as_bytes()[1..text.len() - 1].iter().all(|b| *b == 0x21 || (0x23..=0x7e).contains(b) || *b >= 0x80))
		.then(|| value.clone())
}

/// HTTP uses an inclusive end; all internal ranges are half-open.
fn content_range(value: &str) -> Option<(u64, u64, u64)> {
	let value = value.strip_prefix("bytes ")?;
	let (span, total) = value.split_once('/')?;
	let (start, last) = span.split_once('-')?;
	fn decimal(value: &str) -> Option<u64> {
		if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
		value.parse().ok()
	}
	let (start, last, total) = (decimal(start)?, decimal(last)?, decimal(total)?);
	let end = last.checked_add(1)?;
	(start < end && end <= total).then_some((start, end, total))
}
fn validate_range(status: StatusCode, headers: &HeaderMap, start: u64, end: u64, size: u64) -> Result<(), Failure> {
	if status != StatusCode::PARTIAL_CONTENT || !identity(headers) { return Err(range_unsupported("range ignored or encoded; discard generation")); }
	if headers.get_all(header::ETAG).iter().count() > 1 || headers.get_all(header::CONTENT_LENGTH).iter().count() > 1 {
		return Err(range_unsupported("ambiguous range validator or length"));
	}
	let mut values = headers.get_all(header::CONTENT_RANGE).iter();
	let value = values.next().and_then(|v| v.to_str().ok()).and_then(content_range);
	if values.next().is_some() || value != Some((start, end, size)) { return Err(range_unsupported("Content-Range does not match requested half-open interval")); }
	if let Some(length) = headers.get(header::CONTENT_LENGTH) {
		if length.to_str().ok().and_then(|s| s.parse::<u64>().ok()) != Some(end - start) {
			return Err(range_unsupported("range Content-Length mismatch"));
		}
	}
	Ok(())
}

#[derive(Default)]
struct Coverage(Vec<(u64, u64)>);
impl Coverage {
	fn add(&mut self, start: u64, end: u64) -> u64 {
		if end <= start { return self.total(); }
		self.0.push((start, end));
		self.0.sort_unstable();
		let mut merged: Vec<(u64, u64)> = Vec::with_capacity(self.0.len());
		for &(start, end) in &self.0 {
			if let Some(last) = merged.last_mut().filter(|last| last.1 >= start) { last.1 = last.1.max(end); }
			else { merged.push((start, end)); }
		}
		self.0 = merged;
		self.total()
	}
	fn total(&self) -> u64 { self.0.iter().map(|(start, end)| end - start).sum() }
}

#[derive(Default)]
struct Meter {
	window: Duration,
	bytes: u64,
	active: Duration,
	bad_windows: u8,
}
impl Meter {
	fn observe(&mut self, bytes: u64, wait: Duration, size: Option<u64>, covered: u64, alternative: Option<f64>) -> bool {
		self.window += wait;
		self.active += wait;
		self.bytes = self.bytes.saturating_add(bytes);
		if self.window < Duration::from_secs(5) { return false; }
		let rate = self.bytes as f64 / self.window.as_secs_f64();
		let worthwhile = match (size, alternative.filter(|rate| rate.is_finite() && *rate > 0.0)) {
			(Some(size), Some(other)) if size >= RANGE_MIN && covered < size && other > rate => {
				// Switching starts over: charge the alternative for already downloaded bytes.
				(size - covered) as f64 / rate.max(1.0) > (size as f64 / other) * 1.15
			}
			_ => false,
		};
		self.bad_windows = if worthwhile { self.bad_windows.saturating_add(1) } else { 0 };
		self.window = Duration::ZERO;
		self.bytes = 0;
		self.active >= Duration::from_secs(10) && self.bad_windows >= 2
	}
}

struct Coordinator<'p, 'f, 'r> {
	progress: Option<&'p mut FetchProgressFn<'f>>,
	coverage: Coverage,
	network: u64,
	elapsed: Duration,
	last_report: Duration,
	authority: String,
	range_elapsed: [Duration; 4],
	meter: Meter,
	size: Option<u64>,
	alternative: Option<&'r AtomicU64>,
}
impl Coordinator<'_, '_, '_> {
	async fn covered(&mut self, start: u64, end: u64) -> Result<(), Failure> {
		let before = self.coverage.total();
		let covered = self.coverage.add(start, end);
		if covered != before {
			if let Some(callback) = self.progress.as_mut() {
				callback(covered, self.size.unwrap_or(0)).await.map_err(Failure::local)?;
			}
		}
		Ok(())
	}
	fn range_observed(&mut self, index: usize, bytes: u64, elapsed: Duration) -> Result<(), Failure> {
		let before = self.range_elapsed.iter().copied().max().unwrap_or_default();
		self.range_elapsed[index] += elapsed;
		let after = self.range_elapsed.iter().copied().max().unwrap_or_default();
		// Parallel waits overlap. Taking their maximum is conservative even when
		// a global cap serializes workers, and cannot turn five seconds into ten.
		self.observed(bytes, after - before)
	}
	fn observed(&mut self, bytes: u64, elapsed: Duration) -> Result<(), Failure> {
		self.network = self.network.saturating_add(bytes);
		self.elapsed += elapsed;
		if self.elapsed.saturating_sub(self.last_report) >= Duration::from_secs(15) {
			tracing::info!(host = self.authority, network_bytes = self.network, covered_bytes = self.coverage.total(),
				total_bytes = self.size, kib_per_second = (self.network as f64 / 1024.0 / self.elapsed.as_secs_f64()) as u64,
				"Minecraft transfer progress (active network time)");
			self.last_report = self.elapsed;
		}
		let alternative = self.alternative.map(|rate| rate.load(Ordering::Acquire)).filter(|rate| *rate != 0).map(|rate| rate as f64);
		let covered = self.coverage.total().saturating_add(bytes);
		if self.meter.observe(bytes, elapsed, self.size, covered, alternative) {
			return Err(Failure::new(FailureKind::Slow, "two active windows predict a profitable alternative source"));
		}
		Ok(())
	}
}

enum Event {
	Network(usize, u64, Duration),
	Covered(u64, u64),
	Commit(usize, u64, String),
}
async fn emit(sender: &mpsc::Sender<Event>, event: Event) -> Result<(), Failure> {
	sender.send(event).await.map_err(|_| Failure::new(FailureKind::Cancelled, "transfer coordinator dropped"))
}

pub async fn download(
	transport: &Transport, route: &Route, integrity: &Integrity, global: &FetchSemaphore,
	staging: &Path, progress: Option<&mut FetchProgressFn<'_>>, alternative_rate: Option<&AtomicU64>, mode: AttemptMode,
	context: &RequestContext<'_>,
) -> Result<Receipt, Failure> {
	checkpoint().await?;
	fs::create_dir_all(staging).await.map_err(journal::local)?;
	if integrity.kind == ContentKind::Json && integrity.size.is_some_and(|size| size > JSON_LIMIT) {
		return Err(invalid("JSON exceeds 32 MiB"));
	}
	let mut coordinator = Coordinator {
		progress, coverage: Coverage::default(), network: 0, elapsed: Duration::ZERO,
		last_report: Duration::ZERO, authority: route.authority(), range_elapsed: [Duration::ZERO; 4],
		meter: Meter::default(), size: integrity.size, alternative: alternative_rate,
	};
	let mut prior_kind = None;
	let result = async {
	let use_ranges = mode.uses_ranges(integrity);
	let mut resumed = 0;
	if use_ranges {
		if let Some(mut journal) = Journal::open(staging, integrity).await? {
			for range in &journal.ranges {
				resumed += range.committed;
				coordinator.covered(range.start, range.cursor()).await?;
			}
			let result = ranged(transport, route, global, &mut journal, &mut coordinator, context).await;
			match result {
				Ok(authority) => {
					let hashes = match verify(&journal.path, integrity).await {
						Ok(hashes) => hashes,
						Err(mut error) => {
							if error.kind == FailureKind::Integrity { journal.clear().await?; }
							error.authority = Some(authority);
							return Err(error);
						}
					};
					let (file, temporary) = temporary_file(Some(staging)).await.map_err(Failure::local)?;
					drop(file);
					// Copy only this locked, verified generation; other live sessions are untouched.
					fs::copy(&journal.path, &temporary).await.map_err(journal::local)?;
					journal.clear().await?;
					return Ok(Receipt {
						file: DownloadedFile::from_temporary(temporary, hashes.size, hashes.sha512, false),
						authority, elapsed: coordinator.elapsed, network_bytes: coordinator.network, resumed_bytes: resumed,
					});
				}
				Err(error) if error.kind == FailureKind::RangeUnsupported => {
					prior_kind = Some(error.kind);
					// ranged() has dropped every body future (and BudgetGuard) before this point.
					journal.clear().await?;
					resumed = 0;
				}
				Err(error) => return Err(error), // Cancellation/network/Slow retains only synced prefixes.
			}
		}
	}
	let (temporary, authority) = single(transport, route, integrity, global, staging, &mut coordinator, mode, context).await?;
	let hashes = verify(&temporary, integrity).await
		.map_err(|mut failure| { failure.authority = Some(authority.clone()); failure })?;
	Ok(Receipt {
		file: DownloadedFile::from_temporary(temporary, hashes.size, hashes.sha512, false),
		authority, elapsed: coordinator.elapsed, network_bytes: coordinator.network, resumed_bytes: resumed,
	})
	}.await;
	result.map_err(|mut failure: Failure| { failure.network_bytes = coordinator.network; failure.prior_kind = prior_kind; failure })
}

async fn single(
	transport: &Transport, route: &Route, integrity: &Integrity, global: &FetchSemaphore,
	staging: &Path, coordinator: &mut Coordinator<'_, '_, '_>, mode: AttemptMode, context: &RequestContext<'_>,
) -> Result<(tempfile::TempPath, String), Failure> {
	let lease = transport.send_with_pool(route, identity_headers(), global, mode.fresh_pool(), context).await?;
	let ResponseLease { response, elapsed, _budget } = lease;
	let authority = response.url().host_str().unwrap_or_default().to_ascii_lowercase();
	coordinator.authority.clone_from(&authority);
	if coordinator.size.is_some_and(|size| size >= 8 * 1024 * 1024) {
		tracing::info!(host = authority, ranged = false, "Minecraft large file connected");
	}
	let result = async {
	coordinator.observed(0, elapsed)?;
	if response.status() != StatusCode::OK || !identity(response.headers()) || response.headers().contains_key(header::CONTENT_RANGE) {
		return Err(protocol("single transfer requires an identity 200 response"));
	}
	let declared = response.content_length();
	if coordinator.size.is_none() { coordinator.size = declared; }
	if let (Some(expected), Some(declared)) = (integrity.size, declared) {
		if expected != declared { return Err(invalid("single Content-Length mismatch")); }
	}
	let limit = if integrity.kind == ContentKind::Json { Some(integrity.size.unwrap_or(JSON_LIMIT).min(JSON_LIMIT)) } else { integrity.size };
	if limit.is_some_and(|limit| declared.is_some_and(|declared| declared > limit)) { return Err(invalid("body exceeds size limit")); }
	let (mut file, path) = temporary_file(Some(staging)).await.map_err(Failure::local)?;
	let mut stream = response.bytes_stream();
	let mut written = 0u64;
	loop {
		let (next, wait) = network_step(stream.next()).await?;
		let Some(chunk) = next else { coordinator.observed(0, wait)?; break };
		let chunk = chunk.map_err(|error| transport.body_failure(&error, &authority))?;
		coordinator.observed(chunk.len() as u64, wait)?;
		let end = written.checked_add(chunk.len() as u64).ok_or_else(|| invalid("body size overflow"))?;
		if limit.is_some_and(|limit| end > limit) { return Err(invalid("body exceeds size limit")); }
		file.write_all(&chunk).await.map_err(journal::local)?;
		coordinator.covered(written, end).await?;
		written = end;
	}
	if declared.is_some_and(|declared| declared != written) { return Err(invalid("truncated body")); }
	file.sync_data().await.map_err(journal::local)?;
	drop(file);
	drop(_budget); // Must outlive the body, but not local validation.
	Ok((path, authority.clone()))
	}.await;
	result.map_err(|mut failure: Failure| { failure.authority.get_or_insert(authority); failure })
}

async fn ranged(
	transport: &Transport, route: &Route, global: &FetchSemaphore,
	journal: &mut Journal, coordinator: &mut Coordinator<'_, '_, '_>, context: &RequestContext<'_>,
) -> Result<String, Failure> {
	let size = coordinator.size.expect("range size");
	let pending: Vec<_> = journal.ranges.iter().enumerate().filter(|(_, range)| range.cursor() < range.end).map(|(index, range)| (index, range.clone())).collect();
	let Some((first_index, first_range)) = pending.first() else { return Ok(route.authority()) };
	let first_index = *first_index;
	let path = journal.path.clone();
	// This is the first real segment, not a probe. Never await another request
	// while holding its lease: put its body future in the same FuturesUnordered.
	let first = transport.send(route, range_headers(first_range.cursor(), first_range.end, None), global, context).await?;
	let authority = first.response.url().host_str().unwrap_or_default().to_ascii_lowercase();
	validate_range(first.response.status(), first.response.headers(), first_range.cursor(), first_range.end, size)
		.map_err(|mut failure| { failure.authority = Some(authority.clone()); failure })?;
	let validator = strong_etag(first.response.headers());
	coordinator.authority.clone_from(&authority);
	tracing::info!(host = authority, segments = pending.len(), resumed_bytes = coordinator.coverage.total(),
		"Minecraft ranged file connected");
	let (sender, mut receiver) = mpsc::channel(8);
	let mut workers = FuturesUnordered::new();
	let mut first_lease = Some(first);
	// Fixed two segments for every route; the shared scheduler owns the actual
	// per-authority/global permits. No worker acquires a second nested permit.
	for (index, range) in pending {
		let lease = if index == first_index { first_lease.take() } else { None };
		workers.push(segment(transport, route, global, &path, index, range, size, validator.clone(), lease, sender.clone(), context));
	}
	drop(sender);
	let result = async {
		loop {
			tokio::select! {
				biased;
				event = receiver.recv() => match event {
					Some(Event::Network(index, bytes, elapsed)) => coordinator.range_observed(index, bytes, elapsed)?,
					Some(Event::Covered(start, end)) => coordinator.covered(start, end).await?,
					Some(Event::Commit(index, committed, digest)) => {
						let range = &mut journal.ranges[index];
						if committed < range.committed || committed > range.end - range.start { return Err(Failure::new(FailureKind::Local, "invalid worker prefix")); }
						range.committed = committed;
						range.digest = digest;
						journal.save().await?;
					}
					None => {
						while let Some(result) = workers.next().await { result?; }
						break;
					}
				},
				Some(result) = workers.next(), if !workers.is_empty() => result?,
			}
		}
		Ok(authority.clone())
	}.await;
	drop(workers); // Failure/cancellation drops siblings, response streams and permits.
	// A protocol failure can race queued events. Account the actual received
	// bytes before a fresh single-stream fallback; never publish queued commits
	// from a generation whose protocol has been rejected.
	while let Ok(event) = receiver.try_recv() {
		match event {
			Event::Network(index, bytes, elapsed) => { let _ = coordinator.range_observed(index, bytes, elapsed); }
			Event::Covered(start, end) => { coordinator.coverage.add(start, end); }
			Event::Commit(..) => {}
		}
	}
	result.map_err(|mut failure: Failure| { failure.authority.get_or_insert(authority); failure })
}

#[allow(clippy::too_many_arguments)]
async fn segment<'a>(
	transport: &Transport, route: &Route, global: &'a FetchSemaphore, path: &Path,
	index: usize, range: Range, size: u64, validator: Option<HeaderValue>,
	first: Option<ResponseLease<'a>>, sender: mpsc::Sender<Event>, context: &RequestContext<'_>,
) -> Result<(), Failure> {
	let mut file = OpenOptions::new().write(true).open(path).await.map_err(journal::local)?;
	let mut hash = journal::prefix_hasher(path, range.start, range.committed).await?;
	let mut cursor = range.cursor();
	let mut synced = cursor;
	checkpoint().await?;
	let lease = match first {
		Some(lease) => lease,
		None => transport.send(route, range_headers(cursor, range.end, validator.as_ref()), global, context).await?,
	};
	let ResponseLease { response, elapsed, _budget } = lease;
	let authority = response.url().host_str().unwrap_or_default().to_ascii_lowercase();
	let result = async {
		emit(&sender, Event::Network(index, 0, elapsed)).await?;
		validate_range(response.status(), response.headers(), cursor, range.end, size)?;
		if strong_etag(response.headers()) != validator { return Err(range_unsupported("range validator changed")); }
		file.seek(std::io::SeekFrom::Start(cursor)).await.map_err(journal::local)?;
		let mut stream = response.bytes_stream();
		loop {
			let (next, wait) = network_step(stream.next()).await?;
			let Some(chunk) = next else { emit(&sender, Event::Network(index, 0, wait)).await?; break };
			let chunk = chunk.map_err(|error| transport.body_failure(&error, &authority))?;
			emit(&sender, Event::Network(index, chunk.len() as u64, wait)).await?;
			let end = cursor.checked_add(chunk.len() as u64).ok_or_else(|| protocol("range body overflow"))?;
			if end > range.end { return Err(range_unsupported("range body exceeds its interval")); }
			file.write_all(&chunk).await.map_err(journal::local)?;
			hash.update(&chunk);
			emit(&sender, Event::Covered(cursor, end)).await?;
			cursor = end;
			if cursor - synced >= COMMIT_BYTES {
				file.sync_data().await.map_err(journal::local)?;
				emit(&sender, Event::Commit(index, cursor - range.start, hash.hexdigest())).await?;
				synced = cursor;
			}
		}
		if cursor != range.end { return Err(range_unsupported("short range body")); }
		file.sync_data().await.map_err(journal::local)?;
		emit(&sender, Event::Commit(index, cursor - range.start, hash.hexdigest())).await?;
		Ok(())
	}.await;
	drop(_budget);
	result.map_err(|mut failure: Failure| { failure.authority.get_or_insert(authority); failure })
}

pub(super) async fn verify(path: &Path, integrity: &Integrity) -> Result<crate::util::content_hash::FileHashes, Failure> {
	checkpoint().await?;
	let permit = crate::install::control::download_step(VALIDATORS.acquire()).await.map_err(Failure::cancelled)?.map_err(journal::local)?;
	let (size, sha1) = crate::install::control::download_step(sha1_file_async(path)).await.map_err(Failure::cancelled)?.map_err(Failure::local)?;
	if !matches_integrity(size, &sha1, integrity) { return Err(invalid("full SHA1/size validation failed")); }
	let hashes = crate::install::control::download_step(hash_file(path)).await.map_err(Failure::cancelled)?.map_err(Failure::local)?;
	if integrity.kind == ContentKind::Binary { return Ok(hashes); }
	let path = path.to_owned();
	let kind = integrity.kind;
	// Move the permit INTO the task: cancellation must not release it while the
	// blocking parser still runs. No decompression or archive entry extraction.
	let task = tokio::task::spawn_blocking(move || {
		let _permit = permit;
		validate_structure(&path, kind, size)
	});
	crate::install::control::download_step(task).await.map_err(Failure::cancelled)?.map_err(journal::local)??;
	Ok(hashes)
}
fn matches_integrity(size: u64, sha1: &str, integrity: &Integrity) -> bool {
	integrity.size.is_none_or(|expected| size == expected)
		&& integrity.sha1.as_ref().is_none_or(|expected| sha1.eq_ignore_ascii_case(expected))
}
fn validate_structure(path: &Path, kind: ContentKind, size: u64) -> Result<(), Failure> {
	use std::io::Read;
	match kind {
		ContentKind::Binary => Ok(()),
		ContentKind::Json => {
			if size > JSON_LIMIT { return Err(invalid("JSON exceeds 32 MiB")); }
			let mut bytes = Vec::with_capacity(size as usize);
			std::fs::File::open(path).map_err(journal::local)?.take(JSON_LIMIT + 1).read_to_end(&mut bytes).map_err(journal::local)?;
			if bytes.len() as u64 > JSON_LIMIT { return Err(invalid("JSON exceeds 32 MiB")); }
			serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).map(|_| ()).map_err(|error| invalid(format!("invalid JSON: {error}")))
		}
		ContentKind::Jar => validate_zip(path, size),
	}
}

/// Bounded ZIP central/local-header validation, without decoding entry contents.
/// ZIP64 and split archives are rejected rather than accepting unbounded metadata.
fn validate_zip(path: &Path, size: u64) -> Result<(), Failure> {
	use std::io::{Read, Seek, SeekFrom};
	fn u16_at(bytes: &[u8], at: usize) -> u16 { u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()) }
	fn u32_at(bytes: &[u8], at: usize) -> u32 { u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) }
	let mut file = std::fs::File::open(path).map_err(journal::local)?;
	let tail_len = size.min(65535 + 22) as usize;
	if tail_len < 22 { return Err(invalid("truncated JAR")); }
	file.seek(SeekFrom::Start(size - tail_len as u64)).map_err(journal::local)?;
	let mut tail = vec![0; tail_len];
	file.read_exact(&mut tail).map_err(journal::local)?;
	let end = (0..=tail_len - 22).rev().find(|&index| tail[index..index + 4] == *b"PK\x05\x06" && index + 22 + u16_at(&tail, index + 20) as usize == tail_len).ok_or_else(|| invalid("missing ZIP end record"))?;
	let end_record = &tail[end..];
	let entries = u16_at(end_record, 10);
	let directory_size = u32_at(end_record, 12) as u64;
	let directory_start = u32_at(end_record, 16) as u64;
	let end_offset = size - tail_len as u64 + end as u64;
	if u16_at(end_record, 4) != 0 || u16_at(end_record, 6) != 0 || u16_at(end_record, 8) != entries
		|| entries == 0 || entries == u16::MAX || directory_size > JSON_LIMIT
		|| directory_start.checked_add(directory_size) != Some(end_offset) {
		return Err(invalid("unsupported or inconsistent ZIP directory"));
	}
	let mut spans = Vec::with_capacity(entries as usize);
	let mut cursor = directory_start;
	for _ in 0..entries {
		if cursor.checked_add(46).is_none_or(|end| end > end_offset) { return Err(invalid("truncated ZIP directory entry")); }
		file.seek(SeekFrom::Start(cursor)).map_err(journal::local)?;
		let mut central = [0; 46];
		file.read_exact(&mut central).map_err(journal::local)?;
		if central[..4] != *b"PK\x01\x02" || u16_at(&central, 34) != 0 || u16_at(&central, 8) & 1 != 0 {
			return Err(invalid("invalid, encrypted or split ZIP entry"));
		}
		let name_len = u16_at(&central, 28) as usize;
		let record_len = 46 + name_len as u64 + u16_at(&central, 30) as u64 + u16_at(&central, 32) as u64;
		if cursor.checked_add(record_len).is_none_or(|end| end > end_offset) { return Err(invalid("ZIP directory entry out of bounds")); }
		let mut name = vec![0; name_len];
		file.read_exact(&mut name).map_err(journal::local)?;
		let local_start = u32_at(&central, 42) as u64;
		let compressed = u32_at(&central, 20) as u64;
		if local_start.checked_add(30).is_none_or(|end| end > directory_start) || compressed == u32::MAX as u64 || u32_at(&central, 24) == u32::MAX {
			return Err(invalid("ZIP64 or out-of-bounds local entry"));
		}
		file.seek(SeekFrom::Start(local_start)).map_err(journal::local)?;
		let mut local = [0; 30];
		file.read_exact(&mut local).map_err(journal::local)?;
		if local[..4] != *b"PK\x03\x04" || u16_at(&local, 26) as usize != name_len
			|| u16_at(&local, 6) != u16_at(&central, 8) || u16_at(&local, 8) != u16_at(&central, 10) {
			return Err(invalid("ZIP local/central header mismatch"));
		}
		let mut local_name = vec![0; name_len];
		file.read_exact(&mut local_name).map_err(journal::local)?;
		if local_name != name { return Err(invalid("ZIP entry names disagree")); }
		let mut data_end = local_start + 30 + name_len as u64 + u16_at(&local, 28) as u64 + compressed;
		if data_end > directory_start { return Err(invalid("ZIP entry overlaps directory")); }
		if u16_at(&local, 6) & 8 == 0 {
			if local[14..26] != central[16..28] { return Err(invalid("ZIP sizes/CRC disagree")); }
		} else {
			if data_end.checked_add(12).is_none_or(|end| end > directory_start) { return Err(invalid("missing ZIP data descriptor")); }
			file.seek(SeekFrom::Start(data_end)).map_err(journal::local)?;
			let mut descriptor = [0; 16];
			file.read_exact(&mut descriptor[..12]).map_err(journal::local)?;
			if descriptor[..4] == *b"PK\x07\x08" {
				if data_end + 16 > directory_start { return Err(invalid("truncated ZIP data descriptor")); }
				file.read_exact(&mut descriptor[12..]).map_err(journal::local)?;
				if descriptor[4..16] != central[16..28] { return Err(invalid("ZIP descriptor disagrees with directory")); }
				data_end += 16;
			} else {
				if descriptor[..12] != central[16..28] { return Err(invalid("ZIP descriptor disagrees with directory")); }
				data_end += 12;
			}
		}
		spans.push((local_start, data_end));
		cursor += record_len;
	}
	spans.sort_unstable();
	if cursor != end_offset || spans.windows(2).any(|pair| pair[0].1 > pair[1].0) { return Err(invalid("overlapping or extra ZIP metadata")); }
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn only_range_incompatibility_requests_single_stream_fallback() {
		assert_eq!(validate_range(StatusCode::OK, &HeaderMap::new(), 0, 4, 8).unwrap_err().kind, FailureKind::RangeUnsupported);
		assert_eq!(protocol("HTTP/2 protocol failure").kind, FailureKind::Protocol);
		assert!(protocol("HTTP/2 protocol failure").retryable());
	}

	#[tokio::test]
	async fn cache_validation_distinguishes_integrity_from_local_io() {
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("cached");
		let mut integrity = Integrity { sha1: None, size: None, kind: ContentKind::Json };
		assert!(super::super::validate_cached_file(&path, &integrity).await.is_err());
		fs::write(&path, b"<html>bad</html>").await.unwrap();
		assert!(!super::super::validate_cached_file(&path, &integrity).await.unwrap());
		fs::write(&path, b"{}").await.unwrap();
		assert!(super::super::validate_cached_file(&path, &integrity).await.unwrap());
		integrity.kind = ContentKind::Jar;
		assert!(!super::super::validate_cached_file(&path, &integrity).await.unwrap());
	}

	#[test]
	fn recovery_uses_a_fresh_full_get_even_for_resumable_files() {
		let integrity = Integrity { sha1: Some("a".repeat(40)), size: Some(RANGE_MIN * 2), kind: ContentKind::Jar };
		assert!(AttemptMode::Resumable.uses_ranges(&integrity));
		assert!(!AttemptMode::Resumable.fresh_pool());
		assert!(!AttemptMode::Recovery.uses_ranges(&integrity));
		assert!(AttemptMode::Recovery.fresh_pool());
	}

	#[test]
	fn strict_half_open_content_ranges() {
		assert_eq!(content_range("bytes 0-3/8"), Some((0, 4, 8)));
		for value in ["bytes */8", "bytes 0-8/8", "bytes 4-3/8", "bytes +0-3/8", "bytes 0-3/*", "bytes 0-18446744073709551615/8", "bytes 0-3/8 "] {
			assert_eq!(content_range(value), None, "{value}");
		}
	}
	#[test]
	fn ignored_range_and_encoding_force_fresh_single_stream() {
		let mut headers = HeaderMap::new();
		headers.insert(header::CONTENT_RANGE, HeaderValue::from_static("bytes 0-3/8"));
		assert!(validate_range(StatusCode::PARTIAL_CONTENT, &headers, 0, 4, 8).is_ok());
		assert!(validate_range(StatusCode::OK, &headers, 0, 4, 8).is_err());
		assert!(validate_range(StatusCode::RANGE_NOT_SATISFIABLE, &headers, 0, 4, 8).is_err());
		headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
		assert!(validate_range(StatusCode::PARTIAL_CONTENT, &headers, 0, 4, 8).is_err());
	}
	#[test]
	fn only_strong_etag_can_be_if_range() {
		let mut headers = HeaderMap::new();
		for value in ["W/\"v1\"", "Wed, 01 Jan 2020 00:00:00 GMT", "v1", "\"bad\"tag\""] {
			headers.insert(header::ETAG, HeaderValue::from_str(value).unwrap());
			assert!(strong_etag(&headers).is_none());
		}
		headers.insert(header::ETAG, HeaderValue::from_static("\"v1\""));
		assert!(range_headers(0, 4, strong_etag(&headers).as_ref()).contains_key(header::IF_RANGE));
	}
	#[test]
	fn progress_is_unique_coverage_not_retries_or_network_bytes() {
		let mut coverage = Coverage::default();
		assert_eq!(coverage.add(4, 8), 4);
		assert_eq!(coverage.add(4, 6), 4);
		assert_eq!(coverage.add(0, 5), 8);
		assert_eq!(coverage.add(0, 8), 8);
	}
	#[tokio::test]
	async fn coordinator_reports_monotonic_coverage_once() {
		let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
		let output = seen.clone();
		let mut callback: Box<FetchProgressFn<'_>> = Box::new(move |covered, total| {
			let output = output.clone();
			Box::pin(async move { output.lock().unwrap().push((covered, total)); Ok(()) })
		});
		let alternative = AtomicU64::new(0);
		let mut coordinator = Coordinator {
			progress: Some(callback.as_mut()), coverage: Coverage::default(), network: 0,
			elapsed: Duration::ZERO, last_report: Duration::ZERO, authority: "test.invalid".into(),
			range_elapsed: [Duration::ZERO; 4], meter: Meter::default(),
			size: Some(8), alternative: Some(&alternative),
		};
		coordinator.covered(4, 8).await.unwrap();
		coordinator.covered(4, 6).await.unwrap();
		coordinator.covered(0, 5).await.unwrap();
		coordinator.covered(0, 8).await.unwrap();
		assert_eq!(*seen.lock().unwrap(), vec![(4, 8), (8, 8)]);
		alternative.store(10000, Ordering::Release);
		assert_eq!(coordinator.alternative.unwrap().load(Ordering::Acquire), 10000);
	}
	#[tokio::test]
	async fn full_hash_and_size_are_both_required() {
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("binary");
		fs::write(&path, b"abcd").await.unwrap();
		let mut integrity = Integrity { sha1: Some(sha1_smol::Sha1::from(b"abcd").hexdigest()), size: Some(4), kind: ContentKind::Binary };
		assert!(verify(&path, &integrity).await.is_ok());
		integrity.sha1 = Some("0".repeat(40));
		assert_eq!(verify(&path, &integrity).await.unwrap_err().kind, FailureKind::Integrity);
		integrity.sha1 = None;
		integrity.size = Some(5);
		assert!(verify(&path, &integrity).await.is_err());
	}
	#[test]
	fn slow_requires_two_windows_and_restart_benefit() {
		let mut meter = Meter::default();
		assert!(!meter.observe(100, Duration::from_secs(5), Some(RANGE_MIN), 100, Some(10000.0)));
		assert!(meter.observe(100, Duration::from_secs(5), Some(RANGE_MIN), 200, Some(10000.0)));
		let mut meter = Meter::default();
		assert!(!meter.observe(100, Duration::from_secs(15), Some(1024), 100, Some(10000.0)));
		assert!(!meter.observe(100, Duration::from_secs(15), Some(RANGE_MIN), RANGE_MIN - 1, Some(10000.0)));
	}
	#[test]
	fn stored_jar_local_and_central_headers_are_checked() {
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("archive.jar");
		let mut local = vec![0u8; 30];
		local[..4].copy_from_slice(b"PK\x03\x04");
		local[4..6].copy_from_slice(&20u16.to_le_bytes());
		local[26..28].copy_from_slice(&1u16.to_le_bytes());
		local.push(b'x'); // Empty stored file named x.
		let mut central = vec![0u8; 46];
		central[..4].copy_from_slice(b"PK\x01\x02");
		central[6..8].copy_from_slice(&20u16.to_le_bytes());
		central[28..30].copy_from_slice(&1u16.to_le_bytes());
		central.push(b'x');
		let mut end = vec![0u8; 22];
		end[..4].copy_from_slice(b"PK\x05\x06");
		end[8..10].copy_from_slice(&1u16.to_le_bytes());
		end[10..12].copy_from_slice(&1u16.to_le_bytes());
		end[12..16].copy_from_slice(&(central.len() as u32).to_le_bytes());
		end[16..20].copy_from_slice(&(local.len() as u32).to_le_bytes());
		let mut bytes = local;
		bytes.extend(central);
		bytes.extend(end);
		std::fs::write(&path, &bytes).unwrap();
		assert!(validate_zip(&path, bytes.len() as u64).is_ok());
		bytes[30] = b'y';
		std::fs::write(&path, &bytes).unwrap();
		assert!(validate_zip(&path, bytes.len() as u64).is_err());
	}
	#[test]
	fn rejects_bad_json_and_jar_without_extracting() {
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("data");
		std::fs::write(&path, b"<html>error</html>").unwrap();
		assert!(validate_structure(&path, ContentKind::Json, 18).is_err());
		assert!(validate_structure(&path, ContentKind::Jar, 18).is_err());
	}
}
