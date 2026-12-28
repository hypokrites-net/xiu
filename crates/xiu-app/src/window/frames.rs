//! The frames a second at the upper right of the window: how many frames were shown in the last second, and the median
//! time that one of them took to make.
//!
//! A frame's time begins where [`Xiu::draw`] begins, so it has the reading of the terminal or the page in it, and ends
//! where the renderer hands the frame to the system. The wait for the screen in between is left out
//! ([`xiu_render::Renderer::time_frame`]).
//!
//! Xiu draws only when something changes, and the figure does not alter that: its text is renewed in the frames that are
//! drawn anyway. Only when none is, a frame of its own puts it right, at most one each [`RENEW`], and it is not counted.
//! After `idle` there is none.
//!
//! While it is off there is no [`Frames`], and without one no clock is read.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use winit::event_loop::ActiveEventLoop;
use xiu_core::frame::{FrameOutcome, MAX_MISSES_IN_A_ROW, Retry};

use super::{Surfaces, Xiu};

const SECOND: Duration = Duration::from_secs(1);

/// How long a text stands at least: numbers that change with each frame cannot be read.
const RENEW: Duration = Duration::from_millis(500);

/// With fewer frames in a second nothing moves: a cursor blinks, a clock goes on. Their number would read as if the
/// window was slow.
const MOVING: usize = 3;

/// The cells of every text, so that none of them moves another.
const CELLS: usize = 15;

/// All times are since the window's start and are given by the caller.
pub(super) struct Frames {
    since: Duration,
    /// When each frame of the last second was handed over, and how long it took to make.
    shown: VecDeque<(Duration, Duration)>,
    text: String,
    renewed: Option<Duration>,
    /// The last frame, or the last try at one of its own.
    last: Duration,
    /// The frame that is drawn now is there for the figure alone.
    own: bool,
    /// Neither shown nor missed yet.
    open: bool,
}

impl Frames {
    fn new(now: Duration) -> Self {
        Self {
            since: now,
            shown: VecDeque::new(),
            text: String::new(),
            renewed: None,
            last: now,
            own: false,
            open: false,
        }
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    /// A frame begins. Its figure is of the frames before it.
    fn begin(&mut self, now: Duration) {
        if self.renewed.is_none_or(|at| now >= at + RENEW) {
            self.text = self.told(now);
            self.renewed = Some(now);
        }
    }

    /// The frame that began last was handed over at `at`.
    fn end(&mut self, at: Duration, took: Duration) {
        self.last = at;
        self.open = false;
        if !std::mem::take(&mut self.own) {
            self.shown.push_back((at, took));
            self.forget(at);
        }
    }

    /// It was not shown, `in_a_row` with those before it. One of its own stays so only where it is asked for again at
    /// once: what comes later has a reason of its own.
    fn missed(&mut self, retry: Retry, in_a_row: u32) {
        self.open = false;
        self.own &= retry != Retry::WhenVisible && in_a_row <= MAX_MISSES_IN_A_ROW;
    }

    /// The try at a frame of its own is over. It may have ended before there was anything to show.
    fn end_own(&mut self) {
        self.own &= !std::mem::take(&mut self.open);
    }

    fn forget(&mut self, now: Duration) {
        while self
            .shown
            .front()
            .is_some_and(|(at, _)| *at + SECOND <= now)
        {
            self.shown.pop_front();
        }
    }

    /// When to look whether a frame of its own is needed. None once `idle` stands there.
    fn due(&self) -> Option<Duration> {
        (!self.shown.is_empty() || self.text != idle()).then_some(self.last + RENEW)
    }

    /// Whether to draw a frame for the figure alone now.
    fn begin_own(&mut self, now: Duration) -> bool {
        if self.due().is_none_or(|due| now < due) {
            return false;
        }
        self.last = now;
        self.own = self.told(now) != self.text;
        self.open = self.own;
        self.own
    }

    fn told(&mut self, now: Duration) -> String {
        self.forget(now);
        let whole = now >= self.since + SECOND;
        if self.shown.is_empty() && whole {
            return idle();
        }
        // Before a second has passed nobody knows how many there are in one.
        let count = match self.shown.len() {
            _ if !whole => " -- fps".into(),
            n if n < MOVING => "idle".into(),
            n => format!("{:>3} fps", n.min(999)),
        };
        format!("{count:>7} {:>4} ms", self.median())
    }

    fn median(&self) -> String {
        let mut times: Vec<_> = self.shown.iter().map(|(_, took)| *took).collect();
        times.sort_unstable();
        let half = times.len() / 2;
        let median = match times.len() {
            0 => return "--".into(),
            n if n % 2 == 0 => (times[half - 1] + times[half]) / 2,
            _ => times[half],
        };
        let tenths = (median.as_micros() + 50) / 100;
        if tenths < 1000 {
            format!("{}.{}", tenths / 10, tenths % 10)
        } else {
            ((tenths + 5) / 10).min(9999).to_string()
        }
    }
}

fn idle() -> String {
    format!("{:>CELLS$}", "idle")
}

impl Surfaces {
    fn switch_frames(&mut self, on: bool, now: impl FnOnce() -> Duration) {
        if on != self.frames.is_some() {
            self.frames = on.then(|| Box::new(Frames::new(now())));
        }
    }

    /// Starts the time of a frame, while there is a figure.
    fn frame_begins(
        &mut self,
        clock: impl FnOnce() -> Instant,
        started: Instant,
    ) -> Option<Instant> {
        let frames = self.frames.as_mut()?;
        let now = clock();
        frames.begin(now.saturating_duration_since(started));
        Some(now)
    }
}

/// The next time to wake: the milliseconds of `due`, rounded up so that it is due by then.
fn wake(due: Duration) -> u64 {
    due.as_millis() as u64 + 1
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// The figure follows its setting, and a choice of it is kept where the window's own settings are.
    pub(super) fn keep_frames(&mut self) {
        let Some(shell) = &mut self.shell else { return };
        if let Some(on) = shell.take_frames_change()
            && let Err(e) = self.store.save_frames(on)
        {
            log::warn!("cannot save whether the frames a second are shown: {e}");
            let notice = "Could not save the setting of the frames a second";
            self.keyboard.root_notice(&[notice.into()]);
        }
        let started = self.started;
        self.surfaces
            .switch_frames(shell.frames(), || started.elapsed());
    }

    /// The choice of the last time. Without one, the figure shows in a build whose version ends in a letter (`a` for
    /// alpha, `b` for beta) and not in a release.
    pub(super) fn restore_frames(&mut self) {
        self.restore_frames_of(xiu_command::VERSION);
    }

    fn restore_frames_of(&mut self, version: &str) {
        let kept = self.store.load_frames().unwrap_or_else(|e| {
            log::warn!("cannot read whether the frames a second are shown: {e}");
            None
        });
        if let Some(shell) = &mut self.shell {
            shell.set_frames(kept.unwrap_or(version.ends_with(['a', 'b'])));
        }
        self.keep_frames();
    }

    /// The choice in the window's menu.
    pub(super) fn toggle_frames(&mut self) {
        if let Some(shell) = &mut self.shell {
            shell.choose_frames(!shell.frames());
        }
        self.keep_frames();
        self.redraw_scene();
    }

    /// The start of a frame that is timed; none while there is no figure.
    pub(super) fn frame_begins(&mut self) -> Option<Instant> {
        self.surfaces.frame_begins(Instant::now, self.started)
    }

    pub(super) fn frame_ends(&mut self, outcome: FrameOutcome) {
        let Some(frames) = &mut self.surfaces.frames else {
            return;
        };
        let made = self.renderer.as_mut().and_then(|r| r.frame_time());
        match (outcome, made) {
            (FrameOutcome::Presented, Some((at, took))) => {
                frames.end(at.saturating_duration_since(self.started), took);
            }
            (FrameOutcome::Presented, None) => {}
            (FrameOutcome::Missed(retry), _) => frames.missed(retry, self.misses.in_a_row() + 1),
        }
    }

    /// Draws a frame for the figure alone if it needs one and no `other` frame is asked for, and gives the next time to
    /// look again beside `deadline`. It is not asked of the system as others are: with them it would be one frame, and
    /// theirs would not be counted.
    pub(super) fn frames_wait(
        &mut self,
        event_loop: &ActiveEventLoop,
        other: bool,
        deadline: Option<u64>,
    ) -> Option<u64> {
        if self.surfaces.frames.is_none() || !self.window_seen() {
            return deadline;
        }
        let now = self.started.elapsed();
        let own = |x: &mut Self| x.surfaces.frames.as_mut().is_some_and(|f| f.begin_own(now));
        if !other && own(self) {
            self.draw_or_recover(event_loop);
            if let Some(frames) = &mut self.surfaces.frames {
                frames.end_own();
            }
            // Every other deadline was reckoned before this frame, which may have set one: a renderer that failed in
            // it is started again by the loop's next turn, and nothing else might wake the loop for that.
            return Some(now.as_millis() as u64);
        }
        let due = self.surfaces.frames.as_ref().and_then(|f| f.due());
        deadline.into_iter().chain(due.map(wake)).min()
    }
}

#[cfg(test)]
#[path = "frames_tests.rs"]
mod tests;
