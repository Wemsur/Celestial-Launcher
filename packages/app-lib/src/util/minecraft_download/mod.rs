mod health;
mod journal;
mod metadata;
mod scheduler;
mod sources;
mod transfer;
mod transport;
pub(crate) mod types;

use crate::install::control::{download_step, network_step};
use crate::util::fetch::{DownloadedFile, FetchProgressFn, FetchSemaphore};
use health::Health;
use reqwest::header::{HeaderMap, HeaderValue, RANGE};
use serde::de::DeserializeOwned;
use std::collections::HashSet;
use std::path::Path;
use std::sync::{LazyLock, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;
use transport::{RequestContext, Transport};
use types::{ContentKind, Failure, FailureKind, Family, Integrity, Preference, Route};

/// Validates a shared cached artifact without treating local I/O or cancellation as corruption.
pub(crate) async fn validate_cached_file(path: &Path, integrity: &Integrity) -> crate::Result<bool> {
	match transfer::verify(path, integrity).await {
		Ok(_) => Ok(true),
		Err(failure) if failure.kind == FailureKind::Integrity => Ok(false),
		Err(failure) => Err(failure.error),
	}
}

static ENGINE: LazyLock<Engine> = LazyLock::new(Engine::default);

#[derive(Debug, Default)]
pub(crate) struct Engine {
	transport: Transport,
	health: Health,
	restored: OnceCell<Health>,
	notices: parking_lot::Mutex<HashSet<(Family, String, FailureKind)>>,
}

fn needs_integrity_recovery(kind: FailureKind, already_recovered: bool) -> bool {
	kind == FailureKind::Integrity && !already_recovered
}

#[derive(Default)]
struct Attempts {
	history: Vec<String>,
	last_kind: Option<FailureKind>,
	last_non_missing: Option<FailureKind>,
	last_message: Option<String>,
}

impl Attempts {
	fn record(&mut self, route: &Route, mode: &str, failure: &Failure) {
		if let Some(kind) = failure.prior_kind {
			self.history.push(format!("{}: prior {kind:?}", route.authority()));
			if kind != FailureKind::NotFound { self.last_non_missing = Some(kind); }
		}
		self.history.push(format!("{} via {}: {mode}, {:?}", route.authority(), failure.authority.as_deref().unwrap_or("unknown"), failure.kind));
		self.last_kind = Some(failure.kind);
		if failure.kind != FailureKind::NotFound { self.last_non_missing = Some(failure.kind); }
		self.last_message = Some(failure.error.to_string());
	}

	fn exhausted(self, resource: &str) -> crate::Error {
		let kind = self.last_non_missing.or(self.last_kind).unwrap_or(FailureKind::Policy);
		Failure::new(kind, format!("Minecraft {resource} download exhausted {} attempts [{}]; last failure: {}",
			self.history.len(), self.history.join("; "), self.last_message.as_deref().unwrap_or("No available source passed validation"))).error
	}
}

struct Observation<'a> {
	health: &'a Health,
	family: Family,
	authority: String,
	scope: String,
	finished: bool,
	started: u64,
}

impl Drop for Observation<'_> {
	fn drop(&mut self) {
		if !self.finished { self.health.abandon(self.family, &self.authority, &self.scope); }
	}
}

#[derive(Debug)]
pub(crate) struct FileReceipt {
	pub file: DownloadedFile,
	pub mirror: bool,
	pub authority: String,
	pub network_bytes: u64,
	pub resumed_bytes: u64,
	pub elapsed: Duration,
}

impl Engine {
	pub fn shared() -> &'static Self { &ENGINE }

	pub async fn initialize(&self, path: &Path) {
		self.restored.get_or_init(|| Health::load(path)).await;
	}

	fn health(&self) -> &Health { self.restored.get().unwrap_or(&self.health) }

	pub async fn save(&self, path: &Path) {
		if let Err(error) = self.health().save(path).await {
			tracing::warn!(%error, "Could not save Minecraft route health");
		}
	}

	pub fn candidates(&self, original: &str, family: Family, integrity: &Integrity, preference: Preference) -> crate::Result<Vec<Route>> {
		let mut routes = sources::candidates(original, family, integrity)?;
		self.health().rank(&mut routes, preference, family, &self.transport.scope());
		Ok(routes)
	}

	async fn admit(&self, route: &Route, family: Family, scope: &str, has_alternative: bool) -> Result<Option<Observation<'_>>, Failure> {
		let authority = route.authority();
		download_step(async {}).await.map_err(Failure::cancelled)?;
		if !self.health().begin(family, &authority, scope, has_alternative) { return Ok(None); }
		Ok(Some(Observation { health: self.health(), family, authority, scope: scope.to_owned(), finished: false, started: health::now_ms() }))
	}

	pub async fn file(&self, original: &str, family: Family, integrity: &Integrity, preference: Preference,
		global: &FetchSemaphore, staging: &Path, mut progress: Option<&mut FetchProgressFn<'_>>,
	) -> crate::Result<FileReceipt> {
		let mut routes = self.candidates(original, family, integrity, preference)?;
		let scope = self.transport.scope();
		let mut terminal = HashSet::new();
		let mut integrity_recovery = HashSet::new();
		let started = Instant::now();
		let mut network_bytes = 0_u64;
		let mut attempts = Attempts::default();
		for round in 0..3 {
			let mode = if round == 2 { transfer::AttemptMode::Recovery } else { transfer::AttemptMode::Resumable };
			self.health().rank(&mut routes, preference, family, &scope);
			let remaining: Vec<_> = routes.iter().filter(|route| !terminal.contains(route.url.as_str())).collect();
			if mode == transfer::AttemptMode::Recovery && !remaining.is_empty() {
				tracing::info!(?family, expected_sha1 = integrity.sha1.as_deref(), expected_bytes = integrity.size,
					previous_failures = attempts.history.len(), "Minecraft file recovery: fresh connection pools and full GETs (final round)");
			}
			for (index, route) in remaining.iter().enumerate() {
				let mut recovering_integrity = integrity_recovery.contains(route.url.as_str());
				let mut integrity_recovery_authority: Option<String> = None;
				let mut mode = if recovering_integrity { transfer::AttemptMode::Recovery } else { mode };
				loop {
				let has_alternative = mode != transfer::AttemptMode::Recovery && index + 1 < remaining.len();
				let mut observation = match self.admit(route, family, &scope, has_alternative).await {
					Ok(Some(observation)) => observation,
					Ok(None) => break,
					Err(failure) => return Err(failure.error),
				};
				let alternative = AtomicU64::new(routes.iter().filter(|other| other.url != route.url && !terminal.contains(other.url.as_str()))
					.filter_map(|other| self.health().expected_rate(family, &other.authority(), &scope))
					.fold(0.0_f64, f64::max) as u64);
				let result = {
					let recovery_authority = integrity_recovery_authority.take();
					let context = RequestContext { health: self.health(), family, scope: &scope,
						integrity_recovery_authority: recovery_authority.as_deref() };
					let alternative_rate = (mode != transfer::AttemptMode::Recovery).then_some(&alternative);
					let download = transfer::download(&self.transport, route, integrity, global, staging,
						progress.as_deref_mut(), alternative_rate, mode, &context);
					let probe = async {
						if round == 0 && mode != transfer::AttemptMode::Recovery && preference == Preference::Auto && integrity.resumable()
							&& integrity.size.unwrap_or(0) >= 4 * 1024 * 1024 {
							download_step(tokio::time::sleep(Duration::from_secs(3))).await.ok();
							if let Some(other) = routes.iter().find(|other| other.url != route.url && !terminal.contains(other.url.as_str())) {
								if let Ok(rate) = self.probe(other, family, global, integrity.size.unwrap()).await {
									alternative.store(rate as u64, Ordering::Release);
								}
							}
						}
					};
					tokio::pin!(download, probe);
					tokio::select! {
						result = &mut download => result,
						() = &mut probe => download.await,
					}
				};
				match result {
					Ok(receipt) => {
						self.health().success_since(family, &route.authority(), &receipt.authority, &scope, receipt.network_bytes, receipt.elapsed, observation.started);
						observation.finished = true;
						network_bytes = network_bytes.saturating_add(receipt.network_bytes);
						return Ok(FileReceipt { file: receipt.file, mirror: route.mirror, authority: receipt.authority,
							network_bytes, resumed_bytes: receipt.resumed_bytes, elapsed: started.elapsed() });
					}
					Err(failure) => {
						attempts.record(route, &format!("{mode:?}"), &failure);
						network_bytes = network_bytes.saturating_add(failure.network_bytes);
						self.failed(family, route, &scope, &failure);
						observation.finished = true;
						if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled) { return Err(failure.error); }
						if needs_integrity_recovery(failure.kind, recovering_integrity) {
							integrity_recovery_authority = failure.authority.clone();
							integrity_recovery.insert(route.url.to_string());
							recovering_integrity = true;
							mode = transfer::AttemptMode::Recovery;
							continue;
						} else if !failure.retryable() || (recovering_integrity && failure.kind != FailureKind::NodeCooling) {
							terminal.insert(route.url.to_string());
						}
						if let Some(delay) = failure.retry_after {
							download_step(tokio::time::sleep(delay.min(Duration::from_secs(30)))).await?;
						}
					}
				}
				break;
				}
			}
			if terminal.len() == routes.len() { break; }
			download_step(tokio::time::sleep(Duration::from_millis(250 * (round + 1)))).await?;
		}
		Err(attempts.exhausted("file"))
	}

	fn failed(&self, family: Family, route: &Route, scope: &str, failure: &Failure) {
		let authority = route.authority();
		if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled | FailureKind::NotFound | FailureKind::NodeCooling) {
			self.health().abandon(family, &authority, scope);
			return;
		}
		let cooldown = failure.kind != FailureKind::Policy;
		if !cooldown {
			self.health().abandon(family, &authority, scope);
		} else if let Some(actual) = failure.authority.as_deref().filter(|actual| *actual != authority) {
			self.health().abandon(family, &authority, scope);
			self.health().node_failure(family, actual, scope, failure.kind, failure.retry_after);
		} else {
			self.health().failure(family, &authority, scope, failure.kind, failure.retry_after);
		}
		let mut notices = self.notices.lock();
		if notices.len() < 256 && notices.insert((family, authority.clone(), failure.kind)) {
			tracing::info!(?family, host = authority, actual_host = failure.authority.as_deref(), reason = ?failure.kind,
				detail = %failure.error, source_cooldown = cooldown,
				"Minecraft source attempt failed; trying fallback (repeated failures suppressed)");
		}
	}

	async fn probe(&self, route: &Route, family: Family, global: &FetchSemaphore, total: u64) -> Result<f64, Failure> {
		use futures::StreamExt;
		static PROBES: LazyLock<tokio::sync::Semaphore> = LazyLock::new(|| tokio::sync::Semaphore::new(2));
		let Ok(_permit) = PROBES.try_acquire() else { return Err(Failure::new(FailureKind::Protocol, "Probe budget occupied")); };
		let scope = self.transport.scope();
		let Some(mut observation) = self.admit(route, family, &scope, true).await? else {
			return Err(Failure::new(FailureKind::Protocol, "Source probe cooling down"));
		};
		let mut headers = HeaderMap::new();
		let end = total.min(256 * 1024).saturating_sub(1);
		headers.insert(RANGE, HeaderValue::from_str(&format!("bytes=0-{end}")).map_err(|_| Failure::new(FailureKind::Protocol, "Invalid probe range"))?);
		let sample = async {
			let context = RequestContext { health: self.health(), family, scope: &scope, integrity_recovery_authority: None };
			let lease = self.transport.send(route, headers, global, &context).await?;
			let range = lease.response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
			let expected = format!("bytes 0-{end}/{total}");
			if lease.response.status() != reqwest::StatusCode::PARTIAL_CONTENT || range != Some(expected.as_str())
				|| lease.response.headers().contains_key(reqwest::header::CONTENT_ENCODING) {
				return Err(Failure::new(FailureKind::Protocol, "Source does not support a matching identity probe range"));
			}
			let authority = lease.response.url().host_str().unwrap_or_default().to_owned();
			let mut elapsed = lease.elapsed;
			let transport::ResponseLease { response, _budget, .. } = lease;
			let mut body = response.bytes_stream();
			let mut bytes = 0_u64;
			loop {
				let (chunk, wait) = network_step(Duration::from_secs(5).saturating_sub(elapsed), body.next()).await.map_err(Failure::cancelled)?
					.ok_or_else(|| Failure::new(FailureKind::Network, "Probe timed out"))?;
				elapsed = elapsed.saturating_add(wait);
				let Some(chunk) = chunk else { break; };
				bytes += chunk.map_err(|error| self.transport.body_failure(&error, &authority))?.len() as u64;
				if bytes > end + 1 { return Err(Failure::new(FailureKind::RangeUnsupported, "Probe exceeded range")); }
			}
			if bytes != end + 1 { return Err(Failure::new(FailureKind::RangeUnsupported, "Probe was truncated")); }
			drop(_budget);
			Ok((authority, bytes, elapsed))
		};
		let (authority, bytes, elapsed) = download_step(sample).await.map_err(Failure::cancelled)??;
		self.health().success_since(family, &route.authority(), &authority, &scope, bytes, elapsed, observation.started);
		observation.finished = true;
		Ok(bytes as f64 / elapsed.as_secs_f64().max(0.001))
	}

	async fn metadata_attempt<T: DeserializeOwned + Send>(&self, route: &Route, family: Family, sha1: Option<&str>,
		validator: &(dyn Fn(&T) -> bool + Send + Sync), global: &FetchSemaphore, scope: &str,
	) -> Result<metadata::MetadataReceipt<T>, Failure> {
		let mut integrity_recovery_authority = None;
		for fresh_pool in [false, true] {
			let Some(mut observation) = self.admit(route, family, scope, false).await? else { unreachable!() };
			let recovery_authority: Option<String> = integrity_recovery_authority.take();
			let context = RequestContext { health: self.health(), family, scope,
				integrity_recovery_authority: recovery_authority.as_deref() };
			let result = metadata::read(&self.transport, route, sha1, validator, global, &context, fresh_pool).await;
			match &result {
				Ok(receipt) => self.health().success_since(family, &route.authority(), &receipt.authority, scope, receipt.bytes, receipt.elapsed, observation.started),
				Err(failure) => self.failed(family, route, scope, failure),
			}
			observation.finished = true;
			if let Err(failure) = &result {
				if needs_integrity_recovery(failure.kind, fresh_pool) {
					integrity_recovery_authority = failure.authority.clone();
					continue;
				}
			}
			return result.map_err(|mut failure| {
				if fresh_pool { failure.prior_kind = Some(FailureKind::Integrity); }
				failure
			});
		}
		unreachable!("integrity recovery is attempted at most once")
	}

	pub async fn json<T: DeserializeOwned + Send>(&self, original: &str, family: Family, sha1: Option<&str>,
		preference: Preference, global: &FetchSemaphore, validator: &(dyn Fn(&T) -> bool + Send + Sync),
	) -> crate::Result<T> {
		let integrity = Integrity { sha1: sha1.map(str::to_string), size: None, kind: ContentKind::Json };
		let routes = self.candidates(original, family, &integrity, preference)?;
		let scope = self.transport.scope();
		let read = |route| self.metadata_attempt(route, family, sha1, validator, global, &scope);
		let mut attempts = Attempts::default();
		let mut terminal = HashSet::new();
		let mut initial_failures = Vec::new();
		let mut first_untried = 0;
		if routes.len() > 1 {
			let primary = read(&routes[0]);
			tokio::pin!(primary);
			let early = tokio::select! {
				result = &mut primary => Some(result),
				wait = download_step(tokio::time::sleep(Duration::from_secs(2))) => { wait?; None },
			};
			if let Some(result) = early {
				match result {
					Ok(receipt) => return Ok(receipt.value),
					Err(failure) => initial_failures.push((0, failure)),
				}
				first_untried = 1;
			} else {
				let secondary = read(&routes[1]);
				tokio::pin!(secondary);
				let (first, winner) = tokio::select! { result = &mut primary => (result, 0), result = &mut secondary => (result, 1) };
				match first {
					Ok(receipt) => return Ok(receipt.value),
					Err(failure) => {
						if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled) { return Err(failure.error); }
						initial_failures.push((winner, failure));
					}
				}
				let other = if winner == 0 { secondary.await } else { primary.await };
				match other {
					Ok(receipt) => return Ok(receipt.value),
					Err(failure) => initial_failures.push((1 - winner, failure)),
				}
				first_untried = 2;
			}
		}
		for (index, failure) in initial_failures {
			if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled) { return Err(failure.error); }
			attempts.record(&routes[index], "metadata", &failure);
			if !failure.retryable() { terminal.insert(routes[index].url.to_string()); }
			if let Some(delay) = failure.retry_after {
				download_step(tokio::time::sleep(delay.min(Duration::from_secs(30)))).await?;
			}
		}
		for round in 0..3 {
			for route in routes.iter().skip(if round == 0 { first_untried } else { 0 }) {
				if terminal.contains(route.url.as_str()) { continue; }
				match read(route).await {
					Ok(receipt) => return Ok(receipt.value),
					Err(failure) => {
						if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled) { return Err(failure.error); }
						attempts.record(route, "metadata", &failure);
						if !failure.retryable() { terminal.insert(route.url.to_string()); }
						if let Some(delay) = failure.retry_after {
							download_step(tokio::time::sleep(delay.min(Duration::from_secs(30)))).await?;
						}
					}
				}
			}
			if terminal.len() == routes.len() { break; }
			if round < 2 { download_step(tokio::time::sleep(Duration::from_millis(250 * (round + 1)))).await?; }
		}
		Err(attempts.exhausted("metadata"))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn integrity_failure_gets_exactly_one_fresh_full_recovery_even_in_final_round() {
		assert!(needs_integrity_recovery(FailureKind::Integrity, false));
		assert!(!needs_integrity_recovery(FailureKind::Integrity, true));
		for kind in [FailureKind::Policy, FailureKind::Network, FailureKind::Protocol, FailureKind::Slow, FailureKind::RateLimited, FailureKind::RangeUnsupported, FailureKind::Rejected, FailureKind::Local, FailureKind::Cancelled, FailureKind::NotFound, FailureKind::NodeCooling] {
			assert!(!needs_integrity_recovery(kind, false));
			assert!(!needs_integrity_recovery(kind, true));
		}
		assert!(Failure::new(FailureKind::NodeCooling, "cooling").retryable());
	}

	#[test]
	fn optional_missing_code_requires_every_attempt_to_be_missing() {
		let route = Route { url: reqwest::Url::parse("https://libraries.minecraft.net/private?token=secret").unwrap(), mirror: false, delegate: false };
		for kinds in [vec![FailureKind::NotFound], vec![FailureKind::NotFound, FailureKind::NotFound]] {
			let mut attempts = Attempts::default();
			for kind in kinds { attempts.record(&route, "Resumable", &Failure::new(kind, "safe reason")); }
			assert_eq!(crate::error::error_code(&attempts.exhausted("file")), "download_not_found");
		}
		for (kind, code) in [(FailureKind::Network, "network_error"), (FailureKind::Policy, "download_policy_error"), (FailureKind::Integrity, "download_integrity_error")] {
			let mut attempts = Attempts::default();
			attempts.record(&route, "Resumable", &Failure::new(kind, "safe reason"));
			attempts.record(&route, "Recovery", &Failure::new(FailureKind::NotFound, "Download HTTP status 404"));
			let error = attempts.exhausted("file");
			assert_eq!(crate::error::error_code(&error), code);
			let message = error.to_string();
			for secret in ["private", "token", "secret"] { assert!(!message.contains(secret)); }
		}
	}

	#[test]
	fn delegated_failures_only_cool_the_actual_node_and_leave_entry_reusable() {
		let engine = Engine::default();
		let route = Route { url: reqwest::Url::parse("https://bmclapi2.bangbang93.com/a").unwrap(), mirror: true, delegate: true };
		let family = Family::Asset;
		let scope = "delegated-failure";
		assert!(engine.health().begin(family, &route.authority(), scope, true));
		let mut failure = Failure::new(FailureKind::Network, "node unavailable");
		failure.authority = Some("cdn.test".into());
		engine.failed(family, &route, scope, &failure);
		assert!(!engine.health().node_cooling(family, &route.authority(), scope));
		assert!(engine.health().node_cooling(family, "cdn.test", scope));
		assert!(engine.health().begin(family, &route.authority(), scope, true));
		failure.kind = FailureKind::NodeCooling;
		engine.failed(family, &route, scope, &failure);
		assert!(engine.health().begin(family, &route.authority(), scope, true));
		engine.health().abandon(family, &route.authority(), scope);
	}

	#[tokio::test]
	async fn last_fallback_is_admitted_while_older_transfers_are_active() {
		let engine = Engine::default();
		let route = Route { url: reqwest::Url::parse("https://resources.download.minecraft.net/ab/hash").unwrap(), mirror: false, delegate: false };
		let scope = "recovery-test";
		assert!(engine.health().begin(Family::Asset, &route.authority(), scope, true));
		assert!(engine.health().begin(Family::Asset, &route.authority(), scope, true));
		engine.health().failure(Family::Asset, &route.authority(), scope, FailureKind::Network, None);
		assert!(engine.admit(&route, Family::Asset, scope, true).await.unwrap().is_none());
		let fallback = tokio::time::timeout(Duration::from_secs(1), engine.admit(&route, Family::Asset, scope, false))
			.await.expect("last fallback must not wait for older transfers").unwrap().unwrap();
		drop(fallback);
		engine.health().abandon(Family::Asset, &route.authority(), scope);
	}

	#[tokio::test]
	async fn recovery_can_try_both_cooled_sources_while_other_files_are_active() {
		let engine = Engine::default();
		let mut routes = vec![
			Route { url: reqwest::Url::parse("https://libraries.minecraft.net/library.jar").unwrap(), mirror: false, delegate: false },
			Route { url: reqwest::Url::parse("https://bmclapi2.bangbang93.com/maven/library.jar").unwrap(), mirror: true, delegate: true },
		];
		let scope = "recovery-routes";
		for route in &routes {
			assert!(engine.health().begin(Family::Library, &route.authority(), scope, true));
			assert!(engine.health().begin(Family::Library, &route.authority(), scope, true));
			engine.health().failure(Family::Library, &route.authority(), scope, FailureKind::Network, None);
		}
		engine.health().rank(&mut routes, Preference::MirrorFirst, Family::Library, scope);
		for route in &routes {
			assert!(engine.admit(route, Family::Library, scope, true).await.unwrap().is_none());
			let recovery = engine.admit(route, Family::Library, scope, false).await.unwrap();
			assert!(recovery.is_some());
			drop(recovery);
			engine.health().abandon(Family::Library, &route.authority(), scope);
		}
	}

	#[test]
	fn local_policy_failure_does_not_cool_down_the_mirror() {
		let engine = Engine::default();
		let mirror = Route { url: reqwest::Url::parse("https://bmclapi2.bangbang93.com/a").unwrap(), mirror: true, delegate: true };
		let official = Route { url: reqwest::Url::parse("https://piston-data.mojang.com/a").unwrap(), mirror: false, delegate: false };
		let scope = "test-policy";
		assert!(engine.health().begin(Family::Launcher, &mirror.authority(), scope, true));
		engine.failed(Family::Launcher, &mirror, scope, &Failure::new(FailureKind::Policy, "local redirect policy"));
		let mut routes = vec![official, mirror];
		engine.health().rank(&mut routes, Preference::MirrorFirst, Family::Launcher, scope);
		assert!(routes[0].mirror);
	}
}
