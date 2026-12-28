//! Multi-column containers (css-multicol-1): how many columns there are and how wide they are.
//! The contents are laid out once in a single column of that width, which [`super::columns`] then
//! cuts into columns, balanced or (`column-fill: auto` with a definite height) filled in turn.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use lhtml_css::ComputedValues;
use lhtml_css::properties::{
    BorderStyle, ClampContinue, ColumnFill, ColumnWrap, Direction, Display, Float, WritingMode,
};
use lhtml_css::values::ComputedLengthOrAuto;

use super::columns::{Cutter, Heights, Place, Tracks, Walk};
use super::vertical::{GridAxes, stand, to_logical, to_physical};
use super::{Budget, ContainingBlock, Flow, Layout};
use crate::{BoxFragment, BoxId, Rect, Size};

use crate::fragment::{Fragment, FragmentKind, LineFragment};
use crate::inline::is_placeholder_line;

/// Whether a style makes a block container a multi-column container. Its columns stand
/// along its inline axis, which is the vertical one in a vertical writing mode.
pub(crate) fn is_multicol(style: &ComputedValues) -> bool {
    matches!(
        style.display,
        Display::Block
            | Display::FlowRoot
            | Display::InlineBlock
            | Display::ListItem
            | Display::TableCell
            | Display::TableCaption
    ) && (style.column_count.is_some()
        || !matches!(style.column_width, ComputedLengthOrAuto::Auto)
        || !matches!(style.column_height, ComputedLengthOrAuto::Auto))
}

/// A multi-column container on the path of horizontal text. The vertical ones are laid out by
/// [`Layout::vertical_box`]; a form control may have a vertical style and still take this path.
pub(super) fn has_horizontal_columns(style: &ComputedValues) -> bool {
    style.writing_mode == WritingMode::HorizontalTb && is_multicol(style)
}

/// The gap between columns or rows. `normal` is 1em here (css-multicol-1 §4.1), not the zero
/// that it is in grid and flex containers.
fn used_gap(gap: ComputedLengthOrAuto, available: Option<f32>, font_size: f32) -> f32 {
    let gap = if gap.is_auto() {
        font_size
    } else {
        gap.resolve(available).unwrap_or_default()
    };
    if gap.is_finite() { gap.max(0.) } else { 0. }
}

/// css-multicol-1 §3.4: the used column count and the size of a column and of a gap along
/// the inline axis, for an available inline size.
pub(crate) fn used_columns(style: &ComputedValues, available: f32) -> (usize, f32, f32) {
    // A finite sum of lengths can exceed the limit for an individual CSS length.
    let available = if available.is_finite() {
        available
    } else {
        lhtml_css::clamp_length(available)
    };
    let gap = used_gap(style.column_gap, Some(available), style.font_size);
    let count = style.column_count.map(|c| c.max(1) as usize);
    let width = match style.column_width {
        ComputedLengthOrAuto::Length(l) => Some(l.resolve(Some(available)).max(0.)),
        _ => None,
    };
    let n = match (count, width) {
        (Some(n), None) => n,
        (count, Some(w)) => {
            let fit = if w + gap > 0. {
                ((available + gap) / (w + gap)).floor().max(1.) as usize
            } else {
                1
            };
            count.map_or(fit, |n| n.min(fit))
        }
        (None, None) => 1,
    };
    let n = n.clamp(1, 1000);
    let width = ((available - (n - 1) as f32 * gap) / n as f32).max(0.);
    (n, width, gap)
}

/// The min-content and max-content inline sizes of a multi-column container whose content has
/// `(min, max)` (css-sizing-3 §5.1, through the column count and width of css-multicol-1 §3.4).
/// At its widest it has all the columns `column-count` allows, each as wide as `column-width`
/// or as the content where that is wider. With a `column-width` the count falls to one as the
/// container narrows; without one it always has them all.
pub(super) fn intrinsic_widths(style: &ComputedValues, (min, max): (f32, f32)) -> (f32, f32) {
    let n = style.column_count.map_or(1, |c| c.clamp(1, 1000)) as f32;
    let gaps = (n - 1.) * used_gap(style.column_gap, None, style.font_size);
    match style.column_width {
        ComputedLengthOrAuto::Length(l) => {
            let width = l.resolve(None).max(0.);
            (min.min(width), max.max(width) * n + gaps)
        }
        _ => (min * n + gaps, max * n + gaps),
    }
}

fn shift(fragment: &mut Fragment, dx: f32, dy: f32) {
    let rect = match fragment {
        Fragment::Box(b) => &mut b.content,
        Fragment::Line(l) => &mut l.rect,
        Fragment::Text(t) => &mut t.rect,
    };
    rect.x += dx;
    rect.y += dy;
}

// CSS Align 3 §9.1: find the first and last baseline of each column (or
// spanner) in flow order, then take the outermost baselines across columns.
fn column_baselines(walk: &Walk, slices: &[(Place, Fragment)], spanners: &[Vec<(f64, Fragment)>]) -> [Option<f32>; 2] {
    let mut columns = HashMap::<Place, [Option<f32>; 2]>::new();
    let record = |edges: &mut [Option<f32>; 2], fragment: &Fragment, top: f64| {
        let baseline = |last| match fragment {
            Fragment::Line(line) if !is_placeholder_line(line) => Some(line.rect.y + line.baseline),
            Fragment::Box(b) if b.style.float == Float::None && !b.style.position.is_absolute() => {
                crate::inline::natural_flex_baseline(b, last)
            }
            _ => None,
        };
        if edges[0].is_none() {
            edges[0] = baseline(false).map(|y| y + top as f32);
        }
        if let Some(y) = baseline(true) {
            edges[1] = Some(y + top as f32);
        }
    };
    for &(place @ (row, column), ref fragment) in slices {
        let (line, _) = walk.rows[row].line(column);
        record(columns.entry(place).or_default(), fragment, walk.rows[row].top(line));
    }
    let spanner_edges = spanners.iter().map(|spanner| {
        let mut edges = [None; 2];
        for (top, fragment) in spanner {
            record(&mut edges, fragment, *top);
        }
        edges
    });
    columns
        .into_values()
        .chain(spanner_edges)
        .fold([None; 2], |edges, column| {
            [
                edges[0].into_iter().chain(column[0]).reduce(f32::min),
                edges[1].into_iter().chain(column[1]).reduce(f32::max),
            ]
        })
}

/// The last line in a flow, with its block container's content width and style, when
/// the flow ends in a line: a flow that ends in a block without lines has none.
fn last_line<'a>(
    children: &'a mut [Fragment],
    width: f32,
    style: &Arc<ComputedValues>,
) -> Result<(&'a mut LineFragment, f32, Arc<ComputedValues>), bool> {
    for f in children.iter_mut().rev() {
        match f {
            Fragment::Line(l) if !is_placeholder_line(l) => return Ok((l, width, style.clone())),
            Fragment::Box(b) if matches!(b.kind, FragmentKind::Block | FragmentKind::AnonymousBlock) => {
                if b.style.float != Float::None || b.style.position.is_absolute() {
                    continue;
                }
                let w = b.content.width;
                // block-ellipsis inherits (css-overflow-4 §4.3); it is kept per box here
                let s = if b.style.block_ellipsis.is_some() {
                    b.style.clone()
                } else {
                    style.clone()
                };
                let empty = b.border_box().height <= 0.;
                match last_line(Arc::make_mut(&mut b.children).as_mut_slice(), w, &s) {
                    Ok(found) => return Ok(found),
                    Err(true) => return Err(true),
                    Err(false) if !empty => return Err(true),
                    Err(false) => {}
                }
            }
            _ => {}
        }
    }
    Err(false)
}

impl Layout<'_> {
    /// Lays out the contents of a multi-column container whose lines run horizontally.
    pub(super) fn multicol(&mut self, id: BoxId, cb: ContainingBlock) -> Flow {
        let style = self.tree.get(id).style.clone();
        let columns = used_columns(&style, cb.width);
        let inner = ContainingBlock {
            width: columns.1,
            height: cb.height,
        };
        let spanned = self.spanning.replace(cb);
        self.within += 1;
        let mut flow = self.single_column(id, inner, false);
        self.spanning = spanned;
        // The margin after the last block stays inside.
        let bottom = flow.content_height + flow.margins.end.solve();
        let size = Size {
            width: columns.1,
            height: bottom,
        };
        self.position_inside(&mut flow.children, &style, size);
        self.within -= 1;
        // Even an auto-height multicol can have a definite upper bound.
        let limit = cb.height.or_else(|| {
            let edges = super::padding(&style, cb.width).vertical() + super::border(&style).vertical();
            let (_, min, max) = super::block_heights(&style, None, edges);
            max.is_finite().then_some(max.max(min))
        });
        let container = Container {
            style,
            children: flow.children,
            bottom,
            columns,
            definite: cb.height,
            limit,
        };
        (flow.children, flow.content_height, flow.flex_baselines) = self.deal(id, container);
        flow.margins = Default::default();
        flow
    }

    /// [`Layout::multicol`] in a vertical writing mode: `cb.width` is the inline size and
    /// `cb.height` the definite block size, as in [`Layout::vertical_contents`], and so are the
    /// boxes that come back, with their extent. `max` is the largest block size.
    pub(super) fn vertical_multicol(
        &mut self,
        id: BoxId,
        cb: ContainingBlock,
        legend: Option<BoxId>,
        max: f32,
    ) -> (Vec<Fragment>, f32) {
        let style = &self.tree.get(id).style;
        let mode = style.writing_mode;
        let columns = used_columns(style, cb.width);
        let inner = ContainingBlock {
            width: columns.1,
            height: cb.height,
        };
        let style = style.clone();
        let spanned = self.spanning.replace(cb);
        self.within += 1;
        let (mut children, bottom) = self.vertical_contents(id, inner, legend);
        self.spanning = spanned;
        stand(&mut children, mode, bottom);
        let size = Size {
            width: bottom,
            height: columns.1,
        };
        self.position_inside(&mut children, &style, size);
        self.within -= 1;
        for child in &mut children {
            to_logical(child, mode, bottom);
        }
        let limit = cb.height.or(max.is_finite().then_some(max));
        let container = Container {
            style,
            children,
            bottom,
            columns,
            definite: cb.height,
            limit,
        };
        let (mut children, used, _) = self.deal(id, container);
        for child in &mut children {
            to_physical(child, mode, None);
        }
        (children, used)
    }

    /// Deals what a multi-column container holds, laid out in one column, into its columns. The
    /// inline axis is on x and the block axis on y. Gives the pieces and the height of the
    /// columns, spanners included.
    fn deal(&mut self, id: BoxId, container: Container) -> (Vec<Fragment>, f32, [Option<f32>; 2]) {
        let style = container.style.clone();
        let (n, width, gap) = container.columns;
        let heights = container.heights();
        let mut walk = Walk::new(&container, &self.noted);
        walk.solve(heights);
        let over = walk.rows.iter().position(|row| row.columns > n);
        let over = over.filter(|_| heights.discard);
        let mut cutter = Cutter {
            walk: &walk,
            budget: &mut self.budget,
            measurements: self.measurements,
            spanners: Vec::new(),
        };
        let mut slices = cutter.root(container.children.clone());
        let mut spanners = cutter.spanners;
        let mut used = walk.rows.last().map_or(0., |row| row.bottom(true));
        if let Some(over) = over {
            slices.retain(|((row, column), _)| *row < over || *row == over && *column < n);
            spanners.truncate(over);
            used = walk.rows[over].y + walk.used(over, n);
        }
        // The marker fits the line within its column, before the columns move apart. The lines
        // of a vertical container have already been turned, and take none.
        if over.is_some() && style.writing_mode == WritingMode::HorizontalTb {
            let (places, mut kept): (Vec<_>, Vec<_>) = slices.into_iter().unzip();
            if let Ok((line, w, s)) = last_line(&mut kept, width, &style) {
                self.clamp_marker(line, w, &s, s.direction);
            }
            slices = places.into_iter().zip(kept).collect();
        }
        let baselines = if style.writing_mode == WritingMode::HorizontalTb {
            column_baselines(&walk, &slices, &spanners)
        } else {
            [None; 2]
        };
        let placed = container.arrange(&walk, slices, spanners, over, &mut self.budget);
        let placed = placed.into_iter().map(|(top, mut slice)| {
            shift(&mut slice, 0., top as f32);
            slice
        });
        let placed = placed.collect();
        if let Some(node) = self.tree.get(id).node {
            let columns = walk.rows.iter().map(|row| row.columns).max().unwrap_or(0);
            self.columns.insert(node, (columns.max(1), width + gap));
            // A container around this one may cut it where its own columns end.
            if self.within > 0 && heights.tracks.is_none() && heights.height.is_none() && !heights.discard {
                self.noted.containers.insert(node, Rc::new(container));
            }
        }
        (placed, heights.definite.unwrap_or(used) as f32, baselines)
    }
}

/// A multi-column container with its contents in a single column down to `bottom`.
pub(crate) struct Container {
    pub style: Arc<ComputedValues>,
    pub children: Vec<Fragment>,
    pub bottom: f32,
    /// `(n, width, gap)` of [`used_columns`].
    pub columns: (usize, f32, f32),
    /// The block size and that or its upper bound.
    pub definite: Option<f32>,
    pub limit: Option<f32>,
}

impl Container {
    /// The width of its content box.
    pub fn width(&self) -> f64 {
        let (n, width, gap) = self.columns;
        (n as f32 * (width + gap) - gap).into()
    }

    pub fn heights(&self) -> Heights {
        let style = &self.style;
        let (definite, limit) = (self.definite.map(f64::from), self.limit.map(f64::from));
        // css-multicol-2 §3.5 and §3.6: columns of a height of their own go on in a new line.
        let height = match style.column_height {
            ComputedLengthOrAuto::Length(l) => Some(f64::from(l.resolve(None).max(0.))),
            _ => None,
        };
        let wraps = match style.column_wrap {
            ColumnWrap::Auto => height.is_some(),
            ColumnWrap::Nowrap => false,
            ColumnWrap::Wrap => height.is_some() || definite.is_some(),
        };
        let gap = used_gap(style.row_gap, self.definite, style.font_size);
        Heights {
            columns: self.columns.0,
            definite,
            limit,
            fill: style.column_fill == ColumnFill::Auto,
            // css-overflow-4 §4.2 `continue: discard`: the overflow columns' contents are
            // discarded, with all that follows them, and the last kept line takes the block
            // ellipsis.
            discard: style.clamp_continue == ClampContinue::Discard,
            height,
            tracks: wraps.then(|| Tracks {
                height: height.or(definite).unwrap_or_default(),
                gap: gap.into(),
            }),
            around: None,
        }
    }

    /// Puts the slices and the spanners of each row side by side and under one another, with the
    /// rules between them: each with the top of its line of columns, from which it is placed.
    pub fn arrange(
        &self,
        walk: &Walk,
        slices: Vec<(Place, Fragment)>,
        spanners: Vec<Vec<(f64, Fragment)>>,
        over: Option<usize>,
        budget: &mut Budget,
    ) -> Vec<(f64, Fragment)> {
        let style = &self.style;
        let (n, width, gap) = self.columns;
        let from_end = GridAxes(style.writing_mode).direction(style.direction) == Direction::Rtl;
        // Overflow columns continue past the end in the direction of the text.
        let across = |column: usize| {
            let column = column as f32;
            (if from_end { (n - 1) as f32 - column } else { column }) * (width + gap)
        };
        let mut out = Vec::new();
        // css-multicol-1 §4.2: rules stand between two columns with contents, over the background
        // and under all contents. css-gaps-1 §3 adds those between lines of columns.
        for (index, row) in walk.rows.iter().enumerate() {
            if over.is_some_and(|over| index > over) {
                break;
            }
            let columns = if over == Some(index) { n } else { row.columns };
            let last = index + 1 == walk.rows.len();
            for line in 0..row.lines(columns) {
                let (top, mut height) = (row.top(line), row.height(line, last));
                // the last columns are as high as the container leaves them
                if last
                    && !row.wraps()
                    && let Some(definite) = self.definite
                {
                    height = height.max(f64::from(definite) - top);
                }
                for column in 1..row.columns_in(line, columns) {
                    let at = (across(column - 1) + across(column) + width) / 2.;
                    let rule = rule(style, true, Rect::new(at, 0., 0., height as f32), budget);
                    out.extend(rule.map(|rule| (top, Fragment::Box(rule))));
                }
                if line > 0 && row.has_gaps() {
                    let above = row.top(line - 1) + row.height(line - 1, true);
                    let length = n as f32 * (width + gap) - gap;
                    let rule = rule(
                        style,
                        false,
                        Rect::new(0., ((above - top) / 2.) as f32, length, 0.),
                        budget,
                    );
                    out.extend(rule.map(|rule| (top, Fragment::Box(rule))));
                }
            }
        }
        // in the order of the document, which the baselines go by
        let mut spanners = spanners.into_iter().enumerate().peekable();
        for ((row, column), mut slice) in slices {
            while let Some((_, spanner)) = spanners.next_if(|(before, _)| *before < row) {
                out.extend(spanner);
            }
            let (line, column) = walk.rows[row].line(column);
            // Where text runs from the right, a box that is still to be positioned counts from there.
            let place = matches!(&slice, Fragment::Box(b) if crate::positioned::is_placeholder(b));
            let from = if place && from_end {
                (n - 1) as f32 * (width + gap)
            } else {
                0.
            };
            shift(&mut slice, across(column) - from, 0.);
            out.push((walk.rows[row].top(line), slice));
        }
        out.extend(spanners.flat_map(|(_, spanner)| spanner));
        out
    }
}

/// A rule between columns, or between lines of columns, whose middle is `rect`: a box with
/// one border, that the style tells.
fn rule(style: &ComputedValues, between_columns: bool, rect: Rect, budget: &mut Budget) -> Option<BoxFragment> {
    let (width, line, color) = if between_columns {
        (
            style.column_rule_width,
            style.column_rule_style,
            &style.column_rule_color,
        )
    } else {
        (style.row_rule_width, style.row_rule_style, &style.row_rule_color)
    };
    let line = match line {
        BorderStyle::None | BorderStyle::Hidden => return None,
        // as in the collapsing border model
        BorderStyle::Inset => BorderStyle::Ridge,
        BorderStyle::Outset => BorderStyle::Groove,
        line => line,
    };
    if width <= 0. || !budget.take(1, 0) {
        return None;
    }
    let mut own = crate::box_tree::anonymous_style(style);
    // The rule stands along the block axis of the container, or across it.
    let upright = between_columns == (style.writing_mode == WritingMode::HorizontalTb);
    if upright && !between_columns && GridAxes(style.writing_mode).reversed() {
        (own.border_right_width, own.border_right_style) = (width, line);
        own.border_right_color = *color;
    } else if upright {
        (own.border_left_width, own.border_left_style) = (width, line);
        own.border_left_color = *color;
    } else {
        (own.border_top_width, own.border_top_style) = (width, line);
        own.border_top_color = *color;
    }
    let mut rule = BoxFragment::empty(Arc::new(own));
    rule.content = rect;
    if between_columns {
        rule.border.left = width;
        rule.content.x += width / 2.;
    } else {
        rule.border.top = width;
        rule.content.y += width / 2.;
    }
    Some(rule)
}
