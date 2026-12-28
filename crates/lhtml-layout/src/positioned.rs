//! CSS 2.2 §§9.3.2, 9.4.3 and 9.6. The first pass records static positions.
//! Once in-flow sizes are final, walk the fragments in tree order, translating
//! relative boxes and laying out out-of-flow subtrees in their own BFCs.

use std::collections::HashMap;

use lhtml_css::properties::{Alignment, Direction, Display, Float, Position, WritingMode};
use lhtml_css::values::ComputedLengthOrAuto;
use lhtml_dom::NodeId;

use crate::float::{Floats, float_only_inline, shares_float_context};
use crate::flow::{ContainingBlock, Layout, content_size, ratio_size, replaced_size, resolve_max, resolve_size};
use crate::fragment::FlexStaticAxis;
use crate::{BoxFragment, BoxId, BoxKind, Edges, Fragment, FragmentKind, Point, Rect, Size};

#[derive(Clone, Copy)]
struct Context {
    /// Normal-flow percentage bases. An auto height can be indefinite.
    flow: ContainingBlock,
    /// CSS 2.2 §10.1. Padding box of the nearest positioned ancestor in
    /// canvas coordinates, or the viewport if no ancestor is positioned.
    absolute: Rect,
    viewport: Rect,
    /// Canvas position of the current fragment's coordinate system.
    origin: Point,
    marker_edge: Option<f32>,
    marker_baseline: Option<f32>,
    flow_rtl: bool,
    flow_writing_mode: WritingMode,
    // The used height of `flow`, whose own is empty when percentages cannot use it.
    flow_height: f32,
    absolute_rtl: bool,
    viewport_rtl: bool,
    absolute_writing_mode: WritingMode,
    viewport_writing_mode: WritingMode,
    flex_parent: bool,
    line_x: Option<f32>,
    fieldset_content: bool,
    /// Whether the containing blocks of absolutely positioned and of fixed boxes are known. Only
    /// [`Layout::position_inside`] starts without them.
    known: [bool; 2],
    /// Relative boxes are moved. That happens once, at the end.
    moves: bool,
}

// CSS Position 3, inline containing blocks. Keep the first and last
// padding boxes in the line container's space. Intermediate lines don't
// enlarge the rectangle. Each piece still paints at its own line offset.
type InlineAreas = HashMap<NodeId, (Rect, Rect)>;

pub(crate) fn holds_fixed(b: &BoxFragment) -> bool {
    b.style.contain.any || b.is_transform_root() || (b.style.fieldset_layout && !b.style.filter.is_empty())
}

/// Whether an absolutely positioned box can have its containing block among these.
fn holds_containing_block(children: &[Fragment]) -> bool {
    children.iter().any(|f| match f {
        Fragment::Box(b) => {
            !b.children.is_empty()
                && (b.style.position != Position::Static || holds_fixed(b) || holds_containing_block(&b.children))
        }
        Fragment::Line(l) => holds_containing_block(&l.children),
        Fragment::Text(_) => false,
    })
}

pub(crate) fn is_placeholder(b: &BoxFragment) -> bool {
    matches!(
        b.kind,
        FragmentKind::Placeholder(_) | FragmentKind::FlexPlaceholder(..) | FragmentKind::GridPlaceholder(..)
    )
}

/// Takes over the boxes that a positioned copy has where these fragments have placeholders.
fn adopt(children: &mut Vec<Fragment>, positioned: &[Fragment]) {
    let mut beside = Vec::new();
    for (at, (child, copy)) in children.iter_mut().zip(positioned).enumerate() {
        match (child, copy) {
            (Fragment::Box(b), Fragment::Box(copy)) if is_placeholder(b) => {
                if !is_placeholder(copy) {
                    *b = copy.clone();
                }
            }
            (Fragment::Box(b), Fragment::Box(copy)) if holds_containing_block(&copy.children) || holds_box(copy) => {
                adopt(std::sync::Arc::make_mut(&mut b.children), &copy.children);
            }
            (Fragment::Line(line), Fragment::Line(copy)) => {
                let mut out = Vec::new();
                let origin = Point {
                    x: line.rect.x,
                    y: line.rect.y,
                };
                adopt_from_line(&mut line.children, &copy.children, origin, &mut out);
                beside.extend(out.into_iter().map(|b| (at + 1, b)));
            }
            _ => {}
        }
    }
    for (at, b) in beside.into_iter().rev() {
        children.insert(at, Fragment::Box(b));
    }
}

/// Whether there is a positioned box somewhere in it.
fn holds_box(b: &BoxFragment) -> bool {
    b.children.iter().any(|f| match f {
        Fragment::Box(b) => b.style.position.is_absolute() && !is_placeholder(b) || holds_box(b),
        Fragment::Line(l) => l
            .children
            .iter()
            .any(|f| matches!(f, Fragment::Box(b) if b.style.position.is_absolute() || holds_box(b))),
        Fragment::Text(_) => false,
    })
}

/// Whether a positioned box looks the same in an inline box with this style and beside its line.
fn lets_go(style: &lhtml_css::ComputedValues) -> bool {
    let unmoved = style.position == Position::Static
        || style.position == Position::Relative
            && style.z_index.is_none()
            && [style.top, style.right, style.bottom, style.left]
                .iter()
                .all(|side| side.is_auto());
    unmoved
        && style.opacity >= 1.
        && style.filter.is_empty()
        && style.backdrop_filter.functions.is_empty()
        && !style.mask_image.is_some()
        && style.clip_path.is_none()
}

/// [`adopt`] in a line. A box whose containing block is not in the line leaves it, so that it can
/// be cut where the line cannot, and an empty box stays in its place.
fn adopt_from_line(children: &mut [Fragment], positioned: &[Fragment], origin: Point, out: &mut Vec<BoxFragment>) {
    for (child, copy) in children.iter_mut().zip(positioned) {
        let (Fragment::Box(b), Fragment::Box(copy)) = (child, copy) else {
            continue;
        };
        if is_placeholder(b) {
            if !is_placeholder(copy) {
                let mut style = crate::box_tree::anonymous_style(&b.style);
                style.position = Position::Absolute;
                let mut moved = std::mem::replace(b, BoxFragment::empty(std::sync::Arc::new(style)));
                moved.clone_from(copy);
                moved.content.x += origin.x;
                moved.content.y += origin.y;
                out.push(moved);
            }
        } else if b.kind == FragmentKind::Inline && lets_go(&b.style) {
            let origin = Point {
                x: origin.x + b.content.x,
                y: origin.y + b.content.y,
            };
            let children = std::sync::Arc::make_mut(&mut b.children);
            adopt_from_line(children, &copy.children, origin, out);
        } else {
            adopt(std::sync::Arc::make_mut(&mut b.children), &copy.children);
        }
    }
}

fn grid_axis(align: Alignment, flip: bool, item_flip: bool) -> FlexStaticAxis {
    use Alignment as A;
    let align = match align {
        A::SelfStart if flip != item_flip => A::End,
        A::SelfEnd | A::SafeSelfEnd if flip != item_flip => A::Start,
        _ => align,
    };
    FlexStaticAxis {
        align,
        reverse: false,
        flip,
    }
}

fn collect_inline_areas(children: &[Fragment], origin: Point, areas: &mut InlineAreas) {
    for child in children {
        match child {
            Fragment::Line(line) => collect_inline_areas(
                &line.children,
                Point {
                    x: line.rect.x,
                    y: line.rect.y,
                },
                areas,
            ),
            Fragment::Box(b) if b.kind == FragmentKind::Inline => {
                if let Some(node) = b.node.filter(|_| b.style.position != Position::Static) {
                    let r = b.padding_box().translate(origin.x, origin.y);
                    areas.entry(node).or_insert((r, r)).1 = r;
                }
                collect_inline_areas(
                    &b.children,
                    Point {
                        x: origin.x + b.content.x,
                        y: origin.y + b.content.y,
                    },
                    areas,
                );
            }
            _ => {}
        }
    }
}

impl BoxFragment {
    /// An anonymous box of no size with nothing in it.
    pub(crate) fn empty(style: std::sync::Arc<lhtml_css::ComputedValues>) -> Self {
        Self {
            kind: FragmentKind::AnonymousBlock,
            node: None,
            style,
            content: Rect::default(),
            padding: Edges::default(),
            border: Edges::default(),
            margin: Edges::default(),
            children: Default::default(),
            image: None,
            scrollable_overflow: None,
            scroll_offset: (0., 0.),
            scroll_origin: (0., 0.),
            border_gap: None,
            flex_baselines: [None; 2],
        }
    }
}

impl Layout<'_> {
    pub(crate) fn placeholder(&mut self, id: BoxId, x: f32, y: f32) -> BoxFragment {
        let b = self.tree.get(id);
        BoxFragment {
            kind: FragmentKind::Placeholder(id),
            node: b.node,
            content: Rect::new(x, y, 0., 0.),
            ..BoxFragment::empty(b.style.clone())
        }
    }

    pub(crate) fn position_root(&mut self, root: &mut BoxFragment, size: Size) {
        let viewport = Rect::new(0., 0., size.width, size.height);
        self.position_box(
            root,
            Context {
                flow: ContainingBlock {
                    width: size.width,
                    height: Some(size.height),
                },
                absolute: viewport,
                viewport,
                origin: Point::default(),
                marker_edge: None,
                marker_baseline: None,
                flow_rtl: false,
                flow_writing_mode: WritingMode::HorizontalTb,
                flow_height: size.height,
                absolute_rtl: root.style.direction == lhtml_css::properties::Direction::Rtl,
                viewport_rtl: root.style.direction == lhtml_css::properties::Direction::Rtl,
                absolute_writing_mode: root.style.writing_mode,
                viewport_writing_mode: root.style.writing_mode,
                flex_parent: false,
                line_x: None,
                fieldset_content: false,
                known: [true; 2],
                moves: true,
            },
            &InlineAreas::new(),
            Point::default(),
            &mut Floats::default(),
        );
    }

    /// Lays out the absolutely positioned boxes whose containing block is among `children`, a flow
    /// of the size `size` in a container with the style `style`, and puts them in their places
    /// there. What a line holds comes to stand beside it. The others stay to be positioned.
    pub(crate) fn position_inside(
        &mut self,
        children: &mut Vec<Fragment>,
        style: &std::sync::Arc<lhtml_css::ComputedValues>,
        size: Size,
    ) {
        if !holds_containing_block(children) {
            return;
        }
        let area = Rect::new(0., 0., size.width, size.height);
        let mut root = BoxFragment {
            kind: FragmentKind::AnonymousBlock,
            node: None,
            style: std::sync::Arc::new(crate::box_tree::anonymous_style(style)),
            content: area,
            children: children.clone().into(),
            ..BoxFragment::empty(style.clone())
        };
        let rtl = style.direction == Direction::Rtl;
        self.position_box(
            &mut root,
            Context {
                flow: ContainingBlock {
                    width: size.width,
                    height: None,
                },
                absolute: area,
                viewport: area,
                origin: Point::default(),
                marker_edge: None,
                marker_baseline: None,
                flow_rtl: rtl,
                flow_writing_mode: style.writing_mode,
                flow_height: size.height,
                absolute_rtl: rtl,
                viewport_rtl: rtl,
                absolute_writing_mode: style.writing_mode,
                viewport_writing_mode: style.writing_mode,
                flex_parent: false,
                line_x: None,
                fieldset_content: false,
                known: [false; 2],
                moves: false,
            },
            &InlineAreas::new(),
            Point::default(),
            &mut Floats::default(),
        );
        adopt(children, &root.children);
    }

    fn position_box(
        &mut self,
        b: &mut BoxFragment,
        mut cx: Context,
        areas: &InlineAreas,
        piece_origin: Point,
        exclusions: &mut Floats,
    ) {
        let normal = b.content.translate(piece_origin.x, piece_origin.y);
        let fieldset_content = std::mem::take(&mut cx.fieldset_content);
        let s = &b.style;
        let cb = cx.flow;
        if s.position.is_absolute() && !cx.known[usize::from(s.position == Position::Fixed)] {
            return;
        }
        if s.position == Position::Relative && cx.moves {
            let direction = if cx.flow_rtl { Direction::Rtl } else { Direction::Ltr };
            let (dx, dy) = relative_offset(s, cb, direction);
            b.content.x += dx;
            b.content.y += dy;
        }
        let definite = if s.position.is_absolute() {
            let (mut area, rtl, writing_mode) = if s.position == Position::Fixed {
                (cx.viewport, cx.viewport_rtl, cx.viewport_writing_mode)
            } else {
                (cx.absolute, cx.absolute_rtl, cx.absolute_writing_mode)
            };
            let direction = if rtl { Direction::Rtl } else { Direction::Ltr };
            let ends = Ends::new(writing_mode, direction);
            area.x -= cx.origin.x;
            area.y -= cx.origin.y;
            if let FragmentKind::Placeholder(id)
            | FragmentKind::FlexPlaceholder(id, ..)
            | FragmentKind::GridPlaceholder(id, ..) = b.kind
                && let Some(bounds) = self.grid_areas.get(&id)
            {
                area = bounds.translate(area.x, area.y);
            }
            let definite = !s.height.is_auto() || (!s.top.is_auto() && !s.bottom.is_auto());
            if let FragmentKind::Placeholder(id) = b.kind {
                // Static block positions use the normal-flow parent's start edge,
                // even when the positioned containing block is farther up.
                // Inline runs already supply the cursor. A standalone placeholder
                // instead starts at the normal-flow parent's inline-start edge.
                let mut slot = b.content;
                let cursor = cx.line_x.is_some() && s.inline_before_blockification;
                let columns = cx.flow_writing_mode != WritingMode::HorizontalTb;
                let flow_direction = if cx.flow_rtl { Direction::Rtl } else { Direction::Ltr };
                let mut from = Ends::new(cx.flow_writing_mode, flow_direction);
                if cx.flex_parent {
                    from = Ends::default();
                } else if columns {
                    // Lines are columns: their start is the top or the bottom of the flow, or of
                    // the column of a multi-column container that a block has been dealt to.
                    if !cursor {
                        let column = if s.inline_before_blockification { 0. } else { slot.y };
                        slot.y = column + if from.bottom { cx.flow_height } else { 0. };
                    }
                } else {
                    if !s.inline_before_blockification {
                        // A float narrows the line, not the hypothetical block.
                        slot.x -= cx.line_x.unwrap_or_default();
                    }
                    if from.right && !cursor {
                        slot.x += cb.width;
                    }
                }
                let static_end = [
                    (from.right && s.left.is_auto() && s.right.is_auto()).then(|| area.right() - slot.x),
                    (from.bottom && s.top.is_auto() && s.bottom.is_auto()).then(|| area.bottom() - slot.y),
                ];
                *b = self.absolute_box(id, area, slot, ends, static_end, None);
                // Measure the marker gutter from the border, independent of padding.
                if self.tree.get(id).is_outside_marker()
                    && let Some(edge) = cx.marker_edge
                {
                    let gap = crate::marker::outside_gap(
                        b.style.list_style_type,
                        b.style.font_size,
                        b.content.width,
                        matches!(self.tree.get(id).kind, BoxKind::Replaced(_)),
                    );
                    if let Some(baseline) = cx.marker_baseline {
                        // Use the first line of text, or the bottom edge of
                        // a replaced marker, in the same coordinate system.
                        b.content.y += baseline - cx.origin.y - crate::inline::flex_baseline(b, false);
                    }
                    b.content.x = edge - cx.origin.x
                        + if b.style.direction == lhtml_css::properties::Direction::Rtl {
                            gap
                        } else {
                            -gap - b.content.width
                        };
                }
            } else if let FragmentKind::FlexPlaceholder(id, ..) | FragmentKind::GridPlaceholder(id, ..) = b.kind {
                let slot = b.content;
                let container = area;
                let [x, y] = match b.kind {
                    FragmentKind::FlexPlaceholder(_, axes) => axes,
                    FragmentKind::GridPlaceholder(_, justify, align, direction, placed) => {
                        if placed {
                            area = slot;
                        }
                        let item = Ends::new(s.writing_mode, s.direction);
                        let inline = direction == Direction::Rtl;
                        if cx.flow_writing_mode == WritingMode::HorizontalTb {
                            [
                                grid_axis(justify, inline, item.right),
                                grid_axis(align, false, item.bottom),
                            ]
                        } else {
                            let block = crate::flow::vertical::GridAxes(cx.flow_writing_mode).reversed();
                            [
                                grid_axis(align, block, item.right),
                                grid_axis(justify, inline, item.bottom),
                            ]
                        }
                    }
                    _ => unreachable!(),
                };
                let static_x = s.left.is_auto() && s.right.is_auto();
                let static_y = s.top.is_auto() && s.bottom.is_auto();
                let x_bounds = (area.x - slot.x, area.right() - slot.x);
                let width = static_x.then(|| {
                    let (start, end) = x.static_area(slot.width, x_bounds.0, x_bounds.1);
                    end - start
                });
                let mut item = self.absolute_box(id, area, slot, ends, [None; 2], width);
                let rect = item.margin_box();
                // A placed grid child aligns to its tracks, but safe overflow
                // is measured against the grid. When that fails, use the
                // same content start as an unplaced child.
                let offset = |axis: FlexStaticAxis, at, extent, size, start, end, content| {
                    if matches!(b.kind, FragmentKind::GridPlaceholder(_, _, _, _, true)) && axis.alignment().1 {
                        let (lo, hi) = axis.static_area(extent, start - at, end - at);
                        if size > hi - lo {
                            return if axis.flip { content - size } else { 0. };
                        }
                    }
                    at + axis.static_offset(extent, size, start - at, end - at)
                };
                if static_x {
                    item.content.x += offset(
                        x,
                        slot.x,
                        slot.width,
                        rect.width,
                        container.x,
                        container.right(),
                        cb.width,
                    ) - rect.x;
                }
                if static_y {
                    item.content.y += offset(
                        y,
                        slot.y,
                        slot.height,
                        rect.height,
                        container.y,
                        container.bottom(),
                        cx.flow_height,
                    ) - rect.y;
                }
                *b = item;
            }
            definite
        } else {
            resolve_size(s.height, cb.height).is_some()
        };
        // Layout and paint containment also make the absolute containing block
        // (css-contain-2 §3.2, §3.4), and so does a transform (css-transforms-1 §3).
        let holds_fixed = holds_fixed(b);
        if b.style.position != Position::Static || holds_fixed {
            let mut padding = b.padding_box();
            if let Some(gap) = b.border_gap.as_deref() {
                // Legend descendants use the outer fieldset's original border
                // edge. The content wrapper provides its own padding edge.
                let reserved = b.border.top - gap.width;
                padding.y -= reserved;
                padding.height += reserved;
            }
            cx.absolute = padding.translate(cx.origin.x, cx.origin.y);
            cx.absolute_rtl = b.style.direction == lhtml_css::properties::Direction::Rtl;
            cx.absolute_writing_mode = b.style.writing_mode;
            cx.known = [true, cx.known[1] || holds_fixed];
            // Both make the fixed containing block too.
            if holds_fixed {
                (cx.viewport, cx.viewport_rtl) = (cx.absolute, cx.absolute_rtl);
                cx.viewport_writing_mode = cx.absolute_writing_mode;
            }
            if b.kind == FragmentKind::Inline
                && let Some((first, last)) = b.node.and_then(|node| areas.get(&node))
            {
                let (left, right) = if cx.absolute_rtl {
                    (last.x, first.right())
                } else {
                    (first.x, last.right())
                };
                cx.absolute = Rect::new(left, first.y, (right - left).max(0.), (last.bottom() - first.y).max(0.))
                    .translate(
                        cx.origin.x + b.content.x - normal.x,
                        cx.origin.y + b.content.y - normal.y,
                    );
            }
        }
        if !fieldset_content && !matches!(b.kind, FragmentKind::Inline | FragmentKind::AnonymousBlock) {
            cx.line_x = None;
            // Flex layout already positioned its placeholders by alignment.
            cx.flex_parent = matches!(b.style.display, Display::Flex | Display::InlineFlex);
            cx.flow_rtl = b.style.direction == Direction::Rtl;
            cx.flow_writing_mode = b.style.writing_mode;
            cx.flow_height = b.content.height;
            cx.flow = ContainingBlock {
                width: b.content.width,
                height: definite.then_some(b.content.height),
            };
        }
        cx.origin.x += b.content.x;
        cx.origin.y += b.content.y;
        if b.style.display == lhtml_css::properties::Display::ListItem {
            cx.marker_baseline = Some(cx.origin.y - b.content.y + crate::inline::flex_baseline(b, false));
            cx.marker_edge = Some(
                cx.origin.x
                    + if b.style.direction == lhtml_css::properties::Direction::Rtl {
                        b.content.width + b.padding.right + b.border.right
                    } else {
                        -b.padding.left - b.border.left
                    },
            );
        }
        let mut local = InlineAreas::new();
        if b.children
            .iter()
            .filter(|f| matches!(f, Fragment::Line(_)))
            .nth(1)
            .is_some()
        {
            collect_inline_areas(&b.children, Point::default(), &mut local);
        }
        let mut band = None;
        let mut cursor = 0.;
        let mut after_block = false;
        let items = matches!(
            b.style.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        );
        let has_legend = b.border_gap.is_some();
        let holds_absolute = b.style.position != Position::Static || holds_fixed;
        let children = std::sync::Arc::make_mut(&mut b.children);
        for i in 0..children.len() {
            let (before, rest) = children.split_at_mut(i);
            match &mut rest[0] {
                Fragment::Box(child) => {
                    let mut child_cx = cx;
                    if has_legend && i == 1 {
                        child_cx.fieldset_content = true;
                        if holds_absolute {
                            child_cx.absolute = child.padding_box().translate(cx.origin.x, cx.origin.y);
                            child_cx.absolute_rtl = b.style.direction == Direction::Rtl;
                            child_cx.absolute_writing_mode = b.style.writing_mode;
                        }
                        if holds_fixed {
                            (child_cx.viewport, child_cx.viewport_rtl) = (child_cx.absolute, child_cx.absolute_rtl);
                            child_cx.viewport_writing_mode = child_cx.absolute_writing_mode;
                        }
                    }
                    // Reconstruct the float exclusions in normal-flow coordinates.
                    // Relative offsets move the paint, never the exclusion.
                    let in_flow = !child.style.position.is_absolute() && child.style.float == Float::None;
                    if float_only_inline(child) {
                        self.position_inline_floats(child, &b.style, b.content.width, cursor, before, exclusions);
                    } else if in_flow {
                        cursor = child.margin_box().bottom();
                        after_block = true;
                    } else if !child.style.position.is_absolute() {
                        exclusions.record(child);
                    }
                    // Standalone inline placeholders have no line cursor. Use
                    // the start of the available band at their static height.
                    if matches!(child.kind, FragmentKind::Placeholder(_))
                        && child.style.inline_before_blockification
                        && !cx.flex_parent
                        && cx.line_x.is_none()
                        && child.style.left.is_auto()
                        && child.style.right.is_auto()
                    {
                        let key = (child.content.y, exclusions.len());
                        let mut shift = match band {
                            Some((cached, shift)) if cached == key => shift,
                            _ => {
                                let shift = exclusions.inline_start_shift(child.content.y, cx.flow.width, cx.flow_rtl);
                                band = Some((key, shift));
                                shift
                            }
                        };
                        // CSS Position 3 §3.5.2 and CSS Text 3 §8.1. An
                        // inline alone in its block has no line fragment
                        // to supply the hypothetical line's indentation.
                        if cx.flow_writing_mode == WritingMode::HorizontalTb {
                            let indent = b.style.text_indent;
                            shift += indent.resolve(Some(cx.flow.width), !after_block || indent.each_line);
                        }
                        if cx.flow_rtl {
                            child.content.x -= shift;
                        } else {
                            child.content.x += shift;
                        }
                    }
                    let origin = exclusions.origin;
                    let shared = in_flow && !items && shares_float_context(child);
                    if shared {
                        exclusions.origin.x += child.content.x;
                        exclusions.origin.y += child.content.y;
                    }
                    let mut independent = Floats::default();
                    self.position_box(
                        child,
                        child_cx,
                        areas,
                        Point {
                            x: normal.x,
                            y: normal.y,
                        },
                        if shared { exclusions } else { &mut independent },
                    );
                    exclusions.origin = origin;
                }
                Fragment::Line(line) => {
                    let mut line_cx = cx;
                    line_cx.line_x = Some(line.rect.x);
                    if let Some(edge) = &mut line_cx.marker_edge {
                        *edge += line.rect.x;
                        line_cx.marker_baseline = Some(cx.origin.y + line.rect.y + line.baseline);
                    }
                    line_cx.origin.x += line.rect.x;
                    line_cx.origin.y += line.rect.y;
                    for piece in &mut line.children {
                        if let Fragment::Box(child) = piece {
                            self.position_box(
                                child,
                                line_cx,
                                &local,
                                Point {
                                    x: line.rect.x,
                                    y: line.rect.y,
                                },
                                &mut Floats::default(),
                            );
                        }
                    }
                }
                Fragment::Text(_) => {}
            }
        }
    }

    /// CSS 2.2 §§10.3.7 and 10.6.4. Solve width before laying out children,
    /// then use their BFC height if the vertical equation leaves height auto.
    fn absolute_box(
        &mut self,
        id: BoxId,
        area: Rect,
        slot: Rect,
        ends: Ends,
        [static_right, static_bottom]: [Option<f32>; 2],
        static_width: Option<f32>,
    ) -> BoxFragment {
        let b = self.tree.get(id);
        let s = &b.style;
        let width = Some(area.width);
        let height = Some(area.height);
        let margin_basis = if ends.columns { area.height } else { area.width };
        let margin = Some(margin_basis);
        let (padding, border) = self.table_edges(id, margin_basis);
        let dx = padding.horizontal() + border.horizontal();
        let dy = padding.vertical() + border.vertical();
        let mut horizontal = Axis::new(
            area.width,
            slot.x - area.x,
            dx,
            s.left,
            s.right,
            s.margin_left.resolve(margin),
            s.margin_right.resolve(margin),
        );
        if let Some(right) = static_right {
            horizontal.start = None;
            horizontal.end = Some(right);
        }
        // Solve from inline start so both overconstraint and negative auto
        // margins give way on the containing block's inline-end side.
        if ends.right {
            std::mem::swap(&mut horizontal.start, &mut horizontal.end);
            std::mem::swap(&mut horizontal.before, &mut horizontal.after);
        }
        let mut vertical = Axis::new(
            area.height,
            slot.y - area.y,
            dy,
            s.top,
            s.bottom,
            s.margin_top.resolve(margin),
            s.margin_bottom.resolve(margin),
        );
        if let Some(bottom) = static_bottom {
            vertical.start = None;
            vertical.end = Some(bottom);
        }
        if ends.bottom {
            std::mem::swap(&mut vertical.start, &mut vertical.end);
            std::mem::swap(&mut vertical.before, &mut vertical.after);
        }
        let (align_x, align_y) = if ends.columns {
            (s.align_self, s.justify_self)
        } else {
            (s.justify_self, s.align_self)
        };
        let own = Ends::new(s.writing_mode, s.direction);
        horizontal.set_baseline_fallback(align_x, own.right != ends.right);
        vertical.set_baseline_fallback(align_y, own.bottom != ends.bottom);
        // A vertical block measures its inline contents against the available height.
        if crate::flow::vertical::flow_box(self.tree, b) && !matches!(s.display, Display::Table | Display::InlineTable)
        {
            let mut fragment = self.vertical_box(
                id,
                ContainingBlock {
                    width: area.width,
                    height,
                },
                crate::flow::vertical::InlineSize::Positioned {
                    available: vertical.available(),
                    stretch_inline: vertical.stretches(),
                    stretch_block: horizontal.stretches().then(|| horizontal.available()),
                    edges: (padding, border),
                },
            );
            let w = fragment.content.width + (fragment.padding.horizontal() - padding.horizontal());
            let h = fragment.content.height;
            let (x, left, right) = horizontal.place(w, !s.width.is_auto(), !ends.columns, ends.right);
            let (y, top, bottom) = vertical.place(h, !s.height.is_auto(), ends.columns, ends.bottom);
            fragment.content.x = area.x + x + fragment.border.left + fragment.padding.left;
            fragment.content.y = area.y + y + fragment.border.top + fragment.padding.top;
            fragment.margin = Edges {
                top,
                right,
                bottom,
                left,
            };
            return fragment;
        }
        let mut fragment_style = s.clone();
        let (kind, image, children, w, h, specified_w, specified_h) = if let BoxKind::Replaced(content) = &b.kind {
            let (w, h) = replaced_size(
                s,
                content,
                ContainingBlock {
                    width: area.width,
                    height,
                },
                padding,
                border,
            );
            (
                FragmentKind::Replaced,
                content.image().cloned(),
                Vec::new(),
                w,
                h,
                true,
                true,
            )
        } else {
            let width_limit = |v| content_size(v, s, dx);
            let height_limit = |v| content_size(v, s, dy);
            // CSS 2 §17.5.2.2: opposing insets limit the available width
            // of an auto table, but do not stretch it past its columns.
            let table = matches!(s.display, Display::Table | Display::InlineTable);
            // CSS Sizing 4 §4.1 and CSS Position 3 §4.1: a definite size
            // transfers through the preferred ratio to the automatic axis.
            // Apply limits on the source axis first. The result is definite
            // for percentage children and for distributing auto margins.
            let specified_height = resolve_size(s.height, height).map(height_limit);
            let min_h = resolve_size(s.min_height, height).map_or(0., height_limit);
            let max_h = height_limit(resolve_max(s.max_height, height));
            let ratio_w = if !table && s.width.is_auto() {
                specified_height.and_then(|h| ratio_size(s, h.min(max_h).max(min_h), dy, dx, true))
            } else {
                None
            };
            let specified_width = resolve_size(s.width, width);
            let w = self
                .table_width(id, specified_width)
                .map(width_limit)
                .or(ratio_w)
                .unwrap_or_else(|| {
                    if !table && horizontal.stretches() && s.width.is_auto() {
                        horizontal.available()
                    } else {
                        // Negative insets cannot enlarge an auto table's containing block.
                        let outer = dx + horizontal.before.unwrap_or_default() + horizontal.after.unwrap_or_default();
                        let available = static_width
                            .map(|w| w - outer)
                            .unwrap_or_else(|| horizontal.available())
                            .max(0.);
                        self.preferred_width(
                            id,
                            area.width,
                            if table { available.min(area.width) } else { available },
                            outer,
                        )
                    }
                });
            let used_w = w
                .min(width_limit(resolve_max(s.max_width, width)))
                .max(resolve_size(s.min_width, width).map_or(0., width_limit));
            let used_w = if table {
                self.table_min_width(id, dx).map_or(used_w, |m| used_w.max(m))
            } else {
                used_w
            };
            // An auto table keeps its intrinsic height too. Distribute
            // remaining space to auto margins after sizing on both axes.
            let ratio_h = if !table && s.height.is_auto() && specified_width.is_some() {
                ratio_size(s, used_w, dx, dy, false)
            } else {
                None
            };
            // CSS Position 3 §4.1: both insets stretch only an automatic size. CSS Sizing 3 §3.2:
            // the content keywords are its content height in the block axis.
            let content_height = matches!(s.height, ComputedLengthOrAuto::Intrinsic(_));
            let h = specified_height
                .or(ratio_h)
                .or_else(|| (!table && !content_height && vertical.stretches()).then(|| vertical.available()));
            let (used_h, children) =
                if let Some(grid) = self.table_contents(id, (padding, border), used_w, h, min_h, max_h) {
                    crate::flow::clear_table_wrapper_overflow(&mut fragment_style);
                    grid
                } else {
                    let clamp_h = |h: f32| h.min(max_h).max(min_h);
                    let (mut children, content) = self.independent_contents(
                        id,
                        ContainingBlock {
                            width: used_w,
                            height: h.map(clamp_h),
                        },
                    );
                    let used = clamp_h(h.unwrap_or(content));
                    crate::flow::centre_content(s, used - content, &mut children);
                    (used, children)
                };
            (
                FragmentKind::Block,
                None,
                children,
                used_w,
                used_h,
                table || !s.width.is_auto() || ratio_w.is_some() || w != used_w,
                table || !s.height.is_auto() || ratio_h.is_some() || h.is_some_and(|h| h != used_h),
            )
        };
        let (x, left, right) = horizontal.place(w, specified_w, !ends.columns, ends.right);
        let (y, top, bottom) = vertical.place(h, specified_h, ends.columns, ends.bottom);
        let mut fragment = BoxFragment {
            kind,
            node: b.node,
            style: fragment_style,
            content: Rect::new(
                area.x + x + border.left + padding.left,
                area.y + y + border.top + padding.top,
                w,
                h,
            ),
            padding,
            border,
            margin: Edges {
                top,
                right,
                bottom,
                left,
            },
            children: children.into(),
            image,
            scrollable_overflow: None,
            scroll_offset: (0., 0.),
            scroll_origin: (0., 0.),
            border_gap: None,
            flex_baselines: [None; 2],
        };
        if let Some(legend) = self.rendered_legend(id, w, border.top, s.direction) {
            legend.place(&mut fragment);
        }
        crate::flow::wrap_fieldset_content(&mut fragment);
        fragment
    }
}

/// The physical sides where the axes of a writing mode start, other than left and top.
#[derive(Clone, Copy, Default)]
struct Ends {
    columns: bool,
    right: bool,
    bottom: bool,
}

impl Ends {
    fn new(mode: WritingMode, direction: Direction) -> Self {
        let axes = crate::flow::vertical::GridAxes(mode);
        let columns = axes.vertical();
        let inline = axes.direction(direction) == Direction::Rtl;
        Self {
            columns,
            right: if columns { axes.reversed() } else { inline },
            bottom: columns && inline,
        }
    }
}

/// One dimension of an absolutely positioned margin box, measured from the
/// containing padding edge. Insets use this axis, margins always use width.
struct Axis {
    room: f32,
    start: Option<f32>,
    end: Option<f32>,
    before: Option<f32>,
    after: Option<f32>,
    baseline_end: Option<bool>,
}

impl Axis {
    fn new(
        basis: f32,
        slot: f32,
        edges: f32,
        start: ComputedLengthOrAuto,
        end: ComputedLengthOrAuto,
        before: Option<f32>,
        after: Option<f32>,
    ) -> Self {
        let mut start = resolve_size(start, Some(basis));
        let end = resolve_size(end, Some(basis));
        if start.is_none() && end.is_none() {
            start = Some(slot);
        }
        Self {
            room: basis - edges,
            start,
            end,
            before,
            after,
            baseline_end: None,
        }
    }

    fn both(&self) -> bool {
        self.start.is_some() && self.end.is_some()
    }

    // CSS Align 3 §4.2: with no sharing context use safe self-start for first
    // baseline, safe self-end for last. With two non-auto insets, CSS Position 3
    // §§4.1 and 4.3 use a fit-content size and align it within those insets.
    fn set_baseline_fallback(&mut self, align: Alignment, opposite_start: bool) {
        if self.both() {
            self.baseline_end = match align {
                Alignment::Baseline => Some(opposite_start),
                Alignment::LastBaseline => Some(!opposite_start),
                _ => None,
            };
        }
    }

    fn stretches(&self) -> bool {
        self.both() && self.baseline_end.is_none()
    }

    // Preserve negative stretch until min-size clamping so the margin
    // equation is solved again with the clamped size.
    fn available(&self) -> f32 {
        self.room
            - self.start.unwrap_or_default()
            - self.end.unwrap_or_default()
            - self.before.unwrap_or_default()
            - self.after.unwrap_or_default()
    }

    /// Border start and used margins. Auto margins are zero unless all
    /// three terms are definite (including after a min/max re-solve).
    /// The physical position and margins of a box whose axis starts at the far side when
    /// `reversed`; the insets and margins here are then already swapped.
    fn place(&self, size: f32, definite: bool, inline: bool, reversed: bool) -> (f32, f32, f32) {
        let (at, before, after) = self.solve(size, definite, inline);
        if reversed {
            (self.room - at - size, after, before)
        } else {
            (at, before, after)
        }
    }

    fn solve(&self, size: f32, definite: bool, inline: bool) -> (f32, f32, f32) {
        let mut a = self.before.unwrap_or_default();
        let mut b = self.after.unwrap_or_default();
        let space = self.room - size - self.end.unwrap_or_default();
        if (definite || self.baseline_end.is_some())
            && let (Some(start), Some(_)) = (self.start, self.end)
        {
            let remainder = space - start;
            match (self.before, self.after) {
                (None, None) if inline && remainder < 0. => b = remainder,
                (None, None) => {
                    a = remainder / 2.;
                    b = a;
                }
                (None, _) => a = remainder - b,
                (_, None) => b = remainder - a,
                (Some(_), Some(_)) if self.baseline_end == Some(true) => {
                    return (start + a + (remainder - a - b).max(0.), a, b);
                }
                _ => {} // LTR overconstraint drops right or bottom.
            }
        }
        (self.start.map_or(space - b, |start| start + a), a, b)
    }
}

/// CSS 2.2 §9.4.3. The containing block's direction breaks horizontal ties.
pub(crate) fn relative_offset(s: &lhtml_css::ComputedValues, cb: ContainingBlock, direction: Direction) -> (f32, f32) {
    let left = resolve_size(s.left, Some(cb.width));
    let right = resolve_size(s.right, Some(cb.width)).map(|v| -v);
    let x = match direction {
        Direction::Rtl => right.or(left),
        Direction::Ltr => left.or(right),
    };
    let y = resolve_size(s.top, cb.height).or_else(|| resolve_size(s.bottom, cb.height).map(|v| -v));
    (x.unwrap_or_default(), y.unwrap_or_default())
}

/// Keep an inline's fragment and its contents together for positioning,
/// Appendix E step 8 and the group that `opacity` makes of them (css-color-4 §3.3).
/// Finish inner pieces first, including at soft wraps.
pub(crate) fn finish_inline(children: &mut Vec<Fragment>, index: usize, mut piece: BoxFragment) {
    if piece.nests_inline_content() {
        piece.children = children.split_off(index + 1).into();
        for child in std::sync::Arc::make_mut(&mut piece.children) {
            let rect = match child {
                Fragment::Box(b) => &mut b.content,
                Fragment::Text(t) => {
                    t.baseline -= piece.content.y;
                    &mut t.rect
                }
                Fragment::Line(_) => unreachable!("a line cannot contain a nested bare line"),
            };
            rect.x -= piece.content.x;
            rect.y -= piece.content.y;
        }
    }
    children[index] = Fragment::Box(piece);
}
