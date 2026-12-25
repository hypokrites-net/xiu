//! The ball's rays on the CPU: the twin of `shaders/ball.wgsl`'s trace, in f64 over
//! `shape.rs`, as `shape.rs` is the twin of its shape. The tests hold what the shader relies on:
//! a ray lands on the surface, fewer steps land it in the same place, the shadow ray finds what
//! hides the light and fewer steps change it little, the horizons across the seams give their
//! occlusion, which agrees with the plain shade on average (so fading from one to the other is not
//! seen).
//!
//! Units: the ball's frame, in outer radii (the crowns at 1).

use crate::math::{V3, add, dot, length, normalize, scale, sub};
use crate::shape::{self, INNER, OUTER, Skin};
use crate::telstar::Panel;

/// How far a shadow ray starts above the surface, in outer radii, besides half a pixel.
pub const LIFT: f64 = 2e-4;

/// The horizon's samples across the seams, radians from the hit: the inner pair, the outer pair.
pub const HORIZON: [f64; 2] = [0.035, 0.09];

/// How strongly the traced occlusion darkens (`ao = 1 - K (1 - V)`): set so it agrees with the
/// plain shade on average over the sphere (physically a valley between pillows rising at 26 degrees
/// hides only about 5% of the sky; the look asks for more).
pub const K: f64 = 14.0;

/// Where a ray along `dir` (unit), passing the centre nearest at `c` (at right angles to `dir`),
/// meets the surface: the shader's march (at most `march` turns, each at least 1/(march - 8) of
/// the way through the shell), then `halvings` halvings. `None`: a miss.
pub fn march(panels: &[Panel], c: V3, dir: V3, march: u32, halvings: u32) -> Option<f64> {
    let b = length(c);
    if b >= OUTER {
        return None;
    }
    let t0 = -(1.0 - b * b).sqrt();
    let t_end = if b < INNER {
        -(INNER * INNER - b * b).max(0.0).sqrt()
    } else {
        (1.0 - b * b).sqrt()
    };
    let least = (t_end - t0) / f64::from(march.saturating_sub(8).max(1));
    let outside = |t: f64| {
        let p = add(c, scale(dir, t));
        let l = length(p).max(1e-12);
        l - shape::skin(panels, scale(p, 1.0 / l)).radius
    };
    let (mut t, mut before, mut f_before) = (t0, t0, 0.0);
    for _ in 0..march {
        let f = outside(t);
        if f <= 0.0 {
            // halved down, then the crossing put where the line between the last two points
            // outside and inside crosses 0
            let (mut lo, mut hi, mut f_lo, mut f_hi) = (before, t, f_before, f);
            for _ in 0..halvings {
                let mid = 0.5 * (lo + hi);
                let fm = outside(mid);
                if fm <= 0.0 {
                    hi = mid;
                    f_hi = fm;
                } else {
                    lo = mid;
                    f_lo = fm;
                }
            }
            return Some(crossing(lo, hi, f_lo, f_hi));
        }
        if t >= t_end {
            return None;
        }
        before = t;
        f_before = f;
        t = (t + (f * 0.75).max(least)).min(t_end);
    }
    None
}

/// Where the line through (`lo`, `f_lo`) and (`hi`, `f_hi`) crosses 0, `f_lo` >= 0 >= `f_hi`
/// (`hi` when they are equal).
pub fn crossing(lo: f64, hi: f64, f_lo: f64, f_hi: f64) -> f64 {
    let span = f_lo - f_hi;
    if span > 1e-12 {
        lo + (hi - lo) * (f_lo / span).clamp(0.0, 1.0)
    } else {
        hi
    }
}

/// How much of the light reaches the surface point `hit` (its shape's normal `n0`) from a bulb at
/// `light` seen `theta` radians wide (its radius over its distance), for a pixel `pixel` radii
/// across: the shadow ray marched `steps` times to where it leaves the outer sphere, the light's
/// unblocked part at each point the surface's distance (corrected by its slope) over the
/// penumbra's width there, never under a pixel; the least, eased.
pub fn shadow(
    panels: &[Panel],
    hit: V3,
    n0: V3,
    light: V3,
    theta: f64,
    pixel: f64,
    steps: u32,
) -> f64 {
    let l = normalize(sub(light, hit));
    if dot(n0, l) <= 0.0 || steps == 0 {
        return 0.0;
    }
    let o = add(hit, scale(n0, LIFT + 0.5 * pixel));
    let bq = dot(o, l);
    let oo = dot(o, o);
    // through the ball's body: no march
    let inner = bq * bq - (oo - INNER * INNER);
    if inner > 0.0 && -bq - inner.sqrt() > 0.0 {
        return 0.0;
    }
    let outer = bq * bq - (oo - OUTER * OUTER);
    let t_exit = if outer > 0.0 { -bq + outer.sqrt() } else { 0.0 };
    if t_exit <= 0.0 {
        return 1.0;
    }
    let step = t_exit / f64::from(steps);
    let mut t = step;
    let mut lit: f64 = 1.0;
    let mut last = 0.0;
    for _ in 0..steps {
        let p = add(o, scale(l, t));
        let len = length(p).max(1e-12);
        let u = scale(p, 1.0 / len);
        let sk = shape::skin(panels, u);
        let f = len - sk.radius;
        if f <= 0.0 {
            return 0.0;
        }
        let g = length(sk.slope(u)) / sk.radius;
        let fc = f / (1.0 + g * g).sqrt();
        // where between this point and the last the ray came nearest the surface, taking the
        // two distances as a ball's around the same point
        let (near, at) = if last > fc {
            let y = fc * fc / (2.0 * last);
            ((fc * fc - y * y).max(0.0).sqrt(), (t - y).max(0.0))
        } else {
            (fc, t)
        };
        lit = lit.min((near / width(at, theta, pixel)).clamp(0.0, 1.0));
        last = fc;
        if t >= t_exit {
            break;
        }
        t = (t + (0.75 * f).max(step)).min(t_exit);
    }
    lit * lit * (3.0 - 2.0 * lit)
}

/// The penumbra's width `t` along a shadow ray from a bulb `theta` radians wide: never under a
/// pixel (no glitter where a groove's wall shades its floor), except over the first eight pixels
/// of the ray, where it grows from nothing (the surface the ray leaves is not what hides the
/// light).
pub fn width(t: f64, theta: f64, pixel: f64) -> f64 {
    (t * theta).max(pixel.min(t / SHADOW_RAMP))
}

/// Over how many pixels of a shadow ray the pixel's floor on the penumbra grows in.
pub const SHADOW_RAMP: f64 = 8.0;

/// The share of the sky the surface at `u` sees across its seams (1: all of it): the horizon on
/// each side along the way the soft distance grows, sampled at the inner pair and (weighted by
/// `outer`) the outer pair; the slice across the seam sees the mean of their cosines, the slice
/// along it all of it.
pub fn horizon(panels: &[Panel], u: V3, sk: &Skin, outer: f64) -> f64 {
    // the pillows' surface, the grooves left out (their floor is the seam's material, darkened by
    // the plain shade): the valley between two pillows, seen against the sphere's tangent plane
    // there (the pillow's own slope would put a crease along the seam)
    let hit = scale(u, padded(sk));
    let n0 = u;
    let way = {
        let t = sub(sk.pull, scale(u, dot(u, sk.pull)));
        if length(t) > 1e-9 {
            normalize(t)
        } else {
            normalize(sub(sk.across, scale(u, dot(u, sk.across))))
        }
    };
    let cos_at = |angle: f64| {
        let d = add(scale(u, angle.cos()), scale(way, angle.sin()));
        let w = sub(scale(d, padded(&shape::skin(panels, d))), hit);
        let h = dot(w, n0);
        if h <= 0.0 {
            return 1.0;
        }
        let across = length(sub(w, scale(n0, h)));
        across / (across * across + h * h).sqrt()
    };
    let side = |s: f64| {
        let inner = cos_at(s * HORIZON[0]);
        let far = 1.0 + (cos_at(s * HORIZON[1]) - 1.0) * outer;
        inner.min(far)
    };
    (1.0 + (side(1.0) + side(-1.0)) / 2.0) / 2.0
}

/// The pillows' surface's radius (the groove left out).
fn padded(sk: &Skin) -> f64 {
    sk.radius + shape::groove(sk.seam)
}

/// The traced occlusion from the share of the sky seen.
pub fn occlusion(seen: f64) -> f64 {
    (1.0 - K * (1.0 - seen)).clamp(0.0, 1.0)
}

/// The plain shade, from the shape alone: the deeper below the crowns, the less light reaches.
pub fn plain_shade(sk: &Skin) -> f64 {
    let below = ((1.0 - sk.radius) / (shape::PILLOW + shape::GROOVE_DEPTH)).clamp(0.0, 1.0);
    1.0 - 0.45 * below.powf(1.5)
}
