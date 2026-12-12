//! Bounded, validated JSON reads. Candidate selection and retries belong to the engine.

use super::transport::{RequestContext, Transport};
use super::types::{Failure, FailureKind, Route};
use crate::install::control::download_step;
use crate::util::fetch::FetchSemaphore;
use reqwest::header::{
	ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_TYPE, ETAG, HeaderMap,
	HeaderValue, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED,
};
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 64;
const MAX_VALIDATOR_BYTES: usize = 16 * 1024;
const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct MetadataReceipt<T> {
	pub value: T,
	pub authority: String,
	pub bytes: u64,
	pub elapsed: Duration,
}

#[derive(Clone, Default)]
struct Validators {
	etag: Option<HeaderValue>,
	last_modified: Option<HeaderValue>,
}

impl Validators {
	fn from_headers(headers: &HeaderMap) -> Self {
		Self {
			etag: headers.get(ETAG).cloned(),
			last_modified: headers.get(LAST_MODIFIED).cloned(),
		}
	}

	fn bytes(&self) -> usize {
		self.etag.as_ref().map_or(0, |value| value.as_bytes().len())
			+ self.last_modified.as_ref().map_or(0, |value| value.as_bytes().len())
	}

	fn apply(&self, headers: &mut HeaderMap) {
		if let Some(value) = &self.etag {
			headers.insert(IF_NONE_MATCH, value.clone());
		}
		if let Some(value) = &self.last_modified {
			headers.insert(IF_MODIFIED_SINCE, value.clone());
		}
	}

	fn conditional(&self) -> bool {
		self.etag.is_some() || self.last_modified.is_some()
	}

	fn refreshed(&self, headers: &HeaderMap) -> Self {
		Self {
			etag: headers.get(ETAG).cloned().or_else(|| self.etag.clone()),
			last_modified: headers.get(LAST_MODIFIED).cloned().or_else(|| self.last_modified.clone()),
		}
	}
}

struct CacheEntry {
	body: Arc<[u8]>,
	validators: Validators,
	stored_at: Instant,
}

impl CacheEntry {
	fn bytes(&self, key: &str) -> usize {
		self.body.len() + self.validators.bytes() + key.len()
	}
}

struct Snapshot {
	entry: Option<Arc<CacheEntry>>,
	revision: u64,
}

#[derive(Default)]
struct Cache {
	entries: VecDeque<(String, Arc<CacheEntry>)>,
	bytes: usize,
	revision: u64,
}

impl Cache {
	fn expire(&mut self, now: Instant) {
		let previous_len = self.entries.len();
		self.entries.retain(|(_, entry)| now.saturating_duration_since(entry.stored_at) < CACHE_TTL);
		if self.entries.len() != previous_len {
			self.bytes = self.entries.iter().map(|(key, entry)| entry.bytes(key)).sum();
			self.revision = self.revision.wrapping_add(1);
		}
	}

	fn snapshot(&mut self, key: &str, now: Instant) -> Snapshot {
		self.expire(now);
		let entry = self.entries.iter().position(|(stored_key, _)| stored_key == key)
			.and_then(|index| self.entries.remove(index));
		let cached = entry.as_ref().map(|(_, entry)| entry.clone());
		if let Some(entry) = entry {
			self.entries.push_back(entry);
		}
		Snapshot { entry: cached, revision: self.revision }
	}

	fn store(&mut self, key: String, snapshot: &Snapshot, entry: CacheEntry, now: Instant) {
		self.expire(now);
		let index = self.entries.iter().position(|(stored_key, _)| stored_key == &key);
		// Compare-and-swap implements conservative first-valid-wins. An old request
		// cannot replace a response committed since its snapshot. For cache misses,
		// any intervening mutation also blocks insertion (including eviction/expiry).
		let unchanged = match (&snapshot.entry, index) {
			(Some(expected), Some(index)) => Arc::ptr_eq(expected, &self.entries[index].1),
			(None, None) => self.revision == snapshot.revision,
			_ => false,
		};
		let bytes = entry.bytes(&key);
		if !unchanged || entry.body.len() > MAX_BODY_BYTES
			|| entry.validators.bytes() > MAX_VALIDATOR_BYTES || bytes > MAX_CACHE_BYTES
		{
			return;
		}
		if let Some(index) = index {
			if let Some((old_key, old_entry)) = self.entries.remove(index) {
				self.bytes -= old_entry.bytes(&old_key);
			}
		}
		while self.entries.len() >= MAX_CACHE_ENTRIES || self.bytes + bytes > MAX_CACHE_BYTES {
			let Some((old_key, old_entry)) = self.entries.pop_front() else { break };
			self.bytes -= old_entry.bytes(&old_key);
		}
		self.bytes += bytes;
		self.entries.push_back((key, Arc::new(entry)));
		self.revision = self.revision.wrapping_add(1);
	}
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache::default()));

fn failure(kind: FailureKind, authority: &str, message: &str) -> Failure {
	let mut failure = Failure::new(kind, message);
	failure.authority = Some(authority.to_owned());
	failure
}

fn expected_sha1(sha1: Option<&str>, authority: &str) -> Result<Option<String>, Failure> {
	sha1.map(|value| {
		if value.len() != 40 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
			return Err(failure(FailureKind::Integrity, authority, "invalid metadata SHA-1"));
		}
		Ok(value.to_ascii_lowercase())
	}).transpose()
}

fn resource_key(url: &str, sha1: Option<&str>, scope: &str) -> String {
	let mut hash = sha1_smol::Sha1::new();
	// Frame every component, so separators in URLs/scopes cannot alias identities.
	for component in [url, sha1.unwrap_or_default(), scope] {
		hash.update(&(component.len() as u64).to_be_bytes());
		hash.update(component.as_bytes());
	}
	hash.hexdigest()
}

fn append_limited(body: &mut Vec<u8>, chunk: &[u8], limit: usize, authority: &str) -> Result<(), Failure> {
	let Some(length) = body.len().checked_add(chunk.len()).filter(|length| *length <= limit) else {
		return Err(failure(FailureKind::Integrity, authority, "metadata exceeds body size limit"));
	};
	if length > body.capacity() {
		// Never let Vec's geometric growth reserve beyond the raw body limit.
		let capacity = length.max(body.capacity().saturating_mul(2)).min(limit);
		body.try_reserve_exact(capacity - body.len())
			.map_err(|_| failure(FailureKind::Local, authority, "cannot allocate metadata body"))?;
	}
	body.extend_from_slice(chunk);
	Ok(())
}

fn validated<T: DeserializeOwned>(
	body: &[u8],
	sha1: Option<&str>,
	validator: &(dyn Fn(&T) -> bool + Send + Sync),
	authority: &str,
) -> Result<T, Failure> {
	if body.len() > MAX_BODY_BYTES {
		return Err(failure(FailureKind::Integrity, authority, "metadata exceeds body size limit"));
	}
	if let Some(expected) = sha1 {
		if sha1_smol::Sha1::from(body).hexdigest() != expected {
			return Err(failure(FailureKind::Integrity, authority, "metadata SHA-1 mismatch"));
		}
	}
	// Do not attach serde's error: it can include response data. Shape validation
	// (including empty objects) is deliberately owned by the caller's validator.
	let value = serde_json::from_slice::<T>(body)
		.map_err(|_| failure(FailureKind::Integrity, authority, "metadata is not valid JSON"))?;
	if !validator(&value) {
		return Err(failure(FailureKind::Integrity, authority, "metadata validation failed"));
	}
	Ok(value)
}

pub async fn read<T: DeserializeOwned>(
	transport: &Transport,
	route: &Route,
	sha1: Option<&str>,
	validator: &(dyn Fn(&T) -> bool + Send + Sync),
	global: &FetchSemaphore,
	context: &RequestContext<'_>,
	fresh_pool: bool,
) -> Result<MetadataReceipt<T>, Failure> {
	let authority = route.authority();
	let sha1 = expected_sha1(sha1, &authority)?;
	let key = resource_key(route.url.as_str(), sha1.as_deref(), &transport.scope());
	let snapshot = {
		let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
		cache.snapshot(&key, Instant::now())
	};
	let mut headers = HeaderMap::new();
	headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
	headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
	if !fresh_pool {
		if let Some(entry) = &snapshot.entry {
			entry.validators.apply(&mut headers);
		}
	}

	let mut lease = transport.send_with_pool(route, headers, global, fresh_pool, context).await?;
	let authority = lease.response.url().host_str().unwrap_or_default().to_ascii_lowercase();
	let mut active = Duration::ZERO;
	let mut network_bytes = 0;
	let (body, validators) = if lease.response.status() == StatusCode::NOT_MODIFIED {
		let entry = snapshot.entry.as_ref().filter(|entry| !fresh_pool && entry.validators.conditional())
			.ok_or_else(|| failure(FailureKind::Integrity, &authority, "metadata 304 has no validated conditional entry"))?;
		(entry.body.clone(), entry.validators.refreshed(lease.response.headers()))
	} else {
		// Transport owns non-2xx/304 status handling; retain a defensive check without retrying.
		if lease.response.status() != StatusCode::OK {
			return Err(failure(FailureKind::Protocol, &authority, "unexpected metadata HTTP status"));
		}
		if lease.response.content_length().is_some_and(|length| length > MAX_BODY_BYTES as u64) {
			return Err(failure(FailureKind::Integrity, &authority, "metadata exceeds body size limit"));
		}
		if lease.response.headers().get_all(CONTENT_ENCODING).iter().any(|value| !value.as_bytes().eq_ignore_ascii_case(b"identity")) {
			return Err(failure(FailureKind::Integrity, &authority, "encoded metadata is not supported"));
		}
		if lease.response.headers().get(CONTENT_TYPE).and_then(|value| value.to_str().ok())
			.is_some_and(|value| matches!(value.split(';').next().unwrap_or_default().trim().to_ascii_lowercase().as_str(), "text/html" | "application/xhtml+xml"))
		{
			return Err(failure(FailureKind::Integrity, &authority, "metadata response is HTML"));
		}
		let validators = Validators::from_headers(lease.response.headers());
		let mut body = Vec::new();
		loop {
			let remaining = Duration::from_secs(90).saturating_sub(active).min(IDLE_TIMEOUT);
			let (chunk, elapsed) = crate::install::control::network_step(remaining, lease.response.chunk())
				.await.map_err(Failure::cancelled)?
				.ok_or_else(|| failure(FailureKind::Slow, &authority, "metadata active read timeout"))?;
			active = active.saturating_add(elapsed);
			let chunk = chunk.map_err(|error| transport.body_failure(&error, &authority))?;
			let Some(chunk) = chunk else { break };
			network_bytes += chunk.len() as u64;
			append_limited(&mut body, &chunk, MAX_BODY_BYTES, &authority)?;
		}
		(Arc::<[u8]>::from(body), validators)
	};
	let value = validated(&body, sha1.as_deref(), validator, &authority)?;
	// Check cancellation again before publishing validated data to shared state.
	download_step(async {}).await.map_err(Failure::cancelled)?;
	let elapsed = lease.elapsed.saturating_add(active);
	let bytes = network_bytes;
	{
		let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
		let now = Instant::now();
		cache.store(key, &snapshot, CacheEntry { body, validators, stored_at: now }, now);
	}
	// The lease (including its budget guard) stays alive through the entire body.
	drop(lease);
	Ok(MetadataReceipt { value, authority, bytes, elapsed })
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::Value;

	fn object_with_id(value: &Value) -> bool {
		value.get("id").and_then(Value::as_str).is_some_and(|id| !id.is_empty())
	}

	fn entry(body: &[u8], now: Instant) -> CacheEntry {
		CacheEntry { body: Arc::from(body), validators: Validators::default(), stored_at: now }
	}

	#[test]
	fn rejects_invalid_json_and_invalid_shape() {
		for body in [b"<html>error</html>".as_slice(), b"{}", b"", b"null"] {
			let error = validated::<Value>(body, None, &object_with_id, "example.invalid").unwrap_err();
			assert_eq!(error.kind, FailureKind::Integrity);
		}
		assert!(validated::<Value>(br#"{"id":"release"}"#, None, &object_with_id, "example.invalid").is_ok());
	}

	#[test]
	fn checks_raw_sha1_before_parsing() {
		let body = br#"{"id":"release"}"#;
		let hash = sha1_smol::Sha1::from(body.as_slice()).hexdigest();
		let normalized = expected_sha1(Some(&hash.to_ascii_uppercase()), "example.invalid").unwrap();
		assert!(validated::<Value>(body, normalized.as_deref(), &object_with_id, "example.invalid").is_ok());
		assert!(validated::<Value>(body, Some("0000000000000000000000000000000000000000"), &object_with_id, "example.invalid").is_err());
		assert!(expected_sha1(Some("bad"), "example.invalid").is_err());
		assert!(expected_sha1(Some("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz"), "example.invalid").is_err());
	}

	#[test]
	fn body_limit_is_checked_before_append() {
		let mut body = Vec::new();
		append_limited(&mut body, b"1234", 4, "example.invalid").unwrap();
		assert!(append_limited(&mut body, b"5", 4, "example.invalid").is_err());
		assert_eq!(body, b"1234");
	}

	#[test]
	fn cache_identity_includes_query_hash_and_scope() {
		let base = resource_key("https://example.invalid/meta?q=one", None, "scope-a");
		assert_ne!(base, resource_key("https://example.invalid/meta?q=two", None, "scope-a"));
		assert_ne!(base, resource_key("https://example.invalid/meta?q=one", Some("hash"), "scope-a"));
		assert_ne!(base, resource_key("https://example.invalid/meta?q=one", None, "scope-b"));
		assert_ne!(resource_key("a", Some("bc"), "d"), resource_key("ab", Some("c"), "d"));
	}

	#[test]
	fn stale_concurrent_response_cannot_replace_first_valid() {
		let mut cache = Cache::default();
		let now = Instant::now();
		let first = cache.snapshot("key", now);
		let old = cache.snapshot("key", now);
		cache.store("key".into(), &first, entry(b"first", now), now);
		cache.store("key".into(), &old, entry(b"old", now), now);
		let existing = cache.snapshot("key", now);
		assert_eq!(existing.entry.as_ref().unwrap().body.as_ref(), b"first");
		let concurrent = cache.snapshot("key", now);
		cache.store("key".into(), &existing, entry(b"new", now), now);
		cache.store("key".into(), &concurrent, entry(b"stale", now), now);
		assert_eq!(cache.snapshot("key", now).entry.unwrap().body.as_ref(), b"new");
	}

	#[test]
	fn cache_count_ttl_and_accounting_are_bounded() {
		let mut cache = Cache::default();
		let now = Instant::now();
		for number in 0..=MAX_CACHE_ENTRIES {
			let key = number.to_string();
			let snapshot = cache.snapshot(&key, now);
			cache.store(key, &snapshot, entry(b"{}", now), now);
		}
		assert_eq!(cache.entries.len(), MAX_CACHE_ENTRIES);
		assert!(cache.snapshot("0", now).entry.is_none());
		assert!(cache.bytes <= MAX_CACHE_BYTES);
		assert_eq!(cache.bytes, cache.entries.iter().map(|(key, entry)| entry.bytes(key)).sum::<usize>());
		cache.expire(now + CACHE_TTL);
		assert!(cache.entries.is_empty());
		assert_eq!(cache.bytes, 0);
	}

	#[test]
	fn conditional_headers_are_restricted() {
		let validators = Validators {
			etag: Some(HeaderValue::from_static("\"version\"")),
			last_modified: Some(HeaderValue::from_static("Mon, 01 Jan 2024 00:00:00 GMT")),
		};
		let mut headers = HeaderMap::new();
		validators.apply(&mut headers);
		assert_eq!(headers.len(), 2);
		assert!(headers.contains_key(IF_NONE_MATCH));
		assert!(headers.contains_key(IF_MODIFIED_SINCE));
	}
}
