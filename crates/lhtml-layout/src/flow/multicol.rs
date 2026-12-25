//! A basic balanced multi-column layout (css-multicol-1): `column-count`,
//! `column-width` and `column-gap`. The contents are laid out once in a
//! single column of the used column width, then their top-level pieces
//! (block boxes and lines) are dealt into columns of the smallest height
//! that fits, or (`column-fill: auto` with a definite height) filled in
//! turn. Block boxes split between their lines and children (css-break-3 §4):
//! each column holds a slice of the box, its top edges on the first slice and
//! its bottom edges on the last (`box-decoration-break: slice`). A box with
//! `break-inside: avoid`, an independent or atomic box and a line stay whole; a block
//! with nothing inside it is cut by height. A float is a piece of its own: whole in one
//! column when it fits, while the box holding it still splits. A float with nothing
//! inside it that is taller than the column height (the definite one, or with none the
//! height balanced as if every such float could be cut) is cut at the columns' tops, so
//! the flow after it (clearance included) follows it into the later columns.
//! Spanners (`column-span: all`) are not laid out across the columns yet, and column
//! rules are not drawn.

use std::sync::Arc;

use lhtml_css::ComputedValues;
use lhtml_css::properties::{BreakInside, ClampContinue, ColumnFill, ColumnSpan, Display, Float, WritingMode};
use lhtml_css::values::ComputedLengthOrAuto;

use super::{ContainingBlock, Flow, Layout};
use crate::BoxId;

use crate::fragment::{BoxFragment, Fragment, FragmentKind, LineFragment};
use crate::inline::is_placeholder_line;

/// Whether a style makes a block container a multi-column container. Columns are dealt
/// along the horizontal axis only: in a vertical writing mode (not laid out yet) the
/// container stays one column, as grid does.
pub(crate) fn is_multicol(style: &ComputedValues) -> bool {
    style.writing_mode == WritingMode::HorizontalTb
        && matches!(
            style.display,
            Display::Block | Display::FlowRoot | Display::InlineBlock | Display::ListItem
        )
        && (style.column_count.is_some() || !matches!(style.column_width, ComputedLengthOrAuto::Auto))
}

/// css-multicol-1 §3.4: the used column count and width for an available width.
pub(crate) fn used_columns(style: &ComputedValues, available: f32) -> (usize, f32, f32) {
    let gap = style.column_gap.resolve(Some(available)).unwrap_or_default().max(0.);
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

/// One piece's vertical extent in the single column.
fn extent(fragment: &Fragment) -> Option<(f32, f32)> {
    match fragment {
        Fragment::Box(b)
            if matches!(
                b.kind,
                FragmentKind::Placeholder(_) | FragmentKind::FlexPlaceholder(..) | FragmentKind::GridPlaceholder(..)
            ) =>
        {
            None
        }
        Fragment::Box(b) => {
            let r = b.border_box();
            Some((r.y, r.y + r.height))
        }
        Fragment::Line(l) if is_placeholder_line(l) => None,
        Fragment::Line(l) => Some((l.rect.y, l.rect.y + l.rect.height)),
        Fragment::Text(t) => Some((t.rect.y, t.rect.y + t.rect.height)),
    }
}

fn shift(fragment: &mut Fragment, dx: f32, dy: f32) {
    match fragment {
        Fragment::Box(b) => {
            b.content.x += dx;
            b.content.y += dy;
        }
        Fragment::Line(l) => {
            l.rect.x += dx;
            l.rect.y += dy;
        }
        Fragment::Text(t) => {
            t.rect.x += dx;
            t.rect.y += dy;
        }
    }
}

/// The first piece of each column when no column may be taller than `height`; a piece
/// with a forced break before it (css-break-3 §3.1) always starts one.
fn starts(pieces: &[(f32, f32)], forced: &[bool], height: f32) -> Vec<usize> {
    let mut starts = vec![0];
    let mut top = pieces.first().map_or(0., |p| p.0);
    for (i, &(t, b)) in pieces.iter().enumerate().skip(1) {
        if b - top > height || forced.get(i).copied().unwrap_or(false) {
            starts.push(i);
            top = t;
        }
    }
    starts
}

/// Balance pieces into at most `n` columns: the smallest column height that fits.
pub(crate) fn balance(pieces: &[(f32, f32)], forced: &[bool], n: usize) -> (Vec<usize>, f32) {
    if pieces.is_empty() {
        return (vec![0], 0.);
    }
    let tallest = pieces.iter().map(|p| p.1 - p.0).fold(0., f32::max);
    let total = pieces.last().unwrap().1 - pieces[0].0;
    let (mut lo, mut hi) = (tallest, total.max(tallest));
    if starts(pieces, forced, lo).len() > n {
        for _ in 0..40 {
            let mid = (lo + hi) / 2.;
            if starts(pieces, forced, mid).len() <= n {
                hi = mid;
            } else {
                lo = mid;
            }
            if hi - lo < 0.01 {
                break;
            }
        }
        lo = hi;
    }
    let s = starts(pieces, forced, lo);
    let mut used: f32 = 0.;
    for (c, &first) in s.iter().enumerate() {
        let end = s.get(c + 1).map_or(pieces.len(), |&e| e);
        // a whole float beside the column's last lines may end below them
        let bottom = pieces[first..end].iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
        used = used.max(bottom - pieces[first].0);
    }
    (s, used)
}

/// Whether a box fragment's slices may go to different columns: a block box in the
/// flow that holds pieces and does not avoid breaks inside. A float inside it is a
/// piece of its own: whole in one column, or sliced by height.
fn splits(b: &BoxFragment) -> bool {
    matches!(b.kind, FragmentKind::Block | FragmentKind::AnonymousBlock)
        && matches!(b.style.display, Display::Block | Display::ListItem | Display::FlowRoot)
        && b.style.break_inside != BreakInside::Avoid
        && b.style.column_span == ColumnSpan::None
        && b.style.float == Float::None
        && !b.style.position.is_absolute()
        && !b.style.is_scroll_container()
        && !is_multicol(&b.style)
        && b.children.iter().any(|c| extent(c).is_some())
}

/// Whether a float is cut by height across columns (css-break-3 §4.1): a float with
/// nothing inside it, taller than the column height `limit` (the definite height, or
/// the balanced one). Its slices go to the columns by block position, beside the flow's
/// pieces; a float that fits in a column stays whole.
fn sliced_float(b: &BoxFragment, limit: Option<f32>) -> bool {
    matches!(b.kind, FragmentKind::Block)
        && b.style.float != Float::None
        && b.style.break_inside != BreakInside::Avoid
        && !b.style.position.is_absolute()
        && !b.style.is_scroll_container()
        && !is_multicol(&b.style)
        && !b.children.iter().any(|c| extent(c).is_some())
        && limit.is_some_and(|h| b.border_box().height > h + 0.01)
}

/// The flow's pieces with the sliced floats' extents laid in: the floats' union cut
/// into pieces of at most a pixel, merged in block order. Each merged piece says
/// whether it is one of the flow's pieces.
fn with_floats(
    pieces: &[(f32, f32)],
    forced: &[bool],
    floats: &mut [(f32, f32)],
) -> (Vec<(f32, f32)>, Vec<bool>, Vec<bool>) {
    floats.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut union: Vec<(f32, f32)> = Vec::new();
    for &(t, b) in floats.iter() {
        match union.last_mut() {
            Some(u) if t <= u.1 => u.1 = u.1.max(b),
            _ => union.push((t, b)),
        }
    }
    // a piece that starts beside sliced floats and ends below them (a line pushed down
    // by clearance) is placed by its part below them
    let pieces: Vec<(f32, f32)> = pieces
        .iter()
        .map(
            |&(t, b)| match union.iter().find(|u| t >= u.0 - 0.01 && t < u.1 && b >= u.1 - 0.01) {
                Some(u) => (u.1, b),
                None => (t, b),
            },
        )
        .collect();
    let mut cuts = Vec::new();
    for (t, b) in union {
        let k = (b - t).ceil().clamp(1., 1000.) as usize;
        let q = (b - t) / k as f32;
        cuts.extend((0..k).map(|j| (t + j as f32 * q, t + (j + 1) as f32 * q)));
    }
    let (mut out, mut force, mut flow) = (Vec::new(), Vec::new(), Vec::new());
    let mut cut = cuts.into_iter().peekable();
    for (i, &p) in pieces.iter().enumerate() {
        while let Some(&c) = cut.peek()
            && c.0 < p.0
        {
            out.push(c);
            force.push(false);
            flow.push(false);
            cut.next();
        }
        out.push(p);
        force.push(forced[i]);
        flow.push(true);
    }
    for c in cut {
        out.push(c);
        force.push(false);
        flow.push(false);
    }
    (out, force, flow)
}

/// How many pieces a block box with no pieces inside it splits into (css-break-3 §4.1:
/// a block container may break anywhere when it holds no content): its border box cut
/// into equal pieces of at most a pixel, at most 1000 of them, so columns of any height
/// take it within a piece. Only a box taller than the columns' definite height (`limit`)
/// is cut; `None` for a box that stays whole.
fn chunks(b: &BoxFragment, limit: Option<f32>) -> Option<usize> {
    let divisible = matches!(b.kind, FragmentKind::Block)
        && matches!(b.style.display, Display::Block | Display::ListItem | Display::FlowRoot)
        && b.style.break_inside != BreakInside::Avoid
        && b.style.column_span == ColumnSpan::None
        && b.style.float == Float::None
        && !b.style.position.is_absolute()
        && !b.style.is_scroll_container()
        && !is_multicol(&b.style)
        && !b.children.iter().any(|c| extent(c).is_some())
        && limit.is_some_and(|h| b.border_box().height > h + 0.01);
    let k = b.border_box().height.ceil().min(1000.);
    (divisible && k >= 2.).then_some(k as usize)
}

/// The pieces of a flow, in order, with what forces a column break before each:
/// lines and unsplittable boxes, found through the boxes that split. `y` is the
/// fragments' parent content top in the single column; `limit` is the definite column
/// height and `float_limit` the height a float with nothing inside is sliced past.
#[allow(clippy::too_many_arguments)]
fn collect(
    children: &[Fragment],
    y: f32,
    limit: Option<f32>,
    float_limit: Option<f32>,
    pieces: &mut Vec<(f32, f32)>,
    forced: &mut Vec<bool>,
    pending: &mut bool,
    floats: &mut Vec<(f32, f32)>,
) {
    for f in children {
        let (before, after) = match f {
            Fragment::Box(b) => (
                b.style.break_before.forces_column(),
                b.style.break_after.forces_column(),
            ),
            _ => (false, false),
        };
        match f {
            Fragment::Box(b) if sliced_float(b, float_limit) => {
                let r = b.border_box();
                floats.push((y + r.y, y + r.y + r.height));
            }
            Fragment::Box(b) if splits(b) => {
                *pending |= before;
                let start = pieces.len();
                let floated = floats.len();
                collect(
                    &b.children,
                    y + b.content.y,
                    limit,
                    float_limit,
                    pieces,
                    forced,
                    pending,
                    floats,
                );
                let r = b.border_box();
                if pieces.len() > start {
                    // the top edge goes with the first piece, unless a sliced float
                    // comes between them: then the float's cuts carry it
                    let first_float = floats[floated..].iter().map(|f| f.0).fold(f32::INFINITY, f32::min);
                    if first_float >= pieces[start].0 {
                        pieces[start].0 = pieces[start].0.min(y + r.y);
                    } else {
                        floats.push((y + r.y, first_float));
                    }
                    let last = pieces.len() - 1;
                    pieces[last].1 = pieces[last].1.max(y + r.y + r.height);
                }
                *pending |= after;
            }
            Fragment::Box(b) if chunks(b, limit).is_some() => {
                let k = chunks(b, limit).unwrap_or(1);
                let r = b.border_box();
                let q = r.height / k as f32;
                for j in 0..k {
                    pieces.push((y + r.y + j as f32 * q, y + r.y + (j + 1) as f32 * q));
                    forced.push(j == 0 && (*pending || before));
                }
                *pending = after;
            }
            _ => {
                if let Some((t, b)) = extent(f) {
                    pieces.push((y + t, y + b));
                    forced.push(*pending || before);
                    *pending = after;
                }
            }
        }
    }
}

/// Where the pieces went: each piece's column and that column's top in the single column.
struct Columns<'a> {
    column_of: &'a [(usize, f32)],
    /// Each column's top in the single column.
    tops: Vec<f32>,
    next: usize,
    current: (usize, f32),
    /// The columns' top and the column height, in the multicol's content box.
    top: f32,
    height: f32,
    /// The definite column height that a box with nothing inside is cut to fit.
    limit: Option<f32>,
    /// The column height a float with nothing inside is sliced past.
    float_limit: Option<f32>,
}

impl Columns<'_> {
    fn moved(&self, column: (usize, f32), old: f32) -> f32 {
        old - column.1 + self.top
    }

    /// One fragment's slices with their columns. `y` is its parent's content top in the
    /// single column; each slice comes back with its block position in the columns'
    /// coordinates (the multicol's content box), its inline position unchanged.
    fn place(&mut self, mut f: Fragment, y: f32) -> Vec<(usize, Fragment)> {
        if let Fragment::Box(b) = &mut f
            && splits(b)
        {
            let content = y + b.content.y;
            let children = std::mem::take(Arc::make_mut(&mut b.children));
            let mut groups: Vec<(usize, Vec<Fragment>)> = Vec::new();
            for child in children {
                for (c, slice) in self.place(child, content) {
                    // a float's slices go back to earlier columns: group by column
                    match groups.iter_mut().find(|g| g.0 == c) {
                        Some(g) => g.1.push(slice),
                        None => groups.push((c, vec![slice])),
                    }
                }
            }
            groups.sort_by_key(|g| g.0);
            let count = groups.len();
            let mut out = Vec::with_capacity(count);
            for (k, (c, mut kids)) in groups.into_iter().enumerate() {
                let mut slice = b.clone();
                let column = (c, self.tops.get(c).copied().unwrap_or(self.top));
                let top = if k == 0 {
                    self.moved(column, content)
                } else {
                    slice.padding.top = 0.;
                    slice.border.top = 0.;
                    slice.margin.top = 0.;
                    self.top
                };
                let end = self.moved(column, content + b.content.height);
                let bottom = if k + 1 == count {
                    end
                } else {
                    slice.padding.bottom = 0.;
                    slice.border.bottom = 0.;
                    slice.margin.bottom = 0.;
                    // a box whose content ends above the column's end (its floats
                    // go on) stops there
                    (self.top + self.height).min(end.max(top))
                };
                for kid in &mut kids {
                    shift(kid, 0., -top);
                }
                slice.content.y = top;
                slice.content.height = (bottom - top).max(0.);
                slice.children = Arc::new(kids);
                out.push((c, Fragment::Box(slice)));
            }
            return out;
        }
        if let Fragment::Box(b) = &f
            && sliced_float(b, self.float_limit)
        {
            // cut at each column's top within the float
            let r = b.border_box();
            let (t, e) = (y + r.y, y + r.y + r.height);
            let mut runs = Vec::new();
            for (c, &ct) in self.tops.iter().enumerate() {
                let next = self.tops.get(c + 1).copied().unwrap_or(f32::INFINITY);
                let (s, n) = (t.max(if c == 0 { f32::NEG_INFINITY } else { ct }), e.min(next));
                if n > s + 0.001 {
                    runs.push(((c, ct), s, n));
                }
            }
            let count = runs.len();
            let mut out = Vec::with_capacity(count);
            for (i, (column, s, n)) in runs.into_iter().enumerate() {
                let mut slice = b.clone();
                let start = self.moved(column, s);
                let end = self.moved(column, n);
                let content_top = if i == 0 {
                    start + slice.border.top + slice.padding.top
                } else {
                    slice.padding.top = 0.;
                    slice.border.top = 0.;
                    slice.margin.top = 0.;
                    start
                };
                let content_bottom = if i + 1 == count {
                    end - slice.border.bottom - slice.padding.bottom
                } else {
                    slice.padding.bottom = 0.;
                    slice.border.bottom = 0.;
                    slice.margin.bottom = 0.;
                    end
                };
                slice.content.y = content_top;
                slice.content.height = (content_bottom - content_top).max(0.);
                out.push((column.0, Fragment::Box(slice)));
            }
            return out;
        }
        if let Fragment::Box(b) = &f
            && let Some(k) = chunks(b, self.limit)
        {
            let r = b.border_box();
            let q = r.height / k as f32;
            let top = y + r.y;
            // each column's run of pieces: its column and first and last piece
            let mut runs: Vec<((usize, f32), usize, usize)> = Vec::new();
            for j in 0..k {
                if let Some(&c) = self.column_of.get(self.next) {
                    self.current = c;
                }
                self.next += 1;
                match runs.last_mut() {
                    Some(run) if run.0 == self.current => run.2 = j,
                    _ => runs.push((self.current, j, j)),
                }
            }
            let count = runs.len();
            let mut out = Vec::with_capacity(count);
            for (i, (column, first, last)) in runs.into_iter().enumerate() {
                let mut slice = b.clone();
                let start = self.moved(column, top + first as f32 * q);
                let end = self.moved(column, top + (last + 1) as f32 * q);
                let content_top = if i == 0 {
                    start + slice.border.top + slice.padding.top
                } else {
                    slice.padding.top = 0.;
                    slice.border.top = 0.;
                    slice.margin.top = 0.;
                    start
                };
                let content_bottom = if i + 1 == count {
                    end - slice.border.bottom - slice.padding.bottom
                } else {
                    slice.padding.bottom = 0.;
                    slice.border.bottom = 0.;
                    slice.margin.bottom = 0.;
                    end
                };
                slice.content.y = content_top;
                slice.content.height = (content_bottom - content_top).max(0.);
                out.push((column.0, Fragment::Box(slice)));
            }
            return out;
        }
        if extent(&f).is_some() {
            if let Some(&c) = self.column_of.get(self.next) {
                self.current = c;
            }
            self.next += 1;
        }
        let dy = self.moved(self.current, y);
        shift(&mut f, 0., dy);
        vec![(self.current.0, f)]
    }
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
    /// Lays out a multi-column container's contents.
    pub(super) fn multicol(&mut self, id: BoxId, cb: ContainingBlock) -> Flow {
        let style = self.tree.get(id).style.clone();
        let (n, width, gap) = used_columns(&style, cb.width);
        let inner = ContainingBlock { width, height: None };
        let mut flow = self.single_column(id, inner, false);
        let rtl = style.direction == lhtml_css::properties::Direction::Rtl;
        let gather = |float_limit: Option<f32>| {
            let (mut pieces, mut forced, mut floats) = (Vec::new(), Vec::new(), Vec::new());
            collect(
                &flow.children,
                0.,
                cb.height,
                float_limit,
                &mut pieces,
                &mut forced,
                &mut false,
                &mut floats,
            );
            let sliced = !floats.is_empty();
            let (pieces, forced, in_flow) = with_floats(&pieces, &forced, &mut floats);
            (pieces, forced, in_flow, sliced)
        };
        // With no definite height, a float with nothing inside is sliced when it is
        // taller than the columns balanced with every such float sliceable; one that
        // fits in such a column stays whole.
        let float_limit = match cb.height {
            Some(h) => Some(h),
            None => match gather(Some(0.)) {
                (pieces, mut forced, _, true) => {
                    if let Some(first) = forced.first_mut() {
                        *first = false;
                    }
                    Some(balance(&pieces, &forced, n).1)
                }
                _ => None,
            },
        };
        let (pieces, mut forced, in_flow, _) = gather(float_limit);
        if let Some(first) = forced.first_mut() {
            *first = false;
        }
        let tallest = pieces.iter().map(|p| p.1 - p.0).fold(0., f32::max);
        // css-multicol-1 §7.1: `column-fill: auto` fills each column to a
        // definite height in turn (extra columns overflow inline); otherwise balance.
        let (starts, mut used) = match cb.height {
            Some(h) if style.column_fill == ColumnFill::Auto && !pieces.is_empty() => {
                (starts(&pieces, &forced, h.max(tallest)), h)
            }
            // css-multicol-1 §7.1: balanced columns stay within a definite
            // height; what does not fit fills overflow columns.
            _ => match (balance(&pieces, &forced, n), cb.height) {
                ((_, used), Some(h)) if used > h + 0.01 => (starts(&pieces, &forced, h.max(tallest)), h),
                (balanced, _) => balanced,
            },
        };
        // css-overflow-4 §4.2 `continue: discard`: the overflow columns' contents
        // are discarded and the last kept line takes the block ellipsis.
        let discard = style.clamp_continue == ClampContinue::Discard && starts.len() > n;
        if discard && cb.height.is_none() {
            used = (0..n)
                .map(|c| pieces[starts[c + 1] - 1].1 - pieces[starts[c]].0)
                .fold(0., f32::max);
        }
        let mut column_of = Vec::with_capacity(pieces.len());
        for (c, &first) in starts.iter().enumerate() {
            let end = starts.get(c + 1).copied().unwrap_or(pieces.len());
            column_of.extend((first..end).filter(|&i| in_flow[i]).map(|_| (c, pieces[first].0)));
        }
        let first_top = pieces.first().map_or(0., |p| p.0);
        let mut placement = Columns {
            column_of: &column_of,
            tops: starts
                .iter()
                .map(|&s| pieces.get(s).map_or(first_top, |p| p.0))
                .collect(),
            next: 0,
            current: (0, first_top),
            top: first_top,
            height: used,
            limit: cb.height,
            float_limit,
        };
        let mut children = Vec::new();
        let mut columns = Vec::new();
        // A spanner (css-multicol-1 §6.1) stands outside the columns: it is kept
        // while nothing before it went to an overflow column.
        let mut dropped = false;
        for child in std::mem::take(&mut flow.children) {
            for (c, slice) in placement.place(child, 0.) {
                let spanner = matches!(&slice, Fragment::Box(b) if b.style.column_span == ColumnSpan::All);
                if discard && c >= n && (dropped || !spanner) {
                    dropped = true;
                    continue;
                }
                children.push(slice);
                columns.push(c);
            }
        }
        // the marker fits the line within its column, before the columns move apart
        if discard && let Ok((line, w, s)) = last_line(&mut children, width, &style) {
            self.clamp_marker(line, w, &s, s.direction);
        }
        for (slice, c) in children.iter_mut().zip(columns) {
            let c = if rtl { n.saturating_sub(1).saturating_sub(c) } else { c };
            shift(slice, c as f32 * (width + gap), 0.);
        }
        flow.children = children;
        if let Some(node) = self.tree.get(id).node {
            self.columns.insert(node, (starts.len().max(1), width + gap));
        }
        flow.content_height = if pieces.is_empty() { 0. } else { first_top + used };
        flow.margins = Default::default();
        flow
    }
}
