//! What follows a failure: a panic contained where the rest can go on, the renderer started again a bounded
//! number of times, and a limit on how long an exit may take.
//!
//! A panic's own words can quote what was on the screen, so they are never logged from here: the panic hook has
//! already printed them to standard error.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::time::Duration;

/// Runs `work`; `None` when it panicked. The caller drops or replaces what the panic may have left half done.
pub(crate) fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

/// When a failed renderer is started again, on the caller's clock.
#[derive(Default)]
pub(crate) struct Rebuild {
    tries: u32,
    failed_at: Duration,
    due: Option<Duration>,
}

impl Rebuild {
    /// How many times in a row the renderer is started again before the window gives up.
    /// The first try is made at once, the next after 1 s, and each later one after twice the wait before: 31 s
    /// in all, so a driver that resets or is replaced has time to come back.
    pub(crate) const TRIES: u32 = 6;
    /// After this long without a failure the tries start over.
    const STEADY: Duration = Duration::from_secs(60);

    /// Drawing failed: whether it is tried again ([`Rebuild::due`]), or given up.
    pub(crate) fn failed(&mut self, now: Duration) -> bool {
        if now.saturating_sub(self.failed_at) >= Self::STEADY {
            self.tries = 0;
        }
        self.failed_at = now;
        self.due = None;
        if self.tries == Self::TRIES {
            return false;
        }
        let pause = (1u64 << self.tries) >> 1;
        self.due = Some(now.saturating_add(Duration::from_secs(pause)));
        self.tries += 1;
        true
    }

    pub(crate) fn due(&self) -> Option<Duration> {
        self.due
    }

    /// Whether the renderer is to be started now; asked once for each try.
    pub(crate) fn take_due(&mut self, now: Duration) -> bool {
        self.due.take_if(|due| now >= *due).is_some()
    }
}

/// Ends an exit that hangs (a device that never answers, an output nobody reads). Dropped, it does nothing.
pub(crate) struct Watchdog {
    _armed: SyncSender<()>,
}

/// How long an exit may take before [`Watchdog`] ends it.
pub(crate) const EXIT_LIMIT: Duration = Duration::from_secs(5);

/// How often the watchdog asks whether the exit has begun.
const POLL: Duration = Duration::from_millis(100);

impl Watchdog {
    /// Watches from its own thread: once `leaving` says so, `force` runs unless this is dropped within `limit`.
    pub(crate) fn start(
        leaving: impl Fn() -> bool + Send + 'static,
        limit: Duration,
        force: impl FnOnce() + Send + 'static,
    ) -> Option<Self> {
        let (armed, dropped) = mpsc::sync_channel::<()>(0);
        let watch = move || {
            while !leaving() {
                if dropped.recv_timeout(POLL) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
            if dropped.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                force();
            }
        };
        std::thread::Builder::new()
            .name("xiu-watchdog".into())
            .spawn(watch)
            .inspect_err(|_| log::warn!("the exit's watchdog could not start"))
            .ok()?;
        Some(Self { _armed: armed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn a_renderer_is_started_again_at_once_then_after_growing_pauses_then_given_up() {
        let mut r = Rebuild::default();
        assert!(!r.take_due(S));
        assert!(r.failed(S));
        assert!(r.take_due(S));
        assert!(!r.take_due(S), "one start for each failure");
        let mut now = S;
        for pause in [1, 2, 4, 8, 16] {
            assert!(r.failed(now));
            assert!(!r.take_due(now));
            now += pause * S;
            assert_eq!(r.due(), Some(now));
            assert!(r.take_due(now));
        }
        assert!(!r.failed(now));
        assert_eq!((r.due(), now), (None, 32 * S));
    }

    #[test]
    fn a_minute_without_a_failure_starts_the_tries_over() {
        let mut r = Rebuild::default();
        for n in 0..10 {
            assert!(r.failed(S * 60 * (n + 1)));
            assert_eq!(r.due(), Some(S * 60 * (n + 1)));
        }
    }

    #[test]
    fn the_watchdog_forces_only_an_exit_that_has_begun_and_overruns() {
        let leaving = Arc::new(AtomicBool::new(false));
        let (forced, force) = mpsc::channel();
        let asked = leaving.clone();
        let _watch = Watchdog::start(
            move || asked.load(Ordering::SeqCst),
            Duration::ZERO,
            move || forced.send(()).unwrap(),
        )
        .unwrap();
        assert!(force.recv_timeout(3 * POLL).is_err());
        leaving.store(true, Ordering::SeqCst);
        force.recv_timeout(5 * S).unwrap();
    }

    #[test]
    fn an_exit_within_the_limit_is_never_forced() {
        for begun in [false, true] {
            let (forced, force) = mpsc::channel::<()>();
            let watch = Watchdog::start(
                move || begun,
                Duration::from_secs(3600),
                move || forced.send(()).unwrap(),
            );
            drop(watch.unwrap());
            // the thread ends, and its `force` is dropped unused
            assert_eq!(
                force.recv_timeout(5 * S),
                Err(RecvTimeoutError::Disconnected)
            );
        }
    }
}
