//! Vertical block flow inside atomic inlines and fieldsets.

use lhtml_css::properties::TextAlign;
use lhtml_css::transform::{TransformFunction, TransformOrigin};

use super::*;
use crate::box_tree::LayoutBox;
use crate::fragment::{LineFragment, TextFragment};

pub(crate) enum InlineSize {
    Shrink,
    Fill(Direction),
    Legend(Direction),
    Positioned {
        available: f32,
        stretch_inline: bool,
        stretch_block: Option<f32>,
        edges: (Edges, Edges),
    },
}

pub(crate) fn flow_box(tree: &BoxTree, b: &LayoutBox) -> bool {
    matches!(b.style.writing_mode, WritingMode::VerticalLr | WritingMode::VerticalRl)
        && matches!(b.kind, BoxKind::Block | BoxKind::InlineBlock | BoxKind::AnonymousBlock)
        && (matches!(
            b.style.display,
            Display::Block | Display::InlineBlock | Display::FlowRoot | Display::ListItem
        ) || (b.style.display == Display::Table && b.children.iter().all(|&id| !tree.get(id).block_level)))
        // Existing form values use the control's own node and an explicitly
        // horizontal text style. Their widget lays out horizontal rows.
        && !b.children.iter().any(|&id| {
            let child = tree.get(id);
            matches!(child.kind, BoxKind::Text(_))
                && b.node.is_some()
                && b.node == child.node
                && child.style.writing_mode == WritingMode::HorizontalTb
        })
}

fn block_reversed(mode: WritingMode) -> bool {
    mode == WritingMode::VerticalRl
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

impl Layout<'_> {
    // The line breaker uses x for inline advances. Measure its atomic children
    // in the same axis, independently of the physical width cache.
    pub(super) fn vertical_intrinsic_inline(&mut self, id: BoxId) -> (f32, f32) {
        let b = self.tree.get(id);
        let s = &b.style;
        let edges = padding(s, 0.).vertical() + border(s).vertical();
        let margin = margins_auto_zero(s, 0.).vertical();
        let (specified, min, max) = block_heights(s, None, edges);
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
        } else {
            self.vertical_inline_sizes(id)
        };
        (
            clamp(low, min, max) + edges + margin,
            clamp(high, min, max) + edges + margin,
        )
    }

    fn vertical_inline_sizes(&mut self, id: BoxId) -> (f32, f32) {
        if let Some(&size) = self.vertical_intrinsic.get(&id) {
            return size;
        }
        let b = self.tree.get(id);
        if b.style.contain.size || b.style.contain.inline_size {
            return (0., 0.);
        }
        let size = if b.children.iter().all(|&c| self.tree.get(c).block_level) {
            b.children
                .iter()
                .filter(|&&c| !self.tree.get(c).style.position.is_absolute())
                .map(|&c| self.vertical_intrinsic_inline(c))
                .fold((0_f32, 0_f32), |(a, b), (c, d)| (a.max(c), b.max(d)))
        } else {
            let saved = std::mem::replace(&mut self.vertical_line, true);
            let size = self.inline_intrinsic_widths(id);
            self.vertical_line = saved;
            size
        };
        self.vertical_intrinsic.insert(id, size);
        size
    }

    pub(crate) fn vertical_box(&mut self, id: BoxId, cb: ContainingBlock, sizing: InlineSize) -> BoxFragment {
        let tree = self.tree;
        let b = tree.get(id);
        let style = &b.style;
        let inline_basis = cb.height.unwrap_or(self.viewport_height);
        let (mut padding, border) = match sizing {
            InlineSize::Positioned { edges, .. } => edges,
            _ => (padding(style, inline_basis), border(style)),
        };
        let mut margin = margins_auto_zero(style, inline_basis);
        let inline_edges = padding.vertical() + border.vertical();
        let (specified, min, max) = block_heights(style, cb.height, inline_edges);
        let available = match sizing {
            InlineSize::Positioned { available, .. } => available,
            _ => inline_basis - inline_edges - margin.vertical(),
        };
        let height = clamp(
            specified.unwrap_or_else(|| {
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
                    let (low, high) = self.vertical_inline_sizes(id);
                    match style.height {
                        ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::MinContent) => low,
                        ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::MaxContent) => high,
                        _ => clamp(available, low, high),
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

        let block_edges = padding.horizontal() + border.horizontal();
        let to_content = |size| content_size(size, style, block_edges);
        let specified_width = resolve_size(style.width, Some(cb.width)).map(to_content).or_else(|| {
            if let InlineSize::Positioned { stretch_block, .. } = sizing
                && style.width.is_auto()
            {
                stretch_block
            } else {
                None
            }
        });
        let min = resolve_size(style.min_width, Some(cb.width)).map_or(0., to_content);
        let max = to_content(resolve_max(style.max_width, Some(cb.width)));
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
        let (mut children, natural) = self.vertical_contents(
            id,
            ContainingBlock {
                width: height,
                height: content_width,
            },
            legend,
        );
        let width = content_width.unwrap_or_else(|| (clamp(natural + reserve, min, max) - reserve).max(0.));
        if reversed {
            for child in &mut children {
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
        if reversed {
            padding.right += reserve;
        } else {
            padding.left += reserve;
        }
        let mut fragment = BoxFragment {
            kind: if !b.block_level {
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

    fn vertical_contents(&mut self, id: BoxId, cb: ContainingBlock, legend: Option<BoxId>) -> (Vec<Fragment>, f32) {
        let b = self.tree.get(id);
        if b.children.iter().all(|&c| self.tree.get(c).block_level) {
            let mut children = Vec::new();
            let mut advance = 0.;
            let reversed = block_reversed(b.style.writing_mode);
            for &child in &b.children {
                if Some(child) == legend {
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
                let physical_cb = ContainingBlock {
                    width: cb.height.unwrap_or(0.),
                    height: Some(cb.width),
                };
                let mut f = if flow_box(self.tree, next) {
                    let sizing = if next.style.display == Display::Table {
                        InlineSize::Legend(b.style.direction)
                    } else {
                        InlineSize::Fill(b.style.direction)
                    };
                    self.vertical_box(child, physical_cb, sizing)
                } else {
                    self.block_level(child, physical_cb, true, physical_cb.width, b.style.direction)
                        .0
                };
                let start = if reversed { f.margin.right } else { f.margin.left };
                let bounds = f.border_box();
                f.content.x += advance + start - bounds.x;
                advance += f.margin.horizontal() + bounds.width;
                children.push(Fragment::Box(f));
            }
            (children, advance.max(0.))
        } else {
            let saved_floats = std::mem::take(&mut self.floats);
            let saved_axis = std::mem::replace(&mut self.vertical_line, true);
            let lines = self.inline_content(id, cb);
            self.vertical_line = saved_axis;
            self.floats = saved_floats;
            let width = lines.iter().map(|line| line.rect.bottom()).fold(0., f32::max);
            let reversed = block_reversed(b.style.writing_mode);
            let lines = lines
                .into_iter()
                .map(|line| Fragment::Line(self.vertical_column(line, reversed)))
                .collect();
            (lines, width)
        }
    }

    fn vertical_column(&mut self, mut line: LineFragment, reversed: bool) -> LineFragment {
        line.rect = transpose(line.rect);
        line.baseline = line.rect.height;
        let logical = std::mem::take(&mut line.children);
        line.children.reserve(logical.len());
        for child in logical {
            let child = match child {
                Fragment::Box(mut b) => {
                    transpose_box(&mut b);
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
                        let style = Arc::make_mut(&mut decoration.style);
                        style.text_fill_color = lhtml_css::Color::Rgba(lhtml_css::Rgba::TRANSPARENT);
                        style.text_shadow = Default::default();
                        line.children.push(Fragment::Text(decoration));
                        Arc::make_mut(&mut t.style).text_decorations = Default::default();
                    }
                    Fragment::Box(sideways_run(t, line.rect.width, reversed))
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
fn sideways_run(mut t: TextFragment, column_width: f32, reversed: bool) -> BoxFragment {
    let mut style = crate::box_tree::anonymous_style(&t.style);
    let rect = t.rect;
    let x = if reversed { column_width - rect.y } else { rect.bottom() };
    // Keep the run's untransformed origin at the column edge, alongside
    // its decorations. The rotation carries the glyphs into the column.
    style.transform = vec![TransformFunction::Matrix([
        [0., -1., 0., f64::from(x)],
        [1., 0., 0., 0.],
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
        content: Rect::new(0., rect.x, rect.width, rect.height),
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
