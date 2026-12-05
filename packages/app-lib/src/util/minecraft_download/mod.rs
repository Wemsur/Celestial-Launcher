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
use transport::Transport;
use types::{ContentKind, Failure, FailureKind, Family, Integrity, Preference, Route};

static ENGINE: LazyLock<Engine> = LazyLock::new(Engine::default);

#[derive(Debug, Default)]
pub(crate) struct Engine {
	transport: Transport,
	health: Health,
	restored: OnceCell<Health>,
	notices: parking_lot::Mutex<HashSet<(Family, String, FailureKind)>>,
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
		let mut last = None;
		let mut terminal = HashSet::new();
		let started = Instant::now();
		let mut network_bytes = 0_u64;
		let mut attempt_history = Vec::new();
		for round in 0..3 {
			let mode = if round == 2 { transfer::AttemptMode::Recovery } else { transfer::AttemptMode::Resumable };
			self.health().rank(&mut routes, preference, family, &scope);
			let remaining: Vec<_> = routes.iter().filter(|route| !terminal.contains(route.url.as_str())).collect();
			if mode == transfer::AttemptMode::Recovery && !remaining.is_empty() {
				tracing::info!(?family, expected_sha1 = integrity.sha1.as_deref(), expected_bytes = integrity.size,
					previous_failures = attempt_history.len(), "Minecraft file recovery: fresh connection pools and full GETs (final round)");
			}
			for (index, route) in remaining.iter().enumerate() {
				// The final round must try every non-terminal route, not repeatedly select one cooling source.
				let has_alternative = mode != transfer::AttemptMode::Recovery && index + 1 < remaining.len();
				let mut observation = match self.admit(route, family, &scope, has_alternative).await {
					Ok(Some(observation)) => observation,
					Ok(None) => continue,
					Err(failure) => return Err(failure.error),
				};
				let alternative = AtomicU64::new(routes.iter().filter(|other| other.url != route.url && !terminal.contains(other.url.as_str()))
					.filter_map(|other| self.health().expected_rate(family, &other.authority(), &scope))
					.fold(0.0_f64, f64::max) as u64);
				let result = {
					let alternative_rate = (mode != transfer::AttemptMode::Recovery).then_some(&alternative);
					let download = transfer::download(&self.transport, route, integrity, global, staging,
						progress.as_deref_mut(), alternative_rate, mode);
					let probe = async {
						if round == 0 && preference == Preference::Auto && integrity.resumable()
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
						scheduler::scheduler().observe(true, receipt.network_bytes, receipt.elapsed);
						network_bytes = network_bytes.saturating_add(receipt.network_bytes);
						return Ok(FileReceipt { file: receipt.file, mirror: route.mirror, authority: receipt.authority,
							network_bytes, resumed_bytes: receipt.resumed_bytes, elapsed: started.elapsed() });
					}
					Err(failure) => {
						attempt_history.push(format!("{} via {}: {:?}, {:?}", route.authority(), failure.authority.as_deref().unwrap_or("unknown"), mode, failure.kind));
						network_bytes = network_bytes.saturating_add(failure.network_bytes);
						self.failed(family, route, &scope, &failure);
						observation.finished = true;
						if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled) { return Err(failure.error); }
						if !failure.retryable() { terminal.insert(route.url.to_string()); }
						if let Some(delay) = failure.retry_after {
							download_step(tokio::time::sleep(delay.min(Duration::from_secs(30)))).await?;
						}
						last = Some(failure.error);
					}
				}
			}
			if terminal.len() == routes.len() { break; }
			download_step(tokio::time::sleep(Duration::from_millis(250 * (round + 1)))).await?;
		}
		let last = last.map(|error| error.to_string()).unwrap_or_else(|| "No available Minecraft source passed validation".into());
		Err(crate::ErrorKind::FSError(format!("Minecraft file download exhausted {} attempts [{}]; last failure: {last}", attempt_history.len(), attempt_history.join("; "))).into())
	}

	fn failed(&self, family: Family, route: &Route, scope: &str, failure: &Failure) {
		let authority = route.authority();
		if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled | FailureKind::NotFound) {
			self.health().abandon(family, &authority, scope);
			return;
		}
		if failure.kind == FailureKind::Policy {
			self.health().abandon(family, &authority, scope);
		} else {
			self.health().failure(family, &authority, scope, failure.kind, failure.retry_after);
			if let Some(actual) = failure.authority.as_deref().filter(|actual| *actual != authority) {
				self.health().node_failure(family, actual, scope, failure.kind, failure.retry_after);
			}
			scheduler::scheduler().observe(false, 0, Duration::ZERO);
		}
		let mut notices = self.notices.lock();
		if notices.len() < 256 && notices.insert((family, authority.clone(), failure.kind)) {
			tracing::info!(?family, host = authority, actual_host = failure.authority.as_deref(), reason = ?failure.kind,
				detail = %failure.error, source_cooldown = failure.kind != FailureKind::Policy,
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
			let lease = self.transport.send(route, headers, global).await?;
			let range = lease.response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
			let expected = format!("bytes 0-{end}/{total}");
			if lease.response.status() != reqwest::StatusCode::PARTIAL_CONTENT || range != Some(expected.as_str())
				|| lease.response.headers().contains_key(reqwest::header::CONTENT_ENCODING) {
				return Err(Failure::new(FailureKind::Protocol, "Source does not support a matching identity probe range"));
			}
			let authority = lease.response.url().host_str().unwrap_or_default().to_owned();
			let transport::ResponseLease { response, _budget, .. } = lease;
			let mut body = response.bytes_stream();
			let mut bytes = 0_u64;
			while let Some(chunk) = body.next().await {
				bytes += chunk.map_err(|_| Failure::new(FailureKind::Network, "Probe stream failed"))?.len() as u64;
				if bytes > end + 1 { return Err(Failure::new(FailureKind::Protocol, "Probe exceeded range")); }
			}
			if bytes != end + 1 { return Err(Failure::new(FailureKind::Protocol, "Probe was truncated")); }
			drop(_budget);
			Ok((authority, bytes))
		};
		let (sample, elapsed) = network_step(Duration::from_secs(5), sample).await.map_err(Failure::cancelled)?
			.ok_or_else(|| Failure::new(FailureKind::Network, "Probe timed out"))?;
		let (authority, bytes) = sample?;
		self.health().success_since(family, &route.authority(), &authority, &scope, bytes, elapsed, observation.started);
		observation.finished = true;
		Ok(bytes as f64 / elapsed.as_secs_f64().max(0.001))
	}

	async fn metadata_attempt<T: DeserializeOwned + Send>(&self, route: &Route, family: Family, sha1: Option<&str>,
		validator: &(dyn Fn(&T) -> bool + Send + Sync), global: &FetchSemaphore, scope: &str,
	) -> Result<metadata::MetadataReceipt<T>, Failure> {
		let Some(mut observation) = self.admit(route, family, scope, false).await? else { unreachable!() };
		let result = metadata::read(&self.transport, route, sha1, validator, global).await;
		match &result {
			Ok(receipt) => self.health().success_since(family, &route.authority(), &receipt.authority, scope, receipt.bytes, receipt.elapsed, observation.started),
			Err(failure) => self.failed(family, route, scope, failure),
		}
		observation.finished = true;
		result
	}

	pub async fn json<T: DeserializeOwned + Send>(&self, original: &str, family: Family, sha1: Option<&str>,
		preference: Preference, global: &FetchSemaphore, validator: &(dyn Fn(&T) -> bool + Send + Sync),
	) -> crate::Result<T> {
		let integrity = Integrity { sha1: sha1.map(str::to_string), size: None, kind: ContentKind::Json };
		let routes = self.candidates(original, family, &integrity, preference)?;
		let scope = self.transport.scope();
		let read = |route| self.metadata_attempt(route, family, sha1, validator, global, &scope);
		let mut last = None;
		let mut first_untried = 0;
		if routes.len() > 1 {
			let primary = read(&routes[0]);
			tokio::pin!(primary);
			let early = tokio::select! {
				result = &mut primary => Some(result),
				_ = download_step(tokio::time::sleep(Duration::from_secs(2))) => None,
			};
			if let Some(result) = early {
				match result {
					Ok(receipt) => return Ok(receipt.value),
					Err(failure) => { if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled) { return Err(failure.error); } last = Some(failure.error); }
				}
				first_untried = 1;
			} else {
				let secondary = read(&routes[1]);
				tokio::pin!(secondary);
				let (first, winner) = tokio::select! { result = &mut primary => (result, 0), result = &mut secondary => (result, 1) };
				match first {
					Ok(receipt) => return Ok(receipt.value),
					Err(failure) => { if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled) { return Err(failure.error); } }
				}
				let other = if winner == 0 { secondary.await } else { primary.await };
				match other {
					Ok(receipt) => return Ok(receipt.value),
					Err(failure) => { if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled) { return Err(failure.error); } last = Some(failure.error); }
				}
				first_untried = 2;
			}
		}
		for route in routes.iter().skip(first_untried) {
			for attempt in 0..2 {
				match read(route).await {
					Ok(receipt) => return Ok(receipt.value),
					Err(failure) => {
						if matches!(failure.kind, FailureKind::Local | FailureKind::Cancelled) { return Err(failure.error); }
						let retry = failure.retryable();
						let delay = failure.retry_after.unwrap_or(Duration::from_millis(300)).min(Duration::from_secs(30));
						last = Some(failure.error);
						if !retry || attempt == 1 { break; }
						download_step(tokio::time::sleep(delay)).await?;
					}
				}
			}
		}
		Err(last.unwrap_or_else(|| crate::ErrorKind::FSError("No Minecraft metadata source passed validation".into()).into()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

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
