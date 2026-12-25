#![cfg(feature = "display-list")]

use lhtml_display_list::{BorderStyle, Color, DisplayItem, DisplayList, Radii, Rect, Sides, Size};
use xiu_draw::{Drawer, Rgba8Image, Skipped, headless_device};
use xiu_glyphs::GlyphCache;

const SIDE: usize = 132;
const PAPER: u8 = 255;
const INK: u8 = 120;
const DARK: u8 = 80;
const LIGHT: u8 = 165;

fn render(items: Vec<DisplayItem>) -> Option<Rgba8Image> {
    let gpu = headless_device()?;
    let mut drawer = Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let mut list = DisplayList::new(Size {
        width: (2 * SIDE) as f32,
        height: SIDE as f32,
    });
    list.items = items;
    let (im, report) = drawer
        .render_offscreen(&list, 1., &mut cache, &mut (), &mut ())
        .unwrap();
    assert_eq!(report.skipped, Skipped::default());
    Some(im)
}

fn corners(radius: Size) -> Radii {
    Radii {
        top_left: radius,
        top_right: radius,
        bottom_left: radius,
        bottom_right: radius,
    }
}

fn check(style: BorderStyle, probes: &[(usize, usize, u8)]) {
    let radius = Size {
        width: 36.,
        height: 36.,
    };
    let items = [None, Some(corners(radius))]
        .into_iter()
        .enumerate()
        .map(|(i, radii)| DisplayItem::Border {
            rect: Rect::new((i * SIDE) as f32, 0., SIDE as f32, SIDE as f32),
            widths: Sides::all(12.),
            colors: Sides::all(Color::rgba(INK, INK, INK, 255)),
            styles: Sides::all(style),
            radii,
        })
        .collect();
    let Some(im) = render(items) else { return };
    for &(x, y, value) in probes.iter().chain(&[
        (66, 13, PAPER),
        (SIDE + 1, 1, PAPER),
        (SIDE + 20, 20, PAPER),
    ]) {
        let pixel = im.pixels.as_chunks::<4>().0[y * SIDE * 2 + x];
        assert_eq!(pixel, [value, value, value, 255], "{style:?} ({x},{y})");
    }
}

#[test]
fn dotted_fits_round_dots_to_the_join() {
    check(
        BorderStyle::Dotted,
        &[
            // The point near the corner of a dot's bounding box stays white.
            (30, 6, INK),
            (18, 6, PAPER),
            (35, 1, PAPER),
            (34, 6, INK),
            (SIDE + 66, 6, INK),
            (SIDE + 52, 6, PAPER),
            (SIDE + 15, 15, INK),
            (SIDE + 23, 8, PAPER),
        ],
    );
}

#[test]
fn dashed_has_square_ends_and_follows_the_arc() {
    check(
        BorderStyle::Dashed,
        &[
            (36, 6, PAPER),
            (83, 1, INK),
            (83, 10, INK),
            (85, 1, PAPER),
            (SIDE + 66, 6, INK),
            (SIDE + 39, 6, PAPER),
            (SIDE + 24, 8, INK),
            (SIDE + 32, 6, PAPER),
        ],
    );
}

#[test]
fn double_separates_two_concentric_lines() {
    check(
        BorderStyle::Double,
        &[
            (66, 1, INK),
            (66, 6, PAPER),
            (66, 10, INK),
            (SIDE + 11, 11, INK),
            (SIDE + 15, 15, PAPER),
            (SIDE + 17, 17, INK),
        ],
    );
}

fn relief(style: BorderStyle, outer: u8, inner: u8, opposite: u8, opposite_inner: u8) {
    check(
        style,
        &[
            (66, 1, outer),
            (10, 66, inner),
            (130, 66, opposite),
            (66, 121, opposite_inner),
            (SIDE + 11, 11, outer),
            (SIDE + 17, 17, inner),
            (SIDE + 120, 120, opposite),
            (SIDE + 114, 114, opposite_inner),
        ],
    );
}

#[test]
fn groove_reverses_the_shadow_halfway() {
    relief(BorderStyle::Groove, DARK, LIGHT, LIGHT, DARK);
}

#[test]
fn ridge_reverses_the_highlight_halfway() {
    relief(BorderStyle::Ridge, LIGHT, DARK, DARK, LIGHT);
}

#[test]
fn inset_shadows_the_upper_left() {
    relief(BorderStyle::Inset, DARK, DARK, LIGHT, LIGHT);
}

#[test]
fn outset_highlights_the_upper_left() {
    relief(BorderStyle::Outset, LIGHT, LIGHT, DARK, DARK);
}

#[test]
fn tight_dots_stay_circular_and_opposite_sides_do_not_reach_the_arc() {
    let Some(im) = render(vec![
        DisplayItem::Border {
            rect: Rect::new(0., 0., SIDE as f32, SIDE as f32),
            widths: Sides::all(12.),
            styles: Sides::all(BorderStyle::Dotted),
            colors: Sides::all(Color::BLACK),
            radii: Some(corners(Size {
                width: 12.,
                height: 12.,
            })),
        },
        DisplayItem::Border {
            rect: Rect::new(SIDE as f32, 0., SIDE as f32, SIDE as f32),
            widths: Sides {
                top: 2.,
                right: 38.,
                bottom: 6.,
                left: 2.,
            },
            styles: Sides::all(BorderStyle::Inset),
            colors: Sides::all(Color::rgba(255, 0, 0, 255)),
            radii: Some(corners(Size {
                width: 60.,
                height: 60.,
            })),
        },
    ]) else {
        return;
    };
    let pixel = |x: usize, y: usize| im.pixels.as_chunks::<4>().0[y * SIDE * 2 + x];
    // A radius-six dot centred at (7.76,7.76) extends past the tangent.
    assert_eq!(pixel(10, 12), [0, 0, 0, 255]);
    assert_eq!(pixel(12, 10), [0, 0, 0, 255]);
    assert_eq!(pixel(11, 14), [255; 4]);
    assert_eq!(pixel(SIDE + 18, 18), [170, 0, 0, 255]);
}

#[test]
fn mixed_ellipse_preserves_alpha_and_ignores_hidden_widths() {
    let Some(im) = render(vec![DisplayItem::Border {
        rect: Rect::new(0., 0., SIDE as f32, SIDE as f32),
        widths: Sides {
            top: 12.,
            right: 8.,
            bottom: 4.,
            left: 32.,
        },
        styles: Sides {
            top: BorderStyle::Double,
            right: BorderStyle::Inset,
            bottom: BorderStyle::Hidden,
            left: BorderStyle::None,
        },
        colors: Sides {
            top: Color::rgba(255, 0, 0, 128),
            right: Color::rgba(0, 0, 0, 128),
            bottom: Color::BLACK,
            left: Color::BLACK,
        },
        radii: Some(corners(Size {
            width: 48.,
            height: 24.,
        })),
    }]) else {
        return;
    };
    let pixel = |x: usize, y: usize| im.pixels.as_chunks::<4>().0[y * SIDE * 2 + x];
    let white = [255; 4];
    assert_eq!(pixel(2, 2), white);
    // At x=20.5 the four arcs cut the column at y≈4.3, 7.6, 10.9 and 14.2.
    assert_eq!(pixel(20, 5), [255, 127, 127, 255]);
    assert_eq!(pixel(20, 8), white);
    assert_eq!(pixel(20, 12), [255, 127, 127, 255]);
    assert_eq!(pixel(3, 66), white);
    assert_eq!(pixel(66, 130), white);
    assert_eq!(pixel(128, 66), [170, 170, 170, 255]);
}
