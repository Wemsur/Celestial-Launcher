//! Policy-checked GET transport. No body reads, health observations or retries live here.
//!
//! Direct connections are DNS-pinned; configured proxies retain their own remote DNS.
//! BMCL delegation requires a trusted candidate and an unchanged proxy policy.
//! Local public-address checks do not prove where a proxy resolves a destination.
use super::scheduler::{BudgetGuard, scheduler};
use super::types::{Failure, FailureKind, Family, Route};
use super::health::Health;
use crate::install::control::network_step;
use crate::util::fetch::{FetchSemaphore, reqwest_download_client_builder};
use parking_lot::Mutex;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ACCEPT_ENCODING, HeaderMap, HeaderValue, LOCATION, RETRY_AFTER};
use reqwest::{Client, StatusCode, Url};
use std::collections::{HashMap, hash_map::RandomState};
use std::error::Error as StdError;
use std::hash::{BuildHasher, Hash, Hasher};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::Mutex as AsyncMutex;

const HEADER_TIMEOUT: Duration = Duration::from_secs(20);
const DNS_TTL: Duration = Duration::from_secs(60);
const H1_TTL: Duration = Duration::from_secs(300);
const POOL_IDLE: Duration = Duration::from_secs(30);
const MAX_AUTHORITIES: usize = 128;
const MAX_ADDRESSES: usize = 64;
const MAX_REDIRECTS: usize = 5;
const MAX_LOCATION: usize = 8 * 1024;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Transport {
	entries: Mutex<HashMap<String, Arc<Authority>>>,
	// RandomState's process-local key prevents a scope from being a reusable hash
	// of a low-entropy proxy password. Neither keys nor raw settings are exposed.
	hash_key: RandomState,
}

impl std::fmt::Debug for Transport {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		// reqwest Client's Debug can include its proxy matcher. Never delegate
		// Debug to a cached client or expose policy configuration through it.
		formatter.debug_struct("Transport").field("authorities", &self.entries.lock().len()).finish_non_exhaustive()
	}
}

pub(super) struct RequestContext<'a> {
	pub health: &'a Health,
	pub family: Family,
	pub scope: &'a str,
	pub integrity_recovery_authority: Option<&'a str>,
}

impl RequestContext<'_> {
	fn check_node(&self, route: &Route, target: &Url) -> Result<(), Failure> {
		let authority = target.host_str().unwrap_or_default();
		if route.delegate && target.origin() != route.url.origin()
			&& self.integrity_recovery_authority != Some(authority)
			&& self.health.node_cooling(self.family, authority, self.scope) {
			return Err(failure(FailureKind::NodeCooling, "Delegated download node is cooling down", authority));
		}
		Ok(())
	}
}

pub struct ResponseLease<'a> {
	pub response: reqwest::Response,
	/// Time to final-hop response headers, excluding DNS/admission/redirect waits.
	pub elapsed: Duration,
	pub _budget: BudgetGuard<'a>,
}

#[derive(Debug, Default)]
struct Authority {
	client: Mutex<Option<CachedClient>>,
	h1_until: Mutex<Option<Instant>>,
	announced: AtomicBool,
	response_announced: AtomicBool,
}

impl Authority {
	async fn client_with<F>(&self, scope: &str, h1: bool, build: F) -> Result<Client, Failure>
	where F: std::future::Future<Output = Result<CachedClient, Failure>> {
		let cached = {
			let slot = self.client.lock();
			slot.as_ref().filter(|cached| cached.expires > Instant::now() && cached.scope == scope && cached.h1 == h1)
				.map(|cached| cached.client.clone())
		};
		if let Some(client) = cached { return Ok(client); }
		// DNS and pause/cancel checkpoints must never hold a process-wide authority lock.
		let created = build.await?;
		let mut slot = self.client.lock();
		if let Some(cached) = slot.as_ref().filter(|cached| cached.expires > Instant::now() && cached.scope == scope && cached.h1 == h1) {
			return Ok(cached.client.clone());
		}
		let client = created.client.clone();
		*slot = Some(created);
		Ok(client)
	}
}

#[derive(Debug)]
struct CachedClient {
	client: Client,
	expires: Instant,
	scope: String,
	h1: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum ProxyBoundary {
	Direct,
	Possible,
	Unknown,
}

#[derive(Debug)]
struct PolicySnapshot {
	scope: String,
	proxy: ProxyBoundary,
}

impl Transport {
	/// An opaque policy identity; proxy endpoints and credentials are never exposed.
	pub fn scope(&self) -> String {
		self.snapshot().scope
	}

	pub async fn send<'a>(&self, route: &Route, headers: HeaderMap, global: &'a FetchSemaphore, context: &RequestContext<'_>) -> Result<ResponseLease<'a>, Failure> {
		self.send_with_pool(route, headers, global, false, context).await
	}

	pub(super) async fn send_with_pool<'a>(&self, route: &Route, headers: HeaderMap, global: &'a FetchSemaphore, fresh_pool: bool, context: &RequestContext<'_>) -> Result<ResponseLease<'a>, Failure> {
		validate_url(&route.url)?;
		let initial = self.snapshot();
		let mut url = route.url.clone();
		url.set_fragment(None);
		let headers = safe_headers(headers);
		for redirects in 0..=MAX_REDIRECTS {
			validate_url(&url)?;
			let authority = url.host_str().unwrap_or_default().to_ascii_lowercase();
			let policy = self.snapshot();
			if policy.scope != initial.scope {
				return Err(failure(FailureKind::Policy, "Download proxy policy changed during redirect chain", &authority));
			}
			let dynamic = delegation_allowed(route, &initial, &policy);
			if !redirect_allowed(&route.url, &url, dynamic) {
				return Err(failure(FailureKind::Policy, "Download redirect requires a trusted BMCL candidate or equivalent origin", &authority));
			}
			context.check_node(route, &url)?;
			let entry = self.entry(&authority)?;
			let h1 = entry.h1_until.lock().is_some_and(|until| until > Instant::now());
			let client = if fresh_pool {
				// Isolate recovery from a stalled pool without disrupting other active transfers.
				self.build_client(&authority, &policy, h1).await?.client
			} else {
				entry.client_with(&policy.scope, h1, self.build_client(&authority, &policy, h1)).await?
			};
			let budget = scheduler().acquire(global, &authority).await?;
			if self.snapshot().scope != initial.scope {
				return Err(failure(FailureKind::Policy, "Download proxy policy changed during local admission", &authority));
			}
			context.check_node(route, &url)?;
			if !entry.announced.swap(true, Ordering::Relaxed) {
				tracing::info!(source_host = route.authority(), request_host = authority, mirror = route.mirror,
					proxy_policy = ?policy.proxy, delegated = dynamic && route.url.origin() != url.origin(),
					"Minecraft endpoint request started (first occurrence; proxy remote DNS remains proxy-controlled)");
			}
			let sent = network_step(HEADER_TIMEOUT, client.get(url.clone()).headers(headers.clone()).send())
				.await.map_err(Failure::cancelled)?;
			let (response, elapsed) = match sent {
				None => return Err(failure(FailureKind::Network, "Download response headers timed out", &authority)),
				Some((Err(error), _)) => {
					let (kind, message, downgrade) = classify_error(&error);
					if downgrade && !h1 {
						// Only a subsequent caller/engine attempt may use H1. Never
						// replay here, and never downgrade TLS/certificate failures.
						*entry.h1_until.lock() = Some(Instant::now() + H1_TTL);
					}
					return Err(failure(kind, message, &authority));
				}
				Some((Ok(response), elapsed)) => (response, elapsed),
			};
			let status = response.status();
			let announce_response = !entry.response_announced.swap(true, Ordering::Relaxed);
			if is_redirect(status) {
				if redirects == MAX_REDIRECTS {
					return Err(failure(FailureKind::Protocol, "Download redirect limit exceeded", &authority));
				}
				// response.url(), not the requested URL, is authoritative for the
				// next relative Location and for the caller's final URL.
				let next = redirect_target(response.url(), response.headers())
					.map_err(|mut rejected| {
						rejected.authority = Some(authority.clone());
						rejected
					})?;
				if !redirect_allowed(&route.url, &next, dynamic) {
					return Err(failure(FailureKind::Policy, "Download redirect requires a trusted BMCL candidate or equivalent origin", next.host_str().unwrap_or_default()));
				}
				if announce_response {
					tracing::info!(host = authority, next_host = next.host_str().unwrap_or_default(), status = status.as_u16(),
						header_ms = elapsed.as_millis() as u64, "Minecraft endpoint responded with redirect (first occurrence)");
				}
				// Release the old response AND its authority/global permits before
				// admission for the next hop; never acquire two budgets at once.
				drop(response);
				drop(budget);
				url = next;
				continue;
			}
			if announce_response {
				tracing::info!(host = authority, status = status.as_u16(), header_ms = elapsed.as_millis() as u64,
					"Minecraft endpoint response headers received (first occurrence)");
			}
			if !status.is_success() && status != StatusCode::NOT_MODIFIED && status != StatusCode::RANGE_NOT_SATISFIABLE {
				return Err(status_failure(status, response.headers(), &authority, SystemTime::now()));
			}
			return Ok(ResponseLease { response, elapsed, _budget: budget });
		}
		unreachable!("redirect loop returns at its explicit limit")
	}

	pub(super) fn body_failure(&self, error: &reqwest::Error, authority: &str) -> Failure {
		let (kind, message, downgrade) = classify_error(error);
		if downgrade {
			if let Some(entry) = self.entries.lock().get(authority) {
				*entry.h1_until.lock() = Some(Instant::now() + H1_TTL);
			}
		}
		failure(kind, message, authority)
	}

	async fn build_client(&self, authority: &str, policy: &PolicySnapshot, h1: bool) -> Result<CachedClient, Failure> {
		let addresses = resolve_public(authority).await?;
		let expires = Instant::now() + DNS_TTL;
		let resolver = Arc::new(PinnedResolver {
			host: authority.to_owned(),
			pin: Arc::new(AsyncMutex::new(DnsPin { addresses, expires })),
			proxy_boundary: policy.proxy != ProxyBoundary::Direct,
		});
		let mut builder = reqwest_download_client_builder()
			.https_only(true)
			.redirect(reqwest::redirect::Policy::none())
			.retry(reqwest::retry::never())
			.referer(false)
			.no_gzip().no_brotli().no_deflate().no_zstd()
			.pool_idle_timeout(POOL_IDLE)
			.pool_max_idle_per_host(2)
			.dns_resolver(resolver);
		if h1 { builder = builder.http1_only(); }
		let client = builder.build().map_err(|_| failure(FailureKind::Policy, "Cannot configure download TLS/HTTP client", authority))?;
		if self.snapshot().scope != policy.scope {
			return Err(failure(FailureKind::Policy, "Download proxy policy changed during client creation", authority));
		}
		Ok(CachedClient { client, expires, scope: policy.scope.clone(), h1 })
	}

	fn entry(&self, authority: &str) -> Result<Arc<Authority>, Failure> {
		let mut entries = self.entries.lock();
		if let Some(entry) = entries.get(authority) { return Ok(entry.clone()); }
		if entries.len() >= MAX_AUTHORITIES {
			// Do not evict an authority that still has an in-flight send: that
			// would create a second singleflight gate for the same authority.
			let removable = entries.iter().find(|(_, entry)| Arc::strong_count(entry) == 1).map(|(name, _)| name.clone());
			if let Some(name) = removable { entries.remove(&name); }
			else { return Err(failure(FailureKind::Local, "Download transport authority cache is busy", authority)); }
		}
		let entry = Arc::new(Authority::default());
		entries.insert(authority.to_string(), entry.clone());
		Ok(entry)
	}

	fn snapshot(&self) -> PolicySnapshot {
		let mut hash = self.hash_key.build_hasher();
		"minecraft-transport-v2-proxy-delegation".hash(&mut hash);
		let mut possible = false;
		for key in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy", "REQUEST_METHOD"] {
			key.hash(&mut hash);
			let value = std::env::var_os(key);
			value.hash(&mut hash);
			if matches!(key, "HTTPS_PROXY" | "https_proxy" | "HTTP_PROXY" | "http_proxy" | "ALL_PROXY" | "all_proxy")
				&& value.as_ref().is_some_and(|value| !value.is_empty()) { possible = true; }
		}
		let system = system_proxy_boundary(&mut hash);
		let proxy = if possible { ProxyBoundary::Possible } else { system };
		proxy.hash(&mut hash);
		PolicySnapshot { scope: if proxy == ProxyBoundary::Direct {
			format!("mc-direct-v1-{}", std::env::consts::OS)
		} else { format!("mc-transport-{:016x}", hash.finish()) }, proxy }
	}
}

// This resolver is also installed when proxies are possible. The target still
// cannot fall back to an unvalidated local answer if NO_PROXY happens to match.
// Resolving a *proxy infrastructure hostname* itself must, however, permit LAN
// addresses; it is not a downloaded resource and must retain normal proxy use.
#[derive(Debug)]
struct DnsPin {
	addresses: Vec<SocketAddr>,
	expires: Instant,
}

impl DnsPin {
	async fn addresses_with<F, Fut>(&mut self, host: &str, resolve: F) -> Result<Vec<SocketAddr>, Failure>
	where
		F: FnOnce() -> Fut,
		Fut: std::future::Future<Output = Result<Vec<SocketAddr>, Failure>>,
	{
		if Instant::now() >= self.expires {
			// Admission and pauses can outlive the pin; never reuse expired answers.
			let addresses = validate_addresses(resolve().await?, host)?;
			self.addresses = addresses;
			self.expires = Instant::now() + DNS_TTL;
		}
		Ok(self.addresses.clone())
	}
}

#[derive(Debug)]
struct PinnedResolver {
	host: String,
	pin: Arc<AsyncMutex<DnsPin>>,
	proxy_boundary: bool,
}

impl Resolve for PinnedResolver {
	fn resolve(&self, name: Name) -> Resolving {
		if name.as_str().eq_ignore_ascii_case(&self.host) {
			let host = self.host.clone();
			let pin = self.pin.clone();
			return Box::pin(async move {
				let mut pin = pin.lock().await;
				let addresses = pin.addresses_with(&host, || resolve_public(&host)).await
					.map_err(|failure| Box::new(DownloadDnsError(failure.kind)) as Box<dyn StdError + Send + Sync>)?;
				Ok(Box::new(addresses.into_iter()) as Addrs)
			});
		}
		if !self.proxy_boundary {
			return Box::pin(async { Err(resolver_error("Unexpected download DNS authority")) });
		}
		let host = name.as_str().to_string();
		Box::pin(async move {
			// Called only by the connector for the configured proxy; manual
			// redirects always acquire their own separately pinned target client.
			let addresses = tokio::net::lookup_host((host.as_str(), 0)).await
				.map_err(|_| Box::new(DownloadDnsError(FailureKind::Network)) as Box<dyn StdError + Send + Sync>)?
				.collect::<Vec<_>>();
			if addresses.is_empty() { return Err(Box::new(DownloadDnsError(FailureKind::Network)) as Box<dyn StdError + Send + Sync>); }
			Ok(Box::new(addresses.into_iter()) as Addrs)
		})
	}
}

#[derive(Debug)]
struct DownloadDnsError(FailureKind);

impl std::fmt::Display for DownloadDnsError {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str("Download DNS refresh failed")
	}
}

impl StdError for DownloadDnsError {}

fn resolver_error(message: &'static str) -> Box<dyn StdError + Send + Sync> {
	Box::new(io::Error::new(io::ErrorKind::PermissionDenied, message))
}

async fn resolve_public(authority: &str) -> Result<Vec<SocketAddr>, Failure> {
	// URL host serialization brackets IPv6 literals; lookup_host's tuple form
	// expects an unbracketed host. Literal dials bypass reqwest's resolver but
	// are still checked here and by validate_url before any request is made.
	let host = authority.strip_prefix('[').and_then(|host| host.strip_suffix(']')).unwrap_or(authority);
	if let Ok(ip) = host.parse::<IpAddr>() {
		return validate_addresses([SocketAddr::new(ip, 443)], authority);
	}
	let resolved = network_step(HEADER_TIMEOUT, tokio::net::lookup_host((host, 443)))
		.await.map_err(Failure::cancelled)?
		.ok_or_else(|| failure(FailureKind::Network, "Download DNS lookup timed out", authority))?.0
		.map_err(|_| failure(FailureKind::Network, "Cannot resolve download authority", authority))?;
	validate_addresses(resolved, authority)
}

fn validate_addresses(resolved: impl IntoIterator<Item = SocketAddr>, authority: &str) -> Result<Vec<SocketAddr>, Failure> {
	let mut addresses = Vec::new();
	for address in resolved {
		// Reject the ENTIRE answer, not just its private members. A mixed DNS
		// answer must never turn into a fail-open happy-eyeballs candidate list.
		if !public_ip(address.ip()) {
			return Err(failure(FailureKind::Policy, "Download DNS includes a non-public address", authority));
		}
		if !addresses.contains(&address) { addresses.push(address); }
		if addresses.len() > MAX_ADDRESSES {
			return Err(failure(FailureKind::Policy, "Download DNS answer is too large", authority));
		}
	}
	if addresses.is_empty() { return Err(failure(FailureKind::Network, "Download authority has no addresses", authority)); }
	Ok(addresses)
}

fn validate_url(url: &Url) -> Result<(), Failure> {
	let reject = || failure(FailureKind::Policy, format!("Download URL violates HTTPS/public-origin policy (scheme={}, host={}, port={})",
		url.scheme(), url.host_str().unwrap_or("none"), url.port_or_known_default().map_or_else(|| "none".to_string(), |port| port.to_string())), url.host_str().unwrap_or_default());
	if url.scheme() != "https" || url.port_or_known_default() != Some(443)
		|| !url.username().is_empty() || url.password().is_some() || has_controls(url.as_str()) {
		return Err(reject());
	}
	match url.host() {
		Some(url::Host::Ipv4(ip)) if public_ipv4(ip) => Ok(()),
		Some(url::Host::Ipv6(ip)) if public_ipv6(ip) => Ok(()),
		Some(url::Host::Domain(host)) if valid_domain(host) => Ok(()),
		_ => Err(reject()),
	}
}

fn valid_domain(host: &str) -> bool {
	if host.len() > 253 || !host.contains('.') || host.ends_with('.') { return false; }
	if ["localhost", "local", "internal", "home", "lan", "onion"].iter().any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}"))) { return false; }
	host.split('.').all(|label| !label.is_empty() && label.len() <= 63
		&& label.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
		&& label.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
		&& label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
}

fn public_ip(ip: IpAddr) -> bool {
	match ip { IpAddr::V4(ip) => public_ipv4(ip), IpAddr::V6(ip) => public_ipv6(ip) }
}

fn public_ipv4(ip: Ipv4Addr) -> bool {
	let [a, b, c, _] = ip.octets();
	!(a == 0 || a == 10 || a == 127 || a >= 224
		|| (a == 100 && (64..=127).contains(&b))
		|| (a == 169 && b == 254)
		|| (a == 172 && (16..=31).contains(&b))
		|| (a == 192 && ((b == 0 && matches!(c, 0 | 2)) || (b == 31 && c == 196) || (b == 52 && c == 193) || (b == 88 && c == 99) || b == 168 || (b == 175 && c == 48)))
		|| (a == 198 && ((18..=19).contains(&b) || (b == 51 && c == 100)))
		|| (a == 203 && b == 0 && c == 113))
}

fn public_ipv6(ip: Ipv6Addr) -> bool {
	let s = ip.segments();
	// Only ordinary global unicast. This intentionally excludes ALL IPv4-
	// mapped/compatible, NAT64, ULA, link-local, multicast and transition ranges.
	(s[0] & 0xe000) == 0x2000
		&& !(s[0] == 0x2001 && (s[1] < 0x0200 || s[1] == 0x0db8))
		&& s[0] != 0x2002
		&& !(s[0] == 0x3fff && (s[1] & 0xf000) == 0)
		&& !(s[0] == 0x2620 && s[1] == 0x004f && s[2] == 0x8000)
}

fn trusted_bmcl(host: &str) -> bool {
	host == "bmclapi2.bangbang93.com"
}

fn official_group(host: &str) -> Option<u8> {
	match host {
		"launcher.mojang.com" | "piston-data.mojang.com" => Some(1),
		"launchermeta.mojang.com" | "piston-meta.mojang.com" => Some(2),
		_ => None,
	}
}

fn delegation_allowed(route: &Route, initial: &PolicySnapshot, current: &PolicySnapshot) -> bool {
	route.delegate && trusted_bmcl(route.url.host_str().unwrap_or_default())
		&& initial.scope == current.scope && initial.proxy == current.proxy
}

fn redirect_allowed(initial: &Url, target: &Url, delegated: bool) -> bool {
	if validate_url(target).is_err() { return false; }
	if initial.origin() == target.origin() { return true; }
	let initial_host = initial.host_str().unwrap_or_default();
	let target_host = target.host_str().unwrap_or_default();
	if let Some(group) = official_group(initial_host) {
		if official_group(target_host) == Some(group) { return true; }
	}
	delegated && trusted_bmcl(initial_host)
}

fn is_redirect(status: StatusCode) -> bool {
	matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

fn redirect_target(base: &Url, headers: &HeaderMap) -> Result<Url, Failure> {
	let protocol = |reason| Failure::new(FailureKind::Protocol, reason);
	let mut locations = headers.get_all(LOCATION).iter();
	let location = locations.next().ok_or_else(|| protocol("Download redirect lacks Location"))?;
	if locations.next().is_some() { return Err(protocol("Download redirect has multiple Locations")); }
	if location.as_bytes().len() > MAX_LOCATION { return Err(protocol("Download redirect Location is too long")); }
	let location = location.to_str().map_err(|_| protocol("Download redirect Location is not text"))?;
	if location.is_empty() || location.trim() != location { return Err(protocol("Download redirect Location is malformed")); }
	if has_controls(location) { return Err(Failure::new(FailureKind::Policy, "Download redirect contains forbidden control bytes")); }
	let mut target = base.join(location).map_err(|_| protocol("Download redirect Location is invalid"))?;
	target.set_fragment(None);
	validate_url(&target).map_err(|_| {
		Failure::new(FailureKind::Policy, format!("Download redirect rejected by HTTPS/public-origin policy (scheme={}, host={}, port={})",
			target.scheme(), target.host_str().unwrap_or("none"), target.port_or_known_default().map_or_else(|| "none".to_string(), |port| port.to_string())))
	})?;
	Ok(target)
}

fn has_controls(text: &str) -> bool {
	let bytes = text.as_bytes();
	if bytes.iter().any(|byte| *byte <= 0x1f || *byte == 0x7f) { return true; }
	// Reject encoded control bytes as well: a redirect parser must not normalize
	// CR/LF away before the policy sees them.
	bytes.windows(3).any(|part| part[0] == b'%'
		&& hex(part[1]).zip(hex(part[2])).is_some_and(|(hi, lo)| hi * 16 + lo <= 0x1f || hi * 16 + lo == 0x7f))
}

fn hex(byte: u8) -> Option<u8> {
	match byte { b'0'..=b'9' => Some(byte - b'0'), b'a'..=b'f' => Some(byte - b'a' + 10), b'A'..=b'F' => Some(byte - b'A' + 10), _ => None }
}

fn safe_headers(headers: HeaderMap) -> HeaderMap {
	let mut safe = HeaderMap::new();
	for (name, value) in &headers {
		if !value.is_sensitive() && matches!(name.as_str(), "accept" | "range" | "if-range" | "if-match" | "if-none-match" | "if-modified-since" | "if-unmodified-since" | "cache-control" | "pragma") {
			safe.append(name.clone(), value.clone());
		}
	}
	safe.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
	safe
}

fn failure(kind: FailureKind, message: impl Into<String>, authority: &str) -> Failure {
	let mut failure = Failure::new(kind, message);
	// No path/query, proxy endpoint, Location or reqwest error Debug/Display is
	// stored here; even source errors can contain credentials or signed URLs.
	failure.authority = Some(authority.to_ascii_lowercase());
	failure
}

fn status_failure(status: StatusCode, headers: &HeaderMap, authority: &str, now: SystemTime) -> Failure {
	let kind = if status == StatusCode::TOO_MANY_REQUESTS { FailureKind::RateLimited }
		else if matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE) { FailureKind::NotFound }
		else if status.is_server_error() { FailureKind::Network }
		else if status.is_redirection() { FailureKind::Protocol }
		else { FailureKind::Rejected };
	let mut result = failure(kind, format!("Download HTTP status {}", status.as_u16()), authority);
	if status == StatusCode::TOO_MANY_REQUESTS {
		result.retry_after = Some(retry_after(headers.get(RETRY_AFTER), now).unwrap_or(MAX_RETRY_AFTER));
	}
	result
}

fn retry_after(value: Option<&HeaderValue>, now: SystemTime) -> Option<Duration> {
	let value = value?.to_str().ok()?.trim();
	if value.bytes().all(|byte| byte.is_ascii_digit()) && !value.is_empty() {
		// Saturation handles arbitrarily large digit strings without falling
		// back to an unbounded sleep or accidentally treating overflow as zero.
		let seconds = value.bytes().fold(0u64, |n, digit| n.saturating_mul(10).saturating_add(u64::from(digit - b'0')));
		return Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER));
	}
	let date = httpdate::parse_http_date(value).ok()?;
	Some(date.duration_since(now).unwrap_or_default().min(MAX_RETRY_AFTER))
}

fn classify_error(error: &reqwest::Error) -> (FailureKind, &'static str, bool) {
	// The outer reqwest Display includes the signed URL. Never use that text
	// even for classification: query text must not be able to trigger H1 mode.
	let mut source: Option<&(dyn StdError + 'static)> = error.source();
	let mut h2 = false;
	while let Some(current) = source {
		// rustls errors include invalid certificates, hostname failures and TLS
		// alerts. All are non-retryable policy rejections, never H1 candidates.
		if current.downcast_ref::<rustls::Error>().is_some() {
			return (FailureKind::Policy, "Download TLS or certificate validation failed", false);
		}
		if let Some(error) = current.downcast_ref::<DownloadDnsError>() {
			let message = if error.0 == FailureKind::Policy {
				"Download DNS refresh rejected non-public or invalid addresses"
			} else { "Download DNS refresh failed" };
			return (error.0, message, false);
		}
		if current.downcast_ref::<io::Error>().is_some_and(|error| error.kind() == io::ErrorKind::PermissionDenied) {
			return (FailureKind::Policy, "Download connection was denied by DNS policy, proxy or operating system", false);
		}
		// h2/hyper are transitive-only dependencies. Inspect ONLY explicit H2
		// protocol markers for downgrade; never expose these source strings.
		let message = current.to_string().to_ascii_lowercase();
		if message.contains("certificate") || message.contains("invalid peer") || message.contains("tls handshake") {
			return (FailureKind::Policy, "Download TLS or certificate validation failed", false);
		}
		h2 |= h2_marker(&message);
		source = current.source();
	}
	if error.is_builder() || error.is_redirect() { return (FailureKind::Policy, "Download request was rejected by client policy", false); }
	if error.is_timeout() { return (FailureKind::Network, "Download request timed out", false); }
	if h2 { return (FailureKind::Protocol, "Download HTTP/2 protocol failure", true); }
	if error.is_connect() || error.is_dns() { return (FailureKind::Network, "Download connection or DNS failed", false); }
	if error.is_body() || error.is_decode() || error.is_upgrade() {
		return (FailureKind::Protocol, "Download HTTP protocol failure", false);
	}
	(FailureKind::Network, "Download network request failed", false)
}

fn h2_marker(message: &str) -> bool {
	["http2 error", "http/2 error", "http2 protocol", "http/2 protocol", "goaway", "go_away", "rst_stream", "refused_stream"].iter().any(|marker| message.contains(marker))
}

#[cfg(windows)]
fn system_proxy_boundary(hash: &mut impl Hasher) -> ProxyBoundary {
	use winreg::{RegKey, enums::HKEY_CURRENT_USER};
	let settings = match RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings") {
		Ok(settings) => settings,
		Err(error) if error.kind() == io::ErrorKind::NotFound => { "windows-no-settings".hash(hash); return ProxyBoundary::Direct; }
		Err(_) => { "windows-settings-unreadable".hash(hash); return ProxyBoundary::Unknown; }
	};
	let mut unknown = false;
	for name in ["ProxyEnable", "ProxyServer", "ProxyOverride", "AutoConfigURL", "AutoDetect"] {
		name.hash(hash);
		match settings.get_raw_value(name) {
			Ok(value) => { 1u8.hash(hash); (value.vtype as u32).hash(hash); value.bytes.hash(hash); }
			Err(error) if error.kind() == io::ErrorKind::NotFound => { 0u8.hash(hash); }
			Err(_) => { 2u8.hash(hash); unknown = true; }
		}
	}
	let enabled = settings.get_value::<u32, _>("ProxyEnable").unwrap_or(0) != 0;
	let automatic = settings.get_value::<String, _>("AutoConfigURL").is_ok_and(|value| !value.is_empty())
		|| settings.get_value::<u32, _>("AutoDetect").unwrap_or(0) != 0;
	// reqwest's system-proxy implementation reads this HKCU key. Do not shell
	// out, read credentials stores, or replace its interpretation/no-proxy list.
	if enabled { ProxyBoundary::Possible }
	else if unknown || automatic { ProxyBoundary::Unknown }
	else { ProxyBoundary::Direct }
}

#[cfg(not(windows))]
fn system_proxy_boundary(hash: &mut impl Hasher) -> ProxyBoundary {
	std::env::consts::OS.hash(hash);
	// reqwest consults platform system settings on macOS; no compatible public
	// API is available in this module. Other supported Unix targets use env.
	if cfg!(target_os = "macos") { ProxyBoundary::Unknown } else { ProxyBoundary::Direct }
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn redirect_policy_is_distinct_from_malformed_location_and_redacted() {
		let base = url("https://bmclapi2.bangbang93.com/a");
		let mut headers = HeaderMap::new();
		assert_eq!(redirect_target(&base, &headers).unwrap_err().kind, FailureKind::Protocol);
		for value in ["http://cdn.example.net/private?token=secret", "https://user:password@cdn.example.net/private?token=secret", "https://127.0.0.1/private?token=secret", "https://cdn.example.net:8443/private?token=secret"] {
			headers.insert(LOCATION, HeaderValue::from_str(value).unwrap());
			let error = redirect_target(&base, &headers).unwrap_err();
			assert_eq!(error.kind, FailureKind::Policy);
			assert_eq!(crate::error::error_code(&error.error), "download_policy_error");
			let message = error.error.to_string();
			for secret in ["private", "token", "secret", "password"] { assert!(!message.contains(secret)); }
		}
	}

	#[test]
	fn delegated_cooldown_gate_rejects_before_network_without_repenalizing() {
		let health = super::super::health::Health::default();
		let context = RequestContext { health: &health, family: super::super::types::Family::Asset, scope: "gate-test", integrity_recovery_authority: None };
		let route = Route { url: url("https://bmclapi2.bangbang93.com/a"), mirror: true, delegate: true };
		health.node_failure(context.family, "cdn.example.net", context.scope, FailureKind::Network, None);
		for _ in 0..3 {
			let failure = context.check_node(&route, &url("https://cdn.example.net/private?token=secret")).unwrap_err();
			assert_eq!(failure.kind, FailureKind::NodeCooling);
			assert_eq!(failure.authority.as_deref(), Some("cdn.example.net"));
			assert!(!failure.error.to_string().contains("secret"));
		}
		assert!(context.check_node(&route, &route.url).is_ok());
		assert!(context.check_node(&route, &url("https://other.example.net/a")).is_ok());
	}

	#[test]
	fn integrity_recovery_allowance_only_opens_the_failed_node_gate() {
		let health = Health::default();
		let route = Route { url: url("https://bmclapi2.bangbang93.com/a"), mirror: true, delegate: true };
		let context = RequestContext { health: &health, family: Family::Asset, scope: "integrity-gate", integrity_recovery_authority: None };
		for authority in ["cdn.example.net", "other.example.net"] {
			health.node_failure(context.family, authority, context.scope, FailureKind::Integrity, None);
			assert_eq!(context.check_node(&route, &url(&format!("https://{authority}/a"))).unwrap_err().kind, FailureKind::NodeCooling);
		}
		let recovery = RequestContext { integrity_recovery_authority: Some("cdn.example.net"), ..context };
		assert!(recovery.check_node(&route, &url("https://cdn.example.net/a")).is_ok());
		assert_eq!(recovery.check_node(&route, &url("https://other.example.net/a")).unwrap_err().kind, FailureKind::NodeCooling);
		assert!(health.node_cooling(recovery.family, "cdn.example.net", recovery.scope));
		let ordinary = RequestContext { integrity_recovery_authority: None, ..recovery };
		assert_eq!(ordinary.check_node(&route, &url("https://cdn.example.net/a")).unwrap_err().kind, FailureKind::NodeCooling);
	}

	fn url(value: &str) -> Url { Url::parse(value).unwrap() }

	fn cached_client(scope: &str, expires: Instant) -> CachedClient {
		CachedClient { client: Client::new(), scope: scope.to_owned(), expires, h1: false }
	}

	#[tokio::test]
	async fn pending_client_build_does_not_block_another_install() {
		let entry = Authority::default();
		{
			let pending = entry.client_with("scope", false, std::future::pending());
			tokio::pin!(pending);
			tokio::select! {
				biased;
				_ = &mut pending => panic!("first DNS lookup must remain pending"),
				_ = tokio::task::yield_now() => {}
			}
			let second = entry.client_with("scope", false, async { Ok(cached_client("scope", Instant::now() + DNS_TTL)) });
			tokio::time::timeout(Duration::from_secs(1), second).await.unwrap().unwrap();
		}
		entry.client_with("scope", false, async { panic!("the other install's cached client must remain usable") }).await.unwrap();
	}

	#[tokio::test]
	async fn late_client_build_does_not_replace_a_fresh_pool() {
		let entry = Authority::default();
		let (send, receive) = tokio::sync::oneshot::channel();
		let first = entry.client_with("scope", false, async { Ok(receive.await.unwrap()) });
		tokio::pin!(first);
		tokio::select! {
			biased;
			_ = &mut first => panic!("first build must wait"),
			_ = tokio::task::yield_now() => {}
		}
		let expires = Instant::now() + DNS_TTL * 2;
		entry.client_with("scope", false, async { Ok(cached_client("scope", expires)) }).await.unwrap();
		assert!(send.send(cached_client("scope", Instant::now() + DNS_TTL)).is_ok());
		first.await.unwrap();
		assert_eq!(entry.client.lock().as_ref().unwrap().expires, expires);
	}

	#[test]
	fn rejects_special_ipv4_and_ipv6_including_mapped_public_ipv4() {
		for value in ["0.1.2.3", "10.0.0.1", "100.64.0.1", "100.127.255.254", "127.0.0.1", "169.254.169.254", "172.16.0.1", "172.31.255.255", "192.0.0.9", "192.0.2.2", "192.31.196.1", "192.52.193.1", "192.88.99.1", "192.168.1.1", "192.175.48.1", "198.18.0.1", "198.19.0.1", "198.51.100.1", "203.0.113.1", "224.0.0.1", "255.255.255.255", "::", "::1", "::ffff:8.8.8.8", "::ffff:127.0.0.1", "64:ff9b::808:808", "100::1", "2001::1", "2001:20::1", "2001:db8::1", "2002:808:808::1", "2620:4f:8000::1", "3fff::1", "fc00::1", "fe80::1", "ff02::1"] {
			assert!(!public_ip(value.parse().unwrap()), "unexpected public address: {value}");
		}
		for value in ["1.1.1.1", "8.8.8.8", "100.63.255.254", "100.128.0.1", "172.15.255.254", "172.32.0.1", "192.0.3.1", "2001:4860:4860::8888", "2606:4700:4700::1111", "2a00:1450::1"] {
			assert!(public_ip(value.parse().unwrap()), "unexpected blocked address: {value}");
		}
	}

	#[tokio::test]
	async fn expired_dns_pin_refreshes_and_reuses_only_validated_addresses() {
		let previous = SocketAddr::new("1.1.1.1".parse().unwrap(), 443);
		let refreshed = SocketAddr::new("8.8.8.8".parse().unwrap(), 443);
		let mut pin = DnsPin { addresses: vec![previous], expires: Instant::now() };
		let addresses = pin.addresses_with("cdn.test", || async { Ok(vec![refreshed]) }).await.unwrap();
		assert_eq!(addresses, vec![refreshed]);
		let cached = pin.addresses_with("cdn.test", || async { panic!("fresh pin must not resolve again") }).await.unwrap();
		assert_eq!(cached, vec![refreshed]);
	}

	#[tokio::test]
	async fn expired_dns_pin_never_falls_back_to_old_or_private_answers() {
		let previous = SocketAddr::new("1.1.1.1".parse().unwrap(), 443);
		let private = SocketAddr::new("127.0.0.1".parse().unwrap(), 443);
		let mut pin = DnsPin { addresses: vec![previous], expires: Instant::now() };
		let error = pin.addresses_with("cdn.test", || async { Ok(vec![previous, private]) }).await.unwrap_err();
		assert_eq!(error.kind, FailureKind::Policy);
		assert!(pin.expires <= Instant::now());
		let error = pin.addresses_with("cdn.test", || async {
			Err(failure(FailureKind::Network, "DNS unavailable", "cdn.test"))
		}).await.unwrap_err();
		assert_eq!(error.kind, FailureKind::Network);
		assert!(pin.expires <= Instant::now());
	}

	#[test]
	fn mixed_dns_answers_are_rejected_as_a_whole_and_bounded() {
		let public = SocketAddr::new("8.8.8.8".parse().unwrap(), 443);
		let private = SocketAddr::new("127.0.0.1".parse().unwrap(), 443);
		let mapped = SocketAddr::new("::ffff:8.8.8.8".parse().unwrap(), 443);
		assert!(validate_addresses([public, private], "example.net").is_err());
		assert!(validate_addresses([private, public], "example.net").is_err());
		assert!(validate_addresses([public, mapped], "example.net").is_err());
		assert!(validate_addresses([], "example.net").is_err());
		assert_eq!(validate_addresses([public, public], "example.net").unwrap(), vec![public]);
		let oversized = (1..=MAX_ADDRESSES + 1).map(|last| SocketAddr::new(Ipv4Addr::new(8, 8, 8, last as u8).into(), 443));
		assert!(validate_addresses(oversized, "example.net").is_err());
	}

	#[test]
	fn validates_https_origin_and_domain_without_resolving() {
		for value in ["http://libraries.minecraft.net/a", "https://libraries.minecraft.net:8443/a", "https://user:secret@libraries.minecraft.net/a", "https://127.0.0.1/a", "https://[::ffff:8.8.8.8]/a", "https://localhost/a", "https://host.local/a", "https://metadata.internal/a", "https://metadata.example.net./a", "https://metadata.example.net/a%0d%0Aheader"] {
			assert!(validate_url(&url(value)).is_err(), "accepted {value}");
		}
		for value in ["https://launcher-meta.example.net/a?signature=private", "https://libraries.minecraft.net:443/a", "https://8.8.8.8/a", "https://[2606:4700:4700::1111]/a"] {
			assert!(validate_url(&url(value)).is_ok(), "rejected {value}");
		}
	}

	#[test]
	fn delegation_requires_original_bmcl_and_explicit_permission() {
		let bmcl = url("https://bmclapi2.bangbang93.com/a");
		let cdn = url("https://cdn.example.net/a");
		assert!(redirect_allowed(&bmcl, &cdn, true));
		assert!(!redirect_allowed(&bmcl, &cdn, false));
		assert!(!redirect_allowed(&url("https://bmclapi2.bangbang93.com.evil.net/a"), &cdn, true));
		assert!(!redirect_allowed(&url("https://metadata.example.net/a"), &cdn, true));
		assert!(!redirect_allowed(&bmcl, &url("https://10.0.0.1/a"), true));
		assert!(!redirect_allowed(&bmcl, &url("http://cdn.example.net/a"), true));
		assert!(!redirect_allowed(&bmcl, &url("https://cdn.example.net:444/a"), true));
	}

	#[test]
	fn bmcl_delegation_supports_unchanged_proxy_policies() {
		let mut route = Route { url: url("https://bmclapi2.bangbang93.com/assets/ab/hash"), mirror: true, delegate: true };
		let cdn = url("https://bmclapi17.sakura.sld.tw/assets/ab/hash");
		for proxy in [ProxyBoundary::Direct, ProxyBoundary::Possible, ProxyBoundary::Unknown] {
			let initial = PolicySnapshot { scope: "stable".into(), proxy };
			let current = PolicySnapshot { scope: "stable".into(), proxy };
			assert!(redirect_allowed(&route.url, &cdn, delegation_allowed(&route, &initial, &current)));
			let changed = PolicySnapshot { scope: "changed".into(), proxy };
			assert!(!delegation_allowed(&route, &initial, &changed));
			route.delegate = false;
			assert!(!delegation_allowed(&route, &initial, &current));
			route.delegate = true;
		}
		route.url = url("https://bmclapi2.bangbang93.com.evil.net/a");
		let policy = PolicySnapshot { scope: "stable".into(), proxy: ProxyBoundary::Possible };
		assert!(!delegation_allowed(&route, &policy, &policy));
	}

	#[test]
	fn original_unknown_metadata_origin_and_exact_official_pairs_are_supported() {
		assert!(redirect_allowed(&url("https://metadata.example.net/a"), &url("https://metadata.example.net/b?key=x"), false));
		assert!(!redirect_allowed(&url("https://metadata.example.net/a"), &url("https://cdn.example.net/b"), false));
		assert!(redirect_allowed(&url("https://launcher.mojang.com/a"), &url("https://piston-data.mojang.com/a"), false));
		assert!(redirect_allowed(&url("https://piston-meta.mojang.com/a"), &url("https://launchermeta.mojang.com/a"), false));
		assert!(!redirect_allowed(&url("https://piston-meta.mojang.com/a"), &url("https://piston-data.mojang.com/a"), false));
		assert!(!redirect_allowed(&url("https://libraries.minecraft.net/a"), &url("https://libraries.minecraft.net.evil.net/a"), false));
	}

	#[test]
	fn location_limits_controls_and_multiple_headers_are_rejected() {
		let base = url("https://metadata.example.net/folder/file?secret=x");
		let mut headers = HeaderMap::new();
		assert!(redirect_target(&base, &headers).is_err());
		for value in ["", " /a", "/a ", "/%00bad", "/%7Fbad", "/%0dbad", "http://metadata.example.net/a", "https://user:password@metadata.example.net/a"] {
			headers.insert(LOCATION, HeaderValue::from_str(value).unwrap());
			assert!(redirect_target(&base, &headers).is_err(), "accepted {value}");
		}
		headers.insert(LOCATION, HeaderValue::from_str(&format!("/{}", "a".repeat(MAX_LOCATION))).unwrap());
		assert!(redirect_target(&base, &headers).is_err());
		headers.insert(LOCATION, HeaderValue::from_static("../next?signature=opaque#fragment"));
		assert_eq!(redirect_target(&base, &headers).unwrap().as_str(), "https://metadata.example.net/next?signature=opaque");
		headers.append(LOCATION, HeaderValue::from_static("/another"));
		assert!(redirect_target(&base, &headers).is_err());
		assert!(has_controls("/a\r\nheader"));
		assert!(!has_controls("/a%20b?signature=%2F"));
	}

	#[test]
	fn only_safe_resume_and_cache_headers_cross_redirects() {
		let mut headers = HeaderMap::new();
		for (name, value) in [("range", "bytes=100-"), ("if-range", "\"etag\""), ("if-none-match", "\"cache\""), ("accept", "application/octet-stream"), ("accept-encoding", "gzip"), ("authorization", "Bearer secret"), ("proxy-authorization", "Basic secret"), ("cookie", "session=secret"), ("host", "evil.net"), ("referer", "https://secret.net/?token=x"), ("x-api-key", "secret"), ("connection", "keep-alive")] {
			headers.insert(reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(), HeaderValue::from_str(value).unwrap());
		}
		let mut sensitive = HeaderValue::from_static("private-cache-state");
		sensitive.set_sensitive(true);
		headers.insert("if-match", sensitive);
		let headers = safe_headers(headers);
		assert_eq!(headers["range"], "bytes=100-");
		assert_eq!(headers["if-range"], "\"etag\"");
		assert_eq!(headers[ACCEPT_ENCODING], "identity");
		assert_eq!(headers.len(), 5);
	}

	#[test]
	fn rate_limit_dates_digits_overflow_and_status_are_bounded() {
		let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
		for (value, seconds) in [("0", 0), ("10", 10), ("999", 30), ("999999999999999999999999999999999", 30)] {
			assert_eq!(retry_after(Some(&HeaderValue::from_str(value).unwrap()), now), Some(Duration::from_secs(seconds)));
		}
		for (offset, seconds) in [(10, 10), (1000, 30)] {
			let value = HeaderValue::from_str(&httpdate::fmt_http_date(now + Duration::from_secs(offset))).unwrap();
			assert_eq!(retry_after(Some(&value), now), Some(Duration::from_secs(seconds)));
		}
		let past = HeaderValue::from_str(&httpdate::fmt_http_date(now - Duration::from_secs(1))).unwrap();
		assert_eq!(retry_after(Some(&past), now), Some(Duration::ZERO));
		assert_eq!(retry_after(Some(&HeaderValue::from_static("-1")), now), None);
		let rate = status_failure(StatusCode::TOO_MANY_REQUESTS, &HeaderMap::new(), "example.net", now);
		assert_eq!(rate.kind, FailureKind::RateLimited);
		assert_eq!(rate.retry_after, Some(MAX_RETRY_AFTER));
		assert_eq!(status_failure(StatusCode::FORBIDDEN, &HeaderMap::new(), "example.net", now).kind, FailureKind::Rejected);
		assert_eq!(status_failure(StatusCode::SERVICE_UNAVAILABLE, &HeaderMap::new(), "example.net", now).kind, FailureKind::Network);
	}

	#[test]
	fn downgrade_markers_are_specific_and_cache_is_bounded() {
		assert!(h2_marker("http2 error: stream error"));
		assert!(h2_marker("received goaway: protocol_error"));
		assert!(h2_marker("refused_stream"));
		assert!(!h2_marker("connection reset by peer"));
		assert!(!h2_marker("tls certificate failed"));
		let transport = Transport::default();
		let mut held = Vec::new();
		for i in 0..MAX_AUTHORITIES { held.push(transport.entry(&format!("{i}.example.net")).unwrap()); }
		assert!(transport.entry("overflow.example.net").is_err());
		drop(held);
		assert!(transport.entry("overflow.example.net").is_ok());
		assert_eq!(transport.entries.lock().len(), MAX_AUTHORITIES);
	}
}
