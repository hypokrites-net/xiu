use super::{Point, Pose};
use crate::grid::{CellSize, Margins};

mod edge;

/// Columns in WGSL order, multiplying column vectors.
pub type Matrix = [[f32; 4]; 4];
type Vector = [f64; 3];

const NEAR: f64 = 0.05;
const FAR: f64 = 10.0;

/// Layout of the presented grid in original surface pixels. Actual dimensions
/// can differ from the window's capacity during a debounced resize.
#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub cell: CellSize,
    pub margins: Margins,
    pub cols: usize,
    pub rows: usize,
}

/// Freeze this with a frame. The eye is at the origin looking down +Z.
/// One focal length is the longer surface dimension, so pixels are square.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    size: Point,
    half: Point,
    distance: f64,
    right: Vector,
    up: Vector,
    normal: Vector,
}

fn dot(a: Vector, b: Vector) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Camera {
    pub fn new((width, height): (u32, u32), pose: Pose) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let (w, h) = (f64::from(width), f64::from(height));
        let focal = w.max(h);
        let (sy, cy) = pose.yaw.to_radians().sin_cos();
        let (sp, cp) = pose.pitch.to_radians().sin_cos();
        // Columns of Ry(yaw) * Rx(pitch), an orthonormal basis in eye space.
        Some(Self {
            size: (w, h),
            half: (w / (2.0 * focal), h / (2.0 * focal)),
            distance: pose.distance,
            right: [cy, 0.0, -sy],
            up: [sy * sp, cp, cy * sp],
            normal: [sy * cp, -sp, cy * cp],
        })
    }

    /// Perspective with WebGPU depth 0..1 and clip W = eye Z. X and Y are
    /// already in half-screen units, so reset needs no rounded reciprocals.
    pub fn projection(&self) -> Matrix {
        let a = FAR / (FAR - NEAR);
        [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., a as f32, 1.],
            [0., 0., (-NEAR * a) as f32, 0.],
        ]
    }

    /// A strip has local X and Y in [-1, 1]. Rotate in square pixels, then express eye X and Y in
    /// half-screen units, Z in focal lengths.
    pub fn model(&self) -> Matrix {
        let (w, h) = self.half;
        let axis = |v: Vector, scale: f64| {
            [
                (v[0] * scale / w) as f32,
                (v[1] * scale / h) as f32,
                (v[2] * scale) as f32,
                0.,
            ]
        };
        [
            axis(self.right, w),
            axis(self.up, h),
            axis(self.normal, 1.0),
            [0., 0., self.distance as f32, 1.],
        ]
    }

    /// Texture UV to physical window point, including corners outside the
    /// window for measuring the desired raster size and positioning the IME.
    pub fn project(&self, (u, v): Point) -> Option<Point> {
        let (w, h) = self.half;
        let x = (2.0 * u - 1.0) * w;
        let y = (1.0 - 2.0 * v) * h;
        let axis = |i: usize| self.right[i] * x + self.up[i] * y;
        let z = self.distance + axis(2);
        (NEAR..=FAR).contains(&z).then(|| {
            (
                (1.0 + axis(0) / (z * w)) * self.size.0 / 2.0,
                (1.0 - axis(1) / (z * h)) * self.size.1 / 2.0,
            )
        })
    }

    /// Intersect the ray from the eye with the plane through (0, 0, distance).
    /// Dotting the offset into the rotated basis undoes both turns.
    pub fn uv_at(&self, (x, y): Point) -> Option<Point> {
        let (width, height) = self.size;
        if !(0.0..width).contains(&x) || !(0.0..height).contains(&y) {
            return None;
        }
        let (u, v) = self.ray_uv((x, y))?;
        ((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v)).then_some((u, v))
    }

    fn ray_uv(&self, (x, y): Point) -> Option<Point> {
        let (width, height) = self.size;
        let (w, h) = self.half;
        let ray = [
            (2.0 * x / width - 1.0) * w,
            (1.0 - 2.0 * y / height) * h,
            1.0,
        ];
        let denom = dot(ray, self.normal);
        if denom.abs() <= f64::EPSILON {
            return None;
        }
        let t = self.distance * self.normal[2] / denom;
        if !(NEAR..=FAR).contains(&t) {
            return None;
        }
        let offset = [ray[0] * t, ray[1] * t, t - self.distance];
        let u = (1.0 + dot(offset, self.right) / w) / 2.0;
        let v = (1.0 - dot(offset, self.up) / h) / 2.0;
        Some((u, v))
    }

    /// Zero-based (row, column), as in grid::cell_origin. Margins, partial
    /// trailing space and locations outside the presented grid are misses.
    pub fn cell_at(&self, point: Point, grid: Grid) -> Option<(usize, usize)> {
        let (y, x) = self.pixel_at(point, grid)?;
        Some((y / grid.cell.height as usize, x / grid.cell.width as usize))
    }

    /// SGR 1016 uses the same inverse, in original text-area pixels (y, x).
    /// Neither the surface margins nor a zoomed raster are part of the pty size.
    pub fn pixel_at(&self, point: Point, grid: Grid) -> Option<(usize, usize)> {
        let (u, v) = self.uv_at(point)?;
        // Avoid the UV round trip at exact pixel boundaries in the flat view.
        let (x, y) = if self.distance == 1.0 && self.normal[2] == 1.0 {
            point
        } else {
            (u * self.size.0, v * self.size.1)
        };
        let index = |pixel: f64, before: u32, step: u32, count: usize| {
            let offset = pixel - f64::from(before);
            if offset < 0.0 || step == 0 {
                return None;
            }
            let i = (offset / f64::from(step)) as usize;
            (i < count).then_some(offset as usize)
        };
        let col = index(x, grid.margins.left, grid.cell.width, grid.cols)?;
        let row = index(y, grid.margins.top, grid.cell.height, grid.rows)?;
        Some((row, col))
    }

    /// Project the four corners of a cursor in original surface pixels. A
    /// pitched and yawed panel need not have extrema at opposite corners.
    pub fn project_area(&self, origin: (u32, u32), size: (u32, u32)) -> Option<(Point, Point)> {
        let (x, y) = (f64::from(origin.0), f64::from(origin.1));
        let (right, bottom) = (x + f64::from(size.0), y + f64::from(size.1));
        if self.distance == 1.0 && self.normal[2] == 1.0 {
            return Some(((x, y), (right, bottom)));
        }
        let mut min = (f64::INFINITY, f64::INFINITY);
        let mut max = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for px in [x, right] {
            for py in [y, bottom] {
                let (u, v) = self.project((px / self.size.0, py / self.size.1))?;
                min = (min.0.min(u), min.1.min(v));
                max = (max.0.max(u), max.1.max(v));
            }
        }
        Some((min, max))
    }
}
