//! Background tiling and patterned borders for both drawers.
//! Work clockwise in side-local coordinates (x along, y inward).
use super::*;

use lhtml_css::values::{ComputedLength, Gradient, GradientKind, Hue, Space as ColorSpace};

struct Ramp {
    stops: Vec<(f32, Option<Rgba>)>,
    repeat: bool,
    space: ColorSpace,
    hue: Hue,
}

impl Ramp {
    fn new(g: &Gradient<ComputedLength>, basis: f32, current: Rgba, flat_ellipse: bool) -> Self {
        let mut stops: Vec<_> = g
            .stops
            .iter()
            .map(|&(c, p)| {
                (
                    p.map_or(f32::NAN, |v| v.resolve(Some(basis))),
                    c.map(|v| v.resolve(current)),
                )
            })
            .collect();
        let last = stops.len() - 1;
        if stops[0].0.is_nan() {
            stops[0].0 = 0.
        }
        if stops[last].0.is_nan() {
            stops[last].0 = basis
        }
        // Clamp positioned stops before distributing each omitted run.
        let mut prev = 0;
        for i in 1..=last {
            if stops[i].0.is_nan() {
                continue;
            }
            let start = stops[prev].0;
            stops[i].0 = stops[i].0.max(start);
            let step = (stops[i].0 - start) / (i - prev) as f32;
            for (j, stop) in stops.iter_mut().enumerate().take(i).skip(prev + 1) {
                stop.0 = start + step * (j - prev) as f32
            }
            prev = i;
        }
        // A repeat whose stops all share one place is its last colour, as the
        // web platform pages normalization-*-degenerate.html expect.
        if last > 0 && flat_ellipse {
            let ink = if g.repeating && stops[0].0 != stops[last].0 {
                Self::average(&stops)
            } else {
                stops[last].1.unwrap()
            };
            stops.truncate(1);
            stops[0].1 = Some(ink);
        }
        Self {
            stops,
            repeat: g.repeating,
            space: g.space,
            hue: g.hue,
        }
    }

    // CSS Images 3 §3.3: average adjacent colors in premultiplied sRGBA.
    fn average(stops: &[(f32, Option<Rgba>)]) -> Rgba {
        let mut colors = stops.iter().filter_map(|&(p, c)| c.map(|c| (p, c)));
        let (mut start, mut left) = colors.next().unwrap();
        let mut sum = [0.; 4];
        let mut total = 0.;
        for (end, right) in colors {
            let span = f64::from(end) - f64::from(start);
            for c in [left, right] {
                let weight = span * f64::from(c.a);
                sum[0] += weight * f64::from(c.r);
                sum[1] += weight * f64::from(c.g);
                sum[2] += weight * f64::from(c.b);
                sum[3] += weight;
                total += span;
            }
            (start, left) = (end, right);
        }
        let [r, g, b, a] = sum;
        if a == 0. {
            return Rgba::TRANSPARENT;
        }
        let channel = |v: f64| (v / a).round() as u8;
        Rgba::new(channel(r), channel(g), channel(b), (a / total).round() as u8)
    }

    fn sample(&self, mut x: f64) -> Rgba {
        let s = &self.stops;
        let end = s[s.len() - 1];
        if self.repeat {
            let period = end.0 - s[0].0;
            if period <= 0. {
                return end.1.unwrap();
            }
            x = (x - s[0].0 as f64).rem_euclid(period as f64) + s[0].0 as f64;
        }
        let i = s.partition_point(|p| p.0 as f64 <= x);
        if i == 0 {
            return s[0].1.unwrap();
        }
        if i == s.len() {
            return end.1.unwrap();
        }
        let (a, b) = (&s[i - 1], &s[i]);
        let (lo, hi, hint) = if a.1.is_none() {
            (s[i - 2], *b, Some(a.0))
        } else if b.1.is_none() {
            (*a, s[i + 1], Some(b.0))
        } else {
            (*a, *b, None)
        };
        let mut t = ((x - lo.0 as f64) / (hi.0 - lo.0) as f64) as f32;
        if let Some(h) = hint {
            let mid = (h - lo.0) / (hi.0 - lo.0);
            t = if mid <= 0. {
                1.
            } else if mid >= 1. {
                0.
            } else {
                t.powf(0.5_f32.ln() / mid.ln())
            }
        }
        self.space.mix(self.hue, lo.1.unwrap(), hi.1.unwrap(), t)
    }
}

enum Line {
    Linear(f32, f32),
    Corner(f32, f32, f32),
    Radial(f32, f32),
    Conic(f32),
}

impl Painter<'_> {
    pub(super) fn gradient(
        &mut self,
        g: &Gradient<ComputedLength>,
        (style, layer): (&ComputedValues, usize),
        area: LayoutRect,
        clip: LayoutRect,
        curve: Option<Round>,
        text: Option<(&TextFragment, Space, TextOrigin)>,
    ) {
        let area = snapped(match *style.background_attachment.at(layer) {
            BackgroundAttachment::Fixed if !style.within_transform => self.viewport,
            _ => area,
        });
        let [px, py] = *style.background_position.at(layer);
        let repeat = *style.background_repeat.at(layer);
        let axis =
            |origin: f32, extent: f32, edge: f32, length: f32, position: ComputedLength, mode: RepeatMode, i: usize| {
                let size = match *style.background_size.at(layer) {
                    BackgroundSize::Explicit(s) => s[i].resolve(Some(extent)).unwrap_or(extent),
                    _ => extent,
                };
                // Subpixel tiles hit the pixel floor below. Dividing by a tiny
                // positive size first can overflow the count and erase the tile.
                let size = if size >= 1. && mode == RepeatMode::Round {
                    extent / (extent / size).round().max(1.)
                } else {
                    size
                };
                let size = if size > 0. { size.max(1.) } else { 0. };
                let (start, stride, count) = tiles(
                    origin + position.resolve(Some(extent - size)),
                    size,
                    mode,
                    (origin, extent),
                    (edge, length),
                );
                (size, start, stride, count)
            };
        let (w, x, dx, nx) = axis(area.x, area.width, clip.x, clip.width, px, repeat.x, 0);
        let (h, y, dy, ny) = axis(area.y, area.height, clip.y, clip.height, py, repeat.y, 1);
        if nx == 0 || ny == 0 {
            return;
        }
        let clip = snapped(clip);
        let mesh = self.gradient_mesh(g, style.color, clip, (w, x, dx, nx), (h, y, dy, ny));
        for (r, ink) in mesh {
            if let Some((t, mut space, origin)) = text {
                space.clip = Some(intersect(r, space.clip));
                if !self.text_runs(t, space, origin, self.blended(color(ink)), true) {
                    return;
                }
            } else {
                self.add_in(
                    Some(clip),
                    self.round.and(curve),
                    DisplayItem::Rect {
                        rect: rect(r),
                        color: self.blended(color(ink)),
                        radii: None,
                    },
                );
            }
        }
    }

    /// CSS Masking 1, mask-image and mask-mode: for a generated image
    /// match-source uses the alpha channel. For a single solid fill we can
    /// apply coverage directly, retaining enclosing clips. Overlapping draws
    /// need an offscreen mask on the composited group.
    pub(super) fn gradient_mask(
        &mut self,
        g: &Gradient<ComputedLength>,
        current: Rgba,
        area: LayoutRect,
        first: usize,
    ) {
        let mut fill = None;
        for (i, item) in self.list.items[first..].iter().enumerate() {
            match item {
                DisplayItem::PushClip { .. } | DisplayItem::PopClip => (),
                DisplayItem::Rect {
                    rect,
                    color,
                    radii: None,
                } if fill.is_none() => {
                    fill = Some((first + i, *rect, *color));
                }
                _ => return,
            }
        }
        let Some((index, r, ink)) = fill else { return };
        let clip = intersect(area, Some(LayoutRect::new(r.x, r.y, r.width, r.height)));
        let mesh = self.gradient_mesh(
            g,
            current,
            clip,
            (area.width, area.x, area.width, 1),
            (area.height, area.y, area.height, 1),
        );
        if self.list.items.len() - 1 + self.open + mesh.len() > MAX_ITEMS {
            self.reached(LimitReached::Items);
            return;
        }
        self.list.items.splice(
            index..=index,
            mesh.into_iter().map(|(cell, mask)| {
                let a = ((u16::from(ink.a) * u16::from(mask.a) + 127) / 255) as u8;
                DisplayItem::Rect {
                    rect: rect(cell),
                    color: Color { a, ..ink },
                    radii: None,
                }
            }),
        );
    }

    fn gradient_mesh(
        &mut self,
        g: &Gradient<ComputedLength>,
        current: Rgba,
        clip: LayoutRect,
        (w, x, dx, nx): (f32, f32, f32, usize),
        (h, y, dy, ny): (f32, f32, f32, usize),
    ) -> Vec<(LayoutRect, Rgba)> {
        if w <= 0. || h <= 0. || clip.width <= 0. || clip.height <= 0. {
            return Vec::new();
        }
        let (cx, cy) = (g.center[0].resolve(Some(w)), g.center[1].resolve(Some(h)));
        let (line, basis) = match g.kind {
            GradientKind::Linear(turns) => {
                let (a, b) = (turns.rem_euclid(1.) * std::f32::consts::TAU).sin_cos();
                let snap = |v: f32| if v.abs() < 1e-6 { 0. } else { v };
                let (a, b) = if turns.rem_euclid(0.25) == 0.125 {
                    let diagonal = std::f32::consts::FRAC_1_SQRT_2;
                    (diagonal.copysign(a), diagonal.copysign(-b))
                } else {
                    (snap(a), snap(-b))
                };
                (Line::Linear(a, b), a.abs() * w + b.abs() * h)
            }
            GradientKind::Corner(a, b) => {
                let d = w.hypot(h);
                (Line::Corner(a * h, b * w, d), 2. * w * h / d)
            }
            GradientKind::Conic(t) => (Line::Conic(t.rem_euclid(1.)), 1.),
            GradientKind::Radial {
                circle,
                closest,
                corner,
            } => {
                let pick = if closest { f32::min } else { f32::max };
                let rx = pick(cx.abs(), (w - cx).abs());
                let ry = pick(cy.abs(), (h - cy).abs());
                let (rx, ry) = if let Some([a, b]) = g.radii {
                    (a.resolve(Some(w)), b.resolve(Some(h)))
                } else if circle {
                    let r = if corner { rx.hypot(ry) } else { pick(rx, ry) };
                    (r, r)
                } else if corner {
                    (rx * std::f32::consts::SQRT_2, ry * std::f32::consts::SQRT_2)
                } else {
                    (rx, ry)
                };
                // CSS Images 3 §3.2.3: even a zero-radius circle stays circular.
                let line = if circle {
                    Line::Radial(1., 1.)
                } else {
                    Line::Radial(rx, ry)
                };
                (line, rx)
            }
        };
        let flat_ellipse = matches!(line, Line::Radial(rx, 0.) if rx > 0.);
        let ramp = Ramp::new(g, basis, current, flat_ellipse);
        let solid = ramp.stops.len() == 1;
        // Bound the entire fill, including repeats. The display list has no
        // procedural image primitive. Sample a device-aligned mesh at cell
        // centres, spending the resolution on the varying axes only.
        let flat_x = (solid || matches!(line, Line::Linear(0., _))) && dx == w;
        let flat_y = (solid || matches!(line, Line::Linear(_, 0.))) && dy == h;
        // Keep sharp edges at device resolution when adjacent cells
        // coalesce cheaply. If the mesh fills up, retry at a resolution
        // guaranteed to fit before committing anything to the list.
        const MAX_CELLS: usize = 24 * 1024;
        let mut mesh = Vec::new();
        'resolution: for limit in [1024, 128] {
            mesh.clear();
            let cells = |start: f32, stride: f32, size: f32, count: usize, low: f32, high: f32, flat: bool| {
                let low = low.max(start.round());
                let high = high.min((start + stride * (count - 1) as f32 + size).round());
                let n = ((high - low) as usize).min(if flat { 1 } else { limit });
                let edge = |i: usize| low + ((high - low) * (i as f32 / n as f32)).round();
                (0..n)
                    .map(|i| {
                        let (a, b) = (edge(i), edge(i + 1));
                        let middle = (a + b) * 0.5;
                        let tile = ((middle - start) / stride).floor().clamp(0., (count - 1) as f32);
                        let offset = middle - (start + stride * tile);
                        (a, b, offset)
                    })
                    .collect::<Vec<_>>()
            };
            let xs = cells(x, dx, w, nx, clip.x, clip.right(), flat_x);
            let ys = cells(y, dy, h, ny, clip.y, clip.bottom(), flat_y);
            let Some(budget) = self.gradient_budget.checked_sub((xs.len() * ys.len()).max(1)) else {
                self.reached(LimitReached::Items);
                return Vec::new();
            };
            self.gradient_budget = budget;
            for (top, bottom, v) in ys {
                if dy > h && v >= h {
                    continue;
                }
                let mut spans = xs
                    .iter()
                    .map(|&(left, right, u)| {
                        let ink = if dx > w && u >= w {
                            Rgba::TRANSPARENT
                        } else {
                            ramp.sample(match line {
                                Line::Linear(a, b) => {
                                    let (u, v) = (u - w * 0.5, v - h * 0.5);
                                    // CSS Images 3 §3.1. Points on a perpendicular
                                    // share one color. Combine equal-magnitude
                                    // terms before scaling so roundoff cannot
                                    // put pixels on opposite sides of a hard stop.
                                    if a == b {
                                        (basis * 0.5 + (u + v) * a) as f64
                                    } else if a == -b {
                                        (basis * 0.5 + (u - v) * a) as f64
                                    } else {
                                        (basis * 0.5 + u * a + v * b) as f64
                                    }
                                }
                                Line::Corner(a, b, d) => {
                                    // Divide once so perpendicular displacements cancel exactly.
                                    (basis * 0.5 + ((u - w * 0.5) * a + (v - h * 0.5) * b) / d) as f64
                                }
                                Line::Radial(_, 0.) => (u as f64 - cx as f64).abs(),
                                Line::Radial(rx, ry) => {
                                    (u as f64 - cx as f64).hypot((v as f64 - cy as f64) * rx as f64 / ry as f64)
                                }
                                Line::Conic(t) => {
                                    ((u - cx).atan2(cy - v) / std::f32::consts::TAU - t).rem_euclid(1.) as f64
                                }
                            })
                        };
                        (left, right, ink)
                    })
                    .peekable();
                while let Some((left, mut right, ink)) = spans.next() {
                    while let Some((_, end, _)) = spans.next_if(|s| s.2 == ink) {
                        right = end;
                    }
                    if ink.a == 0 {
                        continue;
                    }
                    let r = LayoutRect::new(left, top, right - left, bottom - top);
                    if mesh.len() == MAX_CELLS {
                        continue 'resolution;
                    }
                    mesh.push((r, ink));
                }
            }
            break;
        }
        mesh
    }
}

pub(super) fn opaque_square_interior(b: &BoxFragment, radii: Radii) -> bool {
    let s = &b.style;
    let w = b.border;
    [
        (w.top, s.border_top_style, s.border_top_color),
        (w.right, s.border_right_style, s.border_right_color),
        (w.bottom, s.border_bottom_style, s.border_bottom_color),
        (w.left, s.border_left_style, s.border_left_color),
    ]
    .into_iter()
    .all(|(width, style, color)| {
        width > 0. && width.fract() == 0. && style == CssBorderStyle::Solid && s.resolve_color(color).a == 255
    }) && edge_radii(
        radii,
        Sides {
            top: -w.top,
            right: -w.right,
            bottom: -w.bottom,
            left: -w.left,
        },
    )
    .is_zero()
}

/// The style a side is drawn with: a groove or ridge narrower than two
/// pixels has no room for two bands and is drawn solid in its own colour, as a
/// double narrower than three pixels is (CSS Backgrounds 3, 4.2).
pub(super) fn effective_style(style: BorderStyle, width: f32) -> BorderStyle {
    match style {
        BorderStyle::Groove | BorderStyle::Ridge if width < 2. => BorderStyle::Solid,
        BorderStyle::Double if width < 3. => BorderStyle::Solid,
        other => other,
    }
}

pub(super) fn visual_box(b: &BoxFragment, edge: VisualBox) -> LayoutRect {
    match edge {
        VisualBox::ContentBox => b.content,
        VisualBox::PaddingBox => b.padding_box(),
        VisualBox::BorderBox => b.border_box(),
    }
}

/// CSS Backgrounds 3 §3.5: a local layer moves with the contents. Extend
/// its chosen box by the scrollable range, keeping the insets of that box
/// relative to the padding edge. Both image types use this positioning area.
pub(super) fn local_area(
    mut area: LayoutRect,
    padding: LayoutRect,
    overflow: LayoutRect,
    offset: (f32, f32),
) -> LayoutRect {
    area.width += overflow.width - padding.width;
    area.height += overflow.height - padding.height;
    area.translate(-offset.0, -offset.1)
}

/// First visible origin, stride and count. The positioning area establishes
/// the pattern even when the painting area extends outside it.
pub(super) fn tiles(
    position: f32,
    size: f32,
    mode: RepeatMode,
    (origin, extent): (f32, f32),
    (edge, length): (f32, f32),
) -> (f32, f32, usize) {
    if size <= 0. || length <= 0. || !size.is_finite() {
        return (0., 0., 0);
    }
    let size64 = f64::from(size);
    let (anchor, stride) = match mode {
        RepeatMode::Space if extent >= 2. * size => {
            // Pin both end tiles, distributing only the space between them.
            let extent = f64::from(extent);
            let count = (extent / size64).floor();
            (origin, (extent - size64) / (count - 1.))
        }
        RepeatMode::NoRepeat | RepeatMode::Space => {
            let visible = position < edge + length && position + size > edge;
            return (position, size, usize::from(visible));
        }
        RepeatMode::Round | RepeatMode::Repeat => (position, size64),
    };
    // Skip directly to the clip, including when it begins inside a gap.
    let mut offset = (f64::from(edge) - f64::from(anchor)).rem_euclid(stride);
    if offset >= size64 {
        offset -= stride;
    }
    let count = ((f64::from(length) + offset) / stride).ceil() as usize;
    (edge - offset as f32, stride as f32, count)
}

#[derive(Clone, Copy)]
struct Cut {
    outer: Point,
    inner: Point,
}

fn lerp(a: Point, b: Point, t: f32) -> Point {
    Point {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
    }
}

impl Cut {
    fn at(self, t: f32) -> Point {
        lerp(self.outer, self.inner, t)
    }
    fn between(self, other: Self, t: f32) -> Self {
        Self {
            outer: lerp(self.outer, other.outer, t),
            inner: lerp(self.inner, other.inner, t),
        }
    }
}

// Both sides meet at the same ellipse parameter. Follow the inset
// ellipse independently so a collapsed inner radius becomes a square.
fn corner(radius: Size, adjacent: f32, width: f32, angle: f32) -> Cut {
    let edge = |x: f32, y: f32| {
        let rx = radius.width - x;
        let ry = radius.height - y;
        if rx <= 0. || ry <= 0. {
            return Point { x, y };
        }
        Point {
            x: x + rx * (1. - angle.sin()),
            y: y + ry * (1. - angle.cos()),
        }
    };
    Cut {
        outer: edge(0., 0.),
        inner: edge(adjacent, width),
    }
}

fn side_path(length: f32, width: f32, ends: [(Size, f32); 2]) -> Vec<(f32, Cut)> {
    let mut path: Vec<(f32, Cut)> = Vec::new();
    let mut distance = 0.;
    for (end, (radius, adjacent)) in ends.into_iter().enumerate() {
        let steps = (radius.width.max(radius.height).sqrt().ceil() as usize).clamp(1, 64);
        for i in 0..=steps {
            let part = if end == 0 { steps - i } else { i };
            let mut cut = corner(
                radius,
                adjacent,
                width,
                std::f32::consts::FRAC_PI_4 * part as f32 / steps as f32,
            );
            // Beyond the join, cuts must be perpendicular to the straight
            // edge. Interpolating the two mitres would skew every dash.
            if part == 0 {
                let x = cut.outer.x.max(cut.inner.x);
                cut.outer.x = x;
                cut.inner.x = x;
            }
            if end == 1 {
                cut.outer.x = length - cut.outer.x;
                cut.inner.x = length - cut.inner.x;
            }
            if let Some(&(_, prev)) = path.last() {
                let (p, q) = (prev.at(0.5), cut.at(0.5));
                let step = (p.x - q.x).hypot(p.y - q.y);
                if step == 0. {
                    continue;
                }
                distance += step;
            }
            path.push((distance, cut));
        }
    }
    path
}

fn sample(path: &[(f32, Cut)], distance: f32) -> Cut {
    let i = path.partition_point(|&(d, _)| d < distance);
    if i == 0 {
        return path[0].1;
    }
    if i == path.len() {
        return path[i - 1].1;
    }
    let (start, a) = path[i - 1];
    let (end, b) = path[i];
    a.between(b, (distance - start) / (end - start))
}

struct Side<'a, 'b> {
    painter: &'a mut Painter<'b>,
    clip: Option<LayoutRect>,
    rect: Rect,
    index: usize,
    color: Color,
}

impl Side<'_, '_> {
    fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, radii: Option<Radii>) {
        if w <= 0. || h <= 0. {
            return;
        }
        let r = self.rect;
        let (x, y, w, h) = match self.index {
            0 => (r.x + x, r.y + y, w, h),
            1 => (r.x + r.width - y - h, r.y + x, h, w),
            2 => (r.x + r.width - x - w, r.y + r.height - y - h, w, h),
            _ => (r.x + y, r.y + r.height - x - w, h, w),
        };
        self.painter.add(
            self.clip,
            DisplayItem::Rect {
                rect: Rect::new(px(x), px(y), px(w), px(h)),
                color: self.color,
                radii,
            },
        );
    }

    // Scan convert only the painted strip, including the diagonal joins.
    // The inner contour runs backwards. One row may hit both corners.
    fn strip(&mut self, path: &[(f32, Cut)], start: f32, end: f32, lo: f32, hi: f32) {
        let a = sample(path, start);
        let b = sample(path, end);
        let middle = &path[path.partition_point(|&(d, _)| d <= start)..];
        let middle = &middle[..middle.partition_point(|&(d, _)| d < end)];
        if middle.is_empty()
            && a.outer.y == b.outer.y
            && a.inner.y == b.inner.y
            && a.outer.x == a.inner.x
            && b.outer.x == b.inner.x
        {
            let (p, q) = (a.at(lo), b.at(hi));
            self.fill(p.x, p.y, q.x - p.x, q.y - p.y, None);
            return;
        }
        let mut polygon = vec![a.at(lo)];
        polygon.extend(middle.iter().map(|(_, c)| c.at(lo)));
        polygon.extend([b.at(lo), b.at(hi)]);
        polygon.extend(middle.iter().rev().map(|(_, c)| c.at(hi)));
        polygon.extend([a.at(hi), a.at(lo)]);
        let min = polygon.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let max = polygon.iter().map(|p| p.y).fold(0., f32::max);
        let mut hits = Vec::new();
        if max.ceil() - min.floor() > MAX_ITEMS as f32 {
            self.painter.reached(LimitReached::Items);
            return;
        }
        for row in min.floor() as usize..max.ceil() as usize {
            if self.painter.limits.contains(&LimitReached::Items) {
                break;
            }
            let y = row as f32 + 0.5;
            hits.clear();
            for edge in polygon.windows(2) {
                let (p, q) = (edge[0], edge[1]);
                if (p.y > y) != (q.y > y) {
                    hits.push(lerp(p, q, (y - p.y) / (q.y - p.y)).x);
                }
            }
            hits.sort_unstable_by(f32::total_cmp);
            for span in hits.as_chunks::<2>().0 {
                self.fill(span[0], row as f32, span[1] - span[0], 1., None);
            }
        }
    }
}

impl Painter<'_> {
    pub(super) fn patterned(
        &mut self,
        clip: Option<LayoutRect>,
        rect: Rect,
        widths: Sides<f32>,
        styles: Sides<BorderStyle>,
        colors: Sides<Color>,
        r: Radii,
    ) {
        let w = widths.to_array();
        let styles = styles.to_array();
        let colors = colors.to_array();
        // Square solid sides form one ring. Partition it without subpixel
        // joins so adjacent image clips never overlap or leave a seam.
        if colors == [colors[0]; 4]
            && r.is_zero()
            && styles
                .iter()
                .zip(w)
                .all(|(s, width)| width == 0. || *s == BorderStyle::Solid)
        {
            let [top, right, bottom, left] = w;
            let middle = (rect.height - top - bottom).max(0.);
            for band in [
                Rect::new(rect.x, rect.y, rect.width, top),
                Rect::new(rect.x, rect.y + rect.height - bottom, rect.width, bottom),
                Rect::new(rect.x, rect.y + top, left, middle),
                Rect::new(rect.x + rect.width - right, rect.y + top, right, middle),
            ] {
                if band.width > 0. && band.height > 0. {
                    self.add(
                        clip,
                        DisplayItem::Rect {
                            rect: band,
                            color: colors[0],
                            radii: None,
                        },
                    );
                }
            }
            return;
        }
        // Uniform double borders can keep the drawers' native antialiased
        // rounded rings, including at fractional device scales.
        if styles == [BorderStyle::Double; 4] && w == [w[0]; 4] && colors == [colors[0]; 4] {
            let width = w[0];
            let band = if width < 3. { width } else { (width / 3.).round() };
            for inset in [0., width - band] {
                let shrink = |s: Size| Size {
                    width: (s.width - inset).max(0.),
                    height: (s.height - inset).max(0.),
                };
                let radii = Radii {
                    top_left: shrink(r.top_left),
                    top_right: shrink(r.top_right),
                    bottom_right: shrink(r.bottom_right),
                    bottom_left: shrink(r.bottom_left),
                };
                self.add(
                    clip,
                    DisplayItem::Border {
                        rect: Rect::new(
                            px(rect.x + inset),
                            px(rect.y + inset),
                            (rect.width - 2. * inset).max(0.),
                            (rect.height - 2. * inset).max(0.),
                        ),
                        styles: Sides::all(BorderStyle::Solid),
                        colors: Sides::all(colors[0]),
                        widths: Sides::all(band),
                        radii: (!radii.is_zero()).then_some(radii),
                    },
                );
                if width == band {
                    break;
                }
            }
            return;
        }
        let radii = [r.top_left, r.top_right, r.bottom_right, r.bottom_left];
        for i in 0..4 {
            let width = w[i];
            let style = styles[i];
            if width <= 0. || colors[i].a == 0 || matches!(style, BorderStyle::None | BorderStyle::Hidden) {
                continue;
            }
            let next = (i + 1) % 4;
            let prev = (i + 3) % 4;
            let radius = |j: usize| {
                let s = radii[j];
                if i % 2 == 0 {
                    s
                } else {
                    Size {
                        width: s.height,
                        height: s.width,
                    }
                }
            };
            let length = if i % 2 == 0 { rect.width } else { rect.height };
            let path = side_path(length, width, [(radius(i), w[prev]), (radius(next), w[next])]);
            let len = path.last().unwrap().0;
            let mut side = Side {
                painter: self,
                clip,
                rect,
                index: i,
                color: colors[i],
            };
            match style {
                BorderStyle::Dotted => {
                    // Anchor a dot at each join, sharing a common corner only once.
                    let diameter = width.min(length);
                    let half = diameter * 0.5;
                    let start = (half - path[0].1.at(0.5).x).max(0.);
                    let end = (half - (length - path.last().unwrap().1.at(0.5).x)).max(0.);
                    let span = (len - start - end).max(0.);
                    let intervals = (span / (2. * width)).round() as usize;
                    if intervals > MAX_ITEMS {
                        side.painter.reached(LimitReached::Items);
                        return;
                    }
                    let s = Size {
                        width: half,
                        height: half,
                    };
                    let circle = Radii {
                        top_left: s,
                        top_right: s,
                        bottom_left: s,
                        bottom_right: s,
                    };
                    for k in 0..=intervals {
                        if side.painter.limits.contains(&LimitReached::Items) {
                            break;
                        }
                        if k > 0 && k == intervals && styles[next] == style && w[next] == width && colors[next].a > 0 {
                            break;
                        }
                        let mut p = sample(
                            &path,
                            if intervals == 0 {
                                len * 0.5
                            } else {
                                start + span * k as f32 / intervals as f32
                            },
                        )
                        .at(0.5);
                        p.x = p.x.max(half).min(length - half);
                        side.fill(p.x - half, p.y - half, diameter, diameter, Some(circle));
                    }
                }
                BorderStyle::Dashed => {
                    // Full end dashes, distribute the remainder over all gaps.
                    let dash = (3. * width).min(len);
                    let period = if width < 3. { 5. } else { 6. };
                    let count = ((len - dash) / (period * width)).round() as usize;
                    if count >= MAX_ITEMS {
                        side.painter.reached(LimitReached::Items);
                        return;
                    }
                    for k in 0..=count {
                        if side.painter.limits.contains(&LimitReached::Items) {
                            break;
                        }
                        let start = (len - dash) * k as f32 / count.max(1) as f32;
                        side.strip(&path, start, if k == count { len } else { start + dash }, 0., 1.);
                    }
                }
                BorderStyle::Double if width >= 3. => {
                    let band = (width / 3.).round() / width;
                    side.strip(&path, 0., len, 0., band);
                    side.strip(&path, 0., len, 1. - band, 1.);
                }
                BorderStyle::Groove | BorderStyle::Ridge => {
                    for inner in [false, true] {
                        let mut s = style;
                        side.color = colors[i];
                        shade_side(&mut s, &mut side.color, i == 0 || i == 3, inner);
                        let lo = if inner { 0.5 } else { 0. };
                        side.strip(&path, 0., len, lo, lo + 0.5);
                    }
                }
                _ => {
                    let mut s = style;
                    shade_side(&mut s, &mut side.color, i == 0 || i == 3, false);
                    side.strip(&path, 0., len, 0., 1.);
                }
            }
        }
    }
}
