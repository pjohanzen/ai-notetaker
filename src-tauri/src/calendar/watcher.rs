//! EventKit change observer with a zero-polling trailing-edge throttle.

use std::{
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use block2::RcBlock;
use objc2::{
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_event_kit::EKEventStoreChangedNotification;
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectProtocol};

use crate::contracts::{AppError, AppResult};

use super::eventkit;

const THROTTLE_INTERVAL: Duration = Duration::from_secs(1);

struct ThrottleState {
    pending: bool,
    last_fired: Option<Instant>,
    stopped: bool,
}

struct ThrottleInner {
    state: Mutex<ThrottleState>,
    cvar: Condvar,
}

/// Coalesces bursts of notifications so `on_change` runs at most once per `interval`,
/// while always delivering a trailing callback for notifications arriving during cooldown.
struct Throttle {
    inner: Arc<ThrottleInner>,
    worker: Option<JoinHandle<()>>,
}

impl Throttle {
    fn new(interval: Duration, on_change: Box<dyn Fn() + Send + Sync>) -> AppResult<Self> {
        let inner = Arc::new(ThrottleInner {
            state: Mutex::new(ThrottleState {
                pending: false,
                last_fired: None,
                stopped: false,
            }),
            cvar: Condvar::new(),
        });
        let worker_inner = Arc::clone(&inner);
        let worker = thread::Builder::new()
            .name("calendar-watcher-throttle".into())
            .spawn(move || {
                loop {
                    let mut guard = worker_inner
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    loop {
                        if guard.stopped {
                            return;
                        }
                        if !guard.pending {
                            guard = worker_inner
                                .cvar
                                .wait(guard)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            continue;
                        }
                        if let Some(last) = guard.last_fired {
                            let elapsed = last.elapsed();
                            if elapsed < interval {
                                let (next_guard, _) = worker_inner
                                    .cvar
                                    .wait_timeout(guard, interval - elapsed)
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                guard = next_guard;
                                continue;
                            }
                        }
                        guard.pending = false;
                        guard.last_fired = Some(Instant::now());
                        break;
                    }
                    drop(guard);
                    on_change();
                }
            })
            .map_err(|err| AppError::Storage(format!("Could not start calendar watcher: {err}")))?;

        Ok(Self {
            inner,
            worker: Some(worker),
        })
    }

    fn notifier(&self) -> Arc<ThrottleInner> {
        Arc::clone(&self.inner)
    }

    fn stop(&mut self) {
        let mut guard = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.stopped = true;
        drop(guard);
        self.inner.cvar.notify_all();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn trigger(inner: &ThrottleInner) {
    let mut guard = inner
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !guard.stopped {
        guard.pending = true;
        drop(guard);
        inner.cvar.notify_one();
    }
}

struct ObserverToken(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: The opaque token returned by `NSNotificationCenter::addObserverForName:...`
// is never dereferenced or mutated across threads; it is only retained until `Drop`,
// where it is passed once to `NSNotificationCenter::removeObserver:`.
unsafe impl Send for ObserverToken {}
// SAFETY: `ObserverToken` offers no `&self` mutation or unsynchronized access; the only
// operation on it happens under `&mut self` in `Drop`.
unsafe impl Sync for ObserverToken {}

/// Calls back when the calendar database changes, until dropped. Must stay `Send + Sync`.
pub struct CalendarWatcher {
    observer: Option<ObserverToken>,
    throttle: Throttle,
}

impl CalendarWatcher {
    pub fn start(on_change: Box<dyn Fn() + Send + Sync>) -> AppResult<Self> {
        let throttle = Throttle::new(THROTTLE_INTERVAL, on_change)?;
        let notifier = throttle.notifier();

        let store_ptr = eventkit::event_store_object_ptr();
        let block = RcBlock::new(move |_notification: std::ptr::NonNull<NSNotification>| {
            trigger(&notifier);
        });

        let center = NSNotificationCenter::defaultCenter();
        // SAFETY: `EKEventStoreChangedNotification` is a static `NSString`, `store_ptr`
        // points to our process-lived singleton `EKEventStore`, `queue: None` delivers
        // on the posting thread without touching any EventKit object, and `block` is
        // Send/Sync because it only captures `Arc<ThrottleInner>`.
        let observer = unsafe {
            let store_obj: &AnyObject = &*store_ptr;
            center.addObserverForName_object_queue_usingBlock(
                Some(EKEventStoreChangedNotification),
                Some(store_obj),
                None,
                &block,
            )
        };

        Ok(Self {
            observer: Some(ObserverToken(observer)),
            throttle,
        })
    }
}

impl Drop for CalendarWatcher {
    fn drop(&mut self) {
        if let Some(token) = self.observer.take() {
            let center = NSNotificationCenter::defaultCenter();
            // SAFETY: `token.0` was returned by `addObserverForName_object_queue_usingBlock`
            // on the default notification center, so it is a live Objective-C object.
            unsafe {
                let observer_obj: &AnyObject = &*Retained::as_ptr(&token.0).cast::<AnyObject>();
                center.removeObserver(observer_obj);
            }
        }
        self.throttle.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_watcher_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<CalendarWatcher>();
    }

    #[test]
    fn throttle_coalesces_burst_and_keeps_trailing_call() {
        let interval = Duration::from_millis(180);
        let calls = Arc::new(Mutex::new(Vec::<Instant>::new()));
        let calls_cb = Arc::clone(&calls);
        let mut throttle = Throttle::new(
            interval,
            Box::new(move || {
                calls_cb.lock().unwrap().push(Instant::now());
            }),
        )
        .unwrap();

        let notifier = throttle.notifier();
        // Trigger leading callback, wait for it to execute, then send a burst during cooldown.
        trigger(&notifier);
        let wait_start = Instant::now();
        while calls.lock().unwrap().is_empty() {
            assert!(
                wait_start.elapsed() < Duration::from_secs(2),
                "leading callback never fired"
            );
            thread::sleep(Duration::from_millis(1));
        }
        for _ in 0..9 {
            trigger(&notifier);
        }

        // Wait long enough for the trailing call to fire, then confirm no extras follow.
        thread::sleep(interval + Duration::from_millis(180));
        let recorded = calls.lock().unwrap().clone();
        assert_eq!(
            recorded.len(),
            2,
            "expected leading + trailing callback for burst, got {}",
            recorded.len()
        );
        let gap = recorded[1].duration_since(recorded[0]);
        assert!(
            gap >= interval,
            "expected callbacks spaced by at least {interval:?}, got {gap:?}"
        );

        throttle.stop();
    }
}
