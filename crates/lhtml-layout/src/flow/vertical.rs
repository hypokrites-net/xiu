//! Vertical block flow and its contributions to physical box sizing.

use lhtml_css::properties::{Float, TextAlign};
use lhtml_css::transform::{TransformFunction, TransformOrigin};

use super::*;
use crate::box_tree::LayoutBox;
use crate::fragment::{LineFragment, TextFragment};

pub(crate) enum InlineSize {
    Shrink(f32),
    Fill(Direction),
    Legend(Direction),
    Item {
        margin_basis: f32,
        block_basis: Option<f32>,
        width: Option<f32>,
        height: Option<f32>,
    },
    Positioned {
        available: f32,
        stretch_inline: bool,
        stretch_block: Option<f32>,
        edges: (Edges, Edges),
    },
}

pub(crate) fn flow_box(tree: &BoxTree, b: &LayoutBox) -> bool {
    vertical_grid(b)
        || b.style.writing_mode != WritingMode::HorizontalTb
            && matches!(b.kind, BoxKind::Block | BoxKind::InlineBlock | BoxKind::AnonymousBlock)
            && (matches!(
                b.style.display,
                Display::Block | Display::InlineBlock | Display::FlowRoot | Display::ListItem
            ) || (b.style.display == Display::Table && b.children.iter().all(|&id| !tree.get(id).block_level)))
            && !horizontal_control_contents(tree, b)
}

/// Tables keep the sizes of their own algorithm.
pub(super) fn sized_in_columns(tree: &BoxTree, b: &LayoutBox) -> bool {
    flow_box(tree, b) && b.style.display != Display::Table
}

// Widget values use the control's node and an explicitly horizontal text style.
pub(super) fn horizontal_control_contents(tree: &BoxTree, b: &LayoutBox) -> bool {
    b.node.is_some()
        && b.children.iter().any(|&id| {
            let child = tree.get(id);
            matches!(child.kind, BoxKind::Text(_))
                && b.node == child.node
                && child.style.writing_mode == WritingMode::HorizontalTb
        })
}

pub(super) fn vertical_grid(b: &LayoutBox) -> bool {
    b.uses_grid_layout() && b.style.writing_mode != WritingMode::HorizontalTb
}

/// Whether the columns of `child` are part of the flow of a container with the style `parent`: a
/// block with another block direction has a formatting context of its own (css-writing-modes-4 §3.2).
fn shares_columns(tree: &BoxTree, parent: &ComputedValues, child: &LayoutBox) -> bool {
    !child.is_float() && flow_box(tree, child) && joins(parent, &child.style)
}

fn joins(parent: &ComputedValues, child: &ComputedValues) -> bool {
    child.writing_mode == parent.writing_mode && !independent(child)
}

/// [`ignored_for_clamp`] for what became columns: one with nothing in flow has no width.
fn ignored_column(item: &Fragment) -> bool {
    match item {
        Fragment::Line(l) => l.rect.width == 0. && crate::inline::holds_only_placeholders(l),
        Fragment::Box(b) => {
            b.style.position.is_absolute()
                || (b.kind == FragmentKind::AnonymousBlock && b.children.iter().all(ignored_column))
        }
        Fragment::Text(_) => false,
    }
}

impl ClampPoints {
    /// [`ClampPoints::visit`] along the columns of `parent`. Margins never collapse there, so each
    /// frame counts its own as part of its end edge. `room` is the width of a box whose columns
    /// already stand from its right, and `basis` that of percentages.
    fn visit_columns(
        &mut self,
        items: &[Fragment],
        parent: &ComputedValues,
        frames: &mut Vec<ClampFrame>,
        room: Option<f32>,
        basis: f32,
    ) {
        let reversed = block_reversed(parent.writing_mode);
        let span = |r: Rect| room.map_or((r.x, r.right()), |room| (room - r.right(), room - r.x));
        for item in items {
            if ignored_column(item) || !in_flow(item) {
                continue;
            }
            let total = self.total;
            let end = match item {
                Fragment::Line(l) => {
                    self.lines += 1;
                    span(l.rect).1
                }
                Fragment::Box(b) => {
                    let style = &b.style;
                    let after = if reversed { b.margin.left } else { b.margin.right };
                    if matches!(b.kind, FragmentKind::Block | FragmentKind::AnonymousBlock) && joins(parent, style) {
                        let edges = b.padding.horizontal() + b.border.horizontal();
                        let definite = resolve_size(style.width, Some(basis)).is_some() || style.contain.size;
                        frames.push(ClampFrame {
                            top: span(b.content).0,
                            min: resolve_size(style.min_width, Some(basis))
                                .map_or(0., |w| content_size(w, style, edges)),
                            max: content_size(resolve_max(style.max_width, Some(basis)), style, edges),
                            fixed: definite.then_some(b.content.width),
                            edge: after
                                + if reversed {
                                    b.padding.left + b.border.left
                                } else {
                                    b.padding.right + b.border.right
                                },
                            margin: 0.,
                        });
                        let inside = if definite { b.content.width } else { 0. };
                        let room = reversed.then_some(b.content.width);
                        self.visit_columns(&b.children, style, frames, room, inside);
                        frames.pop();
                    }
                    span(b.border_box()).1 + after
                }
                Fragment::Text(_) => continue,
            };
            if self.total == total {
                self.add(frames, (end, CollapsedMargin::default()));
            }
        }
    }
}

fn block_reversed(mode: WritingMode) -> bool {
    matches!(mode, WritingMode::VerticalRl | WritingMode::SidewaysRl)
}

// CSS 2.2 §9.5.1. A later float cannot start before an earlier one.
// Keep the visible edges on each side in decreasing block-end order.
// A new edge hides any shorter ones behind it, so each edge is pushed
// once and popped at most once, including when we look for more room.
#[derive(Default)]
struct ColumnFloats {
    sides: [Vec<Exclusion>; 2],
    cursor: f32,
}

struct Exclusion {
    end: f32,
    occupied: f32,
}

impl ColumnFloats {
    fn clearance(&self, clear: Clear) -> f32 {
        let end = |side: usize| self.sides[side].first().map_or(0., |edge| edge.end);
        match clear {
            Clear::Left => end(0),
            Clear::Right => end(1),
            Clear::Both => end(0).max(end(1)),
            Clear::None => f32::NEG_INFINITY,
        }
    }

    fn place(&mut self, f: &mut BoxFragment, mode: WritingMode, height: f32, advance: f32) -> f32 {
        let size = f.margin_box();
        let side = usize::from(f.style.float == Float::Right);
        self.cursor = self.cursor.max(advance).max(self.clearance(f.style.clear));
        loop {
            for edges in &mut self.sides {
                while edges.last().is_some_and(|edge| edge.end <= self.cursor) {
                    edges.pop();
                }
            }
            let occupied = self
                .sides
                .each_ref()
                .map(|edges| edges.last().map_or(0., |edge| edge.occupied));
            let next = self
                .sides
                .iter()
                .filter_map(|edges| edges.last())
                .map(|edge| edge.end)
                .fold(f32::INFINITY, f32::min);
            if size.height <= height - occupied[0] - occupied[1] || !next.is_finite() {
                // Writing Modes 4 §6.2: float sides are line-relative in
                // the containing block. Only sideways-lr has line-left below.
                let extent = occupied[side] + size.height;
                let bottom = (side == 1) ^ (mode == WritingMode::SidewaysLr);
                f.content.y += if bottom { height - extent } else { occupied[side] };
                let end = self.cursor + size.width;
                if end > self.cursor && size.height >= 0. {
                    let edges = &mut self.sides[side];
                    while edges.last().is_some_and(|edge| edge.end <= end) {
                        edges.pop();
                    }
                    edges.push(Exclusion { end, occupied: extent });
                }
                return self.cursor;
            }
            self.cursor = next;
        }
    }
}

/// Grid track coordinates have the inline axis on x and block-start at y = 0.
/// The existing grid RTL placement makes x increase toward the physical bottom.
#[derive(Clone, Copy)]
pub(crate) struct GridAxes(pub WritingMode);

impl GridAxes {
    pub fn vertical(self) -> bool {
        self.0 != WritingMode::HorizontalTb
    }

    pub fn reversed(self) -> bool {
        block_reversed(self.0)
    }

    pub fn direction(self, direction: Direction) -> Direction {
        if (direction == Direction::Rtl) ^ (self.0 == WritingMode::SidewaysLr) {
            Direction::Rtl
        } else {
            Direction::Ltr
        }
    }

    pub fn edges(self, edges: Edges) -> Edges {
        if !self.vertical() {
            return edges;
        }
        let mut edges = transpose_edges(edges);
        if self.reversed() {
            std::mem::swap(&mut edges.top, &mut edges.bottom);
        }
        edges
    }

    pub fn style(self, physical: &Arc<ComputedValues>) -> Arc<ComputedValues> {
        let mut style = physical.clone();
        if self.vertical() {
            let s = Arc::make_mut(&mut style);
            std::mem::swap(&mut s.width, &mut s.height);
            std::mem::swap(&mut s.min_width, &mut s.min_height);
            std::mem::swap(&mut s.max_width, &mut s.max_height);
            std::mem::swap(&mut s.overflow_x, &mut s.overflow_y);
            (s.margin_left, s.margin_right, s.margin_top, s.margin_bottom) = (
                physical.margin_top,
                physical.margin_bottom,
                physical.margin_left,
                physical.margin_right,
            );
            if self.reversed() {
                std::mem::swap(&mut s.margin_top, &mut s.margin_bottom);
            }
            if let Some(ratio) = &mut s.aspect_ratio {
                ratio.ratio = ratio.ratio.recip();
            }
        }
        style
    }

    // Children already use physical coordinates relative to their content box.
    pub fn measure(self, fragment: &mut BoxFragment) {
        if self.vertical() {
            fragment.content = transpose(fragment.content);
            fragment.margin = self.edges(fragment.margin);
            fragment.border = self.edges(fragment.border);
            fragment.padding = self.edges(fragment.padding);
            if self.reversed() {
                fragment.content.y = fragment.margin.top + fragment.border.top + fragment.padding.top;
            }
        }
    }

    pub fn place(self, fragment: &mut BoxFragment, width: f32) {
        if self.reversed() {
            fragment.content.y = width - fragment.content.bottom();
            for edges in [&mut fragment.margin, &mut fragment.border, &mut fragment.padding] {
                std::mem::swap(&mut edges.top, &mut edges.bottom);
            }
        }
        fragment.content = transpose(fragment.content);
        fragment.margin = transpose_edges(fragment.margin);
        fragment.border = transpose_edges(fragment.border);
        fragment.padding = transpose_edges(fragment.padding);
    }
}

/// Puts the contents of a block, which [`Layout::vertical_contents`] places by their distance from
/// the block start, where they stand in it.
pub(super) fn stand(children: &mut [Fragment], mode: WritingMode, width: f32) {
    if !block_reversed(mode) {
        return;
    }
    for child in children {
        match child {
            Fragment::Line(line) => line.rect.x = width - line.rect.right(),
            Fragment::Box(b) => {
                let end = b.border_box().right();
                b.content.x += width - end - b.border_box().x;
            }
            Fragment::Text(_) => {}
        }
    }
}

/// Turns a piece of the flow of a vertical container into coordinates with its inline axis on x
/// and its block axis on y, and with it all blocks inside that flow the same way. `room` is the
/// content width of the block around it.
pub(super) fn to_logical(item: &mut Fragment, mode: WritingMode, room: f32) {
    let start = |r: Rect| if block_reversed(mode) { room - r.right() } else { r.x };
    match item {
        Fragment::Line(l) => {
            l.rect.x = start(l.rect);
            l.rect = transpose(l.rect);
        }
        Fragment::Box(b) => {
            if flows_with(b, mode) {
                for child in Arc::make_mut(&mut b.children) {
                    to_logical(child, mode, b.content.width);
                }
            }
            let y = start(b.border_box());
            let axes = GridAxes(mode);
            b.content = transpose(b.content);
            b.margin = axes.edges(b.margin);
            b.border = axes.edges(b.border);
            b.padding = axes.edges(b.padding);
            b.content.y = y + b.border.top + b.padding.top;
        }
        Fragment::Text(_) => {}
    }
}

/// The way back from [`to_logical`]. Without a `room` the piece is still placed by its distance
/// from the block start, as [`Layout::vertical_contents`] leaves it.
pub(super) fn to_physical(item: &mut Fragment, mode: WritingMode, room: Option<f32>) {
    let start = |r: Rect| match room {
        Some(room) if block_reversed(mode) => room - r.right(),
        _ => r.x,
    };
    match item {
        Fragment::Line(l) => {
            l.rect = transpose(l.rect);
            l.rect.x = start(l.rect);
        }
        Fragment::Box(b) => {
            let bounds = transpose(b.border_box());
            for edges in [&mut b.margin, &mut b.border, &mut b.padding] {
                if block_reversed(mode) {
                    std::mem::swap(&mut edges.top, &mut edges.bottom);
                }
                *edges = transpose_edges(*edges);
            }
            b.content = transpose(b.content);
            b.content.x = start(bounds) + b.border.left + b.padding.left;
            if flows_with(b, mode) {
                for child in Arc::make_mut(&mut b.children) {
                    to_physical(child, mode, Some(b.content.width));
                }
            }
        }
        Fragment::Text(_) => {}
    }
}

/// Whether the contents of a box are blocks, items and lines along the axes of `mode`.
fn flows_with(b: &BoxFragment, mode: WritingMode) -> bool {
    use FragmentKind as K;
    matches!(b.kind, K::Block | K::AnonymousBlock | K::InlineBlock) && b.style.writing_mode == mode
}

fn transpose(rect: Rect) -> Rect {
    Rect::new(rect.y, rect.x, rect.height, rect.width)
}

fn transpose_edges(e: Edges) -> Edges {
    Edges {
        top: e.left,
        right: e.bottom,
        bottom: e.right,
        left: e.top,
    }
}

pub(super) fn transpose_box(b: &mut BoxFragment) {
    b.content = transpose(b.content);
    b.margin = transpose_edges(b.margin);
    b.border = transpose_edges(b.border);
    b.padding = transpose_edges(b.padding);
}

pub(crate) fn column_baseline(line: &LineFragment, alphabetic: bool) -> f32 {
    if alphabetic {
        for child in &line.children {
            if let Fragment::Box(run) = child
                && run.node.is_none()
                && let [TransformFunction::Matrix(matrix)] = run.style.transform.as_slice()
                && let [Fragment::Text(text)] = run.children.as_slice()
            {
                return line.rect.x + matrix[0][3] as f32 + matrix[0][1] as f32 * text.baseline;
            }
        }
    }
    line.rect.x + line.rect.width / 2.
}

/// The baseline of the first or last column among a vertical block's children.
pub(super) fn edge_column_baseline(children: &[Fragment], last: bool, alphabetic: bool) -> Option<f32> {
    let mut lines = children.iter().filter_map(|child| match child {
        Fragment::Line(line) if !crate::inline::is_placeholder_line(line) => Some(line),
        _ => None,
    });
    let line = if last { lines.next_back() } else { lines.next() }?;
    Some(column_baseline(line, alphabetic))
}

impl Layout<'_> {
    fn vertical_inline_keyword(&mut self, id: BoxId, keyword: IntrinsicWidth, room: f32) -> f32 {
        let (min, max) = self.vertical_inline_sizes(id);
        match keyword {
            IntrinsicWidth::MinContent => min,
            IntrinsicWidth::MaxContent => max,
            IntrinsicWidth::FitContent => clamp(room, min, max),
        }
    }

    fn vertical_inline_limits(
        &mut self,
        id: BoxId,
        basis: Option<f32>,
        edges: f32,
        room: f32,
    ) -> (Option<f32>, f32, f32) {
        let style = &self.tree.get(id).style;
        let (specified, mut min, mut max) = block_heights(style, basis, edges);
        if let ComputedLengthOrAuto::Intrinsic(keyword) = style.min_height {
            min = self.vertical_inline_keyword(id, keyword, room);
        }
        if let ComputedLengthOrNone::Intrinsic(keyword) = style.max_height {
            max = self.vertical_inline_keyword(id, keyword, room);
        }
        (specified, min, max)
    }

    // The line breaker uses x for inline advances. Measure its atomic children
    // in the same axis, independently of the physical width cache.
    pub(super) fn vertical_intrinsic_inline(&mut self, id: BoxId) -> (f32, f32) {
        let b = self.tree.get(id);
        let s = &b.style;
        let edges = padding(s, 0.).vertical() + border(s).vertical();
        let margin = margins_auto_zero(s, 0.).vertical();
        let (specified, min, max) = self.vertical_inline_limits(id, None, edges, f32::INFINITY);
        let (low, high) = if let Some(h) = specified {
            (h, h)
        } else if let BoxKind::Replaced(content) = &b.kind {
            let (_, h) = replaced_size(
                s,
                content,
                ContainingBlock {
                    width: 0.,
                    height: None,
                },
                padding(s, 0.),
                border(s),
            );
            (h, h)
        } else if let ComputedLengthOrAuto::Intrinsic(keyword) = s.height {
            let size = self.vertical_inline_keyword(id, keyword, f32::INFINITY);
            (size, size)
        } else {
            self.vertical_inline_sizes(id)
        };
        (
            clamp(low, min, max) + edges + margin,
            clamp(high, min, max) + edges + margin,
        )
    }

    pub(super) fn vertical_inline_sizes(&mut self, id: BoxId) -> (f32, f32) {
        let inherited = self.subgrid.as_ref().is_some_and(|(target, _)| *target == id);
        if !inherited && let Some(&size) = self.vertical_intrinsic.get(&id) {
            return size;
        }
        let b = self.tree.get(id);
        if b.style.contain.size || b.style.contain.inline_size {
            let height = b.style.contain_intrinsic_height.unwrap_or_else(|| {
                if vertical_grid(b) {
                    grid::empty_grid_extent(b, false)
                } else {
                    0.
                }
            });
            return (height, height);
        }
        let tracks = vertical_grid(b).then(|| self.intrinsic_track_widths(id)).flatten();
        let columns = multicol::is_multicol(&b.style);
        // What spans all the columns of a multi-column container.
        let mut spanned = (0_f32, 0_f32);
        let mut size = if let Some(sizes) = tracks {
            sizes
        } else if b.children.iter().all(|&c| self.tree.get(c).block_level) {
            let mut widest = (0_f32, 0_f32);
            for &child in &b.children {
                let style = &self.tree.get(child).style;
                if style.position.is_absolute() {
                    continue;
                }
                let spans = columns && style.column_span == lhtml_css::properties::ColumnSpan::All;
                let (min, max) = self.vertical_intrinsic_inline(child);
                let size = if spans { &mut spanned } else { &mut widest };
                *size = (size.0.max(min), size.1.max(max));
            }
            widest
        } else {
            let saved = std::mem::replace(&mut self.vertical_line, true);
            let size = self.inline_intrinsic_widths(id);
            self.vertical_line = saved;
            size
        };
        if columns {
            let (min, max) = multicol::intrinsic_widths(&b.style, size);
            size = (min.max(spanned.0), max.max(spanned.1));
        }
        if !inherited {
            self.vertical_intrinsic.insert(id, size);
        }
        size
    }

    pub(crate) fn vertical_box(&mut self, id: BoxId, cb: ContainingBlock, sizing: InlineSize) -> BoxFragment {
        let tree = self.tree;
        let b = tree.get(id);
        let style = &b.style;
        let grid = vertical_grid(b);
        let use_ratio = grid || matches!(sizing, InlineSize::Item { .. });
        let inline_basis = cb.height.unwrap_or(self.viewport_height);
        let (percent_basis, block_basis, forced_width, forced_height) = match sizing {
            InlineSize::Item {
                margin_basis,
                block_basis,
                width,
                height,
            } => (margin_basis, block_basis, width, height),
            InlineSize::Shrink(margin_basis) => (margin_basis, Some(cb.width), None, None),
            _ => (inline_basis, Some(cb.width), None, None),
        };
        let (mut padding, border) = match sizing {
            InlineSize::Positioned { edges, .. } => edges,
            _ => (padding(style, percent_basis), border(style)),
        };
        let mut margin = margins_auto_zero(style, percent_basis);
        let inline_edges = padding.vertical() + border.vertical();
        let block_edges = padding.horizontal() + border.horizontal();
        let to_content = |size| content_size(size, style, block_edges);
        let specified_width = forced_width.or_else(|| resolve_size(style.width, block_basis).map(to_content));
        let available = match sizing {
            InlineSize::Positioned { available, .. } => available,
            _ => inline_basis - inline_edges - margin.vertical(),
        };
        let (specified, mut min, mut max) = self.vertical_inline_limits(id, cb.height, inline_edges, available);
        let subgridded = self.subgridded_sizes(id);
        if subgridded.1 {
            (min, max) = (0., f32::INFINITY);
        }
        let height = clamp(
            forced_height
                .or(specified)
                .or_else(|| {
                    if use_ratio && style.height.is_auto() {
                        ratio_size(style, specified_width?, block_edges, inline_edges, false)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| {
                    if matches!(
                        sizing,
                        InlineSize::Fill(_)
                            | InlineSize::Positioned {
                                stretch_inline: true,
                                ..
                            }
                    ) && style.height.is_auto()
                    {
                        available.max(0.)
                    } else {
                        match style.height {
                            ComputedLengthOrAuto::Intrinsic(keyword) => {
                                self.vertical_inline_keyword(id, keyword, available)
                            }
                            _ => self.vertical_inline_keyword(id, IntrinsicWidth::FitContent, available),
                        }
                    }
                }),
            min,
            max,
        );
        if let InlineSize::Fill(direction) | InlineSize::Legend(direction) = sizing {
            let free = (available - height).max(0.);
            let top_auto = style.margin_top.is_auto();
            let bottom_auto = style.margin_bottom.is_auto();
            let fraction = match (top_auto, bottom_auto) {
                (true, true) => 0.5,
                (true, false) => 1.,
                (false, true) => 0.,
                (false, false) => match (&sizing, style.text_align) {
                    (InlineSize::Legend(_), TextAlign::Left) => 0.,
                    (InlineSize::Legend(_), TextAlign::Center) => 0.5,
                    (InlineSize::Legend(_), TextAlign::Right) => 1.,
                    _ => f32::from(direction == Direction::Rtl),
                },
            };
            margin.top += free * fraction;
            margin.bottom += free * (1. - fraction);
        }

        let specified_width = specified_width
            .or_else(|| {
                if let InlineSize::Positioned { stretch_block, .. } = sizing
                    && style.width.is_auto()
                {
                    stretch_block
                } else {
                    None
                }
            })
            .or_else(|| {
                (use_ratio && style.width.is_auto())
                    .then(|| ratio_size(style, height, inline_edges, block_edges, true))
                    .flatten()
            })
            .or_else(|| {
                style.contain.size.then(|| {
                    style
                        .contain_intrinsic_width
                        .unwrap_or_else(|| if grid { grid::empty_grid_extent(b, true) } else { 0. })
                })
            });
        let (min, max) = if subgridded.0 {
            (0., f32::INFINITY)
        } else {
            (
                resolve_size(style.min_width, block_basis).map_or(0., to_content),
                to_content(resolve_max(style.max_width, block_basis)),
            )
        };
        let reversed = block_reversed(style.writing_mode);
        let start_border = if reversed { border.right } else { border.left };

        let legend = tree.legends.get(&id).copied();
        let rendered_legend = legend.filter(|_| self.budget.take(1, 0)).map(|legend| {
            self.vertical_box(
                legend,
                ContainingBlock {
                    width: specified_width.unwrap_or(cb.width),
                    height: Some(height),
                },
                InlineSize::Legend(style.direction),
            )
        });
        // Space between the drawn border and the start of the fieldset contents.
        let (legend_start, reserve) = rendered_legend.as_ref().map_or((0., 0.), |l| {
            let bounds = l.border_box();
            let (before, after) = if reversed {
                (l.margin.right, l.margin.left)
            } else {
                (l.margin.left, l.margin.right)
            };
            let start = before + ((start_border - bounds.width) / 2.).max(0.);
            let drawn_start = (start + (bounds.width - start_border) / 2.).max(0.);
            let reserve = (start + bounds.width + after - drawn_start - start_border).max(0.);
            (start - drawn_start, reserve)
        });

        let content_width = specified_width.map(|w| (clamp(w, min, max) - reserve).max(0.));
        let content_cb = ContainingBlock {
            width: height,
            height: content_width,
        };
        let axes = GridAxes(style.writing_mode);
        let spanning = self.spanning;
        // Floats, items and positioned boxes keep their spanners too.
        let in_flow = matches!(sizing, InlineSize::Fill(_) | InlineSize::Legend(_));
        if !in_flow || independent(style) || columns::holds_spanners(style) {
            self.spanning = None;
        }
        let (mut children, natural) = if grid {
            let flow = self.grid_in_axes(id, b, content_cb, axes, (padding, border));
            (flow.children, flow.content_height)
        } else {
            let lay = |layout: &mut Self| {
                if multicol::is_multicol(style) {
                    layout.vertical_multicol(id, content_cb, legend, max.max(min) - reserve)
                } else {
                    layout.vertical_contents(id, content_cb, legend)
                }
            };
            if auto_clamp(style) {
                let limit = clamp(specified_width.unwrap_or(f32::INFINITY), min, max) - reserve;
                self.auto_clamped(id, limit, lay, |(items, _), points| {
                    points.visit_columns(items, style, &mut Vec::new(), None, content_width.unwrap_or(0.));
                })
            } else {
                lay(self)
            }
        };
        self.spanning = spanning;
        let width = content_width.unwrap_or_else(|| (clamp(natural + reserve, min, max) - reserve).max(0.));
        if grid {
            for child in &mut children {
                if let Fragment::Box(fragment) = child {
                    axes.place(fragment, width);
                }
            }
        } else {
            stand(&mut children, style.writing_mode, width);
        }
        if reversed {
            padding.right += reserve;
        } else {
            padding.left += reserve;
        }
        let mut fragment = BoxFragment {
            kind: if !b.block_level || matches!(sizing, InlineSize::Item { .. }) {
                FragmentKind::InlineBlock
            } else if b.node.is_some() {
                FragmentKind::Block
            } else {
                FragmentKind::AnonymousBlock
            },
            node: b.node,
            style: style.clone(),
            content: Rect::new(
                margin.left + border.left + padding.left,
                margin.top + border.top + padding.top,
                width,
                height,
            ),
            padding,
            border,
            margin,
            children: children.into(),
            image: None,
            scrollable_overflow: None,
            scroll_offset: (0., 0.),
            scroll_origin: (0., 0.),
            scroll_thumb: None,
            border_gap: None,
            flex_baselines: [None; 2],
        };
        if let Some(mut l) = rendered_legend {
            let outer = fragment.border_box();
            let bounds = l.border_box();
            let x = if reversed {
                outer.width - legend_start - bounds.width
            } else {
                legend_start
            };
            l.content.x += outer.x + x - fragment.content.x - bounds.x;
            let gap_x = if reversed { outer.width - start_border } else { 0. };
            fragment.border_gap = Some(Box::new(crate::BorderGap {
                // The paint path already clips out a rectangular hole on any side.
                // The top edge keeps its own width when the legend is on a side.
                offset: 0.,
                width: border.top,
                hole: Rect::new(gap_x, bounds.y + border.top + padding.top, start_border, bounds.height),
            }));
            Arc::make_mut(&mut fragment.children).insert(0, Fragment::Box(l));
        }
        wrap_fieldset_content(&mut fragment);
        fragment
    }

    /// The columns of a block container, or its blocks side by side, by their distance from the
    /// block start, and the extent of them all. `cb.width` is the inline size and `cb.height` the
    /// block size.
    pub(super) fn vertical_contents(
        &mut self,
        id: BoxId,
        cb: ContainingBlock,
        legend: Option<BoxId>,
    ) -> (Vec<Fragment>, f32) {
        let b = self.tree.get(id);
        // Lines count toward the clamp of this box or of an ancestor in the same flow.
        let mut inherited = self.block_clamp.filter(|c| c.target == id);
        if b.children.iter().all(|&c| self.tree.get(c).block_level) {
            let mut clamp = self
                .clamp_limit(id, &b.style)
                .map(|remaining| BlockClamp {
                    target: id,
                    remaining,
                    skipped: false,
                    boxes: self.auto_clamps.contains_key(&id),
                    owner: id,
                    follows: false,
                })
                .or(inherited);
            let last = clamp.and_then(|_| b.children.iter().rposition(|&c| has_clamp_content(self.tree, c)));
            let mut children = Vec::new();
            let mut advance = 0.;
            let mut floats = ColumnFloats::default();
            let reversed = block_reversed(b.style.writing_mode);
            for (index, &child) in b.children.iter().enumerate() {
                if Some(child) == legend {
                    continue;
                }
                if clamp.is_some_and(|c| c.remaining == 0) && !self.tree.get(child).style.position.is_absolute() {
                    self.positioned_in_skipped_block(child, &mut children);
                    continue;
                }
                if !self.budget.take(1, 0) {
                    break;
                }
                let next = self.tree.get(child);
                if next.style.position.is_absolute() {
                    children.push(Fragment::Box(self.placeholder(child, advance, 0.)));
                    continue;
                }
                let spanning = self
                    .spanning
                    .filter(|_| next.style.column_span == lhtml_css::properties::ColumnSpan::All && !next.is_float());
                let around = spanning.unwrap_or(cb);
                let physical_cb = ContainingBlock {
                    width: around.height.unwrap_or(0.),
                    height: Some(around.width),
                };
                let saved = self.block_clamp.take();
                self.block_clamp = clamp
                    .filter(|_| shares_columns(self.tree, &b.style, next))
                    .map(|state| BlockClamp {
                        target: child,
                        follows: state.follows || last > Some(index),
                        ..state
                    });
                let mut f = if !next.is_float() && flow_box(self.tree, next) {
                    let sizing = if next.style.display == Display::Table {
                        InlineSize::Legend(b.style.direction)
                    } else {
                        InlineSize::Fill(b.style.direction)
                    };
                    self.vertical_box(child, physical_cb, sizing)
                } else if next.is_float() || next.style.writing_mode == WritingMode::HorizontalTb {
                    // Floats shrink to fit. Their percentage edges, like
                    // those of orthogonal blocks, use the parent's inline size.
                    let width = (!next.is_float()
                        && next.uses_grid_layout()
                        && next.style.width.is_auto()
                        && next.style.grid_columns.auto_repeat.is_some())
                    .then(|| {
                        // An auto-repeat needs the block's stretch width to
                        // count its tracks. The atomic path applies min/max.
                        let (padding, border) = self.table_edges(child, cb.width);
                        let margin = margins_auto_zero(&next.style, cb.width);
                        (physical_cb.width - padding.horizontal() - border.horizontal() - margin.horizontal()).max(0.)
                    });
                    let mut fragment = self.sized_atomic_with_margin_basis(
                        child,
                        physical_cb,
                        width,
                        None,
                        HeightBasis::Normal,
                        cb.width,
                    );
                    if fragment.kind == FragmentKind::InlineBlock {
                        fragment.kind = if next.node.is_some() {
                            FragmentKind::Block
                        } else {
                            FragmentKind::AnonymousBlock
                        };
                    }
                    fragment
                } else {
                    let mut fragment = self
                        .block_level(child, physical_cb, true, physical_cb.width, b.style.direction)
                        .0;
                    // Only along the lines does the end margin take up what the box leaves over.
                    let own = margins_auto_zero(&next.style, cb.width);
                    (fragment.margin.left, fragment.margin.right) = (own.left, own.right);
                    fragment
                };
                let nested = std::mem::replace(&mut self.block_clamp, saved);
                let start = if reversed { f.margin.right } else { f.margin.left };
                let bounds = f.border_box();
                let offset = if next.is_float() {
                    floats.place(&mut f, b.style.writing_mode, cb.width, advance)
                } else {
                    let clear = if spanning.is_some() {
                        Clear::Both
                    } else {
                        next.style.clear
                    };
                    let offset = advance.max(floats.clearance(clear));
                    advance = offset + f.margin.horizontal() + bounds.width;
                    offset
                };
                f.content.x += offset + start - bounds.x;
                let f = Fragment::Box(f);
                if let Some(state) = &mut clamp {
                    let before = state.remaining;
                    if let Some(nested) = nested {
                        state.remaining = nested.remaining;
                    }
                    // For `line-clamp: auto` a box without a clamp point inside is one.
                    if state.boxes && state.remaining == before && !next.is_float() && !ignored_column(&f) {
                        state.remaining -= 1;
                    }
                }
                children.push(f);
            }
            if inherited.is_some() {
                self.block_clamp = clamp;
            }
            (children, advance.max(floats.clearance(Clear::Both)))
        } else {
            let saved_floats = std::mem::take(&mut self.floats);
            let saved_axis = std::mem::replace(&mut self.vertical_line, true);
            let mut lines = self.inline_content(id, cb);
            self.vertical_line = saved_axis;
            self.floats = saved_floats;
            if let Some(state) = &mut inherited {
                self.clamp_columns(&mut lines, state, cb.width, &b.style);
                self.block_clamp = inherited;
            }
            // Inline advances are still on x here. Clip against the physical
            // height before turning each line into a column.
            if let Some(marker) = b.style.text_overflow.marker()
                && b.style.overflow_y.clips()
            {
                self.ellipsize(&mut lines, cb.width, &b.style, self.tree.first_lines.get(&id), marker);
            }
            let width = lines.iter().map(|line| line.rect.bottom()).fold(0., f32::max);
            let reversed = block_reversed(b.style.writing_mode);
            let sideways_left = b.style.writing_mode == WritingMode::SidewaysLr;
            let lines = lines
                .into_iter()
                .map(|line| {
                    let mut column = self.vertical_column(line, reversed, sideways_left);
                    if sideways_left {
                        column.rect.y = cb.width - column.rect.bottom();
                    }
                    Fragment::Line(column)
                })
                .collect();
            (lines, width)
        }
    }

    /// Ends the lines of a block at the clamp of an ancestor, before they turn into columns.
    fn clamp_columns(
        &mut self,
        lines: &mut Vec<LineFragment>,
        state: &mut BlockClamp,
        width: f32,
        block: &Arc<ComputedValues>,
    ) {
        let visible = |l: &LineFragment| !crate::inline::is_placeholder_line(l);
        let count = lines.iter().filter(|l| visible(l)).count();
        let kept = count.min(state.remaining as usize);
        state.remaining -= kept as i32;
        if state.remaining > 0 || count == kept && !state.follows {
            return;
        }
        let mut seen = 0;
        lines.retain(|l| {
            !visible(l) || {
                seen += 1;
                seen <= kept
            }
        });
        if let Some(last) = lines.iter_mut().rfind(|l| visible(l)) {
            let mut style = block.clone();
            Arc::make_mut(&mut style).block_ellipsis = self.tree.get(state.owner).style.block_ellipsis.clone();
            self.clamp_marker(last, width, &style, block.direction);
        }
    }

    fn vertical_column(&mut self, mut line: LineFragment, reversed: bool, sideways_left: bool) -> LineFragment {
        line.rect = transpose(line.rect);
        line.baseline = line.rect.height;
        let logical = std::mem::take(&mut line.children);
        line.children.reserve(logical.len());
        for child in logical {
            let child = match child {
                Fragment::Box(mut b) => {
                    transpose_box(&mut b);
                    if sideways_left {
                        b.content.y = line.rect.height - b.content.bottom();
                    }
                    if reversed {
                        let bounds = b.border_box();
                        b.content.x += line.rect.width - bounds.right() - bounds.x;
                    }
                    Fragment::Box(b)
                }
                Fragment::Text(mut t) if t.upright_vertical() => {
                    if reversed {
                        let dx = line.rect.width - t.rect.bottom() - t.rect.y;
                        t.rect.y += dx;
                        t.baseline += dx;
                    }
                    Fragment::Text(t)
                }
                Fragment::Text(mut t) if self.budget.take(1, 0) => {
                    // Vertical decoration geometry is already in physical axes in
                    // paint. Keep it on the column and rotate only the glyphs.
                    if !t.style.text_decorations.is_empty() && self.budget.take(1, t.glyphs.len()) {
                        let mut decoration = t.clone();
                        decoration.node = None;
                        decoration.emphasis = None;
                        if reversed {
                            decoration.rect.y = line.rect.width - t.rect.bottom();
                        }
                        let style = Arc::make_mut(&mut decoration.style);
                        style.text_fill_color = lhtml_css::Color::Rgba(lhtml_css::Rgba::TRANSPARENT);
                        style.text_shadow = Default::default();
                        line.children.push(Fragment::Text(decoration));
                        Arc::make_mut(&mut t.style).text_decorations = Default::default();
                    }
                    Fragment::Box(sideways_run(t, line.rect, reversed, sideways_left))
                }
                other => other,
            };
            line.children.push(child);
        }
        line
    }
}

// The glyph shaper gives sideways runs horizontal glyphs. Rotate the run in
// its column with the same affine paint path as other transformed fragments.
fn sideways_run(mut t: TextFragment, column: Rect, reversed: bool, sideways_left: bool) -> BoxFragment {
    let mut style = crate::box_tree::anonymous_style(&t.style);
    let rect = t.rect;
    let x = if sideways_left {
        rect.y
    } else if reversed {
        column.width - rect.y
    } else {
        rect.bottom()
    };
    let rotation = if sideways_left { -1. } else { 1. };
    let y = if sideways_left {
        column.height - rect.right()
    } else {
        rect.x
    };
    // Keep the run's untransformed origin at the column edge, alongside
    // its decorations. The rotation carries the glyphs into the column.
    style.transform = vec![TransformFunction::Matrix([
        [0., -rotation, 0., f64::from(x)],
        [rotation, 0., 0., if sideways_left { f64::from(rect.width) } else { 0. }],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ])];
    style.transform_origin = TransformOrigin {
        x: ComputedLength::ZERO,
        y: ComputedLength::ZERO,
        z: 0.,
    };
    t.rect.x = 0.;
    t.rect.y = 0.;
    t.baseline -= rect.y;
    BoxFragment {
        kind: FragmentKind::AnonymousBlock,
        node: None,
        style: Arc::new(style),
        content: Rect::new(0., y, rect.width, rect.height),
        padding: Edges::default(),
        border: Edges::default(),
        margin: Edges::default(),
        children: vec![Fragment::Text(t)].into(),
        image: None,
        scrollable_overflow: None,
        scroll_offset: (0., 0.),
        scroll_origin: (0., 0.),
        scroll_thumb: None,
        border_gap: None,
        flex_baselines: [None; 2],
    }
}
