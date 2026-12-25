//! The box the ball flies in, and the camera that looks into it through the window.
//!
//! Units are window heights. The box's front face is the window itself: x from -aspect/2 to
//! aspect/2 (right), y from -1/2 to 1/2 (up), at z = 0; it goes back into the screen to z =
//! [`DEPTH`]. The camera stands [`EYE`] in front of the window on its centre, looking in, its view
//! just filling the window: so the front face is the window's edge, the back face a smaller
//! rectangle in the middle, and the box's four long edges run from the window's corners to it.

use crate::math::V3;

/// How deep the box is, in window heights.
pub const DEPTH: f64 = 1.0;

/// How far in front of the window the camera stands, in window heights: the back face is drawn
/// at EYE / (EYE + DEPTH) of the window's size.
pub const EYE: f64 = 1.15;

/// The ball's radius, as a part of the window's shorter side.
pub const RADIUS: f64 = 0.075;

/// The box and the camera for a window of `aspect` (its width over its height).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Space {
    pub aspect: f64,
}

impl Space {
    /// The box for a window of that width over height (kept between 1/20 and 20).
    pub fn new(aspect: f64) -> Space {
        let aspect = if aspect.is_finite() { aspect } else { 1.0 };
        Space {
            aspect: aspect.clamp(0.05, 20.0),
        }
    }

    /// The box's lowest corner (left, bottom, front).
    pub fn min(&self) -> V3 {
        [-self.aspect / 2.0, -0.5, 0.0]
    }

    /// Its highest corner (right, top, back).
    pub fn max(&self) -> V3 {
        [self.aspect / 2.0, 0.5, DEPTH]
    }

    /// The ball's radius in this box.
    pub fn radius(&self) -> f64 {
        RADIUS * self.aspect.min(1.0)
    }

    /// Where the camera is.
    pub fn eye(&self) -> V3 {
        [0.0, 0.0, -EYE]
    }

    /// The tangent of half the camera's vertical field of view.
    pub fn tan_half(&self) -> f64 {
        0.5 / EYE
    }

    /// Where `p` is drawn, in normalised device coordinates (-1 to 1 across the window, y up).
    pub fn ndc(&self, p: V3) -> (f64, f64) {
        let w = (p[2] + EYE).max(1e-9) * self.tan_half();
        (p[0] / (w * self.aspect), p[1] / w)
    }

    /// Where `p` is drawn on a surface of `size`, in pixels from its top left, as the lines are
    /// given ([`crate::lines::triangles`] adds the half pixel to each).
    pub fn pixels(&self, p: V3, size: (u32, u32)) -> (f32, f32) {
        let (x, y) = self.ndc(p);
        let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
        (
            ((x + 1.0) / 2.0 * w - 0.5) as f32,
            ((1.0 - y) / 2.0 * h - 0.5) as f32,
        )
    }

    /// Where the ball is drawn (ball.wgsl): a circle at its centre's place on the screen, of the
    /// size perspective gives a sphere at its centre's depth, so it stays round anywhere in the
    /// view. Its centre and radius as tangents (the screen one unit in front of the camera).
    pub fn ball_circle(&self, centre: V3, r: f64) -> ((f64, f64), f64) {
        let depth = (centre[2] + EYE).max(1e-9);
        ((centre[0] / depth, centre[1] / depth), r / depth)
    }

    /// The rectangle of the screen (in NDC: x0, y0, x1, y1) that holds the ball's circle.
    pub fn ball_bounds(&self, centre: V3, r: f64) -> [f64; 4] {
        let ((x, y), radius) = self.ball_circle(centre, r);
        let t = self.tan_half();
        [
            (x - radius) / (t * self.aspect),
            (y - radius) / t,
            (x + radius) / (t * self.aspect),
            (y + radius) / t,
        ]
    }
}
