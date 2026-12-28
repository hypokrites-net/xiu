//! Xiu's icon: the character 修 in white on a dark ground, its last stroke blue and glowing like a cursor. The strokes
//! are curves of our own, each with a width along it, so no font is read. Whole numbers only, so every system draws
//! the same pixels.
//!
//! The window draws its own icon with this file, and the build scripts of the programs put the icon into them. They
//! take the file by its path, so it needs nothing of this crate.

use std::fmt::Write as _;

/// What Windows asks for at the scales of its screens.
pub const WINDOWS: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];
/// The pictures for Linux, each with a folder in the icon theme `hicolor`. For other sizes there is the SVG.
pub const LINUX: [u32; 9] = [16, 22, 24, 32, 36, 48, 64, 128, 256];

/// The drawing's own units per side.
const SIDE: i64 = 256;
/// Parts of a unit.
const ONE: i64 = 1 << 12;
/// The heights at which a row of pixels is looked at.
const HEIGHTS: i64 = 16;
/// The steps of a curve.
const STEPS: i64 = 28;

type Point = (i64, i64);
type Colour = [u8; 3];
/// From and to in a row, in parts of a unit.
type Span = (i64, i64);
/// The control points of a curve and the widths along it.
type Curve = (&'static [Point], &'static [i64]);
type Stroke = &'static [Curve];

/// In the order in which they are written.
static STROKES: [Stroke; 9] = [
    // the person: a sweep to the left and an upright
    &[(&[(86, 34), (74, 84), (30, 128)], &[20, 19, 5])],
    &[(&[(63, 92), (63, 160), (63, 224)], &[16, 16, 18])],
    // the short upright
    &[(&[(98, 88), (98, 130), (98, 186)], &[14, 14, 15])],
    // a sweep, across and back, and the press to the right
    &[(&[(152, 30), (144, 66), (110, 98)], &[19, 17, 5])],
    &[
        (&[(140, 62), (172, 62), (208, 58)], &[13, 13, 15]),
        (&[(205, 54), (186, 112), (112, 142)], &[17, 17, 5]),
    ],
    &[(&[(142, 76), (168, 112), (228, 136)], &[7, 15, 21])],
    // three sweeps
    &[(&[(182, 122), (160, 142), (124, 154)], &[17, 14, 4])],
    &[(&[(200, 146), (168, 176), (122, 190)], &[18, 15, 4])],
    &[(&[(222, 168), (180, 214), (114, 230)], &[21, 18, 4])],
];

/// For the smallest sizes: larger and heavier, and with two sweeps in place of three.
static FEW_STROKES: [Stroke; 8] = [
    &[(&[(84, 18), (72, 66), (18, 112)], &[27, 25, 12])],
    &[(&[(58, 84), (58, 160), (58, 240)], &[26, 26, 26])],
    &[(&[(96, 92), (96, 130), (96, 192)], &[18, 18, 18])],
    &[(&[(164, 18), (152, 58), (116, 94)], &[25, 22, 10])],
    &[
        (&[(150, 50), (190, 50), (230, 50)], &[20, 20, 20]),
        (&[(220, 48), (194, 120), (118, 156)], &[24, 24, 12]),
    ],
    &[(&[(148, 74), (176, 116), (240, 148)], &[10, 24, 28])],
    &[(&[(204, 148), (170, 182), (118, 200)], &[24, 22, 12])],
    &[(&[(236, 180), (188, 232), (108, 242)], &[31, 30, 14])],
];

#[derive(Clone, Copy)]
enum Paint {
    Flat(Colour),
    /// From the top of the ground to its bottom.
    Down(Colour, Colour),
}

#[derive(Clone, Copy)]
struct Writing {
    strokes: &'static [Stroke],
    /// The widths of the strokes and the size of the character, in percent.
    wide: i64,
    scale: i64,
    /// Whether upright and level strokes keep to whole pixels.
    whole: bool,
}

enum Shape {
    Written(Writing),
    /// The same, blurred: three times each unit becomes the mean of itself and so many on each side.
    Glow(Writing, [i64; 3]),
    /// A line of this width along the edge of the ground.
    Edge(i64),
}

struct Layer {
    shape: Shape,
    paint: Paint,
    /// How much it covers what is behind it, in percent.
    strength: i64,
}

/// What the icon is made of at one size.
struct Style {
    /// The room around the ground.
    margin: i64,
    ground: Paint,
    /// From the back to the front.
    layers: Vec<Layer>,
}

const STYLE: fn(u32) -> Style = cursor;

fn cursor(size: u32) -> Style {
    let few = size <= 24;
    // up to 48 pixels there is no room for the glow and the edge
    let small = size <= 48;
    let (strokes, wide, scale): (&[Stroke], _, _) = match size {
        ..=20 => (&FEW_STROKES, 100, 100),
        21..=24 => (&FEW_STROKES, 100, 94),
        25..=48 => (&STROKES, 145, 84),
        _ => (&STROKES, 115, 76),
    };
    let writing = |strokes, wide| Writing {
        strokes,
        wide,
        scale,
        whole: few,
    };
    let layer = |shape, colour, strength| Layer {
        shape,
        paint: Paint::Flat(colour),
        strength,
    };
    let (first, last) = strokes.split_at(strokes.len() - 1);
    let mut layers = Vec::new();
    if !small {
        let glow = Shape::Glow(writing(last, 130), [6, 6, 7]);
        layers.push(layer(glow, [79, 180, 255], 90));
    }
    layers.extend([
        layer(Shape::Written(writing(first, wide)), [244, 245, 248], 100),
        layer(Shape::Written(writing(last, wide)), [89, 184, 255], 100),
    ]);
    if !small {
        layers.push(layer(Shape::Edge(3), [255, 255, 255], 14));
    }
    Style {
        margin: if few { 0 } else { 8 },
        ground: Paint::Down([35, 38, 47], [8, 9, 12]),
        layers,
    }
}

/// `a / b` to the nearest whole number.
fn near(a: i64, b: i64) -> i64 {
    (a + b / 2).div_euclid(b)
}

impl Writing {
    /// The outlines of the strokes, in parts of a unit. All go round the same way.
    fn outlines(&self, size: u32) -> Vec<Vec<Point>> {
        let curves = self.strokes.iter().flat_map(|stroke| stroke.iter());
        curves.map(|curve| self.outline(curve, size)).collect()
    }

    fn outline(&self, (points, widths): &Curve, size: u32) -> Vec<Point> {
        let on_curve = |step: i64| {
            let mean = |a, b| near((STEPS - step) * a + step * b, STEPS);
            let mut p: Vec<Point> = points.iter().map(|p| (p.0 * ONE, p.1 * ONE)).collect();
            while p.len() > 1 {
                let between = p
                    .windows(2)
                    .map(|p| (mean(p[0].0, p[1].0), mean(p[0].1, p[1].1)));
                p = between.collect();
            }
            p[0]
        };
        let line: Vec<Point> = (0..=STEPS).map(on_curve).collect();
        // the character's middle to the middle of the icon
        let placed = |(x, y): Point| {
            let place = |v, middle| SIDE / 2 * ONE + near((v - middle * ONE) * self.scale, 100);
            (place(x, 128), place(y, 130))
        };
        let (mut out, mut back) = (Vec::new(), Vec::new());
        for (i, &(x, y)) in line.iter().enumerate() {
            let (a, b) = (line[i.saturating_sub(1)], line[(i + 1).min(line.len() - 1)]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let long = (dx * dx + dy * dy).isqrt().max(1);
            // the width goes gently from one value to the next
            let along = i as i64 * (widths.len() as i64 - 1);
            let part = (along / STEPS).min(widths.len() as i64 - 2);
            let far = along - part * STEPS;
            let (far, all) = (far * far * (3 * STEPS - 2 * far), STEPS.pow(3));
            let (from, to) = (widths[part as usize], widths[part as usize + 1]);
            let half = near((from * (all - far) + to * far) * self.wide * ONE, all * 200);
            let (dx, dy) = (near(dx * half, long), near(dy * half, long));
            out.push(placed((x - dy, y + dx)));
            back.push(placed((x + dy, y - dx)));
        }
        out.extend(back.into_iter().rev());
        if self.whole && points.iter().all(|p| p.0 == points[0].0) {
            to_pixels(out.iter_mut().map(|p| &mut p.0), size);
        }
        if self.whole && points.iter().all(|p| p.1 == points[0].1) {
            to_pixels(out.iter_mut().map(|p| &mut p.1), size);
        }
        out
    }
}

/// Moves the two sides of a straight stroke to where pixels end, at least one pixel apart.
fn to_pixels<'a>(places: impl Iterator<Item = &'a mut i64>, size: u32) {
    let places: Vec<&mut i64> = places.collect();
    let (n, all) = (i64::from(size), SIDE * ONE);
    let low = places.iter().map(|p| **p).min().unwrap_or(0);
    let high = places.iter().map(|p| **p).max().unwrap_or(0);
    let wide = near((high - low) * n, all).max(1);
    let from = near((low + high) * n - wide * all, 2 * all);
    for place in places {
        let far = 2 * *place > low + high;
        *place = near((from + if far { wide } else { 0 }) * all, n);
    }
}

/// The heights that are looked at, from the top down.
fn heights(size: u32) -> Vec<i64> {
    let all = i64::from(size) * HEIGHTS;
    let height = |i| (2 * i + 1) * SIDE * ONE / (2 * all);
    (0..all).map(height).collect()
}

/// What outlines cover at each height. They may lie over each other.
fn inside(outlines: &[Vec<Point>], heights: &[i64]) -> Vec<Vec<Span>> {
    let mut crossings = vec![Vec::new(); heights.len()];
    for line in outlines {
        for (a, b) in line.iter().zip(line.iter().cycle().skip(1)) {
            let (high, low) = (a.1.min(b.1), a.1.max(b.1));
            let first = heights.partition_point(|y| *y < high);
            let end = heights.partition_point(|y| *y < low);
            for (y, crossed) in heights[first..end].iter().zip(&mut crossings[first..end]) {
                let x = a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1);
                crossed.push((x, if a.1 < b.1 { 1 } else { -1 }));
            }
        }
    }
    let spans = |mut crossed: Vec<(i64, i64)>| {
        crossed.sort_unstable();
        let (mut depth, mut from, mut out) = (0, 0, Vec::new());
        for (x, way) in crossed {
            if depth == 0 {
                from = x;
            }
            depth += way;
            if depth == 0 {
                out.push((from, x));
            }
        }
        out
    };
    crossings.into_iter().map(spans).collect()
}

/// The radius of the ground's corners.
fn corner(margin: i64) -> i64 {
    62 - margin
}

/// What a ground with this margin covers at each height.
fn ground(margin: i64, heights: &[i64]) -> Vec<Vec<Span>> {
    let (edge, radius) = (margin * ONE, corner(margin) * ONE);
    let far = SIDE * ONE - edge;
    let span = |y: &i64| {
        if !(edge..far).contains(y) {
            return Vec::new();
        }
        let rise = (edge + radius - y).max(y - (far - radius)).max(0);
        let cut = radius - (radius * radius - rise * rise).isqrt();
        vec![(edge + cut, far - cut)]
    };
    heights.iter().map(span).collect()
}

/// How much of each pixel is covered, from 0 to 255.
fn mask(size: u32, spans: &[Vec<Span>]) -> Vec<u8> {
    let n = i64::from(size);
    let mut out = Vec::with_capacity((n * n) as usize);
    for row in spans.chunks(HEIGHTS as usize) {
        let mut covered = vec![0; size as usize];
        for (from, to) in row.iter().flatten() {
            // in 256ths of a pixel
            let (from, to) = (near(from * n, ONE).max(0), near(to * n, ONE).min(n * 256));
            for x in from / 256..(to + 255) / 256 {
                covered[x as usize] += (to.min(x * 256 + 256) - from.max(x * 256)).max(0);
            }
        }
        out.extend(covered.iter().map(|c| near(c * 255, 256 * HEIGHTS) as u8));
    }
    out
}

/// The mean of each value and its neighbours in its row, with rows and columns changed over.
fn blur(from: &[u8], reach: i64) -> Vec<u8> {
    let side = SIDE as usize;
    let mut out = vec![0; from.len()];
    for (y, row) in from.chunks(side).enumerate() {
        let at = |x: i64| {
            let value = usize::try_from(x).ok().and_then(|x| row.get(x));
            value.map_or(0, |v| i64::from(*v))
        };
        let mut sum: i64 = (0..reach).map(at).sum();
        for x in 0..SIDE {
            sum += at(x + reach);
            out[x as usize * side + y] = near(sum, 2 * reach + 1) as u8;
            sum -= at(x - reach);
        }
    }
    out
}

/// Blurred at one pixel per unit, so that every size gets the same glow, and then read at this size.
fn glow(writing: &Writing, reaches: [i64; 3], size: u32) -> Vec<u8> {
    let units = SIDE as u32;
    let mut whole = mask(units, &inside(&writing.outlines(units), &heights(units)));
    for reach in reaches {
        whole = blur(&blur(&whole, reach), reach);
    }
    let n = i64::from(size);
    // the unit at the middle of each pixel, and how far the next one is in, in 256ths
    let places: Vec<(usize, i64)> = (0..n)
        .map(|x| ((2 * x + 1) * SIDE * 128 / n - 128).clamp(0, (SIDE - 1) * 256))
        .map(|x| ((x / 256) as usize, x % 256))
        .collect();
    let at = |x: usize, y: usize| {
        let last = SIDE as usize - 1;
        i64::from(whole[y.min(last) * SIDE as usize + x.min(last)])
    };
    let mut out = Vec::with_capacity((n * n) as usize);
    for &(y, down) in &places {
        for &(x, right) in &places {
            let row = |y| at(x, y) * (256 - right) + at(x + 1, y) * right;
            let mean = near(row(y) * (256 - down) + row(y + 1) * down, 256 * 256);
            out.push(mean as u8);
        }
    }
    out
}

impl Paint {
    /// The colour of each row of pixels.
    fn rows(self, size: u32, margin: i64) -> Vec<Colour> {
        let n = i64::from(size);
        let all = 2 * n * (SIDE - 2 * margin);
        let row = |y: i64| match self {
            Paint::Flat(colour) => colour,
            Paint::Down(top, bottom) => {
                let far = ((2 * y + 1) * SIDE - 2 * n * margin).clamp(0, all);
                let mean = |(a, b)| i64::from(a) * (all - far) + i64::from(b) * far;
                std::array::from_fn(|i| near(mean((top[i], bottom[i])), all) as u8)
            }
        };
        (0..n).map(row).collect()
    }
}

/// RGBA, straight alpha.
pub fn pixels(size: u32) -> Vec<u8> {
    let style = STYLE(size);
    let heights = heights(size);
    let whole = mask(size, &ground(style.margin, &heights));
    let row = |i: usize| i / size as usize;
    let colours = style.ground.rows(size, style.margin);
    let mut out = Vec::with_capacity(whole.len() * 4);
    for (i, covered) in whole.iter().enumerate() {
        out.extend(colours[row(i)]);
        out.push(*covered);
    }
    for layer in &style.layers {
        let covered = match &layer.shape {
            Shape::Written(writing) => mask(size, &inside(&writing.outlines(size), &heights)),
            Shape::Glow(writing, reaches) => glow(writing, *reaches, size),
            Shape::Edge(width) => {
                // the share of the ground that a smaller one does not cover
                let inner = mask(size, &ground(style.margin + width, &heights));
                let share = |(all, inner): (&u8, &u8)| {
                    let (all, inner) = (i64::from(*all), i64::from(*inner));
                    near((all - inner) * 255, all.max(1)) as u8
                };
                whole.iter().zip(&inner).map(share).collect()
            }
        };
        let colours = layer.paint.rows(size, style.margin);
        for (i, (pixel, covered)) in out.chunks_mut(4).zip(covered).enumerate() {
            let much = i64::from(covered) * layer.strength;
            for (under, over) in pixel.iter_mut().zip(colours[row(i)]) {
                let both = i64::from(*under) * (25500 - much) + i64::from(over) * much;
                *under = near(both, 25500) as u8;
            }
        }
    }
    out
}

pub fn png(size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a valid size, in memory");
    writer
        .write_image_data(&pixels(size))
        .expect("the size's pixels, in memory");
    writer.finish().expect("in memory");
    out
}

/// A number of `parts` parts of a unit, with two places behind the point.
pub(crate) fn decimal(value: i64, parts: i64) -> String {
    let sign = if value < 0 { "-" } else { "" };
    let value = near(value.abs() * 100, parts);
    format!("{sign}{}.{:02}", value / 100, value % 100)
}

/// The drawing of the largest size, for any size above.
pub fn svg() -> String {
    let style = STYLE(SIDE as u32);
    let mut defs = String::new();
    let mut fill = |paint| match paint {
        Paint::Flat([r, g, b]) => format!("#{r:02x}{g:02x}{b:02x}"),
        Paint::Down(top, bottom) => {
            let id = format!("p{}", defs.len());
            let _ = write!(
                defs,
                "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" x1=\"0\" y1=\"{}\" x2=\"0\" y2=\"{}\">",
                style.margin,
                SIDE - style.margin
            );
            for (offset, [r, g, b]) in [(0, top), (1, bottom)] {
                let _ = write!(
                    defs,
                    "<stop offset=\"{offset}\" stop-color=\"#{r:02x}{g:02x}{b:02x}\"/>"
                );
            }
            defs += "</linearGradient>\n";
            format!("url(#{id})")
        }
    };
    let square = |margin: i64| {
        // in halves of a unit
        let (side, radius) = (2 * SIDE - 2 * margin, 2 * corner(0) - margin);
        let [margin, side, radius] = [margin, side, radius].map(|v| decimal(v, 2));
        format!(
            "<rect x=\"{margin}\" y=\"{margin}\" width=\"{side}\" height=\"{side}\" rx=\"{radius}\""
        )
    };
    let mut body = format!(
        "{} fill=\"{}\"/>\n",
        square(2 * style.margin),
        fill(style.ground)
    );
    let mut blurs = String::new();
    for layer in &style.layers {
        let (paint, strength) = (fill(layer.paint), decimal(layer.strength, 100));
        let path = |writing: &Writing| {
            let mut out = String::from("<path d=\"");
            for line in writing.outlines(SIDE as u32) {
                for (i, (x, y)) in line.into_iter().enumerate() {
                    let step = if i == 0 { 'M' } else { 'L' };
                    let _ = write!(out, "{step}{} {}", decimal(x, ONE), decimal(y, ONE));
                }
                out.push('Z');
            }
            out + "\""
        };
        let drawn = match &layer.shape {
            Shape::Written(writing) => format!("{} fill=\"{paint}\"", path(writing)),
            Shape::Glow(writing, reaches) => {
                let id = format!("b{}", blurs.len());
                // the mean of 2r + 1 equal values has a variance of (r² + r) / 3
                let variance: i64 = reaches.iter().map(|r| r * r + r).sum();
                let _ = writeln!(
                    blurs,
                    "<filter id=\"{id}\" x=\"-60%\" y=\"-60%\" width=\"220%\" height=\"220%\">\
                     <feGaussianBlur stdDeviation=\"{}\"/></filter>",
                    decimal((variance * 10_000 / 3).isqrt(), 100)
                );
                format!("{} fill=\"{paint}\" filter=\"url(#{id})\"", path(writing))
            }
            Shape::Edge(width) => format!(
                "{} fill=\"none\" stroke=\"{paint}\" stroke-width=\"{width}\"",
                square(2 * style.margin + width)
            ),
        };
        let _ = writeln!(body, "{drawn} opacity=\"{strength}\"/>");
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {SIDE} {SIDE}\">\n\
         <defs>\n{defs}{blurs}</defs>\n{body}</svg>\n"
    )
}

/// The images for Windows: bitmaps, which every part of it reads, and the two large ones as PNG.
fn images() -> [(u32, Vec<u8>); 9] {
    WINDOWS.map(|n| (n, if n < 128 { bitmap(n) } else { png(n) }))
}

/// The list before the images of an icon. `place` says where an image is, from its number and its length.
fn list(images: &[(u32, Vec<u8>)], mut place: impl FnMut(usize, usize) -> Vec<u8>) -> Vec<u8> {
    let mut out = vec![0, 0, 1, 0, images.len() as u8, 0];
    for (i, (size, image)) in images.iter().enumerate() {
        // 256 is written 0; no palette, one plane, 32 bits
        let side = *size as u8;
        out.extend([side, side, 0, 0, 1, 0, 32, 0]);
        out.extend((image.len() as u32).to_le_bytes());
        out.extend(place(i, image.len()));
    }
    out
}

/// The icon file of Windows.
pub fn ico() -> Vec<u8> {
    let images = images();
    let mut next = 6 + 16 * images.len();
    let mut out = list(&images, |_, length| {
        next += length;
        ((next - length) as u32).to_le_bytes().into()
    });
    out.extend(images.into_iter().flat_map(|(_, image)| image));
    out
}

/// Adds one resource to a compiled resource file.
pub fn put(out: &mut Vec<u8>, kind: u16, number: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    // the length of this header
    out.extend(32u32.to_le_bytes());
    for value in [0xffff, kind, 0xffff, number] {
        out.extend(value.to_le_bytes());
    }
    // no version, no flags, for every language
    out.extend([0; 16]);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// The same as a compiled resource file, which Microsoft's linker puts into a program. Windows shows the icon with
/// the lowest number for a program, and this is number 1.
pub fn resource() -> Vec<u8> {
    const ICON: u16 = 3;
    const ICONS: u16 = 14;
    let images = images();
    let mut out = Vec::new();
    // an empty one says that numbers have 32 bits here
    put(&mut out, 0, 0, &[]);
    for (number, (_, image)) in (1..).zip(&images) {
        put(&mut out, ICON, number, image);
    }
    let icons = list(&images, |i, _| (i as u16 + 1).to_le_bytes().into());
    put(&mut out, ICONS, 1, &icons);
    out
}

/// A bitmap in an icon: twice as high as it is, the colours from the bottom up, then an empty mask.
fn bitmap(size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for value in [
        40,
        size,
        size * 2,
        1 | 32 << 16,
        0,
        size * size * 4,
        0,
        0,
        0,
        0,
    ] {
        out.extend(value.to_le_bytes());
    }
    let pixels = pixels(size);
    for row in pixels.chunks((size * 4) as usize).rev() {
        out.extend(row.chunks(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    out.resize(out.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
    out
}
