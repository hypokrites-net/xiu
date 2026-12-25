//! The little vector and rotation arithmetic the scene needs, in f64 (the GPU is given f32): no
//! maths crate for six functions.

pub type V3 = [f64; 3];

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn length(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// `a` made one long (a vector of no length stays as it is).
pub fn normalize(a: V3) -> V3 {
    let l = length(a);
    if l > 0.0 { scale(a, 1.0 / l) } else { a }
}

/// A rotation as a unit quaternion (w, x, y, z).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub w: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Quat {
    pub const IDENTITY: Quat = Quat {
        w: 1.0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    /// The rotation by `angle` radians about `axis` (any length but none).
    pub fn about(axis: V3, angle: f64) -> Quat {
        let a = normalize(axis);
        let (s, c) = (angle / 2.0).sin_cos();
        Quat {
            w: c,
            x: a[0] * s,
            y: a[1] * s,
            z: a[2] * s,
        }
    }

    /// A rotation spread evenly over all rotations, from three numbers from 0 to 1 (Shoemake).
    pub fn uniform(u1: f64, u2: f64, u3: f64) -> Quat {
        let tau = std::f64::consts::TAU;
        let (a, b) = ((1.0 - u1).sqrt(), u1.sqrt());
        Quat {
            w: b * (tau * u3).cos(),
            x: a * (tau * u2).sin(),
            y: a * (tau * u2).cos(),
            z: b * (tau * u3).sin(),
        }
        .normalized()
    }

    /// `self` then `other`'s rotation after it: other * self.
    pub fn then(self, other: Quat) -> Quat {
        let (a, b) = (other, self);
        Quat {
            w: a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
            x: a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
            y: a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
            z: a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        }
    }

    pub fn normalized(self) -> Quat {
        let n = (self.w * self.w + self.x * self.x + self.y * self.y + self.z * self.z).sqrt();
        if n > 0.0 {
            Quat {
                w: self.w / n,
                x: self.x / n,
                y: self.y / n,
                z: self.z / n,
            }
        } else {
            Quat::IDENTITY
        }
    }

    /// `v` turned by this rotation.
    pub fn rotate(self, v: V3) -> V3 {
        let u = [self.x, self.y, self.z];
        let t = scale(cross(u, v), 2.0);
        add(add(v, scale(t, self.w)), cross(u, t))
    }

    /// The rotation's matrix, by columns: the images of the x, y and z axes.
    pub fn columns(self) -> [V3; 3] {
        [
            self.rotate([1.0, 0.0, 0.0]),
            self.rotate([0.0, 1.0, 0.0]),
            self.rotate([0.0, 0.0, 1.0]),
        ]
    }
}
