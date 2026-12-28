//! Layout for the page renderer: the styled document's boxes, laid out in a viewport, as a tree
//! of positioned fragments.
//!
//! # What this crate owns
//!
//! - The box tree ([`build_box_tree`]): which boxes the styled document generates (CSS
//!   Display 3, CSS 2.1 9.2): block containers, inline boxes, text, line breaks, atomic
//!   inlines and replaced elements, anonymous blocks around inline content next to blocks,
//!   and white space processed (CSS Text 3, 4.1.1).
//! - Formatting contexts ([`layout`]): block layout (widths and heights by CSS 2.1 10.3.3
//!   and 10.6.3, `box-sizing`, min and max sizes, margin collapsing by 8.3.1) and inline
//!   layout (line breaking at UAX #14's opportunities, the line box's height from the strut
//!   and each inline box's `line-height`, `text-align`), shrink-to-fit widths for
//!   `inline-block`, and replaced elements' used sizes (10.3.2 and 10.6.2).
//! - The fragment tree ([`FragmentTree`]): every box's position and size after layout, the
//!   input to painting and to hit testing.
//! - The interface for replaced content's sizes ([`IntrinsicSizes`]): the engine says what
//!   an `img` shows and how big it is; this crate never fetches or decodes.
//!
//! # What it must not do
//!
//! - Parse, style, fetch or decode: it reads the DOM, the computed styles and the
//!   [`IntrinsicSizes`] it is given.
//! - Shape or measure text itself: every glyph and font metric comes through
//!   `lhtml-text`'s [`TextSystem`](lhtml_text::TextSystem).
//! - Paint: `lhtml-paint` turns fragments into the display list.
//!
//! # State of this crate
//!
//! Normal flow, floats, tables, flex and grid containers, columns, and vertical and right-to-left
//! text are laid out. Incremental relayout reuses unchanged block measurements on normal-flow pages
//! only.

#![forbid(unsafe_code)]

mod box_tree;
mod float;
mod flow;
mod fragment;
mod inline;
#[allow(dead_code)]
mod marker;
mod positioned;
mod zoom;

use lhtml_css::ComputedValues;
use lhtml_css::properties::{FontFamily, FontOpticalSizing, GenericFamily};
use lhtml_text::{Family, FontQuery, FontStyle};

pub use box_tree::{
    BoxId, BoxKind, BoxTree, ControlContent, ImageInfo, IntrinsicSizes, LayoutBox, MAX_BOX_DEPTH, Mark, NoImages,
    ReplacedContent, StyleSwap, build_box_tree, build_box_tree_with_metrics,
};
pub use flow::{BlockMeasurements, Viewport, layout, layout_changed};
pub use fragment::{
    Affine, BorderGap, BoxFragment, Fragment, FragmentKind, FragmentTree, LineFragment, ScrollBar, Scrolled, Sides,
    TextFragment, UsedTracks, overflow_sides,
};

/// Maximum fragments from one node, including the inline boxes reopened by
/// its line breaks. Also bounds white-space pieces made from one text node.
pub const MAX_FRAGMENTS_PER_NODE: usize = 1 << 14;
/// The document's box arena and fragment tree each have this many slots.
pub const MAX_FRAGMENTS: usize = 1 << 17;
/// UTF-8 bytes of text in the box tree. This bounds the input to shaping,
/// word subdivision and the pending pieces of a single unwrapped line.
pub const MAX_LAYOUT_TEXT_BYTES: usize = 1 << 20;
/// Glyphs retained in text fragments. The shaping cache can hold both
/// the whole word and its subdivisions, with a separate ceiling of twice this.
pub const MAX_LAYOUT_GLYPHS: usize = 1 << 20;

/// A point in CSS px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// A size in CSS px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

/// A rectangle in CSS px, y down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect { x, y, width, height }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn translate(&self, dx: f32, dy: f32) -> Rect {
        Rect {
            x: self.x + dx,
            y: self.y + dy,
            ..*self
        }
    }

    /// The rectangle grown by the edges on each side.
    pub fn outset(&self, edges: &Edges) -> Rect {
        Rect {
            x: self.x - edges.left,
            y: self.y - edges.top,
            width: self.width + edges.horizontal(),
            height: self.height + edges.vertical(),
        }
    }

    /// The smallest rectangle holding both.
    pub fn union(&self, other: &Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect {
            x,
            y,
            width: self.right().max(other.right()) - x,
            height: self.bottom().max(other.bottom()) - y,
        }
    }
}

/// Widths on a box's four sides (margins, borders, padding), in CSS px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Edges {
    pub const ZERO: Edges = Edges {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    };

    pub fn horizontal(&self) -> f32 {
        self.left + self.right
    }

    pub fn vertical(&self) -> f32 {
        self.top + self.bottom
    }

    pub(crate) fn add(self, other: Edges) -> Edges {
        Edges {
            top: self.top + other.top,
            right: self.right + other.right,
            bottom: self.bottom + other.bottom,
            left: self.left + other.left,
        }
    }
}

/// Scale glyphs and face-relative units without changing the computed em.
pub fn font_unit_metrics(
    style: &ComputedValues,
    metrics: Option<lhtml_text::FontMetrics>,
) -> lhtml_css::values::FontUnitMetrics {
    let scale = if style.font_size > 0. {
        used_font_size(style, metrics) / style.font_size
    } else {
        1.
    };
    // the same whole pixels that a line is made of (`Layout::font_info`)
    let normal_line = |m: lhtml_text::FontMetrics| {
        let px = |part: f32| (part * scale * style.font_size).round();
        (px(m.ascent) + px(m.descent) + whole_line_gap(m.line_gap * scale * style.font_size)) / style.font_size
    };
    lhtml_css::values::FontUnitMetrics {
        x_height: style
            .source_x_height
            .or_else(|| metrics.map(|m| m.x_height))
            .map(|height| height * scale),
        cap_height: metrics.map(|m| m.cap_height * scale),
        zero_advance: metrics.and_then(|m| m.zero_advance).map(|advance| advance * scale),
        // at no size any factor gives a line of nothing
        normal_line_height: metrics.map(|m| if style.font_size > 0. { normal_line(m) } else { 1. }),
    }
}

fn used_font_size(style: &ComputedValues, metrics: Option<lhtml_text::FontMetrics>) -> f32 {
    use lhtml_css::properties::{FontSizeAdjust, FontSizeAdjustMetric as M};
    let (target, metric) = match style.font_size_adjust {
        // Unresolved (no box tree pass): the element's own face, so its size is kept.
        FontSizeAdjust::None | FontSizeAdjust::FromFont(_) | FontSizeAdjust::FromFontInherited(_) => {
            return style.font_size;
        }
        FontSizeAdjust::ExHeight(n) => (n, M::ExHeight),
        FontSizeAdjust::CapHeight(n) => (n, M::CapHeight),
        FontSizeAdjust::ChWidth(n) => (n, M::ChWidth),
        FontSizeAdjust::IcWidth(n) => (n, M::IcWidth),
        FontSizeAdjust::IcHeight(n) => (n, M::IcHeight),
    };
    let aspect = font_aspect(style, metric, metrics);
    lhtml_text::adjusted_font_size(style.font_size, target, aspect).min(lhtml_css::MAX_FONT_SIZE)
}

/// The run's `font-size-adjust`, for the text system to size each fallback face by its own
/// aspect; `None` when unset or not yet resolved to a number.
pub(crate) fn size_adjust(style: &ComputedValues) -> Option<lhtml_text::SizeAdjust> {
    use lhtml_css::properties::FontSizeAdjust;
    use lhtml_text::SizeAdjustMetric as M;
    let (target, metric) = match style.font_size_adjust {
        FontSizeAdjust::None | FontSizeAdjust::FromFont(_) | FontSizeAdjust::FromFontInherited(_) => return None,
        FontSizeAdjust::ExHeight(n) => (n, M::ExHeight),
        FontSizeAdjust::CapHeight(n) => (n, M::CapHeight),
        FontSizeAdjust::ChWidth(n) => (n, M::ChWidth),
        FontSizeAdjust::IcWidth(n) => (n, M::IcWidth),
        FontSizeAdjust::IcHeight(n) => (n, M::IcHeight),
    };
    Some(lhtml_text::SizeAdjust {
        metric,
        target,
        size: style.font_size,
    })
}

/// The primary face's aspect for a `font-size-adjust` metric, with the CSS fallbacks.
fn font_aspect(
    style: &ComputedValues,
    metric: lhtml_css::properties::FontSizeAdjustMetric,
    metrics: Option<lhtml_text::FontMetrics>,
) -> f32 {
    use lhtml_css::properties::FontSizeAdjustMetric as C;
    use lhtml_text::SizeAdjustMetric as M;
    let metric = match metric {
        C::ExHeight => M::ExHeight,
        C::CapHeight => M::CapHeight,
        C::ChWidth => M::ChWidth,
        C::IcWidth => M::IcWidth,
        C::IcHeight => M::IcHeight,
    };
    match (metric, style.source_x_height, metrics) {
        (M::ExHeight, Some(height), _) => height,
        (_, _, Some(m)) => m.aspect(metric),
        // No face: the CSS fallbacks.
        (M::CapHeight, ..) => 0.7,
        (M::IcWidth | M::IcHeight, ..) => 1.,
        _ => 0.5,
    }
}

/// `font-size-adjust: from-font` as numbers, each from the declaring element's face.
pub(crate) fn resolve_from_font(tree: &BoxTree, text: &mut dyn lhtml_text::TextSystem) -> Option<BoxTree> {
    tree.resolve_from_font(|style, metric| {
        let metrics = text.match_font(&font_query(style)).and_then(|font| text.metrics(font));
        font_aspect(style, metric, metrics)
    })
}

fn web_settings(style: &ComputedValues) -> std::sync::Arc<[lhtml_text::WebSettings]> {
    use lhtml_css::properties::FaceStyle;
    use lhtml_text::{FaceSelector, FontFeature, WebSettings};
    let mut settings = Vec::new();
    for (face, features, axes) in &style.font_rules.descriptors {
        if !style
            .font_family
            .iter()
            .any(|f| matches!(f, FontFamily::Named(name) if name.eq_ignore_ascii_case(&face.family)))
        {
            continue;
        }
        settings.push(WebSettings {
            family: face.family.clone(),
            face: Some(FaceSelector {
                weight: face.weight,
                explicit_weight: face.explicit_weight,
                oblique_range: face.oblique_range,
                stretch: face.stretch,
                unicode_range: face.unicode_range.clone(),
                style: match face.style {
                    FaceStyle::Normal => FontStyle::Normal,
                    FaceStyle::Italic => FontStyle::Italic,
                    FaceStyle::Oblique => FontStyle::Oblique,
                },
            }),
            features: features
                .iter()
                .map(|(&tag, &value)| FontFeature { tag, value })
                .collect(),
            variations: axes.clone(),
        });
    }
    if !style.font_variant_alternates.is_empty() {
        for family in style.font_family.iter().take(64) {
            let FontFamily::Named(name) = family else { continue };
            let features = style.font_rules.named_features(name, &style.font_variant_alternates);
            if !features.is_empty() {
                settings.push(WebSettings {
                    family: name.clone(),
                    face: None,
                    features: features
                        .into_iter()
                        .map(|(tag, value)| FontFeature { tag, value })
                        .collect(),
                    variations: Default::default(),
                });
            }
        }
    }
    settings.into()
}

/// The font matching inputs and variation coordinates for an element's text.
pub fn font_query(style: &ComputedValues) -> FontQuery {
    let families = style
        .font_family
        .iter()
        .map(|family| match family {
            FontFamily::Named(name) => Family::Named(name.clone()),
            FontFamily::Generic(GenericFamily::Serif) => Family::Serif,
            FontFamily::Generic(GenericFamily::SansSerif) => Family::SansSerif,
            FontFamily::Generic(GenericFamily::Monospace) => Family::Monospace,
            FontFamily::Generic(GenericFamily::Cursive) => Family::Cursive,
            FontFamily::Generic(GenericFamily::Fantasy) => Family::Fantasy,
            FontFamily::Generic(GenericFamily::SystemUi) => Family::SystemUi,
        })
        .collect();
    let mut variations = style.font_variation_settings.clone();
    if let lhtml_css::properties::FontStyle::ObliqueAngle(angle) = style.font_style
        && !variations.contains_key(b"slnt")
    {
        // OpenType's positive slant runs opposite to CSS oblique angles.
        std::sync::Arc::make_mut(&mut variations).insert(*b"slnt", -angle);
    }
    FontQuery {
        families,
        web_settings: web_settings(style),
        automatic_slant: matches!(style.font_style, lhtml_css::properties::FontStyle::ObliqueAngle(_))
            && !style.font_variation_settings.contains_key(b"slnt"),
        synthesis: lhtml_text::SynthesisOptions {
            weight: style.font_synthesis_weight,
            style: style.font_synthesis_style == "auto"
                || style.font_synthesis_style == "oblique-only"
                    && matches!(
                        style.font_style,
                        lhtml_css::properties::FontStyle::Oblique | lhtml_css::properties::FontStyle::ObliqueAngle(_)
                    ),
            oblique_only: style.font_synthesis_style == "oblique-only",
            small_caps: style.font_synthesis_small_caps
                && matches!(
                    style.font_variant_caps,
                    lhtml_css::properties::FontVariantCaps::SmallCaps
                        | lhtml_css::properties::FontVariantCaps::AllSmallCaps
                        | lhtml_css::properties::FontVariantCaps::PetiteCaps
                        | lhtml_css::properties::FontVariantCaps::AllPetiteCaps
                ),
            position: style.font_synthesis_position && style.font_variant_position != "normal",
        },
        weight: style.font_weight,
        style: match style.font_style {
            lhtml_css::properties::FontStyle::Normal => FontStyle::Normal,
            lhtml_css::properties::FontStyle::Italic => FontStyle::Italic,
            lhtml_css::properties::FontStyle::Oblique | lhtml_css::properties::FontStyle::ObliqueAngle(_) => {
                FontStyle::Oblique
            }
        },
        stretch: style.font_stretch,
        variations,
        optical_size: (style.font_optical_sizing == FontOpticalSizing::Auto).then_some(style.font_size),
    }
}

/// A font's line gap in whole pixels. An exact half goes down: the descent's half has gone up
/// already, and both up would make the line a pixel higher than the font asks for.
pub(crate) fn whole_line_gap(px: f32) -> f32 {
    (px - 0.5).ceil()
}
