//! Mystify's moving lines, after Windows' screen saver of that name: Xiu's own take on that style,
//! nothing of Windows' copied. A few closed polygons of four corners, each corner with its own
//! velocity, bounce off the surface's edges; each polygon leaves a trail of earlier copies that
//! fade out, and its colour turns slowly through the hues.
//!
//! The motion is a closed form of time and a seed, never stepped frame by frame: where a corner is
//! at `t` seconds is its start plus its velocity times `t`, folded back into the surface at each
//! edge (a bounce). So the speed is the same at any frame rate, a frame can be drawn for any `t`,
//! and the same seed and time give the same lines everywhere, natively and in a browser. Kept dim
//! (a capped brightness and alpha) so the text stays easy to read.

use xiu_scheme::Rng;

use crate::lines::Segment;

/// How many polygons move.
pub const POLYGONS: usize = 3;
/// How many corners each polygon has.
pub const CORNERS: usize = 4;
/// How many earlier copies each polygon leaves behind it.
pub const TRAIL: usize = 6;
/// Seconds between one copy of a polygon and the next one in its trail.
pub const TRAIL_GAP: f64 = 0.09;
/// The slowest and fastest a corner moves, in surface widths (or heights) per second.
pub const SPEED: (f64, f64) = (0.05, 0.16);
/// How long a polygon's colour takes to turn through every hue, in seconds.
pub const HUE_PERIOD: f64 = 24.0;
/// The brightest a line is drawn (HSV value), and its alpha at the head of a trail.
pub const BRIGHTNESS: f32 = 0.55;
pub const ALPHA: f32 = 0.5;
/// The line's width in pixels at scale 1.
pub const LINE_PX: f32 = 1.5;

/// A corner: where it starts and how fast it goes, as fractions of the surface per second.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Corner {
    start: (f64, f64),
    velocity: (f64, f64),
}

#[derive(Clone, Debug, PartialEq)]
struct Polygon {
    corners: [Corner; CORNERS],
    /// Where its colour starts on the hue circle (0 to 1).
    hue: f64,
}

/// The animation: its polygons, set by a seed.
#[derive(Clone, Debug, PartialEq)]
pub struct Mystify {
    polygons: Vec<Polygon>,
}

/// A speed between [`SPEED`]'s two, either way.
fn velocity(random: &mut Rng) -> f64 {
    let speed = random.range(SPEED.0, SPEED.1);
    random.sign() * speed
}

impl Mystify {
    /// The polygons for `seed`, drawn from `random` (a generator seeded with it): the first
    /// numbers it gives, so the same seed moves the same polygons.
    pub fn new(random: &mut Rng) -> Self {
        let polygons = (0..POLYGONS)
            .map(|i| Polygon {
                corners: std::array::from_fn(|_| Corner {
                    start: (random.unit(), random.unit()),
                    velocity: (velocity(random), velocity(random)),
                }),
                // spread around the circle, so no two start in the same colour
                hue: (i as f64 / POLYGONS as f64 + random.unit() * 0.1).fract(),
            })
            .collect();
        Mystify { polygons }
    }

    /// Where polygon `polygon`'s corners are at `t` seconds, as fractions of the surface (0 to 1).
    pub fn corners(&self, polygon: usize, t: f64) -> [(f64, f64); CORNERS] {
        let p = &self.polygons[polygon];
        std::array::from_fn(|i| {
            let c = p.corners[i];
            (
                bounce(c.start.0 + c.velocity.0 * t),
                bounce(c.start.1 + c.velocity.1 * t),
            )
        })
    }

    /// Polygon `polygon`'s colour at `t` seconds (RGB, its brightness capped).
    pub fn colour(&self, polygon: usize, t: f64) -> [f32; 3] {
        let hue = (self.polygons[polygon].hue + t / HUE_PERIOD).rem_euclid(1.0);
        hsv(hue, 0.8, BRIGHTNESS)
    }

    /// Every line to draw at `t` seconds on a surface of `size` pixels: each polygon's edges now,
    /// then its trail's, each copy fainter than the one after it. Oldest first, so the newest is
    /// drawn over the trail.
    pub fn frame(&self, t: f64, size: (u32, u32)) -> Vec<Segment> {
        let (w, h) = (f64::from(size.0.max(1) - 1), f64::from(size.1.max(1) - 1));
        let mut lines = Vec::with_capacity(POLYGONS * CORNERS * (TRAIL + 1));
        for copy in (0..=TRAIL).rev() {
            let at = t - copy as f64 * TRAIL_GAP;
            let alpha = ALPHA * fade(copy);
            for polygon in 0..self.polygons.len() {
                let [r, g, b] = self.colour(polygon, at);
                let corners = self.corners(polygon, at);
                let px = |(x, y): (f64, f64)| ((x * w) as f32, (y * h) as f32);
                for i in 0..CORNERS {
                    lines.push(Segment::new(
                        px(corners[i]),
                        px(corners[(i + 1) % CORNERS]),
                        [r, g, b, alpha],
                    ));
                }
            }
        }
        lines
    }
}

/// How strong copy `copy` of a trail is: 1 for the polygon itself (copy 0), less for each
/// earlier one, never 0 within the trail.
pub fn fade(copy: usize) -> f32 {
    let left = (TRAIL + 1 - copy.min(TRAIL)) as f32 / (TRAIL + 1) as f32;
    left * left
}

/// A position moved past 0 or 1 folded back inside, as a ball bounces between two walls: a
/// triangle wave of period 2.
pub fn bounce(x: f64) -> f64 {
    let x = x.rem_euclid(2.0);
    if x > 1.0 { 2.0 - x } else { x }
}

/// HSV (each 0 to 1) as RGB.
pub fn hsv(h: f64, s: f32, v: f32) -> [f32; 3] {
    let h = (h.rem_euclid(1.0) * 6.0) as f32;
    let sector = h.floor();
    let f = h - sector;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match sector as u32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}
