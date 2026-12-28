//! CSS 2.2 §17. Table grids, with anonymous rows and cells
//! (§17.2.1) for cells and inline runs outside a row. Keep only the real cells
//! of each row. A wide row and many short rows must not allocate their
//! Cartesian product. Captions precede the grid.

use super::*;
use lhtml_css::properties::{BorderCollapse, BorderStyle, EmptyCells, Overflow, TableLayout, VerticalAlign};
use lhtml_css::{Color, Rgba};

pub(crate) fn clear_table_wrapper_overflow(style: &mut Arc<ComputedValues>) {
    if style.overflow_not_visible() {
        let style = Arc::make_mut(style);
        style.overflow_x = Overflow::Visible;
        style.overflow_y = Overflow::Visible;
    }
}

/// CSS 2.2 §17.5.3: the baseline of a table's first row, from the top of the table's content.
/// Captions and later rows are outside the first baseline set.
pub(crate) fn first_table_row_baseline(children: &[Fragment]) -> Option<f32> {
    // The baseline that the row's cells share, else the bottom of the content edge of the lowest
    // cell. The space that `vertical-align` leaves around the lines belongs to the content.
    let row = |cells: &[Fragment], width: f32| {
        let mut fallback = None;
        let baseline = cells.iter().find_map(|child| {
            let Fragment::Box(cell) = child else { return None };
            if cell.style.display != Display::TableCell {
                return None;
            }
            let bottom = cell.padding_box().bottom() - padding(&cell.style, width).bottom;
            fallback = Some(fallback.map_or(bottom, |old: f32| old.max(bottom)));
            if !aligns_baseline(cell.style.vertical_align) {
                return None;
            }
            crate::inline::natural_flex_baseline(cell, false)
        });
        baseline.or(fallback)
    };
    children.iter().find_map(|child| {
        let Fragment::Box(b) = child else { return None };
        match b.style.display {
            Display::TableRow => Some(b.content.y + row(&b.children, b.content.width).unwrap_or(b.content.height)),
            // An anonymous row has no box of its own.
            Display::TableCell => row(children, b.content.width),
            Display::TableCaption | Display::TableColumn | Display::TableColumnGroup => None,
            _ => first_table_row_baseline(&b.children).map(|baseline| b.content.y + baseline),
        }
    })
}

#[derive(Clone, Copy)]
struct Group {
    id: BoxId,
    start: usize,
    end: usize,
}

#[derive(Clone, Copy, Default)]
struct Track {
    id: Option<BoxId>,
    group: Option<Group>,
}

impl Track {
    fn collapsed(&self, tree: &BoxTree) -> bool {
        [self.id, self.group.map(|g| g.id)]
            .into_iter()
            .flatten()
            .any(|id| tree.get(id).style.visibility == Visibility::Collapse)
    }

    fn remap(&mut self, offsets: &[usize]) {
        if let Some(g) = &mut self.group {
            g.start = offsets[g.start];
            g.end = offsets[g.end];
        }
    }

    fn first_group(&self, index: usize) -> Option<Group> {
        self.group.filter(|g| g.start == index)
    }
}

struct Grid {
    auto_width: bool,
    captions: Vec<BoxId>,
    outer_rows: Option<(usize, usize)>,
    rows: Vec<Track>,
    columns: Vec<Track>,
    cells: Vec<Vec<Cell>>,
    rtl: bool,
    collapsed: bool,
    spacing: [f32; 2],
}

struct Cell {
    columns: std::ops::Range<usize>,
    end_row: usize,
    wrapped: bool,
    clipped_x: bool,
    clipped_y: bool,
    /// Width of collapsed columns at the start of this span, used so the
    /// remaining fragment keeps the part that still lies in a visible track.
    clip_before: f32,
    id: BoxId,
    style: Arc<ComputedValues>,
    // Top, right, bottom, left. An adjoining pair gets the same winner.
    sides: [Side; 4],
}

#[derive(Clone, Copy, PartialEq)]
struct Side {
    width: f32,
    style: BorderStyle,
    color: Rgba,
    role: u8,
}

impl Side {
    // Collapse compares used border widths. Snap before tie-breaking
    // and before dividing the winning border between adjacent tracks.
    fn snapped(mut self) -> Self {
        if self.width > 0. {
            self.width = self.width.floor().max(1.);
        }
        self
    }

    fn from_box(style: &ComputedValues, role: u8) -> [Self; 4] {
        let side = |width, kind, color| Self {
            width,
            style: kind,
            color: style.resolve_color(color),
            role,
        };
        [
            side(style.border_top_width, style.border_top_style, style.border_top_color),
            side(
                style.border_right_width,
                style.border_right_style,
                style.border_right_color,
            ),
            side(
                style.border_bottom_width,
                style.border_bottom_style,
                style.border_bottom_color,
            ),
            side(
                style.border_left_width,
                style.border_left_style,
                style.border_left_color,
            ),
        ]
    }

    // CSS 2.2 §17.6.2.1. Hidden wins over every other border. Wider
    // borders win over narrower, then double..inset. If only colour
    // remains, a cell wins over a row, row group, column, column group
    // and table. Two sides of the same kind: the one further to the
    // left (right in rtl) and to the top is `self` here and keeps the edge.
    fn winner(self, other: Self) -> Self {
        use BorderStyle::*;
        let order = |s: Self| {
            let priority = match s.style {
                None => 0,
                Inset => 1,
                Groove => 2,
                Outset => 3,
                Ridge => 4,
                Dotted => 5,
                Dashed => 6,
                Solid => 7,
                Double => 8,
                Hidden => 9,
            };
            (s.style == Hidden, s.width, priority, s.role)
        };
        if order(other) > order(self) { other } else { self }
    }
}

impl Cell {
    // CSS Tables 3, row layout. A scrollable percentage-height block
    // contributes its minimum at a zero basis. A replaced child instead
    // contributes its intrinsic height. Both use the final row on pass two.
    fn percentage_pass(&self, tree: &BoxTree) -> Option<PercentagePass> {
        if self.wrapped {
            return None;
        }
        let mut pass = None;
        for &id in &tree.get(self.id).children {
            let child = tree.get(id);
            let s = &child.style;
            if s.position.is_absolute() || child.is_float() || !is_percentage(s.height) {
                continue;
            }
            if matches!(child.kind, BoxKind::Replaced(_)) {
                return Some(PercentagePass::Intrinsic);
            }
            if child.block_level && matches!(s.overflow_y, Overflow::Scroll | Overflow::Auto) {
                pass = Some(PercentagePass::Zero);
            }
        }
        pass
    }

    fn border(&self) -> Edges {
        let [top, right, bottom, left] = self.sides.map(|s| s.width);
        Edges {
            top,
            right,
            bottom,
            left,
        }
    }

    fn style(&self) -> Arc<ComputedValues> {
        let mut style = self.style.clone();
        if self.sides != Side::from_box(&style, 5) {
            // Resolve currentColor against the box which won the edge.
            self.set_borders(Arc::make_mut(&mut style));
        }
        style
    }

    /// Whether the cell has neither floating nor in-flow content. An element without content counts,
    /// and white space that collapses has no box (CSS 2.2 §17.6.1.1).
    fn is_empty(&self, tree: &BoxTree) -> bool {
        let cell = tree.get(self.id);
        !self.wrapped
            && matches!(cell.kind, BoxKind::Block)
            && cell
                .children
                .iter()
                .all(|&child| tree.get(child).style.position.is_absolute())
    }

    fn set_borders(&self, s: &mut ComputedValues) {
        let [top, right, bottom, left] = self.sides;
        s.border_top_width = top.width;
        s.border_right_width = right.width;
        s.border_bottom_width = bottom.width;
        s.border_left_width = left.width;
        s.border_top_style = top.style;
        s.border_right_style = right.style;
        s.border_bottom_style = bottom.style;
        s.border_left_style = left.style;
        s.border_top_color = Color::Rgba(top.color);
        s.border_right_color = Color::Rgba(right.color);
        s.border_bottom_color = Color::Rgba(bottom.color);
        s.border_left_color = Color::Rgba(left.color);
    }
}

impl Grid {
    fn new(tree: &BoxTree, id: BoxId) -> Option<Self> {
        use Display::{
            InlineTable, Table, TableCell, TableColumn, TableColumnGroup, TableFooterGroup, TableHeaderGroup, TableRow,
            TableRowGroup,
        };
        let table = tree.get(id);
        if !matches!(table.style.display, Table | InlineTable) {
            return None;
        }
        // §17.2.1 rule 3. An anonymous block (a run of inline content
        // between internal table boxes) stands in for an anonymous cell.
        let needs_cell = |id| {
            matches!(
                tree.get(id).style.display,
                Table | Display::Flex | Display::Grid | Display::FlowRoot
            )
        };
        let role = |id| {
            let b = tree.get(id);
            match b.kind {
                BoxKind::AnonymousBlock => Some(TableCell),
                // A misparented row or section has already acquired an
                // anonymous table. It still needs a cell in the outer grid.
                BoxKind::Block if needs_cell(id) && !b.is_float() && !b.style.position.is_absolute() => Some(TableCell),
                BoxKind::Block if !b.is_float() && !b.style.position.is_absolute() => Some(b.style.display),
                _ => None,
            }
        };
        // Row sections in source order: (group, rows), each row its own
        // box (or none when anonymous) and its cells.
        type Rows = Vec<(Option<BoxId>, Vec<BoxId>)>;
        let mut sections: Vec<(Option<BoxId>, Display, Rows)> = Vec::new();
        // Consecutive cells outside any row share one anonymous row.
        let add_cell = |rows: &mut Rows, cell, open: &mut bool| {
            match rows.last_mut() {
                Some((None, cells)) if *open => cells.push(cell),
                _ => rows.push((None, vec![cell])),
            }
            *open = true;
        };
        let mut captions = Vec::new();
        let mut columns = Vec::new();
        // HTML §4.9.3-4: a `col`, or a `colgroup` without `col` children,
        // stands for `span` columns.
        let spans = |id: BoxId| {
            tree.get(id)
                .node
                .and_then(|n| tree.spans.get(&n))
                .copied()
                .unwrap_or((1, 1))
        };
        let span = |id| spans(id).0;
        let mut open = false;
        // Box construction wraps explicit cells before inline runs become
        // anonymous blocks. Reopen generated sections and rows so adjacent
        // runs participate in the same row. Preserve authored boundaries.
        fn unwrap_track<'a>(tree: &'a BoxTree, id: &'a BoxId, display: Display) -> &'a [BoxId] {
            let b = tree.get(*id);
            // A ::before or ::after track has no DOM node, but owns a real row
            // or section. Only reopen anonymous wrappers from table fixup.
            if b.node.is_none() && b.style.content.is_none() && b.style.display == display {
                b.children.as_slice()
            } else {
                std::slice::from_ref(id)
            }
        }
        for &child in table
            .children
            .iter()
            .flat_map(|id| unwrap_track(tree, id, TableRowGroup))
            .flat_map(|id| unwrap_track(tree, id, TableRow))
        {
            // A positioned child belongs to the wrapper and takes no grid space.
            if tree.get(child).style.position.is_absolute() {
                continue;
            }
            match role(child)? {
                Display::TableCaption => {
                    open = false;
                    captions.push(child);
                }
                // Late columns in an anonymous table still need box-tree fixup.
                TableColumn | TableColumnGroup if table.node.is_none() && !sections.is_empty() => return None,
                TableColumn => {
                    if columns.len() + span(child) > MAX_FRAGMENTS {
                        return None;
                    }
                    let track = Track {
                        id: Some(child),
                        group: None,
                    };
                    columns.extend(std::iter::repeat_n(track, span(child)));
                }
                TableColumnGroup => {
                    let children = &tree.get(child).children;
                    let mut width = 0;
                    for &part in children {
                        if role(part)? != TableColumn {
                            return None;
                        }
                        width += span(part);
                    }
                    let start = columns.len();
                    let end = start + if children.is_empty() { span(child) } else { width };
                    if end > MAX_FRAGMENTS {
                        return None;
                    }
                    let group = Some(Group { id: child, start, end });
                    if children.is_empty() {
                        // An empty colgroup represents its span of columns.
                        columns.extend(std::iter::repeat_n(Track { id: None, group }, span(child)));
                    }
                    for &part in children {
                        columns.extend(std::iter::repeat_n(Track { id: Some(part), group }, span(part)));
                    }
                }
                TableRow => {
                    open = false;
                    match sections.last_mut() {
                        Some((None, _, rows)) => rows.push((Some(child), tree.get(child).children.clone())),
                        _ => sections.push((None, TableRow, vec![(Some(child), tree.get(child).children.clone())])),
                    }
                }
                TableCell => {
                    if !matches!(sections.last(), Some((None, ..))) {
                        sections.push((None, TableRow, Vec::new()));
                        open = false;
                    }
                    let rows = &mut sections.last_mut()?.2;
                    add_cell(rows, child, &mut open);
                }
                kind @ (TableRowGroup | TableHeaderGroup | TableFooterGroup) => {
                    open = false;
                    let mut rows = Rows::new();
                    let mut inner = false;
                    for &part in tree
                        .get(child)
                        .children
                        .iter()
                        .flat_map(|id| unwrap_track(tree, id, TableRow))
                    {
                        match role(part)? {
                            TableRow => {
                                inner = false;
                                rows.push((Some(part), tree.get(part).children.clone()));
                            }
                            TableCell => add_cell(&mut rows, part, &mut inner),
                            _ => return None,
                        }
                    }
                    if rows.is_empty() {
                        continue;
                    }
                    sections.push((Some(child), kind, rows));
                }
                _ => return None,
            }
        }
        // §17.2. The first header group comes before, and the first
        // footer group after, every other row and row group.
        if let Some(i) = sections.iter().position(|s| s.1 == TableHeaderGroup) {
            let header = sections.remove(i);
            sections.insert(0, header);
        }
        if let Some(i) = sections.iter().position(|s| s.1 == TableFooterGroup) {
            let footer = sections.remove(i);
            sections.push(footer);
        }
        let mut rows = Vec::new();
        let mut cells = Vec::new();
        // Bound work on untrusted spans, including probes past occupied
        // slots. Store one exclusive row limit per column, never a matrix.
        let mut work = 4 * MAX_FRAGMENTS;
        let mut occupied = 0;
        for (group, _, members) in sections {
            let start = rows.len();
            let section_end = start + members.len();
            let mut until = Vec::new();
            let group = group.map(|id| Group {
                id,
                start,
                end: start + members.len(),
            });
            for (row, mut children) in members {
                let y = rows.len();
                let mut x = 0;
                rows.push(Track { id: row, group });
                // A purely inline row has no anonymous block in the box
                // tree. Use its inline formatting context for one cell.
                if let Some(id) = row
                    && !children.is_empty()
                    && children.iter().all(|&c| !tree.get(c).block_level)
                {
                    children = vec![id];
                }
                let mut line = Vec::with_capacity(children.len());
                for id in children {
                    let wrapped = Some(id) != row && needs_cell(id) && role(id)? == TableCell;
                    let style = if Some(id) == row || wrapped {
                        let mut s = crate::box_tree::anonymous_style(&tree.get(id).style);
                        s.display = TableCell;
                        Arc::new(s)
                    } else if role(id)? == TableCell {
                        tree.get(id).style.clone()
                    } else {
                        return None;
                    };
                    while until.get(x).is_some_and(|&end| end > y) {
                        work = work.checked_sub(1)?;
                        x += 1;
                    }
                    let (cols, height) = if wrapped || Some(id) == row { (1, 1) } else { spans(id) };
                    let end_row = if height == 0 {
                        section_end
                    } else {
                        (y + height).min(section_end)
                    };
                    work = work.checked_sub(cols + end_row - y)?;
                    let end = x + cols;
                    if end > MAX_FRAGMENTS {
                        return None;
                    }
                    if until.len() < end {
                        until.resize(end, 0);
                    }
                    for limit in &mut until[x..end] {
                        *limit = (*limit).max(end_row);
                    }
                    line.push(Cell {
                        columns: x..end,
                        end_row,
                        wrapped,
                        clipped_x: false,
                        clipped_y: false,
                        clip_before: 0.,
                        id,
                        sides: Side::from_box(&style, 5),
                        style,
                    });
                    x = end;
                }
                occupied = occupied.max(x);
                if x > columns.len() {
                    columns.resize(x, Track::default());
                }
                cells.push(line);
            }
        }
        // Missing-cell fixup only extends the grid beyond real cells
        // for columns with a positive definite outer width.
        while columns.len() > occupied {
            let track = columns.last()?;
            let mut width = Width::default();
            for id in [track.id, track.group.map(|g| g.id)].into_iter().flatten() {
                width.contribute(&tree.get(id).style, None, 0., (0., 0.));
            }
            if width.min > 0. {
                break;
            }
            columns.pop();
        }
        let end = columns.len();
        for col in &mut columns {
            if let Some(group) = &mut col.group {
                group.end = group.end.min(end);
            }
        }
        let collapsed = table.style.border_collapse == BorderCollapse::Collapse;
        if collapsed && (rows.is_empty() || columns.is_empty()) {
            return None;
        }
        let mut grid = Self {
            auto_width: table.style.width.is_auto(),
            captions,
            outer_rows: None,
            rows,
            columns,
            cells,
            rtl: table.style.direction == Direction::Rtl,
            collapsed,
            spacing: if collapsed { [0.; 2] } else { table.style.border_spacing },
        };
        if collapsed && grid.columns.iter().any(|t| !t.collapsed(tree)) {
            grid.collapse(tree, id);
        }
        Some(grid)
    }

    // Collapsed columns still determine the widths of spanning cells.
    // Remove them only after measuring, marking spanning cells
    // so their content is clipped at the surviving track edge.
    fn remove_collapsed_columns(&mut self, tree: &BoxTree, widths: &mut Vec<Width>) {
        let collapsed = |col: &Track| col.collapsed(tree);
        if !self.columns.iter().any(collapsed) {
            return;
        }
        let mut offsets = Vec::with_capacity(self.columns.len() + 1);
        let mut kept = 0;
        for col in &self.columns {
            offsets.push(kept);
            kept += usize::from(!collapsed(col));
        }
        offsets.push(kept);
        let collapsed_w: Vec<f32> = self
            .columns
            .iter()
            .zip(widths.iter())
            .map(|(col, w)| if collapsed(col) { w.min } else { 0. })
            .collect();
        for line in &mut self.cells {
            line.retain_mut(|c| {
                let span = c.columns.clone();
                if span.clone().any(|i| collapsed(&self.columns[i])) {
                    c.clipped_x = true;
                    if let Some(first) = span.clone().find(|&i| !collapsed(&self.columns[i])) {
                        c.clip_before = collapsed_w[span.start..first].iter().sum();
                    }
                }
                c.columns = offsets[c.columns.start]..offsets[c.columns.end];
                !c.columns.is_empty()
            });
        }
        let mut cols = self.columns.iter();
        widths.retain(|_| !collapsed(cols.next().unwrap()));
        self.columns.retain(|t| !collapsed(t));
        for track in &mut self.columns {
            track.remap(&offsets);
        }
    }

    // Collapsed rows still determine column widths and spanning row heights.
    // Remove them only after calculating row heights, marking spanning cells
    // so their content is clipped at the surviving row edge.
    fn remove_collapsed_rows(&mut self, tree: &BoxTree, heights: &mut Vec<f32>) {
        let collapsed = |row: &Track| row.collapsed(tree);
        if !self.rows.iter().any(collapsed) {
            return;
        }
        let mut offsets = Vec::with_capacity(self.rows.len() + 1);
        let mut kept = 0;
        for row in &self.rows {
            offsets.push(kept);
            kept += usize::from(!collapsed(row));
        }
        offsets.push(kept);
        for (i, line) in self.cells.iter_mut().enumerate() {
            if collapsed(&self.rows[i]) {
                continue;
            }
            for cell in line {
                if self.rows[i..cell.end_row].iter().any(collapsed) {
                    cell.clipped_y = true;
                }
                cell.end_row = offsets[cell.end_row];
            }
        }
        let mut rows = self.rows.iter();
        self.cells.retain(|_| !collapsed(rows.next().unwrap()));
        let mut rows = self.rows.iter();
        heights.retain(|_| !collapsed(rows.next().unwrap()));
        self.rows.retain(|row| !collapsed(row));
        for row in &mut self.rows {
            row.remap(&offsets);
        }
    }

    fn collapse(&mut self, tree: &BoxTree, id: BoxId) {
        // Collapsed rows still contribute to column measurement. Work in
        // visible row coordinates so they never suppress a shared edge.
        let mut visible = Vec::new();
        let mut offsets = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            offsets.push(visible.len());
            if !row.collapsed(tree) {
                visible.push(i);
            }
        }
        offsets.push(visible.len());
        let mut visible_cols = Vec::new();
        let mut col_offsets = Vec::new();
        for (i, col) in self.columns.iter().enumerate() {
            col_offsets.push(visible_cols.len());
            if !col.collapsed(tree) {
                visible_cols.push(i);
            }
        }
        col_offsets.push(visible_cols.len());
        let Some(&first) = visible.first() else { return };
        if visible_cols.is_empty() {
            return;
        }
        self.outer_rows = Some((first, *visible.last().unwrap()));
        let mut cells = Vec::new();
        for (i, line) in self.cells.iter_mut().enumerate() {
            let y = offsets[i];
            if offsets[i + 1] == y {
                continue;
            }
            for cell in line {
                let bottom = offsets[cell.end_row];
                let cols = col_offsets[cell.columns.start]..col_offsets[cell.columns.end];
                if cols.is_empty() {
                    continue;
                }
                let outer = [
                    y == 0,
                    cols.end == visible_cols.len(),
                    bottom == visible.len(),
                    cols.start == 0,
                ];
                cell.sides = cell.sides.map(Side::snapped);
                let mut apply = |id, role, mut mask: [bool; 4]| {
                    if self.rtl {
                        mask.swap(1, 3);
                    }
                    let candidates = Side::from_box(&tree.get(id).style, role);
                    for ((side, candidate), on_edge) in cell.sides.iter_mut().zip(candidates).zip(mask) {
                        if on_edge {
                            *side = side.winner(candidate.snapped());
                        }
                    }
                };
                apply(id, 0, outer);
                // Only perimeter track edges compete. A line running
                // through the interior of a span has no cell border.
                for (c, &x) in visible_cols.iter().enumerate().take(cols.end).skip(cols.start) {
                    let col = self.columns[x];
                    if let Some(g) = col.group {
                        apply(
                            g.id,
                            1,
                            [
                                outer[0],
                                cols.end == col_offsets[g.end],
                                outer[2],
                                cols.start == col_offsets[g.start],
                            ],
                        );
                    }
                    if let Some(id) = col.id {
                        apply(id, 2, [outer[0], c + 1 == cols.end, outer[2], c == cols.start]);
                    }
                }
                for (r, &index) in visible.iter().enumerate().take(bottom).skip(y) {
                    let row = self.rows[index];
                    if let Some(g) = row.group {
                        apply(
                            g.id,
                            3,
                            [y == offsets[g.start], outer[1], bottom == offsets[g.end], outer[3]],
                        );
                    }
                    if let Some(id) = row.id {
                        apply(id, 4, [r == y, outer[1], r + 1 == bottom, outer[3]]);
                    }
                }
                cells.push((y..bottom, cols, cell));
            }
        }

        // Sweep perpendicular to each set of grid lines. Remember the
        // original candidate per track so one neighbour's win cannot
        // propagate to the next neighbour along a spanning side.
        let (start, end) = if self.rtl { (1, 3) } else { (3, 1) };
        for (before, after, count) in [(0, 2, visible_cols.len()), (start, end, visible.len())] {
            if before != 0 && cells.iter().any(|(rows, _, _)| rows.len() > 1) {
                cells.sort_by_key(|(_, cols, _)| cols.start);
            }
            let mut previous: Vec<Option<(usize, usize, Side)>> = vec![None; count];
            for index in 0..cells.len() {
                let (rows, cols, cell) = &cells[index];
                let (along, across) = if before == 0 {
                    (rows.clone(), cols.clone())
                } else {
                    (cols.clone(), rows.clone())
                };
                let candidate = cell.sides[before];
                let far = cell.sides[after];
                let mut shared: Option<Side> = None;
                for slot in &mut previous[across] {
                    if let Some((edge, other, original)) = *slot
                        && edge == along.start
                    {
                        let winner = original.winner(candidate);
                        let side = &mut cells[other].2.sides[after];
                        *side = side.winner(winner);
                        shared = Some(shared.map_or(winner, |s| s.winner(winner)));
                    }
                    *slot = Some((along.end, index, far));
                }
                if let Some(winner) = shared {
                    cells[index].2.sides[before] = winner;
                }
            }
        }
    }

    // §17.6.1–2. For separate borders the table has one gap at each
    // outer edge as well as one between each pair of tracks. For collapsed
    // borders the grid lines run down the middle of the winning borders.
    fn outside(&self) -> Edges {
        if self.rows.is_empty() || self.columns.is_empty() {
            return Edges::ZERO;
        }
        if !self.collapsed {
            let [x, y] = self.spacing;
            return Edges {
                left: x,
                right: x,
                top: y,
                bottom: y,
            };
        }
        let Some((first, last)) = self.outer_rows else {
            return Edges::ZERO;
        };
        let first = &self.cells[first];
        let (left, right) = if self.rtl {
            (first.last(), first.first())
        } else {
            (first.first(), first.last())
        };
        Edges {
            left: left.map_or(0., |c| c.sides[3].width / 2.),
            right: right.map_or(0., |c| c.sides[1].width / 2.),
            top: first.iter().map(|c| c.sides[0].width / 2.).fold(0., f32::max),
            bottom: self.cells[..=last]
                .iter()
                .flatten()
                .filter(|c| c.end_row > last)
                .map(|c| c.sides[2].width / 2.)
                .fold(0., f32::max),
        }
    }

    fn fraction(&self) -> f32 {
        if self.collapsed { 0.5 } else { 1. }
    }

    // §17.5.2. A fixed table uses columns and the first row. Automatic
    // layout takes the largest contribution to each column across rows.
    fn widths(&self, cx: &mut Layout<'_>, basis: Option<f32>, fixed: bool) -> Vec<Width> {
        let tree = cx.tree;
        let mut widths = vec![Width::default(); self.columns.len()];
        for (col, w) in self.columns.iter().zip(&mut widths) {
            if let Some(id) = col.id {
                let style = &tree.get(id).style;
                w.measure(style, basis, 0., (0., 0.), fixed);
            }
        }
        let mut spanning = Vec::new();
        for (y, line) in self.cells.iter().enumerate() {
            if fixed && y > 0 {
                break;
            }
            for cell in line {
                let s = &cell.style;
                let mut contribution = Width::default();
                let w = if cell.columns.len() == 1 {
                    &mut widths[cell.columns.start]
                } else {
                    &mut contribution
                };
                // Percentage padding depends on the final grid. Only the
                // absolute part participates in column measurement.
                let edges = padding(s, 0.).horizontal() + cell.border().horizontal() * self.fraction();
                // Fixed layout sizes remaining tracks from the leftover space.
                // Padding cannot reserve space for an automatic track.
                if fixed && (w.explicit || resolve_size(s.width, basis).is_none()) {
                    continue;
                }
                // §17.5.2.2. An automatic cell never narrows below its
                // minimum content width, even when it specifies a width.
                let content = if fixed {
                    (0., 0.)
                } else if cell.wrapped {
                    cx.outer_intrinsic_widths(cell.id)
                } else {
                    cx.intrinsic_widths(cell.id)
                };
                w.measure(s, basis, edges, content, fixed);
                if cell.columns.len() > 1 {
                    spanning.push((cell.columns.clone(), contribution));
                }
            }
        }
        // CSS Tables 3 §§3.8.1–3.8.3: a definite column, group or
        // single-column cell constrains all cells in the column. Their
        // max-content contribution then uses the specified widths and
        // min-content floors already accumulated in min. Decide after
        // every row so a later width constrains earlier cells too.
        // Use the same contributions to distribute an auto table's
        // intrinsic width. A specified table width still gives the
        // columns their full growth opportunities during distribution.
        if !fixed && (basis.is_none() || self.auto_width) {
            for (col, w) in self.columns.iter().zip(&mut widths) {
                if w.explicit
                    || col
                        .group
                        .is_some_and(|g| resolve_size(tree.get(g.id).style.width, None).is_some())
                {
                    w.max = w.min;
                }
            }
        }
        // CSS 2.2 §17.5.2.2. Shorter spans establish the minima first.
        // Internal spacing already belongs to the spanning cell.
        spanning.sort_by_key(|(range, _)| range.len());
        for (range, contribution) in spanning {
            Width::span(&mut widths[range], contribution, self.spacing[0], fixed);
        }
        for (x, col) in self.columns.iter().enumerate() {
            if let Some(g) = col.first_group(x) {
                let mut group = Width::default();
                group.contribute(&tree.get(g.id).style, basis, 0., (0., 0.));
                let span = &mut widths[g.start..g.end];
                let extra = (group.min - gaps(span.len(), self.spacing[0]) - span.iter().map(|w| w.min).sum::<f32>())
                    .max(0.)
                    / span.len() as f32;
                for w in span {
                    w.min += extra;
                    w.max = w.max.max(w.min);
                    w.explicit |= group.explicit;
                }
            }
        }
        if !fixed && let Some(available) = basis {
            // Cap pure percentage shares in logical column order. Mixed
            // calc() requests still compete for space above intrinsic minima.
            let mut remaining = 1.;
            for w in &mut widths {
                w.percent = w.percent.min(remaining);
                remaining -= w.percent;
                w.request = w.request.max(w.percentage_request.min(w.percent * available));
            }
        }
        widths
    }
}

#[derive(Default, Clone, Copy)]
struct Width {
    min: f32,
    max: f32,
    explicit: bool,
    request: f32,
    percent: f32,
    percentage_request: f32,
}

impl Width {
    fn span(tracks: &mut [Self], cell: Self, spacing: f32, fixed: bool) {
        let gaps = gaps(tracks.len(), spacing);
        let auto = tracks.iter().filter(|w| !w.explicit).count();
        if fixed && auto == 0 {
            return;
        }
        let n = if auto == 0 { tracks.len() } else { auto } as f32;
        let extra = |goal: f32, get: fn(&Self) -> f32| (goal - gaps - tracks.iter().map(get).sum::<f32>()).max(0.) / n;
        let min = extra(cell.min, |w| w.min);
        let max = extra(cell.max, |w| w.max);
        let request = extra(cell.request, |w| w.min.max(w.request));
        let percent = (cell.percent - tracks.iter().map(|w| w.percent).sum::<f32>()).max(0.) / n;
        for w in tracks.iter_mut().filter(|w| auto == 0 || !w.explicit) {
            if request > 0. {
                w.request = w.request.max(w.min) + request;
            }
            w.min += min;
            w.max = (w.max + max).max(w.min);
            w.percent += percent;
            w.percentage_request = w.percentage_request.max(cell.percentage_request / n);
            w.explicit |= fixed && cell.explicit;
        }
    }

    fn measure(&mut self, s: &ComputedValues, basis: Option<f32>, edges: f32, content: (f32, f32), fixed: bool) {
        // Keep percentage requests separate from the intrinsic floor so
        // another column's minimum can reduce their share.
        self.contribute(s, None, edges, content);
        // A mixed calc() has no intrinsic percentage. It still resolves
        // against a definite basis during distribution.
        let pure_percentage = |value| match value {
            ComputedLengthOrAuto::Length(
                length @ (ComputedLength::Percent(_)
                | ComputedLength::Calc { px: 0., .. }
                | ComputedLength::PercentageComparison(..)),
            ) => Some(length.resolve(Some(1.)).clamp(0., 1.)),
            _ => None,
        };
        if let Some(percent) = pure_percentage(s.width) {
            self.percent = self.percent.max(percent);
        }
        for (value, preferred) in [(s.width, true), (s.min_width, false)] {
            if resolve_size(value, None).is_none()
                && let Some(request) = resolve_size(value, basis)
            {
                let request = request.min(resolve_max(s.max_width, basis));
                if fixed {
                    let outer = content_size(request, s, edges) + edges;
                    self.explicit = true;
                    self.request = self.request.max(outer);
                    self.max = self.max.max(self.request);
                } else if preferred && pure_percentage(value).is_some() {
                    self.percentage_request = self.percentage_request.max(request);
                } else {
                    self.request = self.request.max(request);
                }
            }
        }
    }

    fn intrinsic_max(widths: &[Self]) -> f32 {
        // Leave enough space both for each percentage column at its
        // max-content size and for all other columns in the remainder.
        let mut remaining = 1.;
        let mut other = 0.;
        let sum = widths.iter().map(|w| w.max).sum::<f32>();
        let mut max = sum;
        for w in widths {
            let share = w.percent.min(remaining);
            if share > 0. {
                max = max.max(w.max / share);
                remaining -= share;
            } else {
                other += w.max;
            }
        }
        // If shares exhaust the grid there is no finite width that can
        // satisfy this ratio. Keep the content contribution for flex and
        // shrink-to-fit sizing instead of fabricating an unbounded width.
        if remaining > f32::EPSILON {
            max = max.max(other / remaining);
        }
        sum.max(max.min(lhtml_css::values::MAX_LENGTH))
    }

    fn contribute(&mut self, s: &ComputedValues, basis: Option<f32>, edges: f32, (min, max): (f32, f32)) {
        let size = |n| content_size(n, s, edges);
        let preferred = resolve_size(s.width, basis).map(size);
        let lower = resolve_size(s.min_width, basis).map_or(0., size);
        let upper = size(resolve_max(s.max_width, basis));
        self.explicit |= preferred.is_some();
        let floor = clamp(preferred.unwrap_or(min).max(min), lower, upper);
        self.min = self.min.max(floor + edges);
        // a definite width stands in for max-content (CSS Tables 3 §3.8.1, constrained columns)
        let most = clamp(preferred.unwrap_or(max), lower, upper);
        self.max = self.max.max(most.max(floor) + edges);
    }

    fn percentage_sized(self) -> bool {
        self.percent > 0. || self.request > 0.
    }

    fn distribute(widths: &[Self], available: f32, fixed: bool) -> Vec<f32> {
        // Interpolate between successive sizing guesses (CSS Tables 3
        // §3.9.3): intrinsic floors, percentage requests, constrained
        // tracks at max-content, then automatic tracks at max-content.
        let guesses = |w: &Self| {
            let percentage = w.min.max(w.request);
            let max = if !fixed && w.percentage_sized() {
                percentage
            } else {
                w.max.max(percentage)
            };
            let specified = if w.explicit { max } else { percentage };
            [w.min, percentage, specified, max]
        };
        let mut totals = [0.; 4];
        for w in widths {
            for (sum, value) in totals.iter_mut().zip(guesses(w)) {
                *sum += value;
            }
        }
        for i in 1..totals.len() {
            if available <= totals[i] && totals[i] > totals[i - 1] {
                let fraction = ((available - totals[i - 1]) / (totals[i] - totals[i - 1])).max(0.);
                return widths
                    .iter()
                    .map(|w| {
                        let values = guesses(w);
                        values[i - 1] + fraction * (values[i] - values[i - 1])
                    })
                    .collect();
            }
        }
        // Excess goes to automatic tracks first. Among constrained tracks
        // grow definite lengths before percentages, in proportion to size.
        let auto = |w: &Self| !w.explicit && (fixed || !w.percentage_sized());
        let definite = |w: &Self| (if fixed { w.percent == 0. } else { !w.percentage_sized() }) && w.max > 0.;
        let has_auto = widths.iter().any(auto);
        let nonempty_auto = !fixed && widths.iter().any(|w| auto(w) && w.max > 0.);
        let has_definite = widths.iter().any(definite);
        let weight = |w: &Self| {
            if has_auto {
                if !auto(w) {
                    0.
                } else if nonempty_auto {
                    w.max
                } else {
                    1.
                }
            } else if has_definite {
                if definite(w) { w.max } else { 0. }
            } else {
                w.percent
            }
        };
        let total = widths.iter().map(weight).sum::<f32>();
        let surplus = (available - totals[3]).max(0.);
        widths
            .iter()
            .map(|w| {
                let share = if total > 0. {
                    weight(w) / total
                } else {
                    1. / widths.len() as f32
                };
                guesses(w)[3] + surplus * share
            })
            .collect()
    }
}

enum PercentagePass {
    Zero,
    Intrinsic,
}

fn is_percentage(value: ComputedLengthOrAuto) -> bool {
    matches!(value, ComputedLengthOrAuto::Length(length) if !matches!(length, ComputedLength::Px(_)))
}

fn height_request(s: &ComputedValues, basis: Option<f32>, edges: f32) -> (Option<f32>, f32) {
    let size = |n| content_size(n, s, edges);
    let lower = resolve_size(s.min_height, basis).map_or(0., size);
    let upper = size(resolve_max(s.max_height, basis));
    let definite = resolve_size(s.height, basis).map(|n| clamp(size(n), lower, upper));
    (definite, definite.unwrap_or(lower))
}

// §17.5.3. Top, middle and bottom align a cell to its row; every other
// value aligns it on the row's baseline.
fn aligns_baseline(align: VerticalAlign) -> bool {
    !matches!(
        align,
        VerticalAlign::Top | VerticalAlign::Middle | VerticalAlign::Bottom
    )
}

// A cell's baseline from its content top: its first in-flow line box's.
// A cell without one stays at the top and sets no row baseline
// (css-tables-3 §3.9.4), as in browsers.
fn cell_baseline(cell: &BoxFragment) -> Option<f32> {
    fn first(children: &[Fragment]) -> Option<f32> {
        // A nested table exports its first row's shared baseline. A
        // top-aligned cell can precede the cells defining that baseline.
        let mut fallback = None;
        children
            .iter()
            .find_map(|child| match child {
                Fragment::Line(l) if !crate::inline::is_placeholder_line(l) => Some(l.rect.y + l.baseline),
                Fragment::Box(b)
                    if !b.style.position.is_absolute() && b.style.float == lhtml_css::properties::Float::None =>
                {
                    let y = first(&b.children)? + b.content.y;
                    if b.style.display == Display::TableCell && !aligns_baseline(b.style.vertical_align) {
                        fallback.get_or_insert(y);
                        None
                    } else {
                        Some(y)
                    }
                }
                _ => None,
            })
            .or(fallback)
    }
    first(&cell.children)
}

fn grow(sizes: &mut [f32], target: f32) {
    let extra = (target - sizes.iter().sum::<f32>()).max(0.) / sizes.len() as f32;
    for size in sizes {
        *size += extra;
    }
}

fn gaps(tracks: usize, spacing: f32) -> f32 {
    tracks.saturating_sub(1) as f32 * spacing
}

// Each offset is the start of a track. The sentinel includes a trailing gap.
fn positions(start: f32, sizes: &[f32], spacing: f32) -> Vec<f32> {
    let mut offsets = Vec::with_capacity(sizes.len() + 1);
    let mut pos = start;
    offsets.push(pos);
    for size in sizes {
        pos += size + spacing;
        offsets.push(pos);
    }
    offsets
}

/// Take away what a box paints of its own. The fragment's edges keep the widths of the borders.
fn hide_box(s: &mut ComputedValues) {
    let initial = ComputedValues::initial();
    s.background_color = initial.background_color;
    s.background_image = initial.background_image;
    s.box_shadow = initial.box_shadow;
    s.border_top_style = BorderStyle::None;
    s.border_right_style = BorderStyle::None;
    s.border_bottom_style = BorderStyle::None;
    s.border_left_style = BorderStyle::None;
}

fn shell(tree: &BoxTree, id: BoxId, content: Rect) -> BoxFragment {
    let b = tree.get(id);
    BoxFragment {
        kind: FragmentKind::Block,
        node: b.node,
        style: b.style.clone(),
        content,
        padding: Edges::ZERO,
        border: Edges::ZERO,
        margin: Edges::ZERO,
        children: Default::default(),
        image: None,
        scrollable_overflow: None,
        scroll_offset: (0., 0.),
        scroll_origin: (0., 0.),
        border_gap: None,
        flex_baselines: [None; 2],
    }
}

// Emit track backgrounds in the owning group's coordinate system.
fn layers(
    tree: &BoxTree,
    tracks: &[Track],
    rect: impl Fn(usize, usize) -> Rect,
    mut children: impl FnMut(usize) -> Vec<Fragment>,
) -> Vec<Fragment> {
    let mut result = Vec::new();
    for (i, track) in tracks.iter().enumerate() {
        if let Some(g) = track.first_group(i) {
            result.push(Fragment::Box(shell(tree, g.id, rect(g.start, g.end))));
        }
        if track.id.is_none() {
            // An anonymous row has no box: its cells take its place.
            let r = rect(i, i + 1);
            let (mut dx, mut dy) = (r.x, r.y);
            let mut kids = children(i);
            let target = match result.last_mut() {
                Some(Fragment::Box(g)) if track.group.is_some() => {
                    dx -= g.content.x;
                    dy -= g.content.y;
                    Arc::make_mut(&mut g.children)
                }
                _ => &mut result,
            };
            for f in &mut kids {
                if let Fragment::Box(b) = f {
                    b.content = b.content.translate(dx, dy);
                }
            }
            target.extend(kids);
        }
        if let Some(id) = track.id {
            let mut fragment = shell(tree, id, rect(i, i + 1));
            fragment.children = children(i).into();
            if track.group.is_some()
                && let Some(Fragment::Box(g)) = result.last_mut()
            {
                fragment.content = fragment.content.translate(-g.content.x, -g.content.y);
                Arc::make_mut(&mut g.children).push(Fragment::Box(fragment));
            } else {
                result.push(Fragment::Box(fragment));
            }
        }
    }
    result
}

impl Layout<'_> {
    pub(crate) fn table_edges(&self, id: BoxId, basis: f32) -> (Edges, Edges) {
        let s = &self.tree.get(id).style;
        if s.border_collapse == BorderCollapse::Collapse && matches!(s.display, Display::Table | Display::InlineTable) {
            // Without a grid there are no cell edges to carry the table
            // border, but collapsed tables still have no padding.
            let outer = if Grid::new(self.tree, id).is_some() {
                Edges::ZERO
            } else {
                border(s)
            };
            (Edges::ZERO, outer)
        } else {
            (padding(s, basis), border(s))
        }
    }

    pub(crate) fn table_width(&self, id: BoxId, width: Option<f32>) -> Option<f32> {
        let width = width?;
        let s = &self.tree.get(id).style;
        if s.border_collapse == BorderCollapse::Collapse
            && s.box_sizing == BoxSizing::ContentBox
            && let Some(grid) = Grid::new(self.tree, id)
        {
            return Some(width + grid.outside().horizontal());
        }
        Some(width)
    }

    pub(crate) fn table_min_width(&mut self, id: BoxId, outer_edges: f32) -> Option<f32> {
        // Under the fixed algorithm the contents of a cell reserve no space
        // (CSS 2.2 §17.5.2.1).
        let s = &self.tree.get(id).style;
        let fixed = s.table_layout == TableLayout::Fixed && !s.width.is_auto();
        self.table_widths(id, fixed, Some(outer_edges)).map(|(min, _)| min)
    }

    pub(super) fn table_intrinsic_widths(&mut self, id: BoxId) -> Option<(f32, f32)> {
        self.table_widths(id, false, None)
    }

    fn table_widths(&mut self, id: BoxId, fixed: bool, outer_edges: Option<f32>) -> Option<(f32, f32)> {
        let grid = Grid::new(self.tree, id)?;
        let widths = grid.widths(self, None, fixed);
        let visible: Vec<Width> = grid
            .columns
            .iter()
            .zip(&widths)
            .filter(|(c, _)| !c.collapsed(self.tree))
            .map(|(_, &w)| w)
            .collect();
        let edges = if visible.is_empty() {
            0.
        } else {
            grid.outside().horizontal() + gaps(visible.len(), grid.spacing[0])
        };
        let min = edges + visible.iter().map(|w| w.min).sum::<f32>();
        let max = edges + Width::intrinsic_max(&visible);
        // CSS 2.2 §17.5.2.2. CAPMIN includes the caption's outer edges
        // and sets a minimum on the table's border box. Convert that
        // minimum to the content-box width returned here.
        let outer_edges = outer_edges.unwrap_or_else(|| {
            if grid.collapsed {
                0.
            } else {
                let style = &self.tree.get(id).style;
                padding(style, 0.).horizontal() + border(style).horizontal()
            }
        });
        let caption_min = grid
            .captions
            .iter()
            .map(|&id| self.outer_intrinsic_widths(id).0)
            .fold(0., f32::max)
            - outer_edges;
        Some((min.max(caption_min), max.max(caption_min)))
    }

    /// Captions sit outside the table's padding and border,
    /// as wide as the border box (CSS 2.2 §17.4), though the content height
    /// returned still counts them.
    pub(crate) fn table_contents(
        &mut self,
        id: BoxId,
        edges: (Edges, Edges),
        width: f32,
        height: Option<f32>,
        min_height: f32,
        max_height: f32,
    ) -> Option<(f32, Vec<Fragment>)> {
        let tree = self.tree;
        let mut grid = Grid::new(tree, id)?;
        let (table_padding, table_border) = edges;
        let outer = table_padding.add(table_border);
        let style = &tree.get(id).style;
        let target = clamp(height.unwrap_or(0.), min_height, max_height);
        let mut children = Vec::new();
        // `caption-side: bottom` captions follow the grid (CSS 2.2 §17.4.1).
        let (below, above): (Vec<BoxId>, Vec<BoxId>) =
            grid.captions.iter().partition(|&&c| tree.get(c).style.caption_bottom);
        let mut y = -outer.top;
        let done = self.table_captions(&above, width, outer, style.direction, &mut y, &mut children);
        let top = y + outer.top;
        if !done {
            return Some((target + top, children));
        }
        let end = |this: &mut Self, grid_end: f32, mut children: Vec<Fragment>| {
            let mut y = grid_end + outer.bottom;
            this.table_captions(&below, width, outer, style.direction, &mut y, &mut children);
            let mut after_in_flow = false;
            for &child in &tree.get(id).children {
                if tree.get(child).style.position.is_absolute() {
                    if !this.budget.take(1, 0) {
                        break;
                    }
                    let static_y = if after_in_flow { y } else { -outer.top };
                    children.push(Fragment::Box(this.placeholder(child, -outer.left, static_y)));
                } else {
                    after_in_flow = true;
                }
            }
            Some((y - outer.bottom, children))
        };
        // A separated grid without intersections paints no track borders.
        if grid.rows.is_empty() || grid.columns.is_empty() {
            return end(self, target + top, children);
        }
        // Reserve the entire skeleton before laying out any cell contents.
        // These boxes never split. Cell descendants use the ordinary budget.
        let count = |tracks: &[Track]| {
            tracks
                .iter()
                .enumerate()
                .map(|(i, t)| usize::from(t.id.is_some()) + usize::from(t.first_group(i).is_some()))
                .sum::<usize>()
        };
        let boxes = count(&grid.rows) + count(&grid.columns) + grid.cells.iter().map(Vec::len).sum::<usize>();
        if !self.budget.take(boxes, 0) {
            return end(self, target + top, children);
        }
        let outside = grid.outside();
        let [dx, dy] = grid.spacing;
        let fixed = style.table_layout == TableLayout::Fixed && !style.width.is_auto();
        let visible_cols = grid.columns.iter().filter(|t| !t.collapsed(tree)).count();
        if visible_cols == 0 {
            return end(self, target + top, children);
        }
        let available = (width - grid.outside().horizontal() - gaps(visible_cols, dx)).max(0.);
        let mut widths = grid.widths(self, Some(available), fixed);
        grid.remove_collapsed_columns(tree, &mut widths);
        let widths = Width::distribute(&widths, available, fixed);
        let padding_basis = widths.iter().sum::<f32>() + gaps(widths.len(), dx);
        if grid.rows.iter().all(|r| r.collapsed(tree)) {
            return end(self, target + top, children);
        }
        let x = positions(outside.left, &widths, dx);
        // Track indices follow source order. Mirror spans, including
        // column groups, about the physical edges of the grid.
        let rtl = grid.rtl;
        let column_x = |a: usize, b: usize| {
            if rtl { x[0] + (x[widths.len()] - x[b]) } else { x[a] }
        };
        let mut heights = Vec::with_capacity(grid.rows.len());
        let mut rows = Vec::with_capacity(grid.rows.len());
        let assignable = (target - outside.vertical() - gaps(grid.rows.len(), dy)).max(0.);
        let basis = height.map(|_| assignable);
        let fraction = grid.fraction();
        // Reserve definite row minima before assigning percentage heights.
        // Scale only the portion above those minima when requests compete.
        let mut limits = Vec::new();
        if basis.is_some() {
            let mut reserved = 0.;
            let mut requested = 0.;
            for (track, line) in grid.rows.iter().zip(&grid.cells) {
                let measure = |basis| {
                    let row = track
                        .id
                        .map_or(0., |id| height_request(&tree.get(id).style, basis, 0.).1);
                    line.iter()
                        .filter(|c| c.end_row == limits.len() + 1)
                        .fold(row, |h, cell| {
                            let s = &cell.style;
                            let edges = padding(s, padding_basis).vertical() + fraction * cell.border().vertical();
                            h.max(height_request(s, basis, edges).1 + edges)
                        })
                };
                let floor = measure(None);
                let extra = (measure(basis) - floor).max(0.);
                reserved += floor;
                requested += extra;
                limits.push((floor, extra));
            }
            if requested > 0. && reserved + requested > assignable {
                let scale = (assignable - reserved).max(0.) / requested;
                for (_, extra) in &mut limits {
                    *extra *= scale;
                }
            }
        }
        let mut shifts = Vec::with_capacity(grid.rows.len());
        let mut deferred = Vec::new();
        let mut spanning = Vec::new();
        for (track, line) in grid.rows.iter().zip(&grid.cells) {
            let limit = limits
                .get(rows.len())
                .map_or(f32::INFINITY, |(floor, extra)| floor + extra);
            let mut row_height = track
                .id
                .map_or(0., |id| height_request(&tree.get(id).style, basis, 0.).1)
                .min(limit);
            let mut row = Vec::with_capacity(line.len());
            for (i, cell) in line.iter().enumerate() {
                let s = cell.style();
                let a = cell.columns.start;
                let b = cell.columns.end;
                let span_width = if b == a + 1 {
                    widths[a]
                } else {
                    (x[b] - x[a] - dx).max(0.)
                };
                let layout_span = span_width + cell.clip_before;
                let mut pad = padding(&s, padding_basis);
                let edge = cell.border();
                if fixed {
                    let room = (layout_span - fraction * edge.horizontal()).max(0.);
                    if pad.horizontal() > room {
                        let scale = room / pad.horizontal();
                        pad.left *= scale;
                        pad.right *= scale;
                    }
                }
                let horizontal = pad.horizontal() + fraction * edge.horizontal();
                let vertical = pad.vertical() + fraction * edge.vertical();
                let (height, minimum) = height_request(&s, basis, vertical);
                let spans_rows = cell.end_row > rows.len() + 1;
                let cap = if spans_rows {
                    f32::INFINITY
                } else {
                    (limit - vertical).max(0.)
                };
                let height = height.map(|h| h.min(cap));
                let minimum = minimum.min(cap);
                // A single row receives all definite table height left
                // after outside spacing. Descendants use the content box.
                let height = height.or_else(|| basis.filter(|_| grid.rows.len() == 1).map(|h| (h - vertical).max(0.)));
                let width = (layout_span - horizontal).max(0.);
                let mut cb = ContainingBlock { width, height };
                if !style.height.is_auto()
                    && let Some(pass) = cell.percentage_pass(tree)
                {
                    deferred.push((rows.len(), i, cell.id));
                    cb.height = match pass {
                        PercentagePass::Zero => Some(0.),
                        PercentagePass::Intrinsic => None,
                    };
                }
                let (children, natural) = if cell.wrapped {
                    if self.budget.take(1, 0) {
                        let (nested, _) = self.block_level(cell.id, cb, true, width, s.direction);
                        let h = nested.border_box().height;
                        (vec![Fragment::Box(nested)], h)
                    } else {
                        (Vec::new(), 0.)
                    }
                } else {
                    self.independent_contents(cell.id, cb)
                };
                let used = minimum.max(natural);
                if spans_rows {
                    spanning.push((rows.len()..cell.end_row, used + vertical));
                } else {
                    row_height = row_height.max(used + vertical);
                }
                let mut fragment = shell(
                    tree,
                    cell.id,
                    Rect::new(
                        column_x(a, b) - x[0] + pad.left + fraction * edge.left,
                        pad.top + fraction * edge.top,
                        width,
                        // A specified height only sets the row's minimum
                        // (§17.5.3): the content box stays the content's own
                        // height, so `vertical-align` shares out the rest.
                        natural,
                    ),
                );
                fragment.children = children.into();
                if track.id == Some(cell.id) || cell.wrapped {
                    fragment.node = None;
                }
                fragment.style = s;
                if style.border_collapse == BorderCollapse::Separate
                    && fragment.style.empty_cells == EmptyCells::Hide
                    && cell.is_empty(tree)
                {
                    hide_box(Arc::make_mut(&mut fragment.style));
                }
                fragment.padding = pad;
                fragment.border = edge;
                row.push(Fragment::Box(fragment));
            }
            // §17.5.3. Baseline cells with a line share the row's baseline:
            // the lowest first-line baseline among them. Each moves down to
            // it and the row grows to hold the moved cell.
            let baselines: Vec<Option<f32>> = row
                .iter()
                .map(|f| match f {
                    Fragment::Box(cell) if aligns_baseline(cell.style.vertical_align) => {
                        cell_baseline(cell).map(|b| cell.content.y + b)
                    }
                    _ => None,
                })
                .collect();
            let shared = baselines
                .iter()
                .flatten()
                .copied()
                .fold(None, |a: Option<f32>, b| Some(a.map_or(b, |a| a.max(b))));
            let mut line_shifts = Vec::with_capacity(row.len());
            for ((f, base), spec) in row.iter().zip(&baselines).zip(line) {
                let shift = shared.zip(*base).map_or(0., |(shared, own)| shared - own);
                if let Fragment::Box(cell) = f {
                    let bottom = cell.padding.bottom + fraction * cell.border.bottom;
                    let need = shift + cell.content.y + cell.content.height + bottom;
                    if spec.end_row == rows.len() + 1 {
                        row_height = row_height.max(need);
                    } else if shift > 0. {
                        spanning.push((rows.len()..spec.end_row, need));
                    }
                }
                line_shifts.push(shift);
            }
            shifts.push(line_shifts);
            heights.push(row_height);
            rows.push(row);
        }
        spanning.sort_by_key(|(range, _)| range.len());
        for (range, need) in spanning {
            let target = need - gaps(range.len(), dy);
            grow(&mut heights[range], target);
        }
        // Meet each row group's minimum before distributing the table's surplus.
        for (i, track) in grid.rows.iter().enumerate() {
            if let Some(g) = track.first_group(i) {
                grow(
                    &mut heights[g.start..g.end],
                    height_request(&tree.get(g.id).style, basis, 0.).1 - gaps(g.end - g.start, dy),
                );
            }
        }
        // CSS Tables 3 §3.10.1. Give excess table height to unconstrained
        // rows first. A non-auto height on the row, its group, or a cell
        // spanning just that row constrains the row.
        let is_auto = |id| tree.get(id).style.height.is_auto();
        let unconstrained = |i: usize| {
            let track = grid.rows[i];
            track.id.is_none_or(is_auto)
                && track.group.is_none_or(|group| is_auto(group.id))
                && grid.cells[i]
                    .iter()
                    .all(|cell| cell.end_row != i + 1 || cell.style.height.is_auto())
        };
        let excess = (assignable - heights.iter().sum::<f32>()).max(0.);
        if excess > 0. {
            let auto_rows = (0..heights.len()).filter(|&i| unconstrained(i)).count();
            if auto_rows == 0 {
                grow(&mut heights, assignable);
            } else {
                let extra = excess / auto_rows as f32;
                for (i, height) in heights.iter_mut().enumerate() {
                    if unconstrained(i) {
                        *height += extra;
                    }
                }
            }
        }
        let collapsed_rows: Vec<bool> = grid.rows.iter().map(|r| r.collapsed(tree)).collect();
        if collapsed_rows.iter().any(|&c| c) {
            let mut offsets = Vec::with_capacity(collapsed_rows.len() + 1);
            let mut kept = 0;
            for &c in &collapsed_rows {
                offsets.push(kept);
                kept += usize::from(!c);
            }
            offsets.push(kept);
            deferred.retain_mut(|(row, _, _)| {
                if collapsed_rows[*row] {
                    return false;
                }
                *row = offsets[*row];
                true
            });
            let mut keep_rows = collapsed_rows.iter();
            rows.retain(|_| !*keep_rows.next().unwrap());
            let mut keep_shifts = collapsed_rows.iter();
            shifts.retain(|_| !*keep_shifts.next().unwrap());
            grid.remove_collapsed_rows(tree, &mut heights);
        }
        let y = positions(top + outside.top, &heights, dy);
        let span_height = |a: usize, b: usize| {
            if b == a + 1 {
                heights[a]
            } else {
                (y[b] - y[a] - dy).max(0.)
            }
        };
        // Row heights are now final. A line's descent or overflowing
        // contents in this pass must not feed back into the row minimum.
        for (row, column, id) in deferred {
            if let Some(cell) = rows.get_mut(row).and_then(|r| r.get_mut(column))
                && let Fragment::Box(cell) = cell
            {
                let edges = cell.padding.vertical() + fraction * cell.border.vertical();
                let height = (span_height(row, grid.cells[row][column].end_row) - edges).max(0.);
                let cb = ContainingBlock {
                    width: cell.content.width,
                    height: Some(height),
                };
                let (contents, natural) = self.independent_contents(id, cb);
                cell.children = contents.into();
                cell.content.height = natural.min(height);
            }
        }
        for (i, (line, line_shifts)) in rows.iter_mut().zip(&shifts).enumerate() {
            for ((f, &shift), spec) in line.iter_mut().zip(line_shifts).zip(&grid.cells[i]) {
                let h = span_height(i, spec.end_row);
                if let Fragment::Box(cell) = f {
                    let extra =
                        (h - cell.padding.vertical() - fraction * cell.border.vertical() - cell.content.height).max(0.);
                    let before = match cell.style.vertical_align {
                        VerticalAlign::Middle => extra / 2.,
                        VerticalAlign::Bottom => extra,
                        VerticalAlign::Top => 0.,
                        _ => shift.min(extra),
                    };
                    cell.content.y += before;
                    cell.padding.top += before;
                    cell.padding.bottom += extra - before;
                    if spec.clipped_x {
                        if spec.clip_before > 0. {
                            let visible = (cell.content.width - spec.clip_before).max(0.);
                            for child in Arc::make_mut(&mut cell.children) {
                                match child {
                                    Fragment::Box(b) => b.content.x -= spec.clip_before,
                                    Fragment::Line(l) => l.rect.x -= spec.clip_before,
                                    Fragment::Text(t) => t.rect.x -= spec.clip_before,
                                }
                            }
                            cell.content.width = visible;
                        }
                        let s = Arc::make_mut(&mut cell.style);
                        if !s.overflow_x.clips() {
                            s.overflow_x = Overflow::Clip;
                        }
                    }
                    if spec.clipped_y {
                        let max_content = (h - cell.padding.vertical() - fraction * cell.border.vertical()).max(0.);
                        cell.content.height = cell.content.height.min(max_content);
                        let s = Arc::make_mut(&mut cell.style);
                        if !s.overflow_y.clips() {
                            s.overflow_y = Overflow::Clip;
                        }
                    }
                }
            }
        }
        let span_width = |a: usize, b: usize| (x[b] - x[a] - dx).max(0.);
        let grid_height = span_height(0, heights.len());
        let grid_width = span_width(0, widths.len());
        // In the block background phase the collapsed grid paints after
        // in-flow descendants, but before inline content and positioned
        // descendants. When there are block children, emit the grid as a
        // final layer of anonymous border boxes in table coordinates.
        let mut borders = Vec::new();
        if grid.collapsed
            && rows.iter().flatten().any(|f| {
                matches!(f,
                    Fragment::Box(b) if b.children.iter().any(|child| matches!(child, Fragment::Box(_)))
                )
            })
        {
            for (i, line) in rows.iter_mut().enumerate() {
                let start = borders.len();
                for (f, cell) in line.iter_mut().zip(&grid.cells[i]) {
                    let Fragment::Box(b) = f else { continue };
                    if b.border == Edges::ZERO || !self.budget.take(1, 0) {
                        continue;
                    }
                    let mut border = shell(tree, cell.id, b.padding_box().translate(x[0], y[i]));
                    border.node = None;
                    border.border = b.border;
                    let mut style = crate::box_tree::anonymous_style(&b.style);
                    style.display = Display::TableCell;
                    cell.set_borders(&mut style);
                    border.style = Arc::new(style);
                    borders.push(Fragment::Box(border));
                    // Keep the real cell's border geometry for background
                    // clipping and hit testing. Only the new layer strokes it.
                    let s = Arc::make_mut(&mut b.style);
                    s.border_top_style = BorderStyle::None;
                    s.border_right_style = BorderStyle::None;
                    s.border_bottom_style = BorderStyle::None;
                    s.border_left_style = BorderStyle::None;
                }
                if grid.rtl {
                    borders[start..].reverse();
                }
            }
        }
        let grid_start = children.len();
        children.extend(layers(
            tree,
            &grid.columns,
            |a, b| Rect::new(column_x(a, b), y[0], span_width(a, b), grid_height),
            |_| Vec::new(),
        ));
        children.extend(layers(
            tree,
            &grid.rows,
            |a, b| Rect::new(x[0], y[a], grid_width, span_height(a, b)),
            // Collapsed borders overlap at the joints, where the later cell
            // paints over the earlier: take cells left to right in either
            // direction so a right-to-left table joins as its mirror does.
            |i| {
                let mut line = std::mem::take(&mut rows[i]);
                if grid.rtl && grid.collapsed {
                    line.reverse();
                }
                line
            },
        ));
        children.extend(borders);
        let height = grid_height + outside.vertical();
        // CSS 2.2 §11.1.1. On tables, overflow clips the grid at its padding
        // edge. Captions are siblings of the grid in the table wrapper.
        let clip_axis = |value| match value {
            Overflow::Hidden | Overflow::Clip => Overflow::Clip,
            _ => Overflow::Visible,
        };
        let (overflow_x, overflow_y) = (clip_axis(style.overflow_x), clip_axis(style.overflow_y));
        if (overflow_x.clips() || overflow_y.clips()) && self.budget.take(1, 0) {
            let mut clip_style = crate::box_tree::anonymous_style(style);
            clip_style.overflow_x = overflow_x;
            clip_style.overflow_y = overflow_y;
            clip_style.overflow_clip_margin = style.overflow_clip_margin;
            clip_style.border_top_left_radius = style.border_top_left_radius;
            clip_style.border_top_right_radius = style.border_top_right_radius;
            clip_style.border_bottom_left_radius = style.border_bottom_left_radius;
            clip_style.border_bottom_right_radius = style.border_bottom_right_radius;
            let mut tracks = children.split_off(grid_start);
            for child in &mut tracks {
                if let Fragment::Box(track) = child {
                    track.content.y -= top;
                }
            }
            let mut clip = shell(tree, id, Rect::new(0., top, width, height));
            clip.kind = FragmentKind::AnonymousBlock;
            clip.node = None;
            clip.style = Arc::new(clip_style);
            clip.padding = table_padding;
            clip.border = table_border;
            clip.children = tracks.into();
            children.push(Fragment::Box(clip));
        }
        end(self, top + height, children)
    }

    /// Stack captions from `y` down, advancing it; false once the budget is spent.
    fn table_captions(
        &mut self,
        captions: &[BoxId],
        width: f32,
        outer: Edges,
        direction: Direction,
        y: &mut f32,
        children: &mut Vec<Fragment>,
    ) -> bool {
        let width = width + outer.horizontal();
        for &caption in captions {
            if !self.budget.take(1, 0) {
                return false;
            }
            let cb = ContainingBlock { width, height: None };
            let (mut fragment, _) = self.block_level(caption, cb, true, width, direction);
            fragment.content.x -= outer.left;
            fragment.content.y += *y + fragment.margin.top;
            *y += fragment.margin_box().height;
            children.push(Fragment::Box(fragment));
        }
        true
    }
}
