use super::{Camera, Grid, Point};

impl Camera {
    /// Coordinates of a captured pointer in text-area pixels (row, column),
    /// and its signed physical distance above or below the projected grid.
    pub fn drag_pixel(&self, point: Point, grid: Grid) -> Option<((usize, usize), f64)> {
        let (width, height) = (
            grid.cols.checked_mul(grid.cell.width as usize)?,
            grid.rows.checked_mul(grid.cell.height as usize)?,
        );
        if width == 0 || height == 0 || !point.0.is_finite() || !point.1.is_finite() {
            return None;
        }
        let (left, top) = (f64::from(grid.margins.left), f64::from(grid.margins.top));
        let (right, bottom) = (left + width as f64, top + height as f64);
        let surface = |at| {
            self.ray_uv(at)
                .map(|(u, v)| (u * self.size.0, v * self.size.1))
        };
        let pixel = |(x, y): Point| {
            (
                ((y - top) as usize).min(height - 1),
                ((x - left) as usize).min(width - 1),
            )
        };
        if self.distance == 1.0 && self.normal[2] == 1.0 {
            return Some((pixel(point), point.1 - point.1.clamp(top, bottom)));
        }
        if let Some((x, y)) = surface(point)
            && (left..right).contains(&x)
            && (top..bottom).contains(&y)
        {
            return Some((pixel((x, y)), 0.0));
        }

        // Find the closest point in screen space. Clamping the ray's UV
        // would slide along a slanted edge, especially near a corner.
        let project = |(x, y): Point| self.project((x / self.size.0, y / self.size.1));
        let corners = [
            project((left, top))?,
            project((right, top))?,
            project((right, bottom))?,
            project((left, bottom))?,
        ];
        let mut closest = (f64::INFINITY, 0, 0.0, point);
        let mut outside = [0.0; 4];
        for (edge, distance) in outside.iter_mut().enumerate() {
            let (a, b) = (corners[edge], corners[(edge + 1) % 4]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let (x, y) = (point.0 - a.0, point.1 - a.1);
            let length_sq = dx * dx + dy * dy;
            *distance = ((dy * x - dx * y) / length_sq.sqrt()).max(0.0);
            let t = ((x * dx + y * dy) / length_sq).clamp(0.0, 1.0);
            let at = (a.0 + t * dx, a.1 + t * dy);
            let d = (point.0 - at.0).hypot(point.1 - at.1);
            if d < closest.0 {
                closest = (d, edge, t, at);
            }
        }
        let (_, edge, t, at) = closest;
        let (mut row, mut col) = pixel(surface(at)?);
        let vertical = match (edge, t) {
            (0, _) | (1, 0.0) | (3, 1.0) => -outside[0],
            (2, _) | (1, 1.0) | (3, 0.0) => outside[2],
            _ => 0.0,
        };
        match edge {
            0 => row = 0,
            1 => col = width - 1,
            2 => row = height - 1,
            _ => col = 0,
        }
        Some(((row, col), vertical))
    }
}
