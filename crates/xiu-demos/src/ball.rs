//! The ball's motion: a sphere flying straight at a calm speed inside the box, bouncing off its six
//! faces perfectly elastically, and spinning as a ball that touched the face it bounced off.
//!
//! A step finds the face the ball meets first, moves it exactly there, bounces it, and goes on
//! with what is left of the step, so no bounce is missed or doubled at any frame rate and the
//! ball never leaves the box. A bounce turns round only the speed towards the face: the speed
//! itself never changes (the energy of the motion stays exactly what it was). The spin is
//! changed by the touch: the surface of a spinning ball moves at the contact point, and the
//! face's grip takes most of that slip away, as a ball rolling along the face would have none
//! (its spin about the face's normal untouched, as friction cannot turn it). Between bounces
//! the spin turns the ball steadily.

use xiu_scheme::Rng;

use crate::math::{Quat, V3, add, cross, dot, length, normalize, scale, sub};
use crate::shape;
use crate::space::Space;

/// How fast the ball flies, in window heights a second.
pub const SPEED: f64 = 0.42;

/// How much of the slip at the contact a bounce takes away (1: it leaves rolling along the face).
pub const GRIP: f64 = 0.8;

/// The most bounces one step handles (a safety net: a step of a second has one or two).
const MAX_BOUNCES_A_STEP: usize = 100_000;

/// A face of the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    Left,
    Right,
    Bottom,
    Top,
    /// The window itself.
    Front,
    Back,
}

impl Face {
    pub const ALL: [Face; 6] = [
        Face::Left,
        Face::Right,
        Face::Bottom,
        Face::Top,
        Face::Front,
        Face::Back,
    ];

    /// The face at the low or high end of `axis` (x, y, z).
    pub fn of(axis: usize, high: bool) -> Face {
        match (axis, high) {
            (0, false) => Face::Left,
            (0, true) => Face::Right,
            (1, false) => Face::Bottom,
            (1, true) => Face::Top,
            (_, false) => Face::Front,
            (_, true) => Face::Back,
        }
    }

    /// The axis it is across, and whether it is at the axis's high end.
    pub fn axis(self) -> (usize, bool) {
        match self {
            Face::Left => (0, false),
            Face::Right => (0, true),
            Face::Bottom => (1, false),
            Face::Top => (1, true),
            Face::Front => (2, false),
            Face::Back => (2, true),
        }
    }

    /// The unit normal pointing from the face into the box.
    pub fn inward(self) -> V3 {
        let (axis, high) = self.axis();
        let mut n = [0.0; 3];
        n[axis] = if high { -1.0 } else { 1.0 };
        n
    }
}

/// A bounce: the face hit, the contact point on it, and how far into the step it happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    pub face: Face,
    pub point: V3,
    pub after: f64,
}

/// Where the ball starts, drawn from the scheme's seed before the box's size is known: its place
/// as a part of the box along each axis, its velocity, its spin, and how it is turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Start {
    place: V3,
    velocity: V3,
    spin: V3,
    turn: Quat,
}

impl Start {
    pub fn new(rng: &mut Rng) -> Start {
        let place = [0.0; 3].map(|_: f64| rng.range(0.25, 0.75));
        // no axis left almost still, so it reaches every face, the front and the back too
        let direction = [
            rng.sign() * rng.range(0.55, 1.0),
            rng.sign() * rng.range(0.4, 0.8),
            rng.sign() * rng.range(0.4, 0.8),
        ];
        let velocity = scale(normalize(direction), SPEED);
        let axis = normalize([
            rng.range(-1.0, 1.0),
            rng.range(-1.0, 1.0),
            rng.range(-1.0, 1.0),
        ]);
        let spin = scale(axis, rng.range(1.0, 3.0));
        let turn = Quat::uniform(rng.unit(), rng.unit(), rng.unit());
        Start {
            place,
            velocity,
            spin,
            turn,
        }
    }
}

/// The ball now: where it is, how it moves and spins, how it is turned (its frame to the
/// world's), and its radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ball {
    pub centre: V3,
    pub velocity: V3,
    /// Its angular velocity, radians a second about the world's axes.
    pub spin: V3,
    pub turn: Quat,
    /// Its outer radius (the crowns of its padded panels; its seams lie a little lower).
    pub radius: f64,
}

/// Where the ball's centre can be in `space`: the box less its outer radius on each side (its
/// panels' crowns, the furthest its padded surface reaches: [`shape::OUTER`]), so no part of it
/// ever sinks into a face.
pub fn bounds(space: &Space) -> (V3, V3) {
    let r = space.radius() * shape::OUTER;
    let (min, max) = (space.min(), space.max());
    (min.map(|m| m + r), max.map(|m| m - r))
}

impl Ball {
    /// The ball at `start` in `space`.
    pub fn place(start: &Start, space: &Space) -> Ball {
        let (lo, hi) = bounds(space);
        Ball {
            centre: std::array::from_fn(|i| lo[i] + (hi[i] - lo[i]) * start.place[i]),
            velocity: start.velocity,
            spin: start.spin,
            turn: start.turn,
            radius: space.radius(),
        }
    }

    /// The ball after the box changed (a resize): its new radius, and its centre kept inside.
    pub fn refit(&mut self, space: &Space) {
        self.radius = space.radius();
        let (lo, hi) = bounds(space);
        for i in 0..3 {
            self.centre[i] = self.centre[i].clamp(lo[i], hi[i]);
        }
    }

    /// The energy of its flight (per unit of mass): the same before and after every bounce.
    pub fn energy(&self) -> f64 {
        dot(self.velocity, self.velocity) / 2.0
    }

    /// How fast its surface slides over `face` where it would touch it: the contact point's
    /// velocity along the face.
    pub fn slip(&self, face: Face) -> V3 {
        let n = face.inward();
        let tangential = sub(self.velocity, scale(n, dot(self.velocity, n)));
        // the contact point is at -radius * n from the centre
        let surface = cross(self.spin, scale(n, -self.radius));
        let surface = sub(surface, scale(n, dot(surface, n)));
        add(tangential, surface)
    }

    /// Flies straight for `t` seconds, turning with its spin.
    fn fly(&mut self, t: f64) {
        self.centre = add(self.centre, scale(self.velocity, t));
        let rate = length(self.spin);
        if rate > 0.0 && t > 0.0 {
            self.turn = self
                .turn
                .then(Quat::about(self.spin, rate * t))
                .normalized();
        }
    }

    /// Bounces off `face`: the speed towards it turned round, the spin given by the touch.
    fn bounce(&mut self, face: Face) {
        let (axis, _) = face.axis();
        let n = face.inward();
        // the spin a ball rolling along this face would have, from its velocity along it
        let along = sub(self.velocity, scale(n, dot(self.velocity, n)));
        let rolling = scale(cross(n, along), 1.0 / self.radius);
        let about_normal = scale(n, dot(self.spin, n));
        let across = sub(self.spin, about_normal);
        self.spin = add(about_normal, add(across, scale(sub(rolling, across), GRIP)));
        // perfectly elastic: only the sign of the speed towards the face changes
        self.velocity[axis] = -self.velocity[axis];
    }

    /// Moves on by `dt` seconds in `space`, each bounce added to `impacts` in the order they
    /// happened.
    pub fn step(&mut self, dt: f64, space: &Space, impacts: &mut Vec<Impact>) {
        let (lo, hi) = bounds(space);
        let mut left = dt.max(0.0);
        let mut done = 0.0;
        for _ in 0..MAX_BOUNCES_A_STEP {
            // the face it meets first, and when
            let mut first: Option<(f64, Face)> = None;
            for axis in 0..3 {
                let v = self.velocity[axis];
                let (t, high) = if v > 0.0 {
                    ((hi[axis] - self.centre[axis]) / v, true)
                } else if v < 0.0 {
                    ((lo[axis] - self.centre[axis]) / v, false)
                } else {
                    continue;
                };
                let t = t.max(0.0);
                if first.is_none_or(|(sooner, _)| t < sooner) {
                    first = Some((t, Face::of(axis, high)));
                }
            }
            match first {
                Some((t, face)) if t <= left => {
                    self.fly(t);
                    let (axis, high) = face.axis();
                    self.centre[axis] = if high { hi[axis] } else { lo[axis] };
                    self.keep_inside(lo, hi);
                    self.bounce(face);
                    let mut point = self.centre;
                    point[axis] = if high {
                        space.max()[axis]
                    } else {
                        space.min()[axis]
                    };
                    impacts.push(Impact {
                        face,
                        point,
                        after: done + t,
                    });
                    left -= t;
                    done += t;
                }
                _ => {
                    self.fly(left);
                    self.keep_inside(lo, hi);
                    return;
                }
            }
        }
        log::warn!(
            "a step of {dt} s bounced the ball {MAX_BOUNCES_A_STEP} times: the rest skipped"
        );
    }

    /// Its centre within `lo`..`hi` (a rounding past a face is taken back).
    fn keep_inside(&mut self, lo: V3, hi: V3) {
        for i in 0..3 {
            self.centre[i] = self.centre[i].clamp(lo[i], hi[i]);
        }
    }
}
