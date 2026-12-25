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
//! Visibility is local to each window, which shows the terminal on startup.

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
}
