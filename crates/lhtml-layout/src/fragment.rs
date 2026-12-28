//! The fragment tree: boxes after layout, positioned and sized.
//!
//! Positions are relative: a box fragment's content rectangle is relative to its parent's
//! content box (the root's to the canvas origin), a line's to its block's content box, and
//! what sits in a line to the line's top left. Painting adds the offsets up on its way down.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use lhtml_css::properties::{Direction, Position, ScrollbarWidth};
use lhtml_css::{ComputedValues, Rgba};
use lhtml_dom::{Document, NodeId};
use lhtml_text::ShapedGlyph;

use crate::box_tree::ImageInfo;
use crate::{Edges, Rect, Size};

/// What a box fragment is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FragmentKind {
    /// Temporary static position, resolved before returning the fragment tree.
    Placeholder(crate::BoxId),
    /// A flex child's static rectangle, in physical x/y order.
    FlexPlaceholder(crate::BoxId, [FlexStaticAxis; 2]),
    /// Static rectangle and alignment resolved after absolute sizing.
    GridPlaceholder(
        crate::BoxId,
        lhtml_css::properties::Alignment,
        lhtml_css::properties::Alignment,
        lhtml_css::properties::Direction,
        bool,
    ),
    Block,
    AnonymousBlock,
    /// One line's piece of an inline box. Positioned pieces own their content,
    /// otherwise the content follows the fragment in the line.
    Inline,
    InlineBlock,
    Replaced,
}

/// The flex alignment and its logical and physical axis reversals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FlexStaticAxis {
    pub(crate) align: lhtml_css::properties::Alignment,
    pub(crate) reverse: bool,
    pub(crate) flip: bool,
}

/// A box after layout.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxFragment {
    pub kind: FragmentKind,
    pub node: Option<NodeId>,
    pub style: Arc<ComputedValues>,
    /// The content box, relative to the parent's content box (or to the line).
    pub content: Rect,
    pub padding: Edges,
    pub border: Edges,
    pub margin: Edges,
    /// Children, relative to this fragment's content box.
    pub children: Arc<Vec<Fragment>>,
    /// What a replaced element shows.
    pub image: Option<ImageInfo>,
    /// A scroll container's scrollable overflow rectangle (css-overflow-3 §2.2), in its
    /// children's coordinates (relative to the content box): its padding box joined with
    /// its content's extent plus the end padding, never starting before the padding box's
    /// top left. `None` for every box that is not a scroll container. Scrollbars are
    /// overlays and take no space.
    pub scrollable_overflow: Option<Rect>,
    /// A scroll container's scroll position (x, y), within [`BoxFragment::scroll_range`]:
    /// its children are drawn and hit moved by minus it. Layout leaves it at zero; the
    /// engine sets it from the session's offsets before painting.
    pub scroll_offset: (f32, f32),
    /// The scroll position where the contents lie as layout placed them: past zero when they
    /// reach before the scrollport's start (right to left, reversed), which the engine makes
    /// room for by moving them this far.
    pub scroll_origin: (f32, f32),
    /// A fieldset's block-start border around its rendered legend (HTML §15.3.13).
    // Only fieldsets with a rendered legend allocate this. Keeping it
    // out of line leaves room for flex baselines in the common fragment.
    pub border_gap: Option<Box<BorderGap>>,
    /// First and last horizontal baselines, relative to the content box.
    pub(crate) flex_baselines: [Option<f32>; 2],
}

/// How a fieldset with a rendered legend draws its block-start border (HTML §15.3.13).
/// Its layout `border.top` is the whole space down to its padding box, legend included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderGap {
    /// How far below the border box's top the drawn border and background start: the
    /// border is centred on the legend's border box when the legend is the taller.
    pub offset: f32,
    /// The drawn block-start border's width.
    pub width: f32,
    /// The legend's inline extent across both its border box and the drawn border,
    /// relative to the fieldset's border box: no border is drawn there.
    pub hole: Rect,
}

/// A 2D affine map `[a, b, c, d, e, f]`: x' = a x + c y + e, y' = b x + d y + f.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine(pub [f64; 6]);

/// How far scroll containers moved a place from where the layout, with its contents moved to
/// the scroll origin, has it: an absolutely positioned or fixed box moves only with its
/// containing block's.
#[derive(Clone, Copy, Debug)]
pub struct Scrolled {
    flow: (f32, f32),
    absolute: (f32, f32),
    fixed: (f32, f32),
}

impl Scrolled {
    /// The canvas, which the page's scroll position moves, but for fixed boxes.
    pub fn page(tree: &FragmentTree) -> Self {
        Self {
            flow: tree.page_scroll,
            absolute: tree.page_scroll,
            fixed: (0., 0.),
        }
    }

    /// The origin of the level `b` is in, `at` for its in-flow boxes, as `b` has it, and what
    /// moves its children.
    pub fn enter(self, b: &BoxFragment, at: (f32, f32)) -> ((f32, f32), Self) {
        let own = match b.style.position {
            Position::Absolute => self.absolute,
            Position::Fixed => self.fixed,
            _ => self.flow,
        };
        let flow = (
            own.0 + b.scroll_offset.0 - b.scroll_origin.0,
            own.1 + b.scroll_offset.1 - b.scroll_origin.1,
        );
        let fixed = b.is_transform_root() || b.style.contain.any;
        let inside = Self {
            flow,
            absolute: if b.holds_absolute() { flow } else { self.absolute },
            fixed: if fixed { flow } else { self.fixed },
        };
        ((at.0 + self.flow.0 - own.0, at.1 + self.flow.1 - own.1), inside)
    }
}

impl Affine {
    pub const IDENTITY: Affine = Affine([1., 0., 0., 1., 0., 0.]);

    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        let (x, y) = (f64::from(x), f64::from(y));
        ((a * x + c * y + e) as f32, (b * x + d * y + f) as f32)
    }

    /// This map after `inner`.
    pub fn then(&self, inner: &Affine) -> Affine {
        let [a, b, c, d, e, f] = self.0;
        let [ia, ib, ic, id, ie, if_] = inner.0;
        Affine([
            a * ia + c * ib,
            b * ia + d * ib,
            a * ic + c * id,
            b * ic + d * id,
            a * ie + c * if_ + e,
            b * ie + d * if_ + f,
        ])
    }

    /// The map back, `None` when this one flattens the plane (or is not finite).
    pub fn inverse(&self) -> Option<Affine> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        let inverse = [d, -b, -c, a, c * f - d * e, b * e - a * f].map(|v| v / det);
        (det != 0. && inverse.iter().all(|v| v.is_finite())).then_some(Affine(inverse))
    }

    /// The smallest upright limits around `e` mapped.
    fn edges(&self, e: Edges) -> Edges {
        if *self == Affine::IDENTITY || e == UNBOUNDED {
            return e;
        }
        let corners = [
            self.apply(e.left, e.top),
            self.apply(e.right, e.top),
            self.apply(e.left, e.bottom),
            self.apply(e.right, e.bottom),
        ];
        Edges {
            left: corners.iter().map(|c| c.0).fold(f32::INFINITY, f32::min),
            top: corners.iter().map(|c| c.1).fold(f32::INFINITY, f32::min),
            right: corners.iter().map(|c| c.0).fold(f32::NEG_INFINITY, f32::max),
            bottom: corners.iter().map(|c| c.1).fold(f32::NEG_INFINITY, f32::max),
        }
    }

    /// The smallest upright rectangle around `r` mapped.
    pub fn bounds(&self, r: Rect) -> Rect {
        if *self == Affine::IDENTITY {
            return r;
        }
        let corners = [
            self.apply(r.x, r.y),
            self.apply(r.right(), r.y),
            self.apply(r.x, r.bottom()),
            self.apply(r.right(), r.bottom()),
        ];
        let (mut left, mut top) = corners[0];
        let (mut right, mut bottom) = corners[0];
        for (x, y) in corners {
            (left, top) = (left.min(x), top.min(y));
            (right, bottom) = (right.max(x), bottom.max(y));
        }
        Rect::new(left, top, right - left, bottom - top)
    }
}

impl BoxFragment {
    /// Concrete object rectangle relative to the content box, before clipping.
    /// Object positioning uses signed free space, including overflow from cover.
    /// With `object-view-box`, this is the fitted view box, as if it were the whole image.
    pub fn object_rect(&self) -> Option<Rect> {
        use lhtml_css::properties::ObjectFit;
        let image = self.image.as_ref()?;
        let area = (self.content.width, self.content.height);
        let image_natural = image.svg.map_or((image.width, image.height), |svg| svg.resolve(area));
        let view = object_view_box(image, &self.style);
        let natural = view.map_or(image_natural, |(_, _, w, h)| (w, h));
        let ratio = view.map_or_else(
            || image.svg.map_or(Some(image.width / image.height), |svg| svg.ratio),
            |(_, _, w, h)| Some(w / h),
        );
        let (width, height) = match self.style.object_fit {
            ObjectFit::Fill => area,
            ObjectFit::None => natural,
            ObjectFit::Contain => lhtml_image::constrained_size(area, ratio, false),
            ObjectFit::Cover => lhtml_image::constrained_size(area, ratio, true),
            ObjectFit::ScaleDown => {
                let (w, h) = lhtml_image::constrained_size(area, ratio, false);
                (w.min(natural.0), h.min(natural.1))
            }
        };
        let [x, y] = self.style.object_position;
        Some(Rect::new(
            x.resolve(Some(area.0 - width)),
            y.resolve(Some(area.1 - height)),
            width,
            height,
        ))
    }

    /// Where the full image is drawn relative to the content box: the view box is
    /// mapped onto [`Self::object_rect`], and the rest of the image sits around it.
    pub fn object_paint_rect(&self) -> Option<Rect> {
        let dest = self.object_rect()?;
        let image = self.image.as_ref()?;
        let Some((vx, vy, vw, vh)) = object_view_box(image, &self.style) else {
            return Some(dest);
        };
        let area = (self.content.width, self.content.height);
        let (nw, nh) = image.svg.map_or((image.width, image.height), |svg| svg.resolve(area));
        let sx = dest.width / vw;
        let sy = dest.height / vh;
        Some(Rect::new(dest.x - vx * sx, dest.y - vy * sy, nw * sx, nh * sy))
    }

    pub fn padding_box(&self) -> Rect {
        self.content.outset(&self.padding)
    }

    pub fn border_box(&self) -> Rect {
        self.padding_box().outset(&self.border)
    }

    pub fn margin_box(&self) -> Rect {
        self.border_box().outset(&self.margin)
    }

    /// Whether the box is a `line-clamp` container, whose lines and floats end at its
    /// block-end content edge (css-overflow-4 §4).
    pub fn clamps_lines(&self) -> bool {
        self.kind != FragmentKind::Inline && crate::flow::clamps(&self.style)
    }

    /// Whether the box keeps the floats inside it to itself: it is the root of a block
    /// formatting context (CSS 2.2 §9.4.1).
    pub fn contains_floats(&self) -> bool {
        matches!(self.kind, FragmentKind::InlineBlock | FragmentKind::Replaced)
            || self.style.float != lhtml_css::properties::Float::None
            || self.style.position.is_absolute()
            || crate::flow::independent(&self.style)
    }

    /// Whether this is a transformable box (css-transforms-1 §2): block-level and atomic
    /// inline-level boxes, table rows, row groups and cells, not the pieces of an inline
    /// box nor table columns.
    fn transformable(&self) -> bool {
        use lhtml_css::properties::Display;
        match self.kind {
            FragmentKind::Block | FragmentKind::AnonymousBlock | FragmentKind::InlineBlock => {
                !matches!(self.style.display, Display::TableColumn | Display::TableColumnGroup)
            }
            FragmentKind::Replaced => true,
            FragmentKind::Inline
            | FragmentKind::Placeholder(_)
            | FragmentKind::FlexPlaceholder(..)
            | FragmentKind::GridPlaceholder(..) => false,
        }
    }

    /// Whether the box is transformed, or `will-change` says it will be: it is a stacking
    /// context, and the containing block of its absolutely positioned and fixed descendants
    /// (css-transforms-1 §3, css-will-change-1 §3).
    pub fn is_transform_root(&self) -> bool {
        (self.style.is_transformed() || self.style.will_change.transform) && self.transformable()
    }

    /// The transform the box and its contents are drawn and hit through, in the coordinates
    /// where its parent's content box starts at (`x`, `y`); `None` when it moves nothing.
    pub fn transform_at(&self, x: f32, y: f32) -> Option<Affine> {
        if !self.style.is_transformed() || !self.transformable() {
            return None;
        }
        // css-transforms-1 §8: what `transform-box` names on a CSS box
        let reference = if self.style.transform_box.is_content_box() {
            self.content
        } else {
            self.border_box()
        };
        let r = reference.translate(x, y);
        let [a, b, c, d, e, f] = self.style.transform_matrix(r.width, r.height);
        let (x, y) = (f64::from(r.x), f64::from(r.y));
        let matrix = Affine([a, b, c, d, x + e - a * x - c * y, y + f - b * x - d * y]);
        (matrix != Affine::IDENTITY).then_some(matrix)
    }

    /// Whether the piece of an inline box holds what stands in it on the line. The contents of
    /// other inline boxes follow them as siblings.
    pub fn nests_inline_content(&self) -> bool {
        matches!(self.style.position, Position::Relative | Position::Sticky) || self.style.opacity < 1.
    }

    /// Whether the box is the containing block of its absolutely positioned descendants.
    pub fn holds_absolute(&self) -> bool {
        self.style.position != Position::Static || self.style.contain.any || self.is_transform_root()
    }

    /// Whether a sticky child keeps within what holds this box, not within the box: a row or a
    /// row group, whose cells keep within the table.
    pub fn passes_sticky(&self) -> bool {
        use lhtml_css::properties::Display::{TableFooterGroup, TableHeaderGroup, TableRow, TableRowGroup};
        matches!(
            self.style.display,
            TableRow | TableRowGroup | TableHeaderGroup | TableFooterGroup
        )
    }

    /// The scrollable overflow rectangle of any box, a scroll container or not, in its
    /// children's coordinates. Only a scroll container keeps margins and its end padding
    /// past its contents.
    pub fn overflow_area(&self) -> Rect {
        self.scrollable_overflow
            .unwrap_or_else(|| scrollable_overflow(self, false))
    }

    /// How far a scroll container can scroll on each axis: its scrollable overflow past
    /// its padding box (zero for every other box).
    pub fn scroll_range(&self) -> Size {
        let Some(area) = self.scrollable_overflow else {
            return Size::default();
        };
        Size {
            width: (area.right() - self.content.width - self.padding.right).max(0.),
            height: (area.bottom() - self.content.height - self.padding.bottom).max(0.),
        }
    }

    /// The bars that show where a box is scrolled to: down its end edge and along its bottom.
    /// They lie over its contents, each only while the user can scroll that way. With
    /// `scrollbar-width: none` it still scrolls, without a bar (css-scrollbars-1 §4).
    pub fn scroll_bars(&self) -> [Option<ScrollBar>; 2] {
        let s = &self.style;
        if self.scrollable_overflow.is_none() || s.scrollbar_width == ScrollbarWidth::None {
            return [None; 2];
        }
        let range = self.scroll_range();
        let down = s.overflow_y.user_scrollable() && range.height >= 1.;
        let across = s.overflow_x.user_scrollable() && range.width >= 1.;
        let port = self.padding_box();
        let (width, height) = (SCROLL_BAR.min(port.width), SCROLL_BAR.min(port.height));
        let start = s.direction == Direction::Rtl;
        // where both are, neither has the corner
        let (corner_x, corner_y) = (if down { width } else { 0. }, if across { height } else { 0. });
        // where the thumb starts and its length on a track that shows `shown` of `shown + range`
        let thumb = |track: f32, shown: f32, range: f32, offset: f32| {
            let length = (track * shown / (shown + range)).max(MIN_SCROLL_THUMB.min(track));
            ((track - length) * offset / range, length)
        };
        [
            down.then(|| {
                let x = if start { port.x } else { port.right() - width };
                let track = Rect::new(x, port.y, width, port.height - corner_y);
                let (at, length) = thumb(track.height, port.height, range.height, self.scroll_offset.1);
                ScrollBar {
                    track,
                    thumb: Rect::new(x, track.y + at, width, length),
                }
            }),
            across.then(|| {
                let x = if start { port.x + corner_x } else { port.x };
                let track = Rect::new(x, port.bottom() - height, port.width - corner_x, height);
                let (at, length) = thumb(track.width, port.width, range.width, self.scroll_offset.0);
                ScrollBar {
                    track,
                    thumb: Rect::new(x + at, track.y, length, height),
                }
            }),
        ]
    }
}

/// A scroll bar's thickness and its thumb's least length, in CSS px.
const SCROLL_BAR: f32 = 8.;
const MIN_SCROLL_THUMB: f32 = 16.;

/// An overlay scroll bar, placed as its box's border box is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollBar {
    pub track: Rect,
    pub thumb: Rect,
}

/// Natural width and height the view box percentages resolve against: both dimensions
/// of a raster, or both of an SVG that states them. Missing or zero is no natural size.
pub(crate) fn image_natural_for_view_box(image: &ImageInfo) -> Option<(f32, f32)> {
    if let Some(svg) = image.svg {
        match (svg.width, svg.height) {
            (Some(w), Some(h)) if w > 0. && h > 0. => Some((w, h)),
            _ => None,
        }
    } else if image.width > 0. && image.height > 0. {
        Some((image.width, image.height))
    } else {
        None
    }
}

pub(crate) fn object_view_box(image: &ImageInfo, style: &ComputedValues) -> Option<(f32, f32, f32, f32)> {
    style.object_view_box.resolve(image_natural_for_view_box(image)?)
}

/// Records every scroll container's scrollable overflow in a finished tree.
/// `viewport` is the element whose overflow went to the viewport (css-overflow-3 §3.3):
/// it is not a scroll container itself.
pub(crate) fn record_scrollable_overflow(root: &mut BoxFragment, viewport: Option<NodeId>) {
    fn any(children: &[Fragment]) -> bool {
        children.iter().any(|c| match c {
            Fragment::Box(b) => b.style.is_scroll_container() || any(&b.children),
            Fragment::Line(l) => any(&l.children),
            Fragment::Text(_) => false,
        })
    }
    fn walk(b: &mut BoxFragment, viewport: Option<NodeId>) {
        if any(&b.children) {
            for child in Arc::make_mut(&mut b.children) {
                match child {
                    Fragment::Box(c) => walk(c, viewport),
                    Fragment::Line(l) => {
                        for f in &mut l.children {
                            if let Fragment::Box(c) = f {
                                walk(c, viewport);
                            }
                        }
                    }
                    Fragment::Text(_) => {}
                }
            }
        }
        if b.style.is_scroll_container() && (b.node.is_none() || b.node != viewport) {
            b.scrollable_overflow = Some(scrollable_overflow(b, true));
        }
    }
    if any(&root.children) {
        walk(root, viewport);
    }
    // the root's overflow is the viewport's
    root.scrollable_overflow = None;
}

/// Intersect the inherited limits with the box's clip, in the scroll owner's coordinates.
/// A nested scrollport contributes its own box but keeps its contents to itself.
fn child_clip(b: &BoxFragment, x: f32, y: f32, mut clip: Edges) -> Option<Edges> {
    use lhtml_css::properties::{Overflow, VisualBox};

    if !matches!(
        b.kind,
        FragmentKind::Block | FragmentKind::InlineBlock | FragmentKind::AnonymousBlock
    ) || !b.style.overflow_not_visible()
    {
        return Some(clip);
    }
    if b.style.is_scroll_container() {
        return None;
    }
    let margin = b.style.overflow_clip_margin;
    let edge = match margin.edge {
        VisualBox::ContentBox => b.content,
        VisualBox::PaddingBox => b.padding_box(),
        VisualBox::BorderBox => b.border_box(),
    }
    .translate(x, y);
    if b.style.overflow_x == Overflow::Clip {
        clip.left = clip.left.max(edge.x - margin.margin);
        clip.right = clip.right.min(edge.right() + margin.margin);
    }
    if b.style.overflow_y == Overflow::Clip {
        clip.top = clip.top.max(edge.y - margin.margin);
        clip.bottom = clip.bottom.min(edge.bottom() + margin.margin);
    }
    (clip.left < clip.right && clip.top < clip.bottom).then_some(clip)
}

/// Which ends of an axis a scroller's overflow can be scrolled to: before the scrollport
/// (left of or above it), after it, or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sides {
    pub before: bool,
    pub after: bool,
}

/// The reachable sides of a scroll container's horizontal and vertical overflow
/// (css-overflow-3 §2.2, css-align-3 §5.3): reversed flow and content alignment can put
/// reachable content to the left or above the scrollport.
pub fn overflow_sides(s: &ComputedValues) -> (Sides, Sides) {
    use lhtml_css::properties::{Alignment, Display, FlexDirection, FlexWrap, WritingMode};
    fn flow(reversed: bool) -> Sides {
        Sides {
            before: reversed,
            after: !reversed,
        }
    }
    fn aligned(align: Alignment, flipped: bool, reverse: bool) -> Sides {
        match align {
            Alignment::Center => Sides {
                before: true,
                after: true,
            },
            Alignment::Right => flow(true),
            Alignment::Left => flow(false),
            Alignment::Start => flow(flipped),
            Alignment::End => flow(!flipped),
            Alignment::FlexEnd => flow(!(flipped ^ reverse)),
            _ => flow(flipped ^ reverse),
        }
    }
    let rtl = (s.direction == Direction::Rtl) ^ (s.writing_mode == WritingMode::SidewaysLr);
    let right_to_left = matches!(s.writing_mode, WritingMode::VerticalRl | WritingMode::SidewaysRl);
    let (mut inline, mut block) = (flow(rtl), flow(right_to_left));
    if matches!(s.display, Display::Flex | Display::InlineFlex) {
        let reverse = matches!(
            s.flex_direction,
            FlexDirection::RowReverse | FlexDirection::ColumnReverse
        );
        let wrap = matches!(s.used_flex_wrap(), FlexWrap::WrapReverse | FlexWrap::BalanceReverse);
        if s.flex_direction.row() {
            inline = aligned(s.justify_content, rtl, reverse);
            block = aligned(s.align_content, right_to_left, wrap);
        } else {
            block = aligned(s.justify_content, right_to_left, reverse);
            inline = aligned(s.align_content, rtl, wrap);
        }
    } else if matches!(s.display, Display::Grid | Display::InlineGrid) {
        let (inline_reverse, block_reverse) = crate::flow::grid::reversed_axes(s);
        inline = aligned(s.justify_content, rtl, inline_reverse);
        block = aligned(s.align_content, right_to_left, block_reverse);
    }
    if s.writing_mode == WritingMode::HorizontalTb {
        (inline, block)
    } else {
        (block, inline)
    }
}

/// Far past every laid-out position, and still finite when a transform maps it.
const FAR: f32 = 1e18;
const UNBOUNDED: Edges = Edges {
    left: -FAR,
    top: -FAR,
    right: FAR,
    bottom: FAR,
};

/// What `rect` shows of itself inside `clip`; `None` when they are apart. Touching edges
/// and boxes without a width or height count: they still take room.
fn clipped(rect: Rect, clip: &Edges) -> Option<Rect> {
    let (x, y) = (rect.x.max(clip.left), rect.y.max(clip.top));
    let (right, bottom) = (rect.right().min(clip.right), rect.bottom().min(clip.bottom));
    (right >= x && bottom >= y).then(|| Rect::new(x, y, right - x, bottom - y))
}

/// The transform the fragments of a level are seen through: from the coordinates they were
/// laid out in to the scroll owner's, and what clips the transformed box there.
#[derive(Clone, Copy)]
struct Seen {
    map: Affine,
    clip: Edges,
}

/// The limits of a level's in-flow, absolutely positioned and fixed boxes, in the
/// coordinates they were laid out in. A missing limit means those boxes do not contribute.
#[derive(Clone, Copy)]
struct Limits {
    flow: Option<Edges>,
    absolute: Option<Edges>,
    fixed: Option<Edges>,
}

/// How far to the right and down a scroll owner's contents reach (css-overflow-3 §2.2), in
/// its content box's coordinates and, when `padded`, including its end padding; for the viewport, whose
/// `owner` is the root, in the canvas's and without padding. Absolute boxes inherit
/// clipping from their containing block, skipping intervening static ancestors. Transformed
/// boxes count where they are drawn.
pub(crate) fn content_extent(owner: &BoxFragment, viewport: bool, padded: bool) -> Size {
    use lhtml_css::properties::{Display, Position};

    let item_margins = |b: &BoxFragment| {
        matches!(
            b.style.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        )
    };
    // as in positioned.rs: containment holds fixed boxes too
    let holds_fixed = |b: &BoxFragment| b.style.contain.any || b.is_transform_root();
    let fixed = holds_fixed(owner);
    let absolute = viewport || fixed || owner.style.position != Position::Static;
    let limits = Limits {
        flow: Some(UNBOUNDED),
        absolute: absolute.then_some(UNBOUNDED),
        fixed: fixed.then_some(UNBOUNDED),
    };
    let (padding, x, y) = if viewport {
        (Edges::ZERO, owner.content.x, owner.content.y)
    } else {
        (if padded { owner.padding } else { Edges::ZERO }, 0., 0.)
    };
    // the root is drawn through its own transform, an element scroller's contents inside it
    let root = if viewport { owner.transform_at(0., 0.) } else { None };
    let seen = Seen {
        map: root.unwrap_or(Affine::IDENTITY),
        clip: UNBOUNDED,
    };
    let mut extent = Size::default();
    if let Some(map) = root {
        let drawn = map.bounds(owner.border_box());
        extent = Size {
            width: drawn.right(),
            height: drawn.bottom(),
        };
    }
    let mut stack = vec![(&owner.children[..], x, y, seen, limits, item_margins(owner))];
    // Content wholly past an edge the scroller does not scroll beyond cannot be reached.
    let (across, down) = if viewport {
        (
            Sides {
                before: false,
                after: true,
            },
            Sides {
                before: false,
                after: true,
            },
        )
    } else {
        overflow_sides(&owner.style)
    };
    let port = owner.padding_box().translate(x - owner.content.x, y - owner.content.y);
    let on_axis = |sides: Sides, start: f32, end: f32, low: f32, high: f32| {
        (sides.before || end > low || start >= low) && (sides.after || start < high || end <= high)
    };
    let reaches = |r: &Rect| {
        on_axis(across, r.x, r.right(), port.x, port.right()) && on_axis(down, r.y, r.bottom(), port.y, port.bottom())
    };
    // A fragment fully clipped on one axis cannot enlarge the other axis.
    let mut reach = |rect: Rect, end: (f32, f32), limit: &Edges, seen: &Seen| {
        let Some(mut rect) = clipped(rect, limit) else { return };
        if seen.map != Affine::IDENTITY {
            // flattened to a line or a point, it is not drawn
            if seen.map.inverse().is_none() {
                return;
            }
            rect = seen.map.bounds(rect);
        }
        if let Some(rect) = clipped(rect, &seen.clip)
            && reaches(&rect)
        {
            if across.after {
                extent.width = extent.width.max(rect.right() + end.0);
            }
            if down.after {
                extent.height = extent.height.max(rect.bottom() + end.1);
            }
        }
    };
    while let Some((items, x, y, seen, limits, include_inline_margin)) = stack.pop() {
        // Padding follows the contents where they were laid out, not where they are drawn.
        let moved = seen.map != Affine::IDENTITY;
        let end = if moved { Edges::ZERO } else { padding };
        for item in items {
            match item {
                Fragment::Box(b) => {
                    let limit = match b.style.position {
                        Position::Fixed => limits.fixed,
                        Position::Absolute => limits.absolute,
                        _ => limits.flow,
                    };
                    let transform = b.transform_at(x, y);
                    // Inside a transform the limits start over: those around it clip what
                    // it is seen through.
                    let (own_seen, own_limit) = match (transform, limit) {
                        (Some(t), Some(limit)) => {
                            let around = seen.map.edges(limit);
                            let clip = Edges {
                                left: seen.clip.left.max(around.left),
                                top: seen.clip.top.max(around.top),
                                right: seen.clip.right.min(around.right),
                                bottom: seen.clip.bottom.min(around.bottom),
                            };
                            let map = seen.map.then(&t);
                            (Seen { map, clip }, Some(UNBOUNDED))
                        }
                        _ => (seen, limit),
                    };
                    let inside = own_limit.and_then(|clip| child_clip(b, x, y, clip));
                    let fixed = holds_fixed(b);
                    let within = Limits {
                        flow: inside,
                        absolute: if fixed || b.style.position != Position::Static {
                            inside
                        } else {
                            limits.absolute
                        },
                        fixed: if fixed { inside } else { limits.fixed },
                    };
                    if !b.children.is_empty()
                        && (within.flow.is_some() || within.absolute.is_some() || within.fixed.is_some())
                    {
                        let (x, y) = (x + b.content.x, y + b.content.y);
                        stack.push((&b.children, x, y, own_seen, within, item_margins(b)));
                    }
                    let Some(own_limit) = own_limit else { continue };
                    let border = b.border_box().translate(x, y);
                    if b.kind == FragmentKind::Inline {
                        // The line box supplies the block-end padding even when
                        // the font's ascent and descent overhang a short line.
                        reach(border, (end.right, 0.), &own_limit, &own_seen);
                        continue;
                    }
                    let mut margins = border;
                    // Only where scrolling reaches it does a margin past the end count.
                    if !b.style.position.is_absolute() && (padded || viewport) {
                        // Negative margins cannot shrink the border box. A normal
                        // block's used right margin can be leftover line width.
                        margins.height += b.margin.bottom.max(0.);
                        if include_inline_margin {
                            margins.width += b.margin.right.max(0.);
                        }
                    }
                    if transform.is_none() {
                        reach(margins, (end.right, end.bottom), &own_limit, &own_seen);
                        continue;
                    }
                    // Drawn elsewhere, the box counts there: its border box, and for a flex
                    // or grid item its margins. Its end margins and the padding after it
                    // stay where the box was laid out, as alignment does.
                    let drawn = if include_inline_margin { margins } else { border };
                    reach(drawn, (0., 0.), &own_limit, &own_seen);
                    if let Some(limit) = limit
                        && !b.style.position.is_absolute()
                        && !moved
                    {
                        let room = |size: f32| if size > 0. { size } else { f32::NEG_INFINITY };
                        let right = room(end.right);
                        // an item's margin is drawn with it
                        let bottom = if include_inline_margin || margins == border {
                            room(end.bottom)
                        } else {
                            end.bottom
                        };
                        reach(margins, (right, bottom), &limit, &seen);
                    }
                }
                Fragment::Line(line) => {
                    let rect = line.rect.translate(x, y);
                    stack.push((&line.children, rect.x, rect.y, seen, limits, true));
                    if let Some(limit) = &limits.flow {
                        reach(rect, (end.right, end.bottom), limit, &seen);
                    }
                }
                Fragment::Text(t) => {
                    if let Some(limit) = &limits.flow {
                        reach(t.rect.translate(x, y), (end.right, 0.), limit, &seen);
                    }
                }
            }
        }
    }
    Size {
        width: lhtml_css::clamp_length(extent.width),
        height: lhtml_css::clamp_length(extent.height),
    }
}

fn scrollable_overflow(b: &BoxFragment, padded: bool) -> Rect {
    let p = &b.padding;
    let padding_box = Rect {
        x: -p.left,
        y: -p.top,
        width: b.content.width + p.left + p.right,
        height: b.content.height + p.top + p.bottom,
    };
    let extent = content_extent(b, false, padded);
    let right = padding_box.right().max(extent.width);
    let bottom = padding_box.bottom().max(extent.height);
    Rect {
        width: right - padding_box.x,
        height: bottom - padding_box.y,
        ..padding_box
    }
}

/// One line box.
#[derive(Clone, Debug, PartialEq)]
pub struct LineFragment {
    /// Relative to the block container's content box.
    pub rect: Rect,
    /// Content after a forced break cannot share this line.
    pub forced_break: bool,
    /// How much of its height is only there to reach the end of the floats that its `br` clears.
    pub cleared: f32,
    /// The baseline, from the line's top.
    pub baseline: f32,
    /// What the line holds, in painting order: an inline box's fragment comes before the
    /// text and boxes inside it.
    pub children: Vec<Fragment>,
    /// The line's resolved base direction: the block's, or under `unicode-bidi: plaintext`
    /// its paragraph's (what a `text-overflow` marker is isolated in).
    pub direction: lhtml_css::properties::Direction,
}

/// A piece of text on one line, in one style.
#[derive(Clone, Debug, PartialEq)]
pub struct TextFragment {
    /// Paint-only annotations, positioned relative to the base run's origin.
    pub emphasis: Option<Box<TextFragment>>,
    /// The text node it came from.
    pub node: Option<NodeId>,
    pub style: Arc<ComputedValues>,
    /// The text's content area (ascent and descent of its first font), relative to the
    /// line's top left.
    pub rect: Rect,
    /// The baseline, from the line's top.
    pub baseline: f32,
    pub font_size: f32,
    /// The glyphs, their `x` from `rect.x`, `y` from the baseline.
    pub glyphs: Vec<ShapedGlyph>,
    /// The text the glyphs show; the glyphs' clusters are byte offsets in it.
    pub text: String,
}

impl TextFragment {
    /// The alphabetic baseline used to place upright glyphs in a column.
    pub fn upright_origin(&self, x: f32, y: f32) -> (f32, f32) {
        (x + self.rect.y, y + self.rect.x + (self.baseline - self.rect.y))
    }

    /// The requested synthetic slant for a face in an upright column. Positive
    /// angles move its right edge down, around the center of the text cell.
    /// Callers resolve the run's orientation before asking for this angle.
    pub fn vertical_oblique_slope(&self, face: &lhtml_text::FaceInfo) -> f32 {
        use lhtml_css::properties::FontStyle;
        let angle = match self.style.font_style {
            FontStyle::Normal => return 0.,
            FontStyle::Italic | FontStyle::Oblique => lhtml_text::FontSynthesis::OBLIQUE_DEGREES,
            FontStyle::ObliqueAngle(angle) => angle,
        };
        face.vertical_oblique_slope(angle)
    }

    pub fn vertical_oblique_transform(&self, slope: f32, left: f32) -> Option<Affine> {
        let center = f64::from(left + self.rect.height * 0.5);
        let slope = f64::from(slope);
        (slope != 0.).then_some(Affine([1., slope, 0., 1., 0., -slope * center]))
    }

    /// Upright glyph ink in the fixed face, or the advance cell for other faces.
    pub fn upright_glyph_bounds(
        &self,
        g: &ShapedGlyph,
        text: &dyn lhtml_text::TextSystem,
        face: &lhtml_text::FaceInfo,
        (x, y): (f32, f32),
    ) -> Option<Rect> {
        if matches!(&face.source, lhtml_text::FaceSource::Builtin(name) if name == "fixed") {
            let size = text.glyph_size(g.font, if g.size > 0. { g.size } else { self.font_size });
            let (width, height, top) = lhtml_text::FixedTextSystem::ink_box(face, g.glyph_id, size)?;
            return Some(Rect::new(
                (x - g.y).floor(),
                (y + g.x).round() - top as f32,
                width as f32,
                height as f32,
            ));
        }
        Some(Rect::new(
            x - g.y,
            y + g.x - (self.baseline - self.rect.y),
            self.rect.height,
            g.advance,
        ))
    }

    /// Text hit regions in the line's paint coordinates, with the same shear
    /// as the glyphs. Sideways runs already sit inside a rotated fragment.
    pub fn hit_regions<'a>(
        &'a self,
        text: &'a dyn lhtml_text::TextSystem,
        (x, y): (f32, f32),
    ) -> impl Iterator<Item = (Rect, Affine)> + 'a {
        let upright = self.upright_vertical();
        let cell = if upright {
            Rect::new(x + self.rect.y, y + self.rect.x, self.rect.height, self.rect.width)
        } else {
            self.rect.translate(x, y)
        };
        let split = upright
            && self.glyphs.iter().any(|g| {
                text.face(g.font)
                    .is_some_and(|face| self.vertical_oblique_slope(face) != 0.)
            });
        let origin = self.upright_origin(x, y);
        (!split).then_some((cell, Affine::IDENTITY)).into_iter().chain(
            self.glyphs.iter().filter(move |_| split).filter_map(move |g| {
                let face = text.face(g.font)?;
                let bounds = self.upright_glyph_bounds(g, text, face, origin)?;
                let shear = self.vertical_oblique_transform(self.vertical_oblique_slope(face), origin.0);
                Some((bounds, shear.unwrap_or(Affine::IDENTITY)))
            }),
        )
    }

    /// Only upright runs can use vertical advances without rotating the line
    /// and its clip together. Keep the horizontal layout fallback for a run
    /// containing sideways text until layout splits by orientation.
    pub fn upright_vertical(&self) -> bool {
        use icu_properties::{CodePointMapData, props::VerticalOrientation as Vo};
        use lhtml_css::properties::{TextOrientation, WritingMode};
        use unicode_segmentation::UnicodeSegmentation;

        if !matches!(
            self.style.writing_mode,
            WritingMode::VerticalLr | WritingMode::VerticalRl
        ) {
            return false;
        }
        match self.style.text_orientation {
            TextOrientation::Upright => true,
            TextOrientation::Sideways => false,
            TextOrientation::Mixed => {
                let orientation = CodePointMapData::<Vo>::new();
                self.text.graphemes(true).all(|unit| {
                    matches!(
                        orientation.get(unit.chars().next().unwrap()),
                        Vo::Upright | Vo::TransformedUpright
                    )
                })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fragment {
    Box(BoxFragment),
    Line(LineFragment),
    Text(TextFragment),
}

/// A document after layout.
#[derive(Clone, Debug, PartialEq)]
pub struct FragmentTree {
    /// A box, text, glyph or fragment allowance ran out. Only complete
    /// lines are retained when a line would exceed the fragment limits.
    pub truncated: bool,
    /// A floated first letter could not be emitted within the layout allowance.
    pub drop_cap_truncated: bool,
    /// The root element's fragment.
    pub root: Option<BoxFragment>,
    /// The viewport it was laid out in.
    pub viewport: Size,
    /// The host draws no scroll bars. Layout leaves it off; the engine sets it before painting.
    pub scroll_bars_hidden: bool,
    /// The scrollable overflow: everything's extent from the origin, at least the viewport.
    pub scrollable: Size,
    /// How far the page is scrolled under the viewport, within [`FragmentTree::page_range`].
    /// Painting draws it so: the canvas moves by minus it and fixed boxes stay. Layout leaves
    /// it at zero, and so does a host that scrolls the whole drawing itself.
    pub page_scroll: (f32, f32),
    /// The canvas's background: the root's, or the body's when the root's is transparent
    /// (CSS Backgrounds 3, 2.11.2).
    pub canvas_background: Rgba,
    /// The element whose background became the canvas's: it is not drawn again on it.
    pub canvas_background_node: Option<NodeId>,
    /// Each multi-column container's element, column count (overflow columns included)
    /// and column pitch (width plus gap), for `::column::scroll-marker`.
    pub columns: Vec<(NodeId, usize, f32)>,
    /// Each grid container's columns and rows. An axis without tracks of its own, the one in
    /// which lanes stack, is `None`; a container laid out as a block is not here.
    pub grids: HashMap<NodeId, [Option<UsedTracks>; 2]>,
}

/// The tracks of one axis of a grid as they were laid out, for the resolved value of
/// `grid-template-columns` and `grid-template-rows` (css-grid-2 §7.2.6).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsedTracks {
    /// In order, implicit tracks at either end included; collapsed ones are zero.
    pub sizes: Vec<f32>,
    /// The names the template gives, each with the index of its line in `sizes`.
    pub names: Vec<(usize, Arc<str>)>,
    /// How many tracks a subgrid takes from its parent. It has no `sizes`.
    pub subgrid: Option<usize>,
}

impl FragmentTree {
    /// Where the canvas starts, seen from the viewport's corner.
    pub fn page_origin(&self) -> (f32, f32) {
        (-self.page_scroll.0, -self.page_scroll.1)
    }

    /// How far the page can scroll on each axis: its scrollable overflow past the viewport.
    pub fn page_range(&self) -> Size {
        Size {
            width: (self.scrollable.width - self.viewport.width).max(0.),
            height: (self.scrollable.height - self.viewport.height).max(0.),
        }
    }

    /// Replaces styles in place, keeping every position (see [`crate::BoxTree::swap_styles`]).
    pub fn swap_styles(&mut self, swap: crate::box_tree::StyleSwap<'_>) {
        fn children(list: &mut [Fragment], swap: crate::box_tree::StyleSwap<'_>) {
            for f in list {
                match f {
                    Fragment::Box(b) => boxes(b, swap),
                    Fragment::Line(l) => children(&mut l.children, swap),
                    Fragment::Text(t) => {
                        if let Some(new) = swap(&t.style) {
                            t.style = new;
                        }
                    }
                }
            }
        }
        fn boxes(b: &mut BoxFragment, swap: crate::box_tree::StyleSwap<'_>) {
            if let Some(new) = swap(&b.style) {
                b.style = new;
            }
            children(Arc::make_mut(&mut b.children).as_mut_slice(), swap);
        }
        if let Some(root) = &mut self.root {
            boxes(root, swap);
        }
    }

    /// The tree as indented text, one fragment per line (for tests and diagnostics), walked with
    /// a stack of its own rather than by recursion.
    pub fn dump(&self, doc: &Document) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "Viewport {}x{}, scrollable {}x{}, canvas {}",
            self.viewport.width,
            self.viewport.height,
            self.scrollable.width,
            self.scrollable.height,
            hex(self.canvas_background)
        );
        let Some(root) = &self.root else {
            return out;
        };
        dump_box(doc, root, 1, &mut out);
        let mut stack: Vec<(&Fragment, usize)> = root.children.iter().rev().map(|f| (f, 2)).collect();
        while let Some((fragment, depth)) = stack.pop() {
            let children: &[Fragment] = match fragment {
                Fragment::Box(b) => {
                    dump_box(doc, b, depth, &mut out);
                    &b.children
                }
                Fragment::Line(line) => {
                    let _ = writeln!(
                        out,
                        "{:indent$}Line {} baseline {}",
                        "",
                        rect(&line.rect),
                        line.baseline,
                        indent = depth * 2
                    );
                    &line.children
                }
                Fragment::Text(t) => {
                    let _ = writeln!(
                        out,
                        "{:indent$}Text {:?} {} {} glyphs",
                        "",
                        t.text,
                        rect(&t.rect),
                        t.glyphs.len(),
                        indent = depth * 2
                    );
                    continue;
                }
            };
            stack.extend(children.iter().rev().map(|f| (f, depth + 1)));
        }
        out
    }

    /// How deep the fragments nest: the root alone is 1.
    pub fn depth(&self) -> usize {
        let Some(root) = &self.root else {
            return 0;
        };
        let mut deepest = 1;
        let mut stack: Vec<(&Fragment, usize)> = root.children.iter().map(|f| (f, 2)).collect();
        while let Some((fragment, depth)) = stack.pop() {
            deepest = deepest.max(depth);
            let children: &[Fragment] = match fragment {
                Fragment::Box(b) => &b.children,
                Fragment::Line(line) => &line.children,
                Fragment::Text(_) => continue,
            };
            stack.extend(children.iter().map(|f| (f, depth + 1)));
        }
        deepest
    }
}

/// Taken apart a level at a time: dropped as they are, the nested vectors of a deep tree
/// would each take a stack frame, and a tree is often dropped far from the thread that laid
/// it out (an embedder's main thread).
impl Drop for FragmentTree {
    fn drop(&mut self) {
        let Some(mut root) = self.root.take() else {
            return;
        };
        let mut pending = vec![Arc::into_inner(std::mem::take(&mut root.children)).unwrap_or_default()];
        while let Some(children) = pending.pop() {
            for child in children {
                match child {
                    Fragment::Box(mut b) => {
                        pending.push(Arc::into_inner(std::mem::take(&mut b.children)).unwrap_or_default())
                    }
                    Fragment::Line(mut line) => pending.push(std::mem::take(&mut line.children)),
                    Fragment::Text(_) => {}
                }
            }
        }
    }
}

fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a)
}

fn rect(r: &Rect) -> String {
    format!("({}, {}, {}x{})", r.x, r.y, r.width, r.height)
}

fn dump_box(doc: &Document, b: &BoxFragment, depth: usize, out: &mut String) {
    let name = b
        .node
        .and_then(|n| doc.local_name(n))
        .map(|n| format!(" <{n}>"))
        .unwrap_or_default();
    let _ = write!(
        out,
        "{:indent$}{:?}{name} border box {}",
        "",
        b.kind,
        rect(&b.border_box()),
        indent = depth * 2
    );
    if let Some(object) = b.object_rect() {
        let _ = write!(out, " object {}", rect(&object));
    }
    out.push('\n');
}
