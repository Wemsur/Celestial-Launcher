use super::types::{Failure, FailureKind};
use crate::install::control::local_wait;
use crate::util::fetch::FetchSemaphore;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Instant;
use tokio::sync::{Notify, SemaphorePermit};

const REQUEST_LIMIT: usize = 16;
const PER_HOST: usize = 16;
const MAX_HOSTS: usize = 256;

static SCHEDULER: LazyLock<Scheduler> = LazyLock::new(Scheduler::default);

pub(crate) fn scheduler() -> &'static Scheduler { &SCHEDULER }

#[derive(Debug)]
struct Host {
	active: usize,
	last_used: Instant,
}

#[derive(Debug, Default)]
struct State {
	active: usize,
	hosts: HashMap<String, Host>,
}

#[derive(Debug, Default)]
struct Inner {
	state: Mutex<State>,
	notify: Notify,
}

/// Bounds request streams, not physical HTTP/2 sockets.
#[derive(Debug, Default)]
pub(crate) struct Scheduler { inner: Arc<Inner> }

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
			return Err(Failure::new(FailureKind::Policy, "Invalid download budget authority"));
		}
		let authority = authority.to_ascii_lowercase();
		local_wait(async {
			let admission = self.admit(&authority).await;
			let permit = global.0.acquire().await
				.map_err(|_| Failure::new(FailureKind::Local, "Global download budget is closed"))?;
			Ok(BudgetGuard { _global: permit, _admission: admission })
		}).await.map_err(Failure::cancelled)?
	}

	async fn admit(&self, authority: &str) -> Admission {
		loop {
			let notified = self.inner.notify.notified();
			tokio::pin!(notified);
			notified.as_mut().enable();
			if let Some(admission) = self.try_admit(authority, Instant::now()) { return admission; }
			notified.await;
		}
	}

	fn try_admit(&self, authority: &str, now: Instant) -> Option<Admission> {
		let mut state = self.inner.state.lock();
		if state.active >= REQUEST_LIMIT { return None; }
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
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Duration;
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
	async fn queued_requests_do_not_reserve_global_permits_and_release_on_drop() {
		let scheduler = Scheduler::default();
		let global = FetchSemaphore(Semaphore::new(REQUEST_LIMIT + 1));
		let mut guards = Vec::new();
		for _ in 0..REQUEST_LIMIT { guards.push(scheduler.acquire(&global, "entry.test").await.unwrap()); }
		{
			let waiting = scheduler.acquire(&global, "cdn.test");
			tokio::pin!(waiting);
			tokio::select! {
				biased;
				_ = &mut waiting => panic!("admission must wait"),
				_ = tokio::task::yield_now() => {}
			}
			assert_eq!(global.0.available_permits(), 1);
		}
		drop(guards);
		assert_eq!(global.0.available_permits(), REQUEST_LIMIT + 1);
		assert_eq!(scheduler.inner.state.lock().active, 0);
	}

	#[tokio::test]
	async fn local_queue_outlives_network_deadlines_and_returns_admission_on_drop() {
		let scheduler = Scheduler::default();
		let global = FetchSemaphore(Semaphore::new(0));
		{
			let waiting = scheduler.acquire(&global, "cdn.test");
			tokio::pin!(waiting);
			assert!(tokio::time::timeout(Duration::from_millis(10), &mut waiting).await.is_err());
			assert_eq!(scheduler.inner.state.lock().active, 1);
			global.0.add_permits(1);
			let guard = waiting.await.unwrap();
			drop(guard);
		}
		assert_eq!(scheduler.inner.state.lock().active, 0);
		assert_eq!(global.0.available_permits(), 1);
		{
			let _held = global.0.acquire().await.unwrap();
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

	#[test]
	fn request_host_and_table_limits_are_fixed_and_bounded() {
		let scheduler = Scheduler::default();
		let now = Instant::now();
		let guards: Vec<_> = (0..REQUEST_LIMIT).map(|_| scheduler.try_admit("one.test", now).unwrap()).collect();
		assert!(scheduler.try_admit("one.test", now).is_none());
		assert!(scheduler.try_admit("two.test", now).is_none());
		drop(guards);
		for index in 0..MAX_HOSTS * 2 { drop(scheduler.try_admit(&format!("host{index}.test"), now)); }
		assert!(scheduler.inner.state.lock().hosts.len() <= MAX_HOSTS);
		assert_eq!(scheduler.inner.state.lock().active, 0);
	}
}
