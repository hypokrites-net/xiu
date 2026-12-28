//! The circle in the upper-left corner of Xiu's surface: clicked, tapped, or reached by its
//! shortcut, it shows or hides the terminal overlay, the shell's text layer (the banner, the
//! prompt, what commands printed, the cursor); the animation behind it stays. It is always drawn,
//! as macOS draws a window's red close button: red while the overlay is shown, grey while it is
//! hidden (xiu-render's `toggle`). A new shell starts hidden until its host shows it.
//!
//! Everything here is plain Rust, tested without a window: where the circle is at a scale ([`circle`]), the invisible
//! square around it that a click or a tap hits ([`Circle::hit`]), and how far down the text starts so nothing is drawn
//! under either ([`text_top_px`]). It is the first of the four symbols on its row (the circle, a green triangle, a blue
//! square and a yellow X, [`crate::controls::Symbol`]; the other three are the window's controls: minimise, maximise or
//! restore, close); what the pointer (a mouse, a pen, a finger) does to them is [`crate::controls`]'s. The overlay's
//! state, and the gate that keeps keys from the shell while it is hidden, are the shell's (`Shell::overlay`).
//!
//! Visibility is local to each window, which opens with the text hidden unless its settings or its start ask for it.
//! The row of tabs is the window's and stays while the text is hidden.

/// Initial state before a host attaches the shell and enables input.
/// Snapshots keep the text hidden unless requested.
pub const SHOWN_AT_START: bool = false;

/// The circle's diameter at scale 1, in pixels (logical pixels), as
/// macOS's close button.
pub const DIAMETER_PX: f64 = 12.0;

/// How far the circle's centre is from the surface's left edge at scale 1: as far as from the top
/// ([`CENTRE_Y_PX`]), so the space left of the circle and above it is the same, 8 px.
pub const CENTRE_X_PX: f64 = 14.0;

/// How far the circle's centre is from the surface's top at scale 1: 8 px above the circle, as left
/// of it.
pub const CENTRE_Y_PX: f64 = 14.0;

/// The space between the surface's edge and the circle's, left of it and above it alike, at scale
/// 1: the centre less the radius (8 px).
pub const PADDING_PX: f64 = CENTRE_Y_PX - DIAMETER_PX / 2.0;

/// The side of the invisible square, centred on the circle, that a click or a tap hits, at scale
/// 1, clamped to the surface and, since the next symbol (the triangle) sits 20 px to its right, cut
/// at the midpoint between the two ([`SPLIT_X_PX`]): from the surface's top-left corner to 24,29. A
/// 12 px circle is a small target; the square is a finger's. Every symbol's target is this side
/// ([`crate::controls::symbol`]).
pub const TARGET_PX: f64 = 30.0;

/// Where the red circle's target ends and the triangle's begins at scale 1: halfway between their
/// centres (14 and 34), so the two targets never overlap and a click between them goes to the
/// nearer. The first of [`crate::controls::SPLITS_X_PX`].
pub const SPLIT_X_PX: f64 = (CENTRE_X_PX + crate::controls::TRIANGLE_CENTRE_X_PX) / 2.0;

/// The space between the target's bottom edge and the text's first row at scale 1.
pub const GAP_PX: f64 = 6.0;

/// The shortcut that shows or hides the overlay: Ctrl+Shift and the key left of 1 (its physical
/// key, winit's `KeyCode::Backquote`: ` on a US keyboard, wherever a layout puts its own letter
/// there). Nothing at the prompt uses Ctrl+Shift. A key an input method has is never the shortcut.
/// On a Japanese (JIS)
/// keyboard that key is 半角/全角, which switches the input method itself, so there the shortcut
/// may not reach Xiu: the circle still does (and, while the text is shown, the `overlay` command).
pub const SHORTCUT_CODE: &str = "Backquote";

/// The shortcut as `help` names it.
pub const SHORTCUT_NAME: &str = "Ctrl+Shift+`";

/// A scale factor as given, or 1 when it is not a positive finite number.
pub(crate) fn scale_of(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// A symbol's box (the red circle's, or one of the three beside it: the triangle, the square, the
/// X), in physical pixels: its centre, its radius (half the 12 px box), half the side of the square
/// around it that a click or a tap hits, and where that square is cut on the left and on the right
/// (the midpoints to its neighbours).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub x: f64,
    pub y: f64,
    pub r: f64,
    pub half: f64,
    /// Horizontal half-width. The labelled Menu target is wider than a square button.
    pub half_width: f64,
    /// The target's left edge is never left of this (the surface's edge, or the split).
    pub min_x: f64,
    /// The target's right edge is never right of this (the split, or none: infinity).
    pub max_x: f64,
}

impl Circle {
    /// The target square, clamped to the surface and cut at the split: (left, top, right,
    /// bottom), physical pixels; its left and top edges are in it, its right and bottom ones are
    /// not (as a pixel's), so neighbouring symbols' targets meet at the split without sharing a
    /// point.
    pub fn target(&self) -> (f64, f64, f64, f64) {
        (
            (self.x - self.half_width).max(self.min_x).max(0.0),
            (self.y - self.half).max(0.0),
            (self.x + self.half_width).min(self.max_x),
            self.y + self.half,
        )
    }

    /// Whether the point (`x`, `y`), in physical pixels, is in the target square; a point off the
    /// surface (a negative one) never is.
    pub fn hit(&self, x: f64, y: f64) -> bool {
        let (left, top, right, bottom) = self.target();
        left <= x && x < right && top <= y && y < bottom
    }
}

/// The red circle on a surface at `scale` (a monitor's scale factor).
pub fn circle(scale: f64) -> Circle {
    let s = scale_of(scale);
    Circle {
        x: CENTRE_X_PX * s,
        y: CENTRE_Y_PX * s,
        r: DIAMETER_PX / 2.0 * s,
        half: TARGET_PX / 2.0 * s,
        half_width: TARGET_PX / 2.0 * s,
        min_x: 0.0,
        max_x: SPLIT_X_PX * s,
    }
}

/// Where the text's first row starts at `scale`, in physical pixels: below the circle's target
/// square and a gap (35 at scale 1, 70 at 2), so no text is ever drawn under the circle or where
/// a click on it lands (also when the view is scrolled).
pub fn text_top_px(scale: f64) -> u32 {
    ((CENTRE_Y_PX + TARGET_PX / 2.0 + GAP_PX) * scale_of(scale)).round() as u32
}

/// A gate that follows whether the overlay is shown: the OS's input method off while the text is
/// hidden. What to set, only when it changes, however the overlay changed (the circle, its
/// shortcut, the `overlay` command).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Follow {
    /// Whether the gate is set as for a shown overlay now.
    applied: bool,
}

impl Follow {
    /// A gate set as for `shown` already (as the window was made: for
    /// [`SHOWN_AT_START`]).
    pub fn new(shown: bool) -> Self {
        Follow { applied: shown }
    }

    /// The overlay is `shown` now: `Some(shown)` when the gate is to be set to it, none when it
    /// is set so already.
    pub fn now(&mut self, shown: bool) -> Option<bool> {
        (shown != self.applied).then(|| {
            self.applied = shown;
            shown
        })
    }
}

/// How long the text takes to come on, in milliseconds: an old tube television's switch-on, from
/// the beam's dot to the clear picture ([`Tube`]). Under half a second, the beam included.
pub const TUBE_ON_MS: u64 = 450;

/// How long the text takes to go off, in milliseconds: exactly the same backwards.
pub const TUBE_OFF_MS: u64 = 450;

mod beam;
pub use beam::{Beam, Circuit, wave};
pub use beam::{HUNT_ROWS, LINE_FROM, OPEN_FROM};

/// How long the beam takes at most to come from where a switch turned round to where the new
/// switch's own circuits have it, in milliseconds.
pub const TUBE_TURN_MS: f64 = 80.0;

/// One moment of a switch: the level, and where the circuits have the beam ([`Beam`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub level: f64,
    pub beam: Beam,
}

/// A level with a steady beam.
impl From<f64> for Moment {
    fn from(level: f64) -> Self {
        Moment {
            level,
            beam: Beam::STILL,
        }
    }
}

/// How the text comes and goes when the overlay is switched: not from one frame to the next but as
/// an old tube television does it, over [`TUBE_ON_MS`] or [`TUBE_OFF_MS`]. A level is kept here,
/// from 0 (dark) to 1 (the clear picture), and the number of the switch, from which the shaking
/// of the beam is reckoned while the circuits come up ([`Beam`]); what a level and a beam look
/// like is xiu-render's. The time is given from outside, in milliseconds, so every moment can be
/// asked for.
///
/// Nothing waits for it: the overlay itself (the keys' gate) is switched at once, the level
/// follows. Switched again half-way, it turns round from the level it has and from where the beam
/// is, so no picture jumps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tube {
    /// What the level goes to, or rests at.
    shown: bool,
    /// The level it turned at and when, while it moves; none at rest.
    turned: Option<(f64, u64)>,
    /// How many switches were played: the number of this one, the seed of its beam.
    switch: u64,
    /// Where the beam was when this switch turned the one before it round, and in how many
    /// milliseconds it comes from there to this switch's own; none for a switch from rest.
    carried: Option<(Beam, f64)>,
    /// Nobody saw what was switched ([`Tube::end`]): the next moment asked for is at rest.
    unseen: bool,
    /// No frame of this switch was on the screen yet ([`Tube::wait`]).
    waits: bool,
}

impl Tube {
    /// At rest, as for an overlay that is `shown`.
    pub fn new(shown: bool) -> Self {
        Tube {
            shown,
            turned: None,
            switch: 0,
            carried: None,
            unseen: false,
            waits: false,
        }
    }

    /// Before a frame at `now` is made: a switch of which no frame was on the screen yet is still where it began,
    /// however long that took.
    pub fn wait(&mut self, now: u64) {
        if self.waits
            && let Some((_, at)) = &mut self.turned
        {
            *at = now;
        }
    }

    /// A frame is on the screen at `now`. The time of a switch counts from its first one.
    pub fn frame_shown(&mut self, now: u64) {
        self.wait(now);
        self.waits = false;
    }

    /// At rest at once, as for an overlay that is `shown`. The switches stay counted, so the
    /// next one is like none before it.
    pub fn rest(&mut self, shown: bool) {
        *self = Tube {
            switch: self.switch,
            ..Tube::new(shown)
        };
    }

    /// Nobody sees the text now (the window is hidden, or something else is in it): at rest at
    /// once, and whatever the overlay is when it is next followed, it rests at that.
    pub fn end(&mut self) {
        self.rest(self.shown);
        self.unseen = true;
    }

    /// The number of the switch that is played, or was last: the seed of its beam.
    pub fn switch(&self) -> u64 {
        self.switch
    }

    /// Where the circuits have the beam at `now`: steady at rest. A switch from rest has the
    /// beam of its own number alone ([`Beam::at`]); one that turned another round starts from
    /// where the beam was and comes to its own within [`TUBE_TURN_MS`], or, coming on, by its
    /// end if that is sooner.
    pub fn beam(&self, now: u64) -> Beam {
        let Some((_, at)) = self.turned else {
            return Beam::STILL;
        };
        let own = Beam::at(self.shown, self.level(now), self.switch);
        match self.carried {
            Some((carried, within)) if within > 0.0 => {
                let share = (now.saturating_sub(at) as f64 / within).clamp(0.0, 1.0);
                carried.toward(own, share * share * (3.0 - 2.0 * share))
            }
            _ => own,
        }
    }

    /// The level at `now`: 0 dark, 1 the clear picture.
    pub fn level(&self, now: u64) -> f64 {
        let end = if self.shown { 1.0 } else { 0.0 };
        let Some((from, at)) = self.turned else {
            return end;
        };
        let passed = now.saturating_sub(at) as f64;
        if self.shown {
            (from + passed / TUBE_ON_MS as f64).min(1.0)
        } else {
            (from - passed / TUBE_OFF_MS as f64).max(0.0)
        }
    }

    /// The overlay is `shown` at `now`: the moment to draw while it moves, none at rest (then
    /// nothing of it is drawn or reckoned at all). A change of `shown` starts it, or turns it
    /// round from where it is. Without `motion` (the system asks for less of it, or the effect is
    /// turned off) it goes straight to the end, also from half-way, and no beam shakes.
    pub fn follow(&mut self, shown: bool, now: u64, motion: bool) -> Option<Moment> {
        if !motion || self.unseen {
            self.rest(shown);
        }
        if !motion {
            return None;
        }
        if shown != self.shown {
            let level = self.level(now);
            // where the beam is, if it moves: the new switch starts from there
            let beam = self.turned.map(|_| self.beam(now));
            // Coming on it has to be there by the end, where the still picture follows; going
            // off the light is out at the end, wherever the beam is then.
            let within = if shown {
                TUBE_TURN_MS.min((1.0 - level) * TUBE_ON_MS as f64)
            } else {
                TUBE_TURN_MS
            };
            self.shown = shown;
            self.switch = self.switch.wrapping_add(1);
            self.turned = Some((level, now));
            self.waits = true;
            self.carried = beam.map(|beam| (beam, within));
        }
        let level = self.level(now);
        if level == if self.shown { 1.0 } else { 0.0 } {
            self.turned = None;
            self.carried = None;
        }
        self.turned.map(|_| Moment {
            level,
            beam: self.beam(now),
        })
    }

    /// Whether the text is still to be drawn although the overlay is hidden: it is going off.
    pub fn going_off(&self) -> bool {
        !self.shown && self.turned.is_some()
    }

    /// Whether it moves: the next frame is wanted.
    pub fn moving(&self) -> bool {
        self.turned.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCALES: [f64; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 3.0];

    #[test]
    fn the_circle_is_12_logical_pixels_across_its_centre_14_from_the_left_and_14_from_the_top() {
        for s in SCALES {
            let c = circle(s);
            assert!((c.r * 2.0 - 12.0 * s).abs() < 1e-9, "{s}");
            assert!((c.x - 14.0 * s).abs() < 1e-9, "{s}");
            assert!((c.y - 14.0 * s).abs() < 1e-9, "{s}");
            // the target: a 30 px square centred on it, clamped to the surface's corner and cut
            // at the midpoint to the triangle: to 24,29
            assert!((c.half * 2.0 - 30.0 * s).abs() < 1e-9, "{s}");
            let (l, t, r, b) = c.target();
            assert_eq!((l, t), (0.0, 0.0), "{s}");
            assert!(
                (r - 24.0 * s).abs() < 1e-9 && (b - 29.0 * s).abs() < 1e-9,
                "{s}: {r},{b}"
            );
            // the circle itself is whole inside its target
            assert!(c.x + c.r < r && c.y + c.r < b, "{s}");
            // the text starts below the target and a 6 px gap: never under either
            let top = f64::from(text_top_px(s));
            assert!(top >= b + 5.5 * s, "{s}: {top}");
            assert!(top <= b + 6.5 * s, "{s}: {top}, no more room than the gap");
        }
        assert_eq!(text_top_px(1.0), 35);
        assert_eq!(text_top_px(2.0), 70);
        assert_eq!(text_top_px(1.25), 44);
        // a scale that is not a number is taken as 1
        assert_eq!(circle(f64::NAN), circle(1.0));
        assert_eq!(circle(0.0), circle(1.0));
        assert_eq!(text_top_px(-2.0), 35);
    }

    #[test]
    fn the_circle_is_as_far_from_the_left_as_from_the_top_and_the_text_stays_below_it() {
        // the same space above and to the left: 14 down, 14 across, at every scale
        for s in [1.0, 1.25, 2.0, 3.0] {
            let c = circle(s);
            assert!((c.x - 14.0 * s).abs() < 1e-9, "{s}: x {}", c.x);
            assert!((c.y - 14.0 * s).abs() < 1e-9, "{s}: y {}", c.y);
            assert_eq!(c.x, c.y, "{s}: as far from the left as from the top");
            // the text never starts above the target's bottom and the gap
            let (_, _, _, bottom) = c.target();
            let top = f64::from(text_top_px(s));
            assert!(top >= bottom + GAP_PX * s, "{s}: {top} < {bottom} + gap");
            assert!(top >= c.y + c.r, "{s}: the text under the circle");
        }
    }

    #[test]
    fn the_space_left_of_the_circle_is_the_space_above_it_in_device_pixels() {
        // the same space above and to the left. As drawn (xiu-render's `toggle`): a disc of radius
        // r about the centre, its edge half covered at r, so the pixels wholly clear of it beside
        // it and above it are the centre less the radius, rounded down; and to the nearest pixel,
        // its edge. Both must agree, 8 logical pixels, at every usual scale.
        assert_eq!(PADDING_PX, 8.0);
        for (s, want) in [(1.0, 8u32), (1.25, 10), (1.5, 12), (2.0, 16)] {
            let c = circle(s);
            let clear_left = (c.x - c.r).floor() as u32;
            let clear_top = (c.y - c.r).floor() as u32;
            assert_eq!(
                clear_left, clear_top,
                "{s}: left {clear_left}, top {clear_top}"
            );
            assert_eq!(clear_left, want, "{s}");
            let edge_left = (c.x - c.r).round() as u32;
            let edge_top = (c.y - c.r).round() as u32;
            assert_eq!((edge_left, edge_top), (want, want), "{s}");
            assert_eq!(f64::from(want), (PADDING_PX * s).round(), "{s}");
        }
        // its centre: as far across as down, the constants themselves
        assert_eq!(CENTRE_X_PX, CENTRE_Y_PX);
        assert_eq!(CENTRE_X_PX, 14.0, "not 10");
    }

    #[test]
    fn a_point_hits_the_target_square_and_nothing_past_it() {
        let c = circle(1.0); // centre 14,14, radius 6; the target 0,0 to 24,29 (its far edges out)
        assert!(c.hit(14.0, 14.0));
        assert!(c.hit(0.0, 0.0), "the surface's corner is the target's");
        assert!(c.hit(23.9, 28.9) && c.hit(23.0, 0.0) && c.hit(0.0, 28.0));
        // a square: its corner beyond the circle is still in it
        assert!(c.hit(22.0, 27.0));
        // the split: 24 is the triangle's, as is all past it
        assert!(!c.hit(24.0, 14.0) && !c.hit(28.0, 14.0) && !c.hit(14.0, 29.0));
        assert!(!c.hit(-0.5, 14.0) && !c.hit(14.0, -0.5), "off the surface");
        let c2 = circle(2.0); // centre 28,28; the target to 48,58
        assert!(c2.hit(47.5, 57.5) && !c2.hit(48.0, 28.0) && !c2.hit(28.0, 58.0));
    }

    #[test]
    fn a_gate_follows_the_overlay_and_is_set_only_when_it_changes() {
        let mut f = Follow::new(SHOWN_AT_START);
        assert_eq!(f.now(false), None, "made as for a hidden overlay");
        assert_eq!(f.now(true), Some(true));
        assert_eq!(f.now(true), None, "set once, not at every frame");
        assert_eq!(f.now(false), Some(false));
        assert_eq!(f.now(false), None);
        let mut shown = Follow::new(true);
        assert_eq!(shown.now(false), Some(false));
    }

    /// The level alone of the moment a tube gives when it is followed with motion.
    fn level(t: &mut Tube, shown: bool, now: u64) -> Option<f64> {
        t.follow(shown, now, true).map(|moment| moment.level)
    }

    #[test]
    fn the_tube_comes_on_and_goes_off_in_under_half_a_second() {
        const { assert!(TUBE_ON_MS <= 450 && TUBE_OFF_MS <= 450) };
        let mut t = Tube::new(false);
        assert_eq!(
            t.follow(false, 0, true),
            None,
            "at rest nothing is drawn of it"
        );
        assert!(!t.moving() && !t.going_off());
        // switched on at 1000: the level rises evenly, and at the end it rests
        assert_eq!(level(&mut t, true, 1000), Some(0.0));
        assert!(t.moving() && !t.going_off());
        assert_eq!(level(&mut t, true, 1000 + TUBE_ON_MS / 2), Some(0.5));
        let late = level(&mut t, true, 999 + TUBE_ON_MS).unwrap();
        assert!((late - (TUBE_ON_MS - 1) as f64 / TUBE_ON_MS as f64).abs() < 1e-12);
        assert_eq!(
            t.follow(true, 1000 + TUBE_ON_MS, true),
            None,
            "the end is the still picture"
        );
        assert_eq!(t.level(1000 + TUBE_ON_MS), 1.0);
        assert!(!t.moving());
        assert_eq!(t.follow(true, 9000, true), None);
        // switched off: the same backwards
        assert_eq!(level(&mut t, false, 10_000), Some(1.0));
        assert!(t.going_off(), "the text is still drawn while it goes off");
        assert_eq!(level(&mut t, false, 10_000 + TUBE_OFF_MS / 2), Some(0.5));
        assert_eq!(t.follow(false, 10_000 + TUBE_OFF_MS, true), None);
        assert_eq!(t.level(10_000 + TUBE_OFF_MS), 0.0);
        assert!(!t.going_off() && !t.moving());
    }

    #[test]
    fn the_time_of_a_switch_counts_from_its_first_frame_on_the_screen() {
        let mut t = Tube::new(false);
        // Three frames are made and missed, and the one that is shown takes long.
        for now in [0, 300, 900] {
            t.wait(now);
            assert_eq!(level(&mut t, true, now), Some(0.0), "{now}");
        }
        t.frame_shown(1500);
        t.wait(1600);
        let on = level(&mut t, true, 1600).unwrap();
        assert!((on - 100.0 / TUBE_ON_MS as f64).abs() < 1e-12);
        // The frames after the first one change nothing.
        t.frame_shown(1650);
        // Turned round, it stays where it was until that is seen.
        t.wait(1700);
        let turned = level(&mut t, false, 1700).unwrap();
        t.wait(2500);
        assert_eq!(level(&mut t, false, 2500), Some(turned));
        assert!((turned - 200.0 / TUBE_ON_MS as f64).abs() < 1e-12);
        t.frame_shown(3000);
        assert_eq!(t.follow(false, 3000 + TUBE_OFF_MS, true), None);
    }

    #[test]
    fn switched_again_half_way_the_tube_turns_round_from_where_it_is() {
        let mut t = Tube::new(false);
        t.follow(true, 0, true);
        let before = level(&mut t, true, 180).unwrap();
        assert!((before - 180.0 / TUBE_ON_MS as f64).abs() < 1e-12);
        // off at 180: the same level in that frame, then down at the off speed
        assert_eq!(level(&mut t, false, 180), Some(before), "no jump");
        assert!(t.going_off());
        let later = level(&mut t, false, 270).unwrap();
        assert!(
            (later - (before - 90.0 / TUBE_OFF_MS as f64)).abs() < 1e-12,
            "{later}"
        );
        // and on again: up from there, never from the start
        assert_eq!(level(&mut t, true, 270), Some(later));
        let up = level(&mut t, true, 315).unwrap();
        assert!((up - (later + 45.0 / TUBE_ON_MS as f64)).abs() < 1e-12);
        // again and again in the same millisecond: the level stays where it is
        for i in 0..9 {
            assert_eq!(level(&mut t, i % 2 == 0, 315), Some(up), "{i}");
        }
        // a clock that goes backwards never moves it past its ends
        let mut back = Tube::new(true);
        back.follow(false, 500, true);
        assert_eq!(level(&mut back, false, 100), Some(1.0));
    }

    #[test]
    fn turned_round_at_any_moment_it_rests_within_one_full_direction() {
        // from the last switch to rest never more than 450 ms, wherever it was turned
        for first in [false, true] {
            for turn in 0..=TUBE_ON_MS.max(TUBE_OFF_MS) {
                let mut t = Tube::new(first);
                t.follow(!first, 0, true);
                t.follow(first, turn, true);
                let most = if first { TUBE_ON_MS } else { TUBE_OFF_MS };
                assert!(most <= 450);
                assert_eq!(t.follow(first, turn + most, true), None, "{first} {turn}");
                // and it is not there early either: it goes the way back at its own speed,
                // still moving a millisecond before that way is done
                let mut back = Tube::new(first);
                back.follow(!first, 0, true);
                let from = level(&mut back, first, turn);
                let way = from.map_or(0.0, |level| if first { 1.0 - level } else { level });
                let due = (way * most as f64).ceil() as u64;
                if due >= 2 {
                    assert!(
                        back.follow(first, turn + due - 2, true).is_some(),
                        "{first} {turn}: there before {due} ms"
                    );
                }
                assert_eq!(back.follow(first, turn + due + 1, true), None);
                // turned a second time in the middle of the way back: again within 450 ms
                let mut twice = Tube::new(first);
                twice.follow(!first, 0, true);
                twice.follow(first, turn, true);
                twice.follow(!first, turn + 60, true);
                assert_eq!(twice.follow(!first, turn + 60 + 450, true), None);
            }
        }
    }

    #[test]
    fn without_motion_the_tube_goes_straight_to_the_end() {
        let mut t = Tube::new(false);
        assert_eq!(t.follow(true, 0, false), None);
        assert_eq!(t.level(0), 1.0);
        assert_eq!(t.follow(false, 5, false), None);
        assert_eq!(t.level(5), 0.0);
        assert!(!t.moving() && !t.going_off());
        // half-way, motion is taken away (the desktop's setting changed): at the end at once
        t.follow(true, 100, true);
        assert_eq!(level(&mut t, true, 300).map(|l| l > 0.0), Some(true));
        assert_eq!(t.follow(true, 301, false), None);
        assert_eq!(t.level(301), 1.0);
        t.follow(false, 400, true);
        assert!(t.going_off());
        assert_eq!(t.follow(false, 450, false), None);
        assert!(!t.going_off() && t.level(450) == 0.0);
    }
}
