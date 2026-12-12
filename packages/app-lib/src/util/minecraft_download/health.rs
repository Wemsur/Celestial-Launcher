use super::types::{FailureKind, Family, Preference, Route};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;

const TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const MAX_ENTRIES: usize = 256;
const MAX_FILE_BYTES: u64 = 256 * 1024;
static SAVE_LOCK: LazyLock<Arc<tokio::sync::Mutex<()>>> = LazyLock::new(|| Arc::new(tokio::sync::Mutex::new(())));

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
struct Key {
	family: Family,
	authority: String,
	scope: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Record {
	updated: u64,
	last_failure: u64,
	blocked_until: u64,
	failures: u32,
	rate: Option<f64>,
	#[serde(skip)]
	probe: Option<Instant>,
	#[serde(skip)]
	active: u32,
}

#[derive(Debug, Deserialize, Serialize)]
struct Disk {
	version: u8,
	entries: Vec<(Key, Record)>,
}

/// A bounded, credential-free history of complete-transfer throughput and failures.
#[derive(Debug, Default)]
pub(crate) struct Health {
	entries: Mutex<HashMap<Key, Record>>,
}

pub(super) fn now_ms() -> u64 {
	SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis().min(u64::MAX as u128) as u64
}

fn valid_authority(authority: &str) -> bool {
	!authority.is_empty() && authority.len() <= 253 && authority.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']'))
}

fn key(family: Family, authority: &str, scope: &str) -> Option<Key> {
	valid_authority(authority).then(|| Key {
		family,
		authority: authority.to_ascii_lowercase(),
		scope: sha1_smol::Sha1::from(scope.as_bytes()).digest().to_string(),
	})
}

fn prune(entries: &mut HashMap<Key, Record>, now: u64) {
	entries.retain(|_, record| record.updated <= now && now - record.updated <= TTL_MS);
	while entries.len() > MAX_ENTRIES {
		let oldest = entries.iter().min_by_key(|(_, record)| record.updated).map(|(key, _)| key.clone());
		if let Some(oldest) = oldest { entries.remove(&oldest); } else { break; }
	}
}

impl Health {
	pub(crate) fn rank(&self, routes: &mut [Route], pref: Preference, family: Family, scope: &str) {
		let now = now_ms();
		let mut entries = self.entries.lock();
		prune(&mut entries, now);
		let record = |route: &Route| key(family, &route.authority(), scope).and_then(|key| entries.get(&key));
		let unavailable = |route: &Route| record(route).is_some_and(|entry| entry.blocked_until > now || entry.probe.is_some());
		let official_rate = routes.iter().find(|route| !route.mirror && !unavailable(route)).and_then(|route| record(route)).and_then(|entry| entry.rate);
		let fastest = if pref == Preference::Auto {
			official_rate.and_then(|baseline| routes.iter().filter(|route| !unavailable(route)).filter_map(|route| {
				let rate = record(route)?.rate?;
				(rate > baseline * 1.15).then(|| (route.authority(), rate))
			}).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(authority, _)| authority))
		} else { None };
		routes.sort_by_key(|route| {
			let preference = match pref {
				Preference::MirrorFirst => !route.mirror,
				Preference::OfficialFirst => route.mirror,
				Preference::Auto => fastest.as_ref().map_or(route.mirror, |best| route.authority() != *best),
			};
			let probe_due = pref == Preference::Auto && record(route).is_some_and(|entry| entry.failures > 0 && entry.blocked_until <= now && entry.probe.is_none());
			(unavailable(route), !probe_due, preference)
		});
	}

	/// Each admitted attempt must finish with exactly one success, failure, or abandon.
	pub(crate) fn begin(&self, family: Family, authority: &str, scope: &str, has_alternative: bool) -> bool {
		self.begin_at(family, authority, scope, has_alternative, now_ms(), Instant::now())
	}

	fn begin_at(&self, family: Family, authority: &str, scope: &str, has_alternative: bool, now: u64, instant: Instant) -> bool {
		let Some(key) = key(family, authority, scope) else { return true; };
		let mut entries = self.entries.lock();
		prune(&mut entries, now);
		let record = entries.entry(key).or_default();
		record.updated = now;
		// Health may prefer another route, but must not block the last fallback behind older transfers.
		let allowed = if record.failures == 0 || !has_alternative {
			true
		} else if record.probe.is_some() || record.active > 0 || (has_alternative && record.blocked_until > now) {
			false
		} else {
			record.probe = Some(instant);
			true
		};
		if allowed { record.active = record.active.saturating_add(1); }
		prune(&mut entries, now);
		allowed
	}

	#[cfg(test)]
	pub(crate) fn success(&self, family: Family, origin: &str, actual: &str, scope: &str, bytes: u64, elapsed: Duration) {
		self.success_since(family, origin, actual, scope, bytes, elapsed, now_ms().saturating_sub(elapsed.as_millis().min(u64::MAX as u128) as u64));
	}

	pub(crate) fn success_since(&self, family: Family, origin: &str, actual: &str, scope: &str, bytes: u64, elapsed: Duration, started: u64) {
		let now = now_ms();
		let sample = (bytes > 0 && !elapsed.is_zero()).then(|| bytes as f64 / elapsed.as_secs_f64());
		let mut entries = self.entries.lock();
		prune(&mut entries, now);
		for authority in [Some(origin), (actual != origin).then_some(actual)].into_iter().flatten() {
			let Some(key) = key(family, authority, scope) else { continue; };
			let record = entries.entry(key).or_default();
			record.updated = now;
			if started > record.last_failure {
				record.failures = 0;
				record.blocked_until = 0;
			}
			if authority == origin {
				record.active = record.active.saturating_sub(1);
				if record.active == 0 { record.probe = None; }
			}
			if let Some(rate) = sample.filter(|rate| rate.is_finite()) {
				record.rate = Some(record.rate.map_or(rate, |old| old * 0.7 + rate * 0.3));
			}
		}
		prune(&mut entries, now);
	}

	pub(crate) fn failure(&self, family: Family, authority: &str, scope: &str, kind: FailureKind, retry_after: Option<Duration>) {
		if matches!(kind, FailureKind::Local | FailureKind::Cancelled) {
			self.abandon(family, authority, scope);
			return;
		}
		self.failure_at(family, authority, scope, kind, retry_after, now_ms());
	}

	fn failure_at(&self, family: Family, authority: &str, scope: &str, kind: FailureKind, retry_after: Option<Duration>, now: u64) {
		self.record_failure(family, authority, scope, kind, retry_after, now, true);
	}

	pub(crate) fn node_cooling(&self, family: Family, authority: &str, scope: &str) -> bool {
		let Some(key) = key(family, authority, scope) else { return false; };
		let now = now_ms();
		self.entries.lock().get(&key).is_some_and(|record| record.updated <= now && now - record.updated <= TTL_MS && record.blocked_until > now)
	}

	pub(crate) fn node_failure(&self, family: Family, authority: &str, scope: &str, kind: FailureKind, retry_after: Option<Duration>) {
		self.record_failure(family, authority, scope, kind, retry_after, now_ms(), false);
	}

	fn record_failure(&self, family: Family, authority: &str, scope: &str, kind: FailureKind, retry_after: Option<Duration>, now: u64, admitted: bool) {
		let Some(key) = key(family, authority, scope) else { return; };
		let mut entries = self.entries.lock();
		prune(&mut entries, now);
		let record = entries.entry(key).or_default();
		record.updated = now;
		record.last_failure = now;
		record.failures = record.failures.saturating_add(1).min(16);
		let backoff = if matches!(kind, FailureKind::Integrity | FailureKind::Rejected) { 300 } else { (5_u64 << record.failures.min(5)).min(120) };
		let delay = retry_after.unwrap_or_default().max(Duration::from_secs(backoff)).min(Duration::from_secs(300));
		record.blocked_until = now.saturating_add(delay.as_millis() as u64);
		if admitted {
			record.active = record.active.saturating_sub(1);
			if record.active == 0 { record.probe = None; }
		}
		prune(&mut entries, now);
	}

	pub(crate) fn abandon(&self, family: Family, authority: &str, scope: &str) {
		let Some(key) = key(family, authority, scope) else { return; };
		if let Some(record) = self.entries.lock().get_mut(&key) {
			record.active = record.active.saturating_sub(1);
			if record.active == 0 { record.probe = None; }
		}
	}

	pub(crate) fn expected_rate(&self, family: Family, authority: &str, scope: &str) -> Option<f64> {
		let key = key(family, authority, scope)?;
		let now = now_ms();
		self.entries.lock().get(&key).filter(|record| record.updated <= now && now - record.updated <= TTL_MS && record.blocked_until <= now).and_then(|record| record.rate)
	}

	pub(crate) async fn load(path: &Path) -> Self {
		let health = Self::default();
		let Ok(file) = tokio::fs::File::open(path).await else { return health; };
		let Ok(metadata) = file.metadata().await else { return health; };
		if metadata.len() > MAX_FILE_BYTES { return health; }
		let mut bytes = Vec::new();
		if file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).await.is_err() || bytes.len() as u64 > MAX_FILE_BYTES { return health; }
		let Ok(disk) = serde_json::from_slice::<Disk>(&bytes) else { return health; };
		if disk.version != 1 || disk.entries.len() > MAX_ENTRIES { return health; }
		let now = now_ms();
		{
			let mut entries = health.entries.lock();
			for (key, mut record) in disk.entries {
				if !valid_authority(&key.authority) || key.scope.len() != 40 || !key.scope.bytes().all(|byte| byte.is_ascii_hexdigit()) || record.updated > now || record.last_failure > now { continue; }
				record.failures = record.failures.min(16);
				record.blocked_until = record.blocked_until.min(now.saturating_add(300_000));
				record.rate = record.rate.filter(|rate| rate.is_finite() && *rate > 0.0);
				entries.insert(key, record);
			}
			prune(&mut entries, now);
		}
		health
	}

	/// Serializes snapshots after acquiring the process-wide writer lock.
	pub(crate) async fn save(&self, path: &Path) -> crate::Result<()> {
		let writer = SAVE_LOCK.clone().lock_owned().await;
		let bytes = {
			let mut entries = self.entries.lock();
			prune(&mut entries, now_ms());
			serde_json::to_vec(&Disk { version: 1, entries: entries.iter().map(|(key, record)| (key.clone(), record.clone())).collect() })
				.map_err(|error| crate::ErrorKind::FSError(format!("Cannot encode download health: {error}")))?
		};
		if bytes.len() as u64 > MAX_FILE_BYTES { return Err(crate::ErrorKind::FSError("Download health exceeds size limit".into()).into()); }
		let path = path.to_path_buf();
		tokio::task::spawn_blocking(move || -> std::io::Result<()> {
			let _writer = writer;
			use std::io::Write;
			let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
			std::fs::create_dir_all(parent)?;
			let mut file = tempfile::NamedTempFile::new_in(parent)?;
			file.write_all(&bytes)?;
			file.as_file().sync_all()?;
			file.persist(&path).map_err(|error| error.error)?;
			Ok(())
		}).await.map_err(|error| crate::ErrorKind::FSError(format!("Cannot join health writer: {error}")))?
			.map_err(|error| crate::ErrorKind::FSError(format!("Cannot save download health: {error}")))?;
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use reqwest::Url;

	fn routes() -> Vec<Route> {
		vec![Route { url: Url::parse("https://official.test/a").unwrap(), mirror: false, delegate: false }, Route { url: Url::parse("https://mirror.test/a").unwrap(), mirror: true, delegate: true }]
	}

	#[test]
	fn ranking_honors_health_and_preference() {
		let health = Health::default();
		let mut routes = routes();
		health.rank(&mut routes, Preference::Auto, Family::Asset, "scope");
		assert!(!routes[0].mirror);
		health.success(Family::Asset, "official.test", "official.test", "scope", 100, Duration::from_secs(1));
		health.success(Family::Asset, "mirror.test", "mirror.test", "scope", 1000, Duration::from_secs(1));
		health.rank(&mut routes, Preference::Auto, Family::Asset, "scope");
		assert!(routes[0].mirror);
		health.rank(&mut routes, Preference::OfficialFirst, Family::Asset, "scope");
		assert!(!routes[0].mirror);
		health.failure(Family::Asset, "official.test", "scope", FailureKind::RateLimited, None);
		health.rank(&mut routes, Preference::OfficialFirst, Family::Asset, "scope");
		assert!(routes[0].mirror);
	}

	#[test]
	fn cooldown_has_single_finite_probe_and_scope_isolation() {
		let health = Health::default();
		let now = now_ms();
		let instant = Instant::now();
		health.failure_at(Family::Asset, "official.test", "one", FailureKind::Network, None, now);
		assert!(!health.begin_at(Family::Asset, "official.test", "one", true, now + 1, instant));
		assert!(health.begin_at(Family::Asset, "official.test", "two", true, now + 1, instant));
		assert!(health.begin_at(Family::Library, "official.test", "one", true, now + 1, instant));
		assert!(health.begin_at(Family::Asset, "official.test", "one", true, now + 120_001, instant));
		assert!(!health.begin_at(Family::Asset, "official.test", "one", true, now + 120_002, instant));
		assert!(!health.begin_at(Family::Asset, "official.test", "one", true, now + 181_001, instant + Duration::from_secs(60)));
		health.abandon(Family::Asset, "official.test", "one");
		assert!(health.begin_at(Family::Asset, "official.test", "one", true, now + 181_001, instant + Duration::from_secs(60)));
	}

	#[test]
	fn sole_source_remains_available_to_concurrent_transfers() {
		let health = Health::default();
		health.failure(Family::Asset, "official.test", "one", FailureKind::Network, None);
		assert!(health.begin(Family::Asset, "official.test", "one", false));
		assert!(health.begin(Family::Asset, "official.test", "one", false));
		health.abandon(Family::Asset, "official.test", "one");
		health.abandon(Family::Asset, "official.test", "one");
		let entries = health.entries.lock();
		let record = entries.get(&key(Family::Asset, "official.test", "one").unwrap()).unwrap();
		assert_eq!(record.active, 0);
		assert!(record.probe.is_none());
	}

	#[test]
	fn late_success_does_not_erase_new_failure() {
		let health = Health::default();
		health.failure(Family::Asset, "official.test", "scope", FailureKind::Integrity, None);
		health.success(Family::Asset, "official.test", "official.test", "scope", 100, Duration::from_secs(30));
		assert!(!health.begin(Family::Asset, "official.test", "scope", true));
		health.failure(Family::Asset, "official.test", "scope", FailureKind::Local, None);
		assert!(!health.begin(Family::Asset, "official.test", "scope", true));
	}

	#[tokio::test]
	async fn persistence_is_bounded_and_does_not_restore_live_probes() {
		let directory = tempfile::tempdir().unwrap();
		let path = directory.path().join("health.json");
		let health = Health::default();
		for index in 0..MAX_ENTRIES * 2 {
			health.success(Family::Asset, "cdn.test", "cdn.test", &format!("scope-{index}"), 100, Duration::from_secs(1));
		}
		assert!(health.entries.lock().len() <= MAX_ENTRIES);
		health.failure(Family::Asset, "probe.test", "scope", FailureKind::Network, None);
		assert!(health.begin(Family::Asset, "probe.test", "scope", false));
		health.save(&path).await.unwrap();
		let loaded = Health::load(&path).await;
		assert!(loaded.entries.lock().len() <= MAX_ENTRIES);
		assert!(loaded.entries.lock().values().all(|entry| entry.probe.is_none() && entry.active == 0));
		assert!(std::fs::metadata(&path).unwrap().len() <= MAX_FILE_BYTES);
		std::fs::write(&path, vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
		assert!(Health::load(&path).await.entries.lock().is_empty());
	}

	#[test]
	fn older_active_attempts_do_not_block_the_last_fallback_or_release_a_new_probe() {
		let health = Health::default();
		let now = now_ms();
		let instant = Instant::now();
		assert!(health.begin(Family::Asset, "cdn.test", "scope", true));
		assert!(health.begin(Family::Asset, "cdn.test", "scope", true));
		health.failure_at(Family::Asset, "cdn.test", "scope", FailureKind::Network, None, now);
		assert!(!health.begin_at(Family::Asset, "cdn.test", "scope", true, now + 120_001, instant));
		assert!(health.begin_at(Family::Asset, "cdn.test", "scope", false, now + 120_001, instant));
		health.abandon(Family::Asset, "cdn.test", "scope");
		health.abandon(Family::Asset, "cdn.test", "scope");
		assert!(health.begin_at(Family::Asset, "cdn.test", "scope", true, now + 120_001, instant));
		assert!(health.begin_at(Family::Asset, "cdn.test", "scope", false, now + 120_001, instant));
		health.abandon(Family::Asset, "cdn.test", "scope");
		assert!(!health.begin_at(Family::Asset, "cdn.test", "scope", true, now + 120_002, instant));
		health.abandon(Family::Asset, "cdn.test", "scope");
		assert!(health.begin_at(Family::Asset, "cdn.test", "scope", true, now + 120_002, instant));
	}

	#[test]
	fn keys_never_contain_raw_scope_or_credentials() {
		let scope = "https://private.test/path?token=secret";
		let key = key(Family::Asset, "cdn.test", scope).unwrap();
		assert_eq!(key.scope.len(), 40);
		assert!(!serde_json::to_string(&key).unwrap().contains("secret"));
		assert!(super::key(Family::Asset, scope, "scope").is_none());
	}
}
