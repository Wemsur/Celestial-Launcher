use super::types::{Failure, FailureKind};
use crate::install::control::network_step;
use crate::util::fetch::FetchSemaphore;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, SemaphorePermit};

const INITIAL: usize = 16;
const MINIMUM: usize = 2;
const MAXIMUM: usize = 128;
const PER_HOST: usize = 16;
const MAX_HOSTS: usize = 256;
const WINDOW: Duration = Duration::from_secs(3);
const ADMISSION_TIMEOUT: Duration = Duration::from_secs(120);

static SCHEDULER: LazyLock<Scheduler> = LazyLock::new(Scheduler::default);

pub(crate) fn scheduler() -> &'static Scheduler {
	&SCHEDULER
}

#[derive(Debug)]
struct Host {
	active: usize,
	last_used: Instant,
}

#[derive(Debug)]
struct State {
	limit: usize,
	active: usize,
	hosts: HashMap<String, Host>,
	window: Instant,
	bytes: u64,
	completed: usize,
	unhealthy: usize,
	saturated: bool,
	previous_rate: Option<f64>,
}

impl Default for State {
	fn default() -> Self {
		Self {
			limit: INITIAL,
			active: 0,
			hosts: HashMap::new(),
			window: Instant::now(),
			bytes: 0,
			completed: 0,
			unhealthy: 0,
			saturated: false,
			previous_rate: None,
		}
	}
}

#[derive(Debug, Default)]
struct Inner {
	state: Mutex<State>,
	notify: Notify,
}

/// Bounds request streams, not physical HTTP/2 sockets.
#[derive(Debug, Default)]
pub(crate) struct Scheduler {
	inner: Arc<Inner>,
}

#[derive(Debug)]
struct Admission {
	inner: Arc<Inner>,
	authority: String,
}

impl Drop for Admission {
	fn drop(&mut self) {
		let mut state = self.inner.state.lock();
		state.active = state.active.saturating_sub(1);
		if let Some(host) = state.hosts.get_mut(&self.authority) {
			host.active = host.active.saturating_sub(1);
			host.last_used = Instant::now();
		}
		drop(state);
		self.inner.notify.notify_waiters();
	}
}

/// Keep this guard alive until the response body has been consumed or dropped.
#[derive(Debug)]
pub(crate) struct BudgetGuard<'a> {
	_global: SemaphorePermit<'a>,
	_admission: Admission,
}

impl Scheduler {
	pub(crate) async fn acquire<'a>(&self, global: &'a FetchSemaphore, authority: &str) -> Result<BudgetGuard<'a>, Failure> {
		if authority.is_empty() || authority.len() > 253 || !authority.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')) {
			return Err(Failure::new(FailureKind::Rejected, "Invalid download budget authority"));
		}
		let authority = authority.to_ascii_lowercase();
		self.acquire_with_timeout(global, &authority, ADMISSION_TIMEOUT).await
	}

	async fn acquire_with_timeout<'a>(&self, global: &'a FetchSemaphore, authority: &str, timeout: Duration) -> Result<BudgetGuard<'a>, Failure> {
		let waiting = async {
			let admission = self.admit(authority).await;
			let permit = global.0.acquire().await
				.map_err(|_| Failure::new(FailureKind::Local, "Global download budget is closed"))?;
			Ok(BudgetGuard { _global: permit, _admission: admission })
		};
		match network_step(timeout, waiting).await.map_err(Failure::cancelled)? {
			Some((result, _)) => result,
			None => {
				let state = self.inner.state.lock();
				let host_active = state.hosts.get(authority).map_or(0, |host| host.active);
				tracing::warn!(host = authority, active = state.active, limit = state.limit, host_active,
					global_available = global.0.available_permits(), "Minecraft request budget wait timed out before sending HTTP");
				Err(Failure::new(FailureKind::Local, format!(
					"Minecraft request budget wait timed out for {authority} (active={}, limit={}, host_active={host_active}, global_available={})",
					state.active, state.limit, global.0.available_permits(),
				)))
			}
		}
	}

	async fn admit(&self, authority: &str) -> Admission {
		loop {
			let notified = self.inner.notify.notified();
			tokio::pin!(notified);
			notified.as_mut().enable();
			if let Some(admission) = self.try_admit(authority, Instant::now()) {
				return admission;
			}
			notified.await;
		}
	}

	fn try_admit(&self, authority: &str, now: Instant) -> Option<Admission> {
		let mut state = self.inner.state.lock();
		if state.active >= state.limit {
			state.saturated = true;
			return None;
		}
		if !state.hosts.contains_key(authority) && state.hosts.len() >= MAX_HOSTS {
			let oldest = state.hosts.iter().filter(|(_, host)| host.active == 0).min_by_key(|(_, host)| host.last_used).map(|(key, _)| key.clone());
			if let Some(oldest) = oldest { state.hosts.remove(&oldest); } else { return None; }
		}
		let host = state.hosts.entry(authority.to_string()).or_insert(Host { active: 0, last_used: now });
		if host.active >= PER_HOST { return None; }
		host.active += 1;
		host.last_used = now;
		state.active += 1;
		Some(Admission { inner: self.inner.clone(), authority: authority.to_string() })
	}

	/// `healthy = false` is for remote failure/overload, never local I/O or cancellation.
	pub(crate) fn observe(&self, healthy: bool, bytes: u64, elapsed: Duration) {
		self.observe_at(healthy, bytes, elapsed, Instant::now());
	}

	fn observe_at(&self, healthy: bool, bytes: u64, elapsed: Duration, now: Instant) {
		let mut state = self.inner.state.lock();
		if healthy && !elapsed.is_zero() {
			state.bytes = state.bytes.saturating_add(bytes);
			state.completed = state.completed.saturating_add(1);
		} else if !healthy {
			state.unhealthy = state.unhealthy.saturating_add(1);
		}
		let window = now.saturating_duration_since(state.window);
		if window < WINDOW { return; }
		let rate = state.bytes as f64 / window.as_secs_f64();
		let old_limit = state.limit;
		if state.unhealthy > 0 {
			state.limit = (state.limit * 3 / 4).max(MINIMUM);
			state.previous_rate = None;
		} else if state.saturated && state.completed >= 2 && rate > 0.0 {
			if let Some(previous) = state.previous_rate {
				if rate > previous * 1.05 {
					state.limit = (state.limit + 2).min(MAXIMUM);
				} else if rate < previous * 0.85 {
					state.limit = (state.limit - 1).max(MINIMUM);
				}
			}
			state.previous_rate = Some(rate);
		} else {
			state.previous_rate = None;
		}
		state.window = now;
		state.bytes = 0;
		state.completed = 0;
		state.unhealthy = 0;
		state.saturated = false;
		let changed = old_limit != state.limit;
		drop(state);
		if changed { self.inner.notify.notify_waiters(); }
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::sync::Semaphore;

	#[tokio::test]
	async fn dropping_guard_returns_both_budgets() {
		let scheduler = Scheduler::default();
		let global = FetchSemaphore(Semaphore::new(1));
		let guard = scheduler.acquire(&global, "cdn.test").await.unwrap();
		assert_eq!(global.0.available_permits(), 0);
		assert_eq!(scheduler.inner.state.lock().active, 1);
		drop(guard);
		assert_eq!(global.0.available_permits(), 1);
		assert_eq!(scheduler.inner.state.lock().active, 0);
	}

	#[tokio::test]
	async fn cancelled_wait_does_not_leak_global_permit() {
		let scheduler = Scheduler::default();
		scheduler.inner.state.lock().limit = 0;
		let global = FetchSemaphore(Semaphore::new(1));
		{
			let acquire = scheduler.acquire(&global, "cdn.test");
			tokio::pin!(acquire);
			tokio::select! {
				biased;
				_ = &mut acquire => panic!("admission must wait"),
				_ = tokio::task::yield_now() => {}
			}
			assert_eq!(global.0.available_permits(), 1);
		}
		assert_eq!(global.0.available_permits(), 1);
		assert_eq!(scheduler.inner.state.lock().active, 0);
	}

	#[tokio::test]
	async fn saturated_host_waiters_leave_global_capacity_for_other_hosts() {
		let scheduler = Scheduler::default();
		scheduler.inner.state.lock().limit = PER_HOST + 1;
		let global = FetchSemaphore(Semaphore::new(PER_HOST + 1));
		let mut guards = Vec::new();
		for _ in 0..PER_HOST {
			guards.push(scheduler.acquire(&global, "entry.test").await.unwrap());
		}
		{
			let waiting = scheduler.acquire(&global, "entry.test");
			tokio::pin!(waiting);
			tokio::select! {
				biased;
				_ = &mut waiting => panic!("host admission must wait"),
				_ = tokio::task::yield_now() => {}
			}
			assert_eq!(global.0.available_permits(), 1);
			let cdn = tokio::time::timeout(Duration::from_secs(1), scheduler.acquire(&global, "cdn.test"))
				.await.unwrap().unwrap();
			drop(cdn);
		}
		drop(guards);
		assert_eq!(global.0.available_permits(), PER_HOST + 1);
		assert_eq!(scheduler.inner.state.lock().active, 0);
	}

	#[tokio::test]
	async fn dropping_global_wait_returns_host_admission() {
		let scheduler = Scheduler::default();
		let global = FetchSemaphore(Semaphore::new(0));
		{
			let waiting = scheduler.acquire(&global, "cdn.test");
			tokio::pin!(waiting);
			tokio::select! {
				biased;
				_ = &mut waiting => panic!("global permit must wait"),
				_ = tokio::task::yield_now() => {}
			}
			assert_eq!(scheduler.inner.state.lock().active, 1);
		}
		assert_eq!(scheduler.inner.state.lock().active, 0);
	}

	#[tokio::test]
	async fn stalled_budget_wait_is_bounded_and_does_not_poison_the_next_download() {
		let scheduler = Scheduler::default();
		let global = FetchSemaphore(Semaphore::new(0));
		let error = scheduler.acquire_with_timeout(&global, "cdn.test", Duration::from_millis(10)).await.unwrap_err();
		assert_eq!(error.kind, FailureKind::Local);
		assert_eq!(scheduler.inner.state.lock().active, 0);
		assert_eq!(scheduler.inner.state.lock().hosts["cdn.test"].active, 0);
		global.0.add_permits(1);
		let guard = scheduler.acquire(&global, "cdn.test").await.unwrap();
		drop(guard);
		assert_eq!(global.0.available_permits(), 1);
		assert_eq!(scheduler.inner.state.lock().active, 0);
	}

	#[tokio::test]
	async fn stalled_scheduler_wait_does_not_reserve_global_capacity() {
		let scheduler = Scheduler::default();
		scheduler.inner.state.lock().limit = 0;
		let global = FetchSemaphore(Semaphore::new(1));
		let error = scheduler.acquire_with_timeout(&global, "cdn.test", Duration::from_millis(10)).await.unwrap_err();
		assert_eq!(error.kind, FailureKind::Local);
		assert_eq!(global.0.available_permits(), 1);
		assert_eq!(scheduler.inner.state.lock().active, 0);
	}

	#[tokio::test]
	async fn consecutive_batches_release_every_budget_after_backoff() {
		let scheduler = Scheduler::default();
		scheduler.inner.state.lock().limit = MINIMUM;
		let global = FetchSemaphore(Semaphore::new(MINIMUM));
		for _ in 0..3 {
			let first = scheduler.acquire(&global, "entry.test").await.unwrap();
			let second = scheduler.acquire(&global, "cdn.test").await.unwrap();
			let next = scheduler.acquire(&global, "cdn.test");
			tokio::pin!(next);
			tokio::select! {
				biased;
				_ = &mut next => panic!("both slots are occupied"),
				_ = tokio::task::yield_now() => {}
			}
			drop(first);
			let next = tokio::time::timeout(Duration::from_secs(1), next).await.unwrap().unwrap();
			drop(second);
			drop(next);
			assert_eq!(scheduler.inner.state.lock().active, 0);
			assert_eq!(global.0.available_permits(), MINIMUM);
		}
	}

	#[test]
	fn host_limit_and_table_are_bounded() {
		let scheduler = Scheduler::default();
		scheduler.inner.state.lock().limit = MAXIMUM;
		let now = Instant::now();
		let guards: Vec<_> = (0..PER_HOST).map(|_| scheduler.try_admit("one.test", now).unwrap()).collect();
		assert!(scheduler.try_admit("one.test", now).is_none());
		assert!(scheduler.try_admit("two.test", now).is_some());
		drop(guards);
		for index in 0..MAX_HOSTS * 2 { drop(scheduler.try_admit(&format!("host{index}.test"), now)); }
		assert!(scheduler.inner.state.lock().hosts.len() <= MAX_HOSTS);
	}

	#[test]
	fn growth_requires_measured_gain_and_failures_back_off() {
		let scheduler = Scheduler::default();
		let start = scheduler.inner.state.lock().window;
		for (step, bytes) in [(1, 300), (2, 600)] {
			scheduler.inner.state.lock().saturated = true;
			scheduler.observe_at(true, bytes, Duration::from_secs(1), start + WINDOW * step - Duration::from_millis(1));
			scheduler.observe_at(true, bytes, Duration::from_secs(1), start + WINDOW * step);
		}
		assert_eq!(scheduler.inner.state.lock().limit, INITIAL + 2);
		scheduler.observe_at(false, 0, Duration::from_secs(1), start + WINDOW * 3);
		assert!(scheduler.inner.state.lock().limit < INITIAL + 2);
	}
}
