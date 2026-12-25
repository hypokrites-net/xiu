//! A screen's rows: a ring, so scrolling the whole screen moves an index and copies nothing.

use crate::cell::{Cell, flags};

/// The row continues on the next one (autowrap): reflow and copy join them.
pub const WRAPPED: u8 = 1;
/// Xiu wrote this row, not a program (the gutter's mark).
pub const XIU_WROTE: u8 = 1 << 2;
/// DECDWL (ESC # 6): the row's characters are drawn twice as wide; it holds half the columns.
pub const DOUBLE_WIDTH: u8 = 1 << 3;
/// DECDHL top half (ESC # 3): double width, the upper half of double-height characters.
pub const DOUBLE_TOP: u8 = 1 << 4;
/// DECDHL bottom half (ESC # 4): double width, the lower half of double-height characters.
pub const DOUBLE_BOTTOM: u8 = 1 << 5;
/// The DEC line-size bits: none set is a single-width line (DECSWL, ESC # 5).
pub const LINE_SIZE: u8 = DOUBLE_WIDTH | DOUBLE_TOP | DOUBLE_BOTTOM;

/// A row's DEC line size (DECSWL, DECDWL, DECDHL), as xterm draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum LineSize {
    #[default]
    Single,
    DoubleWidth,
    DoubleTop,
    DoubleBottom,
}

impl LineSize {
    /// The size a row's flags hold.
    pub fn from_flags(flags: u8) -> LineSize {
        match flags & LINE_SIZE {
            DOUBLE_WIDTH => LineSize::DoubleWidth,
            DOUBLE_TOP => LineSize::DoubleTop,
            DOUBLE_BOTTOM => LineSize::DoubleBottom,
            _ => LineSize::Single,
        }
    }

    /// The row flag for this size (0 for single).
    pub fn flag(self) -> u8 {
        match self {
            LineSize::Single => 0,
            LineSize::DoubleWidth => DOUBLE_WIDTH,
            LineSize::DoubleTop => DOUBLE_TOP,
            LineSize::DoubleBottom => DOUBLE_BOTTOM,
        }
    }

    /// Every size but single draws each cell two cells wide.
    pub fn is_double(self) -> bool {
        self != LineSize::Single
    }
}

/// High bit of [`Row::occ`]: set when the row may hold a wide character or its spacer.
const OCC_HAS_WIDE: u32 = 1 << 31;
/// Lower 31 bits of [`Row::occ`]: the written-cells mark (`<= MAX_COLS`).
const OCC_MASK: u32 = !OCC_HAS_WIDE;

/// One row of a screen.
#[derive(Clone, Debug)]
pub struct Row {
    /// At least the screen's width; more only on a double row clipped by a narrower screen.
    pub cells: Vec<Cell>,
    pub flags: u8,
    /// The generation of its last change (damage).
    pub damage: u32,
    /// When its first character arrived, in the clock the owner gives; 0 before any.
    pub time: u64,
    /// The [`Grid`]'s written-cells mark while the row is in one (its cells from here on are the grid's fill for
    /// it); kept in the row's padding so printing touches one cache line. Meaningless outside a grid, and not part
    /// of a row's equality.
    pub(crate) occ: u32,
    /// The grid erased the row to another blank and has not written its cells yet: every cell is that blank as far as
    /// anyone reading through the grid can tell; the cells are written at the row's next read or write, or at the end
    /// of the read that erased it. Kept in the padding too.
    pub(crate) stale: bool,
}

impl PartialEq for Row {
    fn eq(&self, other: &Row) -> bool {
        self.cells == other.cells
            && self.flags == other.flags
            && self.damage == other.damage
            && self.time == other.time
    }
}

impl Row {
    pub fn new(cols: usize) -> Row {
        Row {
            cells: vec![Cell::BLANK; cols],
            flags: 0,
            damage: 0,
            time: 0,
            occ: 0,
            stale: false,
        }
    }

    pub fn wrapped(&self) -> bool {
        self.flags & WRAPPED != 0
    }

    pub fn line_size(&self) -> LineSize {
        LineSize::from_flags(self.flags)
    }

    pub fn set_flag(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    /// Erased to `blank`, its flags and time gone.
    pub fn reset(&mut self, cols: usize, blank: Cell, damage: u32) {
        self.cells.clear();
        self.cells.resize(cols, blank);
        self.flags = 0;
        self.damage = damage;
        self.time = 0;
    }

    /// The cells up to the last one that is not a plain blank.
    pub fn used_len(&self) -> usize {
        self.used_len_within(self.cells.len())
    }

    /// [`Row::used_len`] when the cells from `n` on are known to be exactly [`Cell::BLANK`].
    pub fn used_len_within(&self, n: usize) -> usize {
        self.cells[..n]
            .iter()
            .rposition(|c| !c.is_plain_blank())
            .map_or(0, |i| i + 1)
    }

    /// The cells up to the last one that is not exactly [`Cell::BLANK`] (a cheaper test than a plain blank's).
    pub fn exact_len(&self) -> usize {
        self.exact_len_upto(self.cells.len())
    }

    /// [`Row::exact_len`] when the cells from `n` on are known to be exactly [`Cell::BLANK`].
    pub fn exact_len_upto(&self, n: usize) -> usize {
        let c = &self.cells[..n.min(self.cells.len())];
        let mut end = c.len();
        // eight cells at a time from the end, branch-free inside: most of a scrolled row is blank
        while end >= 8
            && c[end - 8..end]
                .iter()
                .fold(0, |a, x| a | x.differs_from_blank())
                == 0
        {
            end -= 8;
        }
        c[..end]
            .iter()
            .rposition(|x| x.differs_from_blank() != 0)
            .map_or(0, |i| i + 1)
    }

    pub fn is_blank(&self) -> bool {
        self.used_len() == 0
    }
}

/// A screen of rows: a ring with its first row at `start`.
///
/// With each row the grid keeps how far it may have been written since it was last erased whole: every cell of a row
/// from its mark (`occ`) on is exactly the row's fill, the erased cell it was last erased with ([`Cell::BLANK`], or a
/// blank with the pen's background). Erasing, scrolling and scanning a row then cost the cells written in it, not the
/// screen's width, so ED, SU, SD, IL and DL over rows already erased cost almost nothing. The mark only ever falls
/// through the grid's own erasing calls, which know the cells they blank; anything that takes a row through
/// [`Grid::row_mut`] marks it written to its end, so a path that forgets the mark is slower, never wrong.
///
/// Erasing a whole row to another blank than its fill (a background that changed between erases) is deferred: the row
/// is marked stale with the blank it wants, and its cells are written once, at its next read or write through the grid
/// or at the end of the read ([`Grid::settle`]). A burst of erases between two reads then costs one write a row, not
/// one an erase. Between reads (where the window copies the screen) no row is stale.
#[derive(Clone, Debug)]
pub struct Grid {
    rows: Vec<Row>,
    /// Per physical row: the erased cell it was last erased with whole.
    fill: Vec<Cell>,
    /// Per physical row: the blank a stale row wants.
    want: Vec<Cell>,
    /// Whether any row may be stale.
    any_stale: bool,
    /// Every row is new: its cells [`Cell::BLANK`], nothing written, no flags or time (a new grid, or RIS done). RIS
    /// then has nothing to reset; printing's own path is not taken until a general write clears it, so printing never
    /// pays for it.
    pristine: bool,
    start: usize,
    cols: usize,
    /// The cells the grid's erasing and scanning calls went over, for the tests that pin their cost.
    #[cfg(test)]
    pub(crate) work: std::cell::Cell<u64>,
    /// The rows a region's rotation moved, for the tests that pin its cost.
    #[cfg(test)]
    pub(crate) moves: std::cell::Cell<u64>,
    /// The rows RIS reset, for the test that pins its cost.
    #[cfg(test)]
    pub(crate) resets: std::cell::Cell<u64>,
}

impl Grid {
    pub fn new(cols: usize, rows: usize) -> Grid {
        Grid {
            rows: (0..rows).map(|_| Row::new(cols)).collect(),
            fill: vec![Cell::BLANK; rows],
            want: vec![Cell::BLANK; rows],
            any_stale: false,
            pristine: true,
            start: 0,
            cols,
            #[cfg(test)]
            work: std::cell::Cell::new(0),
            #[cfg(test)]
            moves: std::cell::Cell::new(0),
            #[cfg(test)]
            resets: std::cell::Cell::new(0),
        }
    }

    #[inline]
    fn spend(&self, _cells: usize) {
        #[cfg(test)]
        self.work.set(self.work.get() + _cells as u64);
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    #[inline]
    fn phys(&self, i: usize) -> usize {
        let p = self.start + i;
        if p >= self.rows.len() {
            p - self.rows.len()
        } else {
            p
        }
    }

    /// A row's cells as they are: outside a read no row is stale; inside one, the grid's own calls read a stale row
    /// through [`Grid::cell`], [`Grid::exact_len`] and the rest, or settle it first.
    #[inline]
    pub fn row(&self, i: usize) -> &Row {
        let r = &self.rows[self.phys(i)];
        debug_assert!(!r.stale, "a stale row read whole");
        r
    }

    /// Cell `col` of row `i` as anyone reading the screen sees it (a stale row's wanted blank).
    #[inline]
    pub fn cell(&self, i: usize, col: usize) -> Cell {
        let p = self.phys(i);
        let r = &self.rows[p];
        if r.stale { self.want[p] } else { r.cells[col] }
    }

    /// Writes a stale row's cells: the blank it wants, over the cells it may have written (its fill is that blank
    /// already) or over all of them.
    #[inline]
    fn settle_phys(&mut self, p: usize) {
        let r = &mut self.rows[p];
        if !r.stale {
            return;
        }
        let blank = self.want[p];
        if blank == self.fill[p] {
            let n = ((r.occ & OCC_MASK) as usize).min(r.cells.len());
            r.cells[..n].fill(blank);
            #[cfg(test)]
            self.work.set(self.work.get() + n as u64);
        } else {
            r.cells.fill(blank);
            self.fill[p] = blank;
            #[cfg(test)]
            self.work.set(self.work.get() + r.cells.len() as u64);
        }
        r.occ = 0;
        r.stale = false;
    }

    /// Every stale row written (the end of a read: the window copies the screen next).
    pub fn settle(&mut self) {
        if !self.any_stale {
            return;
        }
        for p in 0..self.rows.len() {
            self.settle_phys(p);
        }
        self.any_stale = false;
    }

    /// Row `i` written, when stale.
    pub fn settle_row(&mut self, i: usize) {
        let p = self.phys(i);
        self.settle_phys(p);
    }

    /// Row `i` as held, stale or not: only its metadata, and its cells up to what [`Grid::exact_len`] found, may be
    /// read (pushing a blank stale row into the scrollback reads none of its cells).
    pub fn row_held(&self, i: usize) -> &Row {
        &self.rows[self.phys(i)]
    }

    /// Row `i`'s flags.
    pub fn row_flags(&self, i: usize) -> u8 {
        self.rows[self.phys(i)].flags
    }

    /// Whether row `i` is stale (its cells not yet its blank).
    pub fn is_stale(&self, i: usize) -> bool {
        self.rows[self.phys(i)].stale
    }

    /// A row to change anywhere: it is marked written to its end.
    #[inline]
    pub fn row_mut(&mut self, i: usize) -> &mut Row {
        self.pristine = false;
        let p = self.phys(i);
        self.settle_phys(p);
        let r = &mut self.rows[p];
        r.occ = (r.cells.len() as u32) | OCC_HAS_WIDE;
        r
    }

    /// A row whose every cell the caller writes (DECALN): a stale row is not written first.
    #[inline]
    pub fn row_mut_whole(&mut self, i: usize) -> &mut Row {
        self.pristine = false;
        let p = self.phys(i);
        let r = &mut self.rows[p];
        r.stale = false;
        r.occ = (r.cells.len() as u32) | OCC_HAS_WIDE;
        r
    }

    /// A row whose cells the caller changes only before `end` (printing): its mark rises to `end` at most.
    #[inline]
    pub fn row_mut_upto(&mut self, i: usize, end: usize) -> &mut Row {
        self.pristine = false;
        let p = self.phys(i);
        self.settle_phys(p);
        let r = &mut self.rows[p];
        let end = end.min(r.cells.len()) as u32;
        let occ = (r.occ & OCC_MASK).max(end);
        r.occ = occ | OCC_HAS_WIDE;
        r
    }

    /// Like [`Grid::row_mut_upto`], for callers that only write narrow (non-wide, non-spacer) cells:
    /// preserves whether the row may already hold wide characters instead of setting the wide bit.
    #[inline]
    pub(crate) fn row_mut_upto_narrow(&mut self, i: usize, end: usize) -> &mut Row {
        self.pristine = false;
        let p = self.phys(i);
        self.settle_phys(p);
        let r = &mut self.rows[p];
        let end = end.min(r.cells.len()) as u32;
        let wide = r.occ & OCC_HAS_WIDE;
        let occ = (r.occ & OCC_MASK).max(end);
        r.occ = wide | occ;
        r
    }

    /// Printing's fast ASCII row lookup: raises the row's mark to at least `col + 1` and reports whether
    /// cell `col` may belong to a wide-character pair, so plain ASCII rows skip reading `cell.flags`.
    #[inline]
    pub(crate) fn row_mut_ascii(&mut self, i: usize, col: usize) -> Option<(&mut Row, bool)> {
        debug_assert!(
            self.is_ready(),
            "printing's path over a grid with stale rows, or pristine"
        );
        let n = self.rows.len();
        let p = self.start + i;
        let p = if p >= n { p - n } else { p };
        let r = self.rows.get_mut(p)?;
        let bits = r.occ;
        let wide = bits & OCC_HAS_WIDE;
        let occ = bits & OCC_MASK;
        let need_wide_check = wide != 0 && (col as u32) < occ;
        r.occ = wide | occ.max(col as u32 + 1);
        Some((r, need_wide_check))
    }

    /// Whether row `i` may hold a wide character or its spacer (a stale row holds only blanks).
    #[inline]
    pub(crate) fn row_has_wide(&self, i: usize) -> bool {
        let r = &self.rows[self.phys(i)];
        !r.stale && (r.occ & OCC_HAS_WIDE != 0)
    }

    /// Printing's own path may write here ([`Grid::row_mut_ascii`]): no row is stale (every row's cells are as they are
    /// read), and the grid is not pristine (the first write after RIS goes the general way, which says so).
    #[inline]
    pub fn is_ready(&self) -> bool {
        !self.any_stale & !self.pristine
    }

    /// Cuts row `i` to `cols` cells when it holds more (a double row's hidden tail).
    pub fn truncate_row(&mut self, i: usize, cols: usize) {
        self.pristine = false;
        let p = self.phys(i);
        if self.rows[p].cells.len() > cols {
            self.settle_phys(p);
            self.rows[p].cells.truncate(cols);
            let r = &mut self.rows[p];
            let wide = r.occ & OCC_HAS_WIDE;
            let occ = (r.occ & OCC_MASK).min(cols as u32);
            r.occ = if occ == 0 { 0 } else { wide | occ };
        }
    }

    /// Sets a row's damage alone: its cells and its mark are left as they are.
    #[inline]
    pub fn set_damage(&mut self, i: usize, damage: u32) {
        let p = self.phys(i);
        self.rows[p].damage = damage;
    }

    /// Sets or clears one of a row's flags alone.
    #[inline]
    pub fn line_size(&self, i: usize) -> LineSize {
        self.rows[self.phys(i)].line_size()
    }

    /// Sets row `i`'s DEC line size; its cells stay.
    pub fn set_line_size(&mut self, i: usize, size: LineSize) {
        self.pristine = false;
        let p = self.phys(i);
        let r = &mut self.rows[p];
        r.flags = (r.flags & !LINE_SIZE) | size.flag();
    }

    pub fn set_row_flag(&mut self, i: usize, flag: u8, on: bool) {
        self.pristine = false;
        let p = self.phys(i);
        self.rows[p].set_flag(flag, on);
    }

    /// How far row `i` may have been written: its cells from here on are exactly its fill (a stale row: none).
    #[inline]
    pub fn occ(&self, i: usize) -> usize {
        let r = &self.rows[self.phys(i)];
        if r.stale {
            0
        } else {
            (r.occ & OCC_MASK) as usize
        }
    }

    /// The erased cell row `i` was last erased with whole: its cells from its mark on are this (a stale row: the
    /// blank it wants).
    #[inline]
    pub fn fill(&self, i: usize) -> Cell {
        let p = self.phys(i);
        if self.rows[p].stale {
            self.want[p]
        } else {
            self.fill[p]
        }
    }

    /// What pushing row `i` into the scrollback goes over: the cells [`Grid::exact_len`] finds.
    pub fn push_cost(&self, i: usize) -> usize {
        let p = self.phys(i);
        let r = &self.rows[p];
        let fill = if r.stale { self.want[p] } else { self.fill[p] };
        if fill != Cell::BLANK {
            r.cells.len()
        } else if r.stale {
            0
        } else {
            (r.occ & OCC_MASK) as usize
        }
    }

    /// Upper bound on non-blank cells of row `i` for pushing into the scrollback: avoids scanning the
    /// cells twice while accounting for the same test work as [`Grid::exact_len`].
    #[inline]
    pub(crate) fn push_bound(&self, i: usize) -> usize {
        let p = self.phys(i);
        let r = &self.rows[p];
        if r.stale {
            return if self.want[p] == Cell::BLANK {
                0
            } else {
                r.cells.len()
            };
        }
        let n = ((r.occ & OCC_MASK) as usize).min(r.cells.len());
        if self.fill[p] != Cell::BLANK && n < r.cells.len() {
            return r.cells.len();
        }
        self.spend(n);
        n
    }

    /// Cells `from..to` of row `i` are now `blank`: the caller wrote `wrote` of them through [`Grid::row_mut_keep`]
    /// (the rest were its fill already).
    pub fn erased(&mut self, i: usize, from: usize, to: usize, wrote: usize, blank: Cell) {
        self.pristine = false;
        let p = self.phys(i);
        self.spend(wrote);
        if self.rows[p].stale {
            if blank == self.want[p] {
                return; // a stale row erased to the blank it wants already: nothing changes
            }
            self.settle_phys(p);
        }
        let r = &mut self.rows[p];
        let len = r.cells.len();
        let wide = r.occ & OCC_HAS_WIDE;
        let mut occ = (r.occ & OCC_MASK) as usize;
        if blank != self.fill[p] {
            // a guard: every caller has raised the mark over the cells it wrote already
            occ = occ.max(to.min(len));
        } else if to >= len {
            occ = occ.min(from);
        }
        let occ = occ.min(len) as u32;
        r.occ = if occ == 0 { 0 } else { wide | occ };
    }

    /// A row for an erase whose cells the caller reports through [`Grid::erased`]: its mark is left as it is (a
    /// stale row is written first).
    #[inline]
    pub fn row_mut_keep(&mut self, i: usize) -> &mut Row {
        self.pristine = false;
        let p = self.phys(i);
        self.settle_phys(p);
        &mut self.rows[p]
    }

    /// Applies the rendition masks without modifying text, wide-cell structure, colors or extras.
    pub(crate) fn mark_rect_row(
        &mut self,
        row: usize,
        span: std::ops::Range<usize>,
        exact: bool,
        clear: u16,
        flip: u16,
    ) {
        self.spend(span.len());
        for cell in &mut self.row_mut_upto_narrow(row, span.end).cells[span] {
            if !exact && cell.holds_no_output() {
                continue;
            }
            cell.flags &= !clear;
            cell.flags ^= flip & !flags::UL_MASK;
            if flip & flags::UL_MASK != 0 {
                let on = cell.flags & flags::UL_MASK == 0;
                cell.flags &= !flags::UL_MASK;
                cell.flags |= u16::from(on) << flags::UL_SHIFT;
            }
            *cell = cell.with_drawn_space();
        }
    }

    /// Edits a rectangle's span in one row. A wide pair straddling an edge loses its glyph on both
    /// halves, but the half outside the span keeps its rendition.
    pub(crate) fn edit_rect_row(
        &mut self,
        row: usize,
        span: std::ops::Range<usize>,
        fill: Option<Cell>,
        keep_colors: bool,
    ) {
        let can_edit = |cell: Cell| fill.is_some() || cell.flags & flags::PROTECTED == 0;
        let first = self.cell(row, span.start);
        let last = self.cell(row, span.end - 1);
        let start =
            span.start - usize::from(span.start > 0 && first.is_spacer() && can_edit(first));
        let end = span.end
            + usize::from(
                last.is_wide()
                    && can_edit(last)
                    && span.end < self.row_held(row).cells.len()
                    && self.cell(row, span.end).is_spacer(),
            );
        let cells = &mut self.row_mut_upto_narrow(row, end).cells[start..end];
        for (col, cell) in (start..end).zip(cells) {
            if !can_edit(*cell) {
                continue;
            }
            if let Some(fill) = fill
                && span.contains(&col)
            {
                let (fg, bg) = if keep_colors {
                    (cell.fg, cell.bg)
                } else {
                    (fill.fg, fill.bg)
                };
                *cell = Cell { fg, bg, ..fill }.with_drawn_space();
            } else {
                Self::blank_rect_glyph(cell);
                if span.contains(&col) {
                    *cell = cell.with_drawn_space();
                }
            }
        }
    }

    /// Copies a span through a scratch row so source and target may overlap. A cut glyph
    /// leaves a space with its rendition, including on the outside of a destination edge.
    pub(crate) fn copy_rect_row(
        &mut self,
        source: usize,
        source_col: usize,
        target: usize,
        target_col: usize,
        cells: &mut [Cell],
    ) {
        let last = cells.len() - 1;
        for (offset, cell) in cells.iter_mut().enumerate() {
            *cell = self.cell(source, source_col + offset);
            cell.flags &= !flags::LEADING;
        }
        if cells[0].is_spacer() {
            Self::blank_rect_glyph(&mut cells[0]);
        }
        if cells[last].is_wide() {
            Self::blank_rect_glyph(&mut cells[last]);
        }

        let end = target_col + cells.len();
        let cut_left = target_col > 0 && self.cell(target, target_col).is_spacer();
        let cut_right = end < self.row_held(target).cells.len()
            && self.cell(target, end - 1).is_wide()
            && self.cell(target, end).is_spacer();
        let row = self.row_mut_upto(target, end + usize::from(cut_right));
        if cut_left {
            Self::blank_rect_glyph(&mut row.cells[target_col - 1]);
        }
        if cut_right {
            Self::blank_rect_glyph(&mut row.cells[end]);
        }
        row.cells[target_col..end].copy_from_slice(cells);
    }

    fn blank_rect_glyph(cell: &mut Cell) {
        cell.ch = ' ' as u32;
        cell.flags &= !(flags::WIDE | flags::SPACER | flags::LEADING);
    }

    /// Every cell of row `i` erased to `blank`, its flags and time kept (an erase from its first column to
    /// its last): deferred when the blank is not its fill (the row goes stale), else only its written cells.
    pub fn blank_cells(&mut self, i: usize, blank: Cell) {
        let p = self.phys(i);
        self.defer_phys(p, blank);
    }

    fn defer_phys(&mut self, p: usize, blank: Cell) {
        if blank != Cell::BLANK {
            self.pristine = false;
        }
        let r = &mut self.rows[p];
        if blank == self.fill[p] {
            // back to its fill: only the cells it may have written (a stale row's are the same ones)
            let n = ((r.occ & OCC_MASK) as usize).min(r.cells.len());
            r.cells[..n].fill(blank);
            r.occ = 0;
            r.stale = false;
            #[cfg(test)]
            self.work.set(self.work.get() + n as u64);
        } else {
            r.stale = true;
            self.want[p] = blank;
            self.any_stale = true;
        }
    }

    /// [`Row::exact_len`] of row `i`, scanning only the cells it may have written.
    pub fn exact_len(&self, i: usize) -> usize {
        let p = self.phys(i);
        let r = &self.rows[p];
        if r.stale {
            return if self.want[p] == Cell::BLANK {
                0
            } else {
                r.cells.len()
            };
        }
        let n = ((r.occ & OCC_MASK) as usize).min(r.cells.len());
        if self.fill[p] != Cell::BLANK && n < r.cells.len() {
            return r.cells.len(); // its last cell is its fill, which is not exactly blank
        }
        self.spend(n);
        r.exact_len_upto(n)
    }

    /// Whether row `i` holds anything a program wrote (ED 2's test of what to keep): a cell that is neither an erased
    /// blank (a space with no style, whatever its background) nor a wide character's pad. Only the cells it may have
    /// written are read; the rest are its fill, an erased blank.
    pub fn holds_output(&self, i: usize) -> bool {
        let p = self.phys(i);
        let r = &self.rows[p];
        if r.stale {
            return false; // its cells are all an erased blank
        }
        let n = ((r.occ & OCC_MASK) as usize).min(r.cells.len());
        self.spend(n);
        r.cells[..n].iter().any(|c| !c.holds_no_output())
    }

    /// Row `i` erased to `blank` at `cols` columns ([`Row::reset`]), writing only the cells it may have written when
    /// its fill is `blank` already.
    pub fn reset_row(&mut self, i: usize, cols: usize, blank: Cell, damage: u32) {
        let p = self.phys(i);
        self.reset_phys(p, cols, blank, damage);
    }

    fn reset_phys(&mut self, p: usize, cols: usize, blank: Cell, damage: u32) {
        let r = &mut self.rows[p];
        if r.cells.len() == cols {
            r.flags = 0;
            r.damage = damage;
            r.time = 0;
            self.defer_phys(p, blank);
        } else {
            self.pristine = false;
            let r = &mut self.rows[p];
            r.reset(cols, blank, damage);
            r.occ = 0;
            r.stale = false;
            self.fill[p] = blank;
            self.spend(cols);
        }
    }

    /// Every row reset to [`Cell::BLANK`] at `cols` columns (RIS). A row that is new already (nothing written since it
    /// was erased to [`Cell::BLANK`], no flags or time) is passed by one test: RIS over an empty screen costs little.
    /// Its damage stays; the caller marks the whole screen.
    pub fn reset_all(&mut self, cols: usize, damage: u32) {
        if self.pristine && self.cols == cols {
            return;
        }
        for p in 0..self.rows.len() {
            let r = &self.rows[p];
            let new = (r.occ & OCC_MASK) == 0
                && !r.stale
                && r.flags == 0
                && r.time == 0
                && r.cells.len() == cols
                && self.fill[p] == Cell::BLANK;
            if !new {
                #[cfg(test)]
                self.resets.set(self.resets.get() + 1);
                self.reset_phys(p, cols, Cell::BLANK, damage);
            }
        }
        // a row reset to a blank over a background is stale until the read's end: new in what it holds
        self.pristine = true;
    }

    /// Every row as it is held: a stale row's cells are those it had (the tables' scans read them, and keep what
    /// they point to a little longer).
    /// What the rows' cells hold in memory.
    pub fn bytes(&self) -> usize {
        self.rows
            .iter()
            .map(|r| r.cells.capacity() * std::mem::size_of::<Cell>())
            .sum()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Row> {
        (0..self.rows.len()).map(move |i| &self.rows[self.phys(i)])
    }

    /// The whole screen scrolls up one row: the top row becomes the bottom one, erased to `blank`.
    #[inline]
    pub fn rotate_up_reset(&mut self, cols: usize, blank: Cell, damage: u32) {
        let p = self.start;
        let next = p + 1;
        self.start = if next >= self.rows.len() { 0 } else { next };
        self.reset_phys(p, cols, blank, damage);
    }

    /// The whole screen scrolls down one row: the bottom row becomes the top one, erased to `blank`.
    pub fn rotate_down_reset(&mut self, cols: usize, blank: Cell, damage: u32) {
        let n = self.rows.len();
        self.start = if self.start == 0 {
            n - 1
        } else {
            self.start - 1
        };
        let p = self.start;
        self.reset_phys(p, cols, blank, damage);
    }

    /// Rows `top..=bottom` move up `n` (`up`) or down `n`, in one pass whatever `n` is (three reversals, no
    /// allocation); the `n` rows that come in at the other end are the ones that left, not yet erased (the caller
    /// erases them).
    pub fn rotate_region(&mut self, top: usize, bottom: usize, n: usize, up: bool) {
        let len = bottom + 1 - top;
        let n = n.min(len);
        if n == 0 || n == len {
            return;
        }
        let k = if up { n } else { len - n };
        self.reverse(top, top + k);
        self.reverse(top + k, bottom + 1);
        self.reverse(top, bottom + 1);
    }

    /// Reverses the order of rows `from..to`, their marks and fills with them.
    fn reverse(&mut self, from: usize, to: usize) {
        let (mut a, mut b) = (from, to);
        while a + 1 < b {
            b -= 1;
            let (pa, pb) = (self.phys(a), self.phys(b));
            self.rows.swap(pa, pb);
            self.fill.swap(pa, pb);
            self.want.swap(pa, pb);
            #[cfg(test)]
            self.moves.set(self.moves.get() + 2);
            a += 1;
        }
    }

    /// The rows in order, taken out (for a resize or a reflow).
    pub fn take_rows(&mut self) -> Vec<Row> {
        self.settle();
        self.rows.rotate_left(self.start);
        self.start = 0;
        self.fill.clear();
        self.want.clear();
        std::mem::take(&mut self.rows)
    }

    /// Puts rows back, in order, at `cols` columns. They are marked written to their ends: they come from outside.
    pub fn set_rows(&mut self, mut rows: Vec<Row>, cols: usize) {
        for r in &mut rows {
            r.occ = (r.cells.len() as u32) | OCC_HAS_WIDE;
            r.stale = false;
        }
        self.fill = vec![Cell::BLANK; rows.len()];
        self.want = vec![Cell::BLANK; rows.len()];
        self.any_stale = false;
        self.pristine = false;
        self.rows = rows;
        self.start = 0;
        self.cols = cols;
    }

    /// Every row's mark holds: its cells from the mark on are exactly its fill, an erased blank (the tests' check,
    /// after any stream).
    #[cfg(test)]
    pub(crate) fn check_marks(&self) -> Result<(), String> {
        for (p, r) in self.rows.iter().enumerate() {
            let (o, has_wide, fill) = (
                (r.occ & OCC_MASK) as usize,
                r.occ & OCC_HAS_WIDE != 0,
                self.fill[p],
            );
            if !fill.is_erased_blank() {
                return Err(format!("physical row {p}: its fill is not an erased blank"));
            }
            if r.stale && !(self.any_stale && self.want[p].is_erased_blank()) {
                return Err(format!(
                    "physical row {p}: stale, unseen or wanting a cell that is not a blank"
                ));
            }
            let blank = if r.stale { self.want[p] } else { Cell::BLANK };
            let new = blank == Cell::BLANK
                && (r.stale || r.cells.iter().all(|c| *c == Cell::BLANK))
                && r.flags == 0
                && r.time == 0;
            if self.pristine && !new {
                return Err(format!(
                    "physical row {p}: the grid is pristine, the row is not new"
                ));
            }
            if !r.stale
                && !has_wide
                && r.cells[..o.min(r.cells.len())]
                    .iter()
                    .any(|c| c.is_wide() || c.is_spacer())
            {
                return Err(format!(
                    "physical row {p}: wide or spacer cell without OCC_HAS_WIDE"
                ));
            }
            if let Some(at) = r.cells.iter().skip(o).position(|c| *c != fill) {
                return Err(format!(
                    "physical row {p}: cell {} is written past its mark {o}",
                    o + at
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::Color;

    /// The written-cells mark lives in the row's padding: a row stays 48 bytes on 64-bit systems.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn a_row_is_48_bytes_with_its_mark() {
        assert_eq!(std::mem::size_of::<Row>(), 48);
    }

    /// The scroll's scan (eight cells at a time from the end) finds the last cell that is not exactly blank, whichever
    /// field differs and wherever it is, a width not a multiple of eight included.
    #[test]
    fn the_scan_finds_the_last_cell_written() {
        let odd: [fn(&mut Cell); 6] = [
            |c| c.ch = 'x' as u32,
            |c| c.fg = Color::indexed(1),
            |c| c.bg = Color::rgb(1, 2, 3),
            |c| c.flags = 1,
            |c| c.flags = 1 << 15,
            |c| c.extra = 1 << 15,
        ];
        for cols in [1, 7, 8, 9, 37, 240] {
            assert_eq!(Row::new(cols).exact_len(), 0);
            for p in 0..cols {
                for set in odd {
                    let mut row = Row::new(cols);
                    set(&mut row.cells[p]);
                    assert_eq!(row.exact_len(), p + 1, "{cols} columns, column {p}");
                    // a cell written before it changes nothing
                    row.cells[0].ch = 'a' as u32;
                    assert_eq!(row.exact_len(), p + 1);
                }
            }
        }
    }
}
