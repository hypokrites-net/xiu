//! The four symbols in the upper-left corner ([`xiu_core::controls::Symbol`]): a circle, a triangle, a square and an X,
//! all of the same size; the last three are the window's own controls. Each is drawn as macOS draws a window's red
//! close button: a filled shape with a slightly darker rim, coloured while it is on, with no glyph and no animation;
//! how each looks under the pointer and maximised is below.
//!
//! - The circle ([`xiu_core::overlay`]): macOS's red, while the shell's text is shown.
//! - The triangle, minimise: macOS's green. Equilateral, pointing up, as wide as the box and
//!   centred in it.
//! - The square, maximise or restore: blue.
//! - The X, close: yellow (macOS's minimise yellow), two thick strokes from corner to corner of the
//!   box.
//!
//! Whether each is on is [`xiu_core::controls::Chrome::lit`]. How it looks beyond that is
//! [`xiu_core::controls::Look`]:
//!
//! - The one under the mouse where a press acts is drawn brighter ([`HOVER_LIFT`] of the way to
//!   white), the circle never.
//! - While the window is maximised the square is a restore mark ([`restore_squares`]): a front
//!   square filled as the square is, and behind it, up and to the right, the outline of another.
//!
//! Each fits a 12 px box ([`xiu_core::overlay::DIAMETER_PX`]). Triangles in the backdrop's own
//! vertex format (clip-space place, then RGBA), in its pass, after the moving lines. The edges are
//! anti-aliased by the geometry: a band one pixel wide whose alpha falls to 0 across it, so no
//! multisampling is needed. Every shape is made of convex pieces (the circle a polygon of
//! [`segments`] sides, the X two strokes), each drawn as rings offset from its edge: the radial
//! [`profile`] the circle always had, measured from each edge inwards.

use xiu_core::controls::{self, Chrome, Look, Symbol};
use xiu_core::overlay::{self, Circle};

use crate::contrast::linear;

/// The circle's fill while the shell's text is shown: macOS's close button, #FF5F57.
pub const ON_FILL: (u8, u8, u8) = (0xFF, 0x5F, 0x57);
/// Its rim, #E0443E.
pub const ON_RIM: (u8, u8, u8) = (0xE0, 0x44, 0x3E);
/// Every symbol's fill while it is off: the same shape in grey, as macOS draws an inactive
/// window's buttons, #D0D0D0.
pub const OFF_FILL: (u8, u8, u8) = (0xD0, 0xD0, 0xD0);
/// Its rim, #B8B8B8.
pub const OFF_RIM: (u8, u8, u8) = (0xB8, 0xB8, 0xB8);
/// The triangle's fill: macOS's green (zoom) button, #28C840.
pub const GREEN_FILL: (u8, u8, u8) = (0x28, 0xC8, 0x40);
/// Its rim, #1AAB29.
pub const GREEN_RIM: (u8, u8, u8) = (0x1A, 0xAB, 0x29);
/// The square's fill: a blue as bright as the red and the green, #3D8BFF.
pub const BLUE_FILL: (u8, u8, u8) = (0x3D, 0x8B, 0xFF);
/// Its rim, #2A6FDB.
pub const BLUE_RIM: (u8, u8, u8) = (0x2A, 0x6F, 0xDB);
/// The X's fill: macOS's yellow (minimise) button, #FEBC2E.
pub const YELLOW_FILL: (u8, u8, u8) = (0xFE, 0xBC, 0x2E);
/// Its rim, #DEA123.
pub const YELLOW_RIM: (u8, u8, u8) = (0xDE, 0xA1, 0x23);
/// How far towards white a symbol under the mouse is drawn: its fill and its rim each this share of
/// the way from their colour to white.
pub const HOVER_LIFT: f64 = 0.35;
/// The width of a hollow shape's line at scale 1 (the restore mark's back square), in logical
/// pixels (never under one physical).
pub const OUTLINE_PX: f64 = 1.5;
/// The restore mark's two squares' side at scale 1.
pub const RESTORE_SIDE_PX: f64 = 7.0;
/// How far the restore mark's back square sits up and to the right of its front one at scale 1:
/// the two together 11 px across and down, centred in the box.
pub const RESTORE_OFFSET_PX: f64 = 4.0;

/// The rim's width at scale 1, in pixels (logical pixels).
pub const RIM_PX: f64 = 1.0;

/// The triangle's side at scale 1: the box's width (its height is then 10.4 px, centred in the
/// box's 12).
pub const TRIANGLE_SIDE_PX: f64 = 12.0;
/// The square's side at scale 1: a little under the box, so it looks about the circle's size.
pub const SQUARE_SIDE_PX: f64 = 10.0;
/// The width of each of the X's two strokes at scale 1; their ends reach the box's sides.
pub const CROSS_STROKE_PX: f64 = 4.0;

/// The colours, fill then rim, for the overlay `shown` or not (the circle's).
pub fn colours(shown: bool) -> ((u8, u8, u8), (u8, u8, u8)) {
    symbol_colours(Symbol::Circle, if shown { Look::On } else { Look::Off })
}

/// `c` [`HOVER_LIFT`] of the way to white.
pub fn brighten((r, g, b): (u8, u8, u8)) -> (u8, u8, u8) {
    let lift = |c: u8| (f64::from(c) + (255.0 - f64::from(c)) * HOVER_LIFT).round() as u8;
    (lift(r), lift(g), lift(b))
}

/// The colours, fill then rim, of `symbol` drawn as `look`: red, green, blue or yellow while on,
/// the same brighter under the mouse, and the circle's grey while off.
pub fn symbol_colours(symbol: Symbol, look: Look) -> ((u8, u8, u8), (u8, u8, u8)) {
    if symbol == Symbol::Menu && look == Look::Hover {
        return ((126, 200, 255), (126, 200, 255));
    }
    let on = match symbol {
        Symbol::Circle => (ON_FILL, ON_RIM),
        Symbol::Triangle => (GREEN_FILL, GREEN_RIM),
        Symbol::Square => (BLUE_FILL, BLUE_RIM),
        Symbol::Cross => (YELLOW_FILL, YELLOW_RIM),
        Symbol::Menu => ((255, 255, 255), (255, 255, 255)),
    };
    match look {
        Look::On => on,
        Look::Hover => (brighten(on.0), brighten(on.1)),
        Look::Off => (OFF_FILL, OFF_RIM),
    }
}

/// How many segments the circle is made of: one for each pixel of its rim, at least 48, so even
/// at 12 px across its edge is round to well under a tenth of a pixel and its rim pixels keep
/// their colour (24 segments left them a sixth darker).
pub fn segments(r: f64) -> usize {
    ((std::f64::consts::TAU * r).ceil() as usize).clamp(48, 256)
}

/// Which of the two colours a radius has: the fill, or the rim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Fill,
    Rim,
}

/// A shape's profile from its middle out to its edge `r` away: (distance, tone, alpha) from the
/// middle out, each pair a band with its colour and alpha going linearly from one to the other
/// (the first from the middle itself). The fill out to the rim, a pixel's blend into the rim, the
/// rim, and its outer edge from half a pixel inside the edge (opaque) to half a pixel outside
/// (clear). At `scale` the rim is [`RIM_PX`] logical pixels wide (never under one physical pixel).
pub fn profile(r: f64, scale: f64) -> Vec<(f64, Tone, f64)> {
    let rim = (RIM_PX * scale).max(1.0);
    let edge = (r - 0.5).max(0.0);
    let rim_in = (r - rim).max(0.0);
    let mut out = vec![(0.0, Tone::Fill, 1.0)];
    // a radius not past the one before adds no band (at scale 1 the rim's blend meets the edge)
    let mut push = |radius: f64, tone: Tone, alpha: f64| {
        if radius > out.last().map_or(0.0, |p| p.0) {
            out.push((radius, tone, alpha));
        }
    };
    push(rim_in - 0.5, Tone::Fill, 1.0);
    push(rim_in + 0.5, Tone::Rim, 1.0);
    push(edge, Tone::Rim, 1.0);
    push(r + 0.5, Tone::Rim, 0.0);
    out
}

/// A hollow shape's profile: a line [`OUTLINE_PX`] logical pixels wide (never under one
/// physical pixel) inside its edge `r` away, clear inside it, its inner edge and its outer edge
/// each anti-aliased across a pixel; all of it in the fill's colour.
pub fn outline(r: f64, scale: f64) -> Vec<(f64, Tone, f64)> {
    let line = (OUTLINE_PX * scale).max(1.0);
    let inner = (r - line).max(0.0);
    let mut out = vec![((inner - 0.5).max(0.0), Tone::Fill, 0.0)];
    let mut push = |radius: f64, alpha: f64| {
        if radius > out.last().map_or(0.0, |p| p.0) {
            out.push((radius, Tone::Fill, alpha));
        }
    };
    push(inner + 0.5, 1.0);
    push(r - 0.5, 1.0);
    push(r + 0.5, 0.0);
    out
}

/// A convex piece of a shape, in physical pixels: its corners `d` in from its edge are at
/// `anchor + (r - d) * miter`, each anchor where its corner ends up when the piece is shrunk to
/// nothing (the centre of a circle, a triangle or a square; a point on a stroke's middle line),
/// each miter the way its corner moves as the edge moves out by one (along the corner's bisector:
/// 1 / cos of half the turn there, so every edge moves by exactly one). `r` is the distance from
/// the anchors to the edge.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub anchors: Vec<(f64, f64)>,
    pub miters: Vec<(f64, f64)>,
    pub r: f64,
}

impl Piece {
    /// Corner `i` (counted round) `radius` out from the anchors: the edge at `radius` = `r`.
    pub fn corner(&self, i: usize, radius: f64) -> (f64, f64) {
        let n = self.anchors.len();
        let (a, m) = (self.anchors[i % n], self.miters[i % n]);
        (a.0 + radius * m.0, a.1 + radius * m.1)
    }

    /// A regular polygon of `n` corners about (`x`, `y`) whose edges are `r` from it, its first
    /// corner at the angle `start` (radians, clockwise from the right, y down).
    fn regular(x: f64, y: f64, r: f64, n: usize, start: f64) -> Piece {
        let stretch = 1.0 / (std::f64::consts::PI / n as f64).cos();
        let miters = (0..n)
            .map(|i| {
                let a = start + std::f64::consts::TAU * i as f64 / n as f64;
                (stretch * a.cos(), stretch * a.sin())
            })
            .collect();
        Piece {
            anchors: vec![(x, y); n],
            miters,
            r,
        }
    }
}

/// The convex pieces of `symbol` drawn in `circle`'s box (its centre, and half its 12 px box as
/// `circle.r`): one for the circle, the triangle and the square, two strokes for the X.
pub fn pieces(circle: Circle, symbol: Symbol) -> Vec<Piece> {
    let (x, y) = (circle.x, circle.y);
    // the box's scale: the circle's radius is half the box, 6 logical pixels at scale 1
    let unit = circle.r / (overlay::DIAMETER_PX / 2.0);
    match symbol {
        Symbol::Circle => {
            // as it always was: every corner on the circle, the centre its anchor
            let n = segments(circle.r);
            let miters = (0..n)
                .map(|i| {
                    let a = std::f64::consts::TAU * i as f64 / n as f64;
                    (a.cos(), a.sin())
                })
                .collect();
            vec![Piece {
                anchors: vec![(x, y); n],
                miters,
                r: circle.r,
            }]
        }
        Symbol::Triangle => {
            // equilateral, pointing up: its incentre a third of its height up from its base, and
            // the whole set down by half the difference between the corner's distance and the
            // base's, so its top and its base are as far from the box's centre
            let side = TRIANGLE_SIDE_PX * unit;
            let apothem = side / (2.0 * 3f64.sqrt());
            let up = -std::f64::consts::FRAC_PI_2;
            vec![Piece::regular(x, y + apothem / 2.0, apothem, 3, up)]
        }
        Symbol::Square => {
            let half = SQUARE_SIDE_PX / 2.0 * unit;
            vec![Piece::regular(x, y, half, 4, std::f64::consts::FRAC_PI_4)]
        }
        Symbol::Cross => cross_strokes(circle, CROSS_STROKE_PX),
        Symbol::Menu => Vec::new(), // The wordmark's square pixels are emitted together.
    }
}

/// The X's two strokes, each `width_px` wide at scale 1, in `circle`'s box: each a rectangle along
/// a diagonal whose outer corners reach the box's sides (half its length plus half its width,
/// across a diagonal, is half the box).
pub fn cross_strokes(circle: Circle, width_px: f64) -> Vec<Piece> {
    let (x, y) = (circle.x, circle.y);
    let unit = circle.r / (overlay::DIAMETER_PX / 2.0);
    let half_width = width_px / 2.0 * unit;
    let half_length = circle.r * std::f64::consts::SQRT_2 - half_width;
    let k = std::f64::consts::FRAC_1_SQRT_2;
    [(k, k), (k, -k)]
        .into_iter()
        .map(|(dx, dy)| {
            // along the stroke (dx, dy), across it (-dy, dx); the middle line's ends the
            // anchors, shrunk to nothing at half the width
            let (nx, ny) = (-dy, dx);
            let reach = half_length - half_width;
            let (ax, ay) = (x + reach * dx, y + reach * dy);
            let (bx, by) = (x - reach * dx, y - reach * dy);
            Piece {
                anchors: vec![(ax, ay), (bx, by), (bx, by), (ax, ay)],
                miters: vec![
                    (dx + nx, dy + ny),
                    (-dx + nx, -dy + ny),
                    (-dx - nx, -dy - ny),
                    (dx - nx, dy - ny),
                ],
                r: half_width,
            }
        })
        .collect()
}

/// The restore mark's two squares in `circle`'s box, back then front: each
/// [`RESTORE_SIDE_PX`] on a side, the back one [`RESTORE_OFFSET_PX`] up and to the right of the
/// front one, the pair centred in the box.
pub fn restore_squares(circle: Circle) -> (Piece, Piece) {
    let unit = circle.r / (overlay::DIAMETER_PX / 2.0);
    let half = RESTORE_SIDE_PX / 2.0 * unit;
    let d = RESTORE_OFFSET_PX / 2.0 * unit;
    let square = |x: f64, y: f64| Piece::regular(x, y, half, 4, std::f64::consts::FRAC_PI_4);
    (
        square(circle.x + d, circle.y - d),
        square(circle.x - d, circle.y + d),
    )
}

/// A set of pieces drawn together, each filled (with its rim) or hollow ([`outline`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub pieces: Vec<Piece>,
    pub hollow: bool,
}

/// What `symbol` is made of, in drawing order, in `circle`'s box: `restore` (the
/// window maximised) makes the square a restore mark, its back square's outline under its front
/// square.
pub fn layers(circle: Circle, symbol: Symbol, restore: bool) -> Vec<Layer> {
    let filled = |pieces| Layer {
        pieces,
        hollow: false,
    };
    match symbol {
        Symbol::Square if restore => {
            let (back, front) = restore_squares(circle);
            vec![
                Layer {
                    pieces: vec![back],
                    hollow: true,
                },
                filled(vec![front]),
            ]
        }
        _ => vec![filled(pieces(circle, symbol))],
    }
}

/// A symbol's triangles on a surface of `size`, in `circle`'s box, drawn as `look` (its colours,
/// [`symbol_colours`]) and, for the square, as the restore mark while
/// `restore`; at `scale` (the rim's width). On an sRGB target the colours are given in linear
/// light. Its layers are drawn in order; within one, the outer bands of every piece come first,
/// so where the X's strokes cross each one's inside covers the other's rim.
pub fn triangles(
    circle: Circle,
    symbol: Symbol,
    look: Look,
    restore: bool,
    scale: f64,
    size: (u32, u32),
    srgb: bool,
) -> Vec<f32> {
    if symbol == Symbol::Menu {
        let rgb = symbol_colours(symbol, look).0;
        return menu_label(scale, size, rgb, srgb);
    }
    let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
    // surface coordinates: pixel i covers i to i + 1, so the centre at 14 sits between pixels
    let clip = |(x, y): (f64, f64)| [(x / w * 2.0 - 1.0) as f32, (1.0 - y / h * 2.0) as f32];
    let channel = |c: u8| {
        let c = f32::from(c) / 255.0;
        if srgb { linear(c) } else { c }
    };
    let rgb = |(r, g, b): (u8, u8, u8)| [channel(r), channel(g), channel(b)];
    let (fill, rim) = symbol_colours(symbol, look);
    let (fill, rim) = (rgb(fill), rgb(rim));
    let tone = |t: Tone| if t == Tone::Fill { fill } else { rim };
    let mut out = Vec::new();
    let mut vertex = |at: [f32; 2], t: Tone, alpha: f64| {
        out.extend_from_slice(&at);
        out.extend_from_slice(&tone(t));
        out.push(alpha as f32);
    };
    for layer in layers(circle, symbol, restore) {
        let pieces = &layer.pieces;
        let bands: Vec<Vec<(f64, Tone, f64)>> = pieces
            .iter()
            .map(|p| {
                if layer.hollow {
                    outline(p.r, scale)
                } else {
                    profile(p.r, scale)
                }
            })
            .collect();
        let rings = bands.iter().map(|b| b.len() - 1).max().unwrap_or(0);
        for ring in (0..rings).rev() {
            for (piece, bands) in pieces.iter().zip(&bands) {
                let Some(pair) = bands.get(ring..ring + 2) else {
                    continue;
                };
                let ((r0, t0, a0), (r1, t1, a1)) = (pair[0], pair[1]);
                let n = piece.anchors.len();
                for i in 0..n {
                    let (o0, o1) = (clip(piece.corner(i, r1)), clip(piece.corner(i + 1, r1)));
                    if r0 <= 0.0 && piece.anchors[i] == piece.anchors[(i + 1) % n] {
                        // a fan from the anchor the two corners shrink to
                        vertex(clip(piece.anchors[i]), t0, a0);
                        vertex(o0, t1, a1);
                        vertex(o1, t1, a1);
                    } else {
                        let (i0, i1) = (clip(piece.corner(i, r0)), clip(piece.corner(i + 1, r0)));
                        vertex(i0, t0, a0);
                        vertex(o0, t1, a1);
                        vertex(i1, t0, a0);
                        vertex(i1, t0, a0);
                        vertex(o0, t1, a1);
                        vertex(o1, t1, a1);
                    }
                }
            }
        }
    }
    out
}

/// Draw the fixed Menu wordmark in the chrome pass, centred inside its pointer target.
/// The page and its layout labels use the regular grid font.
fn menu_label(scale: f64, size: (u32, u32), (r, g, b): (u8, u8, u8), srgb: bool) -> Vec<f32> {
    const MARK: [&str; 5] = [
        "#   # ### #  # #  #",
        "## ## #   ## # #  #",
        "# # # ### # ## #  #",
        "#   # #   #  # #  #",
        "#   # ### #  #  ## ",
    ];
    let (left, top, right, bottom) = controls::menu_target(scale);
    let pixel = (right - left) / 25.0;
    let x = (left + right - MARK[0].len() as f64 * pixel) / 2.0;
    let y = (top + bottom - MARK.len() as f64 * pixel) / 2.0;
    let mut vertices = Vec::new();
    let [r, g, b] = [r, g, b].map(|v| {
        let v = f32::from(v) / 255.;
        if srgb { linear(v) } else { v }
    });
    for (row, bits) in MARK.iter().enumerate() {
        for (col, _) in bits.match_indices('#') {
            let x0 = x + col as f64 * pixel;
            let y0 = y + row as f64 * pixel;
            for (dx, dy) in [(0., 0.), (1., 0.), (0., 1.), (0., 1.), (1., 0.), (1., 1.)] {
                let x = (2.0 * (x0 + dx * pixel) / f64::from(size.0.max(1)) - 1.0) as f32;
                let y = (1.0 - 2.0 * (y0 + dy * pixel) / f64::from(size.1.max(1))) as f32;
                vertices.extend_from_slice(&[x, y, r, g, b, 1.0]);
            }
        }
    }
    vertices
}

/// The four symbols and Menu, left to right, as the painter draws them over the scheme: each in
/// its own box at `scale`, drawn as `chrome` says ([`Chrome::look`]: the circle red while the
/// shell's text is shown and grey while not; the triangle, the square and the X coloured while
/// each can act, brighter under the mouse, hollow and dim while it cannot), the square a restore
/// mark while the window is maximised ([`Chrome::restore`]).
pub fn symbols(chrome: Chrome, scale: f64, size: (u32, u32), srgb: bool) -> Vec<f32> {
    let mut shapes = Vec::new();
    for symbol in Symbol::TARGETS {
        shapes.extend(triangles(
            controls::symbol(symbol, scale),
            symbol,
            chrome.look(symbol),
            chrome.restore,
            scale,
            size,
            srgb,
        ));
    }
    if let Some(focus) = chrome.focus {
        // Contrasting underline, independent of the overlay's red/grey state.
        let c = controls::symbol(focus, scale);
        let half = if focus == Symbol::Menu {
            c.half_width
        } else {
            c.r
        };
        let y = c.y + c.r + 2. * scale;
        for (pad, ink) in [(scale, 0.), (0., 1.)] {
            for (dx, dy) in [
                (-1., 0.),
                (1., 0.),
                (-1., 1.),
                (-1., 1.),
                (1., 0.),
                (1., 1.),
            ] {
                let x = c.x + dx * (half + pad);
                let y = y - pad + dy * (2. * scale + 2. * pad);
                let x = (2. * x / f64::from(size.0.max(1)) - 1.) as f32;
                let y = (1. - 2. * y / f64::from(size.1.max(1))) as f32;
                shapes.extend_from_slice(&[x, y, ink, ink, ink, 1.]);
            }
        }
    }
    shapes
}

pub(crate) fn window_symbols(chrome: Chrome, scale: f64, size: (u32, u32), srgb: bool) -> Vec<f32> {
    // The title controls always have an opaque ground, even over the
    // brightest part of a scheme or a tilted console.
    let right = controls::menu_target(scale).2.min(f64::from(size.0));
    let bottom = (controls::DRAG_STRIP_PX * scale).min(f64::from(size.1));
    let mut vertices = Vec::new();
    for (x, y) in [
        (0., 0.),
        (right, 0.),
        (0., bottom),
        (0., bottom),
        (right, 0.),
        (right, bottom),
    ] {
        let x = (2. * x / f64::from(size.0.max(1)) - 1.) as f32;
        let y = (1. - 2. * y / f64::from(size.1.max(1))) as f32;
        vertices.extend_from_slice(&[x, y, 0., 0., 0., 1.]);
    }
    vertices.extend(symbols(chrome, scale, size, srgb));
    vertices
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backdrop::VERTEX_FLOATS;
    use xiu_core::controls::symbol;
    use xiu_core::overlay::circle;

    #[test]
    fn window_controls_have_an_opaque_ground_and_contrasting_marks() {
        let size = (320, 180);
        let mut chrome = Chrome::at_start(true);
        for sym in Symbol::TARGETS {
            chrome.focus = Some(sym);
            let vertices = window_symbols(chrome, 1.25, size, false);
            let points = points(&vertices, size);
            let c = symbol(sym, 1.25);
            assert_eq!(sample(&points, c.x, 2.), Some(([0.; 3], 1.)));
            let y = c.y + c.r + 3. * 1.25;
            assert_eq!(sample(&points, c.x, y), Some(([255.; 3], 1.)));
            for look in [chrome.look(sym), Look::Hover, Look::Off] {
                let (fill, rim) = symbol_colours(sym, look);
                for (r, g, b) in [fill, rim] {
                    let minimum = if sym == Symbol::Menu { 4.5 } else { 3. };
                    assert!(
                        xiu_scheme::Theme::contrast([r, g, b], [0; 3]) >= minimum,
                        "{sym:?} {look:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn keyboard_focus_marks_every_target_even_when_text_is_hidden() {
        let size = (480, 160);
        for sym in Symbol::TARGETS {
            let mut chrome = Chrome::at_start(false);
            let c = symbol(sym, 2.);
            let mark = |chrome| {
                let vertices = symbols(chrome, 2., size, false);
                sample(&points(&vertices, size), c.x, c.y + c.r + 6.)
            };
            assert!(mark(chrome).is_none());
            chrome.focus = Some(sym);
            assert!(mark(chrome).is_some());
        }
    }

    #[test]
    fn the_native_menu_wordmark_changes_ink_inside_its_target_on_hover() {
        for s in [1., 2.] {
            let size = (640, 300);
            let target = controls::symbol(Symbol::Menu, s);
            for (look, ink) in [(Look::On, (255, 255, 255)), (Look::Hover, (126, 200, 255))] {
                let v = triangles(target, Symbol::Menu, look, false, s, size, false);
                let points = points(&v, size);
                assert!(!points.is_empty());
                assert!(
                    points
                        .iter()
                        .all(|&(x, y, c, _)| target.hit(x, y) && c == ink)
                );
            }
        }
    }

    /// A vertex in pixels: x, y, its colour (0-255) and its alpha.
    type Point = (f64, f64, (u8, u8, u8), f32);

    /// Each vertex back in pixels, with its colour and alpha.
    fn points(v: &[f32], size: (u32, u32)) -> Vec<Point> {
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let byte = |c: f32| (c * 255.0).round() as u8;
        v.chunks(VERTEX_FLOATS)
            .map(|c| {
                (
                    (f64::from(c[0]) + 1.0) / 2.0 * w,
                    (1.0 - f64::from(c[1])) / 2.0 * h,
                    (byte(c[2]), byte(c[3]), byte(c[4])),
                    c[5],
                )
            })
            .collect()
    }

    /// What the triangles leave at (`x`, `y`) as they are drawn in order: the last one over the
    /// point (every band but the outer edge is opaque, so the last one is what shows), its colour
    /// (0-255) and alpha interpolated there; none where none is.
    fn sample(pts: &[Point], x: f64, y: f64) -> Option<([f64; 3], f64)> {
        let mut seen = None;
        for t in pts.chunks(3) {
            let (p, q, r) = (t[0], t[1], t[2]);
            let det = (q.1 - r.1) * (p.0 - r.0) + (r.0 - q.0) * (p.1 - r.1);
            if det.abs() < 1e-9 {
                continue;
            }
            let l0 = ((q.1 - r.1) * (x - r.0) + (r.0 - q.0) * (y - r.1)) / det;
            let l1 = ((r.1 - p.1) * (x - r.0) + (p.0 - r.0) * (y - r.1)) / det;
            let l2 = 1.0 - l0 - l1;
            if l0 < -1e-9 || l1 < -1e-9 || l2 < -1e-9 {
                continue;
            }
            let mix = |a: f64, b: f64, c: f64| l0 * a + l1 * b + l2 * c;
            let rgb = [0, 1, 2].map(|k| {
                let ch = |pt: Point| f64::from([pt.2.0, pt.2.1, pt.2.2][k]);
                mix(ch(p), ch(q), ch(r))
            });
            seen = Some((rgb, mix(f64::from(p.3), f64::from(q.3), f64::from(r.3))));
        }
        seen
    }

    /// How far (`x`, `y`) is outside each convex piece of `sym`, drawn in the 12 px box centred on
    /// (`cx`, `cy`) at scale `s` (negative: inside); each piece's distance is its edges' largest,
    /// as a convex shape's mitred outline has it. Written from the description of the symbols, not
    /// from the code: a circle 12 across; an equilateral triangle as wide as the box, pointing up,
    /// its top and its base as far above and below the centre; a square 10 on a side; an X of two
    /// strokes 4 wide along the diagonals whose corners reach the box's sides.
    fn outside(sym: Symbol, cx: f64, cy: f64, s: f64, x: f64, y: f64) -> Vec<f64> {
        let (dx, dy) = (x - cx, y - cy);
        match sym {
            Symbol::Menu => unreachable!("the wordmark has its own pixel probes"),
            Symbol::Circle => vec![(dx * dx + dy * dy).sqrt() - 6.0 * s],
            Symbol::Triangle => {
                let height = 12.0 * s * 3f64.sqrt() / 2.0;
                let top = (0.0, -height / 2.0);
                let left = (-6.0 * s, height / 2.0);
                let right = (6.0 * s, height / 2.0);
                let edge = |a: (f64, f64), b: (f64, f64)| {
                    // outward: the edges taken clockwise (y down), the normal to their left
                    let (ex, ey) = (b.0 - a.0, b.1 - a.1);
                    let len = (ex * ex + ey * ey).sqrt();
                    (ey * (dx - a.0) - ex * (dy - a.1)) / len
                };
                vec![edge(top, right).max(edge(right, left)).max(edge(left, top))]
            }
            Symbol::Square => vec![dx.abs().max(dy.abs()) - 5.0 * s],
            Symbol::Cross => {
                let k = std::f64::consts::FRAC_1_SQRT_2;
                let half_width = 2.0 * s;
                // (length + width) / 2 across a diagonal = 6: the outer corners on the box's sides
                let half_length = 6.0 * s / k - half_width;
                [(k, k), (k, -k)]
                    .map(|(ux, uy)| {
                        let along = dx * ux + dy * uy;
                        let across = -dx * uy + dy * ux;
                        (along.abs() - half_length).max(across.abs() - half_width)
                    })
                    .to_vec()
            }
        }
    }

    /// Draws `sym` at scale `s`, `on` or not, and holds every sample around its box to the shape
    /// asked for: opaque half a pixel inside, nothing half a pixel outside, the alpha falling
    /// across the edge's pixel, the fill inside the rim and the rim's colour at the edge.
    fn holds_its_shape(sym: Symbol, s: f64, on: bool) {
        let size = (400, 200);
        let c = symbol(sym, s);
        let look = if on { Look::On } else { Look::Off };
        let pts = points(&triangles(c, sym, look, false, s, size, false), size);
        let (fill, rim) = symbol_colours(sym, look);
        let byte = |(r, g, b): (u8, u8, u8)| [f64::from(r), f64::from(g), f64::from(b)];
        let (fill, rim) = (byte(fill), byte(rim));
        let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|k| (a[k] - b[k]).abs() < 1.0);
        let rim_w = (RIM_PX * s).max(1.0);
        // the circle is a polygon of many sides: its edge within a few hundredths of a pixel
        let tol = if sym == Symbol::Circle { 0.06 } else { 0.01 };
        let (mut opaque, mut drawn) = (0, 0);
        let step = 0.5;
        let mut y = c.y - c.r - 3.0 + 0.125;
        while y < c.y + c.r + 3.0 {
            let mut x = c.x - c.r - 3.0 + 0.125;
            while x < c.x + c.r + 3.0 {
                let d = outside(sym, c.x, c.y, s, x, y);
                let sd = d.iter().copied().fold(f64::INFINITY, f64::min);
                let got = sample(&pts, x, y);
                let at = format!("{sym:?} {s} {on}: {x},{y} ({sd:.3} outside)");
                if sd < -0.5 - tol {
                    let (rgb, a) = got.unwrap_or_else(|| panic!("{at}: not drawn"));
                    assert!(a > 0.999, "{at}: alpha {a}");
                    opaque += 1;
                    if sd < -(rim_w + 0.5) - tol {
                        assert!(near(rgb, fill), "{at}: {rgb:?}, not the fill");
                    }
                }
                if sd > -rim_w + 0.5 + tol
                    && let Some((rgb, a)) = got
                    && a > 1e-3
                {
                    assert!(near(rgb, rim), "{at}: {rgb:?}, not the rim");
                }
                if sd > 0.5 + tol {
                    assert!(got.is_none_or(|(_, a)| a < 1e-3), "{at}: drawn {got:?}");
                }
                // across the edge's pixel the alpha falls from 1 to 0 (where only one piece's
                // edge is near: where the X's strokes meet, both are drawn)
                let edges = d.iter().filter(|e| **e <= 0.5 + tol).count();
                if (-0.5 + tol..0.5 - tol).contains(&sd) && edges == 1 {
                    let (_, a) = got.unwrap_or_else(|| panic!("{at}: not drawn"));
                    assert!((a - (0.5 - sd)).abs() < tol * 2.0, "{at}: alpha {a}");
                }
                if got.is_some_and(|(_, a)| a > 1e-3) {
                    drawn += 1;
                }
                x += step;
            }
            y += step;
        }
        assert!(
            opaque > 0 && drawn >= opaque,
            "{sym:?} {s}: {opaque} {drawn}"
        );
    }

    #[test]
    fn each_symbol_is_drawn_as_its_shape_in_its_box_at_every_scale() {
        // the circle, an upward triangle, a square, an X, each where the
        // controls put it, filled to its rim and anti-aliased across one pixel
        for sym in Symbol::ALL {
            for s in [1.0, 1.5, 2.0] {
                holds_its_shape(sym, s, true);
            }
            holds_its_shape(sym, 1.0, false);
        }
    }

    #[test]
    fn every_symbol_fits_its_12_px_box_and_reaches_across_most_of_it() {
        for sym in Symbol::ALL {
            for s in [1.0, 1.5, 2.0] {
                let c = symbol(sym, s);
                let pts = points(
                    &triangles(c, sym, Look::On, false, s, (400, 200), false),
                    (400, 200),
                );
                for (x, y, _, a) in &pts {
                    // every opaque corner in the box; the clear outer edge at most a pixel past
                    // it (a sharp corner's mitre)
                    let slack = if *a >= 1.0 { 1e-3 } else { 1.0 + 1e-3 };
                    assert!((x - c.x).abs() <= c.r + slack, "{sym:?} {s}: x {x}");
                    assert!((y - c.y).abs() <= c.r + slack, "{sym:?} {s}: y {y}");
                }
                // the shape's own edge (its pieces' corners where alpha is half): inside the box,
                // centred in it, and about the circle's size, across at least 10 of its 12 px
                // both ways
                let (mut left, mut right, mut top, mut bottom) =
                    (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
                for piece in pieces(c, sym) {
                    for i in 0..piece.anchors.len() {
                        let (x, y) = piece.corner(i, piece.r);
                        left = left.min(x);
                        right = right.max(x);
                        top = top.min(y);
                        bottom = bottom.max(y);
                    }
                }
                let e = 1e-9;
                assert!(
                    left >= c.x - c.r - e && right <= c.x + c.r + e,
                    "{sym:?} {s}"
                );
                assert!(
                    top >= c.y - c.r - e && bottom <= c.y + c.r + e,
                    "{sym:?} {s}"
                );
                assert!(
                    right - left >= 10.0 * s - e && bottom - top >= 10.0 * s - e,
                    "{sym:?} {s}: {left},{top} to {right},{bottom}"
                );
                // (a circle of an odd number of segments is a hair off across)
                let off = if sym == Symbol::Circle {
                    0.01 * c.r
                } else {
                    1e-9
                };
                assert!(((left + right) / 2.0 - c.x).abs() < off, "{sym:?} {s}");
                assert!(((top + bottom) / 2.0 - c.y).abs() < off, "{sym:?} {s}");
            }
        }
    }

    #[test]
    fn the_colours_are_red_green_blue_and_yellow_and_the_same_grey_when_off() {
        assert_eq!(colours(true), ((0xFF, 0x5F, 0x57), (0xE0, 0x44, 0x3E)));
        assert_eq!(colours(false), ((0xD0, 0xD0, 0xD0), (0xB8, 0xB8, 0xB8)));
        assert_eq!(
            symbol_colours(Symbol::Triangle, Look::On),
            ((0x28, 0xC8, 0x40), (0x1A, 0xAB, 0x29))
        );
        assert_eq!(
            symbol_colours(Symbol::Square, Look::On),
            ((0x3D, 0x8B, 0xFF), (0x2A, 0x6F, 0xDB))
        );
        assert_eq!(
            symbol_colours(Symbol::Cross, Look::On),
            ((0xFE, 0xBC, 0x2E), (0xDE, 0xA1, 0x23))
        );
        assert_eq!(symbol_colours(Symbol::Circle, Look::On), colours(true));
        for sym in Symbol::ALL {
            assert_eq!(symbol_colours(sym, Look::Off), colours(false), "{sym:?}");
            // "RGBY": red, green, blue, yellow by their strongest channels
            let ((r, g, b), _) = symbol_colours(sym, Look::On);
            let want = match sym {
                Symbol::Menu => (r, g, b) == (255, 255, 255),
                Symbol::Circle => r > g && r > b,
                Symbol::Triangle => g > r && g > b,
                Symbol::Square => b > r && b > g,
                Symbol::Cross => r > b && g > b && r.abs_diff(g) < 0x50,
            };
            assert!(want, "{sym:?}");
            // drawn in its colours only
            let c = symbol(sym, 1.0);
            for look in [Look::On, Look::Hover, Look::Off] {
                let (fill, rim) = symbol_colours(sym, look);
                let pts = points(
                    &triangles(c, sym, look, false, 1.0, (400, 200), false),
                    (400, 200),
                );
                assert!(
                    pts.iter().all(|p| p.2 == fill || p.2 == rim),
                    "{sym:?} {look:?}"
                );
            }
        }
    }

    #[test]
    fn the_circle_is_drawn_as_it_always_was_a_fan_then_rings() {
        // the circle's vertices, its bands outer first
        for scale in [1.0, 1.5, 2.0] {
            let c = circle(scale);
            let size = (800, 600);
            for shown in [true, false] {
                let (fill, rim) = colours(shown);
                let look = if shown { Look::On } else { Look::Off };
                let v = triangles(c, Symbol::Circle, look, false, scale, size, false);
                assert_eq!(v.len() % (3 * VERTEX_FLOATS), 0);
                let pts = points(&v, size);
                // the centre is drawn, opaque, in the fill
                assert!(pts.iter().any(|p| (p.0 - c.x).abs() < 1e-3
                    && (p.1 - c.y).abs() < 1e-3
                    && p.2 == fill
                    && p.3 == 1.0));
                let rim_in = c.r - (RIM_PX * scale).max(1.0);
                for (x, y, rgb, a) in &pts {
                    let d = ((x - c.x).powi(2) + (y - c.y).powi(2)).sqrt();
                    assert!(
                        d <= c.r + 0.5 + 1e-3,
                        "{scale}: a vertex at {d} from the centre"
                    );
                    assert!(*rgb == fill || *rgb == rim, "{scale} {shown}: {rgb:?}");
                    // the fill inside the rim, the rim from its edge out, opaque but at the edge
                    if d < rim_in - 0.5 - 1e-3 {
                        assert_eq!((*rgb, *a), (fill, 1.0), "{scale} {shown} {d}");
                    }
                    if d > rim_in + 0.5 - 1e-3 {
                        assert_eq!(*rgb, rim, "{scale} {shown} {d}");
                    }
                    if d < c.r - 0.5 - 1e-3 {
                        assert_eq!(*a, 1.0);
                    }
                    if d > c.r + 0.5 - 1e-3 {
                        assert_eq!(*a, 0.0);
                    }
                }
                // a fan of one triangle a segment, then two a segment for every other band
                let n = segments(c.r);
                let bands = profile(c.r, scale).len() - 1;
                assert_eq!(v.len(), (3 + 6 * (bands - 1)) * n * VERTEX_FLOATS);
            }
        }
    }

    #[test]
    fn the_x_s_strokes_cover_each_other_s_rim_where_they_cross() {
        // the outer bands of both strokes first: at the crossing only the fill shows
        for s in [1.0, 2.0] {
            let c = symbol(Symbol::Cross, s);
            let pts = points(
                &triangles(c, Symbol::Cross, Look::On, false, s, (400, 200), false),
                (400, 200),
            );
            let (fill, _) = symbol_colours(Symbol::Cross, Look::On);
            let fill = [f64::from(fill.0), f64::from(fill.1), f64::from(fill.2)];
            // on the first stroke's middle line, where the second's rim would cross it
            let k = std::f64::consts::FRAC_1_SQRT_2;
            for t in [-1.5, -1.0, 1.0, 1.5] {
                let (x, y) = (c.x + t * s * k, c.y + t * s * k);
                let (rgb, a) = sample(&pts, x, y).expect("drawn");
                assert!(a > 0.999, "{s} {t}");
                assert!(
                    (0..3).all(|i| (rgb[i] - fill[i]).abs() < 1.0),
                    "{s} {t}: {rgb:?}"
                );
            }
        }
    }

    #[test]
    fn the_profile_is_a_disc_with_a_rim_of_one_logical_pixel() {
        // at scale 2: radius 12, the rim from 10 (blended across 9.5 to 10.5), its edge 11.5 to 12.5
        let p = profile(12.0, 2.0);
        assert_eq!(
            p,
            vec![
                (0.0, Tone::Fill, 1.0),
                (9.5, Tone::Fill, 1.0),
                (10.5, Tone::Rim, 1.0),
                (11.5, Tone::Rim, 1.0),
                (12.5, Tone::Rim, 0.0),
            ]
        );
        // at scale 1 the rim is one pixel: its blend meets the edge, no empty band
        let p = profile(6.0, 1.0);
        assert_eq!(
            p,
            vec![
                (0.0, Tone::Fill, 1.0),
                (4.5, Tone::Fill, 1.0),
                (5.5, Tone::Rim, 1.0),
                (6.5, Tone::Rim, 0.0),
            ]
        );
        assert!(p.windows(2).all(|w| w[1].0 > w[0].0));
    }

    #[test]
    fn a_bigger_circle_has_more_segments_and_srgb_gets_linear_colour() {
        assert_eq!(segments(1.0), 48);
        assert_eq!(segments(6.0), 48);
        assert!(segments(18.0) > segments(6.0));
        assert_eq!(segments(10_000.0), 256);
        for sym in Symbol::ALL {
            let c = symbol(sym, 1.0);
            let plain = triangles(c, sym, Look::On, false, 1.0, (100, 100), false);
            let srgb = triangles(c, sym, Look::On, false, 1.0, (100, 100), true);
            assert_eq!(plain.len(), srgb.len());
            assert!(srgb[3] < plain[3], "{sym:?}");
            assert_eq!(srgb[5], plain[5], "alpha is not converted");
        }
    }

    /// The painter's shapes colour each symbol as described, written out here rather than read from
    /// `Chrome::lit`: the triangle green, the square blue and the X yellow always; the circle red
    /// only while the text is shown, its grey filled. At each symbol's centre: its fill's colour.
    #[test]
    fn the_painter_colours_each_symbol_as_the_user_said() {
        let size = (480, 96);
        for s in [1.0, 2.0] {
            for overlay in [true, false] {
                let red = if overlay { ON_FILL } else { OFF_FILL };
                let want = [red, GREEN_FILL, BLUE_FILL, YELLOW_FILL];
                let chrome = Chrome::at_start(overlay);
                let pts = points(&symbols(chrome, s, size, false), size);
                for (sym, want) in Symbol::ALL.into_iter().zip(want) {
                    let c = symbol(sym, s);
                    let at = format!("{s} {overlay} {sym:?}");
                    let got = sample(&pts, c.x, c.y).filter(|(_, a)| *a > 1e-3);
                    let (rgb, alpha) = got.unwrap_or_else(|| panic!("{at}: not drawn"));
                    let got = rgb.map(|v| v.round() as u8);
                    assert_eq!((got[0], got[1], got[2]), want, "{at}");
                    assert!((alpha - 1.0).abs() < 1e-6);
                }
                // and the same shapes, in the same order, as each symbol drawn alone
                let alone: Vec<f32> = Symbol::ALL
                    .into_iter()
                    .flat_map(|sym| {
                        let c = symbol(sym, s);
                        triangles(c, sym, chrome.look(sym), chrome.restore, s, size, false)
                    })
                    .collect();
                let mut expected = alone;
                expected.extend(menu_label(s, size, (255, 255, 255), false));
                assert_eq!(symbols(chrome, s, size, false), expected);
            }
        }
    }

    /// The symbol under the pointer brightens where a press there would act. Its fill and its rim
    /// [`HOVER_LIFT`] of the way to white, written out here; the painter draws the one
    /// `Chrome::hover` names brighter and the others as they were, and never the circle.
    #[test]
    fn the_symbol_under_the_mouse_is_drawn_brighter_and_only_it() {
        assert_eq!(brighten(GREEN_FILL), (0x73, 0xDB, 0x83));
        assert_eq!(brighten(BLUE_FILL), (0x81, 0xB4, 0xFF));
        assert_eq!(brighten(YELLOW_FILL), (0xFE, 0xD3, 0x77));
        for sym in [Symbol::Triangle, Symbol::Square, Symbol::Cross] {
            let (on, hover) = (
                symbol_colours(sym, Look::On),
                symbol_colours(sym, Look::Hover),
            );
            assert_eq!(hover, (brighten(on.0), brighten(on.1)), "{sym:?}");
            let sum = |(r, g, b): (u8, u8, u8)| u32::from(r) + u32::from(g) + u32::from(b);
            assert!(sum(hover.0) > sum(on.0) + 60, "{sym:?}: clearly brighter");
        }
        let size = (480, 96);
        for s in [1.0, 2.0] {
            let plain = Chrome::at_start(true);
            for hovered in Symbol::ALL {
                let chrome = Chrome {
                    hover: Some(hovered),
                    ..plain
                };
                let pts = points(&symbols(chrome, s, size, false), size);
                for sym in Symbol::ALL {
                    let c = symbol(sym, s);
                    let (rgb, _) = sample(&pts, c.x, c.y).expect("drawn");
                    let got = rgb.map(|v| v.round() as u8);
                    let look = if sym == hovered && sym != Symbol::Circle {
                        Look::Hover
                    } else {
                        Look::On
                    };
                    let want = symbol_colours(sym, look).0;
                    assert_eq!((got[0], got[1], got[2]), want, "{s} {hovered:?} {sym:?}");
                }
            }
        }
    }

    /// While the window is maximised the square draws a restore mark, two offset squares, and one
    /// square again once restored. The front square filled in the square's blue, lower left; the
    /// back one's outline up and to the right, clear inside; both in the box.
    #[test]
    fn while_maximised_the_square_is_a_restore_mark_and_one_square_again_after() {
        let size = (480, 96);
        let near = |a: [f64; 3], b: (u8, u8, u8)| {
            (0..3).all(|k| (a[k] - f64::from([b.0, b.1, b.2][k])).abs() < 1.0)
        };
        for s in [1.0, 1.5, 2.0] {
            let c = symbol(Symbol::Square, s);
            let line = (OUTLINE_PX * s).max(1.0);
            for look in [Look::On, Look::Hover] {
                let (fill, _) = symbol_colours(Symbol::Square, look);
                let one = points(
                    &triangles(c, Symbol::Square, look, false, s, size, false),
                    size,
                );
                let mark = points(
                    &triangles(c, Symbol::Square, look, true, s, size, false),
                    size,
                );
                let at = |pts: &[Point], dx: f64, dy: f64| {
                    sample(pts, c.x + dx * s, c.y + dy * s).filter(|(_, a)| *a > 1e-3)
                };
                // the front square's middle: the fill, in both
                for pts in [&one, &mark] {
                    let (rgb, a) = at(pts, -2.0, 2.0).expect("drawn");
                    assert!(a > 0.999 && near(rgb, fill), "{s} {look:?}");
                }
                // inside the back square, above the front one: the one square's fill, and clear
                // in the mark
                for (dx, dy) in [(3.0, -3.0), (2.5, -3.0), (3.0, -2.0)] {
                    assert!(at(&one, dx, dy).is_some_and(|(rgb, a)| a > 0.999 && near(rgb, fill)));
                    assert_eq!(at(&mark, dx, dy), None, "{s} {look:?} {dx},{dy}: hollow");
                }
                // the back square's top and right lines, outside the front square
                let edge = 2.0 + 3.5 - line / 2.0 / s;
                for (dx, dy) in [(edge, -2.0), (3.0, -edge), (edge, -edge)] {
                    let (rgb, a) = at(&mark, dx, dy).unwrap_or_else(|| panic!("{s} {dx},{dy}"));
                    assert!(a > 0.999 && near(rgb, fill), "{s} {look:?} {dx},{dy}");
                }
                // the front square's lower left corner is lower and further left than the one
                // square's would be inside: the mark spans 11 of the box's 12 px both ways
                assert!(at(&mark, -5.25, 5.25).is_some() && at(&mark, 5.25, -5.25).is_some());
                assert_eq!(
                    at(&mark, -5.25, -5.25),
                    None,
                    "{s}: the mark's empty corner"
                );
                for (x, y, _, a) in &mark {
                    let slack = if *a >= 1.0 { 1e-3 } else { 1.0 + 1e-3 };
                    assert!((x - c.x).abs() <= c.r + slack && (y - c.y).abs() <= c.r + slack);
                }
            }
            // the painter: maximised the mark, restored one square; never on the others
            let restored = Chrome::at_start(true);
            let maximised = Chrome {
                restore: true,
                ..restored
            };
            let (a, b) = (
                symbols(restored, s, size, false),
                symbols(maximised, s, size, false),
            );
            assert_ne!(a, b, "{s}");
            let alone = |chrome: Chrome, sym: Symbol| {
                triangles(
                    symbol(sym, s),
                    sym,
                    chrome.look(sym),
                    chrome.restore,
                    s,
                    size,
                    false,
                )
            };
            for sym in [Symbol::Circle, Symbol::Triangle, Symbol::Cross] {
                assert_eq!(alone(restored, sym), alone(maximised, sym), "{s} {sym:?}");
            }
            assert_eq!(
                alone(maximised, Symbol::Square),
                triangles(c, Symbol::Square, Look::On, true, s, size, false)
            );
        }
    }
}
