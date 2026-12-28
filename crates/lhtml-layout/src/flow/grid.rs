//! Grid placement and sizing in the container's inline and block axes.
use super::vertical::{GridAxes, InlineSize};
use super::*;
use lhtml_css::properties::{
    Alignment as A, FitTolerance, GridFlow, GridLine, GridTrack, GridTracks, MAX_GRID_TRACKS, Position, TextOrientation,
};

mod subgrid;
mod tracks;
use subgrid::{Across, ColumnBaselineProbe, ParentAxis};
use tracks::{Axis, Breadth, Contribution, Track, TrackSizing};

// CSS Grid §6.2. Normal stretches ordinary items, but preserves
// intrinsic sizing for replaced items and those with an aspect ratio.
fn stretches(item: &crate::box_tree::LayoutBox, alignment: A) -> bool {
    alignment == A::Stretch
        || (alignment == A::Normal && !matches!(item.kind, BoxKind::Replaced(_)) && item.style.aspect_ratio.is_none())
}

// Along the inline axis browsers also stretch an item with a preferred
// ratio; its height then follows from the ratio.
fn stretches_inline(item: &crate::box_tree::LayoutBox, alignment: A) -> bool {
    stretches(item, alignment) || (alignment == A::Normal && !matches!(item.kind, BoxKind::Replaced(_)))
}

fn percentage_height(t: &ComputedValues) -> bool {
    percentage_size(t.height) || percentage_size(t.min_height) || percentage_max(t.max_height)
}

pub(super) fn lane_tolerance_uses_containing_height(style: &ComputedValues) -> bool {
    style.writing_mode == WritingMode::HorizontalTb
        && style.grid_flow.lanes
        && style.grid_flow.column
        && matches!(style.fit_tolerance, FitTolerance::Length(length) if !matches!(length, ComputedLength::Px(_)))
        && percentage_height(style)
}

/// An item's minimum contribution (css-grid-2 §12.5): its outer size if that is definite, or
/// else the size its minimum asks for. `margins` are outside the padding and border in `edges`,
/// `content` is its min-content contribution, and `maximum` is what its tracks can give it.
fn minimum_contribution(
    t: &ComputedValues,
    [size, min]: [ComputedLengthOrAuto; 2],
    zero_auto: bool,
    (edges, margins): (f32, f32),
    content: f32,
    maximum: Option<f32>,
) -> f32 {
    if let Some(limit) = track_minimum(size, min, zero_auto) {
        return content_size(limit, t, edges) + edges + margins;
    }
    match maximum {
        // An automatic minimum is no larger than the area can get (§6.6).
        Some(maximum) if size.is_auto() || percentage_size(size) => content.min(maximum.max(edges + margins)),
        _ => content,
    }
}

// Non-atomic inline boxes and anonymous wrappers establish no percentage height basis of their own.
fn contains_percentage_height(tree: &BoxTree, children: &[BoxId]) -> bool {
    let mut pending = Vec::new();
    let mut children = children;
    loop {
        for &id in children {
            let child = tree.get(id);
            if percentage_height(&child.style) {
                return true;
            }
            if matches!(
                child.kind,
                BoxKind::Inline | BoxKind::InlinePart { .. } | BoxKind::AnonymousBlock
            ) {
                pending.push(child.children.as_slice());
            }
        }
        let Some(next) = pending.pop() else { return false };
        children = next;
    }
}

// None keeps the intrinsic contribution. A percentage of the area counts as zero here (CSS Sizing 3
// §5.2.1). It is resolved against the actual area after the tracks have their sizes.
fn track_minimum(size: ComputedLengthOrAuto, min: ComputedLengthOrAuto, zero_auto: bool) -> Option<f32> {
    if !size.is_auto() && !percentage_size(size) {
        return None;
    }
    if min.is_auto() && zero_auto {
        return Some(0.);
    }
    resolve_size(min, Some(0.))
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Slot {
    start: Option<usize>,
    span: usize,
}

// Leave room for a negative named line followed by a backwards span.
// Rebase all slots together once the first implicit line is known.
const ORIGIN: usize = 3 * MAX_GRID_TRACKS;

#[derive(Clone, Default)]
pub(super) struct Lines {
    flow: GridFlow,
    count: usize,
    names: HashMap<String, Vec<NamedLine>>,
    // Keep the original pairs so a subgrid can project an area even
    // when neither of its edges falls within the subgrid.
    areas: Vec<(String, std::ops::Range<usize>)>,
}

#[derive(Clone)]
struct NamedLine {
    index: usize,
    explicit: bool,
}

#[derive(Default)]
pub(super) struct Subgrid {
    columns: Option<Inherited>,
    rows: Option<Inherited>,
    row_contributions: Vec<(Slot, f32, f32)>,
    column_baselines: RowBaselines,
    // Baseline distances in local row coordinates: the parent's on the way in, those of the
    // subgrid's own items on the way out.
    row_baselines: Vec<(usize, bool, f32)>,
}

impl BaselineGroup {
    fn row(line: usize, last: bool) -> Self {
        Self {
            axis: BaselineAxis::Row,
            line,
            reversed: last,
            orthogonal_row: false,
        }
    }
}

type RowBaselines = HashMap<BaselineGroup, SharedBaseline>;

/// Whether a group reaches further than the distances that a subgrid was laid out with.
fn reaches_further(groups: &RowBaselines, known: &[(BaselineGroup, f32)]) -> bool {
    // More than what the insets of nested subgrids lose in rounding.
    known
        .iter()
        .any(|(key, distance)| groups[key].distance > distance + 1e-3)
}

struct Inherited {
    lines: Lines,
    tracks: Vec<GridTrack>,
    gap: f32,
}

// Preserve each descendant's span until the owning grid sizes its tracks.
// Sizing a subgrid in isolation loses the bases established by its siblings.
fn project_contributions(
    outer: Slot,
    mut inner: Vec<(Slot, f32, f32)>,
    reverse: bool,
    edges: (f32, f32),
    delta: f32,
    output: &mut Vec<(Slot, f32, f32)>,
    budget: &mut Budget,
) {
    if reverse {
        for (slot, ..) in &mut inner {
            if slot.start.is_some() {
                slot.start = Some(outer.span - slot.range().end);
            }
        }
    }
    let start = outer.range().start;
    let mut add = |lo, hi, min, max| {
        if budget.take(1, 0) {
            output.push((
                Slot {
                    start: Some(start + lo),
                    span: hi - lo,
                },
                min,
                max,
            ));
        }
    };
    if inner.is_empty() {
        // Each track still has half the difference in gutters on either side, and the
        // outer ones the decoration (css-grid-2 §9: both count as margins of what is there).
        for track in 0..outer.span {
            let size = if track == 0 { edges.0 } else { delta } + if track + 1 == outer.span { edges.1 } else { delta };
            add(track, track + 1, size, size);
        }
        return;
    }
    let first = inner.iter().map(|(slot, ..)| slot.range().start).min().unwrap();
    let last = inner
        .iter()
        .map(|(slot, ..)| slot.start.map_or(outer.span, |start| start + slot.span))
        .max()
        .unwrap();
    // An edge track holds the subgrid's own decoration whatever the items in
    // it need, also where a smaller gutter takes from them. The extended
    // contributions below can then grow other tracks if the edge is fixed.
    if edges.0 > 0. {
        add(0, 1, edges.0, edges.0);
    }
    if edges.1 > 0. {
        add(outer.span - 1, outer.span, edges.1, edges.1);
    }
    for (slot, min, max) in inner {
        if slot.start.is_none() {
            // A lane subgrid's automatic item carries the largest
            // potential inset on each edge at every possible position.
            let extra = if slot.span == outer.span {
                edges.0 + edges.1
            } else {
                edges.0.max(delta) + edges.1.max(delta)
            };
            for placed in contributions(slot, outer.span) {
                let range = placed.range();
                add(range.start, range.end, min + extra, max + extra);
            }
            continue;
        }
        let range = slot.range();
        let extra =
            if range.start == 0 { edges.0 } else { delta } + if range.end == outer.span { edges.1 } else { delta };
        add(range.start, range.end, min + extra, max + extra);
        // At an unoccupied edge, extend the nearest items to carry the
        // edge decoration into track sizing, as a hypothetical item.
        if first > 0 && range.start == first && edges.0 > 0. {
            add(0, range.end, min + extra + edges.0, max + extra + edges.0);
        }
        if last < outer.span && range.end == last && edges.1 > 0. {
            add(range.start, outer.span, min + extra + edges.1, max + extra + edges.1);
        }
    }
}

/// The names a subgrid gives the lines of its span, each with every line that has it. Lines
/// past the span are among them.
fn subgrid_names(
    local: &GridTracks,
    count: usize,
) -> impl Iterator<Item = (&Arc<str>, std::iter::StepBy<std::ops::Range<usize>>)> {
    // A name repeat consumes whole groups of lines, leaving room for
    // the fixed lists on both sides. Empty brackets also occupy a line.
    let repeat = local.name_repeat.clone().unwrap_or(local.line_lists..local.line_lists);
    let step = repeat.len();
    let copies = (count + 1)
        .saturating_sub(local.line_lists - step)
        .checked_div(step)
        .unwrap_or(0);
    local.names.iter().map(move |(i, name)| {
        let n = if repeat.contains(i) { copies } else { 1 };
        let start = if *i >= repeat.end { i - step + copies * step } else { *i };
        (name, (start..start + n * step.max(1)).step_by(step.max(1)))
    })
}

impl Lines {
    fn inherit(
        &self,
        slot: Slot,
        before: usize,
        reverse: bool,
        local: &ComputedValues,
        column: bool,
        budget: &mut Budget,
    ) -> Self {
        let tracks = if column { &local.grid_columns } else { &local.grid_rows };
        let count = slot.span;
        let mut result = Self {
            count,
            ..Self::default()
        };
        // CSS Grid 3 §3.2: an auto-placed subgrid shares track sizes but
        // cannot use names from a slice only known after packing. Check
        // the placement on the parent's axis, even for orthogonal children
        // and when the single-item grid pass has already filled in the slot.
        let (start, end) = if self.flow.column {
            (&local.grid_row_start, &local.grid_row_end)
        } else {
            (&local.grid_column_start, &local.grid_column_end)
        };
        let automatic = |line: &GridLine| matches!(line, GridLine::Auto | GridLine::Span(..));
        if !self.flow.lanes || !automatic(start) || !automatic(end) {
            self.copy_names(&mut result, slot, before, reverse, budget);
        }
        for (name, lines) in subgrid_names(tracks, count) {
            if !budget.take(lines.len(), 0) {
                break;
            }
            for line in lines.filter(|&line| line <= count) {
                result.add_name(name.to_string(), ORIGIN + line, true);
            }
        }
        result.with_areas(local, column)
    }

    fn copy_names(&self, result: &mut Self, slot: Slot, before: usize, reverse: bool, budget: &mut Budget) {
        let count = slot.span;
        let first = ORIGIN - before + slot.range().start;
        let last = first + count;
        let local_index = |index: usize| ORIGIN + if reverse { last - index } else { index - first };
        for (name, positions) in &self.names {
            if !budget.take(positions.len(), 0) {
                break;
            }
            for line in positions {
                if line.explicit && (first..=last).contains(&line.index) {
                    result.add_name(name.clone(), local_index(line.index), true);
                }
            }
        }
        for (name, range) in &self.areas {
            if !budget.take(1, 0) {
                break;
            }
            let start = first.max(range.start);
            let end = last.min(range.end);
            // A collapsed auto-fit area still names its coincident line.
            if start < end || (range.is_empty() && start == end) {
                let a = local_index(start);
                let b = local_index(end);
                result.add_area(name, a.min(b)..a.max(b));
            }
        }
    }

    fn new(tracks: &GridTracks, style: &ComputedValues, column: bool) -> Self {
        let areas = &style.grid_areas;
        // A detached subgrid has no inherited lines to attach local
        // names to. Do not invent an explicit extent from its area map.
        if tracks.subgrid {
            return Self::default();
        }
        let count = tracks.sizes.len().max(if column { areas.columns } else { areas.rows });
        let mut result = Self {
            count,
            ..Self::default()
        };
        for (i, name) in tracks.names.iter() {
            result.add_name(name.to_string(), ORIGIN + i, true);
        }
        result.with_areas(style, column)
    }

    fn with_areas(mut self, style: &ComputedValues, column: bool) -> Self {
        self.flow = style.grid_flow;
        let areas = &style.grid_areas;
        for area in areas.bounds.iter() {
            let range = if column { &area.columns } else { &area.rows };
            if range.start < self.count {
                self.add_area(&area.name, ORIGIN + range.start..ORIGIN + range.end.min(self.count));
            }
        }
        self.sort_names();
        self
    }

    fn add_name(&mut self, name: String, index: usize, explicit: bool) {
        self.names.entry(name).or_default().push(NamedLine { index, explicit });
    }

    fn add_area(&mut self, name: &str, range: std::ops::Range<usize>) {
        self.add_name(format!("{name}-start"), range.start, false);
        self.add_name(format!("{name}-end"), range.end, false);
        self.areas.push((name.to_owned(), range));
    }

    fn sort_names(&mut self) {
        for list in self.names.values_mut() {
            // A template name on an area boundary can still be inherited on
            // its own, even though it counts as only one matching line.
            list.sort_unstable_by_key(|line| (line.index, !line.explicit));
            list.dedup_by_key(|line| line.index);
        }
    }

    // Only implicit lines in the search direction acquire a missing name.
    fn search(&self, name: &str, from: usize, n: usize, forward: bool) -> usize {
        let lines = self.names.get(name).map_or(&[][..], Vec::as_slice);
        if forward {
            let rest = &lines[lines.partition_point(|line| line.index <= from)..];
            rest.get(n - 1)
                .map_or_else(|| from.max(ORIGIN + self.count) + n - rest.len(), |line| line.index)
        } else {
            let len = lines.partition_point(|line| line.index < from);
            if len >= n {
                lines[len - n].index
            } else {
                from.min(ORIGIN) + len - n
            }
        }
    }

    fn line(&self, v: &GridLine, end: bool) -> Option<usize> {
        let last = ORIGIN + self.count;
        Some(match v {
            GridLine::Line(n, None) if *n > 0 => ORIGIN + *n as usize - 1,
            GridLine::Line(n, None) => last + 1 - n.unsigned_abs() as usize,
            GridLine::Line(n, Some(name)) => self.search(
                name,
                if *n > 0 { ORIGIN - 1 } else { last + 1 },
                n.unsigned_abs() as usize,
                *n > 0,
            ),
            GridLine::Name(name) => {
                let key = format!("{name}-{}", if end { "end" } else { "start" });
                self.names
                    .get(&key)
                    .map_or_else(|| self.search(name, ORIGIN - 1, 1, true), |v| v[0].index)
            }
            _ => return None,
        })
    }

    fn slot(&self, a: &GridLine, b: &GridLine) -> Slot {
        let span = |v: &GridLine, anchor: usize, forward: bool| match v {
            GridLine::Span(n, Some(name)) => anchor.abs_diff(self.search(name, anchor, *n, forward)),
            GridLine::Span(n, None) => *n,
            _ => 1,
        };
        match (self.line(a, false), self.line(b, true)) {
            (Some(x), Some(y)) => Slot {
                start: Some(x.min(y)),
                span: x.abs_diff(y).max(1),
            },
            (Some(x), None) => Slot {
                start: Some(x),
                span: span(b, x, true),
            },
            (None, Some(y)) => {
                let span = span(a, y, false);
                Slot {
                    start: Some(y - span),
                    span,
                }
            }
            _ => Slot {
                start: None,
                span: match (a, b) {
                    (GridLine::Span(n, None), _) | (GridLine::Auto, GridLine::Span(n, None)) => *n,
                    _ => 1,
                },
            },
        }
    }
}

impl Slot {
    fn remap_lines(&mut self, remap: impl Fn(usize) -> usize) {
        if let Some(start) = self.start {
            let mapped = remap(start);
            self.span = remap(start + self.span) - mapped;
            self.start = Some(mapped);
        }
    }

    // Subgrids cannot create implicit tracks. Clamp a wholly outside
    // placement to the nearest track, retaining at least one cell.
    fn clamp(&mut self, count: usize, origin: usize) {
        if let Some(start) = self.start {
            let end = (start + self.span).min(origin + count);
            let start = start.clamp(origin, origin + count - 1);
            self.start = Some(start);
            self.span = end.saturating_sub(start).max(1);
        } else {
            self.span = self.span.min(count);
        }
    }

    fn range(self) -> std::ops::Range<usize> {
        let start = self.start.unwrap_or_default();
        start..start + self.span
    }
}

struct Item {
    id: BoxId,
    col: Slot,
    row: Slot,
    fragment: Option<BoxFragment>,
    needs_height: bool,
    /// Inline alignment to reapply when resolving the item's width against its final row.
    transfers: Option<A>,
    shared_orthogonal_baseline: bool,
    last_content_baseline: bool,
    column_content_offset: f32,
    /// Whether the item is a subgrid in the columns and in the rows of the grid.
    subgridded: [bool; 2],
}

struct ColumnMeasure {
    fragment: Option<BoxFragment>,
    shim: f32,
}

impl ColumnMeasure {
    fn width(&self) -> Option<f32> {
        self.fragment
            .as_ref()
            .map(|fragment| fragment.margin_box().width + self.shim)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum BaselineAxis {
    Row,
    Column,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BaselineGroup {
    axis: BaselineAxis,
    line: usize,
    reversed: bool,
    orthogonal_row: bool,
}

#[derive(Clone, Copy)]
struct SharedBaseline {
    distance: f32,
    anchored: bool,
    members: usize,
}

fn add_baseline(groups: &mut HashMap<BaselineGroup, SharedBaseline>, key: BaselineGroup, distance: f32, anchor: bool) {
    let group = groups.entry(key).or_insert(SharedBaseline {
        distance,
        anchored: anchor,
        members: 0,
    });
    group.distance = group.distance.max(distance);
    group.anchored |= anchor;
    group.members += 1;
}

// Distances are measured from the margin edge facing the shared track edge.
fn item_baseline(
    f: &BoxFragment,
    axis: BaselineAxis,
    align: A,
    slot: Slot,
    track_reversed: bool,
    axes: GridAxes,
) -> Option<(BaselineGroup, f32)> {
    let style = axes.style(&f.style);
    let t = &style;
    let last = match align {
        A::Baseline => false,
        A::LastBaseline => true,
        _ => return None,
    };
    let (before, after) = match axis {
        BaselineAxis::Row => (t.margin_top, t.margin_bottom),
        BaselineAxis::Column => (t.margin_left, t.margin_right),
    };
    if before.is_auto() || after.is_auto() {
        return None;
    }
    let horizontal = t.writing_mode == WritingMode::HorizontalTb;
    let parallel = (horizontal == (axis == BaselineAxis::Row)) ^ axes.vertical();
    let block_reversed = matches!(t.writing_mode, WritingMode::VerticalRl | WritingMode::SidewaysRl);
    // CSS Align 3 §9: opposite flows with opposite preferences
    // share a group. Key it by the edge they face in track coordinates.
    // Only the row axis was mirrored for a vertical-rl grid.
    let reversed = (if parallel {
        block_reversed ^ (axes.reversed() && axis == BaselineAxis::Row)
    } else {
        track_reversed
    }) ^ last;
    let border = f.border_box();
    let alphabetic = t.text_orientation == TextOrientation::Sideways
        || matches!(t.writing_mode, WritingMode::SidewaysLr | WritingMode::SidewaysRl);
    let column = || super::vertical::edge_column_baseline(&f.children, last, alphabetic);
    let baseline = match axis {
        BaselineAxis::Row if axes.vertical() => {
            // CSS Align 3 §9: synthesize at the line-under border
            // for an alphabetic baseline, halfway across for central.
            let fallback = if !alphabetic {
                border.y + border.height / 2.
            } else if axes.reversed() ^ (axes.0 == WritingMode::SidewaysLr) {
                border.bottom()
            } else {
                border.y
            };
            parallel.then(column).flatten().map_or(fallback, |position| {
                f.content.y
                    + if axes.reversed() {
                        f.content.height - position
                    } else {
                        position
                    }
            })
        }
        BaselineAxis::Row if parallel && matches!(t.display, Display::Table | Display::InlineTable) => {
            super::first_table_row_baseline(&f.children).map_or_else(
                || crate::inline::flex_baseline(f, false),
                |baseline| f.content.y + baseline,
            )
        }
        // Grid sizing runs before applying the scroll offset, so this is the
        // baseline at the scroll container's initial position.
        BaselineAxis::Row if parallel => crate::inline::flex_baseline(f, last),
        BaselineAxis::Row => border.bottom(),
        // CSS Grid 2 §11: the inline axis of a vertical grid is physical
        // y. The fragment was transposed but its lines were not. Synthesize
        // a missing alphabetic baseline at the bottom border.
        BaselineAxis::Column if axes.vertical() => {
            crate::inline::natural_flex_baseline(f, last).map_or(border.right(), |y| f.content.x + (y - f.content.y))
        }
        BaselineAxis::Column if parallel => column().map_or(border.x, |position| f.content.x + position),
        BaselineAxis::Column if reversed => border.right(),
        BaselineAxis::Column => border.x,
    };
    let rect = f.margin_box();
    let distance = match (axis, reversed) {
        (BaselineAxis::Row, false) => baseline - rect.y,
        (BaselineAxis::Row, true) => rect.bottom() - baseline,
        (BaselineAxis::Column, false) => baseline - rect.x,
        (BaselineAxis::Column, true) => rect.right() - baseline,
    };
    let line = if reversed ^ track_reversed {
        slot.range().end
    } else {
        slot.range().start
    };
    // CSS Align 3 §9.2: keep a synthesized row baseline whose self edge
    // faces the other way separate until its compatible peers are known.
    let orthogonal_row =
        axes.vertical() && axis == BaselineAxis::Row && !parallel && (t.direction == Direction::Rtl) != axes.reversed();
    Some((
        BaselineGroup {
            axis,
            line,
            reversed,
            orthogonal_row,
        },
        distance,
    ))
}

// CSS Align 3 §9 and Grid 2 §11: content alignment adds padding on
// the shared side. Normal grid alignment acts as stretch for ordinary
// items, so measure their contents before filling the remaining space.
fn content_baseline(item: &crate::LayoutBox, align: A, track_reversed: bool) -> Option<A> {
    let style = &item.style;
    let content = style.align_content;
    if !matches!(content, A::Baseline | A::LastBaseline)
        || matches!(item.kind, BoxKind::Replaced(_))
        || uses_flex_layout(style) && !style.flex_direction.row()
    {
        return None;
    }
    // A track-relative edge must coincide with the item's own edge.
    let opposite = GridAxes(style.writing_mode).reversed() != track_reversed;
    match (align, content) {
        (A::SelfStart, A::Baseline) | (A::SelfEnd, A::LastBaseline) | (A::Normal | A::Stretch, _) => Some(content),
        (A::Start | A::End, _) if (align == A::End) ^ opposite == (content == A::LastBaseline) => Some(content),
        _ => None,
    }
}

// CSS Align 3 §§5.4, 9.2: coordinated last-baseline participants
// already share their end margin edge, even if none stretches. First
// baselines still require a self-aligned or stretching member.
fn anchors_baseline(align: A, baseline: A, stretch: bool) -> bool {
    align == baseline || baseline == A::LastBaseline || stretch
}

// Children stay in physical coordinates while the grid works in track
// coordinates. Move the in-flow content along the item's block axis.
fn shift_baseline_content(f: &mut BoxFragment, offset: f32) {
    if offset == 0. {
        return;
    }
    let vertical = GridAxes(f.style.writing_mode).vertical();
    for child in Arc::make_mut(&mut f.children) {
        let rect = match child {
            Fragment::Line(line) => &mut line.rect,
            Fragment::Box(b) if !b.style.position.is_absolute() => &mut b.content,
            _ => continue,
        };
        if vertical {
            rect.x += offset;
        } else {
            rect.y += offset;
        }
    }
}

fn contributions(slot: Slot, count: usize) -> impl Iterator<Item = Slot> {
    let first = slot.start.unwrap_or(0);
    let last = slot.start.unwrap_or(count - slot.span);
    (first..=last).map(move |start| Slot {
        start: Some(start),
        ..slot
    })
}

/// Contributions of a subgrid as the parent has them: without a place while it has none.
fn unplaced(source: Vec<(Slot, f32, f32)>, outer: Slot) -> impl Iterator<Item = (Slot, f32, f32)> {
    source.into_iter().map(move |(slot, min, max)| {
        let start = outer.start.and(slot.start);
        (Slot { start, ..slot }, min, max)
    })
}

fn append_lane_contributions(
    target: &mut Vec<(Slot, f32, f32)>,
    source: Vec<(Slot, f32, f32)>,
    outer: Slot,
    count: usize,
    budget: &mut Budget,
) {
    for (slot, min, max) in unplaced(source, outer) {
        // Descendants of an automatic subgrid contribute anywhere they
        // fit in the parent. Their subgrid edge contributions are retained.
        for slot in contributions(slot, count) {
            if !budget.take(slot.span, 0) {
                return;
            }
            target.push((slot, min, max));
        }
    }
}

fn normalize(items: &mut [Item], count: &mut usize, axis: fn(&mut Item) -> &mut Slot) -> usize {
    let first = items
        .iter_mut()
        .filter(|i| i.fragment.is_none())
        .filter_map(|i| axis(i).start)
        .fold(ORIGIN, usize::min);
    let before = ORIGIN - first;
    *count = (*count + before).min(MAX_GRID_TRACKS);
    for item in items.iter_mut().filter(|i| i.fragment.is_none()) {
        let slot = axis(item);
        if let Some(i) = &mut slot.start {
            *i -= first
        }
        *count = (*count).max(slot.range().end.min(MAX_GRID_TRACKS));
    }
    before.min(MAX_GRID_TRACKS)
}

// CSS Grid 3 §6.5: along the stack the container's first baseline is the highest one of the items
// placed first in each lane, its last baseline the lowest one of the items placed last. The edge
// of a box stands in only where none of these items has a baseline.
fn lane_baselines(items: &[Item], edges: &[[Option<(f32, usize)>; 2]]) -> [Option<f32>; 2] {
    [false, true].map(|last| {
        let chosen = || {
            edges.iter().filter_map(move |lane| {
                let (_, index) = lane[usize::from(last)]?;
                items[index].fragment.as_ref()
            })
        };
        let outermost = if last { f32::max } else { f32::min };
        let natural = chosen().filter_map(|f| crate::inline::natural_flex_baseline(f, last));
        natural
            .reduce(outermost)
            .or_else(|| chosen().map(|f| f.border_box().bottom()).reduce(outermost))
    })
}

// Measure the cursor from the first track in placement order. Explicit
// items update the frontier but leave the cursor alone.
fn pack(slot: &mut Slot, ends: &[f32], reverse: bool, cursor: &mut usize, tolerance: f32) -> f32 {
    let edge = |window: &[f32]| window.iter().copied().fold(0., f32::max);
    if slot.start.is_some() {
        return edge(&ends[slot.range()]);
    }
    let span = slot.span;
    let shortest = ends.windows(span).map(edge).fold(f32::INFINITY, f32::min);
    let last = ends.len() - span;
    let first = if *cursor > last { 0 } else { *cursor };
    for offset in (first..=last).chain(0..first) {
        let start = if reverse { last - offset } else { offset };
        let pos = edge(&ends[start..start + span]);
        if pos <= shortest + tolerance {
            slot.start = Some(start);
            *cursor = offset + span;
            return pos;
        }
    }
    unreachable!("the shortest window always qualifies")
}

// Finite openings below each running position. Both a filled interval and
// an opening include space for the trailing stack gap.
struct Openings {
    tracks: Vec<Vec<std::ops::Range<f32>>>,
    reverse: bool,
    tolerance: f32,
}

impl Openings {
    // The earliest position clear in every track of the window, and whether
    // it is an opening in any of them. An open track counts from its running
    // position on. Each retry skips a blocked interval.
    fn earliest(&self, slot: Slot, ends: &[f32], size: f32, limit: f32, budget: &mut Budget) -> Option<(f32, bool)> {
        let mut pos = 0.;
        while pos <= limit {
            let previous = pos;
            for j in slot.range() {
                if pos >= ends[j] {
                    continue;
                }
                let holes = &self.tracks[j];
                if !budget.take(holes.len() + 1, 0) {
                    return None;
                }
                pos = holes
                    .iter()
                    .map(|hole| (pos.max(hole.start), hole.end))
                    .find(|(start, end)| start + size <= *end)
                    .map_or(ends[j], |(start, _)| start);
            }
            if pos == previous {
                return Some((pos, slot.range().any(|j| pos < ends[j])));
            }
        }
        None
    }

    fn place(
        &mut self,
        original: Slot,
        axis: &Axis,
        ends: &mut [f32],
        size: f32,
        mut best: (Slot, f32),
        budget: &mut Budget,
    ) -> (Slot, f32) {
        // An automatic item is already measured. It may only move to a
        // window of the same used breadth. A definite item stays put.
        let breadth = axis.extent(best.0);
        let last = ends.len() - original.span;
        let mut windows = Vec::new();
        let mut highest = f32::INFINITY;
        if self.tracks.iter().any(|holes| !holes.is_empty()) {
            for mut slot in contributions(original, ends.len()) {
                if self.reverse && original.start.is_none() {
                    slot.start = Some(last - slot.range().start);
                }
                if axis.extent(slot) == breadth
                    && let Some((pos, opening)) = self.earliest(slot, ends, size, best.1, budget)
                {
                    windows.push((slot, pos));
                    if opening {
                        highest = highest.min(pos);
                    }
                }
            }
        }
        // Without an opening at or before the normal position, keep the
        // cursor-based placement. Otherwise the first window within the
        // tolerance of the highest opening wins.
        if highest.is_finite()
            && let Some(&window) = windows.iter().find(|(_, pos)| *pos <= highest + self.tolerance)
        {
            best = window;
        }
        let (slot, pos) = best;
        let end = pos + size;
        for j in slot.range() {
            let holes = &mut self.tracks[j];
            if pos >= ends[j] {
                if pos > ends[j] {
                    holes.push(ends[j]..pos);
                }
                ends[j] = end;
            } else if let Some(index) = holes.iter().position(|hole| hole.start <= pos && end <= hole.end) {
                // Keep what is left of the opening on both sides.
                let hole = holes[index].clone();
                holes.splice(
                    index..=index,
                    [hole.start..pos, end..hole.end]
                        .into_iter()
                        .filter(|rest| rest.start < rest.end),
                );
            }
        }
        best
    }
}

fn place(dense: bool, items: &mut [Item], cols: &mut usize, rows: &mut usize, budget: &mut Budget) {
    let mut used = HashSet::new();
    let mut cursor = (0, 0);
    let mut locked = [0; MAX_GRID_TRACKS];
    // Both lines definite, then locked rows, then all remaining items.
    for phase in 0..3 {
        for item in items.iter_mut() {
            if item.fragment.is_some() {
                continue;
            }
            let (c, r) = (item.col.start, item.row.start);
            let order = if r.is_none() {
                2
            } else if c.is_none() {
                1
            } else {
                0
            };
            if phase != order {
                continue;
            }
            let (mut y, mut x) = if let Some(y) = r {
                (y, c.unwrap_or_else(|| locked.get(y).copied().unwrap_or(0)))
            } else if let Some(x) = c {
                (cursor.0 + usize::from(x < cursor.1), x)
            } else {
                cursor
            };
            loop {
                if x + item.col.span > *cols && r.is_none() && c.is_none() {
                    x = 0;
                    y += 1;
                }
                // Charge probes as well as reservations to bound sparse spans.
                if x + item.col.span > MAX_GRID_TRACKS
                    || y + item.row.span > MAX_GRID_TRACKS
                    || !budget.take(item.col.span * item.row.span, 0)
                {
                    budget.truncated = true;
                    return;
                }
                let mut cells = (y..y + item.row.span).flat_map(|j| (x..x + item.col.span).map(move |i| (i, j)));
                if phase == 0 || !cells.clone().any(|p| used.contains(&p)) {
                    used.extend(&mut cells);
                    break;
                }
                if c.is_some() {
                    y += 1;
                } else {
                    x += 1;
                }
            }
            item.col.start = Some(x);
            item.row.start = Some(y);
            *cols = (*cols).max(x + item.col.span);
            *rows = (*rows).max(y + item.row.span);
            if phase == 1 && !dense {
                for edge in &mut locked[item.row.range()] {
                    *edge = (*edge).max(x + item.col.span);
                }
            }
            if phase == 2 && !dense {
                cursor = (y, x);
            }
        }
    }
}

/// Whether the track is neither fixed, `auto` nor just a flex factor. Lanes with such tracks
/// are measured before they are packed.
fn content_track(track: Track) -> bool {
    !(track.is_fixed() || track.min == Breadth::Auto && matches!(track.max, Breadth::Auto | Breadth::Fr(_)))
}

fn any_content_track<'a>(tracks: impl IntoIterator<Item = &'a GridTrack>) -> bool {
    tracks
        .into_iter()
        .any(|&track| content_track(Track::new(track, Some(0.))))
}

/// Whether a length of the track needs a basis.
fn relative_track(track: &GridTrack) -> bool {
    let mut relative = false;
    track.map(|length| relative |= !matches!(length, ComputedLength::Px(_)));
    relative
}

pub(super) fn lane_repeat_transfers_min_height(style: &ComputedValues) -> bool {
    (!style.grid_flow.lanes || !style.grid_flow.column)
        && style.grid_columns.auto_repeat.is_some()
        && style.aspect_ratio.is_some()
        && style.writing_mode == WritingMode::HorizontalTb
        && style.width.is_auto()
        && !style.min_height.is_auto()
}

/// The template with its automatic repeat as often as it fits (css-grid-2 §7.2.3.2). `content`
/// has the sizes of the tracks of its pattern that no length is given for.
fn fill(template: &GridTracks, space: AxisSpace, content: &[f32]) -> GridTracks {
    let Some(repeat) = &template.auto_repeat else {
        return template.clone();
    };
    let AxisSpace { size, min, max, gap } = space;
    let length = |track: &GridTrack| Track::new(*track, size).length();
    let pattern = &template.sizes[repeat.tracks.clone()];
    let outside = template.sizes[..repeat.tracks.start]
        .iter()
        .chain(&template.sizes[repeat.tracks.end..]);
    let taken: f32 = outside.clone().map(|track| length(track).unwrap_or(0.) + gap).sum();
    let cycle: f32 = pattern
        .iter()
        .enumerate()
        .map(|(i, track)| {
            let size = length(track).or(content.get(i).copied());
            size.unwrap_or(0.).max(1.) + gap
        })
        .sum();
    // Rounding must not take the last one away.
    let fits = |available: f32| ((available + gap - taken + 1. / 64.) / cycle).floor();
    let count = if let Some(size) = size {
        fits(size)
    } else if max.is_finite() {
        fits(max.max(min))
    } else if min > 0. {
        ((min + gap - taken - 1. / 64.) / cycle).ceil()
    } else {
        1.
    };
    let most = (MAX_GRID_TRACKS - outside.count()) / pattern.len();
    template.repeated((count.max(1.) as usize).min(most))
}

/// The size of a grid container in one axis, as far as it is known before its tracks are.
#[derive(Clone, Copy)]
struct AxisSpace {
    size: Option<f32>,
    /// The limits of a size that is not known.
    min: f32,
    max: f32,
    gap: f32,
}

impl AxisSpace {
    fn new(s: &ComputedValues, rows: bool, size: Option<f32>, edges: f32) -> Self {
        let (min, max, gap) = if rows {
            (s.min_height, s.max_height, s.row_gap)
        } else {
            (s.min_width, s.max_width, s.column_gap)
        };
        Self {
            size,
            min: resolve_size(min, None).map_or(0., |min| content_size(min, s, edges)),
            max: content_size(resolve_max(max, None), s, edges),
            gap: gap.resolve(size).unwrap_or_default(),
        }
    }
}

pub(super) fn empty_grid_extent(b: &crate::LayoutBox, rows: bool) -> f32 {
    if !b.uses_grid_layout() {
        return 0.;
    }
    let s = &b.style;
    if s.grid_flow.lanes && s.grid_flow.column != rows {
        return 0.;
    }
    let (template, areas) = if rows {
        (&s.grid_rows, s.grid_areas.rows)
    } else {
        (&s.grid_columns, s.grid_areas.columns)
    };
    let (p, e) = (padding(s, 0.), border(s));
    let edges = if rows {
        p.vertical() + e.vertical()
    } else {
        p.horizontal() + e.horizontal()
    };
    let space = AxisSpace::new(s, rows, None, edges);
    // Without items every track of `auto-fit` collapses.
    let template = match &template.auto_repeat {
        Some(repeat) if repeat.fit => template.repeated(0),
        _ => fill(template, space, &[]),
    };
    let mut axis = Axis::new(
        &template.sizes,
        &[],
        0,
        template.sizes.len().max(areas),
        space.gap,
        None,
    );
    axis.size(&mut [], TrackSizing::MaxContent);
    axis.finish(A::Start)
}

// Fold items with the same placement before visiting their candidate windows.
// Retain the order in which each placement first occurs.
#[derive(Default)]
struct LaneContributions {
    groups: HashMap<Slot, usize>,
    sizes: Vec<Contribution>,
}

impl LaneContributions {
    fn add(&mut self, slot: Slot, minimum: f32, min_content: f32, max_content: f32) {
        let index = *self.groups.entry(slot).or_insert(self.sizes.len());
        if let Some((_, min, content, max)) = self.sizes.get_mut(index) {
            *min = min.max(minimum);
            *content = content.max(min_content);
            *max = max.max(max_content);
        } else {
            self.sizes.push((slot, minimum, min_content, max_content));
        }
    }

    fn expand(self, count: usize) -> impl Iterator<Item = Contribution> {
        self.sizes.into_iter().flat_map(move |(slot, minimum, min, max)| {
            contributions(slot, count).map(move |slot| (slot, minimum, min, max))
        })
    }
}

impl Axis {
    // Reversed placement starts scrolling at the last track. Only the
    // overflowing part moves before the origin. Line numbers never move.
    fn reverse_overflow(&mut self, alignment: A) {
        if matches!(alignment, A::Normal | A::Stretch | A::FlexStart)
            && let (Some(basis), Some(&last), Some(&size)) = (self.basis, self.offsets.last(), self.sizes.last())
        {
            let shift = basis - (last + size);
            if shift < 0. {
                for offset in &mut self.offsets {
                    *offset += shift;
                }
            }
        }
    }

    fn slice(&self, lines: Lines, slot: Slot, reverse: bool, gap: Option<f32>, edges: (f32, f32)) -> Inherited {
        let gap = gap.unwrap_or(self.gap);
        // Centre each new gutter on the parent gutter. Outer edges
        // instead absorb the subgrid's margin, border and padding.
        let delta = (gap - self.gap) * 0.5;
        let mut tracks = Vec::with_capacity(slot.span);
        for j in 0..slot.span {
            let i = slot.range().start + if reverse { slot.span - 1 - j } else { j };
            let start = if j == 0 { edges.0 } else { delta };
            let end = if j + 1 == slot.span { edges.1 } else { delta };
            tracks.push(if self.offsets.is_empty() && !self.tracks[i].is_fixed() {
                GridTrack::AUTO
            } else {
                // The two edges can cross when the gutter is wider
                // than the tracks. Clamping here would move later lines.
                GridTrack::px(self.sizes[i] - start - end)
            });
        }
        Inherited { lines, tracks, gap }
    }
}

// Both placement and the scroll origin follow the same logical axes.
pub(crate) fn reversed_axes(style: &ComputedValues) -> (bool, bool) {
    let d = style.grid_lanes_direction;
    if !style.grid_flow.lanes {
        (false, false)
    } else if style.grid_flow.column {
        (d.fill_reverse, d.track_reverse)
    } else {
        (d.track_reverse, d.fill_reverse)
    }
}

fn flow_alignment(align: A, reverse: bool) -> A {
    match align {
        A::FlowStart | A::FlowEnd if (align == A::FlowEnd) ^ reverse => A::End,
        A::FlowStart | A::FlowEnd => A::Start,
        A::FlexEnd if reverse => A::Start,
        A::SafeFlexStart if reverse => A::SafeEnd,
        A::SafeFlexEnd if reverse => A::Start,
        _ => align,
    }
}

fn inline_alignment(align: A, axes: GridAxes) -> A {
    if axes.vertical() && matches!(align, A::Left | A::Right | A::SafeLeft | A::SafeRight) {
        A::Start
    } else {
        align
    }
}

// A positioned grid can be the containing block through several static
// wrappers. Stop at the next containing block, including a transform.
fn absolute_descendants(children: &[Fragment], visit: &mut impl FnMut(BoxId, &ComputedValues)) {
    for child in children {
        match child {
            Fragment::Line(line) => absolute_descendants(&line.children, visit),
            Fragment::Box(b) => match b.kind {
                FragmentKind::Placeholder(id)
                | FragmentKind::GridPlaceholder(id, ..)
                | FragmentKind::FlexPlaceholder(id, ..)
                    if b.style.position == Position::Absolute =>
                {
                    visit(id, &b.style)
                }
                _ if b.style.position == Position::Static && !crate::positioned::holds_fixed(b) => {
                    absolute_descendants(&b.children, visit);
                }
                _ => {}
            },
            Fragment::Text(_) => {}
        }
    }
}

fn block_alignment(align: A, axes: GridAxes, item: &ComputedValues) -> A {
    if !axes.vertical() {
        return align;
    }
    let reversed = if item.writing_mode == WritingMode::HorizontalTb {
        item.direction == Direction::Rtl
    } else {
        GridAxes(item.writing_mode).reversed()
    };
    if reversed == axes.reversed() {
        align
    } else {
        match align {
            A::SelfStart => A::End,
            A::SelfEnd | A::SafeSelfEnd => A::Start,
            A::Baseline if item.writing_mode != WritingMode::HorizontalTb => A::End,
            A::LastBaseline if item.writing_mode != WritingMode::HorizontalTb => A::Start,
            _ => align,
        }
    }
}

pub(crate) fn offset(align: A, free: f32) -> f32 {
    flex::distribute(align, free, 1, false, false).0
}

// Collapse unused auto-fit tracks and their gutters after resolving
// explicit lines. In lanes, reserve the leading automatic spans before
// choosing their final positions from the running sizes.
fn collapse_empty(
    tracks: &GridTracks,
    lines: &mut Lines,
    items: &mut [Item],
    before: usize,
    count: &mut usize,
    axis: fn(&mut Item) -> &mut Slot,
) -> Option<(GridTracks, Vec<usize>)> {
    let repeat = tracks.auto_repeat.as_ref().filter(|repeat| repeat.fit)?.tracks.clone();
    let mut used = vec![false; *count];
    let mut automatic = 0;
    for i in items.iter_mut().filter(|i| i.fragment.is_none()) {
        let slot = axis(i);
        if slot.start.is_some() {
            used[slot.range()].fill(true);
        } else {
            automatic = (automatic + slot.span).min(*count);
        }
    }
    used[..automatic].fill(true);
    let mut removed = vec![0; *count + 1];
    for (j, occupied) in used.iter().enumerate() {
        removed[j + 1] = removed[j] + usize::from(!occupied && j >= before && repeat.contains(&(j - before)));
    }
    if removed[*count] == 0 {
        return None;
    }
    // Placement used the original line numbers. Subgrids will inherit
    // names using the compacted slots, so map their boundaries too.
    let remap = |line: usize| line - removed[line.saturating_sub(ORIGIN - before).min(*count)];
    for positions in lines.names.values_mut() {
        for line in positions {
            line.index = remap(line.index);
        }
    }
    lines.sort_names();
    for (_, range) in &mut lines.areas {
        *range = remap(range.start)..remap(range.end);
    }
    lines.count = remap(ORIGIN + lines.count) - ORIGIN;
    for i in items.iter_mut() {
        if i.fragment.is_some() {
            // Positioned items retain raw line numbers until static_area.
            // Map both edges without letting them keep empty tracks alive.
            axis(i).remap_lines(remap);
        } else if let Some(start) = &mut axis(i).start {
            *start -= removed[*start];
        }
    }
    *count -= removed[*count];
    let mut fitted = tracks.clone();
    fitted.sizes = tracks
        .sizes
        .iter()
        .enumerate()
        .filter(|(j, _)| !repeat.contains(j) || used.get(before + j).copied().unwrap_or(true))
        .map(|(_, t)| *t)
        .collect();
    Some((fitted, removed))
}

/// The lines between which `auto-fit` collapsed tracks, in the tracks that are left.
fn collapsed_lines(removed: &[usize]) -> Vec<usize> {
    let lines = removed.windows(2).enumerate();
    lines
        .filter(|(_, pair)| pair[0] != pair[1])
        .map(|(track, pair)| track - pair[0])
        .collect()
}

/// The sizes and names of one axis for [`UsedTracks`]. `removed` counts the tracks of the
/// template that `auto-fit` collapsed before each line.
fn used_tracks(template: &GridTracks, axis: &Axis, before: usize, removed: Option<&[usize]>) -> UsedTracks {
    let sizes = match removed {
        None => axis.sizes.clone(),
        Some(removed) => removed
            .windows(2)
            .enumerate()
            .map(|(j, lines)| {
                if lines[0] == lines[1] {
                    axis.sizes[j - lines[0]]
                } else {
                    0.
                }
            })
            .collect(),
    };
    UsedTracks {
        sizes,
        names: template
            .names
            .iter()
            .map(|(line, name)| (line + before, name.clone()))
            .collect(),
        subgrid: None,
    }
}

struct Placement {
    items: Vec<Item>,
    left: usize,
    top: usize,
    cols: usize,
    rows: usize,
}

impl Layout<'_> {
    fn grid_edges(&self, id: BoxId, basis: f32, axes: GridAxes) -> (Edges, Edges) {
        let (padding, border) = self.table_edges(id, basis);
        (axes.edges(padding), axes.edges(border))
    }

    fn grid_item(
        &mut self,
        id: BoxId,
        area: ContainingBlock,
        inline: Option<f32>,
        block: Option<f32>,
        axes: GridAxes,
    ) -> BoxFragment {
        if !axes.vertical() {
            return self.sized_atomic(id, area, inline, block, HeightBasis::Normal);
        }
        let child = self.tree.get(id);
        let orthogonal = child.style.writing_mode == WritingMode::HorizontalTb;
        let width = area
            .height
            .unwrap_or_else(|| if orthogonal { self.intrinsic_widths(id).1 } else { 0. });
        let cb = ContainingBlock {
            width,
            height: Some(area.width),
        };
        let mut fragment = if !orthogonal
            && !matches!(child.kind, BoxKind::Replaced(_))
            && !uses_flex_layout(&child.style)
            && !vertical::horizontal_control_contents(self.tree, child)
        {
            self.vertical_box(
                id,
                cb,
                InlineSize::Item {
                    margin_basis: area.width,
                    block_basis: area.height,
                    width: block,
                    height: inline,
                },
            )
        } else {
            self.sized_atomic_with_margin_basis(id, cb, block, inline, HeightBasis::Normal, area.width)
        };
        axes.measure(&mut fragment);
        fragment
    }

    fn grid_item_intrinsic_inline(
        &mut self,
        id: BoxId,
        block_basis: Option<f32>,
        align: A,
        axes: GridAxes,
    ) -> (f32, f32) {
        if !axes.vertical() {
            return self.grid_intrinsic_widths(id, block_basis, align);
        }
        let child = self.tree.get(id);
        if child.style.writing_mode != WritingMode::HorizontalTb {
            let style = &child.style;
            let (padding, border) = self.table_edges(id, 0.);
            let margin = margins_auto_zero(style, 0.);
            let block_edges = padding.horizontal() + border.horizontal();
            let block = resolve_size(style.width, block_basis)
                .map(|width| content_size(width, style, block_edges))
                .or_else(|| {
                    block_basis
                        .filter(|_| style.width.is_auto() && (stretches(child, align) || percentage_size(style.height)))
                        .map(|width| (width - block_edges - margin.horizontal()).max(0.))
                });
            let inline_edges = padding.vertical() + border.vertical();
            let (specified, min, max) = block_heights(style, None, inline_edges);
            if specified.is_none()
                && let Some(height) = block.and_then(|block| ratio_size(style, block, block_edges, inline_edges, false))
            {
                let height = clamp(height, min, max) + inline_edges + margin.vertical();
                return (height, height);
            }
            return self.vertical_intrinsic_inline(id);
        }
        if matches!(child.kind, BoxKind::Replaced(_)) {
            return self.vertical_intrinsic_inline(id);
        }
        let (padding, border) = self.table_edges(id, 0.);
        let forced_width = block_basis
            .filter(|_| child.style.width.is_auto() && stretches(child, align))
            .map(|width| {
                let margins = margins_auto_zero(&child.style, 0.);
                (width - padding.horizontal() - border.horizontal() - margins.horizontal()).max(0.)
            });
        let width = block_basis.unwrap_or_else(|| self.intrinsic_widths(id).1);
        let cb = ContainingBlock { width, height: None };
        let height = self
            .sized_atomic_with_margin_basis(id, cb, forced_width, None, HeightBasis::Normal, 0.)
            .margin_box()
            .height;
        (height, height)
    }

    // A definite row gives orthogonal text its wrapping length before
    // column sizing. Include the baseline shim in both intrinsic sizes,
    // using the same group and edge as final placement.
    fn measure_orthogonal_columns(
        &mut self,
        items: &[Item],
        s: &ComputedValues,
        columns: &Axis,
        rows: &Axis,
        lanes: bool,
    ) -> HashMap<BoxId, ColumnMeasure> {
        let mut groups = HashMap::new();
        let mut measured = Vec::new();
        let axes = GridAxes(s.writing_mode);
        for i in items.iter().filter(|i| i.fragment.is_none()) {
            let child = self.tree.get(i.id);
            let t = &child.style;
            let self_align = if t.justify_self == A::Auto {
                s.justify_items
            } else {
                t.justify_self
            };
            let orthogonal = GridAxes(t.writing_mode).vertical() != axes.vertical();
            let justify = if orthogonal && !s.grid_flow.lanes {
                content_baseline(child, self_align, s.direction == Direction::Rtl).unwrap_or(self_align)
            } else {
                self_align
            };
            if !matches!(justify, A::Baseline | A::LastBaseline) {
                continue;
            }
            let logical = axes.style(t);
            let t = &logical;
            if t.margin_left.is_auto() || t.margin_right.is_auto() {
                continue;
            }
            // Only reuse a measurement that is independent of the
            // as-yet-unknown column width.
            if [t.margin_left, t.margin_right].into_iter().any(percentage_size)
                || ([t.width, t.min_width].into_iter().any(percentage_size) || percentage_max(t.max_width))
                    && (i.col.start.is_none() || columns.fixed_extent(i.col).is_none())
            {
                continue;
            }
            let height = if lanes { rows.basis } else { rows.fixed_extent(i.row) };
            let (p, b) = self.grid_edges(i.id, 0., axes);
            let m = margins_auto_zero(t, 0.);
            let align = if t.align_self == A::Auto {
                s.align_items
            } else {
                t.align_self
            };
            let (specified, min, max) = block_heights(t, height, p.vertical() + b.vertical());
            if (orthogonal || axes.vertical())
                && (!axes.vertical() && !matches!(t.writing_mode, WritingMode::VerticalLr | WritingMode::VerticalRl)
                    || !matches!(child.kind, BoxKind::Block | BoxKind::InlineBlock)
                    || !matches!(t.display, Display::Block | Display::FlowRoot | Display::InlineBlock)
                    // A definite row also fixes the available inline size
                    // of nested atomic inlines in an orthogonal column.
                    || !child.children.iter().all(|&id| match self.tree.get(id).kind {
                        BoxKind::Text(_) | BoxKind::LineBreak => true,
                        BoxKind::InlineBlock => orthogonal && !axes.vertical() && height.is_some(),
                        _ => false,
                    })
                    || t.aspect_ratio.is_some()
                    || [t.width, t.min_width, t.margin_top, t.margin_bottom]
                        .into_iter()
                        .any(percentage_size)
                    || percentage_max(t.max_width)
                    || [t.padding_left, t.padding_right, t.padding_top, t.padding_bottom]
                        .into_iter()
                        .any(|p| !matches!(p, ComputedLength::Px(_)))
                    || height.is_none()
                        && (percentage_height(t)
                            || rows.basis.is_some() && t.height.is_auto() && stretches(child, align)))
            {
                continue;
            }
            let fragment = if axes.vertical() {
                // Use the outer inline contribution for the baseline shim.
                // Lay the item out again at the final track size.
                let width = self.grid_item_intrinsic_inline(i.id, height, align, axes).1;
                self.grid_item(i.id, ContainingBlock { width, height }, None, None, axes)
            } else if orthogonal {
                // CSS Grid 3 §6.2 and CSS Sizing 3 §5.1: measure the
                // grid-axis baseline at the item's used size. A vertical
                // item's intrinsic height is its own inline-size keyword.
                let inline = if matches!(t.height, ComputedLengthOrAuto::Intrinsic(_))
                    || matches!(t.min_height, ComputedLengthOrAuto::Intrinsic(_))
                    || matches!(t.max_height, ComputedLengthOrNone::Intrinsic(_))
                {
                    None
                } else {
                    let extras = p.vertical() + b.vertical() + m.vertical();
                    let inline = specified.unwrap_or_else(|| {
                        if let Some(height) = height {
                            let available = (height - extras).max(0.);
                            if stretches(child, align) && !t.margin_top.is_auto() && !t.margin_bottom.is_auto() {
                                return available;
                            }
                            let (min, max) = self.vertical_intrinsic_inline(i.id);
                            return clamp(available, (min - extras).max(0.), (max - extras).max(0.));
                        }
                        (self.vertical_intrinsic_inline(i.id).1 - extras).max(0.)
                    });
                    Some(clamp(inline, min, max))
                };
                self.vertical_box(
                    i.id,
                    ContainingBlock { width: 0., height },
                    InlineSize::Item {
                        margin_basis: 0.,
                        block_basis: None,
                        width: None,
                        height: inline,
                    },
                )
            } else {
                // A synthesized baseline uses the margin and border edge. Its
                // distance does not depend on the horizontal item's content size.
                let edges = p.horizontal() + b.horizontal();
                let width = clamp(
                    resolve_size(t.width, None).map_or(0., |w| content_size(w, t, edges)),
                    content_size(resolve_size(t.min_width, None).unwrap_or_default(), t, edges),
                    content_size(resolve_max(t.max_width, None), t, edges),
                );
                BoxFragment {
                    kind: FragmentKind::InlineBlock,
                    node: child.node,
                    style: t.clone(),
                    content: Rect::new(m.left + b.left + p.left, m.top + b.top + p.top, width, 0.),
                    padding: p,
                    border: b,
                    margin: m,
                    children: Default::default(),
                    image: None,
                    scrollable_overflow: None,
                    scroll_offset: (0., 0.),
                    scroll_origin: (0., 0.),
                    border_gap: None,
                    flex_baselines: [None; 2],
                }
            };
            for slot in contributions(i.col, columns.sizes.len()) {
                if let Some((key, distance)) = item_baseline(
                    &fragment,
                    BaselineAxis::Column,
                    justify,
                    slot,
                    s.direction == Direction::Rtl,
                    axes,
                ) {
                    add_baseline(
                        &mut groups,
                        key,
                        distance,
                        anchors_baseline(self_align, justify, stretches_inline(child, self_align)),
                    );
                }
            }
            measured.push((i.id, fragment, i.col, justify, orthogonal && !axes.vertical()));
        }
        measured
            .into_iter()
            .filter_map(|(id, fragment, slot, justify, reuse)| {
                let shim = contributions(slot, columns.sizes.len())
                    .filter_map(|slot| {
                        let (key, distance) = item_baseline(
                            &fragment,
                            BaselineAxis::Column,
                            justify,
                            slot,
                            s.direction == Direction::Rtl,
                            axes,
                        )?;
                        let group = groups[&key];
                        group.anchored.then_some(group.distance - distance)
                    })
                    .reduce(f32::max)?;
                Some((
                    id,
                    ColumnMeasure {
                        fragment: reuse.then_some(fragment),
                        shim,
                    },
                ))
            })
            .collect()
    }

    /// The min-content and max-content widths of a grid with columns of its own: the sum of its
    /// tracks as sized under each constraint (css-grid-2 §12.1).
    pub(super) fn intrinsic_track_widths(&mut self, id: BoxId) -> Option<(f32, f32)> {
        let tree = self.tree;
        let b = tree.get(id);
        let axes = GridAxes(b.style.writing_mode);
        let logical = axes.style(&b.style);
        let style = &logical;
        let lanes = style.grid_flow.lanes;
        if !b.uses_grid_layout() || style.grid_columns.subgrid && !axes.vertical() {
            return None;
        }
        if lanes && style.grid_flow.column {
            return self.stack_widths(id);
        }
        let (p, e) = self.grid_edges(id, 0., axes);
        let (height, lower, upper) = block_heights(style, None, p.vertical() + e.vertical());
        let height = height.map(|height| clamp(height, lower, upper));
        let mut across = AxisSpace::new(style, false, None, p.horizontal() + e.horizontal());
        let height_basis = self.intrinsic_row_heights.get(&id).copied().flatten();
        if lane_repeat_transfers_min_height(style)
            && let Some(min) = transferred_minimum(style, height_basis, p, e)
        {
            // CSS Sizing 4 §4.4 transfers the block minimum through the ratio.
            // CSS Grid 2 §7.2.3.2 then uses the smallest repeat count that meets it.
            across.min = across.min.max(min);
        }
        let down = AxisSpace::new(style, true, height, p.vertical() + e.vertical());
        let columns_template = self.repeat_template(b, across, 0., false);
        let rows_template = self.repeat_template(b, down, 0., true);
        let mut columns = Lines::new(&columns_template, style, true);
        let inherited_rows = self
            .subgrid
            .as_ref()
            .filter(|(target, _)| axes.vertical() && *target == id)
            .and_then(|(_, subgrid)| subgrid.rows.as_ref());
        let (rows, inherited) = if let Some(rows) = inherited_rows {
            (Rc::new(rows.lines.clone()), true)
        } else {
            self.rows_for_widths(id, &rows_template)
        };
        let inherited_axis =
            inherited_rows.map(|rows| Axis::new(&rows.tracks, &[], 0, rows.lines.count, rows.gap, height));
        let mut placement = self.grid_placement(b, &columns, &rows, false, inherited, lanes);
        let fitted = collapse_empty(
            &columns_template,
            &mut columns,
            &mut placement.items,
            placement.left,
            &mut placement.cols,
            |i| &mut i.col,
        );
        let (columns_template, removed) = fitted.unwrap_or((columns_template, Vec::new()));
        let mut min = Axis::new(
            &columns_template.sizes,
            &style.grid_auto_columns.sizes,
            placement.left,
            placement.cols,
            across.gap,
            None,
        );
        min.collapsed = collapsed_lines(&removed);
        let y = inherited_axis
            .unwrap_or_else(|| {
                Axis::new(
                    &rows_template.sizes,
                    &style.grid_auto_rows.sizes,
                    placement.top,
                    placement.rows,
                    down.gap,
                    height,
                )
            })
            .settled(style.align_content);
        let parent = ParentAxis {
            lines: &columns,
            before: placement.left,
            gap: across.gap,
            rows: false,
            axes,
            direction: axes.direction(style.direction),
        };
        let measured = self.measure_orthogonal_columns(&placement.items, style, &min, &y, lanes);
        let mut sizes = Vec::new();
        for item in placement.items.iter().filter(|item| item.fragment.is_none()) {
            let child = tree.get(item.id);
            let measure = measured.get(&item.id);
            let across = (!lanes).then_some(Across {
                parent: ParentAxis {
                    lines: &rows,
                    before: placement.top,
                    gap: y.gap,
                    rows: true,
                    ..parent
                },
                axis: &y,
                align: style.align_items,
                slot: item.row,
            });
            if let Some(width) = measure.and_then(ColumnMeasure::width) {
                sizes.push((item.col, width, width, width));
            } else if let Some(projected) = self.subgrid_contributions(item.id, item.col, parent, across, 0.) {
                let mut possible = Vec::new();
                append_lane_contributions(&mut possible, projected, item.col, placement.cols, &mut self.budget);
                sizes.extend(possible.into_iter().map(|(slot, min, max)| (slot, min, min, max)));
            } else {
                let align = if child.style.align_self == A::Auto {
                    style.align_items
                } else {
                    child.style.align_self
                };
                let (small, large) = if axes.vertical()
                    && inherited
                    && vertical::vertical_grid(child)
                    && child.style.grid_rows.subgrid
                    && y.fixed_extent(item.row).is_some()
                {
                    let local_axes = GridAxes(child.style.writing_mode);
                    let reverse = local_axes.reversed() != axes.reversed();
                    let lines = rows.inherit(item.row, placement.top, reverse, &child.style, false, &mut self.budget);
                    let (padding, border) = self.grid_edges(item.id, 0., local_axes);
                    let margin = margins_auto_zero(&local_axes.style(&child.style), 0.);
                    let edges = (
                        padding.top + border.top + margin.top,
                        padding.bottom + border.bottom + margin.bottom,
                    );
                    let gap = child.style.row_gap.resolve(y.fixed_extent(item.row));
                    let rows = y.slice(lines, item.row, reverse, gap, edges);
                    let saved = self.subgrid.replace((
                        item.id,
                        Subgrid {
                            rows: Some(rows),
                            ..Subgrid::default()
                        },
                    ));
                    let sizes = self.vertical_intrinsic_inline(item.id);
                    self.subgrid = saved;
                    sizes
                } else if lanes && !axes.vertical() {
                    self.lane_item_widths(item.id, height)
                } else {
                    self.item_contributions(item.id, across, align, axes)
                };
                let shim = measure.map_or(0., |m| m.shim);
                for slot in contributions(item.col, placement.cols) {
                    let minimum = self.column_minimum(item.id, slot, &min, small, axes);
                    sizes.push((slot, minimum + shim, small + shim, large + shim));
                }
            }
        }
        if lanes {
            self.preset_lane_subgrids(&placement.items, &mut min, &columns, placement.left, true, axes);
        }
        let mut max = min.clone();
        min.size(&mut sizes, TrackSizing::MinContent);
        max.size(&mut sizes, TrackSizing::MaxContent);
        Some((min.finish(A::Start), max.finish(A::Start)))
    }

    /// The widths of lanes that are rows: how far the items stack at their own min-content and
    /// max-content widths.
    fn stack_widths(&mut self, id: BoxId) -> Option<(f32, f32)> {
        let b = self.tree.get(id);
        let axes = GridAxes(b.style.writing_mode);
        let logical = axes.style(&b.style);
        let s = &logical;
        let (p, e) = self.grid_edges(id, 0., axes);
        let edges = p.vertical() + e.vertical();
        let containing_height = if axes.vertical() {
            None
        } else {
            self.intrinsic_row_heights.get(&id).copied().flatten()
        };
        let (height, lower, upper) = block_heights(s, containing_height, edges);
        let height = height.map(|height| clamp(height, lower, upper));
        let down = AxisSpace::new(s, true, height, edges);
        let template = self.repeat_template(b, down, 0., true);
        let inherited_rows = self
            .subgrid
            .as_ref()
            .filter(|(target, _)| axes.vertical() && *target == id)
            .and_then(|(_, subgrid)| subgrid.rows.as_ref());
        let (rows, inherited) = if let Some(rows) = inherited_rows {
            (Rc::new(rows.lines.clone()), true)
        } else {
            self.rows_for_widths(id, &template)
        };
        let inherited_axis =
            inherited_rows.map(|rows| Axis::new(&rows.tracks, &[], 0, rows.lines.count, rows.gap, height));
        let placement = self.grid_placement(b, &Lines::default(), &rows, false, inherited, true);
        let inherited_tracks = inherited_axis.is_some();
        let y = inherited_axis.unwrap_or_else(|| {
            Axis::new(
                &template.sizes,
                &s.grid_auto_rows.sizes,
                placement.top,
                placement.rows,
                down.gap,
                height,
            )
        });
        let tolerance = match s.fit_tolerance {
            FitTolerance::Normal => s.font_size,
            FitTolerance::Infinite => f32::INFINITY,
            FitTolerance::Length(length) => {
                // CSS Grid 3 §4.2: percentages use the grid-axis content
                // size. During shrink-to-fit, fixed rows can establish this
                // size even when the preferred block size is auto.
                let all = Slot {
                    start: Some(0),
                    span: placement.rows,
                };
                let basis = height.or_else(|| y.fixed_extent(all).map(|size| clamp(size, lower, upper)));
                length.resolve(basis).max(0.)
            }
        };
        let gap = s.column_gap.resolve(None).unwrap_or_default();
        let mut stacks = [(); 2].map(|()| (vec![0f32; placement.rows], 0, 0f32));
        for item in placement.items.iter().filter(|item| item.fragment.is_none()) {
            let fixed = item.row.start.and_then(|_| y.fixed_extent(item.row));
            let align = if self.tree.get(item.id).style.align_self == A::Auto {
                s.align_items
            } else {
                self.tree.get(item.id).style.align_self
            };
            let sizes = (!inherited_tracks).then(|| self.grid_item_intrinsic_inline(item.id, fixed, align, axes));
            for (index, (ends, cursor, extent)) in stacks.iter_mut().enumerate() {
                let mut row = item.row;
                let start = pack(&mut row, ends, s.grid_lanes_direction.track_reverse, cursor, tolerance);
                let (min, max) = sizes
                    .unwrap_or_else(|| self.grid_item_intrinsic_in_lane_row(item.id, (&y, &rows, row), align, axes));
                let end = start + if index == 0 { min } else { max };
                ends[row.range()].fill(end + gap);
                *extent = extent.max(end);
            }
        }
        let [(.., min), (.., max)] = stacks;
        Some((min, max))
    }

    fn grid_item_intrinsic_in_lane_row(
        &mut self,
        id: BoxId,
        (axis, lines, row): (&Axis, &Lines, Slot),
        align: A,
        axes: GridAxes,
    ) -> (f32, f32) {
        let child = self.tree.get(id);
        let style = &child.style;
        let block = axis.fixed_extent(row);
        if block.is_none()
            || style.writing_mode != WritingMode::HorizontalTb
            || !child.uses_grid_layout()
            || !style.grid_columns.subgrid
        {
            return self.grid_item_intrinsic_inline(id, block, align, axes);
        }
        let reverse = axes.reversed() != (style.direction == Direction::Rtl);
        let lines = lines.inherit(row, 0, reverse, style, true, &mut self.budget);
        let (padding, border) = self.table_edges(id, 0.);
        let margin = margins_auto_zero(style, 0.);
        let edges = (
            padding.left + border.left + margin.left,
            padding.right + border.right + margin.right,
        );
        let edges = if style.direction == Direction::Rtl {
            (edges.1, edges.0)
        } else {
            edges
        };
        let gap = style
            .column_gap
            .resolve(block.map(|width| (width - edges.0 - edges.1).max(0.)));
        let columns = Some(axis.slice(lines, row, reverse, gap, edges));
        let saved = self.subgrid.replace((
            id,
            Subgrid {
                columns,
                ..Subgrid::default()
            },
        ));
        let sizes = self.grid_item_intrinsic_inline(id, block, A::Stretch, axes);
        self.subgrid = saved;
        sizes
    }

    /// An item's minimum contribution to columns, from its min-content contribution.
    fn column_minimum(&self, id: BoxId, slot: Slot, x: &Axis, content: f32, axes: GridAxes) -> f32 {
        let logical = axes.style(&self.tree.get(id).style);
        let t = &logical;
        let (p, b) = self.grid_edges(id, 0., axes);
        let edges = p.horizontal() + b.horizontal();
        // Test each candidate span as if the item occupied it. A single
        // flexible track can retain its auto minimum at every candidate.
        let zero_auto = t.overflow_x.scrolls() || slot.span > 1 && x.is_flexible(slot);
        minimum_contribution(
            t,
            [t.width, t.min_width],
            zero_auto,
            (edges, margins_auto_zero(t, 0.).horizontal()),
            content,
            x.fixed_maximum(slot),
        )
    }

    // Estimate an intrinsic repeat before resolving negative lines and
    // implicit tracks. A spanning contribution excludes fixed tracks and gaps.
    fn content_repeat_sizes(
        &mut self,
        b: &crate::LayoutBox,
        tracks: &GridTracks,
        range: std::ops::Range<usize>,
        space: AxisSpace,
        width: f32,
        rows: bool,
    ) -> Vec<f32> {
        let lines = Lines::new(tracks, &b.style, !rows);
        let axes = GridAxes(b.style.writing_mode);
        let tree = self.tree;
        let children = b
            .children
            .iter()
            .copied()
            .filter(|&id| !tree.get(id).style.position.is_absolute());
        let slot_of = |lines: &Lines, style: &ComputedValues| {
            if rows {
                lines.slot(&style.grid_row_start, &style.grid_row_end)
            } else {
                lines.slot(&style.grid_column_start, &style.grid_column_end)
            }
        };
        let pattern = &tracks.sizes[range.clone()];
        let longest = children
            .clone()
            .map(|id| {
                let slot = slot_of(&lines, &self.tree.get(id).style);
                slot.span
                    .max(slot.range().end.saturating_sub(ORIGIN).min(MAX_GRID_TRACKS))
            })
            .max()
            .unwrap_or(1);
        // Include all starting phases of the longest span and both edges
        // of the pattern, where items can also cross the fixed tracks.
        let repeated = (longest + pattern.len() - 1).next_multiple_of(pattern.len());
        let tracks = tracks.repeated((repeated / pattern.len()).min(MAX_GRID_TRACKS / pattern.len()));
        let repeated = tracks.auto_repeat.as_ref().map_or(0, |repeat| repeat.tracks.len());
        let template = &tracks.sizes;
        let lines = Lines::new(&tracks, &b.style, !rows);
        let mut axis = Axis::new(template, &[], 0, template.len(), space.gap, space.size);
        let mut groups = LaneContributions::default();
        for id in children {
            let mut slot = slot_of(&lines, &self.tree.get(id).style);
            if let Some(start) = slot.start {
                let start = start.saturating_sub(ORIGIN);
                if slot.range().end <= ORIGIN || start >= template.len() {
                    continue;
                }
                slot.span = (slot.range().end - ORIGIN).min(template.len()) - start;
                slot.start = Some(start);
            }
            let windows = if slot.start.is_some() {
                1
            } else {
                template.len() - slot.span + 1
            };
            if !self.budget.take(windows * slot.span, 0) {
                break;
            }
            let parent = ParentAxis {
                lines: &lines,
                before: 0,
                gap: space.gap,
                rows,
                axes,
                direction: axes.direction(b.style.direction),
            };
            // The items of a subgrid count, not its own size.
            let first = Slot {
                start: Some(slot.range().start),
                ..slot
            };
            if let Some(projected) = self.subgrid_contributions(id, first, parent, None, width) {
                for (inner, min, max) in projected {
                    let start = slot.start.and(inner.start);
                    groups.add(Slot { start, ..inner }, min, min, max);
                }
                continue;
            }
            let (min, max) = if rows {
                let area = ContainingBlock { width, height: None };
                let height = self.grid_item(id, area, None, None, axes).margin_box().height;
                (height, height)
            } else if axes.vertical() {
                self.grid_item_intrinsic_inline(id, None, b.style.align_items, axes)
            } else {
                self.outer_intrinsic_widths(id)
            };
            groups.add(slot, min, min, max);
        }
        let mut sizes: Vec<_> = groups.expand(template.len()).collect();
        axis.size(&mut sizes, TrackSizing::MaxContent);
        let mut cycle = vec![0f32; pattern.len()];
        for (i, &size) in axis.sizes[range.start..range.start + repeated].iter().enumerate() {
            let phase = i % pattern.len();
            cycle[phase] = cycle[phase].max(size);
        }
        cycle
    }

    /// The template of an axis as [`fill`] repeats it. `width` is that of the grid area for rows.
    fn repeat_template(&mut self, b: &crate::LayoutBox, space: AxisSpace, width: f32, rows: bool) -> GridTracks {
        let tracks = if rows {
            &b.style.grid_rows
        } else {
            &b.style.grid_columns
        };
        let Some(repeat) = &tracks.auto_repeat else {
            return tracks.clone();
        };
        let range = repeat.tracks.clone();
        let sized = |track: &GridTrack| Track::new(*track, Some(0.)).length().is_some();
        let content = if tracks.sizes[range.clone()].iter().all(sized) {
            Vec::new()
        } else {
            // What this grid inherits may still wait there, and the grids in it must not take it.
            let inherited = self.subgrid.take();
            let sizes = self.content_repeat_sizes(b, tracks, range, space, width, rows);
            self.subgrid = inherited;
            sizes
        };
        fill(tracks, space, &content)
    }

    /// Whether items are packed into lanes. Without a choice of lanes the ordinary grid does the
    /// same, and passes contributions on to a parent.
    fn packs_lanes(&self, id: BoxId, b: &crate::LayoutBox) -> bool {
        let s = &b.style;
        if !s.grid_flow.lanes {
            return false;
        }
        let items = || {
            b.children
                .iter()
                .map(|&id| &self.tree.get(id).style)
                .filter(|t| !t.position.is_absolute())
        };
        let rows = s.grid_flow.column;
        let tracks = if rows { &s.grid_rows } else { &s.grid_columns };
        let implicit = if rows { &s.grid_auto_rows } else { &s.grid_auto_columns };
        let content_sizing = any_content_track(tracks.sizes.iter().chain(implicit.sizes.iter()));
        // A subgrid declaration outside a parent grid has no inherited
        // track list and behaves like an empty standalone template.
        let single_inherited_row = if tracks.subgrid {
            let Some((_, inherited)) = self.subgrid.as_ref().filter(|(target, _)| *target == id) else {
                return false;
            };
            let Some(axis) = (if rows { &inherited.rows } else { &inherited.columns }) else {
                return false;
            };
            rows && axis.tracks.len() == 1
        } else {
            false
        };
        // Even one standalone lane must ignore stack lines and avoid
        // stretching implicit tracks. Inherited rows use parent sizing.
        let grid_single = single_inherited_row
            && !s.grid_lanes_direction.fill_reverse
            && !s.grid_lanes_direction.track_reverse
            && !items().any(|t| margins_auto_zero(t, 0.).horizontal() < 0.);
        if grid_single {
            return false;
        }

        // A sole inheriting item has no competing stack. Grid sizing
        // propagates its intrinsic contributions to the parent tracks.
        let mut children = items();
        let Some(first) = children.next() else {
            // An empty stack still establishes the static position for
            // absolutely positioned children on both reversed axes.
            return s.grid_lanes_direction.fill_reverse || s.grid_lanes_direction.track_reverse;
        };
        let inherits = if rows {
            first.grid_rows.subgrid
        } else {
            first.grid_columns.subgrid
        };
        if inherits && !content_sizing && children.next().is_none() {
            return false;
        }
        rows || content_sizing || !tracks.sizes.contains(&GridTrack::AUTO) || !items().any(|t| t.grid_columns.subgrid)
    }

    fn grid_placement(
        &mut self,
        b: &crate::LayoutBox,
        columns: &Lines,
        row_lines: &Lines,
        fixed_columns: bool,
        fixed_rows: bool,
        lanes: bool,
    ) -> Placement {
        let s = &b.style;
        let mut cols = columns.count;
        let mut rows = row_lines.count;
        let mut items = Vec::new();
        for &id in &b.children {
            if !self.budget.take(1, 0) {
                break;
            }
            let style = &self.tree.get(id).style;
            let col = columns.slot(&style.grid_column_start, &style.grid_column_end);
            let row = row_lines.slot(&style.grid_row_start, &style.grid_row_end);
            let fragment = style.position.is_absolute().then(|| self.placeholder(id, 0., 0.));
            items.push(Item {
                id,
                col,
                row,
                fragment,
                needs_height: false,
                transfers: None,
                shared_orthogonal_baseline: false,
                last_content_baseline: false,
                column_content_offset: 0.,
                subgridded: [false; 2],
            });
        }
        items.sort_by_key(|i| self.tree.get(i.id).style.order);
        for item in items.iter_mut().filter(|i| i.fragment.is_none()) {
            if fixed_columns {
                item.col.clamp(cols, ORIGIN);
            }
            if fixed_rows {
                item.row.clamp(rows, ORIGIN);
            }
        }
        let left = normalize(&mut items, &mut cols, |i| &mut i.col);
        let top = normalize(&mut items, &mut rows, |i| &mut i.row);
        if lanes {
            let horizontal = s.grid_flow.column;
            let count = if horizontal { rows } else { cols };
            let mut within_budget = true;
            items.retain_mut(|item| {
                if item.fragment.is_some() {
                    return true;
                }
                let (lane, stack) = if horizontal {
                    (&mut item.row, &mut item.col)
                } else {
                    (&mut item.col, &mut item.row)
                };
                *stack = Slot {
                    start: Some(0),
                    span: 1,
                };
                // Bound shortest-window searches and intrinsic contributions.
                let work = if lane.start.is_some() {
                    1
                } else {
                    count.saturating_sub(lane.span) + 1
                };
                if lane.range().end > count {
                    return false;
                }
                within_budget = within_budget && self.budget.take(work * lane.span, 0);
                within_budget
            });
            self.pass_row_lines(&items, row_lines, top);
            if horizontal {
                cols = 1;
            } else {
                rows = 1;
            }
            return Placement {
                items,
                left: if horizontal { 0 } else { left },
                top: if horizontal { top } else { 0 },
                cols,
                rows,
            };
        }
        if s.grid_flow.column {
            for i in &mut items {
                std::mem::swap(&mut i.row, &mut i.col)
            }
            place(s.grid_flow.dense, &mut items, &mut rows, &mut cols, &mut self.budget);
            for i in &mut items {
                std::mem::swap(&mut i.row, &mut i.col)
            }
        } else {
            place(s.grid_flow.dense, &mut items, &mut cols, &mut rows, &mut self.budget);
        }
        if fixed_columns {
            cols = columns.count;
        }
        if fixed_rows {
            rows = row_lines.count;
        }
        for item in items.iter_mut().filter(|i| i.fragment.is_none()) {
            if fixed_columns {
                item.col.clamp(cols, 0);
            }
            if fixed_rows {
                item.row.clamp(rows, 0);
            }
        }
        self.pass_row_lines(&items, row_lines, top);
        items.retain(|i| {
            i.fragment.is_some()
                || (i.col.start.is_some()
                    && i.row.start.is_some()
                    && i.col.range().end <= cols
                    && i.row.range().end <= rows)
        });

        Placement {
            items,
            left,
            top,
            cols,
            rows,
        }
    }

    /// Notes the lines each row subgrid gets: its widths depend on where they put its items.
    fn pass_row_lines(&mut self, items: &[Item], lines: &Lines, before: usize) {
        for item in items.iter().filter(|item| item.fragment.is_none()) {
            let style = &self.tree.get(item.id).style;
            if style.grid_rows.subgrid {
                let slot = Slot {
                    start: Some(item.row.range().start),
                    ..item.row
                };
                let lines = lines.inherit(slot, before, false, style, false, &mut self.budget);
                self.row_lines.insert(item.id, Rc::new(lines));
            }
        }
    }

    /// The rows of a grid while its widths are measured, and whether they are those of its parent.
    fn rows_for_widths(&self, id: BoxId, template: &GridTracks) -> (Rc<Lines>, bool) {
        let style = &self.tree.get(id).style;
        let passed = self.row_lines.get(&id).filter(|_| style.grid_rows.subgrid);
        passed.map_or_else(
            || (Rc::new(Lines::new(template, style, false)), false),
            |lines| (lines.clone(), true),
        )
    }

    // An auto-placed subgrid carries its descendants' edge contributions
    // to every possible lane, even when a descendant has an explicit line
    // within the subgrid. Walk the chain once, before sizing the tracks.
    fn lane_subgrid_minimum(
        &mut self,
        items: &[Item],
        lines: &Lines,
        before: usize,
        column: bool,
        gap: f32,
        axes: GridAxes,
    ) -> f32 {
        let inherits = |s: &ComputedValues| {
            GridAxes(s.writing_mode).vertical() == axes.vertical()
                && if column {
                    s.grid_columns.subgrid
                } else {
                    s.grid_rows.subgrid
                }
        };
        let mut pending = Vec::new();
        for i in items.iter().filter(|i| i.fragment.is_none()) {
            let child = self.tree.get(i.id);
            let t = &child.style;
            if !inherits(t) || !child.uses_grid_layout() {
                continue;
            }
            let (slot, start, end) = if column {
                (i.col, &t.grid_column_start, &t.grid_column_end)
            } else {
                (i.row, &t.grid_row_start, &t.grid_row_end)
            };
            if lines.slot(start, end).start.is_none() {
                let local = lines.inherit(slot, before, false, t, column, &mut self.budget);
                pending.push((i.id, local, gap, 0., 0.));
            }
        }
        let mut minimum = 0f32;
        while let Some((id, local, parent_gap, start, end)) = pending.pop() {
            let child = self.tree.get(id);
            let child_axes = GridAxes(child.style.writing_mode);
            let logical = child_axes.style(&child.style);
            let t = &logical;
            let (p, b) = self.grid_edges(id, 0., child_axes);
            let m = margins_auto_zero(t, 0.);
            let (start, end, own_gap) = if column {
                let left = p.left + b.left + m.left;
                let right = p.right + b.right + m.right;
                if child_axes.direction(t.direction) == Direction::Rtl {
                    (start + right, end + left, t.column_gap)
                } else {
                    (start + left, end + right, t.column_gap)
                }
            } else {
                (
                    start + p.top + b.top + m.top,
                    end + p.bottom + b.bottom + m.bottom,
                    t.row_gap,
                )
            };
            let own_gap = own_gap.resolve(None).unwrap_or(parent_gap);
            // At a shared edge the inherited insets accumulate. At an
            // interior line only half the gutter difference applies.
            let delta = (own_gap - gap) * 0.5;
            minimum = minimum.max(if local.count == 1 {
                start + end
            } else {
                start.max(end) + delta
            });
            if child.children.is_empty() {
                continue;
            }
            let inner = if column {
                let rows = Lines::new(&t.grid_rows, t, false);
                self.grid_placement(child, &local, &rows, true, false, false)
            } else {
                let cols = Lines::new(&t.grid_columns, t, true);
                self.grid_placement(child, &cols, &local, false, true, false)
            };
            for j in inner.items.iter().filter(|j| j.fragment.is_none()) {
                let slot = if column { j.col } else { j.row };
                let leading = if slot.range().start == 0 { start } else { delta };
                let trailing = if slot.range().end == local.count { end } else { delta };
                let nested = self.tree.get(j.id);
                let u = &nested.style;
                if inherits(u) && nested.uses_grid_layout() {
                    let nested_axes = GridAxes(u.writing_mode);
                    let reverse = if column {
                        nested_axes.direction(u.direction) != child_axes.direction(t.direction)
                    } else {
                        nested_axes.reversed() != child_axes.reversed()
                    };
                    let lines = local.inherit(slot, 0, reverse, u, column, &mut self.budget);
                    let (a, b) = if reverse {
                        (trailing, leading)
                    } else {
                        (leading, trailing)
                    };
                    pending.push((j.id, lines, own_gap, a, b));
                } else if slot.span == 1 {
                    let size = if column && axes.vertical() {
                        self.grid_item_intrinsic_inline(j.id, None, t.align_items, axes).0
                    } else if column {
                        self.outer_intrinsic_widths(j.id).0
                    } else {
                        let logical = child_axes.style(u);
                        let u = &logical;
                        let (p, b) = self.grid_edges(j.id, 0., child_axes);
                        let edge = p.vertical() + b.vertical();
                        content_size(resolve_size(u.height, None).unwrap_or_default(), u, edge)
                            + edge
                            + margins_auto_zero(u, 0.).vertical()
                    };
                    minimum = minimum.max(size + leading + trailing);
                }
            }
        }
        minimum
    }

    /// Gives plain `auto` lanes what the subgrids in them need, wherever those end up.
    fn preset_lane_subgrids(
        &mut self,
        items: &[Item],
        axis: &mut Axis,
        lines: &Lines,
        before: usize,
        column: bool,
        axes: GridAxes,
    ) {
        if axis.tracks.iter().any(|track| content_track(*track)) || !axis.tracks.contains(&Track::AUTO) {
            return;
        }
        let minimum = self.lane_subgrid_minimum(items, lines, before, column, axis.gap, axes);
        for (track, size) in axis.tracks.iter().zip(&mut axis.sizes) {
            if *track == Track::AUTO {
                *size = minimum;
            }
        }
    }

    // The vertical inline measurements include edges resolved against
    // zero. Substitute those from layout at the grid area's actual width.
    fn orthogonal_row_sizes(&mut self, id: BoxId, f: &BoxFragment) -> (f32, f32) {
        let (min, max) = self.vertical_intrinsic_inline(id);
        let style = &self.tree.get(id).style;
        let (p, b) = self.table_edges(id, 0.);
        let extra = f.padding.vertical() + f.border.vertical() + f.margin.vertical()
            - p.vertical()
            - b.vertical()
            - margins_auto_zero(style, 0.).vertical();
        (min + extra, max + extra)
    }

    // Measure the grid-axis contributions before choosing packing windows.
    // Treat the row area as indefinite during this probe so percentages
    // against the eventual track size do not feed back into these sizes.
    fn lane_row_contributions(
        &mut self,
        items: &[Item],
        axis: &Axis,
        parent: ParentAxis<'_>,
        width: f32,
        align_items: A,
        known: &RowBaselines,
    ) -> (Vec<Contribution>, Vec<(Slot, f32, f32)>) {
        let axes = parent.axes;
        let mut plain = LaneContributions::default();
        let mut baselines = known.clone();
        let mut aligned = Vec::new();
        let mut sharing = Vec::new();
        // Items without a place yet stay so for a grid whose subgrid this is: its edges
        // count wherever they may end up.
        let mut asked = Vec::new();
        for item in items.iter().filter(|i| i.fragment.is_none()) {
            if !self.budget.take(1, 0) {
                break;
            }
            let child = self.tree.get(item.id);
            let logical = axes.style(&child.style);
            let style = &logical;
            let slot = Slot {
                start: Some(item.row.range().start),
                ..item.row
            };
            if let Some(columns) = parent.subgridded_by(child) {
                let projected = if columns {
                    self.subgrid_column_contributions(item.id, slot, parent, None, None)
                } else {
                    let gap = parent.row_gap_within(child);
                    let known = self.baselines_within(item.id, parent, slot, gap, width, known);
                    let measured = self.subgrid_row_contributions(item.id, slot, parent, None, width, known);
                    for placed in contributions(item.row, axis.sizes.len()) {
                        for &(line, last, distance) in &measured.row_baselines {
                            let key = BaselineGroup::row(placed.range().start + line, last);
                            add_baseline(&mut baselines, key, distance, true);
                        }
                    }
                    // An item with a choice of lanes has other baselines beside it in each.
                    let settled = item.row.start.is_some() || item.row.span == axis.sizes.len();
                    if settled && !measured.row_baselines.is_empty() {
                        let own: Vec<_> = measured
                            .row_baselines
                            .iter()
                            .map(|&(line, last, distance)| {
                                (BaselineGroup::row(slot.range().start + line, last), distance)
                            })
                            .collect();
                        sharing.push((item.id, slot, own));
                    }
                    measured.row_contributions
                };
                asked.extend(unplaced(projected, item.row));
            } else {
                let area = ContainingBlock { width, height: None };
                let f = self.grid_item(item.id, area, None, None, axes);
                let height = f.margin_box().height;
                let edges = f.padding.vertical() + f.border.vertical();
                // CSS Grid 3 §3.4: measure each automatic item before it
                // stretches into a particular lane. Text running along
                // the row's sizing axis can wrap at its min-content size.
                let (min, max) = if !axes.vertical()
                    && style.writing_mode != WritingMode::HorizontalTb
                    && style.height.is_auto()
                    && style.aspect_ratio.is_none()
                {
                    self.orthogonal_row_sizes(item.id, &f)
                } else {
                    (height, height)
                };
                let minimum = minimum_contribution(
                    style,
                    [style.height, style.min_height],
                    style.overflow_y.scrolls(),
                    (edges, f.margin.vertical()),
                    min,
                    axis.fixed_maximum(slot),
                );
                let align = if style.align_self == A::Auto {
                    align_items
                } else {
                    style.align_self
                };
                if matches!(align, A::Baseline | A::LastBaseline) {
                    for slot in contributions(item.row, axis.sizes.len()) {
                        if percentage_height(style) && axis.fixed_extent(slot).is_none() {
                            plain.add(slot, minimum, min, max);
                            continue;
                        }
                        let Some((key, distance)) = item_baseline(&f, BaselineAxis::Row, align, slot, false, axes)
                        else {
                            plain.add(slot, minimum, min, max);
                            continue;
                        };
                        add_baseline(&mut baselines, key, distance, true);
                        aligned.push((slot, key, distance, minimum, min, max));
                    }
                } else {
                    plain.add(item.row, minimum, min, max);
                }
            }
        }
        // An item beside a subgrid can hold the baseline of a row further from its line than
        // the subgrid's own items do. Measure these again from there.
        for (id, slot, own) in sharing {
            if reaches_further(&baselines, &own) && self.budget.take(1, 0) {
                let gap = parent.row_gap_within(self.tree.get(id));
                let shared = self.baselines_within(id, parent, slot, gap, width, &baselines);
                let measured = self.subgrid_row_contributions(id, slot, parent, None, width, shared);
                asked.extend(measured.row_contributions);
            }
        }
        let mut sizing = Vec::new();
        for &(slot, minimum, height) in &asked {
            for slot in contributions(slot, axis.sizes.len()) {
                if !self.budget.take(slot.span, 0) {
                    break;
                }
                sizing.push((slot, minimum, height, height));
            }
        }
        asked.extend(
            plain
                .sizes
                .iter()
                .map(|&(slot, minimum, _, height)| (slot, minimum, height)),
        );
        sizing.extend(plain.expand(axis.sizes.len()));
        for (slot, key, distance, minimum, min, max) in aligned {
            let shim = baselines[&key].distance - distance;
            asked.push((slot, minimum + shim, max + shim));
            sizing.push((slot, minimum + shim, min + shim, max + shim));
        }
        (sizing, asked)
    }

    // A row subgrid in a horizontal stack shrink-wraps its standalone
    // columns. A descendant aspect ratio can transfer an inherited row
    // height into a width that the initial intrinsic pass could not see.
    fn row_subgrid_width(&mut self, id: BoxId, rows: &Inherited, available: f32) -> Option<f32> {
        let b = self.tree.get(id);
        let s = &b.style;
        if !s.width.is_auto() || s.grid_flow.lanes || rows.tracks.contains(&GridTrack::AUTO) {
            return None;
        }
        let columns = Lines::new(&s.grid_columns, s, true);
        let placement = self.grid_placement(b, &columns, &rows.lines, false, true, false);
        let y = Axis::new(&rows.tracks, &[], 0, rows.tracks.len(), rows.gap, None);
        let mut x = Axis::new(
            &s.grid_columns.sizes,
            &s.grid_auto_columns.sizes,
            placement.left,
            placement.cols,
            s.column_gap.resolve(None).unwrap_or_default(),
            None,
        );
        let mut transferred = false;
        let mut sizes = Vec::new();
        for item in placement.items.iter().filter(|item| item.fragment.is_none()) {
            let child = self.tree.get(item.id);
            let t = &child.style;
            let (p, b) = self.table_edges(item.id, 0.);
            let m = margins_auto_zero(t, 0.);
            let height = Some(y.extent(item.row));
            let width = if t.grid_rows.subgrid && child.uses_grid_layout() {
                let lines = rows.lines.inherit(item.row, 0, false, t, false, &mut self.budget);
                let edges = (p.top + b.top + m.top, p.bottom + b.bottom + m.bottom);
                let nested = y.slice(lines, item.row, false, t.row_gap.resolve(height), edges);
                self.row_subgrid_width(item.id, &nested, available)
            } else {
                ratio_width(
                    t,
                    ContainingBlock {
                        width: available,
                        height,
                    },
                    p,
                    b,
                )
            };
            let outer = if let Some(width) = width {
                transferred = true;
                width + p.horizontal() + b.horizontal() + m.horizontal()
            } else {
                self.outer_intrinsic_widths(item.id).1
            };
            sizes.push((item.col, outer, outer, outer));
        }
        let edges =
            padding(s, available).horizontal() + border(s).horizontal() + margins_auto_zero(s, available).horizontal();
        x.size(&mut sizes, TrackSizing::MaxContent);
        let preferred = x.finish(A::Start);
        let width = if transferred {
            preferred
        } else {
            preferred.min((available - edges).max(0.))
        };
        Some(width.max(self.shrink_to_fit(id, available)))
    }

    // Transfer a definite row size before distributing the inline space.
    // Percentage margins and padding have no inline basis in this pass.
    fn grid_intrinsic_widths(&mut self, id: BoxId, height: Option<f32>, align: A) -> (f32, f32) {
        self.item_intrinsic_widths(id, height, stretches(self.tree.get(id), align))
    }

    /// The same for an item stacked in a column of lanes: percentages of its height are of the
    /// lanes' own, and it is not stretched along them.
    fn lane_item_widths(&mut self, id: BoxId, height: Option<f32>) -> (f32, f32) {
        self.item_intrinsic_widths(id, height, false)
    }

    pub(super) fn item_intrinsic_widths(&mut self, id: BoxId, height: Option<f32>, stretch: bool) -> (f32, f32) {
        let child = self.tree.get(id);
        let t = &child.style;
        if let Some(height) = height
            && vertical::sized_in_columns(self.tree, child)
            && (t.width.is_auto() || matches!(t.width, ComputedLengthOrAuto::Intrinsic(_)))
        {
            let (padding, border) = self.table_edges(id, 0.);
            let margin = margins_auto_zero(t, 0.);
            let forced_height =
                (stretch && t.height.is_auto() && !t.margin_top.is_auto() && !t.margin_bottom.is_auto())
                    .then(|| (height - padding.vertical() - border.vertical() - margin.vertical()).max(0.));
            let width = self
                .vertical_box(
                    id,
                    ContainingBlock {
                        width: 0.,
                        height: Some(height),
                    },
                    InlineSize::Item {
                        margin_basis: 0.,
                        block_basis: None,
                        width: None,
                        height: forced_height,
                    },
                )
                .margin_box()
                .width;
            return (width, width);
        }
        if !matches!(child.kind, BoxKind::Replaced(_))
            && (t.aspect_ratio.is_none() || !t.width.is_auto())
            && ((height.is_none() && resolve_size(t.height, None).is_none())
                || child.children.is_empty()
                || resolve_size(t.width, None).is_some())
        {
            return self.outer_intrinsic_widths(id);
        }
        let (p, b) = self.table_edges(id, 0.);
        let m = margins_auto_zero(t, 0.);
        let edge = p.horizontal() + b.horizontal();
        let outer = edge + m.horizontal();
        let mut style = t.clone();
        if let Some(h) = height
            && t.height.is_auto()
            && stretch
            && !t.margin_top.is_auto()
            && !t.margin_bottom.is_auto()
        {
            let edges = if t.box_sizing == BoxSizing::BorderBox {
                0.
            } else {
                p.vertical() + b.vertical()
            };
            let size = (h - m.vertical() - edges).max(0.);
            Arc::make_mut(&mut style).height = ComputedLengthOrAuto::Length(ComputedLength::Px(size));
        }
        if let BoxKind::Replaced(content) = &child.kind {
            return replaced_intrinsic_widths(&style, content, height, p, b, outer);
        }
        let (preferred, lower, upper) = block_heights(&style, height, p.vertical() + b.vertical());
        let (min, max) = self.with_intrinsic_height(id, preferred.map(|h| clamp(h, lower, upper)), |layout| {
            layout.outer_intrinsic_widths(id)
        });
        let Some(width) = ratio_width(&style, ContainingBlock { width: 0., height }, p, b) else {
            return (min, max);
        };
        let lower = if t.min_width.is_auto() && !t.overflow_x.scrolls() {
            min - outer
        } else {
            content_size(resolve_size(t.min_width, None).unwrap_or_default(), t, edge)
        };
        let upper = content_size(resolve_max(t.max_width, None), t, edge);
        let width = clamp(width, lower, upper) + outer;
        (width, width)
    }

    pub(super) fn with_intrinsic_height<T>(
        &mut self,
        id: BoxId,
        height: Option<f32>,
        measure: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let mut heights = HashMap::new();
        if let Some(h) = height {
            self.collect_intrinsic_row_heights(id, h, &mut heights);
        }
        if heights.is_empty() {
            return measure(self);
        }
        let saved = std::mem::replace(&mut self.intrinsic_row_heights, heights);
        let result = measure(self);
        self.intrinsic_row_heights = saved;
        result
    }

    // Follow the containing blocks of percentage-height replaced content
    // and lanes whose percentage min-height can affect auto-repeat.
    // Inline wrappers and anonymous blocks forward their parent's basis.
    fn collect_intrinsic_row_heights(&self, id: BoxId, height: f32, heights: &mut HashMap<BoxId, Option<f32>>) {
        let parent = self.tree.get(id);
        if lane_repeat_transfers_min_height(&parent.style) || lane_tolerance_uses_containing_height(&parent.style) {
            heights.insert(id, Some(height));
            return;
        }
        // Nested flex containers resolve each item's own basis during measurement, and the
        // columns of a vertical block reach that far.
        if uses_flex_layout(&parent.style) || vertical::flow_box(self.tree, parent) {
            heights.insert(id, Some(height));
            return;
        }
        if !matches!(
            parent.style.display,
            Display::Block | Display::FlowRoot | Display::InlineBlock | Display::Inline
        ) || parent.style.writing_mode != WritingMode::HorizontalTb
            || parent.style.contain.size
        {
            return;
        }
        let before = heights.len();
        for &child in &parent.children {
            let b = self.tree.get(child);
            if b.style.position.is_absolute() || b.style.writing_mode != WritingMode::HorizontalTb {
                continue;
            }
            if lane_repeat_transfers_min_height(&b.style) || lane_tolerance_uses_containing_height(&b.style) {
                heights.insert(child, Some(height));
                continue;
            }
            match b.kind {
                BoxKind::Replaced(_) => {
                    if percentage_height(&b.style) {
                        heights.insert(child, Some(height));
                    }
                }
                BoxKind::Inline | BoxKind::InlinePart { .. } | BoxKind::AnonymousBlock => {
                    self.collect_intrinsic_row_heights(child, height, heights);
                }
                BoxKind::Block | BoxKind::InlineBlock => {
                    let (p, e) = self.table_edges(child, 0.);
                    let (preferred, min, max) = block_heights(&b.style, Some(height), p.vertical() + e.vertical());
                    if let Some(preferred) = preferred {
                        self.collect_intrinsic_row_heights(child, clamp(preferred, min, max), heights);
                    }
                }
                _ => {}
            }
        }
        if heights.len() != before {
            heights.insert(id, None);
        }
    }

    pub(super) fn grid(&mut self, id: BoxId, b: &crate::LayoutBox, cb: ContainingBlock) -> Flow {
        self.grid_in_axes(
            id,
            b,
            cb,
            GridAxes(WritingMode::HorizontalTb),
            self.table_edges(id, cb.width),
        )
    }

    pub(super) fn grid_in_axes(
        &mut self,
        id: BoxId,
        b: &crate::LayoutBox,
        cb: ContainingBlock,
        axes: GridAxes,
        edges: (Edges, Edges),
    ) -> Flow {
        self.grid_with_rows(id, b, cb, axes, edges, None)
    }

    fn grid_with_rows(
        &mut self,
        id: BoxId,
        b: &crate::LayoutBox,
        cb: ContainingBlock,
        axes: GridAxes,
        edges: (Edges, Edges),
        updated_widths: Option<&HashMap<BoxId, (f32, f32)>>,
    ) -> Flow {
        let mut style = axes.style(&b.style);
        if axes.vertical() {
            Arc::make_mut(&mut style).direction = axes.direction(b.style.direction);
        }
        let s = &style;
        let lanes = self.packs_lanes(id, b);
        let direction = s.grid_lanes_direction;
        let (reverse_x, reverse_y) = if lanes { reversed_axes(s) } else { (false, false) };
        let justify_content = match (inline_alignment(s.justify_content, axes), s.direction) {
            (A::Left, Direction::Rtl) => A::End,
            (A::SafeLeft, Direction::Rtl) => A::SafeEnd,
            (A::Right | A::SafeRight, Direction::Rtl) => A::Start,
            (a, _) => flow_alignment(a, reverse_x),
        };
        // Automatic minimum sizes constrain the alignment area when the
        // preferred height came from a ratio or the width is shrink-to-fit.
        let intrinsic_alignment = |a| match a {
            A::Center => A::SafeCenter,
            A::End | A::FlexEnd => A::SafeEnd,
            _ => a,
        };
        let justify_content = if s.width.is_auto() && (self.floating || s.float != lhtml_css::properties::Float::None) {
            intrinsic_alignment(justify_content)
        } else {
            justify_content
        };
        let align_content = flow_alignment(s.align_content, reverse_y);
        let align_content = if s.height.is_auto() && s.aspect_ratio.is_some() && !s.overflow_y.scrolls() {
            intrinsic_alignment(align_content)
        } else {
            align_content
        };
        let (p, e) = (axes.edges(edges.0), axes.edges(edges.1));
        let across = AxisSpace::new(s, false, Some(cb.width), p.horizontal() + e.horizontal());
        let down = AxisSpace::new(s, true, cb.height, p.vertical() + e.vertical());
        let columns_template = &self.repeat_template(b, across, cb.width, false);
        let rows_template = &self.repeat_template(b, down, cb.width, true);
        let mut inherited = if self.subgrid.as_ref().is_some_and(|(target, _)| *target == id) {
            self.subgrid.take().unwrap().1
        } else {
            Subgrid::default()
        };
        let cx = inherited.columns.as_ref();
        let cy = inherited.rows.as_ref();
        let mut own_columns = Lines::new(columns_template, s, true);
        let mut own_rows = Lines::new(rows_template, s, false);
        let Placement {
            mut items,
            left,
            top,
            mut cols,
            mut rows,
        } = self.grid_placement(
            b,
            cx.map_or(&own_columns, |a| &a.lines),
            cy.map_or(&own_rows, |a| &a.lines),
            cx.is_some(),
            cy.is_some(),
            lanes,
        );
        let fitted_x = collapse_empty(columns_template, &mut own_columns, &mut items, left, &mut cols, |i| {
            &mut i.col
        });
        let fitted_y = collapse_empty(rows_template, &mut own_rows, &mut items, top, &mut rows, |i| &mut i.row);
        let columns = cx.map_or(&own_columns, |a| &a.lines);
        let row_lines = cy.map_or(&own_rows, |a| &a.lines);
        let written = (columns_template, rows_template);
        let columns_template = fitted_x.as_ref().map_or(columns_template, |(tracks, _)| tracks);
        let rows_template = fitted_y.as_ref().map_or(rows_template, |(tracks, _)| tracks);
        let mut x = Axis::new(
            cx.map_or(&columns_template.sizes[..], |a| &a.tracks),
            &s.grid_auto_columns.sizes,
            left,
            cols,
            cx.map_or(across.gap, |a| a.gap),
            Some(cb.width),
        );
        let mut y = Axis::new(
            cy.map_or(&rows_template.sizes[..], |a| &a.tracks),
            &s.grid_auto_rows.sizes,
            top,
            rows,
            cy.map_or(down.gap, |a| a.gap),
            cb.height,
        );
        for (axis, fitted) in [(&mut x, &fitted_x), (&mut y, &fitted_y)] {
            if let Some((_, removed)) = fitted {
                axis.collapsed = collapsed_lines(removed);
            }
        }
        let align_items =
            if s.grid_flow.lanes && !lanes && !s.grid_flow.column && matches!(s.align_items, A::Stretch | A::Normal) {
                A::Start
            } else {
                s.align_items
            };
        let horizontal = lanes && s.grid_flow.column;
        let vertical = lanes && !s.grid_flow.column;
        let content_rows = y.tracks.iter().any(|track| content_track(*track));
        let parent_columns = ParentAxis {
            lines: columns,
            before: left,
            gap: x.gap,
            rows: false,
            axes,
            direction: s.direction,
        };
        let parent_rows = ParentAxis {
            lines: row_lines,
            before: top,
            gap: y.gap,
            rows: true,
            ..parent_columns
        };
        let measure_lane_rows = horizontal
            && (content_rows
                // Stretching to a fixed row during placement must not
                // enlarge the same item's other possible rows.
                || y.tracks.iter().any(|t| t.is_fixed())
                    && y.tracks.iter().any(|t| t.is_intrinsic())
                    && items.iter().any(|i| i.fragment.is_none() && i.row.start.is_none())
                || y.tracks.contains(&Track::AUTO)
                    && (rows_template.auto_repeat.is_some()
                        || items.iter().any(|i| {
                            if i.fragment.is_some() {
                                return false;
                            }
                            let t = &self.tree.get(i.id).style;
                            t.grid_rows.subgrid
                                || parent_rows.subgridded_by(self.tree.get(i.id)).is_some()
                                || matches!(
                                    if t.align_self == A::Auto {
                                        align_items
                                    } else {
                                        t.align_self
                                    },
                                    A::Baseline | A::LastBaseline
                                )
                        })));
        if s.grid_flow.lanes {
            let (axis, lines, before) = if s.grid_flow.column {
                (&mut y, row_lines, top)
            } else {
                (&mut x, columns, left)
            };
            if !measure_lane_rows {
                self.preset_lane_subgrids(&items, axis, lines, before, !s.grid_flow.column, axes);
            }
        }
        // Lane candidates have no final column yet and inherited axes
        // already receive their track sizes from the parent grid.
        let standalone = !s.grid_flow.lanes && cx.is_none() && cy.is_none();
        // CSS Grid 3 §6: column lanes share the grid axis, including
        // its baseline groups, regardless of the physical writing mode.
        let mut measured_columns = if standalone || vertical {
            self.measure_orthogonal_columns(&items, s, &x, &y, vertical)
        } else {
            HashMap::new()
        };
        // A shrink-wrapped inline grid has no definite inline basis during
        // intrinsic measurement. Its provisional width cannot size an fr.
        let definite_columns =
            (standalone || vertical && cx.is_none()) && (s.display != Display::InlineGrid || !s.width.is_auto());
        let measured_track = |track: &Track| track.is_intrinsic() && (definite_columns || track.factor().is_none());
        if !horizontal && x.tracks.iter().any(measured_track) {
            // When a single run fits across flexible columns, every next
            // window is empty. Its position is independent of item heights.
            // Reserve min-content only in the column the item will occupy.
            if vertical && x.tracks.iter().all(|t| t.factor().is_some()) {
                let in_flow = items.iter().filter(|i| i.fragment.is_none());
                if in_flow.clone().all(|i| i.col.start.is_none()) && in_flow.map(|i| i.col.span).sum::<usize>() <= cols
                {
                    let mut cursor = 0;
                    for i in items.iter_mut().filter(|i| i.fragment.is_none()) {
                        cursor += i.col.span;
                        i.col.start = Some(if direction.track_reverse {
                            cols - cursor
                        } else {
                            cursor - i.col.span
                        });
                    }
                }
            }
            // Grow from min-content towards max-content within the available
            // width. Long paragraphs can then wrap before rows are measured.
            let mut sizing = Vec::new();
            let known_rows = y.clone().settled(align_content);
            let fold = vertical && x.tracks.iter().all(|track| track.factor().is_none());
            let mut groups = LaneContributions::default();
            for i in items.iter().filter(|i| i.fragment.is_none()) {
                let measure = measured_columns.get(&i.id);
                if let Some(width) = measure.and_then(ColumnMeasure::width) {
                    if fold {
                        groups.add(i.col, width, width, width);
                    } else {
                        sizing.extend(contributions(i.col, cols).map(|col| (col, width, width, width)));
                    }
                    continue;
                }
                let child = self.tree.get(i.id);
                let logical = axes.style(&child.style);
                let t = &logical;
                let across = (!vertical).then_some(Across {
                    parent: parent_rows,
                    axis: &known_rows,
                    align: align_items,
                    slot: i.row,
                });
                if let Some(projected) = self.subgrid_contributions(i.id, i.col, parent_columns, across, 0.) {
                    let mut possible = Vec::new();
                    append_lane_contributions(&mut possible, projected, i.col, cols, &mut self.budget);
                    sizing.extend(possible.into_iter().map(|(slot, min, max)| (slot, min, min, max)));
                    continue;
                }
                let align = if t.align_self == A::Auto {
                    align_items
                } else {
                    t.align_self
                };
                let (min, max) = updated_widths
                    .and_then(|widths| widths.get(&i.id))
                    .copied()
                    .unwrap_or_else(|| {
                        if vertical && !axes.vertical() {
                            self.lane_item_widths(i.id, cb.height)
                        } else {
                            self.item_contributions(i.id, across, align, axes)
                        }
                    });
                let shim = measure.map_or(0., |m| m.shim);
                if fold {
                    let minimum = self.column_minimum(i.id, i.col, &x, min, axes);
                    groups.add(i.col, minimum + shim, min + shim, max + shim);
                    continue;
                }
                // Before packing, an automatic item contributes at every
                // possible start on the grid axis (CSS Grid 3).
                for col in contributions(i.col, cols) {
                    let flex = x.is_flexible(col);
                    if flex && !definite_columns {
                        continue;
                    }
                    let minimum = self.column_minimum(i.id, col, &x, min, axes);
                    sizing.push((col, minimum + shim, min + shim, max + shim));
                }
            }
            sizing.extend(groups.expand(cols));
            x.size(&mut sizing, TrackSizing::Layout);
        } else if !horizontal {
            x.size(&mut [], TrackSizing::Layout);
        }
        x.finish(if horizontal { A::Stretch } else { justify_content });
        if vertical && direction.track_reverse && s.is_scroll_container() {
            x.reverse_overflow(justify_content);
        }
        // What percentages of rows and gaps are of, and the free space for flexible and stretched
        // rows, is the height that the rows give the container within its limits (§12.1). The
        // resulting overflow does not feed back into the intrinsic height.
        let settle = |y: &mut Axis, sizes: &mut [Contribution], height: f32| {
            if cb.height.is_some() || vertical || cy.is_some() {
                return;
            }
            let used = clamp(height, down.min, down.max);
            let mut written = rows_template.sizes.iter().chain(s.grid_auto_rows.sizes.iter());
            let relative = percentage_size(s.row_gap) || written.any(relative_track);
            let mut factors = y.tracks.iter().filter_map(|track| track.factor()).peekable();
            let flexible = factors.peek().is_some();
            // CSS Grid §12.7: indefinite space uses item contributions to
            // find the flex fraction. Once the grid has its used block size,
            // a flex sum below one can leave part of that size unallocated.
            let partial_fill = flexible && factors.sum::<f32>() < 1.;
            if used > height || relative || flexible && used < height || partial_fill {
                let gap = s.row_gap.resolve(Some(used)).unwrap_or_default();
                let collapsed = std::mem::take(&mut y.collapsed);
                *y = Axis::new(
                    &rows_template.sizes,
                    &s.grid_auto_rows.sizes,
                    top,
                    rows,
                    gap,
                    Some(used),
                );
                y.collapsed = collapsed;
                y.size(sizes, TrackSizing::Layout);
                y.finish(align_content);
            }
        };
        // First baselines share a start row, last baselines an end row.
        // Measure from the corresponding outer edge so margins participate.
        let mut groups = std::mem::take(&mut inherited.column_baselines);
        for (line, last, distance) in inherited.row_baselines.drain(..) {
            groups.insert(
                BaselineGroup::row(line, last),
                SharedBaseline {
                    distance,
                    anchored: true,
                    members: 1,
                },
            );
        }
        // Those of the rows around a subgrid. Its own subgrids are measured with them from the
        // start: were each level to find out for itself, the work would double with every one.
        let known_baselines = groups.clone();
        let mut row_contributions = Vec::new();
        let mut orthogonal_min_content = HashMap::new();
        let sized_lane_rows = measure_lane_rows.then(|| {
            let (mut sizes, asked) =
                self.lane_row_contributions(&items, &y, parent_rows, x.sizes[0], align_items, &known_baselines);
            if cy.is_some() {
                // The parent sizes these rows, so it needs what they were measured with.
                row_contributions = asked;
            }
            y.size(&mut sizes, TrackSizing::Layout);
            let height = y.finish(align_content);
            settle(&mut y, &mut sizes, height);
            height
        });
        let mut ends = vec![
            0.;
            if horizontal {
                rows
            } else if vertical {
                cols
            } else {
                0
            }
        ];
        let mut packed_extent = 0f32;
        // The items placed first and last in each column of lanes, with their packing positions.
        let mut lane_edges = vec![[None::<(f32, usize)>; 2]; if vertical { cols } else { 0 }];
        let mut cursor = 0;
        let unresolved_rows = horizontal && y.tracks.iter().any(|t| !t.is_fixed());
        // Percentages refer to the content box in the grid axis. The tracks
        // determine it where the container takes its size from them.
        let tolerance = match s.fit_tolerance {
            FitTolerance::Normal => s.font_size,
            FitTolerance::Infinite => f32::INFINITY,
            FitTolerance::Length(length) => {
                let all = |span| Slot { start: Some(0), span };
                let shrinks = s.width.is_auto()
                    && (s.display == Display::InlineGrid
                        || self.floating
                        || s.float != lhtml_css::properties::Float::None);
                let ratio_minimum = s.height.is_auto()
                    && s.min_height.is_auto()
                    && s.aspect_ratio.is_some()
                    && !s.is_scroll_container();
                let basis = match cb.height {
                    _ if !horizontal && shrinks => cb.width.max(x.extent(all(cols))),
                    _ if !horizontal => cb.width,
                    Some(height) if ratio_minimum => height.max(y.extent(all(rows))),
                    Some(height) => height,
                    None => {
                        let containing_height = if axes.vertical() {
                            None
                        } else {
                            self.intrinsic_row_heights.get(&id).copied().flatten()
                        };
                        let (_, min, max) = block_heights(s, containing_height, p.vertical() + e.vertical());
                        clamp(y.extent(all(rows)), min, max)
                    }
                };
                length.resolve(Some(basis)).max(0.)
            }
        };
        let mut openings = (lanes
            && s.grid_flow.dense
            && items
                .iter()
                .any(|i| i.fragment.is_none() && (if horizontal { i.row } else { i.col }).span > 1))
        .then(|| Openings {
            tracks: vec![Vec::new(); ends.len()],
            reverse: direction.track_reverse,
            tolerance,
        });
        let advance = |size: f32, gap: f32| {
            if direction.fill_reverse {
                // A negative outer size can absorb the gap toward the next
                // item, but cannot move the packing edge backwards.
                (size + gap).max(0.)
            } else {
                size.max(0.) + gap
            }
        };
        let inline_position = |start: f32, width: f32| {
            if s.direction == Direction::Rtl {
                cb.width - start - width
            } else {
                start
            }
        };
        // Flexible rows with an automatic minimum need the item's content
        // at its final column width before they can divide the free space.
        let content_sized = y
            .tracks
            .iter()
            .any(|t| t.is_intrinsic() && (standalone || t.factor().is_none()));
        let definite = sized_lane_rows.or_else(|| {
            (cb.height.is_some() && !content_sized).then(|| {
                y.size(&mut [], TrackSizing::Layout);
                y.finish(align_content)
            })
        });
        let parent_columns = ParentAxis {
            gap: x.gap,
            ..parent_columns
        };
        let parent_rows = ParentAxis {
            gap: y.gap,
            ..parent_rows
        };
        let mut participants = Vec::new();
        let mut participate = |index: usize, key, distance: f32, self_aligned, anchored, contribution| {
            add_baseline(&mut groups, key, distance, anchored);
            participants.push((index, key, distance, self_aligned, contribution));
        };
        let mut reflow = Vec::new();
        let mut sharing = Vec::new();
        let mut orthogonal_sharing = std::collections::BTreeMap::new();
        for (index, i) in items.iter_mut().enumerate().filter(|(_, i)| i.fragment.is_none()) {
            let auto_row = i.row.start.is_none();
            let original = if horizontal { i.row } else { i.col };
            let old_cursor = cursor;
            let mut pos = if horizontal {
                pack(&mut i.row, &ends, direction.track_reverse, &mut cursor, tolerance)
            } else if vertical {
                pack(&mut i.col, &ends, direction.track_reverse, &mut cursor, tolerance)
            } else {
                0.
            };
            let width = x.extent(i.col);
            let child = self.tree.get(i.id);
            let logical = axes.style(&child.style);
            let t = &logical;
            let justify = if t.justify_self == A::Auto {
                s.justify_items
            } else {
                t.justify_self
            };
            let justify = if !lanes && s.grid_flow.lanes && s.grid_flow.column && justify == A::Normal {
                if cy.is_some_and(|r| r.tracks.len() == 1) {
                    // With one inherited row the grid pass sizes implicit
                    // columns. Fill those sized columns, including ratio items.
                    A::Stretch
                } else {
                    // CSS Grid 3 §6.4: normal preserves the item's own stack
                    // size even when one subgrid uses the regular sizing pass.
                    A::Start
                }
            } else {
                flow_alignment(inline_alignment(justify, axes), reverse_x)
            };
            let column_cyclic = x.fixed_extent(i.col).is_none()
                && ([t.width, t.min_width].into_iter().any(percentage_size) || percentage_max(t.max_width));
            let child_axes = GridAxes(t.writing_mode);
            let parallel = child_axes.vertical() == axes.vertical();
            let inline_content = (!parallel && !s.grid_flow.lanes && !column_cyclic)
                .then(|| content_baseline(child, justify, s.direction == Direction::Rtl))
                .flatten();
            let inline_baseline = inline_content.unwrap_or(justify);
            let inline_anchor = anchors_baseline(justify, inline_baseline, stretches_inline(child, justify));
            // Without a shared baseline an orthogonal item falls back
            // to its own block-start (block-end for last baseline).
            let justify = if matches!(justify, A::Baseline | A::LastBaseline) && !parallel && !column_cyclic {
                let right = matches!(t.writing_mode, WritingMode::VerticalRl | WritingMode::SidewaysRl)
                    ^ (justify == A::LastBaseline);
                if right == (s.direction == Direction::Rtl) {
                    A::Start
                } else {
                    A::End
                }
            } else {
                justify
            };
            let item_reversed = if axes.vertical() {
                t.writing_mode != WritingMode::HorizontalTb
                    && GridAxes(t.writing_mode).direction(t.direction) == Direction::Rtl
            } else if t.writing_mode == WritingMode::HorizontalTb {
                t.direction == Direction::Rtl
            } else {
                matches!(t.writing_mode, WritingMode::VerticalRl | WritingMode::SidewaysRl)
            };
            let justify = match justify {
                A::SelfStart if item_reversed != (s.direction == Direction::Rtl) => A::End,
                A::SelfEnd | A::SafeSelfEnd if item_reversed != (s.direction == Direction::Rtl) => A::Start,
                _ => justify,
            };
            let (mut start, mut end) = (t.margin_left.is_auto(), t.margin_right.is_auto());
            if s.direction == Direction::Rtl {
                std::mem::swap(&mut start, &mut end);
            }
            let forced = (!horizontal
                && inline_content.is_none()
                && stretches_inline(child, justify)
                && t.width.is_auto()
                && !start
                && !end)
                .then(|| {
                    let (p, b) = self.grid_edges(i.id, width, axes);
                    (width - p.horizontal() - b.horizontal() - margins_auto_zero(t, width).horizontal()).max(0.)
                });
            let fixed = i.row.range().all(|j| y.tracks[j].is_fixed());
            // Before packing, an automatic item contributes to every
            // possible row. A fixed row's resolved percentage must not
            // inflate an intrinsic row elsewhere in the same grid.
            let virtual_row = horizontal && auto_row && definite.is_none() && percentage_height(t);
            let area = ContainingBlock {
                width,
                height: if vertical {
                    cb.height
                } else if virtual_row {
                    None
                } else {
                    (fixed || definite.is_some()).then(|| y.extent(i.row))
                },
            };
            let align = if t.align_self == A::Auto {
                align_items
            } else {
                t.align_self
            };
            let content_align = parallel
                .then(|| content_baseline(child, align, axes.reversed()))
                .flatten()
                .filter(|_| !s.grid_flow.lanes || matches!(align, A::Start | A::SelfStart | A::End | A::SelfEnd));
            let stretch = area
                .height
                .filter(|_| !vertical)
                .filter(|_| stretches(child, align))
                .filter(|_| content_align.is_none())
                .filter(|_| t.height.is_auto() && !t.margin_top.is_auto() && !t.margin_bottom.is_auto())
                .map(|h| {
                    let (p, b) = self.grid_edges(i.id, width, axes);
                    (h - p.vertical() - b.vertical() - margins_auto_zero(t, width).vertical()).max(0.)
                });
            let sub_x = !horizontal && parent_columns.subgridded_by(child).is_some();
            let sub_y = !vertical && parent_rows.subgridded_by(child).is_some();
            i.subgridded = [sub_x, sub_y];
            // CSS Grid 2 §12.1 sizes an orthogonal item's inline axis along
            // the grid's rows. Its intrinsic inline contributions can differ,
            // and its final lines wrap to the row breadth once that is known.
            // An intrinsic size in the other axis also depends on that wrap.
            // Preserve its measured contribution until both axes can be resolved together.
            let orthogonal_inline = standalone
                && !parallel
                && !axes.vertical()
                && !sub_x
                && !sub_y
                && t.height.is_auto()
                && !matches!(
                    t.width,
                    ComputedLengthOrAuto::Intrinsic(_) | ComputedLengthOrAuto::FitContent(_)
                )
                && t.aspect_ratio.is_none();
            // The columns of an orthogonal subgrid along rows that wait for their items. These
            // are measured on their own, and laid out once the rows have sizes.
            let measured_rows = sub_y && !parallel && area.height.is_none();
            // A stretched item gains a definite percentage basis even when
            // its final height happens to equal its intrinsic measurement.
            // Subgrids get their own reflow with inherited tracks below.
            let depends_on_stretch = || {
                t.grid_rows.auto_repeat.is_some()
                    || t.grid_rows
                        .sizes
                        .iter()
                        .chain(t.grid_auto_rows.sizes.iter())
                        .any(relative_track)
                    || axes.vertical()
                    || contains_percentage_height(self.tree, &child.children)
            };
            i.needs_height = !vertical
                && area.height.is_none()
                && !sub_y
                && (orthogonal_inline
                    || percentage_height(t)
                    || t.height.is_auto() && stretches(child, align) && depends_on_stretch());
            let mut forced = forced;
            let mut stretch = stretch;
            // A start-aligned ratio item does not stretch to its track.
            // Apply the same automatic minimum used during track sizing.
            if standalone
                && !axes.vertical()
                && forced.is_none()
                && t.aspect_ratio.is_some()
                && t.width.is_auto()
                && t.min_width.is_auto()
                && !t.overflow_x.scrolls()
                && !matches!(child.kind, BoxKind::Replaced(_))
                && i.col.range().any(|j| x.tracks[j].min == Breadth::Auto)
                && (i.col.span == 1 || !x.is_flexible(i.col))
            {
                let (p, b) = self.grid_edges(i.id, width, axes);
                if let Some(w) = ratio_width(t, area, p, b) {
                    forced = Some(w.max(self.intrinsic_widths(i.id).0));
                }
            }
            if sub_x || sub_y {
                let mut inherited = Subgrid::default();
                if sub_x {
                    let (tracks, size) = self.inherit_tracks(i.id, parent_columns, &x, i.col, width);
                    forced = size;
                    inherited.set(parallel, tracks);
                }
                if sub_y && !measured_rows {
                    let (tracks, size) = self.inherit_tracks(i.id, parent_rows, &y, i.row, width);
                    stretch = size.filter(|_| area.height.is_some());
                    if parallel && !parent_rows.reversed_in(child) {
                        inherited.row_baselines =
                            self.baselines_within(i.id, parent_rows, i.row, tracks.gap, width, &known_baselines);
                    }
                    inherited.set(!parallel, tracks);
                }
                if horizontal
                    && !axes.vertical()
                    && parallel
                    && let Some(rows) = &inherited.rows
                {
                    forced = self.row_subgrid_width(i.id, rows, width);
                }
                self.subgrid = Some((i.id, inherited));
            }
            let mut f = if let Some(fragment) = measured_columns.remove(&i.id).and_then(|column| column.fragment) {
                fragment
            } else {
                self.grid_item(i.id, area, forced, stretch, axes)
            };
            let measured = self.subgrid.take();
            let mut shared = None;
            if sub_y && !parallel {
                let across = Across {
                    parent: parent_columns,
                    axis: &x,
                    align: s.justify_items,
                    slot: i.col,
                };
                let mut baselines = Vec::new();
                if measured_rows
                    || child.children.iter().any(|&id| {
                        let align = self.tree.get(id).style.justify_self;
                        matches!(
                            if align == A::Auto {
                                child.style.justify_items
                            } else {
                                align
                            },
                            A::Baseline | A::LastBaseline
                        )
                    })
                {
                    let sizes = self.subgrid_column_contributions(
                        i.id,
                        i.row,
                        parent_rows,
                        Some(across),
                        Some(ColumnBaselineProbe {
                            shared: &known_baselines,
                            measured: &mut baselines,
                        }),
                    );
                    if measured_rows {
                        row_contributions.extend(sizes);
                    }
                }
                if !baselines.is_empty() {
                    orthogonal_sharing.insert(index, (baselines, measured_rows));
                }
            } else if sub_y
                && let Some((_, context)) = measured
                && let Some(rows) = context.rows
            {
                if !context.row_baselines.is_empty() && !parent_rows.reversed_in(child) {
                    let insets = parent_rows.baseline_insets(self, i.id, rows.gap, width);
                    let baselines: Vec<_> = context
                        .row_baselines
                        .into_iter()
                        .map(|(line, last, distance)| {
                            let key = BaselineGroup::row(i.row.range().start + line, last);
                            (key, distance + insets.at(line, last, i.row.span))
                        })
                        .collect();
                    shared = Some(baselines);
                }
                if area.height.is_none() {
                    project_contributions(
                        i.row,
                        context.row_contributions,
                        parent_rows.reversed_in(child),
                        (f.content.y, f.margin.bottom + f.padding.bottom + f.border.bottom),
                        (rows.gap - y.gap) * 0.5,
                        &mut row_contributions,
                        &mut self.budget,
                    );
                }
            }
            let rect = f.margin_box();
            let free = width - rect.width;
            if let Some(openings) = &mut openings {
                let (slot, axis, size) = if horizontal {
                    (&mut i.row, &y, advance(rect.width, x.gap))
                } else {
                    (&mut i.col, &x, advance(rect.height, y.gap))
                };
                // An inherited slice is tied to specific lines. Likewise,
                // unresolved rows do not yet have comparable breadths.
                let candidate = if sub_x || sub_y || (unresolved_rows && y.offsets.is_empty()) {
                    *slot
                } else {
                    original
                };
                let normal = (*slot, pos);
                (*slot, pos) = openings.place(candidate, axis, &mut ends, size, (*slot, pos), &mut self.budget);
                if pos < normal.1 || slot.start != normal.0.start {
                    cursor = old_cursor;
                }
            }
            if !horizontal
                && !sub_x
                && !column_cyclic
                && let Some((key, distance)) = item_baseline(
                    &f,
                    BaselineAxis::Column,
                    inline_baseline,
                    i.col,
                    s.direction == Direction::Rtl,
                    axes,
                )
            {
                participate(index, key, distance, inline_content.is_none(), inline_anchor, None);
            }
            let justify = match (start, end) {
                (true, true) => A::SafeCenter,
                (true, false) => A::SafeEnd,
                (false, true) => A::Start,
                _ => justify,
            };
            let shift = offset(justify, free);
            if let Some(baselines) = shared {
                sharing.push((index, baselines, forced, area.height.is_none(), justify));
            }
            if sub_y && (area.height.is_none() || orthogonal_sharing.contains_key(&index)) {
                reflow.push((index, forced, justify));
            }
            let ratio = t.aspect_ratio.is_some() || matches!(child.kind, BoxKind::Replaced(_));
            // CSS Grid 2 §§6.2 and 12.1: a non-stretched orthogonal item's
            // fit-content block size follows the wrap at its final inline size.
            i.transfers = (i.needs_height
                && t.width.is_auto()
                && forced.is_none()
                && (orthogonal_inline && !stretches_inline(child, justify) || percentage_height(t) && ratio))
                .then_some(justify);
            if horizontal {
                f.content.x += inline_position(pos, rect.width);
                packed_extent = packed_extent.max(pos + rect.width);
                if openings.is_none() {
                    ends[i.row.range()].fill(pos + advance(rect.width, x.gap));
                }
            } else {
                f.content.x += inline_position(x.offsets[i.col.range().start] + shift, rect.width);
            }
            if vertical {
                for [first, last] in &mut lane_edges[i.col.range()] {
                    if first.is_none_or(|(at, _)| pos < at) {
                        *first = Some((pos, index));
                    }
                    if last.is_none_or(|(at, _)| pos >= at) {
                        *last = Some((pos, index));
                    }
                }
                f.content.y += pos;
                packed_extent = packed_extent.max(pos + rect.height);
                if openings.is_none() {
                    ends[i.col.range()].fill(pos + advance(rect.height, y.gap));
                }
            } else {
                let contribution = row_contributions.len();
                if definite.is_none() && !sub_y {
                    let row = if auto_row { Slot { start: None, ..i.row } } else { i.row };
                    let edges = f.padding.vertical() + f.border.vertical();
                    let (min_content, max_content) = if orthogonal_inline && area.height.is_none() {
                        let sizes = self.orthogonal_row_sizes(i.id, &f);
                        orthogonal_min_content.insert(contribution, sizes.0);
                        sizes
                    } else {
                        (rect.height, rect.height)
                    };
                    let minimum = if standalone || horizontal && cy.is_none() {
                        minimum_contribution(
                            t,
                            [t.height, t.min_height],
                            t.overflow_y.scrolls() || row.span > 1 && y.is_flexible(row),
                            (edges, f.margin.vertical()),
                            min_content,
                            y.fixed_maximum(row),
                        )
                    } else {
                        rect.height
                    };
                    row_contributions.push((row, minimum, max_content));
                }
                // A percentage depending on its own intrinsic row would
                // introduce a cycle. Use the fallback edge in that case.
                if !sub_y && !(area.height.is_none() && percentage_height(t)) {
                    let self_baseline = matches!(align, A::Baseline | A::LastBaseline);
                    let alignment = content_align.unwrap_or(align);
                    if let Some((key, distance)) = item_baseline(&f, BaselineAxis::Row, alignment, i.row, false, axes) {
                        participate(
                            index,
                            key,
                            distance,
                            self_baseline,
                            anchors_baseline(align, alignment, stretches(child, align)),
                            (definite.is_none()).then_some(contribution),
                        );
                    }
                }
            }
            i.fragment = Some(f);
        }
        // The items of a subgrid share the baselines of the rows it is in with the items beside
        // it (css-align-3 §9.1). Where one of these reaches further than the subgrid's own did,
        // the subgrid needs more room than it was measured with.
        for (_, baselines, ..) in &sharing {
            for &(key, distance) in baselines {
                add_baseline(&mut groups, key, distance, true);
            }
        }
        for (baselines, _) in orthogonal_sharing.values() {
            for &(key, distance) in baselines {
                add_baseline(&mut groups, key, distance, true);
            }
        }
        for (&index, (baselines, measured_rows)) in &orthogonal_sharing {
            if *measured_rows && reaches_further(&groups, baselines) && self.budget.take(1, 0) {
                let item = &items[index];
                let across = Across {
                    parent: parent_columns,
                    axis: &x,
                    align: s.justify_items,
                    slot: item.col,
                };
                row_contributions.extend(self.subgrid_column_contributions(
                    item.id,
                    item.row,
                    parent_rows,
                    Some(across),
                    Some(ColumnBaselineProbe {
                        shared: &groups,
                        measured: &mut Vec::new(),
                    }),
                ));
            }
        }
        for (index, baselines, forced, unsized_rows, justify) in &sharing {
            if !reaches_further(&groups, baselines) {
                continue;
            }
            if !unsized_rows {
                reflow.push((*index, *forced, *justify));
                continue;
            }
            if !self.budget.take(1, 0) {
                break;
            }
            let i = &items[*index];
            let width = x.extent(i.col);
            let mut context = Subgrid::default();
            if i.subgridded[0] {
                context.columns = Some(self.inherit_tracks(i.id, parent_columns, &x, i.col, width).0);
            }
            let rows = self.inherit_tracks(i.id, parent_rows, &y, i.row, width).0;
            let gap = rows.gap;
            context.row_baselines = self.baselines_within(i.id, parent_rows, i.row, gap, width, &groups);
            context.rows = Some(rows);
            self.subgrid = Some((i.id, context));
            self.grid_item(i.id, ContainingBlock { width, height: None }, *forced, None, axes);
            if let Some((_, context)) = self.subgrid.take() {
                project_contributions(
                    i.row,
                    context.row_contributions,
                    false,
                    parent_rows.edges(self, i.id, width),
                    (gap - y.gap) * 0.5,
                    &mut row_contributions,
                    &mut self.budget,
                );
            }
        }
        // CSS Align 3 §§9.1–9.3: a group of orthogonal peers in a row
        // synthesizes baselines in the alignment context's writing mode.
        // A lone item facing the opposite edge keeps its self fallback.
        let shared_rows: Vec<_> = groups
            .iter()
            .filter(|(key, group)| key.orthogonal_row && group.members > 1)
            .map(|(&key, &group)| (key, group.distance))
            .collect();
        for (key, distance) in shared_rows {
            let alongside = BaselineGroup {
                orthogonal_row: false,
                ..key
            };
            if let Some(group) = groups.get_mut(&alongside) {
                group.distance = group.distance.max(distance);
                let shared = group.distance;
                groups.get_mut(&key).unwrap().distance = shared;
            }
        }
        // CSS Align 3 §§4.2, 9.3: safe self-end/start applies to
        // the whole baseline group. When aligned to inline-end, the
        // largest start-side overflow displaces every member equally.
        let mut overflow = HashMap::new();
        for &(index, key, distance, self_aligned, _) in &participants {
            if key.axis == BaselineAxis::Column && self_aligned && key.reversed != (s.direction == Direction::Rtl) {
                let item = &items[index];
                let width = item.fragment.as_ref().unwrap().margin_box().width;
                let excess = width + (groups[&key].distance - distance) - x.extent(item.col);
                if excess > 0. {
                    let shift = overflow.entry(key).or_insert(0f32);
                    *shift = shift.max(excess);
                }
            }
        }
        for (index, key, distance, self_aligned, contribution) in participants {
            let item = &mut items[index];
            let f = item.fragment.as_mut().unwrap();
            let group = &groups[&key];
            if key.orthogonal_row {
                item.shared_orthogonal_baseline = group.members > 1;
            }
            if !group.anchored {
                continue;
            }
            let shim = group.distance - distance;
            if let Some(contribution) = contribution {
                let (_, minimum, maximum) = &mut row_contributions[contribution];
                *minimum += shim;
                *maximum += shim;
                if let Some(min_content) = orthogonal_min_content.get_mut(&contribution) {
                    *min_content += shim;
                }
            }
            if key.axis == BaselineAxis::Row && !self_aligned {
                item.last_content_baseline = f.style.align_content == A::LastBaseline;
            }
            match (key.axis, key.reversed, self_aligned) {
                (BaselineAxis::Column, reversed, true) => {
                    let shift = shim - overflow.get(&key).copied().unwrap_or_default();
                    f.content.x += if reversed { -shift } else { shift };
                }
                (BaselineAxis::Column, reversed, false) => {
                    let child = self.tree.get(item.id);
                    let logical = axes.style(&child.style);
                    let t = &logical;
                    let justify = if t.justify_self == A::Auto {
                        s.justify_items
                    } else {
                        t.justify_self
                    };
                    let stretch = t.width.is_auto() && stretches_inline(child, justify);
                    let old_width = f.margin_box().width;
                    if reversed {
                        f.padding.right += shim;
                    } else {
                        f.padding.left += shim;
                        f.content.x += shim;
                    }
                    let width = x.extent(item.col);
                    if stretch {
                        let natural = f.content.width;
                        let edge = f.padding.horizontal() + f.border.horizontal();
                        let min = content_size(resolve_size(t.min_width, Some(width)).unwrap_or_default(), t, edge);
                        let max = content_size(resolve_max(t.max_width, Some(width)), t, edge);
                        f.content.width = clamp((width - edge - f.margin.horizontal()).max(0.), min, max);
                        // A reflow at the stretched width already places
                        // vertical-rl columns against the right edge. Move
                        // only the difference to the requested edge.
                        let from_right = item.needs_height && GridAxes(t.writing_mode).reversed();
                        let extra = (f.content.width - natural).max(0.);
                        item.column_content_offset = match (from_right, reversed) {
                            (false, true) => extra,
                            (true, false) => -extra,
                            _ => 0.,
                        };
                    }
                    let from_right = if stretch {
                        s.direction == Direction::Rtl
                    } else {
                        reversed
                    };
                    if from_right {
                        f.content.x += old_width - f.margin_box().width;
                    }
                }
                (BaselineAxis::Row, true, false) => {
                    f.padding.bottom += shim;
                }
                (BaselineAxis::Row, false, false) => {
                    f.padding.top += shim;
                    f.content.y += shim;
                }
                (BaselineAxis::Row, reversed, true) => f.content.y += if reversed { -shim } else { shim },
            }
        }
        let content_height = if vertical {
            packed_extent
        } else if let Some(height) = definite {
            height
        } else {
            let mut sizes = Vec::new();
            for (index, &(row, minimum, height)) in row_contributions.iter().enumerate() {
                let min_content = orthogonal_min_content.get(&index).copied().unwrap_or(height);
                sizes.extend(contributions(row, rows).map(|row| (row, minimum, min_content, height)));
            }
            y.size(&mut sizes, TrackSizing::Layout);
            let height = y.finish(align_content);
            settle(&mut y, &mut sizes, height);
            height
        };
        if horizontal && direction.track_reverse && s.is_scroll_container() {
            y.reverse_overflow(align_content);
        }
        // CSS Grid §12.1: intrinsic rows can change an item's inline
        // contribution. Size the columns again once, then remeasure the rows
        // at those widths. Leave the original layout budget charged for the
        // first pass so nested grids cannot cause unbounded work.
        if standalone && updated_widths.is_none() && !self.budget.truncated {
            let mut updated = HashMap::new();
            for item in items.iter().filter(|item| {
                item.needs_height && !item.subgridded[0] && item.col.range().any(|j| measured_track(&x.tracks[j]))
            }) {
                let child = self.tree.get(item.id);
                let align = if child.style.align_self == A::Auto {
                    align_items
                } else {
                    child.style.align_self
                };
                let widths = self.grid_item_intrinsic_inline(item.id, Some(y.extent(item.row)), align, axes);
                if widths != self.grid_item_intrinsic_inline(item.id, None, align, axes) {
                    updated.insert(item.id, widths);
                }
            }
            if !updated.is_empty() {
                drop(items);
                return self.grid_with_rows(id, b, cb, axes, edges, Some(&updated));
            }
        }
        // Siblings and free space can grow the measured rows. Lay out
        // subgrid descendants against those final sizes and percentage bases.
        let mut repack = horizontal && !reflow.is_empty();
        if horizontal {
            // A replaced item's percentage height can transfer through its
            // natural ratio to its stack width. Resolve before alignment so
            // following items use that width as well.
            for i in items.iter_mut().filter(|i| i.needs_height) {
                let child = self.tree.get(i.id);
                if child.style.width.is_auto() && matches!(child.kind, BoxKind::Replaced(_)) {
                    let area = ContainingBlock {
                        width: x.extent(i.col),
                        height: Some(y.extent(i.row)),
                    };
                    i.fragment = Some(self.grid_item(i.id, area, None, None, axes));
                    i.needs_height = false;
                    repack = true;
                }
            }
        }
        let parent_rows = ParentAxis {
            gap: y.gap,
            ..parent_rows
        };
        for (index, mut forced, justify) in reflow {
            let i = &mut items[index];
            let child = self.tree.get(i.id);
            let parallel = GridAxes(child.style.writing_mode).vertical() == axes.vertical();
            let width = x.extent(i.col);
            let height = y.extent(i.row);
            let mut context = Subgrid::default();
            if i.subgridded[0] {
                let (tracks, _) = self.inherit_tracks(i.id, parent_columns, &x, i.col, width);
                context.set(parallel, tracks);
            }
            let (tracks, stretch) = self.inherit_tracks(i.id, parent_rows, &y, i.row, width);
            // The children of a row subgrid share the parent's baseline
            // groups. Account for the same insets used by the track slice.
            if parallel && !parent_rows.reversed_in(child) {
                context.row_baselines = self.baselines_within(i.id, parent_rows, i.row, tracks.gap, width, &groups);
            } else if let Some((baselines, _)) = orthogonal_sharing.remove(&index) {
                let insets = parent_rows.baseline_insets(self, i.id, tracks.gap, width);
                context.column_baselines =
                    self.column_baselines_within(i.id, parent_rows, i.row, insets, &groups, &baselines);
            }
            context.set(!parallel, tracks);
            if horizontal
                && !axes.vertical()
                && parallel
                && let Some(rows) = &context.rows
            {
                forced = self.row_subgrid_width(i.id, rows, width);
            }
            self.subgrid = Some((i.id, context));
            let mut f = self.grid_item(
                i.id,
                ContainingBlock {
                    width,
                    height: Some(height),
                },
                forced,
                stretch,
                axes,
            );
            self.subgrid = None;
            let measured = i.fragment.as_ref().unwrap();
            let grown = f.margin_box().width - measured.margin_box().width;
            f.content.x = measured.content.x;
            if !horizontal && grown != 0. {
                let free = width - measured.margin_box().width;
                let start = offset(justify, free - grown) - offset(justify, free);
                f.content.x += if s.direction == Direction::Rtl {
                    -start - grown
                } else {
                    start
                };
            }
            i.fragment = Some(f);
        }
        if repack {
            // Updated widths move all later items sharing these rows.
            ends.fill(0.);
            packed_extent = 0.;
            for i in &mut items {
                let f = i.fragment.as_mut().unwrap();
                if f.style.position.is_absolute() {
                    continue;
                }
                let rect = f.margin_box();
                let pos = ends[i.row.range()].iter().copied().fold(0., f32::max);
                f.content.x += inline_position(pos, rect.width) - rect.x;
                packed_extent = packed_extent.max(pos + rect.width);
                ends[i.row.range()].fill(pos + advance(rect.width, x.gap));
            }
        }
        if lanes {
            // Walk backwards so a spanning successor bounds the free space
            // of every predecessor. Use its original position, before alignment.
            let (content, available, gap) = if horizontal {
                (justify_content, cb.width, x.gap)
            } else {
                (align_content, cb.height.unwrap_or(packed_extent), y.gap)
            };
            let shift = if direction.fill_reverse
                && available < packed_extent
                && matches!(
                    content,
                    A::Start | A::SafeCenter | A::SafeEnd | A::SafeFlexEnd | A::SafeFlexStart
                ) {
                available - packed_extent
            } else {
                flex::distribute(
                    content,
                    available - packed_extent,
                    1,
                    false,
                    horizontal && s.direction == Direction::Rtl,
                )
                .0
            };
            let follows_flow = matches!(content, A::Stretch | A::Normal | A::FlexStart);
            let limit = if follows_flow {
                available.max(packed_extent)
            } else {
                packed_extent
            };
            // CSS Grid 3 §6.3: normal and stretch align to flow-start,
            // which remains the far content edge when the stack overflows.
            let reverse_edge = if follows_flow { available } else { packed_extent };
            ends.fill(limit);
            // Backfilled items can precede earlier siblings. Align in
            // stack order without changing painting order.
            let order = openings.as_ref().map(|_| {
                let mut order: Vec<_> = (0..items.len()).collect();
                let position = |i: &Item| {
                    let rect = i.fragment.as_ref().unwrap().margin_box();
                    if horizontal {
                        inline_position(rect.x, rect.width)
                    } else {
                        rect.y
                    }
                };
                order.sort_by(|&a, &b| position(&items[a]).total_cmp(&position(&items[b])));
                order
            });
            for index in (0..items.len()).rev() {
                let i = &mut items[order.as_ref().map_or(index, |indices| indices[index])];
                let f = i.fragment.as_mut().unwrap();
                let logical = axes.style(&f.style);
                let t = &logical;
                if t.position.is_absolute() {
                    continue;
                }
                let rect = f.margin_box();
                let (slot, pos, size, own, parent, auto) = if horizontal {
                    (
                        i.row,
                        inline_position(rect.x, rect.width),
                        rect.width,
                        t.justify_self,
                        s.justify_items,
                        t.width.is_auto(),
                    )
                } else {
                    (
                        i.col,
                        rect.y,
                        rect.height,
                        t.align_self,
                        s.align_items,
                        t.height.is_auto(),
                    )
                };
                let next = ends[slot.range()].iter().copied().fold(limit, f32::min);
                ends[slot.range()].fill(pos - gap);
                let free = (next - pos - size).max(0.);
                let align = if own == A::Auto { parent } else { own };
                let align = flow_alignment(align, direction.fill_reverse);
                if free > 0. && auto && align == A::Stretch && !t.grid_columns.subgrid && !t.grid_rows.subgrid {
                    let width = f.content.width + if horizontal { free } else { 0. };
                    let height = f.content.height + if vertical { free } else { 0. };
                    let area = ContainingBlock {
                        width: if horizontal { cb.width } else { x.extent(i.col) },
                        height: if horizontal { Some(y.extent(i.row)) } else { cb.height },
                    };
                    let mut stretched = self.grid_item(i.id, area, Some(width), Some(height), axes);
                    stretched.content.x = f.content.x;
                    stretched.content.y = f.content.y;
                    *f = stretched;
                }
                // Reverse the alignment area, keeping physical start/end
                // relative to the container and normal at the packing edge.
                let used = if horizontal {
                    f.margin_box().width
                } else {
                    f.margin_box().height
                };
                let remaining = (size + free - used).max(0.);
                let origin = if direction.fill_reverse {
                    reverse_edge - pos - size - free
                } else {
                    pos
                };
                let within = if direction.fill_reverse && align == A::Normal {
                    remaining
                } else {
                    flex::distribute(align, remaining, 1, false, false).0
                };
                let delta = shift + origin + within - pos;
                if horizontal {
                    f.content.x += inline_position(pos + delta, f.margin_box().width) - rect.x;
                } else {
                    f.content.y += delta;
                }
            }
        }
        if let Some(node) = b.node {
            let used = |inherited: Option<&Inherited>, own, axis, before, fitted: &Option<(_, Vec<_>)>| {
                let Some(inherited) = inherited else {
                    return used_tracks(own, axis, before, fitted.as_ref().map(|(_, removed)| &removed[..]));
                };
                let count = inherited.tracks.len();
                let names = subgrid_names(own, count)
                    .flat_map(|(name, lines)| lines.map(move |line| (line, name.clone())))
                    .filter(|(line, _)| *line <= count);
                UsedTracks {
                    sizes: Vec::new(),
                    names: names.collect(),
                    subgrid: Some(count),
                }
            };
            // The stack axis of lanes has no tracks.
            let columns = (!horizontal).then(|| used(cx, written.0, &x, left, &fitted_x));
            let rows = (!vertical).then(|| used(cy, written.1, &y, top, &fitted_y));
            self.grids.insert(node, [columns, rows]);
        }
        let mut flex_baselines = if vertical && s.writing_mode == WritingMode::HorizontalTb {
            lane_baselines(&items, &lane_edges)
        } else {
            [None; 2]
        };
        // CSS Grid 2 §11.6: a nonempty grid can synthesize a baseline
        // from an item in its first or last occupied row.
        let edge_items = (!vertical && !axes.vertical()).then(|| {
            let in_flow = items
                .iter()
                .enumerate()
                .filter(|(_, item)| !self.tree.get(item.id).style.position.is_absolute());
            let first = in_flow
                .clone()
                .min_by_key(|(_, item)| (item.row.range().start, item.col.range().start));
            let last =
                in_flow.max_by_key(|(_, item)| (item.row.range().end, item.row.range().start, item.col.range().start));
            [first.map(|(index, _)| index), last.map(|(index, _)| index)]
        });
        let block_size = cb.height.unwrap_or(content_height);
        let p = if axes.vertical() { p } else { padding(s, cb.width) };
        let inline_edges = if s.direction == Direction::Rtl {
            (p.right, p.left)
        } else {
            (p.left, p.right)
        };
        // CSS Grid §9.1. Once placed on either axis, auto lines on the
        // other axis are the padding edges. A wholly unplaced child uses
        // the content box for its static position (§9.2).
        let grid_area = |t: &ComputedValues, col: Slot, row: Slot| {
            let (start, width) = x.static_area(
                col,
                left,
                cb.width,
                inline_edges,
                &t.grid_column_start,
                &t.grid_column_end,
            );
            let (at, height) = y.static_area(
                row,
                top,
                block_size,
                (p.top, p.bottom),
                &t.grid_row_start,
                &t.grid_row_end,
            );
            Rect::new(inline_position(start, width), at, width, height)
        };
        let positioned =
            s.position != Position::Static || s.contain.any || s.is_transformed() || s.will_change.transform;
        let children: Vec<_> = items
            .into_iter()
            .map(|i| {
                let mut f = i.fragment.unwrap();
                let logical = axes.style(&f.style);
                let t = &logical;
                let align = if t.align_self == A::Auto {
                    align_items
                } else {
                    t.align_self
                };
                // CSS Align 3 §4.2: without a compatible peer, a first or
                // last baseline falls back to the item's own start or end.
                let align = if !s.grid_flow.lanes
                    && axes.vertical()
                    && t.writing_mode == WritingMode::HorizontalTb
                    && !t.position.is_absolute()
                    && !i.shared_orthogonal_baseline
                {
                    match align {
                        A::Baseline => A::SelfStart,
                        A::LastBaseline => A::SelfEnd,
                        _ => align,
                    }
                } else {
                    align
                };
                let align = block_alignment(flow_alignment(align, reverse_y), axes, t);
                if t.position.is_absolute() {
                    let placed = positioned
                        && t.position == Position::Absolute
                        && (i.col.start.is_some() || i.row.start.is_some());
                    let justify = if t.justify_self == A::Auto {
                        s.justify_items
                    } else {
                        t.justify_self
                    };
                    // Normal static alignment follows the packing origin.
                    // Explicit start/end remain relative to the container.
                    let static_align = |a, reverse| match a {
                        A::Normal | A::Stretch if reverse => A::End,
                        _ => a,
                    };
                    let justify = if lanes {
                        static_align(flow_alignment(justify, reverse_x), reverse_x)
                    } else {
                        justify
                    };
                    let align = static_align(align, reverse_y);
                    f.kind = FragmentKind::GridPlaceholder(i.id, justify, align, s.direction, placed);
                    f.content = if placed {
                        grid_area(t, i.col, i.row)
                    } else {
                        Rect::new(0., 0., cb.width, block_size)
                    };
                } else if !vertical {
                    let height = y.extent(i.row);
                    let auto_margins = usize::from(t.margin_top.is_auto()) + usize::from(t.margin_bottom.is_auto());
                    // The rows of the grid have given a subgrid in them its height.
                    let stretch = auto_margins == 0
                        && !i.subgridded[1]
                        && stretches(self.tree.get(i.id), align)
                        && t.height.is_auto();
                    let target = stretch.then(|| {
                        let edge = f.padding.vertical() + f.border.vertical();
                        let min = resolve_size(t.min_height, Some(height)).map_or(0., |v| content_size(v, t, edge));
                        let max = content_size(resolve_max(t.max_height, Some(height)), t, edge);
                        clamp((height - edge - f.margin.vertical()).max(0.), min, max)
                    });
                    let natural = f.content.height;
                    if i.needs_height
                        || ((axes.vertical()
                            || matches!(
                                t.display,
                                Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
                            ))
                            && target.is_some_and(|h| h != f.content.height))
                    {
                        let area = ContainingBlock {
                            width: x.extent(i.col),
                            height: Some(height),
                        };
                        let forced = i.transfers.is_none().then_some(f.content.width);
                        if i.subgridded[0] {
                            let (tracks, _) = self.inherit_tracks(i.id, parent_columns, &x, i.col, area.width);
                            let parallel = GridAxes(t.writing_mode).vertical() == axes.vertical();
                            let mut context = Subgrid::default();
                            context.set(parallel, tracks);
                            self.subgrid = Some((i.id, context));
                        }
                        let resolved = self.grid_item(i.id, area, forced, target, axes);
                        self.subgrid = None;
                        if let Some(justify) = i.transfers {
                            let grown = resolved.content.width - f.content.width;
                            let free = area.width - f.margin_box().width;
                            let start = offset(justify, free - grown) - offset(justify, free);
                            f.content.x += if s.direction == Direction::Rtl {
                                -start - grown
                            } else {
                                start
                            };
                            f.content.width = resolved.content.width;
                        }
                        f.children = resolved.children;
                        f.content.height = resolved.content.height;
                    } else if let Some(h) = target {
                        if h > natural && !i.last_content_baseline {
                            let children = Arc::make_mut(&mut f.children);
                            super::centre_content(t, h - natural, children);
                        }
                        f.content.height = h;
                    }
                    // CSS Grid 2 §6.2 and CSS Position 3 §3.1: the used
                    // stretched height is definite for relative insets, even
                    // when none of the item's contents needed a second layout.
                    if stretch && !axes.vertical() {
                        let edge = f.padding.vertical() + f.border.vertical();
                        let height = if t.box_sizing == BoxSizing::BorderBox {
                            f.content.height + edge
                        } else {
                            f.content.height
                        };
                        Arc::make_mut(&mut f.style).height = ComputedLengthOrAuto::Length(ComputedLength::Px(height));
                    }
                    // CSS Align 3 §9: after stretch (including a reflow),
                    // keep a last baseline at the item's own block-end.
                    if i.last_content_baseline && f.content.height > natural {
                        let extra = f.content.height - natural;
                        let reversed = GridAxes(t.writing_mode).reversed();
                        shift_baseline_content(&mut f, if reversed { -extra } else { extra });
                    }
                    shift_baseline_content(&mut f, i.column_content_offset);
                    if auto_margins > 0 {
                        if t.margin_top.is_auto() {
                            f.content.y += (height - f.margin_box().height).max(0.) / auto_margins as f32;
                        }
                        f.content.y += y.offsets[i.row.range().start];
                        return Fragment::Box(f);
                    }
                    f.content.y += y.offsets[i.row.range().start] + offset(align, height - f.margin_box().height);
                }
                Fragment::Box(f)
            })
            .collect();
        if let Some(edge_items) = edge_items {
            for (index, item) in edge_items.into_iter().enumerate() {
                if let Some(Fragment::Box(item)) = item.map(|i| &children[i]) {
                    let natural = |child: &Fragment| match child {
                        Fragment::Box(b) if !b.style.position.is_absolute() => {
                            crate::inline::natural_flex_baseline(b, index != 0)
                        }
                        _ => None,
                    };
                    let baseline = if index == 0 {
                        children.iter().find_map(natural)
                    } else {
                        children.iter().rev().find_map(natural)
                    };
                    flex_baselines[index] = Some(baseline.unwrap_or_else(|| item.border_box().bottom()));
                }
            }
        }
        if positioned {
            // Resolve descendant line numbers before auto-fit compaction,
            // just as for direct children in collapse_empty.
            let original_columns = fitted_x.as_ref().map(|_| Lines::new(written.0, s, true));
            let original_rows = fitted_y.as_ref().map(|_| Lines::new(written.1, s, false));
            let columns = original_columns.as_ref().unwrap_or(columns);
            let rows = original_rows.as_ref().unwrap_or(row_lines);
            let compact = |slot: &mut Slot, fitted: &Option<(_, Vec<usize>)>, before| {
                if let Some((_, removed)) = fitted {
                    slot.remap_lines(|line| {
                        line - removed[line.saturating_sub(ORIGIN - before).min(removed.len() - 1)]
                    });
                }
            };
            // Keep the normal-flow placeholder intact. Only the containing
            // block changes for an abspos inside an in-flow grid item.
            for child in &children {
                if let Fragment::Box(item) = child
                    && item.style.position == Position::Static
                    && !crate::positioned::holds_fixed(item)
                {
                    absolute_descendants(&item.children, &mut |id, t| {
                        let mut col = columns.slot(&t.grid_column_start, &t.grid_column_end);
                        let mut row = rows.slot(&t.grid_row_start, &t.grid_row_end);
                        if col.start.is_none() && row.start.is_none() {
                            return;
                        }
                        compact(&mut col, &fitted_x, left);
                        compact(&mut row, &fitted_y, top);
                        let mut area = grid_area(t, col, row).translate(p.left, p.top);
                        if axes.vertical() {
                            if axes.reversed() {
                                area.y = block_size + p.vertical() - area.bottom();
                            }
                            area = Rect::new(area.y, area.x, area.height, area.width);
                        }
                        self.grid_areas.insert(id, area);
                    });
                }
            }
        }
        if inherited.rows.is_some() {
            inherited.row_contributions = row_contributions;
            inherited.row_baselines = groups
                .iter()
                .filter(|(key, group)| key.axis == BaselineAxis::Row && group.anchored)
                .map(|(key, group)| (key.line, key.reversed, group.distance))
                .collect();
            self.subgrid = Some((id, inherited));
        }
        Flow {
            flex_baselines,
            children,
            content_height,
            margins: CollapsedBlockMargins::default(),
        }
    }
}
