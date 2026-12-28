//! What a subgrid takes from the tracks of its parent, and what it asks of them (css-grid-2 §9).
use super::*;
use crate::box_tree::LayoutBox;

/// One axis of a parent grid, as its subgrids meet it.
#[derive(Clone, Copy)]
pub(super) struct ParentAxis<'a> {
    pub lines: &'a Lines,
    /// The implicit tracks before the explicit ones.
    pub before: usize,
    pub gap: f32,
    /// Whether the tracks are the parent's rows.
    pub rows: bool,
    pub axes: GridAxes,
    /// The direction in which the parent's columns run.
    pub direction: Direction,
}

/// The other axis of the parent, with its tracks as far as they are known.
#[derive(Clone, Copy)]
pub(super) struct Across<'a> {
    pub parent: ParentAxis<'a>,
    pub axis: &'a Axis,
    /// The `align-items` or `justify-items` of the parent in this axis.
    pub align: A,
    pub slot: Slot,
}

pub(super) struct ColumnBaselineProbe<'a> {
    pub shared: &'a RowBaselines,
    pub measured: &'a mut Vec<(BaselineGroup, f32)>,
}

impl ParentAxis<'_> {
    /// Whether it is the child's columns that lie along this axis. Those of an orthogonal child
    /// lie along its parent's rows.
    fn along_columns(self, child: &LayoutBox) -> bool {
        let parallel = GridAxes(child.style.writing_mode).vertical() == self.axes.vertical();
        parallel != self.rows
    }

    /// Whether the child is a subgrid in this axis, and then whether in its columns.
    pub fn subgridded_by(self, child: &LayoutBox) -> Option<bool> {
        let columns = self.along_columns(child);
        let tracks = if columns {
            &child.style.grid_columns
        } else {
            &child.style.grid_rows
        };
        (tracks.subgrid && child.uses_grid_layout()).then_some(columns)
    }

    /// Whether the child counts its lines from the other end (§9: line numbers follow the
    /// subgrid's own writing mode).
    pub fn reversed_in(self, child: &LayoutBox) -> bool {
        let axes = GridAxes(child.style.writing_mode);
        let own = if self.along_columns(child) {
            axes.direction(child.style.direction) == Direction::Rtl
        } else {
            axes.reversed()
        };
        let parent = if self.rows {
            self.axes.reversed()
        } else {
            self.direction == Direction::Rtl
        };
        own != parent
    }

    /// The child's margin, border and padding at the start and the end of its span.
    pub fn edges(self, layout: &Layout<'_>, id: BoxId, basis: f32) -> (f32, f32) {
        let (p, b) = layout.grid_edges(id, basis, self.axes);
        let m = margins_auto_zero(&self.axes.style(&layout.tree.get(id).style), basis);
        if self.rows {
            (p.top + b.top + m.top, p.bottom + b.bottom + m.bottom)
        } else {
            let (left, right) = (p.left + b.left + m.left, p.right + b.right + m.right);
            if self.direction == Direction::Rtl {
                (right, left)
            } else {
                (left, right)
            }
        }
    }

    /// The gutter between the rows of a child, as far as its tracks have no sizes yet.
    pub fn row_gap_within(self, child: &LayoutBox) -> f32 {
        child.style.row_gap.resolve(None).unwrap_or(self.gap)
    }

    pub fn baseline_insets(self, layout: &Layout<'_>, id: BoxId, gap: f32, basis: f32) -> BaselineInsets {
        BaselineInsets {
            edges: self.edges(layout, id, basis),
            delta: (gap - self.gap) * 0.5,
        }
    }
}

/// How far the lines of a subgrid's rows are inside those of its parent, from above and below.
pub(super) struct BaselineInsets {
    edges: (f32, f32),
    delta: f32,
}

impl BaselineInsets {
    pub fn at(&self, line: usize, last: bool, span: usize) -> f32 {
        match (line, last) {
            (0, false) => self.edges.0,
            (line, true) if line == span => self.edges.1,
            _ => self.delta,
        }
    }
}

impl Subgrid {
    pub(super) fn set(&mut self, columns: bool, tracks: Inherited) {
        if columns {
            self.columns = Some(tracks);
        } else {
            self.rows = Some(tracks);
        }
    }
}

impl Layout<'_> {
    /// Whether the physical width and height of a box are those of its parent's tracks. §9: a
    /// subgrid is always stretched in its subgridded axes, and its own sizes and their limits
    /// do not count there.
    pub(in crate::flow) fn subgridded_sizes(&self, id: BoxId) -> (bool, bool) {
        let Some((_, context)) = self.subgrid.as_ref().filter(|(target, _)| *target == id) else {
            return (false, false);
        };
        let sized = |tracks: &Option<Inherited>| {
            tracks
                .as_ref()
                .is_some_and(|tracks| !tracks.tracks.contains(&GridTrack::AUTO))
        };
        let (inline, block) = (sized(&context.columns), sized(&context.rows));
        if GridAxes(self.tree.get(id).style.writing_mode).vertical() {
            (block, inline)
        } else {
            (inline, block)
        }
    }

    /// The parent's tracks in `slot` as the child's own, and the size of its content box there
    /// if all of them are known.
    pub(super) fn inherit_tracks(
        &mut self,
        id: BoxId,
        parent: ParentAxis<'_>,
        axis: &Axis,
        slot: Slot,
        basis: f32,
    ) -> (Inherited, Option<f32>) {
        let child = self.tree.get(id);
        let columns = parent.along_columns(child);
        let reverse = parent.reversed_in(child);
        let lines = parent
            .lines
            .inherit(slot, parent.before, reverse, &child.style, columns, &mut self.budget);
        let mut edges = parent.edges(self, id, basis);
        if reverse {
            edges = (edges.1, edges.0);
        }
        let size = axis
            .known_extent(slot)
            .map(|extent| (extent - edges.0 - edges.1).max(0.));
        let gap = if columns {
            child.style.column_gap
        } else {
            child.style.row_gap
        };
        (axis.slice(lines, slot, reverse, gap.resolve(size), edges), size)
    }

    /// The baselines of the parent's rows in `slot`, measured from the lines of a subgrid there.
    pub(super) fn baselines_within(
        &self,
        id: BoxId,
        parent: ParentAxis<'_>,
        slot: Slot,
        gap: f32,
        basis: f32,
        groups: &RowBaselines,
    ) -> Vec<(usize, bool, f32)> {
        let mut baselines = Vec::new();
        if groups.is_empty() {
            return baselines;
        }
        let insets = parent.baseline_insets(self, id, gap, basis);
        for (local, row) in slot.range().enumerate() {
            for last in [false, true] {
                let offset = usize::from(last);
                if let Some(group) = groups
                    .get(&BaselineGroup::row(row + offset, last))
                    .filter(|group| group.anchored)
                {
                    let line = local + offset;
                    baselines.push((line, last, group.distance - insets.at(line, last, slot.span)));
                }
            }
        }
        baselines
    }

    pub(super) fn column_baselines_within(
        &self,
        id: BoxId,
        parent: ParentAxis<'_>,
        slot: Slot,
        insets: BaselineInsets,
        groups: &RowBaselines,
        measured: &[(BaselineGroup, f32)],
    ) -> RowBaselines {
        let reverse = parent.reversed_in(self.tree.get(id));
        let start = slot.start.unwrap_or_default();
        measured
            .iter()
            .filter_map(|&(key, _)| {
                let line = key.line.checked_sub(start).filter(|&line| line <= slot.span)?;
                let distance = groups.get(&key)?.distance - insets.at(line, key.reversed, slot.span);
                let key = BaselineGroup {
                    axis: BaselineAxis::Column,
                    line: if reverse { slot.span - line } else { line },
                    reversed: key.reversed ^ parent.axes.reversed(),
                    orthogonal_row: false,
                };
                Some((
                    key,
                    SharedBaseline {
                        distance,
                        anchored: true,
                        members: 1,
                    },
                ))
            })
            .collect()
    }

    /// What the items of a subgrid ask of the parent's tracks in `slot`, or nothing if the child
    /// is no subgrid in that axis. `width` is the extent across rows, if these are rows.
    pub(super) fn subgrid_contributions(
        &mut self,
        id: BoxId,
        slot: Slot,
        parent: ParentAxis<'_>,
        across: Option<Across<'_>>,
        width: f32,
    ) -> Option<Vec<(Slot, f32, f32)>> {
        Some(if parent.subgridded_by(self.tree.get(id))? {
            self.subgrid_column_contributions(id, slot, parent, across, None)
        } else {
            self.subgrid_row_contributions(id, slot, parent, across, width, Vec::new())
                .row_contributions
        })
    }

    pub(super) fn subgrid_column_contributions(
        &mut self,
        id: BoxId,
        slot: Slot,
        parent: ParentAxis<'_>,
        across: Option<Across<'_>>,
        mut baseline: Option<ColumnBaselineProbe<'_>>,
    ) -> Vec<(Slot, f32, f32)> {
        let child = self.tree.get(id);
        let axes = GridAxes(child.style.writing_mode);
        let logical = axes.style(&child.style);
        let style = &logical;
        let direction = axes.direction(style.direction);
        let reverse = parent.reversed_in(child);
        let lines = parent
            .lines
            .inherit(slot, parent.before, reverse, style, true, &mut self.budget);
        let lanes = style.grid_flow.lanes && !style.grid_flow.column;
        let gap = style
            .column_gap
            .resolve(None)
            .unwrap_or(if style.column_gap.is_auto() { parent.gap } else { 0. });
        // What percentages of its items' heights are of: a ratio makes widths of them.
        let (p, b) = self.grid_edges(id, 0., axes);
        let edges = p.vertical() + b.vertical();
        let parent_height = across.and_then(|a| a.axis.known_extent(a.slot));
        let (height, lower, upper) = block_heights(style, parent_height, edges);
        let align = across.map_or(A::Normal, |a| {
            let own = if a.parent.rows {
                style.align_self
            } else {
                style.justify_self
            };
            if own == A::Auto { a.align } else { own }
        });
        let margin = margins_auto_zero(style, 0.);
        let stretch = parent_height
            .filter(|_| style.height.is_auto() && stretches(child, align))
            .map(|height| (height - edges - margin.vertical()).max(0.));
        let mut height = height.or(stretch).map(|height| clamp(height, lower, upper));
        // CSS Grid 2 §9.2: size a descendant against its area on the
        // standalone axis, including any resolved tracks passed through
        // intermediate subgrids.
        let inherited_rows = across
            .filter(|a| !lanes && a.parent.subgridded_by(child).is_some())
            .map(|a| {
                let (rows, size) = self.inherit_tracks(id, a.parent, a.axis, a.slot, 0.);
                height = size.or(height);
                rows
            });
        let down = AxisSpace::new(style, true, height, edges);
        let template = self.repeat_template(child, down, 0., true);
        let own_lines = Lines::new(&template, style, false);
        let row_lines = inherited_rows.as_ref().map_or(&own_lines, |rows| &rows.lines);
        let placement = self.grid_placement(child, &lines, row_lines, true, inherited_rows.is_some(), lanes);
        let own_rows = (!lanes).then(|| {
            Axis::new(
                inherited_rows.as_ref().map_or(&template.sizes[..], |rows| &rows.tracks),
                &style.grid_auto_rows.sizes,
                placement.top,
                placement.rows,
                inherited_rows.as_ref().map_or(down.gap, |rows| rows.gap),
                height,
            )
            .settled(style.align_content)
        });
        let columns = ParentAxis {
            lines: &lines,
            before: placement.left,
            gap,
            rows: false,
            axes,
            direction,
        };
        let mut inner = Vec::new();
        for item in placement.items.iter().filter(|item| item.fragment.is_none()) {
            let across = own_rows.as_ref().map(|axis| Across {
                parent: ParentAxis {
                    lines: row_lines,
                    before: placement.top,
                    gap: axis.gap,
                    rows: true,
                    ..columns
                },
                axis,
                align: style.align_items,
                slot: item.row,
            });
            if let Some(projected) = self.subgrid_contributions(item.id, item.col, columns, across, 0.) {
                inner.extend(unplaced(projected, item.col));
                continue;
            }
            let (mut min, mut max) = if lanes && !axes.vertical() {
                self.lane_item_widths(item.id, height)
            } else {
                let align = match self.tree.get(item.id).style.align_self {
                    A::Auto => style.align_items,
                    align => align,
                };
                self.item_contributions(item.id, across, align, axes)
            };
            // CSS Grid 2 §9 and §12.5: the descendants of a subgrid share
            // baseline groups along the inherited tracks, even when those
            // tracks are columns here and rows in the parent.
            if let Some(probe) = &mut baseline {
                let style = &self.tree.get(item.id).style;
                let align = if style.justify_self == A::Auto {
                    child.style.justify_items
                } else {
                    style.justify_self
                };
                if matches!(align, A::Baseline | A::LastBaseline)
                    && !style.margin_top.is_auto()
                    && !style.margin_bottom.is_auto()
                    && !percentage_height(style)
                    && self.budget.take(1, 0)
                {
                    let area = ContainingBlock {
                        width: max,
                        height: across.and_then(|a| a.axis.known_extent(a.slot)).or(height),
                    };
                    let fragment = self.grid_item(item.id, area, None, None, axes);
                    if let Some((local, distance)) = item_baseline(
                        &fragment,
                        BaselineAxis::Column,
                        align,
                        item.col,
                        direction == Direction::Rtl,
                        axes,
                    ) {
                        let line = if reverse { slot.span - local.line } else { local.line };
                        let last = local.reversed ^ parent.axes.reversed();
                        let key = BaselineGroup::row(slot.range().start + line, last);
                        let basis = parent_height.unwrap_or_default();
                        let insets = parent.baseline_insets(self, id, gap, basis);
                        let distance = distance + insets.at(line, last, slot.span);
                        probe.measured.push((key, distance));
                        if let Some(group) = probe.shared.get(&key) {
                            let shim = (group.distance - distance).max(0.);
                            min += shim;
                            max += shim;
                        }
                    }
                }
            }
            inner.push((item.col, min, max));
        }
        let mut projected = Vec::new();
        project_contributions(
            slot,
            inner,
            reverse,
            parent.edges(self, id, 0.),
            (gap - parent.gap) * 0.5,
            &mut projected,
            &mut self.budget,
        );
        projected
    }

    /// The columns of an orthogonal subgrid along the parent's rows. Where the rows still wait
    /// for their items, as large as the subgrid's own items make them: §12.1 has an item
    /// measured against rows of unknown size as if these had no limit.
    fn columns_along_rows(&mut self, id: BoxId, across: Across<'_>) -> (Inherited, Option<f32>) {
        let slot = across.slot;
        if across.axis.known_extent(slot).is_some() || !self.budget.take(across.axis.tracks.len(), 0) {
            return self.inherit_tracks(id, across.parent, across.axis, slot, 0.);
        }
        let mut axis = across.axis.clone();
        let mut sizes: Vec<_> = self
            .subgrid_column_contributions(id, slot, across.parent, None, None)
            .into_iter()
            .map(|(slot, min, max)| (slot, min, min, max))
            .collect();
        axis.size(&mut sizes, TrackSizing::MaxContent);
        axis.finish(A::Start);
        self.inherit_tracks(id, across.parent, &axis, slot, 0.)
    }

    /// The contributions of an item to the columns, with the row it is in as far as that is
    /// known. An orthogonal subgrid has its lines along the rows, and the tracks it takes from
    /// them tell which of its items share one.
    pub(super) fn item_contributions(
        &mut self,
        id: BoxId,
        across: Option<Across<'_>>,
        align: A,
        axes: GridAxes,
    ) -> (f32, f32) {
        let height = across.and_then(|a| a.axis.known_extent(a.slot));
        let Some(across) = across.filter(|a| a.parent.subgridded_by(self.tree.get(id)) == Some(true)) else {
            return self.grid_item_intrinsic_inline(id, height, align, axes);
        };
        let (columns, size) = self.columns_along_rows(id, across);
        let saved = self.subgrid.replace((
            id,
            Subgrid {
                columns: Some(columns),
                ..Subgrid::default()
            },
        ));
        let area = ContainingBlock {
            width: 0.,
            height: height.or(size),
        };
        let width = self.grid_item(id, area, None, size, axes).margin_box().width;
        self.subgrid = saved;
        (width, width)
    }

    /// The same for the rows of a subgrid, whose items have to be laid out to have a height,
    /// with `shared` baselines of the parent. Gives also the baselines of the subgrid's own
    /// items, each with its line in `slot`.
    pub(super) fn subgrid_row_contributions(
        &mut self,
        id: BoxId,
        slot: Slot,
        parent: ParentAxis<'_>,
        across: Option<Across<'_>>,
        width: f32,
        shared: Vec<(usize, bool, f32)>,
    ) -> Subgrid {
        let child = self.tree.get(id);
        let style = &child.style;
        let gap = parent.row_gap_within(child);
        let reverse = parent.reversed_in(child);
        let mut context = Subgrid {
            rows: Some(Inherited {
                lines: parent
                    .lines
                    .inherit(slot, parent.before, reverse, style, false, &mut self.budget),
                tracks: vec![GridTrack::AUTO; slot.span],
                gap,
            }),
            row_baselines: shared,
            ..Subgrid::default()
        };
        let mut area = ContainingBlock { width, height: None };
        let mut block = None;
        // The lines of an orthogonal subgrid run along its parent's rows, which bound them.
        if let Some(across) = across.filter(|_| !parent.rows) {
            area.height = across.axis.known_extent(across.slot);
            if across.parent.subgridded_by(child).is_some() {
                let (columns, size) = self.columns_along_rows(id, across);
                context.columns = Some(columns);
                area.height = area.height.or(size);
                block = size;
            }
            let logical = parent.axes.style(style);
            let align = match logical.align_self {
                A::Auto => across.align,
                align => align,
            };
            if block.is_none()
                && logical.height.is_auto()
                && !logical.margin_top.is_auto()
                && !logical.margin_bottom.is_auto()
                && stretches(child, align)
            {
                let edges = across.parent.edges(self, id, 0.);
                block = area.height.map(|height| (height - edges.0 - edges.1).max(0.));
            }
        }
        let saved = self.subgrid.replace((id, context));
        self.grid_item(id, area, None, block, parent.axes);
        let measured = std::mem::replace(&mut self.subgrid, saved);
        let mut projected = Vec::new();
        let mut result = Subgrid::default();
        if let Some((_, context)) = measured {
            if parent.rows && !reverse {
                let insets = parent.baseline_insets(self, id, gap, width);
                let outer = |(line, last, distance)| (line, last, distance + insets.at(line, last, slot.span));
                result.row_baselines = context.row_baselines.into_iter().map(outer).collect();
            }
            project_contributions(
                slot,
                context.row_contributions,
                reverse,
                parent.edges(self, id, width),
                (gap - parent.gap) * 0.5,
                &mut projected,
                &mut self.budget,
            );
        }
        result.row_contributions = projected;
        result
    }
}
