//! When a page that moves is drawn again. The engine knows a page's time only from its host: with
//! none the page is a still, on which every animation that ends has ended.
use super::*;
use lhtml_engine::STILL;

/// No more than some sixty drawings a second.
const FRAME_MS: f32 = 16.;

#[derive(Default)]
pub(super) struct Clock {
    /// The host's time.
    pub(super) now: u64,
    /// When the page was first seen, in the host's time.
    started: Option<u64>,
    /// The page's time of its next change, once that was looked up.
    next: Option<Option<f32>>,
}

impl Clock {
    /// The page was drawn again, so it may change at another time.
    pub(super) fn forget(&mut self) {
        self.next = None;
    }

    fn age(&self) -> Option<f32> {
        Some(self.now.saturating_sub(self.started?) as f32)
    }
}

impl<T: TextSystem + GlyphRasterizer + Send> LocalPage<T> {
    pub(super) fn run(&mut self, moves: bool, now: u64) -> (bool, Option<u64>) {
        if self.failed() {
            return (false, None);
        }
        self.clock.now = now;
        let mut changed = false;
        let mut viewport = self.session.viewport();
        if viewport.reduced_motion == moves {
            viewport.reduced_motion = !moves;
            self.clock.started = None;
            changed = true;
            let set = self.repaint(|engine, session| {
                engine.set_viewport(session, viewport);
                engine.set_animation_time(session, if moves { 0. } else { STILL });
                true
            });
            if let Err(why) = set {
                log::warn!("{why}");
                return (true, None);
            }
            self.pan(self.origin);
        }
        let (moved, step) = self.step_on(moves);
        changed |= moved;
        if !moves {
            return (changed, None);
        }
        let started = *self.clock.started.get_or_insert(now);
        if let (Some(next), Some(age)) = (self.next_change(), self.clock.age())
            && next <= age
        {
            changed = true;
            if let Err(why) = self.catch_up() {
                log::warn!("{why}");
                return (true, None);
            }
        }
        let due = |next: f32| (started + next.ceil() as u64).max(now + 1);
        let next = self.next_change().map(due);
        (changed, next.into_iter().chain(step).min())
    }

    fn next_change(&mut self) -> Option<f32> {
        let session = &self.session;
        *self.clock.next.get_or_insert_with(|| {
            Engine::<T>::next_animation_change(
                session,
                Engine::<T>::animation_time(session),
                FRAME_MS,
            )
        })
    }

    /// Shows the page at its own time, if it has one.
    pub(super) fn catch_up(&mut self) -> Result<(), String> {
        let Some(age) = self.clock.age() else {
            return Ok(());
        };
        self.clock.forget();
        self.repaint(|engine, session| engine.set_animation_time(session, age))
    }
}
