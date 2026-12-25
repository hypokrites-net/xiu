//! The ball's quality, stepped down when frames run late and back up when they are calm, never with
//! a visible pop.
//!
//! **The levels** ([`LEVELS`]): how many march steps, halvings, shadow steps and horizon samples
//! the shader takes, and whether the shadow and the occlusion are traced. The counts change at
//! once (they are chosen so the change cannot be seen: `trace.rs` holds it); what could be seen
//! changes only by fading ([`FADE`] seconds): the traced shadow to the terminator alone, the traced
//! occlusion to the plain shade (from the depth alone, `trace.rs`), the outer horizon pair to
//! nothing. While a fade runs, the counts that feed it are kept.
//!
//! **When.** There is no GPU clock on Xiu's device (no features; WebGL2 has none either): a frame
//! over budget shows only as a missed refresh. So the controller reads the steps the scene is
//! given, a pure function of them (and of the refresh's length when the host knows it,
//! [`Quality::set_refresh`]).
//!
//! The refresh's length: the host's when it says (or the steps' when they are shorter); otherwise
//! the shortest *steady* step seen (the fifth smallest of the last 120 counted steps, steady when
//! a quarter of them are within 15% of it), kept while frames still come near it (within 20%) and
//! forgotten after two minutes without one (the display changed). Slow frames cannot drag it up,
//! so frames that turn slow stay late however long they last. Until a display shows otherwise it is
//! taken as at most 1/50 s ([`CEILING`]): frames slow from the very first (a 60 Hz display drawn at
//! 30 frames a second) are then late too; a descent that does not help against that guess (a
//! 30 Hz display) drops it.
//!
//! A frame is late when it is more than 1.45 of the refresh. When at least a quarter of the last
//! second's frames have been late for a whole second, a **descent** starts: down one level (a
//! second at least after the last change), and two seconds later it is judged: kept when the late
//! share has fallen by 40%; one more level down when it has not and the frames are still late
//! (each level saves only about 15%, and a frame's length comes in whole refreshes, so one level
//! may not show and two may); and when the lowest level reached did not help either, the frames
//! are slow for another reason: back to the level the descent started from, then no step down for
//! 30 s. Up by one after 8 s with at most 2% late (the wait doubling, up to two minutes, after a
//! step up that had to be taken back within 3 s, and back to 8 s after a calm minute). Not
//! counted: the first step (a catch-up), a step after a resize, 0, a number that is not finite,
//! and a single step of the host's longest ([`xiu_scheme`]'s 0.1 s: a pause, a hidden window);
//! three of those in a row are counted (a machine drawing at ten frames a second).

use std::collections::VecDeque;

/// What a level asks of the shader.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    /// The most turns the march through the shell takes (its least step is 1/(march - 8) of the
    /// way).
    pub march: u32,
    pub halvings: u32,
    /// Steps of the ray towards the light; 0: the shadow is the terminator alone.
    pub shadow: u32,
    /// Samples of the horizon across the seams: 4, 2 (the inner pair) or 0 (the plain shade).
    pub horizon: u32,
}

/// L0 to L2. The bench (with the ball at its largest at 3840x2160) set them: each saves about 15%
/// of the scheme's time on the one before (a level between L0 and L1, 40 march turns and 16 shadow
/// steps, would save under 5%).
pub const LEVELS: [Level; 3] = [
    Level {
        march: 48,
        halvings: 6,
        shadow: 24,
        horizon: 4,
    },
    Level {
        march: 40,
        halvings: 5,
        shadow: 12,
        horizon: 2,
    },
    Level {
        march: 32,
        halvings: 5,
        shadow: 0,
        horizon: 0,
    },
];

/// The lowest level.
pub const LOWEST: usize = LEVELS.len() - 1;

/// The most each count may be (the shader's loop: 48 + 6 + 1 + 24 + 4 = 83 turns at most).
pub const MOST: Level = Level {
    march: 48,
    halvings: 6,
    shadow: 24,
    horizon: 4,
};

/// How long a fade between what a level shows and the next takes, seconds.
pub const FADE: f64 = 0.75;

/// The host's longest step (xiu-scheme's `MAX_STEP`): one alone is a pause, not a frame.
pub const PAUSE: f64 = 0.1;

const WINDOW: usize = 120;
const LATE: f64 = 1.45;
const DOWN_SHARE: f64 = 0.25;
const CALM_SHARE: f64 = 0.02;
const UNDO_AFTER: f64 = 2.0;
const UNDO_FALL: f64 = 0.4;
const NO_DOWN_AFTER_UNDO: f64 = 30.0;
const UP_WAIT: f64 = 8.0;
const UP_WAIT_MOST: f64 = 120.0;
const FAILED_UP: f64 = 3.0;
const CALM_RESET: f64 = 60.0;
/// The longest the refresh is taken to be until a display shows otherwise (no display slower
/// than 50 Hz is assumed: a 48 or 50 Hz display's frames are not late against it).
pub const CEILING: f64 = 1.0 / 50.0;
/// The window's quantile that must agree with its fifth smallest for the latter to be steady, and
/// by how much.
const QUARTER: usize = WINDOW / 4 - 1;
const STEADY: f64 = 1.15;
/// A frame within this of the remembered refresh keeps it; none for [`FORGET`] seconds forgets it.
const NEAR: f64 = 1.2;
const FORGET: f64 = 120.0;
/// The fewest steps counted before anything is judged, and frames in the last second.
const LEAST_COUNTED: usize = 30;
const LEAST_IN_SECOND: usize = 8;

/// The weights the shader mixes with: the traced shadow's, the traced occlusion's, the outer
/// horizon pair's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blend {
    pub shadow: f64,
    pub occlusion: f64,
    pub outer: f64,
}

impl Blend {
    fn of(level: usize) -> Blend {
        let l = LEVELS[level];
        let on = |b: bool| if b { 1.0 } else { 0.0 };
        Blend {
            shadow: on(l.shadow > 0),
            occlusion: on(l.horizon > 0),
            outer: on(l.horizon >= 4),
        }
    }
}

/// The controller.
#[derive(Clone, Debug, PartialEq)]
pub struct Quality {
    level: usize,
    pinned: Option<usize>,
    blend: Blend,
    /// Its own clock: the sum of the steps given.
    time: f64,
    /// The last [`WINDOW`] steps counted.
    counted: VecDeque<f64>,
    /// The counted frames of about the last second: when, and whether late.
    second: VecDeque<(f64, bool)>,
    /// Per whole second of the clock: frames counted, and late, over the last two minutes.
    seconds: VecDeque<(i64, u32, u32)>,
    started: bool,
    skip_next: bool,
    pauses_in_a_row: u32,
    last_change: f64,
    /// A descent still to be judged.
    descent: Option<Descent>,
    /// Since when the late share has been at least [`DOWN_SHARE`] (a step down waits until a
    /// whole second of it, so the share it is judged against is the slow frames' own).
    over_since: Option<f64>,
    no_down_until: f64,
    up_wait: f64,
    last_up: Option<f64>,
    /// The host's refresh, when it says.
    hint: Option<f64>,
    /// The shortest steady step seen, and when a frame last came near it.
    best: Option<f64>,
    near_at: f64,
    /// Whether [`CEILING`] still holds (until a descent fails against it).
    ceiling: bool,
}

/// A descent: when its last step down was taken, the late share before its first, the level it
/// started from.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Descent {
    when: f64,
    before: f64,
    from: usize,
}

impl Default for Quality {
    fn default() -> Self {
        Quality::new()
    }
}

impl Quality {
    /// Adaptive, at full quality.
    pub fn new() -> Quality {
        Quality {
            level: 0,
            pinned: None,
            blend: Blend::of(0),
            time: 0.0,
            counted: VecDeque::with_capacity(WINDOW),
            second: VecDeque::new(),
            seconds: VecDeque::new(),
            started: false,
            skip_next: false,
            pauses_in_a_row: 0,
            last_change: 0.0,
            descent: None,
            over_since: None,
            no_down_until: 0.0,
            up_wait: UP_WAIT,
            last_up: None,
            hint: None,
            best: None,
            near_at: 0.0,
            ceiling: true,
        }
    }

    /// The level now (L0 the best).
    pub fn level(&self) -> usize {
        self.pinned.unwrap_or(self.level)
    }

    /// Pins a level (pictures, the bench): at once, its weights too; `None` lets it adapt again.
    pub fn pin(&mut self, level: Option<usize>) {
        self.pinned = level.map(|l| l.min(LOWEST));
        if let Some(l) = self.pinned {
            self.blend = Blend::of(l);
        }
    }

    pub fn blend(&self) -> Blend {
        self.blend
    }

    /// What the shader is told to take: the level's counts, with those a running fade still needs.
    pub fn counts(&self) -> Level {
        let mut l = LEVELS[self.level()];
        if self.blend.shadow > 0.0 {
            l.shadow = l.shadow.max(LEVELS[1].shadow);
        }
        if self.blend.outer > 0.0 {
            l.horizon = 4;
        } else if self.blend.occlusion > 0.0 {
            l.horizon = l.horizon.max(2);
        }
        l
    }

    /// The box changed size: the next step is not a frame's.
    pub fn resized(&mut self) {
        self.skip_next = true;
    }

    /// The late share of the last second's counted frames (none: 0).
    pub fn late_share(&self) -> f64 {
        if self.second.is_empty() {
            return 0.0;
        }
        self.second.iter().filter(|(_, late)| *late).count() as f64 / self.second.len() as f64
    }

    /// The host's refresh length in seconds, when it knows it (a monitor's rate natively, the
    /// browser's frames on the web); `None`, or a value that is not a length (not finite, not
    /// over 0, over a second), leaves the steps to show it.
    pub fn set_refresh(&mut self, seconds: Option<f64>) {
        self.hint = seconds.filter(|s| s.is_finite() && *s > 0.0 && *s <= 1.0);
    }

    /// The fifth smallest of the last [`WINDOW`] counted steps, and the window's quarter
    /// (none: fewer than [`LEAST_COUNTED`] counted).
    fn window(&self) -> Option<(f64, f64)> {
        if self.counted.len() < LEAST_COUNTED {
            return None;
        }
        let mut v: Vec<f64> = self.counted.iter().copied().collect();
        v.sort_by(f64::total_cmp);
        let at = |i: usize| v[i.min(v.len() - 1)];
        Some((at(4), at(QUARTER)))
    }

    /// The refresh's length as the steps (and the host) show it (none yet: `None`).
    pub fn refresh(&self) -> Option<f64> {
        let (low, _) = self.window()?;
        let seen = self.best.unwrap_or(low);
        Some(match self.hint {
            Some(h) => h.min(seen),
            None if self.ceiling => seen.min(CEILING),
            None => seen,
        })
    }

    /// Keeps the shortest steady step, forgotten after [`FORGET`] seconds with no frame near it.
    fn remember(&mut self, dt: f64) {
        let Some((low, quarter)) = self.window() else {
            return;
        };
        if quarter <= STEADY * low && self.best.is_none_or(|b| low < b) {
            self.best = Some(low);
            self.near_at = self.time;
        }
        if let Some(b) = self.best {
            if dt <= NEAR * b {
                self.near_at = self.time;
            } else if self.time - self.near_at > FORGET {
                self.best = Some(low);
                self.near_at = self.time;
            }
        }
    }

    /// The scene moved on by `dt` seconds.
    pub fn step(&mut self, dt: f64) {
        let finite = dt.is_finite();
        let dt = if finite { dt.max(0.0) } else { 0.0 };
        self.time += dt;
        self.fade(dt);
        let first = !self.started;
        self.started = true;
        let after_resize = std::mem::take(&mut self.skip_next);
        let pause = (dt - PAUSE).abs() < 1e-9;
        if pause {
            self.pauses_in_a_row += 1;
        } else {
            self.pauses_in_a_row = 0;
        }
        let counted =
            !first && !after_resize && finite && dt > 0.0 && (!pause || self.pauses_in_a_row >= 3);
        if !counted {
            return;
        }
        let refresh = self.refresh();
        if self.counted.len() == WINDOW {
            self.counted.pop_front();
        }
        self.counted.push_back(dt);
        self.remember(dt);
        let late = refresh.is_some_and(|t| dt > LATE * t);
        // only frames judged against a refresh: the last second is then all judged
        if refresh.is_some() {
            self.second.push_back((self.time, late));
        }
        while self
            .second
            .front()
            .is_some_and(|(t, _)| *t <= self.time - 1.0)
        {
            self.second.pop_front();
        }
        let whole = self.time.floor() as i64;
        match self.seconds.back_mut() {
            Some((s, frames, lates)) if *s == whole => {
                *frames += 1;
                *lates += u32::from(late);
            }
            _ => self.seconds.push_back((whole, 1, u32::from(late))),
        }
        while self
            .seconds
            .front()
            .is_some_and(|(s, _, _)| (*s as f64) < self.time - UP_WAIT_MOST - 1.0)
        {
            self.seconds.pop_front();
        }
        if refresh.is_some() && self.pinned.is_none() {
            self.decide();
        }
    }

    /// The late share over the last `span` whole seconds (the one running included).
    fn share_over(&self, span: f64) -> (u32, f64) {
        let from = (self.time - span).floor() as i64;
        let (mut frames, mut lates) = (0, 0);
        for &(s, f, l) in &self.seconds {
            if s >= from {
                frames += f;
                lates += l;
            }
        }
        let share = if frames == 0 {
            0.0
        } else {
            f64::from(lates) / f64::from(frames)
        };
        (frames, share)
    }

    fn decide(&mut self) {
        let now = self.time;
        let share = self.late_share();
        // a whole second judged (since the start, or since the last change)
        let enough = self.second.len() >= LEAST_IN_SECOND
            && self.second.front().is_some_and(|(t, _)| now - t >= 0.9);
        if enough && share >= DOWN_SHARE {
            self.over_since.get_or_insert(now);
        } else {
            self.over_since = None;
        }
        // a descent judged: kept if the frames got better, one level further down if they did not
        // and are still late, undone (to where it started) if even its lowest level did not help
        if let Some(d) = self.descent
            && now - d.when >= UNDO_AFTER
        {
            if !enough || share <= d.before * (1.0 - UNDO_FALL) {
                self.descent = None;
            } else if self.level < LOWEST && share >= DOWN_SHARE {
                self.change(self.level + 1, now);
                self.descent = Some(Descent { when: now, ..d });
                return;
            } else {
                self.descent = None;
                // the frames are as slow at every level: if only the guessed ceiling made them
                // late, the display is that slow
                if self.hint.is_none()
                    && self.ceiling
                    && self.best.or(self.window().map(|w| w.0)).unwrap_or(0.0) > CEILING
                {
                    self.ceiling = false;
                }
                self.change(d.from, now);
                self.no_down_until = now + NO_DOWN_AFTER_UNDO;
                return;
            }
        }
        if self.over_since.is_some_and(|since| now - since >= 1.0)
            && self.descent.is_none()
            && self.level < LOWEST
            && now - self.last_change >= 1.0
            && now >= self.no_down_until
        {
            // a step up that had to be taken back soon: wait longer before the next
            if self.last_up.is_some_and(|up| now - up <= FAILED_UP) {
                self.up_wait = (self.up_wait * 2.0).min(UP_WAIT_MOST);
            }
            self.descent = Some(Descent {
                when: now,
                before: share,
                from: self.level,
            });
            self.change(self.level + 1, now);
            return;
        }
        if self.level > 0 && self.descent.is_none() && now - self.last_change >= self.up_wait {
            let (frames, calm) = self.share_over(self.up_wait);
            if frames as usize >= LEAST_IN_SECOND && calm <= CALM_SHARE {
                self.last_up = Some(now);
                self.change(self.level - 1, now);
                return;
            }
        }
        if self.up_wait > UP_WAIT && now - self.last_change >= CALM_RESET {
            let (_, calm) = self.share_over(CALM_RESET);
            if calm <= CALM_SHARE {
                self.up_wait = UP_WAIT;
            }
        }
    }

    fn change(&mut self, level: usize, now: f64) {
        self.level = level.min(LOWEST);
        self.last_change = now;
        // what was measured at the old level says nothing of the new one
        self.second.clear();
        self.over_since = None;
    }

    /// The weights move towards the level's by at most `dt / FADE`.
    fn fade(&mut self, dt: f64) {
        if self.pinned.is_some() {
            return;
        }
        let goal = Blend::of(self.level);
        let most = dt / FADE;
        let toward = |from: f64, to: f64| from + (to - from).clamp(-most, most);
        self.blend = Blend {
            shadow: toward(self.blend.shadow, goal.shadow),
            occlusion: toward(self.blend.occlusion, goal.occlusion),
            outer: toward(self.blend.outer, goal.outer),
        };
    }
}
