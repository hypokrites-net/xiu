//! The end of all tabs at once, without a question: when the window is closed, when the system signs out, and after a
//! failure. The system can end the process when its budget expires. Never join a worker.
use super::Tab;
use super::closing::StartedAs;
use crate::recover::guarded;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use xiu_pty::close::{Act, Closer, Runs};
use xiu_pty::session::Session;

type Registered = (u64, Arc<Session>, StartedAs);

#[derive(Default, Clone)]
pub(crate) struct Sessions(Arc<Mutex<Vec<Registered>>>);

impl Sessions {
    /// The list stays whole at every step, so it is read even after a panic that held it.
    fn list(&self) -> MutexGuard<'_, Vec<Registered>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn register(&self, tab: &Tab) {
        let mut sessions = self.list();
        sessions.retain(|(existing, ..)| *existing != tab.id);
        sessions.push((tab.id, tab.session.clone(), tab.started()));
    }

    pub(crate) fn remove(&self, id: u64) {
        self.list().retain(|(existing, ..)| *existing != id);
    }
}

/// Clock decisions for one tab. The caller does the I/O and brings back the
/// next sample. Once the budget is spent, no sample is asked for.
struct Plan {
    started: StartedAs,
    closer: Closer,
    exit_until: Option<Duration>,
    retry: Option<Duration>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Budget {
    /// Xiu failed (at its start, or later): no time for Ctrl+C, only for the close.
    Failure,
    /// Windows signs out, and on every system the window is closed: no more than Windows allows.
    Windows,
    #[cfg(any(unix, test))]
    Sigterm,
}

impl Budget {
    fn interrupt(self) -> Duration {
        match self {
            Self::Failure => Duration::ZERO,
            Self::Windows => Duration::from_secs(3),
            #[cfg(any(unix, test))]
            Self::Sigterm => xiu_pty::close::INTERRUPT_WAIT,
        }
    }
}

pub(crate) struct Shutdown {
    tabs: Vec<(Arc<Session>, Plan)>,
    hangup_at: Duration,
    next: Duration,
}

impl Shutdown {
    pub(crate) fn start(
        sessions: &Sessions,
        budget: Budget,
        now: Duration,
        save: impl FnOnce(),
    ) -> Self {
        if guarded(save).is_err() {
            log::error!("term.close: end-session save failed; the tabs are closed all the same");
        }
        let sessions = sessions.list().clone();
        let tabs = sessions
            .into_iter()
            .map(|(id, session, started)| {
                let (closer, first) = Closer::shutdown(now);
                if first == Act::Interrupt && !budget.interrupt().is_zero() {
                    session.interrupt();
                }
                log::info!("term.close: tab={id} question=none answer=none how=end-session");
                (
                    session,
                    Plan {
                        started,
                        closer,
                        exit_until: None,
                        retry: None,
                    },
                )
            })
            .collect();
        Self {
            tabs,
            hangup_at: now.saturating_add(budget.interrupt()),
            next: now,
        }
    }

    /// Returns the next wake on the caller's monotonic clock. None means exit.
    pub(crate) fn tick(&mut self, now: Duration) -> Option<Duration> {
        self.tick_with(now, Session::close)
    }

    fn tick_with(
        &mut self,
        now: Duration,
        mut close: impl FnMut(&Session) -> std::io::Result<()>,
    ) -> Option<Duration> {
        if now < self.next {
            return Some(self.next);
        }
        let hard_end = self.hangup_at.saturating_add(Duration::from_secs(1));
        self.tabs.retain_mut(|(session, plan)| {
            // A panic over one tab must neither keep the others open nor move the deadline.
            let hangup = if let Some(until) = plan.exit_until {
                if now >= until {
                    return false;
                }
                plan.retry.take_if(|due| now >= *due).is_some()
            } else {
                // At the deadline the answer no longer matters, and a stuck tab may never give it.
                let hangup = now >= self.hangup_at || {
                    let runs = guarded(|| plan.started.still_runs(session));
                    plan.closer.tick(now, &runs.unwrap_or(Runs::Unknown)) == Some(Act::Hangup)
                };
                if hangup {
                    let from = now.min(self.hangup_at);
                    plan.exit_until = Some(from.saturating_add(Duration::from_secs(1)));
                }
                hangup
            };
            if hangup && !matches!(guarded(|| close(session)), Ok(Ok(()))) {
                // Failure to schedule the closer is retryable. Keep the original
                // deadline, including if every attempt during the grace fails.
                let until = plan.exit_until.unwrap();
                plan.retry = Some(now.saturating_add(Duration::from_millis(100)).min(until));
                log::warn!("term.close: end-session graceful close could not start");
            }
            now < hard_end
        });
        if self.tabs.is_empty() {
            return None;
        }
        self.next = self
            .tabs
            .iter()
            .map(|(_, plan)| {
                plan.retry.or(plan.exit_until).unwrap_or_else(|| {
                    now.saturating_add(Duration::from_millis(500))
                        .min(self.hangup_at)
                })
            })
            .min()
            .unwrap();
        Some(self.next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Harness;
    use std::sync::atomic::Ordering;
    use xiu_pty::Proc;
    use xiu_pty::lifecycle::Kind;

    #[test]
    fn failed_start_hangs_up_immediately_and_keeps_the_exit_grace() {
        let h = Harness::new(Kind::Linux);
        h.running.lock().unwrap().as_mut().unwrap().push(Proc {
            pid: 72,
            name: "active".into(),
            idle_helper: false,
        });
        let registry = Sessions::default();
        registry.register(&h.tab);
        let mut run = Shutdown::start(&registry, Budget::Failure, Duration::ZERO, || {});
        assert_eq!(run.tick(Duration::ZERO), Some(Duration::from_secs(1)));
        h.closed.recv_timeout(Duration::from_secs(4)).unwrap();
        assert!(h.writes.try_recv().is_err());
        assert_eq!(run.tick(Duration::from_secs(1)), None);
        assert_eq!(h.forced.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_failed_close_retries_without_extending_the_exit_grace() {
        let h = Harness::new(Kind::Linux);
        let registry = Sessions::default();
        registry.register(&h.tab);
        let mut run = Shutdown::start(&registry, Budget::Windows, Duration::ZERO, || {});
        assert_eq!(
            run.tick_with(Duration::ZERO, |_| Err(
                std::io::ErrorKind::WouldBlock.into()
            )),
            Some(Duration::from_millis(100))
        );
        assert!(h.closed.try_recv().is_err());
        assert_eq!(
            run.tick(Duration::from_millis(100)),
            Some(Duration::from_secs(1))
        );
        h.closed.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(run.tick(Duration::from_secs(1)), None);
        assert_eq!(h.forced.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn every_shutdown_saves_first_interrupts_then_gracefully_closes_on_its_budget() {
        for budget in [Budget::Windows, Budget::Sigterm] {
            let h = Harness::new(Kind::Linux);
            h.running.lock().unwrap().as_mut().unwrap().push(Proc {
                pid: 72,
                name: "active".into(),
                idle_helper: false,
            });
            let sessions = Sessions::default();
            sessions.register(&h.tab);
            let mut saved = false;
            let mut run = Shutdown::start(&sessions, budget, Duration::ZERO, || {
                // A worker acknowledgement makes this an order check even if
                // the caller and writer run at very different speeds.
                h.tab.session.key(b"save");
                assert_eq!(
                    h.writes.recv_timeout(Duration::from_secs(4)).unwrap(),
                    b"save"
                );
                assert!(h.closed.try_recv().is_err());
                saved = true;
            });
            assert!(saved);
            assert_eq!(h.writes.recv_timeout(Duration::from_secs(4)).unwrap(), [3]);
            let due = if budget == Budget::Windows { 3 } else { 10 };
            for half in 0..due * 2 {
                assert_eq!(
                    run.tick(Duration::from_millis(500 * half)),
                    Some(Duration::from_millis(500 * (half + 1)))
                );
                assert!(h.closed.try_recv().is_err());
            }
            assert_eq!(
                run.tick(Duration::from_secs(due)),
                Some(Duration::from_secs(due + 1))
            );
            h.closed.recv_timeout(Duration::from_secs(4)).unwrap();
            assert_eq!(run.tick(Duration::from_secs(due + 1)), None);
            assert_eq!(h.forced.load(Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn a_tab_that_never_answers_is_closed_at_the_deadline_without_being_asked() {
        let h = Harness::new(Kind::Linux);
        let registry = Sessions::default();
        registry.register(&h.tab);
        let mut run = Shutdown::start(&registry, Budget::Windows, Duration::ZERO, || {});
        // whoever asks what runs in the tab waits for as long as this is held
        let stuck = h.running.lock().unwrap();
        let (done, ticked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let next = run.tick(Duration::from_secs(3));
            let _ = done.send((next, run.tick(Duration::from_secs(4))));
        });
        assert_eq!(
            ticked.recv_timeout(Duration::from_secs(4)),
            Ok((Some(Duration::from_secs(4)), None))
        );
        h.closed.recv_timeout(Duration::from_secs(4)).unwrap();
        drop(stuck);
        assert_eq!(h.forced.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_panic_over_the_save_or_one_tab_leaves_no_other_tab_open() {
        let (broken, sound) = (
            Harness::numbered(1, Kind::Linux),
            Harness::numbered(2, Kind::Linux),
        );
        let registry = Sessions::default();
        for h in [&broken, &sound] {
            registry.register(&h.tab);
        }
        // the stand-in panics on its poisoned list, and the registry's lock is poisoned too
        assert!(
            guarded(|| -> () {
                let _tab = broken.running.lock();
                let _registry = registry.list();
                panic!("a worker failed")
            })
            .is_err()
        );
        let mut run = Shutdown::start(&registry, Budget::Windows, Duration::ZERO, || {
            panic!("the save failed")
        });
        // the sound one is idle and closes now; the broken one waits for the deadline
        assert_eq!(run.tick(Duration::ZERO), Some(Duration::from_millis(500)));
        sound.closed.recv_timeout(Duration::from_secs(4)).unwrap();
        assert!(broken.closed.try_recv().is_err());
        assert_eq!(
            run.tick(Duration::from_secs(3)),
            Some(Duration::from_secs(4))
        );
        broken.closed.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(run.tick(Duration::from_secs(4)), None);
    }

    #[test]
    fn a_close_that_never_starts_or_panics_is_given_up_at_the_end_of_the_grace() {
        for panics in [false, true] {
            let h = Harness::new(Kind::Linux);
            let registry = Sessions::default();
            registry.register(&h.tab);
            let mut run = Shutdown::start(&registry, Budget::Failure, Duration::ZERO, || {});
            let (mut now, mut tries) = (Duration::ZERO, 0);
            while let Some(at) = run.tick_with(now, |_| {
                tries += 1;
                assert!(!panics, "the close failed");
                Err(std::io::ErrorKind::OutOfMemory.into())
            }) {
                assert!(at > now, "the deadline must come");
                now = at;
            }
            assert_eq!((now, tries), (Duration::from_secs(1), 10));
            assert_eq!(h.forced.load(Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn an_idle_session_hangs_up_on_the_first_tick_even_with_time_left() {
        let h = Harness::new(Kind::Conpty);
        let registry = Sessions::default();
        registry.register(&h.tab);
        let mut run = Shutdown::start(&registry, Budget::Windows, Duration::ZERO, || {});
        assert_eq!(run.tick(Duration::ZERO), Some(Duration::from_secs(1)));
        h.closed.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(run.tick(Duration::from_secs(1)), None);
        assert_eq!(h.forced.load(Ordering::SeqCst), 0);
    }
}
