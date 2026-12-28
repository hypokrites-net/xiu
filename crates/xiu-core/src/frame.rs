//! Drawing a frame, and what follows when one is not presented: kept apart from wgpu and the
//! window so it can be tested with stand-ins.
//!
//! [`present`] asks the surface for its next texture and draws into it. A surface that is out of
//! date or lost is reconfigured and asked once more, and a timeout is asked once more; when no
//! frame was presented the caller is told whether to ask for a redraw now or once the window is
//! visible again ([`FrameOutcome`]), so a frame is never dropped without anything following it.
//! [`Misses`] stops the redraws after [`MAX_MISSES_IN_A_ROW`] (a surface that keeps failing would
//! otherwise spin the event loop), and [`FirstFrame`] keeps the window off the screen until a
//! frame has actually been presented.

/// What the surface gave when asked for its next texture (wgpu's `CurrentSurfaceTexture`).
#[derive(Debug)]
pub enum Acquired<T> {
    /// A texture to draw into.
    Ready(T),
    /// A texture to draw into, but the surface should be reconfigured after this frame.
    Suboptimal(T),
    /// The surface no longer fits the window (resized, moved between monitors).
    Outdated,
    /// The surface was lost.
    Lost,
    /// No texture came in time.
    Timeout,
    /// The window cannot be seen (minimised, covered, on another desktop).
    Occluded,
    /// The texture failed wgpu's validation.
    Validation,
}

/// A surface a frame can be drawn on: wgpu's in the renderer, stand-ins in the tests.
pub trait FrameSurface {
    type Texture;
    /// The next texture to draw into, or why there is none.
    fn acquire(&mut self) -> Acquired<Self::Texture>;
    /// Configures the surface again with its current size.
    fn reconfigure(&mut self);
    /// Draws the frame (all black) into the texture and presents it.
    fn draw(&mut self, texture: Self::Texture);
}

/// When to try again after a frame was not presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    /// At once: ask the window for a redraw.
    Now,
    /// At once, but the surface was lost even after it was configured again: if it stays so, only a new one draws.
    Lost,
    /// Once the window can be seen again (the OS says so; nothing to ask for until then).
    WhenVisible,
}

/// What came of drawing a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameOutcome {
    /// The frame is on the surface.
    Presented,
    /// No frame was presented; try again as said.
    Missed(Retry),
}

/// How many times a frame is asked for in one [`present`]: the first time, and once more after
/// the surface was reconfigured or timed out.
pub const ATTEMPTS: u32 = 2;

/// Draws one frame on `surface`, reconfiguring it and asking once more when it is out of date or
/// lost, and asking once more after a timeout.
pub fn present<S: FrameSurface>(surface: &mut S) -> FrameOutcome {
    let mut retry = Retry::Now;
    for attempt in 1..=ATTEMPTS {
        let acquired = surface.acquire();
        retry = if matches!(acquired, Acquired::Lost) {
            Retry::Lost
        } else {
            Retry::Now
        };
        match acquired {
            Acquired::Ready(texture) => {
                surface.draw(texture);
                return FrameOutcome::Presented;
            }
            Acquired::Suboptimal(texture) => {
                // drawn now, reconfigured for the next one
                surface.draw(texture);
                surface.reconfigure();
                return FrameOutcome::Presented;
            }
            Acquired::Outdated | Acquired::Lost => {
                log::debug!(
                    "the surface is out of date or lost (attempt {attempt}): reconfiguring"
                );
                surface.reconfigure();
            }
            Acquired::Timeout => log::debug!("no surface texture in time (attempt {attempt})"),
            Acquired::Occluded => return FrameOutcome::Missed(Retry::WhenVisible),
            Acquired::Validation => {
                log::warn!("the surface's texture failed validation: no frame this time");
                return FrameOutcome::Missed(Retry::Now);
            }
        }
    }
    FrameOutcome::Missed(retry)
}

/// The most frames missed in a row before Xiu stops asking for redraws (until something else,
/// a resize or the window shown again, asks for one).
pub const MAX_MISSES_IN_A_ROW: u32 = 30;

/// What to do after a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Nothing: the frame is on the surface.
    Nothing,
    /// Ask the window for a redraw.
    Redraw,
    /// Wait until the window can be seen again, then redraw.
    WaitUntilVisible,
    /// Too many frames missed in a row: stop asking.
    GiveUp,
    /// Too many missed in a row, and the surface is lost: nothing but a new renderer brings it back.
    Renew,
}

/// Frames missed in a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Misses(u32);

impl Misses {
    pub fn new() -> Self {
        Misses(0)
    }

    pub fn in_a_row(&self) -> u32 {
        self.0
    }

    /// The window changed (resized, or can be seen again): the retries start over.
    pub fn rearm(&mut self) {
        self.0 = 0;
    }

    /// What follows a frame's outcome.
    pub fn after(&mut self, outcome: FrameOutcome) -> Next {
        match outcome {
            FrameOutcome::Presented => {
                self.0 = 0;
                Next::Nothing
            }
            FrameOutcome::Missed(retry) => {
                self.0 = self.0.saturating_add(1);
                if self.0 > MAX_MISSES_IN_A_ROW && retry == Retry::Lost {
                    Next::Renew
                } else if self.0 > MAX_MISSES_IN_A_ROW {
                    Next::GiveUp
                } else if retry == Retry::WhenVisible {
                    Next::WaitUntilVisible
                } else {
                    Next::Redraw
                }
            }
        }
    }
}

/// The first frame: the window stays off the screen until one is presented.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FirstFrame {
    misses: Misses,
}

/// What to do after an attempt at the first frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstStep {
    /// Put the window on the screen: its first frame is presented.
    Reveal,
    /// Keep it off the screen and try again shortly.
    TryAgain,
    /// No first frame after [`MAX_MISSES_IN_A_ROW`] attempts: say so and end.
    GiveUp,
}

/// How many times the first frame is tried before giving up: the count [`FirstFrame`] ends at.
pub const FIRST_FRAME_TRIES: u32 = MAX_MISSES_IN_A_ROW + 1;

/// Whether a retry set for `next` is due at `now` (none set: due). Other wakes of the event loop
/// before it (moves, resizes, focus while the window opens) do not use up the tries.
pub fn retry_due(now: std::time::Instant, next: Option<std::time::Instant>) -> bool {
    next.is_none_or(|at| now >= at)
}

impl FirstFrame {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn after(&mut self, outcome: FrameOutcome) -> FirstStep {
        match self.misses.after(outcome) {
            Next::Nothing => FirstStep::Reveal,
            Next::GiveUp | Next::Renew => FirstStep::GiveUp,
            // hidden, the window is never visible to the OS: polled instead of waited for
            Next::Redraw | Next::WaitUntilVisible => FirstStep::TryAgain,
        }
    }
}

/// How long one frame is in the making: from its start to its hand-over to the system, without the waits for the
/// screen in between. Every time is the caller's, so nothing here reads a clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Making {
    since: std::time::Instant,
    spent: std::time::Duration,
    waits: bool,
}

impl Making {
    pub fn start(now: std::time::Instant) -> Self {
        Making {
            since: now,
            spent: std::time::Duration::ZERO,
            waits: false,
        }
    }

    /// The wait for the screen begins, or is over: what lies between the two is not counted.
    pub fn wait(&mut self, now: std::time::Instant, waits: bool) {
        self.spent = self.spent(now);
        self.since = now;
        self.waits = waits;
    }

    pub fn spent(&self, now: std::time::Instant) -> std::time::Duration {
        if self.waits {
            return self.spent;
        }
        self.spent + now.saturating_duration_since(self.since)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A screen of 60 Hz holds most frames back for some 16 ms. Were that counted, every frame would seem as slow as
    /// the screen, however fast it was made.
    #[test]
    fn a_frame_takes_as_long_as_its_making_without_the_wait_for_the_screen() {
        let start = std::time::Instant::now();
        let ms = std::time::Duration::from_millis;
        let mut making = Making::start(start);
        assert_eq!(making.spent(start + ms(3)), ms(3));
        making.wait(start + ms(3), true);
        assert_eq!(making.spent(start + ms(10)), ms(3));
        making.wait(start + ms(15), false);
        // A surface that was out of date is asked again, and that is a second wait.
        making.wait(start + ms(16), true);
        making.wait(start + ms(30), false);
        assert_eq!(making.spent(start + ms(31)), ms(5));
    }

    #[test]
    fn a_change_after_giving_up_asks_for_frames_again() {
        let mut m = Misses::new();
        for _ in 0..FIRST_FRAME_TRIES {
            m.after(FrameOutcome::Missed(Retry::Now));
        }
        assert_eq!(m.after(FrameOutcome::Missed(Retry::Now)), Next::GiveUp);
        m.rearm();
        assert_eq!(m.after(FrameOutcome::Missed(Retry::Now)), Next::Redraw);
    }

    #[test]
    fn a_wake_before_the_retry_time_does_not_try_again() {
        let now = std::time::Instant::now();
        let later = now + std::time::Duration::from_millis(16);
        assert!(!retry_due(now, Some(later)));
        assert!(retry_due(later, Some(later)));
        assert!(retry_due(now, None));
    }

    #[test]
    fn the_first_frame_gives_up_on_the_counted_try() {
        let mut f = FirstFrame::new();
        for _ in 1..FIRST_FRAME_TRIES {
            assert_eq!(
                f.after(FrameOutcome::Missed(Retry::Now)),
                FirstStep::TryAgain
            );
        }
        assert_eq!(f.after(FrameOutcome::Missed(Retry::Now)), FirstStep::GiveUp);
    }

    /// A surface that answers from a list, and notes what was done with it.
    #[derive(Default)]
    struct StandIn {
        answers: VecDeque<Acquired<u32>>,
        asked: u32,
        reconfigured: u32,
        drawn: Vec<u32>,
    }

    impl StandIn {
        fn answering(answers: Vec<Acquired<u32>>) -> Self {
            StandIn {
                answers: answers.into(),
                ..Default::default()
            }
        }
    }

    impl FrameSurface for StandIn {
        type Texture = u32;
        fn acquire(&mut self) -> Acquired<u32> {
            self.asked += 1;
            self.answers.pop_front().expect("asked more than answered")
        }
        fn reconfigure(&mut self) {
            self.reconfigured += 1;
        }
        fn draw(&mut self, texture: u32) {
            self.drawn.push(texture);
        }
    }

    #[test]
    fn a_ready_texture_is_drawn_and_presented() {
        let mut s = StandIn::answering(vec![Acquired::Ready(7)]);
        assert_eq!(present(&mut s), FrameOutcome::Presented);
        assert_eq!((s.drawn, s.reconfigured), (vec![7], 0));
    }

    #[test]
    fn an_outdated_or_lost_surface_is_reconfigured_and_asked_once_more() {
        for first in [Acquired::Outdated, Acquired::Lost] {
            let mut s = StandIn::answering(vec![first, Acquired::Ready(1)]);
            assert_eq!(present(&mut s), FrameOutcome::Presented);
            assert_eq!((s.asked, s.reconfigured, s.drawn), (2, 1, vec![1]));
        }
    }

    #[test]
    fn a_timeout_is_asked_once_more() {
        let mut s = StandIn::answering(vec![Acquired::Timeout, Acquired::Ready(2)]);
        assert_eq!(present(&mut s), FrameOutcome::Presented);
        assert_eq!((s.asked, s.drawn), (2, vec![2]));
    }

    #[test]
    fn a_frame_missed_twice_asks_for_a_redraw() {
        for (a, b) in [
            (Acquired::Outdated, Acquired::Outdated),
            (Acquired::Lost, Acquired::Timeout),
            (Acquired::Lost, Acquired::Outdated),
            (Acquired::Timeout, Acquired::Timeout),
        ] {
            let mut s = StandIn::answering(vec![a, b]);
            assert_eq!(present(&mut s), FrameOutcome::Missed(Retry::Now));
            assert_eq!(s.asked, ATTEMPTS);
            assert!(s.drawn.is_empty());
        }
    }

    /// Out of date or without a texture, a surface comes back once the window changes or its program writes again;
    /// one that stays lost never does.
    #[test]
    fn a_surface_lost_again_and_again_asks_for_a_new_one_and_no_other_miss_does() {
        let lost = |first| present(&mut StandIn::answering(vec![first, Acquired::Lost]));
        for first in [Acquired::Lost, Acquired::Outdated, Acquired::Timeout] {
            assert_eq!(lost(first), FrameOutcome::Missed(Retry::Lost));
        }
        let mut m = Misses::new();
        for _ in 0..MAX_MISSES_IN_A_ROW {
            assert_eq!(m.after(lost(Acquired::Lost)), Next::Redraw);
        }
        assert_eq!(m.after(FrameOutcome::Missed(Retry::Now)), Next::GiveUp);
        assert_eq!(
            m.after(FrameOutcome::Missed(Retry::WhenVisible)),
            Next::GiveUp
        );
        assert_eq!(m.after(lost(Acquired::Lost)), Next::Renew);
        m.rearm();
        assert_eq!(m.after(lost(Acquired::Lost)), Next::Redraw);
        let mut first = FirstFrame::new();
        for _ in 1..FIRST_FRAME_TRIES {
            assert_eq!(first.after(lost(Acquired::Lost)), FirstStep::TryAgain);
        }
        assert_eq!(first.after(lost(Acquired::Lost)), FirstStep::GiveUp);
    }

    #[test]
    fn an_occluded_window_waits_to_be_seen_and_a_validation_failure_redraws() {
        let mut s = StandIn::answering(vec![Acquired::Occluded]);
        assert_eq!(present(&mut s), FrameOutcome::Missed(Retry::WhenVisible));
        assert_eq!((s.asked, s.reconfigured), (1, 0));
        let mut s = StandIn::answering(vec![Acquired::Validation]);
        assert_eq!(present(&mut s), FrameOutcome::Missed(Retry::Now));
        assert!(s.drawn.is_empty());
    }

    #[test]
    fn a_suboptimal_texture_is_drawn_then_the_surface_reconfigured() {
        let mut s = StandIn::answering(vec![Acquired::Suboptimal(3)]);
        assert_eq!(present(&mut s), FrameOutcome::Presented);
        assert_eq!((s.drawn, s.reconfigured), (vec![3], 1));
    }

    #[test]
    fn missed_frames_ask_for_redraws_until_too_many_in_a_row() {
        let mut m = Misses::new();
        assert_eq!(m.after(FrameOutcome::Presented), Next::Nothing);
        for _ in 0..MAX_MISSES_IN_A_ROW {
            assert_eq!(m.after(FrameOutcome::Missed(Retry::Now)), Next::Redraw);
        }
        assert_eq!(m.after(FrameOutcome::Missed(Retry::Now)), Next::GiveUp);
        // a frame presented starts the count again
        assert_eq!(m.after(FrameOutcome::Presented), Next::Nothing);
        assert_eq!(m.in_a_row(), 0);
        assert_eq!(
            m.after(FrameOutcome::Missed(Retry::WhenVisible)),
            Next::WaitUntilVisible
        );
    }

    #[test]
    fn the_window_is_revealed_only_after_its_first_frame_is_presented() {
        let mut first = FirstFrame::new();
        assert_eq!(
            first.after(FrameOutcome::Missed(Retry::Now)),
            FirstStep::TryAgain
        );
        assert_eq!(
            first.after(FrameOutcome::Missed(Retry::WhenVisible)),
            FirstStep::TryAgain
        );
        assert_eq!(first.after(FrameOutcome::Presented), FirstStep::Reveal);
        let mut never = FirstFrame::new();
        let steps: Vec<FirstStep> = (0..=MAX_MISSES_IN_A_ROW)
            .map(|_| never.after(FrameOutcome::Missed(Retry::Now)))
            .collect();
        assert_eq!(steps.last(), Some(&FirstStep::GiveUp));
        assert!(!steps.contains(&FirstStep::Reveal));
    }
}
