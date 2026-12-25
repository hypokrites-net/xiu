//! CSS 2.2 §§9.3.2, 9.4.3 and 9.6. The first pass records static positions.
//! Once in-flow sizes are final, walk the fragments in tree order, translating
//! relative boxes and laying out out-of-flow subtrees in their own BFCs.

use std::collections::HashMap;

use lhtml_css::properties::{Direction, Display, Float, Position, WritingMode};
use lhtml_css::values::ComputedLengthOrAuto;
use lhtml_dom::NodeId;

use crate::float::{Floats, float_only_inline, shares_float_context};
use crate::flow::{ContainingBlock, Layout, content_size, replaced_size, resolve_max, resolve_size};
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
    absolute_rtl: bool,
    viewport_rtl: bool,
    absolute_writing_mode: WritingMode,
    viewport_writing_mode: WritingMode,
    flex_parent: bool,
    line_x: Option<f32>,
    fieldset_content: bool,
}

// CSS Position 3, inline containing blocks. Keep the first and last
// padding boxes in the line container's space. Intermediate lines don't
// enlarge the rectangle. Each piece still paints at its own line offset.
type InlineAreas = HashMap<NodeId, (Rect, Rect)>;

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
            Fragment::Box(b) if b.kind == FragmentKind::Inline && b.style.position != Position::Static => {
                if let Some(node) = b.node {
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

impl Layout<'_> {
    pub(crate) fn placeholder(&mut self, id: BoxId, x: f32, y: f32) -> BoxFragment {
        let b = self.tree.get(id);
        BoxFragment {
            kind: FragmentKind::Placeholder(id),
            node: b.node,
            style: b.style.clone(),
            content: Rect::new(x, y, 0., 0.),
            padding: Edges::default(),
            border: Edges::default(),
            margin: Edges::default(),
            children: Default::default(),
            image: None,
            scrollable_overflow: None,
            scroll_offset: (0., 0.),
            scroll_origin: (0., 0.),
            scroll_thumb: None,
            border_gap: None,
            flex_baselines: [None; 2],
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
                absolute_rtl: root.style.direction == lhtml_css::properties::Direction::Rtl,
                viewport_rtl: root.style.direction == lhtml_css::properties::Direction::Rtl,
                absolute_writing_mode: root.style.writing_mode,
                viewport_writing_mode: root.style.writing_mode,
                flex_parent: false,
                line_x: None,
                fieldset_content: false,
            },
            &InlineAreas::new(),
            Point::default(),
            &mut Floats::default(),
        );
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
        if s.position == Position::Relative {
            // The containing block's direction breaks horizontal ties.
            let left = resolve_size(s.left, Some(cb.width));
            let right = resolve_size(s.right, Some(cb.width)).map(|v| -v);
            b.content.x += if cx.flow_rtl { right.or(left) } else { left.or(right) }.unwrap_or_default();
            b.content.y += resolve_size(s.top, cb.height)
                .or_else(|| resolve_size(s.bottom, cb.height).map(|v| -v))
                .unwrap_or_default();
        }
        let definite = if s.position.is_absolute() {
            let (mut area, rtl, writing_mode) = if s.position == Position::Fixed {
                (cx.viewport, cx.viewport_rtl, cx.viewport_writing_mode)
            } else {
                (cx.absolute, cx.absolute_rtl, cx.absolute_writing_mode)
            };
            let turns = writing_mode == WritingMode::HorizontalTb;
            area.x -= cx.origin.x;
            area.y -= cx.origin.y;
            let definite = !s.height.is_auto() || (!s.top.is_auto() && !s.bottom.is_auto());
            if let FragmentKind::Placeholder(id) = b.kind {
                // Static block positions use the normal-flow parent's start edge,
                // even when the positioned containing block is farther up.
                // Inline runs already supply the cursor. A standalone placeholder
                // instead starts at the normal-flow parent's inline-start edge.
                let mut slot = b.content;
                if !s.inline_before_blockification {
                    // A float narrows the line, not the hypothetical block.
                    slot.x -= cx.line_x.unwrap_or_default();
                }
                let static_right =
                    (cx.flow_rtl && !cx.flex_parent && s.left.is_auto() && s.right.is_auto()).then(|| {
                        let cursor = cx.line_x.is_some() && s.inline_before_blockification;
                        area.right() - slot.x - if cursor { 0. } else { cb.width }
                    });
                *b = self.absolute_box(id, area, slot, (rtl, turns), static_right, None);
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
            } else if let FragmentKind::FlexPlaceholder(id, [x, y]) = b.kind {
                let slot = b.content;
                let static_x = s.left.is_auto() && s.right.is_auto();
                let static_y = s.top.is_auto() && s.bottom.is_auto();
                let x_bounds = (area.x - slot.x, area.right() - slot.x);
                let y_bounds = (area.y - slot.y, area.bottom() - slot.y);
                let width = static_x.then(|| {
                    let (start, end) = x.static_area(slot.width, x_bounds.0, x_bounds.1);
                    end - start
                });
                let mut item = self.absolute_box(id, area, slot, (rtl, turns), None, width);
                let rect = item.margin_box();
                if static_x {
                    let x = x.static_offset(slot.width, rect.width, x_bounds.0, x_bounds.1);
                    item.content.x += slot.x + x - rect.x;
                }
                if static_y {
                    let y = y.static_offset(slot.height, rect.height, y_bounds.0, y_bounds.1);
                    item.content.y += slot.y + y - rect.y;
                }
                *b = item;
            } else if let FragmentKind::GridPlaceholder(id, justify, align, direction, positioned) = b.kind {
                use crate::flow::grid::offset;
                use lhtml_css::properties::{Direction, GridLine};
                let slot = b.content;
                if positioned {
                    if !matches!(
                        (&s.grid_column_start, &s.grid_column_end),
                        (GridLine::Auto, GridLine::Auto)
                    ) {
                        area.x = slot.x;
                        area.width = slot.width;
                    }
                    if !matches!((&s.grid_row_start, &s.grid_row_end), (GridLine::Auto, GridLine::Auto)) {
                        area.y = slot.y;
                        area.height = slot.height;
                    }
                }
                // The items of a grid keep horizontal contents in both flows, so this one does too.
                let mut item = self.absolute_box(id, area, slot, (rtl, false), None, None);
                let rect = item.margin_box();
                if s.left.is_auto() && s.right.is_auto() {
                    let free = slot.width - rect.width;
                    let shift = offset(justify, free);
                    item.content.x += if direction == Direction::Rtl {
                        free - shift
                    } else {
                        shift
                    };
                }
                if s.top.is_auto() && s.bottom.is_auto() {
                    item.content.y += offset(align, slot.height - rect.height);
                }
                *b = item;
            }
            definite
        } else {
            resolve_size(s.height, cb.height).is_some()
        };
        // Layout and paint containment also make the absolute containing block
        // (css-contain-2 §3.2, §3.4), and so does a transform (css-transforms-1 §3).
        let holds_fixed =
            b.style.contain.any || b.is_transform_root() || (b.style.fieldset_layout && !b.style.filter.is_empty());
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
                        let shift = match band {
                            Some((cached, shift)) if cached == key => shift,
                            _ => {
                                let shift = exclusions.inline_start_shift(child.content.y, cx.flow.width, cx.flow_rtl);
                                band = Some((key, shift));
                                shift
                            }
                        };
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
        (rtl, turns): (bool, bool),
        static_right: Option<f32>,
        static_width: Option<f32>,
    ) -> BoxFragment {
        let b = self.tree.get(id);
        let s = &b.style;
        let width = Some(area.width);
        let height = Some(area.height);
        let (padding, border) = self.table_edges(id, area.width);
        let dx = padding.horizontal() + border.horizontal();
        let dy = padding.vertical() + border.vertical();
        let mut horizontal = Axis::new(
            area.width,
            slot.x - area.x,
            dx,
            s.left,
            s.right,
            s.margin_left.resolve(width),
            s.margin_right.resolve(width),
        );
        if let Some(right) = static_right {
            horizontal.start = None;
            horizontal.end = Some(right);
        }
        // Solve from inline start so both overconstraint and negative auto
        // margins give way on the containing block's inline-end side.
        if rtl {
            std::mem::swap(&mut horizontal.start, &mut horizontal.end);
            std::mem::swap(&mut horizontal.before, &mut horizontal.after);
        }
        let vertical = Axis::new(
            area.height,
            slot.y - area.y,
            dy,
            s.top,
            s.bottom,
            s.margin_top.resolve(width),
            s.margin_bottom.resolve(width),
        );
        // An orthogonal vertical block measures its inline contents against
        // the horizontal containing block's available height.
        if turns
            && crate::flow::vertical::flow_box(self.tree, b)
            && !matches!(s.display, Display::Table | Display::InlineTable)
        {
            let mut fragment = self.vertical_box(
                id,
                ContainingBlock {
                    width: area.width,
                    height,
                },
                crate::flow::vertical::InlineSize::Positioned {
                    available: vertical.available(),
                    stretch_inline: vertical.both(),
                    stretch_block: horizontal.both().then(|| horizontal.available()),
                    edges: (padding, border),
                },
            );
            let w = fragment.content.width + (fragment.padding.horizontal() - padding.horizontal());
            let h = fragment.content.height;
            let (x, left, right) = horizontal.solve(w, !s.width.is_auto(), true);
            let (x, left, right) = if rtl {
                (horizontal.room - x - w, right, left)
            } else {
                (x, left, right)
            };
            let (y, top, bottom) = vertical.solve(h, !s.height.is_auto(), false);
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
            let w = self
                .table_width(id, resolve_size(s.width, width))
                .map(width_limit)
                .unwrap_or_else(|| {
                    if !table && horizontal.both() && s.width.is_auto() {
                        horizontal.available()
                    } else {
                        // Negative insets cannot enlarge an auto table's containing block.
                        let available = static_width
                            .map(|w| {
                                w - dx - horizontal.before.unwrap_or_default() - horizontal.after.unwrap_or_default()
                            })
                            .unwrap_or_else(|| horizontal.available())
                            .max(0.);
                        self.shrink_to_fit(id, if table { available.min(area.width) } else { available })
                    }
                });
            let used_w = w
                .min(width_limit(resolve_max(s.max_width, width)))
                .max(resolve_size(s.min_width, width).map_or(0., width_limit));
            // An auto table keeps its intrinsic height too. Distribute
            // remaining space to auto margins after sizing on both axes.
            let h = resolve_size(s.height, height)
                .map(height_limit)
                .or_else(|| (!table && vertical.both()).then(|| vertical.available()));
            let min_h = resolve_size(s.min_height, height).map_or(0., height_limit);
            let max_h = height_limit(resolve_max(s.max_height, height));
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
                table || !s.width.is_auto() || w != used_w,
                table || !s.height.is_auto() || h.is_some_and(|h| h != used_h),
            )
        };
        let (x, left, right) = horizontal.solve(w, specified_w, true);
        let (x, left, right) = if rtl {
            (horizontal.room - x - w, right, left)
        } else {
            (x, left, right)
        };
        let (mut y, top, bottom) = vertical.solve(h, specified_h, false);
        // In sideways-lr the inline start for the static position is the bottom.
        if s.writing_mode == lhtml_css::properties::WritingMode::SidewaysLr && s.top.is_auto() && s.bottom.is_auto() {
            y = area.height - (slot.y - area.y) - h - dy - bottom;
        }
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
            scroll_thumb: None,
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

/// One dimension of an absolutely positioned margin box, measured from the
/// containing padding edge. Insets use this axis, margins always use width.
struct Axis {
    room: f32,
    start: Option<f32>,
    end: Option<f32>,
    before: Option<f32>,
    after: Option<f32>,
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
        }
    }

    fn both(&self) -> bool {
        self.start.is_some() && self.end.is_some()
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
    fn solve(&self, size: f32, definite: bool, horizontal: bool) -> (f32, f32, f32) {
        let mut a = self.before.unwrap_or_default();
        let mut b = self.after.unwrap_or_default();
        let space = self.room - size - self.end.unwrap_or_default();
        if definite && let (Some(start), Some(_)) = (self.start, self.end) {
            let remainder = space - start;
            match (self.before, self.after) {
                (None, None) if horizontal && remainder < 0. => b = remainder,
                (None, None) => {
                    a = remainder / 2.;
                    b = a;
                }
                (None, _) => a = remainder - b,
                (_, None) => b = remainder - a,
                _ => {} // LTR overconstraint drops right or bottom.
            }
        }
        (self.start.map_or(space - b, |start| start + a), a, b)
    }
}

/// Keep an inline's fragment and its contents together for positioning and
/// Appendix E step 8. Finish inner pieces first, including at soft wraps.
pub(crate) fn finish_inline(children: &mut Vec<Fragment>, index: usize, mut piece: BoxFragment) {
    if matches!(piece.style.position, Position::Relative | Position::Sticky) {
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
