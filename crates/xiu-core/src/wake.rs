//! Small notifications for the window event loop. Workers keep bulk data in queues.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserEvent {
    /// Identifies a call in the window's command queue.
    Command { ticket: u64 },
    /// The reader has updated this tab.
    PtyOutput { tab: u64 },
    /// The waiter has the child's raw platform status.
    ChildExited { tab: u64, status: i32 },
    /// A screen reader came, left or asked for an action. What it asks waits in its own queue.
    Access,
    /// The operating system is ending the session.
    EndSession,
    /// Request a redraw.
    Wake,
}

impl UserEvent {
    /// Safe for diagnostics: tickets, tab ids and statuses never enter the record.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Command { .. } => "Command",
            Self::PtyOutput { .. } => "PtyOutput",
            Self::ChildExited { .. } => "ChildExited",
            Self::Access => "Access",
            Self::EndSession => "EndSession",
            Self::Wake => "Wake",
        }
    }
}

/// Cloneable worker handle. A rejected notification is counted once and discarded.
#[derive(Clone)]
pub struct WakeSender<P> {
    proxy: P,
    try_send: fn(&P, UserEvent) -> bool,
    dropped: Arc<AtomicUsize>,
}

impl<P> WakeSender<P> {
    /// The adapter returns true when the event was accepted.
    pub fn new(proxy: P, try_send: fn(&P, UserEvent) -> bool) -> Self {
        Self {
            proxy,
            try_send,
            dropped: Arc::default(),
        }
    }

    pub fn send(&self, event: UserEvent) {
        if !(self.try_send)(&self.proxy, event) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn dropped(&self) -> usize {
        self.dropped.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    #[test]
    fn notifications_are_small_sendable_queue_tickets() {
        fn sendable<T: Send>(_: T) {}
        assert!(size_of::<UserEvent>() <= 24);
        for (event, kind) in [
            (UserEvent::Command { ticket: 981 }, "Command"),
            (UserEvent::PtyOutput { tab: 372 }, "PtyOutput"),
            (
                UserEvent::ChildExited {
                    tab: 372,
                    status: -1,
                },
                "ChildExited",
            ),
            (UserEvent::Access, "Access"),
            (UserEvent::EndSession, "EndSession"),
            (UserEvent::Wake, "Wake"),
        ] {
            sendable(event);
            assert_eq!(event.kind(), kind);
        }
    }

    #[test]
    fn full_and_closed_receivers_drop_and_count_across_handles() {
        let (tx, rx) = sync_channel(1);
        let sender = WakeSender::new(tx, |proxy, event| proxy.try_send(event).is_ok());
        let worker = sender.clone();
        worker.send(UserEvent::Wake);
        worker.send(UserEvent::Command { ticket: 1 });
        assert_eq!(rx.try_recv(), Ok(UserEvent::Wake));
        assert_eq!(sender.dropped(), 1);
        drop(rx);
        worker.send(UserEvent::PtyOutput { tab: 2 });
        assert_eq!(sender.dropped(), 2);
    }
}
