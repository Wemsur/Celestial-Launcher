use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::watch;
use uuid::Uuid;

static CONTROLS: LazyLock<Mutex<HashMap<Uuid, Arc<InstallControl>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

tokio::task_local! {
    pub(crate) static CURRENT_INSTALL: Arc<InstallControl>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Running,
    Paused,
    Canceling,
    Finishing,
}

#[derive(Debug)]
pub(crate) struct InstallControl {
    mode: watch::Sender<Mode>,
}

impl InstallControl {
    pub(super) fn set_paused(&self, paused: bool) -> crate::Result<()> {
        let mut accepted = false;
        self.mode.send_modify(|mode| {
            if matches!(mode, Mode::Running | Mode::Paused) {
                *mode = if paused { Mode::Paused } else { Mode::Running };
                accepted = true;
            }
        });
        if accepted { Ok(()) } else { Err(unavailable()) }
    }

    pub(super) fn cancel(&self) -> crate::Result<()> {
        let mut accepted = false;
        self.mode.send_modify(|mode| {
            if *mode != Mode::Finishing {
                *mode = Mode::Canceling;
                accepted = true;
            }
        });
        if accepted { Ok(()) } else { Err(unavailable()) }
    }

    pub(super) fn is_canceling(&self) -> bool {
        *self.mode.borrow() == Mode::Canceling
    }

    pub(crate) async fn checkpoint(&self) -> crate::Result<()> {
        let mut mode = self.mode.subscribe();
        loop {
            let current = *mode.borrow_and_update();
            match current {
                Mode::Running => return Ok(()),
                Mode::Canceling => return Err(canceled()),
                Mode::Finishing => return Err(unavailable()),
                Mode::Paused => {}
            }
            mode.changed().await.map_err(|_| unavailable())?;
        }
    }

    pub(super) async fn canceled(&self) {
        let mut mode = self.mode.subscribe();
        loop {
            if *mode.borrow_and_update() == Mode::Canceling {
                return;
            }
            if mode.changed().await.is_err() {
                return;
            }
        }
    }

    pub(super) async fn finish_work(&self) -> crate::Result<()> {
        loop {
            self.checkpoint().await?;
            if self.mode.send_if_modified(|mode| {
                if *mode != Mode::Running {
                    return false;
                }
                *mode = Mode::Finishing;
                true
            }) {
                return Ok(());
            }
        }
    }

    pub(super) fn finish_failed(&self) {
        self.mode.send_modify(|mode| {
            if *mode != Mode::Canceling {
                *mode = Mode::Finishing;
            }
        });
    }
}

pub(super) struct Registration {
    job_id: Uuid,
    pub control: Arc<InstallControl>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut controls =
            CONTROLS.lock().unwrap_or_else(|error| error.into_inner());
        if controls
            .get(&self.job_id)
            .is_some_and(|current| Arc::ptr_eq(current, &self.control))
        {
            controls.remove(&self.job_id);
        }
    }
}

pub(super) fn register(job_id: Uuid) -> Registration {
    let (mode, _) = watch::channel(Mode::Running);
    let control = Arc::new(InstallControl { mode });
    CONTROLS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(job_id, control.clone());
    Registration { job_id, control }
}

pub(super) fn get(job_id: Uuid) -> Option<Arc<InstallControl>> {
    CONTROLS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&job_id)
        .cloned()
}

pub(super) fn snapshot(job_id: Uuid) -> (bool, bool, bool) {
    let Some(control) = get(job_id) else {
        return (false, false, false);
    };
    let mode = *control.mode.borrow();
    (
        mode == Mode::Paused,
        mode == Mode::Canceling,
        matches!(mode, Mode::Running | Mode::Paused),
    )
}

pub(super) async fn checkpoint(job_id: Uuid) -> crate::Result<()> {
    if let Some(control) = get(job_id) {
        control.checkpoint().await?;
    }
    Ok(())
}

fn unavailable() -> crate::Error {
    crate::ErrorKind::InputError(
        "install job is no longer controllable".to_string(),
    )
    .into()
}

fn canceled() -> crate::Error {
    crate::ErrorKind::InputError("install was canceled".to_string()).into()
}

/// Network deadlines and rate samples exclude time spent paused.
pub(crate) async fn network_step<F: std::future::Future>(
	timeout: std::time::Duration,
	future: F,
) -> crate::Result<Option<(F::Output, std::time::Duration)>> {
	let mut future = Box::pin(future);
	let Ok(control) = CURRENT_INSTALL.try_with(Clone::clone) else {
		let start = std::time::Instant::now();
		return Ok(tokio::time::timeout(timeout, future).await.ok().map(|output| (output, start.elapsed())));
	};
	let mut mode = control.mode.subscribe();
	let mut elapsed = std::time::Duration::ZERO;
	loop {
		let current = *mode.borrow_and_update();
		match current {
			Mode::Canceling => return Err(canceled()),
			Mode::Finishing => return Err(unavailable()),
			Mode::Paused => { mode.changed().await.map_err(|_| unavailable())?; continue; }
			Mode::Running => {}
		}
		let start = std::time::Instant::now();
		let deadline = tokio::time::sleep(timeout.saturating_sub(elapsed));
		tokio::pin!(deadline);
		tokio::select! {
			biased;
			changed = mode.changed() => {
				changed.map_err(|_| unavailable())?;
				elapsed = elapsed.saturating_add(start.elapsed());
			}
			output = &mut future => return Ok(Some((output, elapsed.saturating_add(start.elapsed())))),
			() = &mut deadline => return Ok(None),
		}
	}
}

#[cfg(test)]
mod network_tests {
	use super::*;
	use std::time::Duration;

	#[tokio::test]
	async fn cache_validation_never_turns_cancellation_into_corruption() {
		let registration = register(Uuid::new_v4());
		let control = registration.control.clone();
		control.cancel().unwrap();
		CURRENT_INSTALL.scope(control, async {
			let directory = tempfile::tempdir().unwrap();
			let path = directory.path().join("cached");
			tokio::fs::write(&path, b"invalid JSON").await.unwrap();
			let integrity = crate::util::minecraft_download::types::Integrity {
				sha1: None, size: None, kind: crate::util::minecraft_download::types::ContentKind::Json,
			};
			assert!(crate::util::minecraft_download::validate_cached_file(&path, &integrity).await.is_err());
		}).await;
	}

	#[tokio::test]
	async fn local_wait_has_no_deadline_and_is_pause_cancel_aware() {
		let registration = register(Uuid::new_v4());
		let control = registration.control.clone();
		CURRENT_INSTALL.scope(control.clone(), async {
			let (send, receive) = tokio::sync::oneshot::channel::<()>();
			let waiting = local_wait(receive);
			tokio::pin!(waiting);
			tokio::select! {
				biased;
				_ = &mut waiting => panic!("local wait must remain pending"),
				_ = tokio::task::yield_now() => {}
			}
			control.set_paused(true).unwrap();
			send.send(()).unwrap();
			tokio::select! {
				biased;
				_ = &mut waiting => panic!("paused local work must not complete"),
				_ = tokio::task::yield_now() => {}
			}
			control.cancel().unwrap();
			assert!(waiting.await.is_err());
		}).await;
	}

	#[tokio::test]
	async fn in_flight_pause_does_not_consume_network_budget() {
		let registration = register(Uuid::new_v4());
		let control = registration.control.clone();
		CURRENT_INSTALL.scope(control.clone(), async {
			let (send, receive) = tokio::sync::oneshot::channel::<()>();
			let step = network_step(Duration::from_secs(1), receive);
			tokio::pin!(step);
			tokio::select! {
				biased;
				_ = &mut step => panic!("receive must be pending"),
				_ = tokio::task::yield_now() => {}
			}
			control.set_paused(true).unwrap();
			tokio::select! {
				_ = &mut step => panic!("paused network operation must not finish or time out"),
				_ = tokio::time::sleep(Duration::from_millis(1100)) => {}
			}
			control.set_paused(false).unwrap();
			send.send(()).unwrap();
			let (output, active) = step.await.unwrap().unwrap();
			output.unwrap();
			assert!(active < Duration::from_secs(1));
		}).await;
	}

	#[tokio::test]
	async fn cancellation_drops_all_pending_download_branches() {
		for paused in [false, true] {
			let registration = register(Uuid::new_v4());
			let control = registration.control.clone();
			let budget = tokio::sync::Semaphore::new(1);
			CURRENT_INSTALL.scope(control.clone(), async {
				let step = download_step(async {
					let _permit = budget.acquire().await.unwrap();
					tokio::join!(std::future::pending::<()>(), std::future::pending::<()>());
				});
				tokio::pin!(step);
				tokio::select! {
					biased;
					_ = &mut step => panic!("download branches must be pending"),
					_ = tokio::task::yield_now() => {}
				}
				assert_eq!(budget.available_permits(), 0);
				control.set_paused(paused).unwrap();
				control.cancel().unwrap();
				assert!(tokio::time::timeout(Duration::from_secs(1), step).await.unwrap().is_err());
				assert_eq!(budget.available_permits(), 1);
			}).await;
		}
	}

	#[tokio::test]
	async fn cancellation_interrupts_paused_network_operation() {
		let registration = register(Uuid::new_v4());
		let control = registration.control.clone();
		control.set_paused(true).unwrap();
		CURRENT_INSTALL.scope(control.clone(), async {
			let step = network_step(Duration::from_secs(1), std::future::pending::<()>());
			tokio::pin!(step);
			tokio::select! {
				biased;
				_ = &mut step => panic!("paused operation must wait"),
				_ = tokio::task::yield_now() => {}
			}
			control.cancel().unwrap();
			assert!(step.await.is_err());
		}).await;
	}
}

/// Waits for local scheduler work without imposing a network deadline.
pub(crate) async fn local_wait<F: std::future::Future>(future: F) -> crate::Result<F::Output> {
	let future = Box::pin(future);
	let Ok(control) = CURRENT_INSTALL.try_with(Clone::clone) else {
		return Ok(future.await);
	};
	let mut future = future;
	let mut mode = control.mode.subscribe();
	loop {
		let current = *mode.borrow_and_update();
		match current {
			Mode::Canceling => return Err(canceled()),
			Mode::Finishing => return Err(unavailable()),
			Mode::Paused => { mode.changed().await.map_err(|_| unavailable())?; continue; }
			Mode::Running => {}
		}
		tokio::select! {
			biased;
			changed = mode.changed() => { changed.map_err(|_| unavailable())?; }
			output = &mut future => {
				control.checkpoint().await?;
				return Ok(output);
			}
		}
	}
}

/// Boxes the download before polling so cancellation does not inherit its size.
pub(crate) fn download_step<F: std::future::Future>(
    future: F,
) -> impl std::future::Future<Output = crate::Result<F::Output>> {
    let future = Box::pin(future);
    async move {
        let Ok(control) = CURRENT_INSTALL.try_with(Clone::clone) else {
            return Ok(future.await);
        };
        control.checkpoint().await?;
        tokio::select! {
            biased;
            () = control.canceled() => Err(canceled()),
            output = future => {
                control.checkpoint().await?;
                Ok(output)
            }
        }
    }
}
