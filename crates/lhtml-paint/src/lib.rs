//! Painting for the page renderer: the fragment tree turned into a display list, in CSS 2.1
//! Appendix E's painting order.
//!
//! # What this crate owns
//!
//! - The painting order: for each stacking context, its root's background and border,
//!   negative stacking levels, in-flow block descendants' backgrounds and borders, floats,
//!   inline content line by line (inline boxes' backgrounds and borders, text, and
//!   atomic inlines painted whole), then positioned descendants and opacity groups at
//!   level zero and finally positive stacking levels. Ties follow tree order.
//! - Turning computed styles into display items: background colours with their corner
//!   radii (CSS Backgrounds 3, 5.5, overlapping curves scaled down), borders (`currentcolor`
//!   resolved), text runs (split by font, with the list's font table), images (the image
//!   table), and the canvas background.
//! - `visibility: hidden`: an element's own backgrounds, borders and text are not drawn.
//! - Rectangular overflow clips at the padding edges of block containers, per axis; scroll
//!   containers' content moved by their offsets inside scroll frames, and sticky boxes
//!   resolved against theirs (css-position-3 §3.4).
//! - Keeping within the display list's limits, so that every list it makes validates: text
//!   runs split at `MAX_RUN_GLYPHS`; past `MAX_LAYERS` open layers a group is composited
//!   opaque and a polygon cuts by its upright limits, as past `MAX_POINTS` points; past
//!   `MAX_ITEMS` items, `MAX_GLYPHS` glyphs, `MAX_FONTS` fonts or `MAX_IMAGES` images the rest
//!   is not drawn. [`paint_noting`] says which limits a page reached.
//!
//! # What it must not do
//!
//! - Lay out, shape or measure: positions are the fragments', glyphs are what layout
//!   shaped.
//! - Rasterize: the display list goes to whoever draws it, Xiu here.
//! - Fetch or decode: images are named by URL in the image table; whoever draws gets
//!   their pixels.
//!
//! Not yet: rounded clips and the viewport's scrollbars.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

mod hits;
mod pattern;

pub use hits::{Hits, PaintedBox, Under};
pub use lhtml_display_list as display_list;

use lhtml_css::properties::{
    BackgroundAttachment, BackgroundClip, BackgroundSize, BackgroundSource, BasicShape, BorderCollapse, BorderShape,
    BorderStyle as CssBorderStyle, ClipPath, ComputedCornerRadius, Display, FillRule, Float, GeometryBox, MixBlendMode,
    Overflow, PointerEvents, Position, RepeatMode, ShapeRadius, TextOrientation, Visibility, VisualBox, WritingMode,
};
use lhtml_css::values::{ComputedLength, ComputedLengthOrAuto};
use lhtml_css::{ComputedValues, Rgba};
use lhtml_display_list::{
    BorderStyle, Color, DisplayItem, DisplayList, Fingerprint, FontDescriptor, FontIndex, FontSource, FontStyle,
    FontSynthesis, FontVariation, Glyph, ImageDescriptor, ImageIndex, ImageRendering, MAX_FONTS, MAX_GLYPHS,
    MAX_IMAGES, MAX_ITEMS, MAX_LAYERS, MAX_POINTS, MAX_RUN_GLYPHS, Point, Radii, Rect, Sides, Size, TextRun,
};
use lhtml_dom::NodeId;
use lhtml_layout::{BoxFragment, Fragment, FragmentKind, FragmentTree, ImageInfo, Rect as LayoutRect, TextFragment};
use lhtml_text::{FaceSource, FontId, TextSystem};

/// Extent left open on either side of a shadow slice or line clamp.
const UNBOUNDED: f32 = 1.0e7;

/// Pushes open around a transform: what is nested deeper than a transform may still open one
/// group per box, so half the list's depth (less those boxes' own clips) is kept for that.
const MAX_TRANSFORM_DEPTH: usize = lhtml_display_list::MAX_DEPTH / 2 - 32;

/// The largest raster an inline SVG drawn past its viewport may need (the builtin
/// decoder's limit, 4096 x 4096).
const MAX_SVG_RASTER_PIXELS: u64 = 4096 * 4096;

/// Paints a laid-out document. `text` is the text system layout shaped with: the font
/// table describes its faces.
pub fn paint(tree: &FragmentTree, text: &dyn TextSystem) -> DisplayList {
    paint_noting(tree, text).0
}

/// A display list limit a page reached ([`paint_noting`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LimitReached {
    /// `MAX_ITEMS`: what came after was not drawn.
    Items,
    /// `MAX_GLYPHS`: the text after it was not drawn.
    Glyphs,
    /// `MAX_LAYERS`: groups nested deeper were composited opaque, or cut by the upright limits of
    /// their polygon.
    Layers,
    /// `MAX_POINTS`: what came after was cut by the upright limits of its polygon.
    Points,
    /// `MAX_FONTS`: text in further fonts was not drawn.
    Fonts,
    /// `MAX_IMAGES`: further images were not drawn.
    Images,
}

/// [`paint`], and the limits the page reached, each once, in the order reached.
pub fn paint_noting(tree: &FragmentTree, text: &dyn TextSystem) -> (DisplayList, Vec<LimitReached>) {
    paint_with_overlay(tree, text, None)
}

/// Draw a detached popup last, in the same font and image tables as the page.
pub fn paint_with_overlay(
    tree: &FragmentTree,
    text: &dyn TextSystem,
    overlay: Option<&BoxFragment>,
) -> (DisplayList, Vec<LimitReached>) {
    paint_with_backgrounds(tree, text, overlay, &[])
}

/// Draw with the document's table of approved style-sheet images. An
/// outstanding or failed request leaves its slot empty.
pub fn paint_with_backgrounds(
    tree: &FragmentTree,
    text: &dyn TextSystem,
    overlay: Option<&BoxFragment>,
    backgrounds: &[Option<ImageInfo>],
) -> (DisplayList, Vec<LimitReached>) {
    let (list, limits, _) = paint_with_hits(tree, text, overlay, backgrounds);
    (list, limits)
}

/// [`paint_with_backgrounds`], and what was painted where. A box that a limit left out is not
/// found either.
pub fn paint_with_hits(
    tree: &FragmentTree,
    text: &dyn TextSystem,
    overlay: Option<&BoxFragment>,
    backgrounds: &[Option<ImageInfo>],
) -> (DisplayList, Vec<LimitReached>, Hits) {
    let mut list = DisplayList::new(Size {
        width: px(tree.viewport.width),
        height: px(tree.viewport.height),
    });
    list.size = Size {
        width: px(tree.scrollable.width),
        height: px(tree.scrollable.height),
    };
    // the computed colour, transparent or not: what shows through is the drawer's
    list.background = color(tree.canvas_background);
    let Some(root) = &tree.root else {
        list.version = list.least_version();
        return (list, Vec::new(), Hits::default());
    };
    // Containment on either element stops body propagation, but the
    // root's own background still paints the canvas.
    let canvas = tree.canvas_background_node.and_then(|node| {
        if root.node == Some(node) {
            return Some(root);
        }
        root.children.iter().find_map(|f| match f {
            Fragment::Box(b) if b.node == Some(node) => Some(b),
            _ => None,
        })
    });
    let canvas = if canvas.is_some_and(|b| b.node != root.node && (root.style.contain.any || b.style.contain.any)) {
        list.background = Color::TRANSPARENT;
        None
    } else {
        canvas
    };
    let viewport = LayoutRect::new(0., 0., tree.viewport.width, tree.viewport.height);
    let mut painter = Painter {
        text,
        recorder: hits::Recorder::new(viewport),
        list,
        backgrounds,
        background_indices: HashMap::new(),
        shadow_strips: HashMap::new(),
        stroke_clips: None,
        blend_layer: None,
        gradient_budget: 8 * MAX_ITEMS,
        fonts: HashMap::new(),
        canvas_node: canvas.and_then(|b| b.node),
        clip: None,
        rounds: [None; MAX_ROUNDS + 1],
        clip_depth: 0,
        round: Rounds::default(),
        points: 0,
        frames: RefCell::default(),
        late_bars: HashSet::new(),
        bars_hidden: tree.scroll_bars_hidden,
        open_frames: Vec::new(),
        frame_floor: 0,
        frame: None,
        in_fixed: false,
        viewport,
        open: 0,
        layers: 0,
        glyphs: 0,
        limits: Vec::new(),
    };
    let page = Space::page(tree.page_scroll);
    // The body's propagated image also uses the root's positioning area.
    if let Some(canvas) = canvas
        && canvas.style.visibility == Visibility::Visible
    {
        let area = LayoutRect::new(page.x, page.y, tree.scrollable.width, tree.scrollable.height);
        for i in canvas.style.background_image.indices().rev() {
            painter.background_image(
                &canvas.style,
                i,
                pattern::visual_box(root, *canvas.style.background_origin.at(i)).translate(page.x, page.y),
                area,
                None,
            );
        }
    }
    painter.group(root, page, true);
    if let Some(popup) = overlay {
        painter.group(popup, page, false);
    }
    // a page without scroll frames stays readable by 0.2 drawers
    painter.list.version = painter.list.least_version();
    let frames = painter.frames.into_inner().list;
    let hits = painter.recorder.finish(frames.iter().map(|f| (f.node, f.parent)));
    (painter.list, painter.limits, hits)
}

fn color(c: Rgba) -> Color {
    Color::rgba(c.r, c.g, c.b, c.a)
}

/// A coordinate or size as the list carries it: layout's positions are sums of clamped
/// lengths, finite but not always within `lhtml_css::MAX_LENGTH`, and they saturate here.
fn px(v: f32) -> f32 {
    lhtml_css::clamp_length(v)
}

// Resolve the axis once for the base run. Shadows and emphasis marks use
// that same axis even when a custom mark has a different Unicode orientation.
#[derive(Clone, Copy)]
struct TextOrigin {
    point: Point,
    vertical: bool,
}

fn glyph_offset(vertical: bool, g: &lhtml_text::ShapedGlyph) -> (f32, f32) {
    if vertical {
        (px(-g.y), px(g.x))
    } else {
        (px(g.x), px(g.y))
    }
}

fn text_origin(t: &TextFragment, space: Space) -> TextOrigin {
    let vertical = t.upright_vertical();
    let point = if vertical {
        // Layout supplies inline advances on x. Keep upright glyphs on
        // their font baseline as the inline axis moves down the column.
        let (x, y) = t.upright_origin(space.x, space.y);
        Point { x: px(x), y: px(y) }
    } else {
        Point {
            x: px(space.x + t.rect.x),
            y: px(space.y + t.baseline),
        }
    };
    TextOrigin { point, vertical }
}

fn vertical_underline_offset(t: &TextFragment) -> f32 {
    t.style
        .text_underline_offset
        .resolve(Some(t.font_size))
        .unwrap_or(0.)
        .round()
}

fn emphasis_origin(marks: &TextFragment, origin: TextOrigin) -> TextOrigin {
    let point = Point {
        x: px(origin.point.x + marks.rect.x),
        y: px(origin.point.y + marks.baseline),
    };
    TextOrigin { point, ..origin }
}

fn rect(r: lhtml_layout::Rect) -> Rect {
    Rect::new(px(r.x), px(r.y), px(r.width).max(0.0), px(r.height).max(0.0))
}

/// A clip can span both signs of a CSS length, and scrollable content includes padding.
fn clip_extent(v: f32) -> f32 {
    if v.is_nan() {
        0.
    } else {
        v.clamp(0., display_list::MAX_COORDINATE)
    }
}

fn border_style(s: CssBorderStyle) -> BorderStyle {
    match s {
        CssBorderStyle::None => BorderStyle::None,
        CssBorderStyle::Hidden => BorderStyle::Hidden,
        CssBorderStyle::Dotted => BorderStyle::Dotted,
        CssBorderStyle::Dashed => BorderStyle::Dashed,
        CssBorderStyle::Solid => BorderStyle::Solid,
        CssBorderStyle::Double => BorderStyle::Double,
        CssBorderStyle::Groove => BorderStyle::Groove,
        CssBorderStyle::Ridge => BorderStyle::Ridge,
        CssBorderStyle::Inset => BorderStyle::Inset,
        CssBorderStyle::Outset => BorderStyle::Outset,
    }
}

/// Light from the top left. Mix one third black or white into straight sRGB
/// so even black and white have two distinct shades. Keep the source alpha.
fn shade_side(style: &mut BorderStyle, color: &mut Color, top_left: bool, inner: bool) {
    let raised = match *style {
        BorderStyle::Inset => false,
        BorderStyle::Outset => true,
        BorderStyle::Groove => inner,
        BorderStyle::Ridge => !inner,
        _ => return,
    };
    *style = BorderStyle::Solid;
    let light = if raised == top_left { 85 } else { 0 };
    for c in [&mut color.r, &mut color.g, &mut color.b] {
        *c = *c - *c / 3 + light;
    }
}

/// The corner radii for a border box, scaled down where adjacent curves would overlap (CSS
/// Backgrounds 3, 5.5); `None` when every corner is square.
fn radii(style: &ComputedValues, border_box: &Rect) -> Option<Radii> {
    let corner = |c: ComputedCornerRadius| Size {
        width: c.0.resolve(Some(border_box.width)).max(0.0),
        height: c.1.resolve(Some(border_box.height)).max(0.0),
    };
    let mut r = Radii {
        top_left: corner(style.border_top_left_radius),
        top_right: corner(style.border_top_right_radius),
        bottom_right: corner(style.border_bottom_right_radius),
        bottom_left: corner(style.border_bottom_left_radius),
    };
    if r.is_zero() {
        return None;
    }
    let ratio = |length: f32, sum: f32| if sum > 0.0 { length / sum } else { f32::INFINITY };
    let f = [
        ratio(border_box.width, r.top_left.width + r.top_right.width),
        ratio(border_box.width, r.bottom_left.width + r.bottom_right.width),
        ratio(border_box.height, r.top_left.height + r.bottom_left.height),
        ratio(border_box.height, r.top_right.height + r.bottom_right.height),
    ]
    .into_iter()
    .fold(f32::INFINITY, f32::min);
    if f < 1.0 {
        for s in [
            &mut r.top_left,
            &mut r.top_right,
            &mut r.bottom_right,
            &mut r.bottom_left,
        ] {
            s.width *= f;
            s.height *= f;
        }
    }
    Some(r)
}

fn supported_filters(b: &BoxFragment) -> &[lhtml_css::properties::FilterFunction] {
    use lhtml_css::properties::FilterFunction::{Blur, DropShadow};
    let style = &b.style;
    if style.filter.iter().any(|f| matches!(f, Blur | DropShadow)) {
        return &[];
    }
    &style.filter
}

/// compositing-1 §5: one channel of `mix-blend-mode` in 0..=1.
fn blend_channel(mode: MixBlendMode, cs: f32, cb: f32) -> f32 {
    match mode {
        MixBlendMode::Normal => cs,
        MixBlendMode::Multiply => cs * cb,
        MixBlendMode::Screen => cs + cb - cs * cb,
        MixBlendMode::Overlay => blend_channel(MixBlendMode::HardLight, cb, cs),
        MixBlendMode::Darken => cs.min(cb),
        MixBlendMode::Lighten => cs.max(cb),
        MixBlendMode::ColorDodge => {
            if cb == 0. {
                0.
            } else if cs == 1. {
                1.
            } else {
                (cb / (1. - cs)).min(1.)
            }
        }
        MixBlendMode::ColorBurn => {
            if cb == 1. {
                1.
            } else if cs == 0. {
                0.
            } else {
                1. - ((1. - cb) / cs).min(1.)
            }
        }
        MixBlendMode::HardLight => {
            if cs <= 0.5 {
                blend_channel(MixBlendMode::Multiply, 2. * cs, cb)
            } else {
                blend_channel(MixBlendMode::Screen, 2. * cs - 1., cb)
            }
        }
        MixBlendMode::SoftLight => {
            let d = if cb <= 0.25 {
                ((16. * cb - 12.) * cb + 4.) * cb
            } else {
                cb.sqrt()
            };
            if cs <= 0.5 {
                cb - (1. - 2. * cs) * cb * (1. - cb)
            } else {
                cb + (2. * cs - 1.) * (d - cb)
            }
        }
        MixBlendMode::Difference => (cb - cs).abs(),
        MixBlendMode::Exclusion => cb + cs - 2. * cb * cs,
        MixBlendMode::PlusLighter => (cs + cb).min(1.),
        MixBlendMode::PlusDarker => (cs + cb - 1.).max(0.),
        MixBlendMode::Hue | MixBlendMode::Saturation | MixBlendMode::Color | MixBlendMode::Luminosity => cs,
    }
}

fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(mut c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    if n < 0. {
        for ch in &mut c {
            *ch = l + (*ch - l) * l / (l - n);
        }
    }
    if x > 1. {
        for ch in &mut c {
            *ch = l + (*ch - l) * (1. - l) / (x - l);
        }
    }
    c
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let mut i = [0, 1, 2];
    i.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let [min, mid, max] = i;
    if c[max] > c[min] {
        let mut out = [0.; 3];
        out[mid] = (c[mid] - c[min]) * s / (c[max] - c[min]);
        out[max] = s;
        out
    } else {
        [0.; 3]
    }
}

fn blend_rgb(mode: MixBlendMode, cs: [f32; 3], cb: [f32; 3]) -> [f32; 3] {
    match mode {
        MixBlendMode::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        MixBlendMode::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        MixBlendMode::Color => set_lum(cs, lum(cb)),
        MixBlendMode::Luminosity => set_lum(cb, lum(cs)),
        _ => std::array::from_fn(|i| blend_channel(mode, cs[i], cb[i])),
    }
}

/// Whether a layer painted in the area `below` lies under all of a layer in the area `above`.
fn lies_under(below: BackgroundClip, above: BackgroundClip) -> bool {
    use BackgroundClip::Box;
    match (below, above) {
        (Box(VisualBox::BorderBox), _) => true,
        (Box(VisualBox::PaddingBox), Box(above)) => above != VisualBox::BorderBox,
        _ => below == above,
    }
}

fn mix_blend(mode: MixBlendMode, src: Color, dst: Color) -> Color {
    if mode.is_normal() || src.a == 0 || dst.a == 0 {
        return src;
    }
    let to = |c: u8| f32::from(c) / 255.;
    let byte = |v: f32| (v.clamp(0., 1.) * 255. + 0.5) as u8;
    let cs = [to(src.r), to(src.g), to(src.b)];
    let cb = [to(dst.r), to(dst.g), to(dst.b)];
    let sa = to(src.a);
    let da = to(dst.a);
    let blended = blend_rgb(mode, cs, cb);
    let out: [f32; 3] = std::array::from_fn(|i| sa * (1. - da) * cs[i] + sa * da * blended[i] + (1. - sa) * da * cb[i]);
    Color::rgba(byte(out[0]), byte(out[1]), byte(out[2]), byte(sa + da * (1. - sa)))
}

fn filter_group(filters: &[lhtml_css::properties::FilterFunction], opacity: &mut f32) -> display_list::FilterGroup {
    use lhtml_css::properties::FilterFunction::*;
    let mut group = display_list::FilterGroup::default();
    let linear = |scale: f64, bias: f64| [[scale, 0., 0., bias], [0., scale, 0., bias], [0., 0., scale, bias]];
    let identity = linear(1., 0.);
    let mix = |matrix: [[f64; 4]; 3], amount: f64| {
        std::array::from_fn(|i| std::array::from_fn(|j| identity[i][j] + amount * (matrix[i][j] - identity[i][j])))
    };
    for &filter in filters {
        group.matrices.push(match filter {
            Opacity(n) => {
                *opacity *= n;
                continue;
            }
            Brightness(n) => linear(n.into(), 0.),
            Contrast(n) => linear(n.into(), (1. - f64::from(n)) / 2.),
            Invert(n) => linear(1. - 2. * f64::from(n), n.into()),
            Grayscale(n) => mix([[0.2126, 0.7152, 0.0722, 0.]; 3], n.into()),
            Saturate(n) => mix([[0.213, 0.715, 0.072, 0.]; 3], 1. - f64::from(n)),
            Sepia(n) => mix(
                [
                    [0.393, 0.769, 0.189, 0.],
                    [0.349, 0.686, 0.168, 0.],
                    [0.272, 0.534, 0.131, 0.],
                ],
                n.into(),
            ),
            HueRotate(degrees) => {
                let (s, c) = f64::from(degrees).to_radians().sin_cos();
                let mut rows = mix([[0.213, 0.715, 0.072, 0.]; 3], 1. - c);
                for (row, weights) in
                    rows.iter_mut()
                        .zip([[-0.213, -0.715, 0.928], [0.143, 0.140, -0.283], [-0.787, 0.715, 0.072]])
                {
                    for (v, w) in row.iter_mut().zip(weights) {
                        *v += s * w;
                    }
                }
                rows
            }
            ComponentTransfer(channels) => std::array::from_fn(|i| {
                let [black, white] = channels[i];
                let mut row = [0.; 4];
                row[i] = f64::from(white - black);
                row[3] = f64::from(black);
                row
            }),
            Blur | DropShadow => unreachable!("spatial filters excluded by supported_filters"),
        });
    }
    group
}

fn makes_stacking_context(b: &BoxFragment) -> bool {
    // css-position-3 §2.1: these two always make one.
    matches!(b.style.position, Position::Fixed | Position::Sticky)
        || (positioned(b) && b.style.z_index.is_some())
        || b.is_transform_root()
        || b.style.contain.any
        || b.style.mask_image.is_some()
        || !b.style.clip_path.is_none()
        || !supported_filters(b).is_empty()
        || !b.style.backdrop_filter.functions.is_empty()
        || b.style.opacity < 1.0
        || !b.style.mix_blend_mode.is_normal()
}

fn positioned(b: &BoxFragment) -> bool {
    b.style.position != Position::Static || b.style.stacking_item
}

fn stacking_level(b: &BoxFragment) -> i32 {
    if positioned(b) { b.style.z_index.unwrap_or(0) } else { 0 }
}

fn deferred(b: &BoxFragment) -> bool {
    positioned(b) || makes_stacking_context(b)
}

fn paints_in_flow(b: &BoxFragment) -> bool {
    !deferred(b) && b.style.float == Float::None
}

/// The clips, scroll frame and scrollport around a fixed box.
#[derive(Clone, Copy, Default)]
struct Holder {
    clip: Option<LayoutRect>,
    round: Rounds,
    frame: Option<usize>,
    port: Option<LayoutRect>,
    scroll: (f32, f32),
    /// Whether a box holds it, with which it scrolls, and not the viewport.
    by_box: bool,
}

/// The local origin and effective padding-edge clip in canvas coordinates.
/// CSS 2.2 §11.1.1 excludes clips between an absolutely positioned box and
/// its containing block. Remember that block's clip across static ancestors.
#[derive(Clone, Copy, Default)]
struct Space {
    /// A nested backdrop root cannot sample the outer canvas.
    isolated: bool,
    x: f32,
    y: f32,
    clip: Option<LayoutRect>,
    absolute: Option<LayoutRect>,
    /// The rounded overflow clips around what is drawn (cut out of `clip`), and an
    /// absolutely positioned descendant's.
    round: Rounds,
    absolute_round: Rounds,
    /// The fieldset's drawn border box, used to resolve the immediate scrollport's radii.
    fieldset_border: Option<LayoutRect>,
    /// The innermost scroll frame (an index in the painter's [`Frames`]), and the one an
    /// absolutely positioned descendant belongs to.
    frame: Option<usize>,
    absolute_frame: Option<usize>,
    /// The innermost scroll container's padding box (its scrollport), and an absolutely
    /// positioned descendant's; `None`: the viewport.
    port: Option<LayoutRect>,
    absolute_port: Option<LayoutRect>,
    /// How far scrolling moved the place from where layout put it, and an absolutely
    /// positioned descendant, which only its containing block's scroll containers move.
    scroll: (f32, f32),
    absolute_scroll: (f32, f32),
    /// What a fixed descendant is held by: nothing (the viewport), or the insides of the
    /// nearest transformed box, its containing block.
    fixed: Holder,
    /// The block-end content edge of the `line-clamp` container whose floats are drawn.
    float_edge: Option<f32>,
    /// The containing block a sticky child keeps within: the parent's content box, or a
    /// scroll container's whole scrollable content area.
    block: LayoutRect,
}

/// A scroll container met while painting: its frame item's values and its parent frame.
#[derive(Clone, Copy, Debug)]
struct FrameInfo {
    id: u32,
    node: NodeId,
    parent: Option<usize>,
    clip: LayoutRect,
    content: (f32, f32),
    offset: (f32, f32),
    /// Whether the list carries the frame: scrolled, or a sticky box sticks in it. At
    /// offset zero the clip its contents already have draws the same, and 0.2 drawers
    /// read the list.
    needed: bool,
}

/// Every scroll frame met so far, each once (several paint phases enter the same box).
#[derive(Default)]
struct Frames {
    list: Vec<FrameInfo>,
    by_id: HashMap<u32, usize>,
}

impl Frames {
    fn chain(&self, mut frame: Option<usize>) -> Vec<usize> {
        let mut chain = Vec::new();
        while let Some(f) = frame {
            if self.list[f].needed {
                chain.push(f);
            }
            frame = self.list[f].parent;
        }
        chain.reverse();
        chain
    }
}

impl Space {
    /// With everything in it cut by the shape's area and curve, whatever holds it.
    fn cut(mut self, shape: &ShapeClip) -> Self {
        self.clip = Some(intersect(shape.area, self.clip));
        self.absolute = Some(intersect(shape.area, self.absolute));
        self.fixed.clip = Some(intersect(shape.area, self.fixed.clip));
        if let Some(round) = shape.round {
            self.round = self.round.with(round);
            self.absolute_round = self.absolute_round.with(round);
            self.fixed.round = self.fixed.round.with(round);
        }
        self
    }

    /// The canvas, scrolled under the viewport.
    fn page(scroll: (f32, f32)) -> Self {
        Self {
            x: -scroll.0,
            y: -scroll.1,
            scroll,
            absolute_scroll: scroll,
            ..Self::default()
        }
    }

    /// The place as `scroll` alone moves it.
    fn scrolled(self, scroll: (f32, f32)) -> Self {
        Self {
            x: self.x + self.scroll.0 - scroll.0,
            y: self.y + self.scroll.1 - scroll.1,
            scroll,
            ..self
        }
    }

    /// What clips and scrolls a thing in this space.
    fn around(&self) -> hits::Around {
        hits::Around {
            area: self.clip,
            rounds: self.round.0,
            scroller: self.frame,
        }
    }

    fn offset(self, r: LayoutRect) -> Self {
        Self {
            x: self.x + r.x,
            y: self.y + r.y,
            ..self
        }
    }

    fn inside(self, b: &BoxFragment, frames: &RefCell<Frames>) -> Self {
        let mut next = self.offset(b.content);
        next.fieldset_border = b.style.fieldset_layout.then(|| {
            let mut border = b.border_box().translate(self.x, self.y);
            if let Some(gap) = b.border_gap.as_deref() {
                border.y += gap.offset;
                border.height = (border.height - gap.offset).max(0.);
            }
            border
        });
        next.isolated |= b.style.opacity < 1.
            || !b.style.filter.is_empty()
            || !b.style.backdrop_filter.functions.is_empty()
            || b.style.will_change.backdrop_root
            || !b.style.mix_blend_mode.is_normal()
            || !b.style.clip_path.is_none();
        if !b.passes_sticky() {
            next.block = LayoutRect::new(next.x, next.y, b.content.width, b.content.height);
        }
        // Generated blocks and fieldset scrollports can have their own overflow.
        if matches!(
            b.kind,
            FragmentKind::Block | FragmentKind::AnonymousBlock | FragmentKind::InlineBlock
        ) && (b.style.overflow_not_visible() || b.style.contain.paint)
            && !(matches!(b.style.display, Display::Table | Display::InlineTable)
                && (b.style.overflow_x.user_scrollable() || b.style.overflow_y.user_scrollable()))
        {
            next.clip = Some(intersect(snapped(overflow_clip_area(b, self.x, self.y)), self.clip));
            let fieldset_port = b.kind == FragmentKind::AnonymousBlock && b.node.is_some();
            let border = self
                .fieldset_border
                .filter(|_| fieldset_port)
                .unwrap_or_else(|| b.border_box().translate(self.x, self.y));
            if let Some(round) = overflow_clip_round(b, self.x, self.y, border) {
                next.round = next.round.with(round);
            }
        }
        if let Some(area) = b.scrollable_overflow {
            // the children move by minus the scroll position; the box itself does not
            let (ox, oy) = b.scroll_offset;
            next.x -= ox;
            next.y -= oy;
            next.scroll.0 += ox - b.scroll_origin.0;
            next.scroll.1 += oy - b.scroll_origin.1;
            let padding = b.padding_box().translate(self.x, self.y);
            next.port = Some(padding);
            next.block = LayoutRect::new(
                next.x,
                next.y,
                b.content.width.max(area.right() - b.padding.right),
                b.content.height.max(area.bottom() - b.padding.bottom),
            );
            if let Some(node) = b.node {
                let id = node.index() as u32;
                let mut frames = frames.borrow_mut();
                let index = match frames.by_id.get(&id) {
                    Some(&i) => i,
                    None => {
                        let i = frames.list.len();
                        frames.list.push(FrameInfo {
                            id,
                            node,
                            parent: self.frame,
                            clip: padding,
                            content: (area.width, area.height),
                            offset: (ox, oy),
                            needed: ox != 0. || oy != 0.,
                        });
                        frames.by_id.insert(id, i);
                        i
                    }
                };
                next.frame = Some(index);
            }
        }
        if b.clamps_lines() {
            next.float_edge = Some(next.y + b.content.height);
        } else if b.contains_floats() {
            next.float_edge = None;
        }
        if b.is_transform_root() || b.style.contain.any {
            next.fixed = Holder {
                clip: next.clip,
                round: next.round,
                frame: next.frame,
                port: next.port,
                scroll: next.scroll,
                by_box: true,
            };
        }
        if b.holds_absolute() {
            next.absolute_scroll = next.scroll;
            next.absolute = next.clip;
            next.absolute_round = next.round;
            next.absolute_frame = next.frame;
            next.absolute_port = next.port;
        }
        next
    }
}

/// The area `b`'s overflow clips its contents to, in canvas coordinates with `b` placed at
/// (`x`, `y`): per axis, unbounded when visible, the `overflow-clip-margin` edge pushed out
/// by its margin for `clip`, limited to the padding box for scrollers (css-overflow-4 §3.2). A replaced
/// element is never a scroll container, so its every non-visible value clips like `clip`.
fn overflow_clip_area(b: &BoxFragment, x: f32, y: f32) -> LayoutRect {
    let replaced = b.kind == FragmentKind::Replaced;
    let margin = b.style.overflow_clip_margin;
    let edge = pattern::visual_box(b, margin.edge).translate(x, y);
    let padding = b.padding_box().translate(x, y);
    let axis = |o: Overflow, start: f32, size: f32, clip_start: f32, clip_size: f32| match o {
        Overflow::Visible => (-lhtml_css::MAX_LENGTH, 2. * lhtml_css::MAX_LENGTH),
        _ if !replaced && o != Overflow::Clip && margin.edge == VisualBox::BorderBox => (start, size),
        _ => {
            let mut lo = clip_start - margin.margin;
            let mut hi = clip_start + clip_size + margin.margin;
            if !replaced && o != Overflow::Clip {
                lo = lo.max(start);
                hi = hi.min(start + size);
            }
            (lo, (hi - lo).max(0.))
        }
    };
    let (overflow_x, overflow_y) = b.style.painted_overflow();
    let (mut ax, mut aw) = axis(overflow_x, padding.x, padding.width, edge.x, edge.width);
    let (mut ay, mut ah) = axis(overflow_y, padding.y, padding.height, edge.y, edge.height);
    // a fieldset's overflow is its anonymous content box's: its rendered legend, in the
    // border, is not clipped (HTML §15.3.13)
    if let Some(gap) = b.border_gap.as_deref() {
        let border = b.border_box().translate(x, y);
        let hole = gap.hole.translate(border.x, border.y);
        let (right, bottom) = ((ax + aw).max(hole.right()), (ay + ah).max(hole.bottom()));
        (ax, ay) = (ax.min(hole.x), ay.min(hole.y));
        (aw, ah) = (right - ax, bottom - ay);
    }
    LayoutRect::new(ax, ay, aw, ah)
}

/// `r` with each edge rounded to the nearest device pixel (a background's painted area:
/// neighbouring boxes that share a fractional edge share its rounded one, leaving no seam).
fn snapped(r: LayoutRect) -> LayoutRect {
    let (left, top) = (r.x.round(), r.y.round());
    LayoutRect::new(
        left,
        top,
        (r.right().round() - left).max(0.),
        (r.bottom().round() - top).max(0.),
    )
}

/// A rounded clip: `rect` with its corners cut by `radii`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Round {
    rect: Rect,
    radii: Radii,
}

/// Nested rounded overflow clips kept around a draw; past this many the innermost replaces
/// the deepest kept one (the others still clip by their rectangles).
const MAX_ROUNDS: usize = 8;

/// Every rounded overflow clip around what is drawn, outermost first: each one cuts what is
/// drawn, so nested rounded boxes clip along all their curves, not only the innermost.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Rounds([Option<Round>; MAX_ROUNDS]);

impl Rounds {
    /// These clips with `round` inside them.
    fn with(mut self, round: Round) -> Self {
        let slot = self.0.iter().position(Option::is_none).unwrap_or(MAX_ROUNDS - 1);
        self.0[slot] = Some(round);
        self
    }

    /// These clips and then `extra` (a shape cut inside them), as the painter keeps them.
    fn and(self, extra: Option<Round>) -> [Option<Round>; MAX_ROUNDS + 1] {
        let mut all = [None; MAX_ROUNDS + 1];
        all[..MAX_ROUNDS].copy_from_slice(&self.0);
        all[MAX_ROUNDS] = extra;
        all
    }
}

/// `radii` of a box edge moved by `by` per side (positive outwards): each radius grows or
/// shrinks by its sides' distances, never below zero, and a square corner stays square
/// (css-backgrounds-3 §5.2 for inner edges). Outwards a radius smaller than the distance
/// grows by less, as at a corner that takes nothing of its box ([`outset_radii`]).
fn edge_radii(radii: Radii, by: Sides<f32>) -> Radii {
    moved_radii(radii, by, |_| 0.)
}

/// `radii` of the edge `from` moved out by `by` per side: the outset-adjusted border radius
/// of css-borders-4 §3, for the spread of a shadow and for `overflow-clip-margin`. A radius
/// `r` smaller than the distance `d` grows by `d * (1 - (1 - r / d)^3 * (1 - c^3))`, where
/// `c` is the part of the edge its two corners cover: a full ellipse (`c` of 1) keeps its
/// shape and an almost square corner stays almost square.
fn outset_radii(from: Rect, radii: Radii, by: Sides<f32>) -> Radii {
    moved_radii(radii, by, |r| {
        (2. * (r.width / from.width).min(r.height / from.height)).min(1.)
    })
}

fn moved_radii(radii: Radii, by: Sides<f32>, coverage: impl Fn(Size) -> f32) -> Radii {
    let corner = |s: Size, dx: f32, dy: f32| {
        if s.width <= 0. || s.height <= 0. {
            return Size::default();
        }
        let square = 1. - coverage(s).powi(3);
        let grow = |r: f32, d: f32| {
            if d > 0. && r < d {
                r + d * (1. - (1. - r / d).powi(3) * square)
            } else {
                (r + d).max(0.)
            }
        };
        Size {
            width: grow(s.width, dx),
            height: grow(s.height, dy),
        }
    };
    Radii {
        top_left: corner(radii.top_left, by.left, by.top),
        top_right: corner(radii.top_right, by.right, by.top),
        bottom_right: corner(radii.bottom_right, by.right, by.bottom),
        bottom_left: corner(radii.bottom_left, by.left, by.bottom),
    }
}

/// Signed distance from each side of a box to the corresponding clip edge.
fn edge_offsets(from: Rect, to: Rect) -> Sides<f32> {
    Sides {
        top: from.y - to.y,
        left: from.x - to.x,
        right: to.x + to.width - (from.x + from.width),
        bottom: to.y + to.height - (from.y + from.height),
    }
}

/// Where stored pixels go to show oriented (EXIF `orientation`) in `area`: the
/// rectangle in local coordinates and the transform placing it, if any.
fn oriented(orientation: u8, area: LayoutRect) -> (LayoutRect, Option<[f32; 6]>) {
    let LayoutRect {
        x,
        y,
        width: w,
        height: h,
    } = area;
    let transform = match orientation {
        2 => Some([-1., 0., 0., 1., x + w, y]),
        3 => Some([-1., 0., 0., -1., x + w, y + h]),
        4 => Some([1., 0., 0., -1., x, y + h]),
        5 => Some([0., 1., 1., 0., x, y]),
        6 => Some([0., 1., -1., 0., x + w, y]),
        7 => Some([0., -1., -1., 0., x + w, y + h]),
        8 => Some([0., -1., 1., 0., x, y + h]),
        _ => None,
    };
    let bounds = match orientation {
        2..=4 => LayoutRect::new(0., 0., w, h),
        5..=8 => LayoutRect::new(0., 0., h, w),
        _ => area,
    };
    (bounds, transform)
}

/// The rounded edge [`overflow_clip_area`] cuts its corners along when `b` has a
/// border-radius and clips on both axes (css-overflow-4 §3.2, css-backgrounds-3 §5.3).
/// A fieldset scrollport uses the fieldset's border box for the outer curve.
fn overflow_clip_round(b: &BoxFragment, x: f32, y: f32, border_box: LayoutRect) -> Option<Round> {
    if b.style.painted_overflow().0 == Overflow::Visible || b.style.painted_overflow().1 == Overflow::Visible {
        return None;
    }
    let border_box = rect(border_box);
    let outer = radii(&b.style, &border_box)?;
    // Spread from the padding curve to the actual, possibly clamped clip edge.
    let padding = rect(b.padding_box().translate(x, y));
    let inner = edge_radii(outer, edge_offsets(border_box, padding));
    let area = rect(overflow_clip_area(b, x, y));
    // css-overflow-4 §3.2: the clip edge's corners are shaped as an outer box-shadow
    // spread by the same offset
    let radii = outset_radii(padding, inner, edge_offsets(padding, area));
    (!radii.is_zero()).then_some(Round { rect: area, radii })
}

// An inset can put a corner's center beyond the opposite edge. Extend
// square edges so the drawer won't scale the curve down, then clip back
// to the actual painting area.
/// A table's background and borders belong to the table box, not to the
/// captions stacked above and below it (CSS 2.2 §17.4): the same fragment
/// with its content box narrowed to the rows between them.
fn table_without_captions(b: &BoxFragment) -> Option<BoxFragment> {
    if !matches!(b.style.display, Display::Table | Display::InlineTable) {
        return None;
    }
    let (mut top, mut bottom) = (0f32, b.content.height);
    let mut any = false;
    for child in b.children.iter() {
        let Fragment::Box(c) = child else { continue };
        if c.style.display != Display::TableCaption {
            continue;
        }
        any = true;
        let m = c.margin_box();
        // Captions lie outside the table's padding and border.
        if c.style.caption_bottom {
            bottom = bottom.min(m.y - b.padding.bottom - b.border.bottom);
        } else {
            top = top.max(m.y + m.height + b.padding.top + b.border.top);
        }
    }
    if !any {
        return None;
    }
    let mut grid = b.clone();
    grid.content.y += top;
    grid.content.height = (bottom - top).max(0.);
    Some(grid)
}

/// A cell that a row's or column's background shows behind.
#[derive(Clone, Copy)]
struct Cell<'a> {
    /// The part of the background that shows there.
    slot: LayoutRect,
    cell: &'a BoxFragment,
    /// Where the cell's coordinates start.
    x: f32,
    y: f32,
}

impl<'a> Cell<'a> {
    fn new(cell: &'a BoxFragment, collapsed: bool) -> Self {
        // Collapsed grid lines run through the middle of the winning borders.
        let slot = if collapsed {
            let p = cell.padding_box();
            LayoutRect::new(
                p.x - cell.border.left * 0.5,
                p.y - cell.border.top * 0.5,
                p.width + cell.border.horizontal() * 0.5,
                p.height + cell.border.vertical() * 0.5,
            )
        } else {
            cell.border_box()
        };
        Cell {
            slot,
            cell,
            x: 0.,
            y: 0.,
        }
    }

    fn translate(self, dx: f32, dy: f32) -> Self {
        Cell {
            slot: self.slot.translate(dx, dy),
            x: self.x + dx,
            y: self.y + dy,
            ..self
        }
    }
}

/// The cells a row's or row group's background shows behind, in the coordinates of the
/// track's parent: with separated borders the spacing between them shows the
/// table's background instead (CSS 2.2 §17.6.1). `None` for every other box.
/// A transformed row takes its cells away, not the group's background behind them. A float
/// or an absolutely positioned box is a block, whatever its `display` says (§9.7).
fn track_cells(b: &BoxFragment) -> Option<Vec<Cell<'_>>> {
    let row = b.style.display == Display::TableRow;
    let group = matches!(
        b.style.display,
        Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup
    );
    let block = b.style.float != Float::None || b.style.position.is_absolute();
    let collapsed = b.style.border_collapse == BorderCollapse::Collapse;
    if block || !(row || group && !collapsed) {
        return None;
    }
    // CSS Tables 3 §4.1. A row's background is positioned in the row's
    // box and painted behind each cell that originates there, including
    // the portion of a spanning cell that extends into a later row.
    let mut cells = Vec::new();
    let (x, y) = (b.content.x, b.content.y);
    for child in b.children.iter() {
        let Fragment::Box(c) = child else { continue };
        if c.style.display == Display::TableCell {
            cells.push(Cell::new(c, collapsed).translate(x, y));
        } else if group && c.style.display == Display::TableRow {
            cells.extend(c.children.iter().filter_map(|child| match child {
                Fragment::Box(cell) if cell.style.display == Display::TableCell => {
                    Some(Cell::new(cell, false).translate(x + c.content.x, y + c.content.y))
                }
                _ => None,
            }));
        }
    }
    Some(cells)
}

/// The cells that start in a column or column group track, in the coordinates
/// of the table grid box. For collapsed borders the grid box ends in the middle
/// of the winning borders; for separate borders it is each cell's border box.
fn column_cells(siblings: &[Fragment], track: LayoutRect, collapsed: bool, rtl: bool) -> Vec<Cell<'_>> {
    fn collect<'a>(
        children: &'a [Fragment],
        offset: (f32, f32),
        track: LayoutRect,
        collapsed: bool,
        rtl: bool,
        out: &mut Vec<Cell<'a>>,
    ) {
        for child in children {
            let Fragment::Box(c) = child else { continue };
            match c.style.display {
                Display::TableCell => {
                    let cell = Cell::new(c, collapsed).translate(offset.0, offset.1);
                    let slot = cell.slot;
                    let starts_in = if rtl {
                        slot.right() > track.x + 0.5 && slot.right() <= track.right() + 0.5
                    } else {
                        slot.x >= track.x - 0.5 && slot.x < track.right() - 0.5
                    };
                    if starts_in {
                        out.push(cell);
                    }
                }
                Display::TableRow | Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup => {
                    collect(
                        &c.children,
                        (offset.0 + c.content.x, offset.1 + c.content.y),
                        track,
                        collapsed,
                        rtl,
                        out,
                    );
                }
                _ => {}
            }
        }
    }
    let mut cells = Vec::new();
    collect(siblings, (0., 0.), track, collapsed, rtl, &mut cells);
    cells
}

fn background_shape(mut rect: Rect, r: Radii) -> Rect {
    let left = r.top_left.width.max(r.bottom_left.width);
    let right = r.top_right.width.max(r.bottom_right.width);
    let top = r.top_left.height.max(r.top_right.height);
    let bottom = r.bottom_left.height.max(r.bottom_right.height);
    if right == 0. {
        rect.width = rect.width.max(left);
    } else if left == 0. && right > rect.width {
        rect.x -= right - rect.width;
        rect.width = right;
    }
    if bottom == 0. {
        rect.height = rect.height.max(top);
    } else if top == 0. && bottom > rect.height {
        rect.y -= bottom - rect.height;
        rect.height = bottom;
    }
    rect
}

/// Error function (Abramowitz and Stegun 7.1.26, error under 1.5e-7).
fn erf(x: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let poly = t * (0.254_829_6 + t * (-0.284_496_7 + t * (1.421_413_7 + t * (-1.453_152 + t * 1.061_405_4))));
    (1.0 - poly * (-x * x).exp()).copysign(x)
}

/// Share of a 1-D Gaussian (deviation `sigma`) blur of the span `lo..hi` covering `at`.
fn blurred_span(at: f32, lo: f32, hi: f32, sigma: f32) -> f32 {
    let k = std::f32::consts::SQRT_2 * sigma;
    0.5 * (erf((hi - at) / k) - erf((lo - at) / k))
}

/// Cell edges along one axis for a blurred span `lo..hi` within `from..to`: cells of at most
/// one pixel across each blur ramp (three deviations either side of an edge, widened inwards
/// by `curve`, the corner radius along this axis), one piece between the ramps and outside them.
fn blur_breaks(lo: f32, hi: f32, reach: f32, curve: f32, from: f32, to: f32) -> Vec<f32> {
    let span = 2.0 * reach + curve;
    // One pixel, coarser past 64 cells a ramp, finer when the ramp is under a pixel.
    let step = (span / 64.0).max(1.0).min(span);
    // Cells wider than a pixel end on whole pixels: at a whole scale no pixel is then blended by
    // two of them, and a drawer can take them as one picture (lhtml_display_list's
    // `prepare_for_draw`) unless the box is very large for its number of cells.
    let whole = |at: f32| if step > 1.0 { at.round() } else { at };
    let mut edges = vec![from, to];
    for (start, end) in [(lo - reach, lo + reach + curve), (hi - reach - curve, hi + reach)] {
        // A small step can round away at large coordinates. Bound the ramp by its sample count.
        for i in 0..64 {
            let at = start + i as f32 * step;
            if at >= end {
                break;
            }
            edges.push(whole(at));
        }
        edges.push(whole(end));
    }
    edges.retain(|e| (from..=to).contains(e));
    edges.sort_by(f32::total_cmp);
    edges.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
    edges
}

/// The left and right edges of the rounded rectangle `shape` (radii `r`) at height `y`.
fn rounded_span(shape: Rect, r: Radii, y: f32) -> (f32, f32) {
    let inset = |c: Size, dy: f32| {
        // `dy`: how far into the corner's height `y` lies from its centre outwards.
        if c.width <= 0. || c.height <= 0. || dy <= 0. {
            0.
        } else {
            let t = (dy / c.height).min(1.);
            c.width * (1. - (1. - t * t).sqrt())
        }
    };
    let (top, bottom) = (shape.y, shape.y + shape.height);
    let left =
        inset(r.top_left, r.top_left.height - (y - top)).max(inset(r.bottom_left, y - (bottom - r.bottom_left.height)));
    let right = inset(r.top_right, r.top_right.height - (y - top))
        .max(inset(r.bottom_right, y - (bottom - r.bottom_right.height)));
    (shape.x + left, shape.x + shape.width - right)
}

/// Pieces each rounded part of the shape's height is cut into, to integrate the blur over it.
const SHADOW_SLICES: usize = 12;

/// Share of the Gaussian (deviation `sigma`) blur of `shape` rounded by `radii` covering
/// the point `(x, y)`: exact along the straight height, sliced across the corners (so no
/// mass is lost far inside a large shape).
fn blurred_cover(x: f32, y: f32, shape: Rect, radii: Option<Radii>, sigma: f32) -> f32 {
    let (top, bottom) = (shape.y, shape.y + shape.height);
    let Some(r) = radii else {
        return blurred_span(x, shape.x, shape.x + shape.width, sigma) * blurred_span(y, top, bottom, sigma);
    };
    let (lo, hi) = (top, bottom);
    if lo >= hi || (y - hi) > 4. * sigma || (lo - y) > 4. * sigma {
        return 0.;
    }
    let upper = top + r.top_left.height.max(r.top_right.height);
    let lower = bottom - r.bottom_left.height.max(r.bottom_right.height);
    let mut cuts = [lo, hi, upper.clamp(lo, hi), lower.clamp(lo, hi)];
    cuts.sort_by(f32::total_cmp);
    let mut cover = 0.;
    for piece in cuts.windows(2).filter(|w| w[1] > w[0]) {
        let (a, b) = (piece[0], piece[1]);
        let straight = a >= upper && b <= lower;
        let n = if straight { 1 } else { SHADOW_SLICES };
        for i in 0..n {
            let (s0, s1) = (
                a + (b - a) * i as f32 / n as f32,
                a + (b - a) * (i + 1) as f32 / n as f32,
            );
            let (l, rt) = rounded_span(shape, r, (s0 + s1) / 2.);
            if rt > l {
                cover += blurred_span(y, s0, s1, sigma) * blurred_span(x, l, rt, sigma);
            }
        }
    }
    cover
}

/// A shadow `shape` (rounded by `radii`) blurred as css-backgrounds-3 §7.2 asks (a Gaussian
/// with a deviation of half the blur radius), as non-overlapping rectangles each of one alpha
/// within `region`. `inset` paints the complement (a hole in a shadow filling `region`).
fn blurred_shadow(
    shape: Rect,
    radii: Option<Radii>,
    blur: f32,
    region: Rect,
    inset: bool,
    alpha: u8,
) -> Vec<(Rect, u8)> {
    let sigma = blur / 2.0;
    let reach = 3.0 * sigma;
    let r = radii.unwrap_or_default();
    let curve_x = [r.top_left, r.top_right, r.bottom_left, r.bottom_right]
        .iter()
        .map(|c| c.width)
        .fold(0., f32::max);
    let curve_y = [r.top_left, r.top_right, r.bottom_left, r.bottom_right]
        .iter()
        .map(|c| c.height)
        .fold(0., f32::max);
    let xs = blur_breaks(
        shape.x,
        shape.x + shape.width,
        reach,
        curve_x,
        region.x,
        region.x + region.width,
    );
    let ys = blur_breaks(
        shape.y,
        shape.y + shape.height,
        reach,
        curve_y,
        region.y,
        region.y + region.height,
    );
    let mut out = Vec::new();
    for row in ys.windows(2) {
        let my = (row[0] + row[1]) / 2.0;
        // Runs of equal alpha along the row are merged into one rectangle.
        let mut run: Option<(f32, f32, u8)> = None;
        let flush = |run: Option<(f32, f32, u8)>, out: &mut Vec<(Rect, u8)>| {
            if let Some((x0, x1, a)) = run.filter(|r| r.2 > 0) {
                out.push((Rect::new(x0, row[0], x1 - x0, row[1] - row[0]), a));
            }
        };
        for col in xs.windows(2) {
            let f = blurred_cover((col[0] + col[1]) / 2.0, my, shape, radii, sigma);
            let cover = if inset { 1.0 - f } else { f };
            let a = (f32::from(alpha) * cover.clamp(0.0, 1.0)).round() as u8;
            match run {
                Some((x0, _, ra)) if ra == a => run = Some((x0, col[1], a)),
                _ => {
                    flush(run, &mut out);
                    run = Some((col[0], col[1], a));
                }
            }
        }
        flush(run, &mut out);
    }
    out
}

/// The padding box's radii: `radii` (of `border_box`) moved in by the border widths.
fn padding_radii(border_box: Rect, padding: Rect, radii: Radii) -> Radii {
    let widths = Sides {
        top: border_box.y - padding.y,
        right: (padding.x + padding.width) - (border_box.x + border_box.width),
        bottom: (padding.y + padding.height) - (border_box.y + border_box.height),
        left: border_box.x - padding.x,
    };
    edge_radii(radii, widths)
}

/// Whether `cell` misses every corner area (radius-sized box) of the rounded `area`.
fn clear_of_corners(cell: Rect, area: Rect, r: Radii) -> bool {
    let corners = [
        Rect::new(area.x, area.y, r.top_left.width, r.top_left.height),
        Rect::new(
            area.x + area.width - r.top_right.width,
            area.y,
            r.top_right.width,
            r.top_right.height,
        ),
        Rect::new(
            area.x + area.width - r.bottom_right.width,
            area.y + area.height - r.bottom_right.height,
            r.bottom_right.width,
            r.bottom_right.height,
        ),
        Rect::new(
            area.x,
            area.y + area.height - r.bottom_left.height,
            r.bottom_left.width,
            r.bottom_left.height,
        ),
    ];
    corners.iter().all(|c| {
        c.width <= 0.
            || c.height <= 0.
            || cell.x >= c.x + c.width
            || cell.x + cell.width <= c.x
            || cell.y >= c.y + c.height
            || cell.y + cell.height <= c.y
    })
}

fn moved(r: Rect, dx: f32, dy: f32) -> Rect {
    Rect::new(r.x + dx, r.y + dy, r.width, r.height)
}

/// `r` grown by `by` on every side (shrunk when negative, never below empty).
fn grown(r: Rect, by: f32) -> Rect {
    let width = (r.width + 2.0 * by).max(0.0);
    let height = (r.height + 2.0 * by).max(0.0);
    Rect::new(
        r.x - by + (r.width + 2.0 * by - width) / 2.0,
        r.y - by + (r.height + 2.0 * by - height) / 2.0,
        width,
        height,
    )
}

/// The edge a shadow is made of, moved by its offset and grown by `by`, with its corners.
fn shadow_shape(
    edge: Rect,
    radii: Option<Radii>,
    layer: &lhtml_css::values::ComputedBoxShadow,
    by: f32,
) -> (Rect, Option<Radii>) {
    (
        grown(moved(edge, layer.x, layer.y), by),
        radii.map(|r| outset_radii(edge, r, Sides::all(by))),
    )
}

/// The parts of `area` outside `hole`, as at most four rectangles (top and bottom
/// bands, then the left and right of the middle).
fn outside(area: Rect, hole: Rect) -> Vec<Rect> {
    let (ax1, ay1) = (area.x + area.width, area.y + area.height);
    let hx0 = hole.x.clamp(area.x, ax1);
    let hy0 = hole.y.clamp(area.y, ay1);
    let hx1 = (hole.x + hole.width).clamp(area.x, ax1);
    let hy1 = (hole.y + hole.height).clamp(area.y, ay1);
    if hx1 <= hx0 || hy1 <= hy0 {
        return if area.width > 0.0 && area.height > 0.0 {
            vec![area]
        } else {
            Vec::new()
        };
    }
    [
        Rect::new(area.x, area.y, area.width, hy0 - area.y),
        Rect::new(area.x, hy1, area.width, ay1 - hy1),
        Rect::new(area.x, hy0, hx0 - area.x, hy1 - hy0),
        Rect::new(hx1, hy0, ax1 - hx1, hy1 - hy0),
    ]
    .into_iter()
    .filter(|r| r.width > 0.0 && r.height > 0.0)
    .collect()
}

fn intersect(area: LayoutRect, clip: Option<LayoutRect>) -> LayoutRect {
    let Some(outer) = clip else { return area };
    let x = area.x.max(outer.x);
    let y = area.y.max(outer.y);
    LayoutRect::new(
        x,
        y,
        (area.right().min(outer.right()) - x).max(0.0),
        (area.bottom().min(outer.bottom()) - y).max(0.0),
    )
}

fn fitted(image: &ImageInfo, area: (f32, f32), cover: bool) -> (f32, f32) {
    let (w, h) = area;
    let Some(r) = image.svg.map_or(Some(image.width / image.height), |s| s.ratio) else {
        return area;
    };
    if (w > h * r) ^ cover { (h * r, h) } else { (w, w / r) }
}

/// The tile size in `area`; a raster tile that fills it takes `pixels`, its size between
/// device-pixel-snapped edges.
fn tile_size(image: &ImageInfo, style: &ComputedValues, i: usize, area: (f32, f32), pixels: (f32, f32)) -> (f32, f32) {
    let (w, h) = area;
    let ratio = image.svg.map_or(Some(image.width / image.height), |s| s.ratio);
    let density = match style.background_image.at(i) {
        Some(BackgroundSource::Image(_, d) | BackgroundSource::Fallbacks { density: d, .. }) => *d,
        _ => 1.,
    };
    let (nw, nh) = image
        .svg
        .map_or((image.width / density, image.height / density), |s| s.resolve(area));
    let (mut x, mut y) = match *style.background_size.at(i) {
        BackgroundSize::Contain => fitted(image, area, false),
        BackgroundSize::Cover => fitted(image, area, true),
        BackgroundSize::Explicit([x, y]) => match (x.resolve(Some(w)), y.resolve(Some(h))) {
            (Some(x), Some(y)) => (x, y),
            (Some(x), None) => (x, ratio.map_or(nh, |r| x / r)),
            (None, Some(y)) => (ratio.map_or(nw, |r| y * r), y),
            // css-images-3 §4.1 and §4.3: a percentage on an SVG's root is no natural
            // size, so it leaves the tile as wide or high as the area; it does not scale it.
            (None, None) => (nw, nh),
        },
    };
    let repeat = *style.background_repeat.at(i);
    let round = |area: f32, tile: f32| area / (area / tile).round().max(1.);
    if x > 0. && y > 0. {
        if repeat.x == RepeatMode::Round {
            x = round(w, x)
        }
        if repeat.y == RepeatMode::Round {
            y = round(h, y)
        }
        if let BackgroundSize::Explicit([a, b]) = *style.background_size.at(i)
            && let Some(r) = ratio
        {
            if repeat.x == RepeatMode::Round && repeat.y != RepeatMode::Round && b.is_auto() {
                y = x / r
            }
            if repeat.y == RepeatMode::Round && repeat.x != RepeatMode::Round && a.is_auto() {
                x = y * r
            }
        }
        // Snap a raster tile to the device grid when it fills the positioning
        // area, and keep a positive repeating tile at least one pixel wide.
        if image.svg.is_none() {
            let snap = |tile: f32, area: f32, pixels: f32| {
                if (tile - area).abs() < 0.001 {
                    pixels.max(1.)
                } else {
                    tile.max(1.)
                }
            };
            x = snap(x, w, pixels.0);
            y = snap(y, h, pixels.1);
        } else {
            // Repeated vector tiles under a pixel draw nothing apart: they stay one
            // pixel wide, like raster tiles, so a tiny size cannot flood the list.
            if repeat.x != RepeatMode::NoRepeat {
                x = x.max(1.);
            }
            if repeat.y != RepeatMode::NoRepeat {
                y = y.max(1.);
            }
        }
    }
    (x, y)
}

/// CSS Fragmentation 3 §5.4: with box-decoration-break: slice, the box
/// casts one shadow before breaking across lines or columns. Layout has
/// already removed the borders at internal breaks.
#[derive(Default)]
struct ShadowStrip {
    extent: f32,
    painted: f32,
    start_border: f32,
    end_border: f32,
}

impl ShadowStrip {
    fn include(&mut self, b: &BoxFragment, space: Space) {
        let border = snapped(b.border_box().translate(space.x, space.y));
        let padding = snapped(b.padding_box().translate(space.x, space.y));
        if b.kind == FragmentKind::Block {
            self.extent += border.height;
            self.start_border += padding.y - border.y;
            self.end_border += border.bottom() - padding.bottom();
        } else {
            self.extent += border.width;
            self.start_border += padding.x - border.x;
            self.end_border += border.right() - padding.right();
        }
    }

    fn slice(&mut self, b: &BoxFragment, border: &mut Rect, padding: &mut Rect, clip: &mut Option<LayoutRect>) {
        let block = b.kind == FragmentKind::Block;
        let (origin, size, inner, inner_size) = if block {
            (&mut border.y, &mut border.height, &mut padding.y, &mut padding.height)
        } else {
            (&mut border.x, &mut border.width, &mut padding.x, &mut padding.width)
        };
        if self.extent <= *size || self.extent > lhtml_css::MAX_LENGTH {
            return;
        }
        let before = self.painted;
        self.painted += *size;
        let after = self.extent - self.painted;
        // RTL reverses inline pieces. Column fragments still run top to bottom.
        let (before, after) = if !block && b.style.direction == lhtml_css::properties::Direction::Rtl {
            (after, before)
        } else {
            (before, after)
        };
        // Cut only at internal breaks. Leave both outer ends free to overflow.
        let start = if before > 0. { *origin } else { -UNBOUNDED };
        let end = if after > 0. { *origin + *size } else { UNBOUNDED };
        let length = (end - start).max(0.);
        let slice = if block {
            LayoutRect::new(-UNBOUNDED, start, 2. * UNBOUNDED, length)
        } else {
            LayoutRect::new(start, -UNBOUNDED, length, 2. * UNBOUNDED)
        };
        *clip = Some(intersect(slice, *clip));
        *origin -= before;
        *size = self.extent;
        *inner = *origin + self.start_border;
        *inner_size = (self.extent - self.start_border - self.end_border).max(0.);
    }
}

/// A `line-clamp` container's floats are cut off at its block-end content edge, and only
/// there (css-overflow-4 §4).
fn float_clip(b: &BoxFragment, space: Space) -> Space {
    let Some(edge) = space.float_edge.filter(|_| b.style.float != Float::None) else {
        return space;
    };
    let area = LayoutRect::new(-UNBOUNDED, -UNBOUNDED, 2. * UNBOUNDED, edge.round() + UNBOUNDED);
    Space {
        clip: Some(intersect(area, space.clip)),
        ..space
    }
}

/// `clip` on an absolutely positioned box (CSS 2.2 §11.1.2): it and its descendants are
/// clipped to the rectangle its edges give from the border box's top left, an `auto`
/// edge staying at the border edge.
fn clip_rect(b: &BoxFragment, space: Space) -> Space {
    let Some([top, right, bottom, left]) = b.style.clip else {
        return space;
    };
    if !matches!(b.style.position, Position::Absolute | Position::Fixed) {
        return space;
    }
    let border = b.border_box().translate(space.x, space.y);
    let x = border.x + left.unwrap_or(0.);
    let y = border.y + top.unwrap_or(0.);
    let area = LayoutRect::new(
        x,
        y,
        (border.x + right.unwrap_or(border.width) - x).max(0.),
        (border.y + bottom.unwrap_or(border.height) - y).max(0.),
    );
    space.cut(&ShapeClip::area(area))
}

fn geometry_box(b: &BoxFragment, x: f32, y: f32, geometry: GeometryBox) -> LayoutRect {
    let r = match geometry {
        GeometryBox::ContentBox => b.content,
        GeometryBox::PaddingBox => b.padding_box(),
        GeometryBox::BorderBox => b.border_box(),
        GeometryBox::MarginBox => {
            // Layout gives an over-constrained box the rest of the line as its margin
            // (CSS 2.2 §10.3.3); the margin box here is the one the style asks for.
            let asked = |v: ComputedLengthOrAuto, used: f32| match v {
                ComputedLengthOrAuto::Length(ComputedLength::Px(px)) => px,
                _ => used,
            };
            let (r, s) = (b.margin_box(), &b.style);
            let left = asked(s.margin_left, b.margin.left);
            let right = asked(s.margin_right, b.margin.right);
            LayoutRect::new(
                r.x + b.margin.left - left,
                r.y,
                r.width - b.margin.left - b.margin.right + left + right,
                r.height,
            )
        }
        GeometryBox::HalfBorderBox => {
            let (r, half) = (b.border_box(), 0.5);
            LayoutRect::new(
                r.x + b.border.left * half,
                r.y + b.border.top * half,
                r.width - b.border.horizontal() * half,
                r.height - b.border.vertical() * half,
            )
        }
    };
    r.translate(x, y)
}

fn scale_radii(mut radii: Radii, box_: &Rect) -> Radii {
    let ratio = |length: f32, sum: f32| if sum > 0.0 { length / sum } else { f32::INFINITY };
    let f = [
        ratio(box_.width, radii.top_left.width + radii.top_right.width),
        ratio(box_.width, radii.bottom_left.width + radii.bottom_right.width),
        ratio(box_.height, radii.top_left.height + radii.bottom_left.height),
        ratio(box_.height, radii.top_right.height + radii.bottom_right.height),
    ]
    .into_iter()
    .fold(f32::INFINITY, f32::min);
    if f < 1.0 {
        for s in [
            &mut radii.top_left,
            &mut radii.top_right,
            &mut radii.bottom_right,
            &mut radii.bottom_left,
        ] {
            s.width *= f;
            s.height *= f;
        }
    }
    radii
}

/// A polygon on the canvas.
struct Polygon {
    points: Vec<Point>,
    rule: lhtml_display_list::FillRule,
}

/// What a basic shape leaves of a box: `area`, cut by the rounded clip and the polygon. For a
/// polygon `area` is its upright limits.
struct ShapeClip {
    area: LayoutRect,
    round: Option<Round>,
    polygon: Option<Polygon>,
}

/// What [`Painter::begin_cut`] started.
enum Cut {
    /// Nothing: a clip in the space does it.
    Clip,
    /// A polygon for the hits, with the one around it, and maybe a group in the list.
    Polygon { outer: Option<u32>, group: bool },
}

impl ShapeClip {
    fn area(area: LayoutRect) -> Self {
        ShapeClip {
            area,
            round: None,
            polygon: None,
        }
    }
}

fn resolve_radius(radius: ShapeRadius, closest: f32, farthest: f32, percent_basis: f32) -> f32 {
    match radius {
        ShapeRadius::ClosestSide => closest.max(0.),
        ShapeRadius::FarthestSide => farthest.max(0.),
        ShapeRadius::Length(v) => v.resolve(Some(percent_basis)).max(0.),
    }
}

fn resolve_clip_shape(refer: LayoutRect, shape: Option<&BasicShape>) -> ShapeClip {
    let empty = || ShapeClip::area(LayoutRect::new(refer.x, refer.y, 0., 0.));
    let Some(shape) = shape else {
        return ShapeClip::area(refer);
    };
    match shape {
        BasicShape::Inset { edges, round } => {
            let [top, right, bottom, left] = *edges;
            let x = refer.x + left.resolve(Some(refer.width));
            let y = refer.y + top.resolve(Some(refer.height));
            let area = LayoutRect::new(
                x,
                y,
                (refer.right() - right.resolve(Some(refer.width)) - x).max(0.),
                (refer.bottom() - bottom.resolve(Some(refer.height)) - y).max(0.),
            );
            let round = round.and_then(|corners| {
                let corner = |[hx, hy]: [lhtml_css::values::ComputedLength; 2]| Size {
                    width: hx.resolve(Some(area.width)).max(0.),
                    height: hy.resolve(Some(area.height)).max(0.),
                };
                let radii = Radii {
                    top_left: corner(corners[0]),
                    top_right: corner(corners[1]),
                    bottom_right: corner(corners[2]),
                    bottom_left: corner(corners[3]),
                };
                if radii.is_zero() {
                    return None;
                }
                Some(Round {
                    rect: rect(area),
                    radii: scale_radii(radii, &rect(area)),
                })
            });
            ShapeClip {
                area,
                round,
                polygon: None,
            }
        }
        BasicShape::Circle { radius, position } => {
            let cx = refer.x + position[0].resolve(Some(refer.width));
            let cy = refer.y + position[1].resolve(Some(refer.height));
            let closest = (cx - refer.x)
                .abs()
                .min((refer.right() - cx).abs())
                .min((cy - refer.y).abs())
                .min((refer.bottom() - cy).abs());
            let farthest = (cx - refer.x)
                .abs()
                .max((refer.right() - cx).abs())
                .max((cy - refer.y).abs())
                .max((refer.bottom() - cy).abs());
            let basis = (refer.width * refer.width + refer.height * refer.height).sqrt() / std::f32::consts::SQRT_2;
            let r = resolve_radius(*radius, closest, farthest, basis);
            if r <= 0. {
                return empty();
            }
            let area = LayoutRect::new(cx - r, cy - r, 2. * r, 2. * r);
            let radii = Radii {
                top_left: Size { width: r, height: r },
                top_right: Size { width: r, height: r },
                bottom_right: Size { width: r, height: r },
                bottom_left: Size { width: r, height: r },
            };
            ShapeClip {
                area,
                round: Some(Round {
                    rect: rect(area),
                    radii,
                }),
                polygon: None,
            }
        }
        BasicShape::Ellipse { rx, ry, position } => {
            let cx = refer.x + position[0].resolve(Some(refer.width));
            let cy = refer.y + position[1].resolve(Some(refer.height));
            let closest_x = (cx - refer.x).abs().min((refer.right() - cx).abs());
            let closest_y = (cy - refer.y).abs().min((refer.bottom() - cy).abs());
            let farthest_x = (cx - refer.x).abs().max((refer.right() - cx).abs());
            let farthest_y = (cy - refer.y).abs().max((refer.bottom() - cy).abs());
            let rx = resolve_radius(*rx, closest_x, farthest_x, refer.width);
            let ry = resolve_radius(*ry, closest_y, farthest_y, refer.height);
            if rx <= 0. || ry <= 0. {
                return empty();
            }
            let area = LayoutRect::new(cx - rx, cy - ry, 2. * rx, 2. * ry);
            let radii = Radii {
                top_left: Size { width: rx, height: ry },
                top_right: Size { width: rx, height: ry },
                bottom_right: Size { width: rx, height: ry },
                bottom_left: Size { width: rx, height: ry },
            };
            ShapeClip {
                area,
                round: Some(Round {
                    rect: rect(area),
                    radii,
                }),
                polygon: None,
            }
        }
        BasicShape::Polygon { fill, points } => {
            let points: Vec<Point> = points
                .iter()
                .map(|[x, y]| Point {
                    x: px(refer.x + x.resolve(Some(refer.width))),
                    y: px(refer.y + y.resolve(Some(refer.height))),
                })
                .collect();
            let limits = |of: fn(&Point) -> f32| {
                points
                    .iter()
                    .map(of)
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
            };
            let ((left, right), (top, bottom)) = (limits(|p| p.x), limits(|p| p.y));
            ShapeClip {
                area: LayoutRect::new(left, top, right - left, bottom - top),
                round: None,
                polygon: Some(Polygon {
                    points,
                    rule: match fill {
                        FillRule::NonZero => lhtml_display_list::FillRule::NonZero,
                        FillRule::EvenOdd => lhtml_display_list::FillRule::EvenOdd,
                    },
                }),
            }
        }
    }
}

/// `clip-path` on an HTML box (css-masking-1 §5): it, its decorations and its descendants
/// (positioned ones too) are clipped to the shape against the reference box.
fn clip_path(b: &BoxFragment, space: Space) -> Option<ShapeClip> {
    let ClipPath::Clip { geometry, shape } = &b.style.clip_path else {
        return None;
    };
    let area = geometry_box(b, space.x, space.y, *geometry);
    let mut clip = resolve_clip_shape(area, shape.as_ref());
    // A geometry box on its own includes its corner shaping (css-masking-1 §5.1).
    if shape.is_none() {
        let border = rect(b.border_box().translate(space.x, space.y));
        if let Some(outer) = radii(&b.style, &border) {
            let rect = rect(area);
            let radii = outset_radii(border, outer, edge_offsets(border, rect));
            clip.round = (!radii.is_zero()).then_some(Round { rect, radii });
        }
    }
    Some(clip)
}

/// CSS 2.2 Appendix E, steps 3, 8 and 9. Walk lines as well as blocks to keep tree
/// order across their boundaries. A positioned box with auto z-index and an
/// atomic inline both leave their positioned descendants in this context.
/// A true stacking context collects its own descendants when it paints.
fn collect_layers<'a>(
    children: &'a [Fragment],
    space: Space,
    layers: &mut Vec<(&'a BoxFragment, Space)>,
    outlines: &mut Vec<(&'a BoxFragment, Space)>,
    scrollers: &mut Vec<(&'a BoxFragment, Space)>,
    frames: &RefCell<Frames>,
    strips: &mut HashMap<NodeId, ShadowStrip>,
) {
    let mut stack = vec![(children.iter(), space)];
    while let Some((siblings, origin)) = stack.last_mut() {
        let Some(child) = siblings.next() else {
            stack.pop();
            continue;
        };
        let space = *origin;
        match child {
            Fragment::Box(b) => {
                if matches!(b.kind, FragmentKind::Inline | FragmentKind::Block)
                    && !b.style.box_shadow.is_empty()
                    && !b.style.box_decoration_clone
                    && let Some(node) = b.node
                {
                    strips.entry(node).or_default().include(b, space);
                }
                let space = match b.style.position {
                    Position::Absolute => Space {
                        clip: space.absolute,
                        round: space.absolute_round,
                        frame: space.absolute_frame,
                        port: space.absolute_port,
                        ..space.scrolled(space.absolute_scroll)
                    },
                    Position::Fixed => Space {
                        clip: space.fixed.clip,
                        round: space.fixed.round,
                        frame: space.fixed.frame,
                        port: space.fixed.port,
                        ..space.scrolled(space.fixed.scroll)
                    },
                    _ => space,
                };
                let space = float_clip(b, clip_rect(b, space));
                if deferred(b) {
                    layers.push((b, space));
                }
                if !makes_stacking_context(b) {
                    if b.style.outline_width > 0.
                        && b.style.outline_style != lhtml_css::properties::OutlineStyle::Line(CssBorderStyle::None)
                    {
                        outlines.push((b, space));
                    }
                    if b.scrollable_overflow.is_some() {
                        scrollers.push((b, space));
                    }
                    stack.push((b.children.iter(), space.inside(b, frames)));
                }
            }
            Fragment::Line(line) => stack.push((line.children.iter(), space.offset(line.rect))),
            Fragment::Text(_) => {}
        }
    }
}

struct Painter<'a> {
    text: &'a dyn TextSystem,
    /// What was painted where.
    recorder: hits::Recorder,
    list: DisplayList,
    backgrounds: &'a [Option<ImageInfo>],
    background_indices: HashMap<usize, ImageIndex>,
    shadow_strips: HashMap<NodeId, ShadowStrip>,
    gradient_budget: usize,
    // While tessellating border-area for an image, collect the stroke geometry
    // instead of emitting solid-color draws.
    stroke_clips: Option<Vec<(Rect, Option<Radii>)>>,
    /// `background-blend-mode` for a layer that is not one opaque colour: blend
    /// each of its pixels with this box's own backdrop, never the page behind it.
    blend_layer: Option<(MixBlendMode, Color)>,
    fonts: HashMap<(FontId, bool), Option<FontIndex>>,
    canvas_node: Option<NodeId>,
    /// At most one rectangular clip is open, even for deeply nested scrollers.
    clip: Option<LayoutRect>,
    /// The rounded clips open inside `clip`, and how many pushes the open clip took.
    rounds: [Option<Round>; MAX_ROUNDS + 1],
    clip_depth: usize,
    /// The rounded overflow clips of the space being drawn ([`Space::round`]).
    round: Rounds,
    /// The points of all the polygons so far.
    points: usize,
    /// The scroll frames met, those open (outermost first), how many of them a sticky
    /// box being drawn keeps open, and the frame of what is being drawn.
    frames: RefCell<Frames>,
    /// The frames whose scroll bars are drawn after a layer in them, not after the in-flow contents.
    late_bars: HashSet<usize>,
    bars_hidden: bool,
    open_frames: Vec<usize>,
    frame_floor: usize,
    frame: Option<usize>,
    /// Whether what is drawn is in a fixed box that the viewport holds.
    in_fixed: bool,
    viewport: LayoutRect,
    /// Pushes waiting for their pops: room is kept for them.
    open: usize,
    /// Groups open with an opacity below 1 or cut by a polygon.
    layers: usize,
    /// Glyphs in the list so far.
    glyphs: usize,
    limits: Vec<LimitReached>,
}

impl Painter<'_> {
    fn reached(&mut self, limit: LimitReached) {
        if !self.limits.contains(&limit) {
            self.limits.push(limit);
        }
    }

    /// Makes `frame`'s chain the open frames (closing the clip when they change), with
    /// room kept for `more` items after; false, and nothing changed, past the limit. Frames a
    /// sticky box keeps open stay: what is drawn inside it lies in them.
    fn open_to(&mut self, frame: Option<usize>, more: usize) -> bool {
        let target = self.frames.borrow().chain(frame);
        let common = self.open_frames.iter().zip(&target).take_while(|(a, b)| a == b).count();
        if common < self.frame_floor {
            // outside the sticky box's frames: drawn in them, at its own coordinates
            return self.list.items.len() + self.open + more <= MAX_ITEMS || {
                self.reached(LimitReached::Items);
                false
            };
        }
        let opening = target.len() - common;
        if self.list.items.len() + self.open + more + 2 * opening > MAX_ITEMS {
            self.reached(LimitReached::Items);
            return false;
        }
        if self.open_frames.len() > common || opening > 0 {
            self.close_frames(common);
        }
        for &f in &target[common..] {
            self.open_frame(f);
        }
        true
    }

    fn open_frame(&mut self, f: usize) {
        let info = self.frames.borrow().list[f];
        // On whole pixels, as the clip of a box that does not scroll and the borders are.
        // The content grows with it, so the range of the offsets stays.
        let clip = snapped(info.clip);
        self.list.push(DisplayItem::PushScrollFrame {
            id: info.id,
            clip: rect(clip),
            content: Size {
                width: clip_extent(info.content.0 + clip.width - info.clip.width),
                height: clip_extent(info.content.1 + clip.height - info.clip.height),
            },
            offset: Point {
                x: px(info.offset.0),
                y: px(info.offset.1),
            },
        });
        self.open_frames.push(f);
        self.open += 1;
    }

    /// Closes the clip and the frames past the first `keep`.
    fn close_frames(&mut self, keep: usize) {
        self.close_clip();
        while self.open_frames.len() > keep.max(self.frame_floor) {
            self.open_frames.pop();
            self.open -= 1;
            self.list.push(DisplayItem::PopScrollFrame);
        }
    }

    /// A positioned box painted in its stacking context's turn: a sticky one moved
    /// against its scroll frame (css-position-3 §3.4), between a sticky push and pop, and one
    /// fixed to the viewport between a fixed push and pop.
    fn deferred_box(&mut self, b: &BoxFragment, space: Space, group: bool) {
        match b.style.position {
            Position::Sticky => return self.sticky_box(b, space),
            Position::Fixed if !space.fixed.by_box && !self.in_fixed => return self.fixed_box(b, space),
            _ => {}
        }
        if group {
            self.group(b, space, false);
        } else {
            self.whole(b, space, &[]);
        }
    }

    fn fixed_box(&mut self, b: &BoxFragment, space: Space) {
        self.close_clip();
        if !self.open_to(None, 3) {
            return;
        }
        self.list.push(DisplayItem::PushFixed {
            rect: rect(b.border_box().translate(space.x, space.y)),
        });
        self.open += 1;
        self.in_fixed = true;
        let floor = std::mem::replace(&mut self.frame_floor, self.open_frames.len());
        let outer = self.recorder.fixed();
        self.group(b, space, false);
        self.recorder.leave(outer);
        self.close_frames(0);
        self.frame_floor = floor;
        self.in_fixed = false;
        self.open -= 1;
        self.list.push(DisplayItem::PopFixed);
    }

    fn sticky_box(&mut self, b: &BoxFragment, space: Space) {
        let port = space.port.unwrap_or(self.viewport);
        let inset = |v: lhtml_css::values::ComputedLengthOrAuto, basis: f32| v.resolve(Some(basis));
        let s = &b.style;
        let insets = Sides {
            top: inset(s.top, port.height),
            right: inset(s.right, port.width),
            bottom: inset(s.bottom, port.height),
            left: inset(s.left, port.width),
        };
        let border = rect(b.border_box().translate(space.x, space.y));
        let bounds = rect(space.block);
        let shift = lhtml_display_list::sticky_offset(border, &insets, bounds, rect(port));
        let shift = Point {
            x: px(shift.x),
            y: px(shift.y),
        };
        let moved = Space {
            x: space.x + shift.x,
            y: space.y + shift.y,
            ..space
        };
        // The page does not scroll under what is in a fixed box.
        if self.in_fixed && space.frame.is_none() {
            return self.group(b, moved, false);
        }
        // Open its frame outside the sticky push, and keep it open inside.
        if let Some(f) = space.frame {
            self.frames.borrow_mut().list[f].needed = true;
        }
        self.close_clip();
        if !self.open_to(space.frame, 3) {
            return;
        }
        let px_or = |v: Option<f32>| v.map(px);
        let insets = Sides {
            top: px_or(insets.top),
            right: px_or(insets.right),
            bottom: px_or(insets.bottom),
            left: px_or(insets.left),
        };
        self.list.push(DisplayItem::PushSticky {
            frame: space.frame.map(|f| self.frames.borrow().list[f].id),
            rect: border,
            insets,
            bounds,
        });
        self.open += 1;
        let floor = std::mem::replace(&mut self.frame_floor, self.open_frames.len());
        // the host moves it when it scrolls the page
        let outer = space
            .frame
            .is_none()
            .then(|| self.recorder.sticky(border, insets, bounds));
        self.group(b, moved, false);
        if let Some(outer) = outer {
            self.recorder.leave(outer);
        }
        self.close_frames(0);
        self.frame_floor = floor;
        self.open -= 1;
        self.list.push(DisplayItem::PopSticky);
        self.close_frames(0);
    }

    fn close_clip(&mut self) {
        for _ in 0..self.clip_depth {
            self.open -= 1;
            self.list.push(DisplayItem::PopClip);
        }
        self.clip = None;
        self.rounds = [None; MAX_ROUNDS + 1];
        self.clip_depth = 0;
    }

    /// The items a draw in (`clip`, `rounds`) reserves for its clip's pushes and pops.
    fn clip_cost(&self, clip: Option<LayoutRect>, rounds: [Option<Round>; MAX_ROUNDS + 1]) -> usize {
        if (self.clip, self.rounds) == (clip, rounds) {
            0
        } else {
            2 * (usize::from(clip.is_some()) + rounds.iter().flatten().count())
        }
    }

    fn add(&mut self, clip: Option<LayoutRect>, item: DisplayItem) {
        if let Some(spans) = &mut self.stroke_clips {
            match item {
                DisplayItem::Rect { rect, radii, .. } => {
                    if spans.len() < MAX_ITEMS {
                        spans.push((rect, radii))
                    } else {
                        self.reached(LimitReached::Items);
                    }
                }
                // Uniform double borders emit two native solid rings.
                DisplayItem::Border {
                    rect,
                    widths,
                    styles,
                    colors,
                    radii,
                } => self.patterned(clip, rect, widths, styles, colors, radii.unwrap_or_default()),
                _ => unreachable!(),
            }
            return;
        }
        self.add_in(clip, self.round.and(None), item);
    }

    /// Share a clip across consecutive draws. Reserve both its push and pop
    /// before drawing the first item, including room for all enclosing pops.
    /// `rounds` are rounded clips cut out of `clip` as well.
    fn add_in(&mut self, clip: Option<LayoutRect>, rounds: [Option<Round>; MAX_ROUNDS + 1], item: DisplayItem) {
        self.draw_in(clip, rounds, item, None);
    }

    fn draw_in(
        &mut self,
        clip: Option<LayoutRect>,
        rounds: [Option<Round>; MAX_ROUNDS + 1],
        item: DisplayItem,
        transform: Option<[f32; 6]>,
    ) {
        if transform.is_some_and(|m| m.iter().any(|v| v.abs() > lhtml_display_list::MAX_COORDINATE)) {
            return;
        }
        if !self.open_clip(clip, rounds, 1 + 2 * usize::from(transform.is_some())) {
            return;
        }
        if let Some(matrix) = transform {
            self.list.push(DisplayItem::PushTransform { matrix });
            self.list.push(item);
            self.list.push(DisplayItem::PopTransform);
        } else {
            self.list.push(item);
        }
    }

    /// Makes `clip` and `rounds` the open clip, in the current frame, with room kept for
    /// `more` items after; false, and nothing opened, past the limit.
    fn open_clip(&mut self, clip: Option<LayoutRect>, rounds: [Option<Round>; MAX_ROUNDS + 1], more: usize) -> bool {
        if !self.open_to(self.frame, more + self.clip_cost(clip, rounds)) {
            return false;
        }
        // Changing frames closes even an identical clip. Reserve its pushes and pops again.
        if (self.clip, self.rounds) != (clip, rounds) {
            if self.list.items.len() + self.open + more + self.clip_cost(clip, rounds) > MAX_ITEMS {
                self.reached(LimitReached::Items);
                return false;
            }
            self.close_clip();
            let square = clip.map(|area| {
                let (w, h) = (clip_extent(area.width), clip_extent(area.height));
                (Rect::new(px(area.x), px(area.y), w, h), None)
            });
            for (rect, radii) in square
                .into_iter()
                .chain(rounds.iter().flatten().map(|r| (r.rect, Some(r.radii))))
            {
                self.list.push(DisplayItem::PushClip { rect, radii });
                self.open += 1;
                self.clip_depth += 1;
            }
            self.clip = clip;
            self.rounds = rounds;
        }
        true
    }

    fn take_space(&mut self, space: &Space) {
        self.round = space.round;
    }

    /// The one opaque colour behind all of `bounds` in the items before `end`: the last
    /// opaque rectangle that covers it whole with nothing painted over a part of it since,
    /// or the canvas. A stacking context is isolated (compositing-1 §3), so only the items
    /// of the innermost open one count. None where there is no such colour.
    fn opaque_cover(&self, bounds: LayoutRect, end: usize) -> Option<Color> {
        if bounds.width <= 0. || bounds.height <= 0. {
            return None;
        }
        let items = &self.list.items[..end.min(self.list.items.len())];
        let mut open = Vec::new();
        for (at, item) in items.iter().enumerate() {
            match item {
                DisplayItem::PushStackingContext { .. } => open.push(at),
                DisplayItem::PopStackingContext => drop(open.pop()),
                _ => {}
            }
        }
        // The outermost one is the root element's, which lies on the canvas.
        let start = open.last().map_or(0, |at| at + 1);
        let mut found = match self.list.background.a {
            _ if open.len() > 1 => None,
            0 => Some(Color::WHITE),
            255 => Some(self.list.background),
            _ => None,
        };
        // What a clip or a layer changes is not known as one colour.
        let mut inside = 0;
        let mut layers = Vec::new();
        for item in &items[start..] {
            match item {
                DisplayItem::Rect { rect: r, color, radii } => {
                    let part = intersect(LayoutRect::new(r.x, r.y, r.width, r.height), Some(bounds));
                    if part == bounds && color.a == 255 && radii.is_none() && inside == 0 {
                        found = Some(*color);
                    } else if part.width > 0. && part.height > 0. && color.a > 0 {
                        found = None;
                    }
                }
                DisplayItem::PushStackingContext { opacity, .. } => {
                    let layer = i32::from(*opacity < 1.);
                    layers.push(layer);
                    inside += layer;
                }
                DisplayItem::PopStackingContext => inside -= layers.pop().unwrap_or(0),
                DisplayItem::PushClip { .. } => inside += 1,
                DisplayItem::PopClip => inside -= 1,
                _ => found = None,
            }
        }
        found
    }

    /// Bakes `mode` into the group's opaque fills: one pass over the box's items.
    fn blend_items(&mut self, first: usize, mode: MixBlendMode, dst: Color) {
        if mode.is_normal() || dst.a != 255 {
            return;
        }
        let end = self.list.items.len();
        for item in &mut self.list.items[first.min(end)..] {
            match item {
                DisplayItem::Rect { color, .. } if color.a == 255 => *color = mix_blend(mode, *color, dst),
                DisplayItem::Text(run) if run.color.a == 255 => run.color = mix_blend(mode, run.color, dst),
                DisplayItem::Border { colors, .. } => {
                    for c in [&mut colors.top, &mut colors.right, &mut colors.bottom, &mut colors.left] {
                        if c.a == 255 {
                            *c = mix_blend(mode, *c, dst);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Reconstruct a flat backdrop inside the border box before drawing the
    /// foreground. A subsequent filter acts on both together. Decline complex
    /// sources and cap the work even for repeated overlapping backdrops.
    fn backdrop(&mut self, b: &BoxFragment, space: Space) {
        use lhtml_css::properties::FilterFunction::{Blur, DropShadow, Opacity};
        let functions = &b.style.backdrop_filter.functions;
        // the box's own group and its own polygon
        let own = 1 + usize::from(matches!(
            b.style.clip_path,
            ClipPath::Clip {
                shape: Some(BasicShape::Polygon { .. }),
                ..
            }
        ));
        if functions.is_empty() || self.list.items.len() > 1024 || self.layers > own {
            return;
        }
        let spatial = functions.iter().any(|f| matches!(f, Blur | DropShadow));
        if functions.iter().any(|f| matches!(f, Opacity(_))) || (spatial && supported_filters(b).is_empty()) {
            return;
        }
        // Spatial effects are unavailable. Preserve the unmodified backdrop
        // as the input to any outer colour filter in that case.
        let group = filter_group(if spatial { &[] } else { functions }, &mut 1.);
        let bounds = intersect(snapped(b.border_box().translate(space.x, space.y)), space.clip);
        if bounds.width <= 0. || bounds.height <= 0. || radii(&b.style, &rect(bounds)).is_some() {
            return;
        }
        let canvas = match self.list.background.a {
            0 => Color::rgba(255, 255, 255, 255),
            255 => self.list.background,
            _ => return,
        };
        let mut fills = vec![DisplayItem::Rect {
            rect: rect(bounds),
            color: canvas,
            radii: None,
        }];
        // Earlier image or text ink cannot contribute behind a covering
        // opaque fill. Still check the surrounding clip and layer state.
        let mut covered = false;
        for item in self.list.items.iter().rev() {
            match item {
                DisplayItem::Image { .. } | DisplayItem::Text(_) | DisplayItem::Rect { .. } if covered => (),
                DisplayItem::Rect {
                    rect: r,
                    color,
                    radii: None,
                } => {
                    let part = intersect(LayoutRect::new(r.x, r.y, r.width, r.height), Some(bounds));
                    covered = part == bounds && color.a == 255;
                    if part.width > 0. && part.height > 0. {
                        fills.push(DisplayItem::Rect {
                            rect: rect(part),
                            color: *color,
                            radii: None,
                        });
                    }
                }
                DisplayItem::Text(run)
                    if run.origin.y + run.size <= bounds.y || run.origin.y - run.size >= bounds.bottom() => {}
                // An open one is the box's own, which cuts the backdrop with the rest of its group:
                // a box inside another's is isolated, and a closed one ends the walk at its pop.
                DisplayItem::PushPolygonClip { .. } => (),
                DisplayItem::PushStackingContext { opacity: 1., .. } | DisplayItem::PopStackingContext => (),
                _ => return,
            }
        }
        let budget = MAX_ITEMS.saturating_sub(self.list.items.len() + self.open);
        fills[1..].reverse();
        if fills.len() <= budget && group.lower(&mut fills, 0, budget) {
            self.list.items.extend(fills);
        }
    }

    /// A stacking context, drawn through its box's transform when it has one. The clips and
    /// scroll frames around the box are opened outside the transform, whose contents keep
    /// their untransformed canvas coordinates.
    fn group(&mut self, b: &BoxFragment, space: Space, root: bool) {
        self.close_frames(0);
        let Some(transform) = b.transform_at(space.x, space.y) else {
            return self.context(b, space, root);
        };
        let matrix = transform.0.map(|v| v as f32);
        // flattened to a line or a point: not rendered (css-transforms-1 §13)
        let Some(back) = transform
            .inverse()
            .filter(|_| matrix.iter().all(|v| v.abs() <= lhtml_css::MAX_LENGTH))
        else {
            return;
        };
        if self.open + MAX_ROUNDS + 2 > MAX_TRANSFORM_DEPTH {
            self.reached(LimitReached::Items);
            return;
        }
        self.frame = space.frame;
        if let Some(f) = space.frame {
            // a sticky box inside must find its frame open outside the transform
            self.frames.borrow_mut().list[f].needed = true;
        }
        if !self.open_clip(space.clip, space.round.and(None), 2) {
            return;
        }
        self.list.push(DisplayItem::PushTransform { matrix });
        self.open += 1;
        let floor = std::mem::replace(&mut self.frame_floor, self.open_frames.len());
        let clip = std::mem::take(&mut self.clip);
        let rounds = std::mem::replace(&mut self.rounds, [None; MAX_ROUNDS + 1]);
        let depth = std::mem::take(&mut self.clip_depth);
        let inner = Space {
            clip: None,
            round: Rounds::default(),
            ..space
        };
        let rounds_around = space.round.0.into_iter().flatten();
        let outer = self.recorder.transform((transform, back), space.clip, rounds_around);
        self.context(b, inner, root);
        self.recorder.leave(outer);
        self.close_frames(0);
        (self.clip, self.rounds, self.clip_depth) = (clip, rounds, depth);
        self.frame_floor = floor;
        self.open -= 1;
        self.list.push(DisplayItem::PopTransform);
        self.close_frames(0);
    }

    /// Starts what a shape cuts: with a clip in the space it answers, or for a polygon as one group
    /// that the polygon cuts. Past the limits of layers and points a polygon's upright limits cut
    /// it. `None`, and nothing started, past the limit of items. The second half of the answer goes
    /// to [`end_cut`](Self::end_cut).
    fn begin_cut(&mut self, shape: ShapeClip, space: Space) -> Option<(Space, Cut)> {
        let Some(Polygon { points, rule }) = shape.polygon.as_ref() else {
            return Some((space.cut(&shape), Cut::Clip));
        };
        if self.points + points.len() > MAX_POINTS {
            self.reached(LimitReached::Points);
            return Some((space.cut(&shape), Cut::Clip));
        }
        let group = self.layers < MAX_LAYERS;
        if group {
            self.close_frames(0);
            // Reserve the push and its pop.
            if self.list.items.len() + self.open + 2 > MAX_ITEMS {
                self.reached(LimitReached::Items);
                return None;
            }
            // A descendant may be outside the frame around the box (its containing block is
            // further out), so the frame is named and not opened around the group.
            let frame = space.frame.filter(|f| !self.open_frames.contains(f));
            let frame = frame.map(|f| self.frames.borrow().list[f].id);
            self.list.push(DisplayItem::PushPolygonClip {
                points: points.clone(),
                rule: *rule,
                frame,
            });
            self.open += 1;
            self.layers += 1;
        } else {
            self.reached(LimitReached::Layers);
        }
        self.points += points.len();
        let outer = self.recorder.enter_polygon(points.clone(), *rule);
        let space = if group { space } else { space.cut(&shape) };
        Some((space, Cut::Polygon { outer, group }))
    }

    fn end_cut(&mut self, cut: Cut) {
        let Cut::Polygon { outer, group } = cut else { return };
        self.recorder.leave_polygon(outer);
        if group {
            self.close_frames(0);
            self.layers -= 1;
            self.open -= 1;
            self.list.push(DisplayItem::PopPolygonClip);
        }
    }

    /// A stacking context, cut by its box's `clip-path` and composited as one group with its
    /// opacity (opaque past `MAX_LAYERS` open layers).
    fn context(&mut self, b: &BoxFragment, space: Space, root: bool) {
        let (space, cut) = match clip_path(b, space) {
            None => (space, Cut::Clip),
            Some(shape) => match self.begin_cut(shape, space) {
                Some(started) => started,
                None => return,
            },
        };
        self.close_frames(0);
        // Reserve the push and its pop.
        if self.list.items.len() + self.open + 2 > MAX_ITEMS {
            self.reached(LimitReached::Items);
            return self.end_cut(cut);
        }
        let mut opacity = b.style.opacity.clamp(0.0, 1.0);
        let mut filters = filter_group(supported_filters(b), &mut opacity);
        let layer = opacity < 1.0 || !filters.matrices.is_empty();
        if layer && self.layers >= MAX_LAYERS {
            self.reached(LimitReached::Layers);
            opacity = 1.0;
            filters.matrices.clear();
        }
        let counted = opacity < 1.0 || !filters.matrices.is_empty();
        let first = self.list.items.len() + 1;
        self.list.push(DisplayItem::PushStackingContext {
            z_index: stacking_level(b),
            opacity,
        });
        self.open += 1;
        self.layers += usize::from(counted);
        if !root && !space.isolated {
            self.backdrop(b, space);
        }
        let mut layers = Vec::new();
        // The root's overflow applies to the viewport, not its own padding box.
        let inside = if root {
            let mut inside = space.offset(b.content);
            if b.is_transform_root() || b.style.contain.any {
                inside.fixed.by_box = true;
                inside.fixed.scroll = inside.scroll;
            }
            inside
        } else {
            space.inside(b, &self.frames)
        };
        let mut outlines = Vec::new();
        let mut scrollers = Vec::new();
        collect_layers(
            &b.children,
            inside,
            &mut layers,
            &mut outlines,
            &mut scrollers,
            &self.frames,
            &mut self.shadow_strips,
        );
        // Stable sort preserves tree order within each level, including auto
        // and explicit zero. Negative contexts go above this box's background
        // and below all in-flow descendants.
        layers.sort_by_key(|(inner, _)| stacking_level(inner));
        let split = layers.partition_point(|(inner, _)| stacking_level(inner) < 0);
        let mut bars = self.bars_over_layers(&scrollers, &layers[split..]);
        self.decorations(b, space, &[]);
        for &(inner, origin) in &layers[..split] {
            self.deferred_box(inner, origin, true);
        }
        self.contents(b, inside);
        for (at, &(inner, origin)) in layers[split..].iter().enumerate() {
            self.deferred_box(inner, origin, makes_stacking_context(inner));
            self.bars_after_layer(&mut bars, at);
        }
        self.context_overlays(b, space, &outlines);
        self.close_frames(0);
        self.layers -= usize::from(counted);
        if !filters.matrices.is_empty() {
            let budget = MAX_ITEMS.saturating_sub(first + self.open);
            if filters.lower(&mut self.list.items, first, budget) {
                if root {
                    self.list.background = filters.pixel(self.list.background);
                }
            } else if let DisplayItem::PushStackingContext { opacity, .. } = &mut self.list.items[first - 1] {
                // The complete chain, including filter opacity, is atomic.
                *opacity = b.style.opacity.clamp(0., 1.);
            }
        }
        if let Some(BackgroundSource::Gradient(g)) = b.style.mask_image.at(0) {
            let area = snapped(b.border_box().translate(space.x, space.y));
            self.gradient_mask(g, b.style.color, area, first);
        }
        // css-backgrounds-4 `background-clip: text` / `border-area` and compositing-1
        // `mix-blend-mode`: the clipped layer is this box's group, blended with the
        // backdrop inside the box, not a layer of the window.
        if !b.style.mix_blend_mode.is_normal() {
            let bounds = intersect(snapped(b.border_box().translate(space.x, space.y)), space.clip);
            if let Some(dst) = self.opaque_cover(bounds, first.saturating_sub(1)) {
                self.blend_items(first, b.style.mix_blend_mode, dst);
            }
        }
        self.open -= 1;
        self.list.push(DisplayItem::PopStackingContext);
        self.end_cut(cut);
    }

    /// A box and its in-flow contents. The enclosing group handles deferred descendants, which
    /// a box with a `clip-path` always is.
    fn whole(&mut self, b: &BoxFragment, space: Space, following: &[Fragment]) {
        self.decorations(b, space, following);
        self.contents(b, space.inside(b, &self.frames));
        self.scroll_bars(b, space);
    }

    fn contents(&mut self, b: &BoxFragment, inside: Space) {
        if b.kind != FragmentKind::Inline {
            self.block_decorations(&b.children, inside);
        }
        self.floats(&b.children, inside);
        if b.kind == FragmentKind::Inline {
            self.line_contents(&b.children, inside);
            return;
        }
        if b.kind == FragmentKind::Replaced {
            self.replaced(b, inside);
        }
        self.inline_content(&b.children, inside);
    }

    /// Step 4: in-flow block-level descendants' backgrounds and borders, in tree order.
    fn block_decorations(&mut self, children: &[Fragment], space: Space) {
        for child in children {
            let Fragment::Box(b) = child else {
                continue;
            };
            if !paints_in_flow(b) {
                continue;
            }
            // Atomic flex items sit directly under the container, outside a line.
            if b.kind == FragmentKind::InlineBlock {
                continue;
            }
            if matches!(b.style.display, Display::TableColumn | Display::TableColumnGroup) {
                let collapsed = b.style.border_collapse == BorderCollapse::Collapse;
                let rtl = b.style.direction == lhtml_css::properties::Direction::Rtl;
                let cells = column_cells(children, b.content, collapsed, rtl);
                self.record_box(b, space);
                self.box_decorations_in_cells(b, space, &[], Some(cells));
                if b.style.display == Display::TableColumnGroup {
                    let inside = space.inside(b, &self.frames);
                    for col in b.children.iter() {
                        let Fragment::Box(col) = col else { continue };
                        if !paints_in_flow(col) || col.style.display != Display::TableColumn {
                            continue;
                        }
                        let col_track = col.content.translate(b.content.x, b.content.y);
                        let col_cells = column_cells(children, col_track, collapsed, rtl)
                            .into_iter()
                            .map(|r| r.translate(-b.content.x, -b.content.y))
                            .collect();
                        self.record_box(col, inside);
                        self.box_decorations_in_cells(col, inside, &[], Some(col_cells));
                    }
                }
                continue;
            }
            self.decorations(b, space, &[]);
            self.block_decorations(&b.children, space.inside(b, &self.frames));
        }
    }

    /// CSS 2.2 Appendix E, step 5. Follow in-flow blocks to find non-positioned
    /// floats in tree order. Each float and atomic inline paints its own floats.
    /// Its positioned descendants are still handled by the enclosing context.
    fn floats(&mut self, children: &[Fragment], space: Space) {
        for child in children {
            match child {
                Fragment::Box(b) if !deferred(b) => {
                    if b.style.float != Float::None {
                        self.whole(b, float_clip(b, space), &[]);
                    } else if b.kind != FragmentKind::InlineBlock {
                        self.floats(&b.children, space.inside(b, &self.frames));
                    }
                }
                Fragment::Line(line) => self.floats(&line.children, space.offset(line.rect)),
                _ => {}
            }
        }
    }

    /// Step 7: block-level replaced content and every line's content, in tree order.
    fn inline_content(&mut self, children: &[Fragment], space: Space) {
        for child in children {
            match child {
                Fragment::Box(b) => {
                    if !paints_in_flow(b) {
                        continue;
                    }
                    if b.kind == FragmentKind::InlineBlock {
                        self.whole(b, space, &[]);
                        continue;
                    }
                    let inside = space.inside(b, &self.frames);
                    if b.kind == FragmentKind::Replaced {
                        self.replaced(b, inside);
                    }
                    self.inline_content(&b.children, inside);
                    self.scroll_bars(b, space);
                }
                Fragment::Line(line) => self.line_contents(&line.children, space.offset(line.rect)),
                Fragment::Text(t) => self.text_fragment(t, space, None),
            }
        }
    }

    fn line_contents(&mut self, children: &[Fragment], space: Space) {
        for (index, child) in children.iter().enumerate() {
            match child {
                Fragment::Box(b) if paints_in_flow(b) => self.whole(b, space, &children[index + 1..]),
                Fragment::Text(t) => self.text_fragment(t, space, None),
                _ => {}
            }
        }
    }

    // CSS 2 Appendix E.2 step 10: paint outlines in tree order after
    // positive layers, within the owning context and with the ancestor
    // clips captured for each fragment.
    fn context_overlays(&mut self, b: &BoxFragment, space: Space, outlines: &[(&BoxFragment, Space)]) {
        self.scroll_bars(b, space);
        self.outline(b, space);
        for &(inner, origin) in outlines {
            self.outline(inner, origin);
        }
    }

    /// Those of a context's `scrollers` with some of its `layers` in them, each with the last such
    /// layer: their bars are drawn right after it, over what they scroll and under what comes later.
    /// The next to draw is the last of the answer, an inner one before those around it.
    fn bars_over_layers<'a>(
        &mut self,
        scrollers: &[(&'a BoxFragment, Space)],
        layers: &[(&BoxFragment, Space)],
    ) -> Vec<(usize, &'a BoxFragment, Space)> {
        if scrollers.is_empty() {
            return Vec::new();
        }
        let frames = self.frames.borrow();
        let mut last = HashMap::new();
        for (at, (_, space)) in layers.iter().enumerate().rev() {
            let mut frame = space.frame;
            // the frames around one that a later layer is in are known already
            while let Some(f) = frame.filter(|f| !last.contains_key(f)) {
                last.insert(f, at);
                frame = frames.list[f].parent;
            }
        }
        let frame_of = |b: &BoxFragment| frames.by_id.get(&(b.node?.index() as u32)).copied();
        let mut bars = Vec::new();
        for &(b, space) in scrollers {
            if let Some((f, &at)) = frame_of(b).and_then(|f| Some((f, last.get(&f)?))) {
                self.late_bars.insert(f);
                bars.push((at, b, space));
            }
        }
        // a stable sort: the scrollers are in tree order, outer ones first
        bars.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
        bars
    }

    /// Apart from [`context`](Self::context), which nests as deep as the page and must stay small
    /// on the stack.
    fn bars_after_layer(&mut self, bars: &mut Vec<(usize, &BoxFragment, Space)>, layer: usize) {
        while let Some((_, scroller, origin)) = bars.pop_if(|(last, ..)| *last == layer) {
            self.draw_scroll_bars(scroller, origin);
        }
    }

    /// The bars of a box whose in-flow contents were just drawn, unless they wait for a layer.
    fn scroll_bars(&mut self, b: &BoxFragment, space: Space) {
        if b.scrollable_overflow.is_none() {
            return;
        }
        let id = b.node.map(|n| n.index() as u32);
        let frame = id.and_then(|id| self.frames.borrow().by_id.get(&id).copied());
        if !frame.is_some_and(|f| self.late_bars.contains(&f)) {
            self.draw_scroll_bars(b, space);
        }
    }

    /// Without `scrollbar-color` only the thumb is drawn, so that what lies under the track is seen.
    fn draw_scroll_bars(&mut self, b: &BoxFragment, space: Space) {
        if self.bars_hidden || b.style.visibility != Visibility::Visible {
            return;
        }
        let colors = b.style.scrollbar_color.map(|c| c.map(|c| b.style.resolve_color(c)));
        for bar in b.scroll_bars().into_iter().flatten() {
            self.frame = space.frame;
            self.take_space(&space);
            let parts = match colors {
                Some([thumb, track]) => [Some((bar.track, color(track))), Some((bar.thumb, color(thumb)))],
                None => [None, Some((bar.thumb, Color::rgba(0x76, 0x76, 0x76, 200)))],
            };
            for (part, color) in parts.into_iter().flatten().filter(|(_, color)| color.a > 0) {
                self.add(
                    space.clip,
                    DisplayItem::Rect {
                        rect: rect(snapped(part.translate(space.x, space.y))),
                        color,
                        radii: None,
                    },
                );
            }
        }
    }

    fn outline(&mut self, b: &BoxFragment, space: Space) {
        use lhtml_css::properties::OutlineStyle;
        let s = &b.style;
        let width = s.outline_width;
        if width <= 0.
            || (b.kind != FragmentKind::Replaced
                && matches!(s.display, Display::TableColumnGroup | Display::TableColumn))
            || s.visibility != Visibility::Visible
            || (b.kind == FragmentKind::AnonymousBlock && s.content.is_none())
        {
            return;
        }
        let line = match s.outline_style {
            OutlineStyle::Line(CssBorderStyle::None) => return,
            OutlineStyle::Auto => BorderStyle::Solid,
            OutlineStyle::Line(line) => border_style(line),
        };
        let accent = if s.outline_style == OutlineStyle::Auto {
            s.accent_color
        } else {
            None
        };
        let ink = color(
            s.resolve_color(
                s.outline_color
                    .or(accent)
                    .unwrap_or(lhtml_css::values::Color::CurrentColor),
            ),
        );
        if ink.a == 0 {
            return;
        }
        let r = rect(snapped(b.border_box().translate(space.x, space.y)));
        // Clamp each inner dimension independently at zero for large negative offsets.
        let offset = s.outline_offset.unwrap_or(-width);
        let dx = width + offset.max(-r.width * 0.5);
        let dy = width + offset.max(-r.height * 0.5);
        let outer = Rect::new(
            px(r.x - dx),
            px(r.y - dy),
            px(r.width + 2. * dx),
            px(r.height + 2. * dy),
        );
        let corners = radii(s, &r).map(|r| {
            edge_radii(
                r,
                Sides {
                    top: dy,
                    right: dx,
                    bottom: dy,
                    left: dx,
                },
            )
        });
        // Use ancestor clips only, outside the element's own overflow clip.
        self.frame = space.frame;
        self.take_space(&space);
        self.stroke_edges(
            space.clip,
            outer,
            Sides::all(width),
            Sides::all(line),
            Sides::all(ink),
            corners,
        );
    }

    /// Writes down where a box is, also when nothing of it shows.
    fn record_box(&mut self, b: &BoxFragment, space: Space) {
        let Some(node) = b.node.filter(|_| b.style.visibility == Visibility::Visible) else {
            return;
        };
        let border = b.border_box().translate(space.x, space.y);
        let shape = rect(border);
        self.recorder.boxed(
            node,
            space.around(),
            border,
            (space.x + b.content.x, space.y + b.content.y),
            radii(&b.style, &shape).map(|radii| Round { rect: shape, radii }),
            b.style.pointer_events == PointerEvents::None,
        );
    }

    /// A box's background and border.
    fn decorations(&mut self, b: &BoxFragment, space: Space, following: &[Fragment]) {
        self.record_box(b, space);
        match table_without_captions(b) {
            Some(grid) => self.box_decorations(&grid, space, following),
            None => self.box_decorations(b, space, following),
        }
    }

    fn box_decorations(&mut self, b: &BoxFragment, space: Space, following: &[Fragment]) {
        self.box_decorations_in_cells(b, space, following, None);
    }

    fn box_decorations_in_cells(
        &mut self,
        b: &BoxFragment,
        space: Space,
        following: &[Fragment],
        track_override: Option<Vec<Cell<'_>>>,
    ) {
        self.frame = space.frame;
        self.take_space(&space);
        let style = &b.style;
        if style.visibility != Visibility::Visible {
            return;
        }
        // the box's decorations snap to device pixels together (background colour and
        // images, shadows, border), so a fractional box (zoom, percentages, font-relative
        // heights) leaves no partly covered edge between them
        // a fieldset draws its border and background from its drawn block-start border,
        // centred on a taller legend (HTML §15.3.13)
        let drawn = |mut r: LayoutRect| {
            if let Some(gap) = b.border_gap.as_deref() {
                let top = b.border_box().y + space.y + gap.offset;
                if r.y < top {
                    r.height = (r.bottom() - top).max(0.);
                    r.y = top;
                }
            }
            r
        };
        let border_box = rect(snapped(drawn(b.border_box().translate(space.x, space.y))));
        // css-borders-4: `border-shape` takes the place of the rounded corners
        let border_shape = style.border_shape.as_deref();
        let radii = radii(style, &border_box).filter(|_| border_shape.is_none());
        let background = style.resolve_color(style.background_color);
        // the element whose background became the canvas's does not draw it again
        let is_canvas = b.node.is_some() && b.node == self.canvas_node;
        // Generated pseudo-elements have no DOM node, but unlike anonymous
        // wrappers they carry content and their own decorations.
        let decorated = b.kind != FragmentKind::AnonymousBlock || style.content.is_some();
        let shadow = (decorated && !style.box_shadow.is_empty()).then(|| {
            let mut border = border_box;
            let mut padding = rect(snapped(b.padding_box().translate(space.x, space.y)));
            let mut clip = space.clip;
            if matches!(b.kind, FragmentKind::Inline | FragmentKind::Block)
                && let Some(strip) = b.node.and_then(|node| self.shadow_strips.get_mut(&node))
            {
                strip.slice(b, &mut border, &mut padding, &mut clip);
            }
            let corners = if border == border_box {
                radii
            } else {
                self::radii(style, &border)
            };
            self.box_shadows(style, border, corners, clip, None);
            (border, corners, clip, padding)
        });
        let widths = Sides {
            top: px(b.border_gap.as_deref().map_or(b.border.top, |gap| gap.width)).max(0.0),
            right: px(b.border.right).max(0.0),
            bottom: px(b.border.bottom).max(0.0),
            left: px(b.border.left).max(0.0),
        };
        if !is_canvas && decorated && (background.a > 0 || style.background_image.is_some()) {
            let area = |edge| drawn(pattern::visual_box(b, edge).translate(space.x, space.y));

            let cells = track_override.or_else(|| track_cells(b));
            let layers = style.background_image.indices();
            let bottom = layers.end - 1;
            let blending = style
                .background_image
                .indices()
                .any(|i| !style.background_blend_mode.at(i).is_normal());
            // What the layers so far leave behind the next one: one colour and the area that has it, `None` where
            // there is no single one. At first nothing is there, in every area.
            let mut backdrop = Some((Color::rgba(0, 0, 0, 0), BackgroundClip::Box(VisualBox::BorderBox)));
            for i in layers.rev() {
                self.blend_layer = None;
                let mode = *style.background_blend_mode.at(i);
                let color_fill = (i == bottom && background.a > 0).then(|| color(background));
                let area_of = *style.background_clip.at(i);
                if let Some(ink) = color_fill {
                    backdrop = (ink.a == 255).then_some((ink, area_of));
                }
                let behind = backdrop
                    .filter(|(_, below)| lies_under(*below, area_of))
                    .map(|(ink, _)| ink);
                let local = b
                    .scrollable_overflow
                    .filter(|_| *style.background_attachment.at(i) == BackgroundAttachment::Local);
                let layer_area = |edge| {
                    let rect = area(edge);
                    local.map_or(rect, |overflow| {
                        pattern::local_area(rect, b.padding_box(), overflow, b.scroll_offset)
                    })
                };
                let origin = layer_area(*style.background_origin.at(i));
                let has_image =
                    style.background_image.at(i).is_some() && (!blending || self.layer_paints(style, i, origin));
                let blend_fill = (blending && has_image)
                    .then(|| self.uniform_layer_color(style, i))
                    .flatten()
                    .and_then(|src| {
                        if mode.is_normal() {
                            Some(src)
                        } else {
                            Some(mix_blend(mode, src, behind?))
                        }
                    });
                let image = has_image && blend_fill.is_none();
                if let Some(ink) = blend_fill {
                    backdrop = Some((ink, area_of));
                } else if image {
                    backdrop = None;
                }
                if color_fill.is_none() && blend_fill.is_none() && !image {
                    continue;
                }
                let fills = [color_fill, blend_fill];
                self.blend_layer = behind.filter(|_| image && !mode.is_normal()).map(|ink| (mode, ink));
                let mut edge = match *style.background_clip.at(i) {
                    BackgroundClip::Box(edge) => edge,
                    BackgroundClip::Text => {
                        let image = image.then_some((style.as_ref(), i, origin));
                        if b.kind == FragmentKind::Inline && !b.nests_inline_content() {
                            // Ordinary inline pieces precede their contents on the line.
                            // Those fragments still use line-relative coordinates.
                            let end = following
                                .iter()
                                .position(|child| match child {
                                    Fragment::Text(t) => t.rect.x >= b.content.right(),
                                    Fragment::Box(inner) => {
                                        !inner.style.position.is_absolute() && inner.margin_box().x >= b.content.right()
                                    }
                                    Fragment::Line(_) => true,
                                })
                                .unwrap_or(following.len());
                            let children = &following[..end];
                            for ink in fills.into_iter().flatten() {
                                self.background_text(children, space, Some(ink), None);
                            }
                            if image.is_some() {
                                self.background_text(children, space, None, image);
                            }
                        } else {
                            let inside = space.inside(b, &self.frames);
                            for ink in fills.into_iter().flatten() {
                                self.background_text(&b.children, inside, Some(ink), None);
                            }
                            if image.is_some() {
                                self.background_text(&b.children, inside, None, image);
                            }
                        }
                        self.frame = space.frame;
                        self.take_space(&space);
                        continue;
                    }
                    BackgroundClip::BorderArea => {
                        let stroke = |s| match border_style(s) {
                            BorderStyle::Inset | BorderStyle::Outset | BorderStyle::Ridge | BorderStyle::Groove => {
                                BorderStyle::Solid
                            }
                            other => other,
                        };
                        let styles = Sides {
                            top: stroke(style.border_top_style),
                            right: stroke(style.border_right_style),
                            bottom: stroke(style.border_bottom_style),
                            left: stroke(style.border_left_style),
                        };
                        for ink in fills.into_iter().flatten() {
                            self.patterned(
                                space.clip,
                                border_box,
                                widths,
                                styles,
                                Sides::all(ink),
                                radii.unwrap_or_default(),
                            );
                        }
                        if image {
                            // Reuse the stroke tessellation as image clips, including dash gaps.
                            self.stroke_clips = Some(Vec::new());
                            self.patterned(
                                space.clip,
                                border_box,
                                widths,
                                styles,
                                Sides::all(Color::BLACK),
                                radii.unwrap_or_default(),
                            );
                            for (r, curve) in self.stroke_clips.take().unwrap() {
                                let clip = intersect(LayoutRect::new(r.x, r.y, r.width, r.height), space.clip);
                                self.background_image(
                                    style,
                                    i,
                                    origin,
                                    clip,
                                    curve.map(|radii| Round { rect: r, radii }),
                                );
                            }
                        }
                        continue;
                    }
                };

                // Avoid compositing two antialiased outer curves at a fully opaque
                // border. A square pixel-aligned inner edge needs no underpaint.
                if edge == VisualBox::BorderBox
                    && !style.background_image.is_some()
                    && let Some(r) = radii
                    && pattern::opaque_square_interior(b, r)
                {
                    edge = VisualBox::PaddingBox;
                }
                // A local painting area scrolls within the padding-edge
                // scrollport. §3.5 allows border-box to act as padding-box here.
                let clip = snapped(if local.is_some() {
                    let port = area(VisualBox::PaddingBox);
                    if edge == VisualBox::ContentBox {
                        intersect(layer_area(edge), Some(port))
                    } else {
                        port
                    }
                } else {
                    area(edge)
                });
                let painted = rect(clip);
                let corners = radii
                    .map(|r| {
                        edge_radii(
                            r,
                            Sides {
                                top: border_box.y - painted.y,
                                right: painted.x + painted.width - (border_box.x + border_box.width),
                                bottom: painted.y + painted.height - (border_box.y + border_box.height),
                                left: border_box.x - painted.x,
                            },
                        )
                    })
                    .filter(|r| !r.is_zero());
                if let Some(cells) = &cells {
                    for cell in cells {
                        let cell = cell.translate(space.x, space.y);
                        self.shaped_background(
                            cell.cell.style.border_shape.as_deref().map(|s| (cell.cell, s)),
                            Space {
                                x: cell.x,
                                y: cell.y,
                                ..space
                            },
                            |painter, clip| {
                                let cell = snapped(cell.slot);
                                for ink in fills.into_iter().flatten() {
                                    let item = DisplayItem::Rect {
                                        rect: rect(cell),
                                        color: ink,
                                        radii: None,
                                    };
                                    painter.add(clip, item);
                                }
                                if image {
                                    painter.background_image(style, i, origin, intersect(cell, clip), None);
                                }
                            },
                        );
                    }
                    continue;
                }
                if let Some(shape) = border_shape {
                    self.shaped_background(Some((b, shape)), space, |painter, area| {
                        for ink in fills.into_iter().flatten() {
                            let item = DisplayItem::Rect {
                                rect: painted,
                                color: ink,
                                radii: None,
                            };
                            painter.add(area, item);
                        }
                        if image {
                            painter.background_image(style, i, origin, intersect(clip, area), None);
                        }
                    });
                    continue;
                }
                let shape = corners.map_or(painted, |r| background_shape(painted, r));
                for ink in fills.into_iter().flatten() {
                    self.add(
                        if shape == painted {
                            space.clip
                        } else {
                            Some(intersect(clip, space.clip))
                        },
                        DisplayItem::Rect {
                            rect: shape,
                            color: ink,
                            radii: corners,
                        },
                    );
                }
                if image {
                    self.background_image(
                        style,
                        i,
                        origin,
                        intersect(clip, space.clip),
                        corners.map(|radii| Round { rect: shape, radii }),
                    );
                }
            }
        }
        if let Some((border, corners, clip, padding)) = shadow {
            self.box_shadows(style, border, corners, clip, Some(padding));
        }
        if widths.to_array().iter().any(|w| *w > 0.0) {
            match b.border_gap.as_deref() {
                // no border behind the rendered legend: draw it around that hole
                Some(gap) => {
                    let origin = b.border_box().translate(space.x, space.y);
                    let hole = gap.hole.translate(origin.x, origin.y);
                    // the border box grown by a pixel for snapping, cut into the four
                    // sides of the hole
                    let (left, top) = (origin.x - 1., origin.y - 1.);
                    let (right, bottom) = (origin.right() + 1., origin.bottom() + 1.);
                    for (x, y, w, h) in [
                        (left, top, hole.x - left, bottom - top),
                        (hole.right(), top, right - hole.right(), bottom - top),
                        (hole.x, top, hole.width, hole.y - top),
                        (hole.x, hole.bottom(), hole.width, bottom - hole.bottom()),
                    ] {
                        if w > 0. && h > 0. {
                            let clip = intersect(LayoutRect::new(x, y, w, h), space.clip);
                            self.border(Some(clip), border_box, widths, radii, style);
                        }
                    }
                }
                None => self.border(space.clip, border_box, widths, radii, style),
            }
        }
    }

    /// Draws a background, or the part of a row's or column's in a cell, cut by the box's
    /// `border-shape`. `draw` gets the clip to draw it in; `space` places the box.
    fn shaped_background(
        &mut self,
        shaped: Option<(&BoxFragment, &BorderShape)>,
        space: Space,
        draw: impl FnOnce(&mut Self, Option<LayoutRect>),
    ) {
        let Some((b, border)) = shaped else {
            return draw(self, space.clip);
        };
        let refer = geometry_box(b, space.x, space.y, border.geometry);
        let shape = resolve_clip_shape(refer, Some(&border.shape));
        if let Some((inside, cut)) = self.begin_cut(shape, space) {
            let outer = std::mem::replace(&mut self.round, inside.round);
            draw(self, inside.clip);
            self.round = outer;
            self.end_cut(cut);
        }
    }

    /// `box-shadow` (css-backgrounds-3 §7.1): outer layers (`inset` is `None`) below the
    /// background, outside the border box; inset layers (`inset` is the padding box) above
    /// it, inside the padding box. The last layer is drawn first. A blurred layer is a
    /// Gaussian (see [`Self::blurred_box_shadow`]). On a rounded box a sharp layer is a ring cut
    /// by a rounded clip (see [`Self::shadow_ring`]): outer ones keep out of the rounded border
    /// box, inset ones keep in the rounded padding box and around a rounded hole.
    fn box_shadows(
        &mut self,
        style: &ComputedValues,
        border_box: Rect,
        radii: Option<Radii>,
        clip: Option<LayoutRect>,
        inset: Option<Rect>,
    ) {
        for layer in style.box_shadow.iter().rev().filter(|l| l.inset == inset.is_some()) {
            let shade = style.resolve_color(layer.color);
            if shade.a == 0 {
                continue;
            }
            let radii = radii.filter(|r| !r.is_zero());
            if layer.blur > 0.0 {
                self.blurred_box_shadow(layer, shade, border_box, radii, clip, inset);
                continue;
            }
            let (area, hole) = match inset {
                None => (
                    shadow_shape(border_box, radii, layer, layer.spread),
                    (border_box, radii),
                ),
                Some(padding) => {
                    let inner = radii.map(|r| padding_radii(border_box, padding, r));
                    ((padding, inner), shadow_shape(padding, inner, layer, -layer.spread))
                }
            };
            let pieces = match (area, hole) {
                ((area, Some(r)), (hole, Some(s))) => {
                    self.shadow_ring(clip, (area, r), (hole, s), color(shade));
                    continue;
                }
                ((area, _), (hole, _)) => outside(area, hole),
            };
            for piece in pieces {
                self.add(
                    clip,
                    DisplayItem::Rect {
                        rect: piece,
                        color: color(shade),
                        radii: None,
                    },
                );
            }
        }
    }

    /// One blurred `box-shadow` layer as a Gaussian (see [`blurred_shadow`]). Outer cells keep
    /// out of the (rounded) border box: plain rectangles beside it, rings cut by its rounded
    /// edge where a cell meets a corner. Inset cells are clipped to the rounded padding box.
    fn blurred_box_shadow(
        &mut self,
        layer: &lhtml_css::values::ComputedBoxShadow,
        shade: Rgba,
        border_box: Rect,
        radii: Option<Radii>,
        clip: Option<LayoutRect>,
        inset: Option<Rect>,
    ) {
        let paint = |c: Rgba, a: u8| {
            let mut c = c;
            c.a = a;
            color(c)
        };
        match inset {
            None => {
                let (shape, shape_radii) = shadow_shape(border_box, radii, layer, layer.spread);
                let region = grown(shape, 1.5 * layer.blur);
                for (cell, a) in blurred_shadow(shape, shape_radii, layer.blur, region, false, shade.a) {
                    for piece in outside(cell, border_box) {
                        self.add(
                            clip,
                            DisplayItem::Rect {
                                rect: piece,
                                color: paint(shade, a),
                                radii: None,
                            },
                        );
                    }
                    let Some(r) = radii else { continue };
                    let x0 = cell.x.max(border_box.x);
                    let y0 = cell.y.max(border_box.y);
                    let x1 = (cell.x + cell.width).min(border_box.x + border_box.width);
                    let y1 = (cell.y + cell.height).min(border_box.y + border_box.height);
                    if x1 <= x0 || y1 <= y0 {
                        continue;
                    }
                    let within = Rect::new(x0, y0, x1 - x0, y1 - y0);
                    if !clear_of_corners(within, border_box, r) {
                        self.shadow_ring(clip, (within, Radii::default()), (border_box, r), paint(shade, a));
                    }
                }
            }
            Some(padding) => {
                let inner = radii
                    .map(|r| padding_radii(border_box, padding, r))
                    .filter(|r| !r.is_zero());
                let (hole, hole_radii) = shadow_shape(padding, inner, layer, -layer.spread);
                let hole_radii = hole_radii.filter(|r| !r.is_zero());
                let round = inner.map(|radii| Round { rect: padding, radii });
                for (cell, a) in blurred_shadow(hole, hole_radii, layer.blur, padding, true, shade.a) {
                    let item = DisplayItem::Rect {
                        rect: cell,
                        color: paint(shade, a),
                        radii: None,
                    };
                    match round {
                        Some(round) if !clear_of_corners(cell, padding, round.radii) => {
                            self.add_in(clip, self.round.and(Some(round)), item)
                        }
                        _ => self.add(clip, item),
                    }
                }
            }
        }
    }

    /// Fills `shape` (rounded by its radii) outside `hole` (rounded too): a solid ring from
    /// `hole` out past `shape`, clipped to `shape`'s rounded edge.
    fn shadow_ring(&mut self, clip: Option<LayoutRect>, shape: (Rect, Radii), hole: (Rect, Radii), color: Color) {
        let (shape, shape_radii) = shape;
        if shape.width <= 0. || shape.height <= 0. {
            return;
        }
        let (hole, hole_radii) = hole;
        // far enough out that the ring covers all of `shape`
        let reach = (shape.x - hole.x).abs()
            + (shape.y - hole.y).abs()
            + shape.width
            + shape.height
            + hole.width
            + hole.height
            + 1.;
        let round = (!shape_radii.is_zero()).then_some(Round {
            rect: shape,
            radii: shape_radii,
        });
        let outer_radii = Radii {
            top_left: Size {
                width: hole_radii.top_left.width + reach,
                height: hole_radii.top_left.height + reach,
            },
            top_right: Size {
                width: hole_radii.top_right.width + reach,
                height: hole_radii.top_right.height + reach,
            },
            bottom_right: Size {
                width: hole_radii.bottom_right.width + reach,
                height: hole_radii.bottom_right.height + reach,
            },
            bottom_left: Size {
                width: hole_radii.bottom_left.width + reach,
                height: hole_radii.bottom_left.height + reach,
            },
        };
        let shape_clip = LayoutRect::new(shape.x, shape.y, shape.width, shape.height);
        let clip = Some(intersect(shape_clip, clip));
        self.add_in(
            clip,
            self.round.and(round),
            DisplayItem::Border {
                rect: grown(hole, reach),
                widths: Sides::all(reach),
                styles: Sides::all(BorderStyle::Solid),
                colors: Sides::all(color),
                radii: Some(outer_radii),
            },
        );
    }

    fn border(
        &mut self,
        clip: Option<LayoutRect>,
        rect: Rect,
        widths: Sides<f32>,
        radii: Option<Radii>,
        style: &ComputedValues,
    ) {
        // Shared cell edges use the two-band equivalents (CSS 2.2 §17.6.3).
        let collapsed = style.display == Display::TableCell && style.border_collapse == BorderCollapse::Collapse;
        let kind = |s| match s {
            CssBorderStyle::Inset if collapsed => BorderStyle::Ridge,
            CssBorderStyle::Outset if collapsed => BorderStyle::Groove,
            _ => border_style(s),
        };
        let styles = Sides {
            top: kind(style.border_top_style),
            right: kind(style.border_right_style),
            bottom: kind(style.border_bottom_style),
            left: kind(style.border_left_style),
        };
        let colors = Sides {
            top: color(style.resolve_color(style.border_top_color)),
            right: color(style.resolve_color(style.border_right_color)),
            bottom: color(style.resolve_color(style.border_bottom_color)),
            left: color(style.resolve_color(style.border_left_color)),
        };
        self.stroke_edges(clip, rect, widths, styles, colors, radii);
    }

    fn stroke_edges(
        &mut self,
        clip: Option<LayoutRect>,
        rect: Rect,
        mut widths: Sides<f32>,
        mut styles: Sides<BorderStyle>,
        colors: Sides<Color>,
        radii: Option<Radii>,
    ) {
        for (s, w) in [
            (&mut styles.top, widths.top),
            (&mut styles.right, widths.right),
            (&mut styles.bottom, widths.bottom),
            (&mut styles.left, widths.left),
        ] {
            *s = pattern::effective_style(*s, w);
        }
        if styles.to_array().into_iter().zip(widths.to_array()).any(|(s, w)| {
            w > 0.
                && (matches!(s, BorderStyle::Dotted | BorderStyle::Dashed | BorderStyle::Double)
                    || radii.is_some()
                        && matches!(
                            s,
                            BorderStyle::Inset | BorderStyle::Outset | BorderStyle::Groove | BorderStyle::Ridge
                        ))
        }) {
            self.patterned(clip, rect, widths, styles, colors, radii.unwrap_or_default());
            return;
        }
        // Halve every side, including solid neighbors, to keep the diagonal
        // joins continuous. Both bands follow the same clip and item budget.
        let split = radii.is_none()
            && styles
                .to_array()
                .into_iter()
                .zip(widths.to_array())
                .any(|(s, w)| w > 0. && matches!(s, BorderStyle::Groove | BorderStyle::Ridge));
        if split {
            for w in [&mut widths.top, &mut widths.right, &mut widths.bottom, &mut widths.left] {
                *w *= 0.5;
            }
        }
        let mut band = |rect, inner| {
            let mut styles = styles;
            let mut colors = colors;
            // The drawer cannot round corners between different colors.
            if radii.is_none() {
                shade_side(&mut styles.top, &mut colors.top, true, inner);
                shade_side(&mut styles.right, &mut colors.right, false, inner);
                shade_side(&mut styles.bottom, &mut colors.bottom, false, inner);
                shade_side(&mut styles.left, &mut colors.left, true, inner);
            }
            self.add(
                clip,
                DisplayItem::Border {
                    rect,
                    widths,
                    styles,
                    colors,
                    radii,
                },
            );
        };
        band(rect, false);
        if split {
            let inner = Rect::new(
                px(rect.x + widths.left),
                px(rect.y + widths.top),
                (rect.width - widths.left - widths.right).max(0.),
                (rect.height - widths.top - widths.bottom).max(0.),
            );
            band(inner, true);
        }
    }

    /// A color uses the actual shaped runs. For images the display list has
    /// no glyph masks, but fixed faces have exact rectangular ink clips.
    fn background_text(
        &mut self,
        children: &[Fragment],
        space: Space,
        fill: Option<Color>,
        image: Option<(&ComputedValues, usize, LayoutRect)>,
    ) {
        for child in children {
            match child {
                // A float or stacking context changes paint order, but its text
                // still contributes to the mask without the child's opacity.
                Fragment::Box(b) if !b.style.position.is_absolute() => {
                    self.background_text(&b.children, space.inside(b, &self.frames), fill, image)
                }
                Fragment::Line(l) => self.background_text(&l.children, space.offset(l.rect), fill, image),
                Fragment::Text(t) if t.style.visibility == Visibility::Visible => {
                    if let Some(ink) = fill {
                        self.text_fragment(t, space, Some(ink));
                    }
                    if let Some((style, i, area)) = image {
                        self.frame = space.frame;
                        self.take_space(&space);
                        let origin = text_origin(t, space);
                        if let Some(BackgroundSource::Gradient(g)) = style.background_image.at(i) {
                            // Row text is laid out in cell content boxes. Row
                            // groups retain their continuous multi-row positioning area.
                            let area = if style.display == Display::TableRow {
                                space.block
                            } else {
                                area
                            };
                            let bounds = if origin.vertical {
                                LayoutRect::new(space.x + t.rect.y, space.y + t.rect.x, t.rect.height, t.rect.width)
                            } else {
                                t.rect.translate(space.x, space.y)
                            };
                            let mut bounds = bounds;
                            if origin.vertical {
                                for g in &t.glyphs {
                                    let Some(face) = self.text.face(g.font) else { continue };
                                    if let Some(shear) =
                                        t.vertical_oblique_transform(t.vertical_oblique_slope(face), origin.point.x)
                                        && let Some(ink) =
                                            t.upright_glyph_bounds(g, self.text, face, (origin.point.x, origin.point.y))
                                    {
                                        bounds = bounds.union(&shear.bounds(ink));
                                    }
                                }
                            }
                            let bounds = snapped(bounds);
                            self.gradient(
                                g,
                                (style, i),
                                area,
                                intersect(bounds, space.clip),
                                None,
                                Some((t, space, origin)),
                            );
                            continue;
                        }
                        for g in &t.glyphs {
                            let Some(face) = self.text.face(g.font) else { continue };
                            if !matches!(&face.source, FaceSource::Builtin(name) if name == "fixed") {
                                continue;
                            }
                            let size = self.text.glyph_size(g.font, glyph_font_size(t, g));
                            if let Some((w, h, top)) = lhtml_text::FixedTextSystem::ink_box(face, g.glyph_id, size) {
                                let (dx, dy) = glyph_offset(origin.vertical, g);
                                let x = (origin.point.x + dx).floor();
                                let y = (origin.point.y + dy).round() - top as f32;
                                let shear = if origin.vertical {
                                    t.vertical_oblique_slope(face)
                                } else {
                                    0.
                                };
                                if let Some(shear) = t.vertical_oblique_transform(shear, origin.point.x) {
                                    let ink = LayoutRect::new(x, y, w as f32, h as f32);
                                    self.background_image_in_glyph((style, i), area, space, ink, shear);
                                } else {
                                    for part in lhtml_text::FixedTextSystem::ink_rects(face, g.glyph_id, size) {
                                        let [left, top, w, h] = part.map(|v| v as f32);
                                        let ink = LayoutRect::new(x + left, y + top, w, h);
                                        self.background_image(style, i, area, intersect(ink, space.clip), None);
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Clip at the slanted ink, then undo the shear so the background keeps
    /// its own positioning and sampling coordinates.
    fn background_image_in_glyph(
        &mut self,
        (style, layer): (&ComputedValues, usize),
        area: LayoutRect,
        space: Space,
        ink: LayoutRect,
        shear: lhtml_layout::Affine,
    ) {
        let clip = intersect(shear.bounds(ink), space.clip);
        if clip.width <= 0. || clip.height <= 0. {
            return;
        }
        let matrix = shear.0.map(|v| v as f32);
        if matrix.iter().any(|v| v.abs() > lhtml_display_list::MAX_COORDINATE)
            || !self.open_clip(space.clip, space.round.and(None), 6)
        {
            return;
        }
        let saved = (
            self.clip.take(),
            std::mem::replace(&mut self.rounds, [None; MAX_ROUNDS + 1]),
            std::mem::take(&mut self.clip_depth),
        );
        let round = std::mem::take(&mut self.round);
        self.list.push(DisplayItem::PushTransform { matrix });
        self.list.push(DisplayItem::PushClip {
            rect: rect(ink),
            radii: None,
        });
        self.list.push(DisplayItem::PushTransform {
            matrix: [1., -matrix[1], 0., 1., 0., -matrix[5]],
        });
        self.open += 3;
        self.background_image(style, layer, area, clip, None);
        self.close_clip();
        self.list.push(DisplayItem::PopTransform);
        self.list.push(DisplayItem::PopClip);
        self.list.push(DisplayItem::PopTransform);
        self.open -= 3;
        (self.clip, self.rounds, self.clip_depth) = saved;
        self.round = round;
    }

    /// Missing, transparent and empty images leave the backdrop for the next blend intact.
    fn layer_paints(&self, style: &ComputedValues, i: usize, area: LayoutRect) -> bool {
        let loaded = |&slot: &usize| self.backgrounds.get(slot).is_some_and(Option::is_some);
        let gradient = match style.background_image.at(i) {
            Some(BackgroundSource::Image(slot, _)) if loaded(slot) => None,
            Some(BackgroundSource::Fallbacks { slots, .. }) if slots.iter().any(loaded) => None,
            Some(BackgroundSource::Gradient(g) | BackgroundSource::Fallbacks { color: Some(g), .. }) => Some(g),
            _ => return false,
        };
        let mut area = match *style.background_attachment.at(i) {
            BackgroundAttachment::Fixed if !style.within_transform => self.viewport,
            _ => area,
        };
        if let Some(g) = gradient {
            if !g
                .stops
                .iter()
                .any(|(c, _)| c.is_some_and(|c| style.resolve_color(c).a > 0))
            {
                return false;
            }
            area = snapped(area);
        }
        let positive = |axis: usize, extent| match *style.background_size.at(i) {
            BackgroundSize::Explicit(s) => s[axis]
                .resolve(Some(extent))
                .map_or(gradient.is_none() || extent > 0., |v| v > 0.),
            _ => extent > 0.,
        };
        positive(0, area.width) && positive(1, area.height)
    }

    /// One opaque colour for a layer whose image is a single colour (a constant
    /// gradient, or `image()` colour with no loaded source) and whose tiles fill
    /// its area, whatever their size: they repeat both ways without a gap.
    fn uniform_layer_color(&self, style: &ComputedValues, i: usize) -> Option<Color> {
        let repeat = style.background_repeat.at(i);
        if [repeat.x, repeat.y]
            .iter()
            .any(|mode| !matches!(mode, RepeatMode::Repeat | RepeatMode::Round))
        {
            return None;
        }
        let g = match style.background_image.at(i) {
            Some(BackgroundSource::Gradient(g)) => g.as_ref(),
            Some(BackgroundSource::Fallbacks {
                color: Some(g), slots, ..
            }) => {
                if slots
                    .iter()
                    .any(|&slot| self.backgrounds.get(slot).is_some_and(Option::is_some))
                {
                    return None;
                }
                g.as_ref()
            }
            _ => return None,
        };
        let mut found = None;
        for (stop, _) in &g.stops {
            let Some(stop) = *stop else {
                continue;
            };
            let ink = color(style.resolve_color(stop));
            match found {
                None => found = Some(ink),
                Some(prev) if prev != ink || g.hue == lhtml_css::values::Hue::Longer => return None,
                _ => {}
            }
        }
        found.filter(|ink| ink.a == 255)
    }

    fn blended(&self, src: Color) -> Color {
        match self.blend_layer {
            Some((mode, dst)) => mix_blend(mode, src, dst),
            None => src,
        }
    }

    /// Size and position the image before clipping it to the painting area.
    fn background_image(
        &mut self,
        style: &ComputedValues,
        i: usize,
        area: LayoutRect,
        clip: LayoutRect,
        curve: Option<Round>,
    ) {
        let slot = match style.background_image.at(i) {
            Some(BackgroundSource::Gradient(g)) => return self.gradient(g, (style, i), area, clip, curve, None),
            Some(BackgroundSource::Image(slot, _)) => *slot,
            Some(BackgroundSource::Fallbacks { slots, color, .. }) => {
                match slots
                    .iter()
                    .find(|slot| self.backgrounds.get(**slot).is_some_and(Option::is_some))
                {
                    Some(&slot) => slot,
                    None => {
                        if let Some(g) = color {
                            return self.gradient(g, (style, i), area, clip, curve, None);
                        }
                        return;
                    }
                }
            }
            _ => return,
        };
        let Some(Some(image)) = self.backgrounds.get(slot) else {
            return;
        };
        // Like content images, tiles follow the EXIF orientation unless told not to.
        let mut image = image.clone();
        if !style.image_from_exif || image.svg.is_some() {
            image.orientation = 1;
        }
        if matches!(image.orientation, 5..=8) {
            std::mem::swap(&mut image.width, &mut image.height);
        }
        let image = &image;
        // Fixed tiles size and position against the viewport. The element (or
        // propagated canvas) still supplies the painting clip and its curve. In a
        // transformed box they scroll with it (css-transforms-1 §3).
        let area = match *style.background_attachment.at(i) {
            BackgroundAttachment::Fixed if !style.within_transform => self.viewport,
            _ => area,
        };
        // A raster tile that fills the positioning area fills its device-pixel-snapped
        // edges (as the box's other decorations do), so no texel is partly covered; any
        // other tile keeps its exact position in the unsnapped area.
        let pixels = snapped(area);
        let (w, h) = tile_size(
            image,
            style,
            i,
            (area.width, area.height),
            (pixels.width, pixels.height),
        );
        let fills = |tile: f32, snapped: f32| image.svg.is_none() && tile == snapped;
        let x_area = if fills(w, pixels.width) { pixels } else { area };
        let y_area = if fills(h, pixels.height) { pixels } else { area };
        let [x, y] = *style.background_position.at(i);
        let repeat = *style.background_repeat.at(i);
        let (x, dx, columns) = pattern::tiles(
            x_area.x + x.resolve(Some(x_area.width - w)),
            w,
            repeat.x,
            (x_area.x, x_area.width),
            (clip.x, clip.width),
        );
        let (y, dy, rows) = pattern::tiles(
            y_area.y + y.resolve(Some(y_area.height - h)),
            h,
            repeat.y,
            (y_area.y, y_area.height),
            (clip.y, clip.height),
        );
        if columns == 0 || rows == 0 {
            return;
        }
        // A raster with just one texel on an axis samples identically across
        // that axis. Stretch it once over adjoining copies, retaining the
        // original clip and any space between tiles. SVG rasterizes at tile size.
        let join = |pixels: f32, size: f32, stride: f32, count: usize| {
            if image.svg.is_none() && image.orientation == 1 && pixels == 1. && stride == size {
                (count as f32 * size, 1)
            } else {
                (size, count)
            }
        };
        let (w, columns) = join(image.width, w, dx, columns);
        let (h, rows) = join(image.height, h, dy, rows);
        // Reserve a complete layer and both clip operations before looping.
        // A huge box with a tiny tile must never expand into an unbounded list.
        let remaining = MAX_ITEMS
            .saturating_sub(self.list.items.len() + self.open + self.clip_cost(Some(clip), self.round.and(curve)));
        // An oriented tile also takes a transform's push and pop.
        let per_tile = if image.orientation > 1 { 3 } else { 1 };
        if columns > remaining / rows / per_tile {
            self.reached(LimitReached::Items);
            return;
        }
        let index = if image.svg.is_some() {
            let Some(index) = self.image_index(image, w, h) else {
                return;
            };
            index
        } else if let Some(&index) = self.background_indices.get(&slot) {
            index
        } else {
            let Some(index) = self.image_index(image, w, h) else {
                return;
            };
            self.background_indices.insert(slot, index);
            index
        };
        for row in 0..rows {
            for column in 0..columns {
                let (bounds, transform) = oriented(
                    image.orientation,
                    LayoutRect::new(x + column as f32 * dx, y + row as f32 * dy, w, h),
                );
                self.draw_in(
                    Some(clip),
                    self.round.and(curve),
                    DisplayItem::Image {
                        image: index,
                        rect: rect(bounds),
                        rendering: ImageRendering::Auto,
                    },
                    transform,
                );
            }
        }
    }

    fn replaced(&mut self, b: &BoxFragment, inside: Space) {
        self.frame = inside.frame;
        if b.style.visibility != Visibility::Visible {
            return;
        }
        if let Some(node) = b.node {
            // the box itself does not move with what it scrolls
            let (x, y) = (inside.x + b.scroll_offset.0, inside.y + b.scroll_offset.1);
            let content = LayoutRect::new(x, y, b.content.width, b.content.height);
            let transparent = b.style.pointer_events == PointerEvents::None;
            let mut hit = inside;
            let (ox, oy) = (x - b.content.x, y - b.content.y);
            if let Some(round) = overflow_clip_round(b, ox, oy, b.border_box().translate(ox, oy)) {
                hit.round = hit.round.with(round);
            }
            self.recorder.content(node, hit.around(), content, transparent);
        }
        let Some(image) = &b.image else {
            return;
        };
        let Some(painted) = b.object_paint_rect() else {
            return;
        };
        let area = (b.content.width, b.content.height);
        let (dx, dy, w, h) = (painted.x, painted.y, painted.width, painted.height);
        // the content draws past the content box only as far as the box's overflow lets it
        self.take_space(&inside);
        let overflow = self.svg_overflow(b, image, inside, LayoutRect::new(inside.x + dx, inside.y + dy, w, h));
        let overflows_content = dx < 0. || dy < 0. || dx + w > area.0 || dy + h > area.1;
        let clip = if overflow != [0; 4]
            || b.style.overflow_not_visible() && (b.style.overflow_clip_margin.margin < 0. || overflows_content)
        {
            let (ox, oy) = (inside.x - b.content.x, inside.y - b.content.y);
            if let Some(round) = overflow_clip_round(b, ox, oy, b.border_box().translate(ox, oy)) {
                self.round = inside.round.with(round);
            }
            Some(intersect(
                overflow_clip_area(b, inside.x - b.content.x, inside.y - b.content.y),
                inside.clip,
            ))
        } else {
            // Content that fits is still trimmed to the content edge's curve
            // (css-backgrounds-3 §5.3) unless the overflow is visible.
            let (ox, oy) = (inside.x - b.content.x, inside.y - b.content.y);
            let border_box = rect(b.border_box().translate(ox, oy));
            if b.style.overflow_not_visible()
                && let Some(outer) = radii(&b.style, &border_box)
            {
                let content = rect(b.content.translate(ox, oy));
                let radii = edge_radii(outer, edge_offsets(border_box, content));
                if !radii.is_zero() {
                    self.round = inside.round.with(Round { rect: content, radii });
                }
            }
            inside.clip
        };
        let Some(index) = self.image_index_overflowing(image, w, h, overflow) else {
            return;
        };
        let [left, top, right, bottom] = overflow.map(|v| v as f32);
        let drawn = LayoutRect::new(
            inside.x + dx - left,
            inside.y + dy - top,
            w + left + right,
            h + top + bottom,
        );
        // Place stored pixels in local coordinates so the clip stays in page space.
        let (bounds, transform) = oriented(image.orientation, drawn);
        self.draw_in(
            clip,
            self.round.and(None),
            DisplayItem::Image {
                image: index,
                rect: rect(bounds),
                rendering: ImageRendering::Auto,
            },
            transform,
        );
    }

    /// How far past its viewport an inline SVG is drawn (left, top, right, bottom, whole
    /// pixels): out to the edges of what its overflow lets show (css-overflow-3 §3, with
    /// `overflow-clip-margin` and paint containment), within the clips around it and the
    /// page. Zero for other images, which their viewport always clips, and when that
    /// raster would pass the decoder's pixel limit.
    fn svg_overflow(&self, b: &BoxFragment, image: &ImageInfo, inside: Space, at: LayoutRect) -> [u32; 4] {
        if !image.inline_svg || image.svg.is_none() || at.width <= 0. || at.height <= 0. {
            return [0; 4];
        }
        let page = LayoutRect::new(
            0.,
            0.,
            self.list.size.width.max(self.list.viewport.width),
            self.list.size.height.max(self.list.viewport.height),
        );
        let shown = intersect(
            intersect(
                overflow_clip_area(b, inside.x - b.content.x, inside.y - b.content.y),
                inside.clip,
            ),
            Some(page),
        );
        if shown.width <= 0. || shown.height <= 0. {
            return [0; 4];
        }
        let reach = |v: f32| v.max(0.).ceil().min(32767.) as u32;
        let overflow = [
            reach(at.x - shown.x),
            reach(at.y - shown.y),
            reach(shown.right() - at.right()),
            reach(shown.bottom() - at.bottom()),
        ];
        let width = u64::from(at.width.round().max(1.) as u32) + u64::from(overflow[0] + overflow[2]);
        let height = u64::from(at.height.round().max(1.) as u32) + u64::from(overflow[1] + overflow[3]);
        if width.max(height) > 32767 || width * height > MAX_SVG_RASTER_PIXELS {
            return [0; 4];
        }
        overflow
    }

    fn image_index(&mut self, image: &ImageInfo, w: f32, h: f32) -> Option<ImageIndex> {
        self.image_index_overflowing(image, w, h, [0; 4])
    }

    fn image_index_overflowing(&mut self, image: &ImageInfo, w: f32, h: f32, overflow: [u32; 4]) -> Option<ImageIndex> {
        let (w, h) = if image.svg.is_some() {
            if w <= 0. || h <= 0. {
                return None;
            };
            (w.max(1.), h.max(1.))
        } else {
            (image.width, image.height)
        };
        // An inline SVG drawn past its viewport names the reach in its URL's fragment and
        // takes the whole raster's size (lhtml_image::svg::overflow_fragment).
        let [left, top, right, bottom] = overflow;
        let url = if overflow == [0; 4] {
            image.url.clone()
        } else {
            format!("{}#{}", image.url, lhtml_image::svg::overflow_fragment(overflow))
        };
        let descriptor = ImageDescriptor {
            url,
            media_type: image.media_type.clone(),
            width: (w.round().max(0.0) as u32).saturating_add(left + right),
            height: (h.round().max(0.0) as u32).saturating_add(top + bottom),
            fingerprint: image.fingerprint.map(Fingerprint),
        };
        if self.list.images.len() >= MAX_IMAGES && !self.list.images.contains(&descriptor) {
            self.reached(LimitReached::Images);
            return None;
        }
        Some(self.list.add_image(descriptor))
    }

    /// A face instance's entry in the font table: the face, and the variations and synthesis
    /// its glyphs were shaped with.
    fn font(&mut self, font: FontId, upright: bool) -> Option<FontIndex> {
        let face = self.text.face(font);
        let upright = upright && face.is_some_and(|face| face.synthesis.oblique_degrees != 0.);
        let key = (font, upright);
        if let Some(index) = self.fonts.get(&key) {
            return *index;
        }
        if self.list.fonts.len() >= MAX_FONTS {
            self.reached(LimitReached::Fonts);
            return None;
        }
        let index = face.map(|face| {
            self.list.add_font(FontDescriptor {
                family: face.family.clone(),
                postscript_name: face.postscript_name.clone(),
                // a font's own numbers can be anything: the list takes them in range
                weight: face.weight.clamp(1, 1000),
                style: match face.style {
                    lhtml_text::FontStyle::Normal => FontStyle::Normal,
                    lhtml_text::FontStyle::Italic => FontStyle::Italic,
                    lhtml_text::FontStyle::Oblique => FontStyle::Oblique,
                },
                stretch: if face.stretch.is_finite() && face.stretch > 0.0 {
                    face.stretch
                } else {
                    100.0
                },
                face_index: face.face_index,
                fingerprint: Fingerprint(face.fingerprint),
                source: match &face.source {
                    FaceSource::System => FontSource::Local,
                    FaceSource::Data => FontSource::Data,
                    FaceSource::Builtin(name) => FontSource::Builtin(name.clone()),
                },
                variations: face
                    .variations
                    .iter()
                    .filter(|v| v.value.is_finite())
                    .take(lhtml_display_list::MAX_VARIATIONS)
                    .map(|v| FontVariation {
                        tag: v
                            .tag
                            .iter()
                            .map(|&b| if (0x20..=0x7e).contains(&b) { b as char } else { ' ' })
                            .collect(),
                        value: v.value,
                    })
                    .collect(),
                synthesis: FontSynthesis {
                    bold: face.synthesis.bold,
                    oblique_degrees: if !upright && face.synthesis.oblique_degrees.is_finite() {
                        face.synthesis.oblique_degrees.clamp(-89.0, 89.0)
                    } else {
                        0.0
                    },
                },
            })
        });
        self.fonts.insert(key, index);
        index
    }

    /// A text fragment as runs, one per font its glyphs use in a row, none longer than
    /// `MAX_RUN_GLYPHS`.
    fn text_lines(&mut self, t: &TextFragment, space: Space, strike: bool, mask: Option<Color>) {
        self.take_space(&space);
        use lhtml_css::properties::SkipSpaces;
        if t.style.text_decorations.is_empty() {
            return;
        }
        let skip = t.style.text_decoration_skip_spaces;
        let width = t.rect.width - t.style.decoration_trim;
        let trim_start = t.style.decoration_start && matches!(skip, SkipSpaces::Start | SkipSpaces::Edges);
        let trim_end = t.style.decoration_end && matches!(skip, SkipSpaces::End | SkipSpaces::Edges);
        let first = if trim_start {
            t.text.len() - t.text.trim_start().len()
        } else {
            0
        };
        let end = if trim_end {
            t.text.trim_end().len()
        } else {
            t.text.len()
        };
        for d in &*t.style.text_decorations {
            let ink = mask.unwrap_or_else(|| color(d.color));
            if ink.a == 0 {
                continue;
            }
            for (enabled, underline, y, h) in [
                (d.line.underline && !strike, true, d.underline, d.thickness),
                (d.line.overline && !strike, false, d.overline, d.thickness),
                (d.line.line_through && strike, false, d.strike, d.strike_thickness),
            ] {
                if !enabled {
                    continue;
                }
                // Vertical underlines start outside the cell. Measure inward
                // from that edge, not from the horizontal alphabetic baseline.
                let vertical_offset = (underline
                    && matches!(t.style.writing_mode, WritingMode::VerticalLr | WritingMode::VerticalRl))
                .then(|| vertical_underline_offset(t));
                let mut start = 0.;
                for (index, g) in t.glyphs.iter().enumerate() {
                    let i = g.cluster as usize;
                    let collision = !strike
                        && t.style.decoration_ink.get(index).is_some_and(|&(top, bottom)| {
                            top < bottom
                                && match vertical_offset {
                                    Some(offset) => offset < 0. && offset + h > top - bottom,
                                    // Include ink touching the stroke, even
                                    // when rounding leaves no overlap.
                                    None => y <= bottom && y + h >= top,
                                }
                        });
                    let gap = collision
                        || i < first
                        || i >= end
                        || (skip == SkipSpaces::All
                            && t.text
                                .get(i..)
                                .and_then(|s| s.chars().next())
                                .is_some_and(char::is_whitespace));
                    if gap {
                        // css-text-decor-4 §5.4: ink is skipped with a small distance on either side.
                        let margin = if collision { h } else { 0. };
                        let end = (g.x - margin).min(width);
                        if end > start {
                            self.decoration_span(t, space, d, ink, (strike, underline, y, h), start..end);
                        }
                        start = (g.x + g.advance + margin).max(start);
                    }
                }
                self.decoration_span(t, space, d, ink, (strike, underline, y, h), start..width);
            }
        }
    }

    fn decoration_span(
        &mut self,
        t: &TextFragment,
        space: Space,
        d: &lhtml_css::properties::TextDecoration,
        ink: Color,
        (strike, underline, y, h): (bool, bool, f32, f32),
        span: std::ops::Range<f32>,
    ) {
        use lhtml_css::properties::DecorationStyle::*;
        let start = span.start;
        let advance = span.end - start;
        if advance <= 0. {
            return;
        }
        let [left, right] = d.trim;
        let right_edge = t.rect.width - t.style.decoration_trim;
        let end = if start + advance >= right_edge {
            right_edge - right
        } else {
            (start + advance).min(right_edge - right)
        };
        let start = if start == 0. { left } else { start.max(left) };
        let advance = end - start;
        if advance <= 0. {
            return;
        }
        let (width, step) = match d.style {
            Solid | Double => (advance, advance),
            Dotted => (h, 2. * h),
            Dashed => (3. * h, 5. * h),
            Wavy => (h, h),
        };
        // Preserve pattern phase through nested inline fragments.
        let phase = if matches!(d.style, Dotted | Dashed | Wavy) {
            d.phase + start
        } else {
            0.
        };
        let first = (phase / step).ceil();
        let shift = first * step - phase;
        let count = if d.style == Double {
            2
        } else {
            ((advance - shift) / step).ceil() as usize
        };
        for i in 0..count {
            if i >= MAX_ITEMS || self.list.items.len() + self.open >= MAX_ITEMS {
                self.reached(LimitReached::Items);
                return;
            }
            let (x, dy) = match d.style {
                Double => (0., 2. * h * i as f32),
                Wavy => (
                    shift + step * i as f32,
                    h * [0., 0.75, 0., -0.75][(first as usize % 4 + i) % 4],
                ),
                _ => (shift + step * i as f32, 0.),
            };
            let remaining = if matches!(d.style, Dotted | Dashed | Wavy) && end == right_edge && right == 0. {
                advance.max(d.line_width - phase)
            } else {
                advance
            };
            let w = width.min(remaining - x);
            let radii = (d.style == Dotted).then(|| {
                let r = Size {
                    width: w / 2.,
                    height: h / 2.,
                };
                Radii {
                    top_left: r,
                    top_right: r,
                    bottom_left: r,
                    bottom_right: r,
                }
            });
            use lhtml_css::properties::UnderlinePosition;
            let bounds = if t.style.writing_mode == WritingMode::HorizontalTb {
                LayoutRect::new(space.x + t.rect.x + start + x, space.y + t.baseline + y + dy, w, h)
            } else {
                // In vertical text the underline offset is on the x axis.
                // Orthogonal inlines have their own formatting context.
                let upwards = t.style.writing_mode == WritingMode::SidewaysLr;
                let vertical = matches!(t.style.writing_mode, WritingMode::VerticalLr | WritingMode::VerticalRl)
                    && t.style.text_orientation != TextOrientation::Sideways;
                let right = upwards
                    || vertical
                        && match t.style.text_underline_position {
                            UnderlinePosition::Right
                            | UnderlinePosition::UnderRight
                            | UnderlinePosition::FromFontRight => true,
                            UnderlinePosition::Left
                            | UnderlinePosition::UnderLeft
                            | UnderlinePosition::FromFontLeft => false,
                            _ => t
                                .style
                                .language
                                .as_deref()
                                .and_then(|s| s.split('-').next())
                                .is_some_and(|lang| ["ja", "ko", "mn"].iter().any(|l| lang.eq_ignore_ascii_case(l))),
                        };
                let along = t.rect.x;
                let cross = if strike {
                    (t.font_size - h) * 0.5
                } else if underline {
                    let offset = vertical_underline_offset(t);
                    if right { t.font_size + offset } else { -offset - h }
                } else if right {
                    -h
                } else {
                    t.font_size
                };
                let inline = if upwards {
                    space.block.height - along - start - x - w
                } else {
                    along + start + x
                };
                // The em box stands in the middle of the text's part of the column.
                let em_box = t.rect.y + (t.rect.height - t.font_size) * 0.5;
                LayoutRect::new(space.x + em_box + cross + dy, space.y + inline, h, w)
            };
            self.add(
                space.clip,
                DisplayItem::Rect {
                    rect: rect(bounds),
                    color: ink,
                    radii,
                },
            );
        }
    }

    /// A solid background clipped to text uses the same glyphs, emphasis and
    /// decoration geometry as foreground text, without its shadows or colors.
    fn text_fragment(&mut self, t: &TextFragment, space: Space, mask: Option<Color>) {
        self.take_space(&space);
        self.frame = space.frame;
        if t.style.visibility != Visibility::Visible {
            return;
        }
        if mask.is_none()
            && t.style.pointer_events != PointerEvents::None
            && let Some(node) = t.node
        {
            let at = (space.x, space.y);
            for (cell, shear) in t.hit_regions(self.text, at) {
                self.recorder.text(node, space.around(), cell, shear, at);
            }
        }
        if t.glyphs.is_empty() {
            return;
        }
        let origin = text_origin(t, space);
        // `text-shadow` (css-text-decor-3 §4): copies of the glyphs and their decorations
        // below the text and all of its decorations, the first layer on top; a blur is
        // not drawn (the copy stays sharp).
        let shadows = if mask.is_some() {
            &[][..]
        } else {
            &t.style.text_shadow[..]
        };
        for layer in shadows.iter().rev() {
            let shade = t.style.resolve_color(layer.color);
            if shade.a == 0 {
                continue;
            }
            let at = TextOrigin {
                point: Point {
                    x: origin.point.x + px(layer.x),
                    y: origin.point.y + px(layer.y),
                },
                ..origin
            };
            let shifted = Space {
                x: space.x + px(layer.x),
                y: space.y + px(layer.y),
                ..space
            };
            self.text_lines(t, shifted, false, Some(color(shade)));
            if !self.text_runs(t, space, at, color(shade), true) {
                return;
            }
            if let Some(marks) = &t.emphasis
                && !self.text_runs(marks, space, emphasis_origin(marks, at), color(shade), true)
            {
                return;
            }
            self.text_lines(t, shifted, true, Some(color(shade)));
        }
        self.text_lines(t, space, false, mask);
        let fill = mask.unwrap_or_else(|| color(t.style.resolve_color(t.style.text_fill_color)));
        if fill.a != 0 && !self.text_runs(t, space, origin, fill, mask.is_some()) {
            return;
        }
        if let Some(marks) = &t.emphasis {
            let ink = mask.unwrap_or_else(|| color(t.style.resolve_color(t.style.text_emphasis_color)));
            let at = emphasis_origin(marks, origin);
            if ink.a != 0 && !self.text_runs(marks, space, at, ink, mask.is_some()) {
                return;
            }
        }
        self.text_lines(t, space, true, mask);
    }

    /// The glyphs of `t` drawn at `origin` in `ink`, one run per font; `false` once the
    /// glyph budget is spent.
    fn text_runs(&mut self, t: &TextFragment, space: Space, origin: TextOrigin, ink: Color, mask: bool) -> bool {
        let mut start = 0;
        while start < t.glyphs.len() {
            let font = t.glyphs[start].font;
            let shaped = glyph_font_size(t, &t.glyphs[start]);
            let end = t.glyphs[start..]
                .iter()
                .take(MAX_RUN_GLYPHS)
                .position(|g| g.font != font || glyph_font_size(t, g) != shaped)
                .map_or((start + MAX_RUN_GLYPHS).min(t.glyphs.len()), |n| start + n);
            let glyphs = &t.glyphs[start..end];
            if self.glyphs + glyphs.len() > MAX_GLYPHS {
                self.reached(LimitReached::Glyphs);
                return false;
            }
            let size = self.text.glyph_size(font, shaped);
            let face = self.text.face(font);
            let transform = face
                .filter(|_| origin.vertical)
                .and_then(|face| t.vertical_oblique_transform(t.vertical_oblique_slope(face), origin.point.x))
                .map(|transform| transform.0.map(|v| v as f32));
            // Xiu reserves a 512 x 256 atlas region for page glyphs. The ink of the
            // built-in fixed face is rectangles, so larger masks can be drawn
            // directly, with the same pixel placement and no bitmap allocation.
            const PAGE_GLYPH_HEIGHT: f32 = 256.;
            let oversized = face.filter(|_| size.round() > PAGE_GLYPH_HEIGHT);
            if let Some(face) =
                oversized.filter(|face| matches!(&face.source, FaceSource::Builtin(name) if name == "fixed"))
            {
                self.glyphs += glyphs.len();
                for g in glyphs {
                    let Some((_, _, top)) = lhtml_text::FixedTextSystem::ink_box(face, g.glyph_id, size) else {
                        continue;
                    };
                    let (dx, dy) = glyph_offset(origin.vertical, g);
                    let x = (origin.point.x + dx).floor();
                    let y = (origin.point.y + dy).round() - top as f32;
                    for part in lhtml_text::FixedTextSystem::ink_rects(face, g.glyph_id, size) {
                        let [left, top, width, height] = part.map(|v| v as f32);
                        self.draw_in(
                            space.clip,
                            space.round.and(None),
                            DisplayItem::Rect {
                                rect: Rect::new(px(x + left), px(y + top), width, height),
                                color: ink,
                                radii: None,
                            },
                            transform,
                        );
                    }
                }
            } else if let Some(index) = self.font(font, origin.vertical) {
                // the run's text: from its first cluster to the next run's (clusters only
                // ever grow in left-to-right text; otherwise the whole fragment's text)
                let first = glyphs.iter().map(|g| g.cluster).min().unwrap_or(0) as usize;
                let last = t.glyphs.get(end).map_or(t.text.len(), |g| g.cluster as usize);
                let monotonic = glyphs.windows(2).all(|w| w[0].cluster <= w[1].cluster);
                let (text, base) = match t.text.get(first..last) {
                    Some(slice) if monotonic && glyphs.last().is_none_or(|g| g.cluster as usize <= last) => {
                        (slice.to_string(), first as u32)
                    }
                    _ => (t.text.clone(), 0),
                };
                self.glyphs += glyphs.len();
                let run = TextRun {
                    font: index,
                    size,
                    color: ink,
                    origin: origin.point,
                    glyphs: glyphs
                        .iter()
                        .map(|g| {
                            let (x, y) = glyph_offset(origin.vertical, g);
                            Glyph { id: g.glyph_id, x, y }
                        })
                        .collect(),
                    text,
                    clusters: glyphs.iter().map(|g| g.cluster - base).collect(),
                };
                if let Some(face) = self.text.face(font)
                    && let Some(colors) = &face.color
                {
                    let family = colors.family.as_deref().unwrap_or(&face.family);
                    let palette = GlyphPalette::new(colors, family, &t.style, &t.style.font_palette);
                    if !self.color_run(run, space, transform, colors, palette, mask) {
                        return false;
                    }
                } else {
                    self.draw_in(space.clip, space.round.and(None), DisplayItem::Text(run), transform);
                }
            }
            start = end;
        }
        true
    }

    // CSS Fonts 4, Color Font Support: paint COLR outlines in order at
    // the same origin. Composite the glyph before applying text alpha,
    // including when a layer uses the foreground (palette index 0xffff).
    fn color_run(
        &mut self,
        run: TextRun,
        space: Space,
        transform: Option<[f32; 6]>,
        font: &lhtml_text::ColorFont,
        palette: GlyphPalette<'_>,
        mask: bool,
    ) -> bool {
        let mut ink = run.color;
        let opacity = f32::from(ink.a) / 255.;
        ink.a = 255;
        // Each logical cluster belongs to its first painted outline.
        // Visual order may differ from the order of the UTF-8 offsets.
        let mut offsets = run.clusters.clone();
        offsets.sort_unstable();
        offsets.dedup();
        let mut emitted = vec![false; offsets.len()];
        for (glyph, cluster) in run.glyphs.iter().zip(&run.clusters) {
            let at = offsets.binary_search(cluster).expect("cluster from this run");
            let end = offsets.get(at + 1).map_or(run.text.len(), |v| *v as usize);
            let layers = font.layers(glyph.id);
            let count = layers.map_or(1, <[_]>::len);
            if self.glyphs + count - 1 > MAX_GLYPHS {
                self.reached(LimitReached::Glyphs);
                return false;
            }
            self.glyphs += count - 1;
            let group = count > 1 && opacity < 1.;
            if group && self.layers >= MAX_LAYERS {
                self.reached(LimitReached::Layers);
            }
            let group = group && self.layers < MAX_LAYERS;
            if !self.open_clip(
                space.clip,
                space.round.and(None),
                count * (1 + 2 * usize::from(transform.is_some())) + 2 * usize::from(group),
            ) {
                return false;
            }
            if group {
                self.list.push(DisplayItem::PushStackingContext { z_index: 0, opacity });
                self.open += 1;
            }
            for i in 0..count {
                let (id, mut color) = match layers {
                    Some(layers) => (u32::from(layers[i].0), palette.color(layers[i].1, ink)),
                    None => (glyph.id, ink),
                };
                if mask {
                    color = Color { a: color.a, ..ink };
                }
                if !group {
                    color.a = (f32::from(color.a) * opacity).round() as u8;
                }
                // Preserve the logical text once, regardless of layer count.
                let text = if std::mem::replace(&mut emitted[at], true) {
                    String::new()
                } else {
                    run.text.get(*cluster as usize..end).unwrap_or_default().to_owned()
                };
                self.draw_in(
                    space.clip,
                    space.round.and(None),
                    DisplayItem::Text(TextRun {
                        font: run.font,
                        size: run.size,
                        origin: run.origin,
                        color,
                        glyphs: vec![Glyph { id, ..*glyph }],
                        text,
                        clusters: vec![0],
                    }),
                    transform,
                );
            }
            if group {
                self.list.push(DisplayItem::PopStackingContext);
                self.open -= 1;
            }
        }
        true
    }
}

enum GlyphPalette<'a> {
    Base(&'a [[u8; 4]], Option<&'a lhtml_css::properties::PaletteValues>),
    Mix(Box<[Self; 2]>, [f32; 2]),
}

impl<'a> GlyphPalette<'a> {
    fn new(
        font: &'a lhtml_text::ColorFont,
        family: &str,
        style: &'a ComputedValues,
        palette: &lhtml_css::properties::FontPalette,
    ) -> Self {
        use lhtml_css::properties::{FontPalette, PaletteBase};
        let name = match palette {
            FontPalette::Name(n) => n,
            FontPalette::Mix(m) => {
                return Self::Mix(
                    Box::new([
                        Self::new(font, family, style, &m.left),
                        Self::new(font, family, style, &m.right),
                    ]),
                    m.weights,
                );
            }
        };
        let values = style.font_rules.palette(name, family);
        let base = match name.as_ref() {
            "light" => PaletteBase::Light,
            "dark" => PaletteBase::Dark,
            _ => values.map_or(PaletteBase::Index(0), |v| v.base),
        };
        let index = match base {
            PaletteBase::Light => font.background_palette(false),
            PaletteBase::Dark => font.background_palette(true),
            PaletteBase::Index(n) => n as usize,
        };
        Self::Base(font.palette(index), values)
    }

    fn color(&self, index: u16, ink: Color) -> Color {
        if index == u16::MAX {
            return ink;
        }
        match self {
            Self::Base(base, values) => {
                let Some(&[r, g, b, a]) = base.get(usize::from(index)) else {
                    return ink;
                };
                values
                    .and_then(|v| v.colors.get(&index))
                    .copied()
                    .map_or(Color::rgba(r, g, b, a), color)
            }
            Self::Mix(pair, [a, b]) => {
                // CSS Fonts 4 palette-mix interpolates corresponding entries
                // with the color-mix percentage and premultiplication rules.
                let rgba = |p: &Self| {
                    let c = p.color(index, ink);
                    Rgba::new(c.r, c.g, c.b, c.a)
                };
                let sum = a + b;
                let mut c =
                    lhtml_css::values::Space::Srgb.mix(Default::default(), rgba(&pair[0]), rgba(&pair[1]), b / sum);
                c.a = (f32::from(c.a) * (sum / 100.).min(1.)).round() as u8;
                color(c)
            }
        }
    }
}

/// The size a glyph is drawn at: its own shaped size (a fallback face under
/// `font-size-adjust`), or the fragment's for a glyph that names none.
fn glyph_font_size(t: &TextFragment, g: &lhtml_text::ShapedGlyph) -> f32 {
    if g.size > 0. { g.size } else { t.font_size }
}
