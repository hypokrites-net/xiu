//! Groups cut by a polygon ([`DisplayItem::PushPolygonClip`]): how much of each pixel a
//! polygon covers, and a way to draw such groups for a drawer that does not know the item.

use crate::{
    DisplayItem, DisplayList, FillRule, FormatVersion, ImageDescriptor, ImageIndex, ImageRendering, Rect, Size,
    ValidationError,
};

/// Lines sampled in each row of pixels. Along a line the covered part of a pixel is exact.
const LINES: usize = 16;

/// How much of each pixel of a `width` x `height` picture the polygon covers, row after row,
/// 255 for all of it. `points` are in pixels from the picture's top left; the last point is
/// joined to the first. The work is bounded by the rows times the points (sorted per line),
/// plus the pixels, wherever the points are.
pub fn polygon_coverage(points: &[[f64; 2]], rule: FillRule, width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = vec![0; w * h];
    if w == 0 || points.iter().flatten().any(|v| !v.is_finite()) {
        return out;
    }
    struct Edge {
        top: f64,
        bottom: f64,
        /// Where it crosses y = 0, and how far x goes for each y.
        x: f64,
        slope: f64,
        turn: i32,
    }
    let mut edges: Vec<Edge> = Vec::with_capacity(points.len());
    for (i, &[x0, y0]) in points.iter().enumerate() {
        let [x1, y1] = points[(i + 1) % points.len()];
        if y0 == y1 {
            continue;
        }
        let slope = (x1 - x0) / (y1 - y0);
        edges.push(Edge {
            top: y0.min(y1),
            bottom: y0.max(y1),
            x: x0 - y0 * slope,
            slope,
            turn: if y1 > y0 { 1 } else { -1 },
        });
    }
    edges.sort_unstable_by(|a, b| a.top.total_cmp(&b.top));
    let mut next = 0;
    let mut active: Vec<&Edge> = Vec::new();
    let mut crossings: Vec<(f64, i32)> = Vec::new();
    // the covered share of a row's pixels: `whole` changes at the pixels where a run of
    // wholly covered ones starts and ends, `part` holds the pixels at its ends
    let mut whole = vec![0.0f64; w + 1];
    let mut part = vec![0.0f64; w];
    for (row, pixels) in out.chunks_exact_mut(w).enumerate() {
        let mut any = false;
        for line in 0..LINES {
            let y = row as f64 + (line as f64 + 0.5) / LINES as f64;
            while next < edges.len() && edges[next].top <= y {
                active.push(&edges[next]);
                next += 1;
            }
            active.retain(|e| e.bottom > y);
            if active.is_empty() {
                continue;
            }
            crossings.clear();
            crossings.extend(active.iter().map(|e| (e.x + e.slope * y, e.turn)));
            crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            let mut start = 0.;
            for &(x, turn) in &crossings {
                let inside = |winding: i32| match rule {
                    FillRule::NonZero => winding != 0,
                    FillRule::EvenOdd => winding % 2 != 0,
                };
                let was = inside(winding);
                winding += turn;
                if !was {
                    start = x;
                } else if !inside(winding) {
                    let (a, b) = (start.clamp(0., w as f64), x.clamp(0., w as f64));
                    if b <= a {
                        continue;
                    }
                    any = true;
                    let (first, last) = (a as usize, b as usize);
                    if first == last {
                        part[first] += b - a;
                    } else {
                        part[first] += (first + 1) as f64 - a;
                        whole[first + 1] += 1.;
                        whole[last] -= 1.;
                        if last < w {
                            part[last] += b - last as f64;
                        }
                    }
                }
            }
        }
        if any {
            let mut run = 0.;
            for ((pixel, whole), part) in pixels.iter_mut().zip(&mut whole).zip(&mut part) {
                run += std::mem::take(whole);
                *pixel = ((run + std::mem::take(part)) * 255. / LINES as f64).round().min(255.) as u8;
            }
            whole[w] = 0.;
        }
    }
    out
}

/// A picture that [`DisplayList::draw_polygon_groups`] is given and gives: RGBA8 rows from the
/// upper left, straight alpha.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

type Matrix = [f64; 6];

const IDENTITY: Matrix = [1., 0., 0., 1., 0., 0.];

/// `inner`, then `outer`.
fn concat(outer: Matrix, inner: Matrix) -> Matrix {
    let [a, b, c, d, e, f] = outer;
    let [g, h, i, j, k, l] = inner;
    [
        a * g + c * h,
        b * g + d * h,
        a * i + c * j,
        b * i + d * j,
        a * k + c * l + e,
        b * k + d * l + f,
    ]
}

fn inverse([a, b, c, d, e, f]: Matrix) -> Option<Matrix> {
    let det = a * d - b * c;
    let back = [
        d / det,
        -b / det,
        -c / det,
        a / det,
        (c * f - d * e) / det,
        (b * e - a * f) / det,
    ];
    (det != 0. && back.iter().all(|v| v.is_finite())).then_some(back)
}

/// A group being taken out of the list, with what the list around it needs again after it.
struct Group {
    around: Vec<DisplayItem>,
    transform: Matrix,
    points: Vec<[f64; 2]>,
    rule: FillRule,
    /// Its place in the drawing, in device pixels.
    at: [u32; 4],
    /// The pictures there were before it.
    pictures: usize,
}

impl DisplayList {
    /// Draws the groups cut by a polygon to pictures, for a drawer that does not know
    /// [`DisplayItem::PushPolygonClip`], or cannot cut a layer: `draw` draws a list without
    /// polygons to a picture of its `size` at `scale`, on nothing (transparent), and this cuts
    /// the picture by [`polygon_coverage`] and puts it into the list as an image where the
    /// group was. Groups inside groups are drawn first. Scroll offsets are frozen. An error of
    /// `draw` ends it, and the list is then not to be used.
    ///
    /// An image index at or past the length the image table had before counts into the
    /// pictures: those given to `draw`, and for the list itself those returned.
    /// Also batches dense rectangle rows, using a conservative texture size.
    pub fn draw_polygon_groups<E: From<ValidationError>>(
        &mut self,
        scale: f32,
        draw: impl FnMut(&DisplayList, &[Picture]) -> Result<Picture, E>,
    ) -> Result<Vec<Picture>, E> {
        self.prepare_for_draw(scale, 2048, draw)
    }

    /// Finish a frame for a drawer with the given maximum texture side.
    /// Call on a fresh copy at the final scale, even on pages without polygons.
    /// As in [Self::draw_polygon_groups], appended images index the returned
    /// pictures in order. Drop them with the frame. No pixels enter a cache
    /// or the serialized display list.
    pub fn prepare_for_draw<E: From<ValidationError>>(
        &mut self,
        scale: f32,
        max_side: u32,
        draw: impl FnMut(&DisplayList, &[Picture]) -> Result<Picture, E>,
    ) -> Result<Vec<Picture>, E> {
        let mut pictures = self.flatten_polygons(scale, draw)?;
        crate::mesh::pack(self, &mut pictures, max_side, scale);
        Ok(pictures)
    }

    fn flatten_polygons<E: From<ValidationError>>(
        &mut self,
        scale: f32,
        mut draw: impl FnMut(&DisplayList, &[Picture]) -> Result<Picture, E>,
    ) -> Result<Vec<Picture>, E> {
        if !self
            .items
            .iter()
            .any(|i| matches!(i, DisplayItem::PushPolygonClip { .. }))
        {
            return Ok(Vec::new());
        }
        self.freeze_scroll_offsets()?;
        let scale = f64::from(scale);
        let limit = [self.size.width, self.size.height].map(|v| (f64::from(v) * scale).ceil().max(1.));
        let base = self.images.len();
        let mut part = DisplayList {
            version: FormatVersion::CURRENT,
            fonts: std::mem::take(&mut self.fonts),
            images: std::mem::take(&mut self.images),
            ..DisplayList::new(self.viewport)
        };
        let mut pictures = Vec::new();
        let mut transforms = vec![IDENTITY];
        let mut groups: Vec<Group> = Vec::new();
        // groups open inside one that cannot be seen: nothing of it is kept
        let mut hidden = 0usize;
        let mut out = Vec::new();
        for item in std::mem::take(&mut self.items) {
            let transform = transforms[transforms.len() - 1];
            match item {
                DisplayItem::PushPolygonClip { .. } if hidden > 0 => hidden += 1,
                DisplayItem::PushPolygonClip { points, rule, .. } => {
                    let [a, b, c, d, e, f] = transform.map(|v| v * scale);
                    let points: Vec<_> = points
                        .iter()
                        .map(|p| (f64::from(p.x), f64::from(p.y)))
                        .map(|(x, y)| [a * x + c * y + e, b * x + d * y + f])
                        .collect();
                    let edge = |axis: usize, pick: fn(f64, f64) -> f64, none: f64| {
                        points.iter().map(|p| p[axis]).fold(none, pick)
                    };
                    let low = [0, 1].map(|i| edge(i, f64::min, f64::INFINITY).floor().clamp(0., limit[i]));
                    let high = [0, 1].map(|i| edge(i, f64::max, f64::NEG_INFINITY).ceil().clamp(0., limit[i]));
                    if high[0] <= low[0] || high[1] <= low[1] || inverse(transform).is_none() {
                        hidden = 1;
                        continue;
                    }
                    groups.push(Group {
                        around: std::mem::take(&mut out),
                        transform,
                        points: points.iter().map(|p| [p[0] - low[0], p[1] - low[1]]).collect(),
                        rule,
                        at: [low[0], low[1], high[0] - low[0], high[1] - low[1]].map(|v| v as u32),
                        pictures: pictures.len(),
                    });
                }
                DisplayItem::PopPolygonClip if hidden > 0 => hidden -= 1,
                DisplayItem::PopPolygonClip => {
                    // the list was found valid: each pop has its push
                    let Some(mut group) = groups.pop() else { continue };
                    let items = std::mem::replace(&mut out, std::mem::take(&mut group.around));
                    if items.is_empty() {
                        continue;
                    }
                    let [x, y, w, h] = group.at.map(|v| f64::from(v) / scale);
                    let place = concat([1., 0., 0., 1., -x, -y], group.transform);
                    part.size = Size {
                        width: w as f32,
                        height: h as f32,
                    };
                    part.viewport = part.size;
                    part.items = placed(place, items);
                    let mut picture = draw(&part, &pictures)?;
                    cut(&mut picture, &group);
                    // those of the groups inside are in this picture now
                    pictures.truncate(group.pictures);
                    part.images.truncate(base + pictures.len());
                    let image = ImageIndex(part.images.len() as u32);
                    part.images.push(ImageDescriptor {
                        url: String::new(),
                        media_type: None,
                        width: picture.width,
                        height: picture.height,
                        fingerprint: None,
                    });
                    pictures.push(picture);
                    let image = DisplayItem::Image {
                        image,
                        rect: Rect::new(x as f32, y as f32, w as f32, h as f32),
                        rendering: ImageRendering::Pixelated,
                    };
                    let back = inverse(group.transform).unwrap_or(IDENTITY);
                    out.extend(placed(back, vec![image]));
                }
                item => {
                    match item {
                        DisplayItem::PushTransform { matrix } => {
                            transforms.push(concat(transform, matrix.map(f64::from)))
                        }
                        DisplayItem::PopTransform => {
                            transforms.pop();
                        }
                        _ => {}
                    }
                    if hidden == 0 {
                        out.push(item);
                    }
                }
            }
        }
        self.items = out;
        self.fonts = part.fonts;
        self.images = part.images;
        Ok(pictures)
    }
}

/// `items` in a transform, unless it changes nothing.
fn placed(matrix: Matrix, mut items: Vec<DisplayItem>) -> Vec<DisplayItem> {
    let matrix = matrix.map(|v| v as f32);
    if matrix != IDENTITY.map(|v| v as f32) {
        items.insert(0, DisplayItem::PushTransform { matrix });
        items.push(DisplayItem::PopTransform);
    }
    items
}

/// Cuts a group's picture to its place and by its polygon.
fn cut(picture: &mut Picture, group: &Group) {
    let [_, _, w, h] = group.at;
    let coverage = polygon_coverage(&group.points, group.rule, w, h);
    let mut pixels = Vec::with_capacity(coverage.len() * 4);
    for (y, row) in coverage.chunks_exact(w as usize).enumerate() {
        for (x, &covered) in row.iter().enumerate() {
            let i = (y * picture.width as usize + x) * 4;
            let pixel = picture
                .pixels
                .get(i..i + 4)
                .filter(|_| x < picture.width as usize)
                .map_or([0; 4], |p| [p[0], p[1], p[2], p[3]]);
            let [r, g, b, a] = pixel;
            pixels.extend([r, g, b, ((u32::from(a) * u32::from(covered) + 127) / 255) as u8]);
        }
    }
    *picture = Picture {
        width: w,
        height: h,
        pixels,
    };
}
