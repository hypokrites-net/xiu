//! What the sequences do to the screen: printing with widths and the pending wrap, the cursor, erasing, inserting and
//! deleting, scrolling into the scrollback, the alternate screens, saved cursors and resets.

use std::ops::Range;

use crate::cell::{CLUSTER_BIT, Cell, Color, flags};
use crate::grid::{LINE_SIZE, LineSize, WRAPPED};
use crate::scrollback::{ScrollUndo, Tables, compact};
use crate::tables::{CLUSTER_MAX, Extra, Link};
use crate::term::{Charset, Core, Cursor, Modes, Saved, reset_tabs};
use unicode_segmentation::UnicodeSegmentation;

/// What a row moved by a budgeted scroll costs of the work budget REP shares, beside the cells written in the row
/// it lets go: about what pushing a blank row into the scrollback costs, in cells.
pub(crate) const ROW_WORK: usize = 16;

impl crate::Term {
    /// Local Clear. Never feed synthetic escapes into a possibly incomplete
    /// program sequence. The alternate screen has no access to primary history.
    pub fn clear_display(&mut self) {
        let c = &mut self.core;
        c.end_grapheme();
        c.damage = c.damage.wrapping_add(1).max(1);
        c.selection = None;
        c.erase_rows(0, c.rows);
        if !c.alt_on {
            c.erase_display(3);
        }
        c.goto_origin(0, 0);
        c.settle();
    }
}

/// DEC Special Graphics for 0x5F to 0x7E, as xterm draws it.
const GRAPHICS: [char; 32] = [
    ' ', '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─',
    '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

/// Before-image of the cells a width correction may have to restore. Ordinary overwrites
/// touch at most two columns and their wide neighbours. Insert mode can shift the row's tail.
#[derive(Debug)]
struct SavedCells {
    row: usize,
    start: usize,
    cells: Vec<Cell>,
    flags: u8,
    time: u64,
}

impl SavedCells {
    fn capture(core: &mut Core, row: usize, col: usize, whole: bool) -> Self {
        core.grid_mut().settle_row(row);
        let r = core.grid().row(row);
        let start = if whole { 0 } else { col.saturating_sub(1) };
        let end = if whole || core.modes.insert {
            r.cells.len()
        } else {
            (col + 3).min(core.cols)
        };
        Self {
            row,
            start,
            cells: r.cells[start..end].to_vec(),
            flags: r.flags,
            time: r.time,
        }
    }

    fn restore(self, core: &mut Core) {
        let end = self.start + self.cells.len();
        if end > core.grid().row_held(self.row).cells.len() {
            core.grid_mut()
                .row_mut(self.row)
                .cells
                .resize(end, Cell::BLANK);
        }
        let r = core.grid_mut().row_mut_upto(self.row, end);
        r.cells[self.start..end].copy_from_slice(&self.cells);
        r.flags = self.flags;
        r.time = self.time;
        core.touch(self.row);
    }
}

/// A provisional width may have overwritten a neighbour or even wrapped/scrolled. Keep only
/// its affected cells and the row that would leave the scrolling region. A new base or a VT
/// control commits this placement simply by dropping the before-image.
#[derive(Debug)]
pub(crate) struct GraphemeBackup {
    col: usize,
    origin: SavedCells,
    displaced: Option<SavedCells>,
    scrolled: bool,
    /// The scroll moved only the rectangle inside the left and right margins (no scrollback).
    rect: bool,
    history: Option<ScrollUndo>,
    hidden: bool,
}

/// What the last print at the last column did when it could not wrap. Any control ends it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Edge {
    #[default]
    Open,
    /// It filled the column, and the cursor stays on it.
    Filled,
    /// It was too wide and was not printed.
    Dropped,
}

impl Core {
    #[inline]
    pub(crate) fn touch(&mut self, row: usize) {
        let g = self.damage;
        self.grid_mut().set_damage(row, g);
        if self.selection.is_some() {
            self.selection_touched(row);
        }
    }

    pub(crate) fn touch_rows(&mut self, from: usize, to: usize) {
        if from == 0 && to + 1 >= self.rows {
            // the whole screen: one mark, not a row each (a scroll moves every row)
            self.screen_damage = self.damage;
            self.screen_revision = self.damage;
            if self.selection.is_some() {
                for r in 0..self.rows {
                    self.selection_touched(r);
                }
            }
            return;
        }
        for r in from..=to.min(self.rows - 1) {
            self.touch(r);
        }
    }

    fn selection_touched(&mut self, row: usize) {
        let abs = if self.alt_on {
            row as u64
        } else {
            self.abs_row(row)
        };
        if let Some(sel) = &self.selection
            && sel.covers_row(abs, self.alt_on)
        {
            self.selection = None;
        }
    }

    // ---- printing ----

    #[inline]
    pub(crate) fn print_char(&mut self, c: char) {
        let slot = self.single_shift.take().unwrap_or(self.cur.gl);
        let charset = self.cur.charset(slot);
        if self.modes.grapheme {
            self.print_grapheme_char(self.map_charset(c, charset));
            return;
        }
        // the common case first: printable ASCII in ASCII, no pending wrap, no insert mode, no selection, a screen with
        // no row erased to another blank and not yet written and not new from RIS, over a cell that is not half of a
        // wide character
        let g = if self.alt_on {
            &mut self.alt
        } else {
            &mut self.primary
        };
        if ((c as u32).wrapping_sub(0x20) < 95)
            & (charset == Charset::Ascii)
            & !self.cur.pending
            & !self.modes.insert
            & self.selection.is_none()
            & g.is_ready()
            & (self.left == 0)
            & (self.right + 1 == self.cols)
        {
            let (col, cols, pen) = (self.cur.col, self.cols, self.cur.pen);
            let (damage, now, row) = (self.damage, self.now, self.cur.row);
            if let Some((r, need_wide_check)) = g.row_mut_ascii(row, col)
                && let Some(cell) = r.cells.get_mut(col)
                && (!need_wide_check || cell.flags & (flags::WIDE | flags::SPACER) == 0)
                && r.flags & LINE_SIZE == 0
            {
                *cell = Cell {
                    ch: c as u32,
                    fg: pen.fg,
                    bg: pen.bg,
                    flags: pen.flags,
                    extra: pen.extra,
                }
                .with_drawn_space();
                r.damage = damage;
                if now != 0 && r.time == 0 {
                    r.time = now;
                }
                self.last_char = Some(c);
                self.step(col + 1, cols);
                return;
            }
        }
        self.print_char_slow(c, charset);
    }

    #[inline(never)]
    fn print_char_slow(&mut self, c: char, charset: Charset) {
        let c = self.map_charset(c, charset);
        let w = self.widths.width(c);
        if w == 0 {
            self.print_zero_width(c);
        } else if self.print_cell(c as u32, w).is_some() {
            self.last_char = Some(c);
        } else {
            self.edge = Edge::Dropped;
        }
    }

    fn map_charset(&self, c: char, charset: Charset) -> char {
        match charset {
            Charset::Ascii => c,
            Charset::Graphics => {
                if ('\x5f'..='\x7e').contains(&c) {
                    GRAPHICS[c as usize - 0x5f]
                } else {
                    c
                }
            }
            _ if self.modes.nrcs && !self.modes.vt52 => {
                // These are the only positions the supported NRCS sets replace.
                let Some(index) = "#@[\\]^_`{|}~".find(c) else {
                    return c;
                };
                let replacements = match charset {
                    Charset::British => "£@[\\]^_`{|}~",
                    Charset::Dutch => "£¾ĳ½|^_`¨ƒ¼´",
                    Charset::Finnish => "#@ÄÖÅÜ_éäöåü",
                    Charset::French => "£à°ç§^_`éùè¨",
                    Charset::FrenchCanadian => "#àâçêî_ôéùèû",
                    Charset::German => "#§ÄÖÜ^_`äöüß",
                    Charset::Italian => "£§°çé^_ùàòèì",
                    Charset::NorwegianDanish => "#ÄÆØÅÜ_äæøåü",
                    Charset::Spanish => "£§¡Ñ¿^_`°ñç~",
                    Charset::Swedish => "#ÉÄÖÅÜ_éäöåü",
                    Charset::Swiss => "ùàéçêîèôäöüû",
                    Charset::Ascii | Charset::Graphics => return c,
                };
                replacements.chars().nth(index).unwrap_or(c)
            }
            _ => c,
        }
    }

    #[inline(never)]
    fn print_grapheme_char(&mut self, c: char) {
        if self.extend_grapheme(c) {
            return;
        }
        let w = self.widths.width(c).max(1);
        self.place_grapheme(c as u32, w);
        self.last_char = Some(c);
        self.last_cluster = None;
    }

    #[inline]
    pub(crate) fn end_grapheme(&mut self) {
        self.edge = Edge::Open;
        if self.grapheme_col.is_some() {
            self.clear_open_grapheme();
        }
    }

    // Keep freeing provisional rows and their history out of the per-control legacy path.
    #[inline(never)]
    fn clear_open_grapheme(&mut self) {
        self.grapheme_col = None;
        self.grapheme_backup = None;
        self.grapheme_tail.clear();
    }

    fn place_grapheme(&mut self, ch: u32, w: usize) {
        self.end_grapheme();
        self.resolve_pending_wrap(w);
        let (row, col) = (self.cur.row, self.cur.col);
        let margin = col + 1 == self.print_edge();
        if w == 2 || margin || self.modes.insert {
            let wraps = w == 2 && margin && self.modes.autowrap;
            // inside narrowed left and right margins only the rectangle scrolls, and only with the cursor in them
            let rect = self.hmargins();
            let scrolled = wraps && row == self.bottom && (!rect || self.in_hmargins());
            let origin = SavedCells::capture(self, row, col, false);
            let displaced = wraps.then(|| {
                let target = if scrolled {
                    self.top
                } else if row == self.bottom {
                    row
                } else {
                    (row + 1).min(self.rows - 1)
                };
                SavedCells::capture(self, target, self.wrap_col(), scrolled)
            });
            self.grapheme_backup = Some(Box::new(GraphemeBackup {
                col,
                origin,
                displaced,
                scrolled,
                rect,
                history: None,
                hidden: w == 2 && margin && !self.modes.autowrap,
            }));
        }
        // Even a dropped wide prefix can acquire a text selector and fit the last column.
        self.grapheme_col = Some(self.print_cell(ch, w).unwrap_or(col));
    }

    /// Only the most recently printed character can grow. Its stored prefix supplies the
    /// bounded UAX #29 lookbehind, including when its next scalar arrives in a later read.
    fn extend_grapheme(&mut self, c: char) -> bool {
        let Some(col) = self.grapheme_col else {
            return false;
        };
        if !self.grapheme_tail.is_empty() {
            return self.extend_dropped_grapheme(c);
        }
        let row = self.cur.row;
        let Some(base) = self.last_char else {
            return false;
        };
        if c.is_ascii() && base.is_ascii() && self.last_cluster.is_none() {
            return false;
        }
        let mut text = String::new();
        let (len, old_width) = if let Some((ch, width)) = self.last_cluster {
            let chars = self.clusters.get(ch & !CLUSTER_BIT);
            text.extend(chars);
            (chars.len(), width)
        } else {
            text.push(base);
            (1, self.widths.width(base).max(1))
        };
        text.push(c);
        if text.graphemes(true).nth(1).is_some() {
            return false;
        }
        if len >= CLUSTER_MAX {
            self.counts.marks_dropped += 1;
            self.remember_dropped_grapheme(&text);
            return true;
        }
        let w = self.widths.cluster_width(&text);
        let ch = self.store_cluster(text.chars().collect());
        if ch == 0 {
            self.remember_dropped_grapheme(&text);
            return true;
        }
        if w == old_width {
            if !self.grapheme_backup.as_ref().is_some_and(|b| b.hidden) {
                self.grid_mut().row_mut_upto_narrow(row, col + 1).cells[col].ch = ch;
                self.touch(row);
            }
        } else {
            self.rewind_grapheme(col);
            self.place_grapheme(ch, w);
        }
        self.last_cluster = Some((ch, w));
        true
    }

    /// A presentation selector or another scalar can change the width of the visible prefix.
    /// Move the cursor back to the head before applying the same margin rules as an ordinary wide cell.
    fn rewind_grapheme(&mut self, col: usize) {
        self.cur.col = col;
        self.cur.pending = false;
        let Some(b) = self.grapheme_backup.take() else {
            return;
        };
        if b.scrolled && b.rect {
            // the rectangle back down; the top row is restored whole below, the cells outside never moved
            self.rect_scroll(self.top, self.bottom, 1, false);
        } else if b.scrolled {
            let (top, bottom) = (self.top, self.bottom);
            self.grid_mut().rotate_region(top, bottom, 1, false);
            self.touch_rows(top, bottom);
        }
        if let Some(undo) = b.history {
            self.counts.scrollback_evicted = self
                .counts
                .scrollback_evicted
                .saturating_add_signed(self.sb.rollback(undo));
        }
        let origin = b.origin;
        if let Some(r) = b.displaced {
            r.restore(self);
        }
        self.cur.row = origin.row;
        self.cur.col = b.col;
        origin.restore(self);
    }

    /// Writes a run of printable ASCII bytes (`0x20..=0x7E`) with the current pen as one span per row
    /// (width 1 known, no per-char width lookup or grapheme work). Called directly from the Ground-state
    /// ASCII fast path in `osc.rs` and pinned cell-by-cell against [`Core::print_char`] in tests.
    pub(crate) fn print_ascii_span(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        debug_assert!(bytes.iter().all(|&b| (0x20..=0x7E).contains(&b)));
        #[cfg(test)]
        {
            self.ascii_span_calls += 1;
            self.ascii_span_bytes += bytes.len() as u64;
        }
        if bytes.len() == 1 {
            self.print_char(bytes[0] as char);
            return;
        }
        if self.single_shift.is_some()
            || self.cur.charset(self.cur.gl) != Charset::Ascii
            || self.modes.insert
            || self.hmargins()
        {
            for &b in bytes {
                self.print_char(b as char);
            }
            return;
        }
        if self.modes.grapheme {
            self.print_ascii_graphemes(bytes);
            return;
        }
        self.print_ascii_run(bytes);
    }

    #[inline(never)]
    fn print_ascii_graphemes(&mut self, bytes: &[u8]) {
        // A Prepend character can join the first ASCII byte. The final base can still grow
        // in the next read, including at the right margin. Interior pairs always break.
        let joined =
            self.last_char.is_some_and(|c| !c.is_ascii()) && self.extend_grapheme(bytes[0] as char);
        let (last, prefix) = bytes[usize::from(joined)..].split_last().unwrap();
        self.end_grapheme();
        if !prefix.is_empty() {
            self.print_ascii_run(prefix);
        }
        self.print_grapheme_char(*last as char);
    }

    fn print_ascii_run(&mut self, bytes: &[u8]) {
        let pen = self.cur.pen;
        let template = Cell {
            ch: 0,
            fg: pen.fg,
            bg: pen.bg,
            flags: pen.flags,
            extra: pen.extra,
        };
        let (damage, now) = (self.damage, self.now);
        let mut rest = bytes;
        while !rest.is_empty() {
            if self.cur.pending {
                if self.modes.autowrap {
                    self.wrap_line();
                } else {
                    self.cur.pending = false;
                }
            }
            let (row, col) = (self.cur.row, self.cur.col);
            let cols = self.line_cols(row);
            let avail = cols - col;
            if !self.modes.autowrap && rest.len() > avail {
                // Without autowrap, characters past the last column repeatedly overwrite `cols - 1`.
                if self.grid().row_has_wide(row) {
                    let occ = self.grid().occ(row);
                    if col < occ {
                        self.clear_pair_at(row, col);
                    }
                    if cols - 1 < occ {
                        self.clear_pair_at(row, cols - 1);
                    }
                }
                let r = self.grid_mut().row_mut_upto_narrow(row, cols);
                let prefix = avail - 1;
                for (cell, &b) in r.cells[col..col + prefix].iter_mut().zip(&rest[..prefix]) {
                    *cell = Cell {
                        ch: b as u32,
                        ..template
                    }
                    .with_drawn_space();
                }
                let last = rest[rest.len() - 1];
                r.cells[cols - 1] = Cell {
                    ch: last as u32,
                    ..template
                }
                .with_drawn_space();
                r.damage = damage;
                if now != 0 && r.time == 0 {
                    r.time = now;
                }
                if self.selection.is_some() {
                    self.selection_touched(row);
                }
                self.step(cols, cols);
                break;
            }
            let k = rest.len().min(avail);
            if self.grid().row_has_wide(row) {
                let occ = self.grid().occ(row);
                if col < occ {
                    self.clear_pair_at(row, col);
                }
                let last_col = col + k - 1;
                if last_col != col && last_col < occ {
                    self.clear_pair_at(row, last_col);
                }
            }
            // Past the written bound every cell is the row's fill. If its attributes
            // already match the pen, this span needs only the new character words.
            let blank = Cell {
                ch: ' ' as u32,
                ..template
            };
            let fresh = col >= self.grid().occ(row) && self.grid().fill(row) == blank;
            let r = self.grid_mut().row_mut_upto_narrow(row, col + k);
            let cells = &mut r.cells[col..col + k];
            if fresh {
                for (cell, &b) in cells.iter_mut().zip(&rest[..k]) {
                    cell.ch = u32::from(b);
                    if b == b' ' {
                        *cell = cell.with_drawn_space();
                    }
                }
            } else {
                for (cell, &b) in cells.iter_mut().zip(&rest[..k]) {
                    *cell = Cell {
                        ch: b as u32,
                        ..template
                    }
                    .with_drawn_space();
                }
            }
            r.damage = damage;
            if now != 0 && r.time == 0 {
                r.time = now;
            }
            if self.selection.is_some() {
                self.selection_touched(row);
            }
            self.step(col + k, cols);
            rest = &rest[k..];
        }
        self.last_char = Some(bytes[bytes.len() - 1] as char);
    }

    fn resolve_pending_wrap(&mut self, width: usize) {
        if self.cur.pending {
            // A saved pending cursor can be restored after the edge was erased. The erased cell is a gap before
            // a wide glyph. Route it through ordinary wide wrapping so every text reader sees LEADING. A literal
            // edge space (including conhost's byte-identical pad) is text.
            let erased_gap = width == 2 && self.print_edge() >= 2 + self.wrap_col() && {
                let edge = self.grid().cell(self.cur.row, self.cur.col);
                edge.is_erased_blank() && edge.flags & flags::DRAWN_SPACE == 0
            };
            if self.modes.autowrap && !erased_gap {
                self.wrap_line();
            } else {
                self.cur.pending = false;
            }
        }
    }

    fn print_cell(&mut self, ch: u32, w: usize) -> Option<usize> {
        self.resolve_pending_wrap(w);
        let cols = self.print_edge();
        if w == 2 && self.cur.col + 1 >= cols {
            if !self.modes.autowrap || cols < 2 + self.wrap_col() {
                // with autowrap off a wide character at the last column is dropped and the cursor stays (as
                // Alacritty does; xterm's own rule is the same in effect: nothing straddles the edge)
                return None;
            }
            let row = self.cur.row;
            let lead = Cell {
                flags: flags::LEADING,
                ..self.blank()
            };
            if self.grid().row_has_wide(row) && cols - 1 < self.grid().occ(row) {
                self.clear_pair_at(row, cols - 1);
            }
            self.grid_mut().row_mut_upto_narrow(row, cols).cells[cols - 1] = lead;
            // The wide character is written after the wrap, on the next row. This lead and a
            // pair cleared above do not store damage, and wrap_line only sets WRAPPED.
            self.touch(row);
            self.wrap_line();
        }
        if self.modes.insert {
            self.insert_blanks(self.cur.row, self.cur.col, w);
        }
        let col = self.cur.col;
        self.write_cell(ch, w);
        Some(col)
    }

    fn write_cell(&mut self, ch: u32, w: usize) {
        let (row, col) = (self.cur.row, self.cur.col);
        let edge = self.print_edge();
        if self.grid().row_has_wide(row) {
            let occ = self.grid().occ(row);
            if col < occ {
                self.clear_pair_at(row, col);
            }
            if w == 2 && col + 1 < occ {
                self.clear_pair_at(row, col + 1);
            }
        }
        let pen = self.cur.pen;
        let (damage, now) = (self.damage, self.now);
        let r = if w == 2 {
            self.grid_mut().row_mut_upto(row, col + 2)
        } else {
            self.grid_mut().row_mut_upto_narrow(row, col + 1)
        };
        r.cells[col] = Cell {
            ch,
            fg: pen.fg,
            bg: pen.bg,
            flags: pen.flags | ((w as u16 - 1) * flags::WIDE),
            extra: pen.extra,
        }
        .with_drawn_space();
        if w == 2 {
            r.cells[col + 1] = Cell {
                ch: ' ' as u32,
                fg: pen.fg,
                bg: pen.bg,
                flags: pen.flags | flags::SPACER,
                extra: pen.extra,
            };
        }
        r.damage = damage;
        if now != 0 && r.time == 0 {
            r.time = now;
        }
        if self.selection.is_some() {
            self.selection_touched(row);
        }
        self.step(col + w, edge);
    }

    /// The cursor after a print up to column `next`: on the last column before `edge` it stays.
    #[inline]
    fn step(&mut self, next: usize, edge: usize) {
        let full = next >= edge;
        self.cur.col = if full { edge - 1 } else { next };
        self.cur.pending = full && self.modes.autowrap;
        self.edge = if full && !self.modes.autowrap {
            Edge::Filled
        } else {
            Edge::Open
        };
    }

    /// Overwriting either half of a wide character clears both.
    fn clear_pair_at(&mut self, row: usize, col: usize) {
        let cols = self.cols;
        if col >= cols {
            return;
        }
        // read first: most cells are no pair's, and a stale row's are blanks (it stays stale)
        let cell = self.grid().cell(row, col);
        if !(cell.is_spacer() && col > 0) && !(cell.is_wide() && col + 1 < cols) {
            return;
        }
        let blank = self.blank();
        let r = self.grid_mut().row_mut_upto_narrow(row, col + 2);
        if cell.is_spacer() && col > 0 {
            r.cells[col - 1] = blank;
            r.cells[col] = blank;
        } else if cell.is_wide() && col + 1 < cols {
            r.cells[col + 1] = blank;
            r.cells[col] = blank;
        }
    }

    /// A zero-width character joins the cell before it: after a pending wrap, or a print that filled the last column
    /// without autowrap, the last column's cell; after a wide spacer, the wide character; at column 0 the end of the
    /// row that wrapped into this one (readline goes on to the next row before it sends the mark), else it stands alone
    /// over a blank. The cursor stays. It goes with a wide character that did not fit.
    fn print_zero_width(&mut self, c: char) {
        let (mut row, mut col) = (self.cur.row, self.cur.col);
        if self.edge == Edge::Dropped {
            return;
        }
        if !self.cur.pending && self.edge == Edge::Open {
            if let Some(end) = self.end_of_wrapped_row() {
                (row, col) = end;
            } else if col == 0 {
                let pen = self.cur.pen;
                let chars = vec![' ', c];
                let ch = self.store_cluster(chars);
                if ch == 0 {
                    return;
                }
                if self.grid().row_has_wide(row) {
                    self.clear_pair_at(row, 0);
                }
                let r = self.grid_mut().row_mut_upto_narrow(row, 1);
                r.cells[0] = Cell {
                    ch,
                    fg: pen.fg,
                    bg: pen.bg,
                    flags: pen.flags,
                    extra: pen.extra,
                };
                self.touch(row);
                return;
            } else {
                col -= 1;
            }
        }
        if col > 0 && self.grid().cell(row, col).is_spacer() {
            col -= 1;
        }
        let cell = self.grid().cell(row, col);
        // Do not attach a concealed scalar to a visible base. A cluster
        // has only one rendition, including after compaction into history.
        if self.cur.pen.flags & flags::INVISIBLE != 0 && cell.flags & flags::INVISIBLE == 0 {
            return;
        }
        let ch = if cell.is_cluster() {
            let existing = self.clusters.get(cell.ch & !CLUSTER_BIT);
            if existing.len() >= CLUSTER_MAX {
                self.counts.marks_dropped += 1;
                return;
            }
            let mut chars = Vec::with_capacity(existing.len() + 1);
            chars.extend_from_slice(existing);
            chars.push(c);
            self.store_cluster(chars)
        } else {
            self.store_cluster(vec![cell.char().unwrap_or(' '), c])
        };
        if ch == 0 {
            return;
        }
        self.grid_mut().row_mut_upto_narrow(row, col + 1).cells[col].ch = ch;
        self.touch(row);
    }

    /// With the cursor at the start of a row that the row above wrapped into: the last cell printed up there.
    fn end_of_wrapped_row(&self) -> Option<(usize, usize)> {
        let row = self.cur.row.checked_sub(1)?;
        if self.cur.col > 0 || self.hmargins() || self.grid().row_flags(row) & WRAPPED == 0 {
            return None;
        }
        let mut col = self.line_cols(row) - 1;
        if self.grid().cell(row, col).flags & flags::LEADING != 0 {
            col = col.checked_sub(1)?;
        }
        let cell = self.grid().cell(row, col);
        (!cell.is_erased_blank() || cell.flags & flags::DRAWN_SPACE != 0).then_some((row, col))
    }

    fn store_cluster(&mut self, chars: Vec<char>) -> u32 {
        if self.clusters.is_full(chars.len()) {
            self.full_clusters(chars)
        } else {
            CLUSTER_BIT | self.clusters.add(chars.into_boxed_slice()).unwrap()
        }
    }

    /// The cluster table is full: collect what nothing on the screens holds when the gate allows it, then try once
    /// more; 0 when still full (the mark is dropped and counted).
    fn full_clusters(&mut self, chars: Vec<char>) -> u32 {
        self.counts.clusters_full += 1;
        if !self.cluster_gate.open() {
            self.counts.marks_dropped += 1;
            return 0;
        }
        self.counts.cluster_scans += 1;
        let mut used = vec![false; self.clusters.capacity_index()];
        if let Some((ch, _)) = self.last_cluster {
            used[(ch & !CLUSTER_BIT) as usize] = true;
        }
        if let Some(backup) = &self.grapheme_backup {
            for r in std::iter::once(&backup.origin).chain(&backup.displaced) {
                for c in &r.cells {
                    if c.is_cluster() {
                        used[(c.ch & !CLUSTER_BIT) as usize] = true;
                    }
                }
            }
        }
        for g in [&self.primary, &self.alt] {
            for r in g.iter() {
                for c in &r.cells {
                    if c.is_cluster()
                        && let Some(u) = used.get_mut((c.ch & !CLUSTER_BIT) as usize)
                    {
                        *u = true;
                    }
                }
            }
        }
        let freed = self.clusters.collect(&used);
        self.cluster_gate
            .scanned(freed >= crate::tables::CLUSTER_BYTES_MAX / 8);
        match self.clusters.add(chars.into_boxed_slice()) {
            Some(i) => CLUSTER_BIT | i,
            None => {
                self.counts.marks_dropped += 1;
                0
            }
        }
    }

    /// REP: the last printed character again, clamped to the cells left before the region's end plus at most one screen
    /// of scrolled rows, and to the work budget: 16 cells a byte read, with at most one screen carried between reads,
    /// so a stream of `CSI 65535 b` costs what plain text does however it is cut into reads. Either clamp is counted.
    pub(crate) fn repeat(&mut self, n: usize) {
        let Some(c) = self.last_char else { return };
        let left =
            (self.bottom.saturating_sub(self.cur.row)) * self.cols + (self.cols - self.cur.col);
        let max = (left + self.rows * self.cols).min(self.work_budget);
        if self.modes.grapheme {
            let (ch, w) = self
                .last_cluster
                .unwrap_or_else(|| (c as u32, self.widths.width(c).max(1)));
            let count = n.min(max / w);
            self.counts.rep_clamped += u64::from(count < n);
            self.work_budget -= count * w;
            if count > 0 {
                self.end_grapheme();
                for _ in 1..count {
                    self.print_cell(ch, w);
                }
                self.place_grapheme(ch, w);
            }
            return;
        }
        if n > max {
            self.counts.rep_clamped += 1;
        }
        let n = n.min(max);
        self.work_budget -= n;
        let graphics = self.cur.charset(self.cur.gl) == Charset::Graphics;
        if self.widths.width(c) != 1 || self.modes.insert || graphics || self.hmargins() {
            // last_char already holds the rendered character. Keep a Dutch '|' from mapping again to 'ƒ'.
            let charset = if graphics {
                Charset::Graphics
            } else {
                Charset::Ascii
            };
            for _ in 0..n {
                self.print_char_slow(c, charset);
            }
            return;
        }
        // a narrow character: whole runs of cells at a time
        let pen = self.cur.pen;
        let cell = Cell {
            ch: c as u32,
            fg: pen.fg,
            bg: pen.bg,
            flags: pen.flags,
            extra: pen.extra,
        }
        .with_drawn_space();
        let mut left = n;
        while left > 0 {
            if self.cur.pending {
                if !self.modes.autowrap {
                    break;
                }
                self.wrap_line();
            }
            let (row, col) = (self.cur.row, self.cur.col);
            let cols = self.line_cols(row);
            let k = left.min(cols - col);
            if self.grid().row_has_wide(row) {
                self.clear_pair_at(row, col);
                self.clear_pair_at(row, col + k - 1);
            }
            let now = self.now;
            let r = self.grid_mut().row_mut_upto_narrow(row, col + k);
            r.cells[col..col + k].fill(cell);
            if now != 0 && r.time == 0 {
                r.time = now;
            }
            self.touch(row);
            left -= k;
            self.step(col + k, cols);
            if self.edge == Edge::Filled {
                break;
            }
        }
    }

    // ---- line feeds and scrolling ----

    pub(crate) fn wrap_line(&mut self) {
        let row = self.cur.row;
        self.grid_mut().set_row_flag(row, WRAPPED, true);
        self.linefeed();
        self.cur.col = self.wrap_col();
        self.cur.pending = false;
    }

    /// Left and right margins narrower than the screen (DECLRMM and DECSLRM).
    #[inline]
    pub(crate) fn hmargins(&self) -> bool {
        self.left != 0 || self.right + 1 != self.cols
    }

    /// The cursor's column is inside the left and right margins.
    pub(crate) fn in_hmargins(&self) -> bool {
        (self.left..=self.right).contains(&self.cur.col)
    }

    /// Where a wrapped line starts: the left margin.
    fn wrap_col(&self) -> usize {
        if self.hmargins() { self.left } else { 0 }
    }

    /// The column printing stops before: past the right margin while the cursor is not beyond it, as xterm's.
    fn print_edge(&self) -> usize {
        let edge = if self.cur.col <= self.right {
            self.right + 1
        } else {
            self.cols
        };
        edge.min(self.line_cols(self.cur.row))
    }

    /// The columns row `row` shows: half the screen's on a double-width or double-height row (xterm keeps the
    /// cells past them, unshown).
    pub(crate) fn line_cols(&self, row: usize) -> usize {
        if self.grid().line_size(row).is_double() {
            (self.cols / 2).max(1)
        } else {
            self.cols
        }
    }

    /// DECSWL, DECDWL and DECDHL (ESC # 5, 6, 3, 4) on the cursor's row: on a double row the cursor stays within
    /// its half, as xterm's.
    pub(crate) fn set_line_size(&mut self, size: LineSize) {
        let row = self.cur.row;
        if self.grid().line_size(row) == size {
            return;
        }
        self.grid_mut().set_line_size(row, size);
        self.touch(row);
        let last = self.line_cols(row) - 1;
        if self.cur.col > last {
            self.cur.col = last;
            self.cur.pending = false;
        }
    }

    /// CR, as xterm's: the left margin, or column one from left of it.
    pub(crate) fn carriage_return(&mut self) {
        if self.cur.pending {
            self.end_wrap_before_linefeed();
        }
        self.cur.col = if self.modes.origin || self.cur.col >= self.left {
            self.left
        } else {
            0
        };
        self.cur.pending = false;
    }

    /// Scrolls the rectangle of rows `top..=bottom` and the left and right margins `n` rows, up or down; the cells
    /// outside stay, wide characters cut by a margin are cleared, and nothing goes into the scrollback.
    fn rect_scroll(&mut self, top: usize, bottom: usize, n: usize, up: bool) {
        let (l, r) = (self.left, self.right);
        let n = n.min(bottom + 1 - top);
        if n == 0 {
            return;
        }
        for row in top..=bottom {
            self.clear_split_pair_at(row, l);
            self.clear_split_pair_at(row, r + 1);
        }
        let rect: Vec<Vec<Cell>> = (top..=bottom)
            .map(|row| (l..=r).map(|c| self.grid().cell(row, c)).collect())
            .collect();
        let blank = self.blank();
        for (i, row) in (top..=bottom).enumerate() {
            let src = if up {
                i.checked_add(n)
            } else {
                i.checked_sub(n)
            };
            let cells = &mut self.grid_mut().row_mut(row).cells[l..=r];
            match src.and_then(|s| rect.get(s)) {
                Some(s) => cells.copy_from_slice(s),
                None => cells.fill(blank),
            }
        }
        self.touch_rows(top, bottom);
    }

    /// A pending edge followed by CR or LF ends a wrap into a blank continuation. Also handle editors that
    /// paint over both the edge and the continuation with spaces before sending LF. Cursor movement inside a
    /// populated continuation, or from the left edge across readline's eager wrap, preserves the link.
    #[inline]
    pub(crate) fn end_wrap_before_linefeed(&mut self) {
        if self.grid().row_flags(self.cur.row) & WRAPPED != 0 {
            self.end_wrap_of_spaces();
        }
    }

    #[inline(never)]
    fn end_wrap_of_spaces(&mut self) {
        let row = self.cur.row;
        let blank = |c: Cell| c.ch == ' ' as u32 && c.flags & (flags::LEADING | flags::SPACER) == 0;
        let next = row + 1;
        let ended = (self.cur.pending || blank(self.grid().cell(row, self.cols - 1)))
            && (next == self.rows || {
                // The cells past the mark are the row's fill, blank.
                let n = self.grid().occ(next);
                let paid = n <= self.work_budget;
                self.work_budget -= if paid { n } else { 0 };
                self.counts.work_clamped += u64::from(!paid);
                paid && (0..n).all(|c| blank(self.grid().cell(next, c)))
            });
        if ended {
            self.clear_wrap(row);
        }
    }

    fn clear_wrap(&mut self, row: usize) {
        if self.grid().row_flags(row) & WRAPPED != 0 {
            self.grid_mut().set_row_flag(row, WRAPPED, false);
            self.touch(row);
        }
    }

    /// IND and LF: down a row, scrolling the region at its bottom.
    #[inline]
    pub(crate) fn linefeed(&mut self) {
        self.cur.pending = false;
        if self.cur.row == self.bottom {
            if self.hmargins() {
                if self.in_hmargins() {
                    self.rect_scroll(self.top, self.bottom, 1, true);
                }
            } else if !self.alt_on && self.top == 0 && self.bottom == self.rows - 1 {
                self.scroll_up_one_primary();
            } else {
                self.scroll_up(1);
            }
        } else if self.cur.row + 1 < self.rows {
            self.cur.row += 1;
        }
    }

    /// Fast path for a single-row primary whole-screen scroll (LF at the bottom row): pushes the top
    /// row into the scrollback ring in place and rotates the grid without reallocating any row.
    #[inline]
    fn scroll_up_one_primary(&mut self) {
        let (cols, damage) = (self.cols, self.damage);
        let blank = self.blank();
        self.push_to_scrollback(0);
        self.primary.rotate_up_reset(cols, blank, damage);
        self.screen_damage = damage;
        if self.selection.is_some() {
            self.selection_touched(self.rows - 1);
        }
    }

    /// RI: up a row, scrolling the region down at its top.
    pub(crate) fn reverse_index(&mut self) {
        self.cur.pending = false;
        if self.cur.row == self.top {
            if !self.hmargins() || self.in_hmargins() {
                self.scroll_down(1);
            }
        } else if self.cur.row > 0 {
            self.cur.row -= 1;
        }
    }

    /// The top row of the primary screen into the scrollback.
    pub(crate) fn push_to_scrollback(&mut self, row: usize) -> usize {
        let n = self.primary.push_bound(row);
        // a stale row is written only when its cells are kept (a background); a blank one keeps none of them
        if self.primary.is_stale(row) && (n > 0 || self.primary.row_flags(row) & WRAPPED != 0) {
            self.primary.settle_row(row);
        }
        if self.grapheme_backup.as_ref().is_some_and(|b| b.scrolled) {
            self.push_provisional_row(row);
            return n;
        }
        let r = self.primary.row_held(row);
        let t = Tables {
            widths: self.widths,
            clusters: &mut self.clusters,
            extras: &mut self.extras,
            links: &mut self.links,
        };
        let gone = self.sb.push_compact(r, n, &t);
        self.counts.scrollback_evicted += gone as u64;
        n
    }

    #[inline(never)]
    fn push_provisional_row(&mut self, row: usize) {
        let t = Tables {
            widths: self.widths,
            clusters: &mut self.clusters,
            extras: &mut self.extras,
            links: &mut self.links,
        };
        let r = compact(self.primary.row_held(row), &t);
        let (gone, undo) = self.sb.push_reversible(r);
        self.grapheme_backup.as_mut().unwrap().history = Some(undo);
        self.counts.scrollback_evicted += gone as u64;
    }

    /// How many of `n` rows a budgeted scroll may move: the first always; each further one while the work budget REP
    /// shares covers it, [`ROW_WORK`] a row plus what the row it lets go (`leaving`, in the order they go) really
    /// costs: the cells written in it, or, going into the scrollback (`into_sb`), the cells kept there (all of a row
    /// with a background). An erase to another blank is deferred to the read's end, one write a row however many come.
    /// Spends what it allows; a cut is counted.
    fn afford_rows(
        &mut self,
        n: usize,
        leaving: impl Iterator<Item = usize>,
        into_sb: bool,
    ) -> usize {
        let mut allowed = 0;
        for (i, row) in leaving.take(n).enumerate() {
            let g = self.grid();
            let cost = ROW_WORK
                + if into_sb {
                    g.push_cost(row).max(g.occ(row))
                } else {
                    g.occ(row)
                };
            if i > 0 && cost > self.work_budget {
                self.counts.work_clamped += 1;
                break;
            }
            self.work_budget = self.work_budget.saturating_sub(cost);
            allowed += 1;
        }
        allowed
    }

    /// Scrolls the region up `n` rows. Rows leaving the top of the primary screen go into the scrollback when the
    /// region begins at the first row; others are let go.
    pub(crate) fn scroll_up(&mut self, n: usize) {
        self.scroll_up_by(n, false);
    }

    /// SU's scroll: `n` rows at most, as the work budget allows (`budgeted`); LF's is never cut.
    pub(crate) fn scroll_up_by(&mut self, n: usize, budgeted: bool) {
        if self.hmargins() {
            return self.rect_scroll(self.top, self.bottom, n, true);
        }
        let into_sb = !self.alt_on && self.top == 0;
        self.region_up(self.top, self.bottom, n, budgeted, into_sb);
    }

    /// Rows `top..=bottom` up `n`: the rows leaving the top go into the scrollback (`into_sb`) or are let go.
    fn region_up(&mut self, top: usize, bottom: usize, n: usize, budgeted: bool, into_sb: bool) {
        let mut n = n.min(bottom - top + 1);
        if budgeted {
            n = self.afford_rows(n, top..=bottom, into_sb);
        }
        if n == 0 {
            return;
        }
        // A top-anchored region adds history even though rows below it stay put
        // on screen. Those rows acquire new absolute line numbers.
        let old_bottom = self.abs_row(bottom);
        if into_sb && let Some(sel) = &mut self.selection {
            let (a, b) = sel.ordered();
            if a.line > old_bottom {
                sel.anchor.line += n as u64;
                sel.head.line += n as u64;
                for segment in &mut self.selection_segments {
                    segment.anchor.line += n as u64;
                    segment.head.line += n as u64;
                }
            } else if b.line > old_bottom {
                self.selection = None;
            }
        }
        let (cols, damage) = (self.cols, self.damage);
        let blank = self.blank();
        if top == 0 && bottom == self.rows - 1 {
            for _ in 0..n {
                if into_sb {
                    self.push_to_scrollback(0);
                }
                self.grid_mut().rotate_up_reset(cols, blank, damage);
            }
        } else {
            if into_sb {
                for i in top..top + n {
                    self.push_to_scrollback(i);
                }
            }
            self.grid_mut().rotate_region(top, bottom, n, true);
            for i in bottom + 1 - n..=bottom {
                self.grid_mut().reset_row(i, cols, blank, damage);
            }
        }
        if into_sb && bottom == self.rows - 1 {
            // the whole primary screen went up into the scrollback: its rows keep their absolute lines and their
            // cells, so a selection is kept; only the new rows at the bottom are news to it
            self.screen_damage = self.damage;
            if self.selection.is_some() {
                for r in self.rows - n..self.rows {
                    self.selection_touched(r);
                }
            }
        } else {
            self.touch_rows(top, bottom);
        }
    }

    pub(crate) fn scroll_down(&mut self, n: usize) {
        self.scroll_down_by(n, false);
    }

    /// SD and IL's scroll: `n` rows at most, as the work budget allows (`budgeted`); RI's is never cut.
    pub(crate) fn scroll_down_by(&mut self, n: usize, budgeted: bool) {
        if self.hmargins() {
            return self.rect_scroll(self.top, self.bottom, n, false);
        }
        let (top, bottom) = (self.top, self.bottom);
        let mut n = n.min(bottom - top + 1);
        if budgeted {
            n = self.afford_rows(n, (top..=bottom).rev(), false);
        }
        let (cols, damage) = (self.cols, self.damage);
        let blank = self.blank();
        if top == 0 && bottom == self.rows - 1 {
            for _ in 0..n {
                self.grid_mut().rotate_down_reset(cols, blank, damage);
            }
        } else {
            self.grid_mut().rotate_region(top, bottom, n, false);
            for i in top..top + n {
                self.grid_mut().reset_row(i, cols, blank, damage);
            }
        }
        self.touch_rows(top, bottom);
    }

    // ---- the cursor ----

    pub(crate) fn goto(&mut self, row: usize, col: usize) {
        self.cur.row = row.min(self.rows - 1);
        self.cur.col = col.min(self.line_cols(self.cur.row) - 1);
        self.cur.pending = false;
    }

    /// CUP and HVP: 1-based, relative to the region under origin mode.
    pub(crate) fn goto_origin(&mut self, row: usize, col: usize) {
        if self.modes.origin {
            let r = (self.top + row.saturating_sub(1)).min(self.bottom);
            let c = (self.left + col.saturating_sub(1)).min(self.right);
            self.goto(r, c);
        } else {
            self.goto(row.saturating_sub(1), col.saturating_sub(1));
        }
    }

    pub(crate) fn up(&mut self, n: usize) {
        let floor = if self.cur.row >= self.top {
            self.top
        } else {
            0
        };
        let r = self.cur.row.saturating_sub(n).max(floor);
        self.goto(r, self.cur.col);
    }

    pub(crate) fn down(&mut self, n: usize) {
        let ceil = if self.cur.row <= self.bottom {
            self.bottom
        } else {
            self.rows - 1
        };
        let r = (self.cur.row + n).min(ceil);
        self.goto(r, self.cur.col);
    }

    pub(crate) fn tab_forward(&mut self, n: usize) {
        let mut col = self.cur.col;
        let cols = self.line_cols(self.cur.row);
        for _ in 0..n {
            match (col + 1..cols).find(|&c| self.tabs[c]) {
                Some(c) => col = c,
                None => {
                    col = cols - 1;
                    break;
                }
            }
        }
        self.cur.col = col;
        self.cur.pending = false;
    }

    pub(crate) fn tab_back(&mut self, n: usize) {
        let mut col = self.cur.col;
        for _ in 0..n {
            match (0..col).rev().find(|&c| self.tabs[c]) {
                Some(c) => col = c,
                None => {
                    col = 0;
                    break;
                }
            }
        }
        self.cur.col = col;
        self.cur.pending = false;
    }

    // ---- erasing, inserting, deleting ----

    /// DECFRA accepts printable Latin-1 and, as in xterm, printable Unicode.
    pub(crate) fn fill_rectangle(&mut self, bounds: [u16; 4], code: u16) {
        let Some(ch) = char::from_u32(u32::from(code)) else {
            return;
        };
        if matches!(code, 32..=126 | 160..=255) || (code >= 256 && self.widths.width(ch) > 0) {
            let ch = self.map_charset(ch, self.cur.charset(self.cur.gl));
            self.edit_rectangle(bounds, Some(ch));
        }
    }

    fn rectangle(&self, [pt, pl, pb, pr]: [u16; 4]) -> (Range<usize>, Range<usize>) {
        let (origin_row, origin_col, max_row, max_col) = if self.modes.origin {
            (self.top, self.left, self.bottom, self.right)
        } else {
            (0, 0, self.rows - 1, self.cols - 1)
        };
        let top = (origin_row + usize::from(pt.saturating_sub(1))).min(max_row);
        let left = (origin_col + usize::from(pl.saturating_sub(1))).min(max_col);
        let bottom = if pb == 0 {
            max_row
        } else {
            (origin_row + usize::from(pb - 1)).min(max_row)
        };
        let right = if pr == 0 {
            max_col
        } else {
            (origin_col + usize::from(pr - 1)).min(max_col)
        };
        (top..bottom + 1, left..right + 1)
    }

    fn spend_rectangle_work(&mut self, cost: usize) -> bool {
        // A short sequence can visit a whole screen. Charge the rectangle to REP's budget.
        if cost > self.work_budget {
            self.counts.work_clamped += 1;
            return false;
        }
        self.work_budget -= cost;
        true
    }

    /// DECRQCRA with xterm's default checksum flags. The page is the active screen.
    pub(crate) fn rectangle_checksum(&mut self, bounds: [u16; 4]) -> Option<u16> {
        let (rows, cols) = self.rectangle(bounds);
        if !self.spend_rectangle_work(rows.len() * cols.len()) {
            return None;
        }
        let mut checksum = 0u16;
        for row in rows {
            for col in cols.clone() {
                let cell = self.grid().cell(row, col);
                if cell.holds_no_output() && cell.flags & flags::DRAWN_SPACE == 0 {
                    continue;
                }
                let base = if cell.is_cluster() {
                    self.clusters
                        .get(cell.ch & !CLUSTER_BIT)
                        .first()
                        .copied()
                        .unwrap_or('\x1b') as u32
                } else {
                    cell.ch
                };
                // DEC uses an 8-bit character code. A wide continuation without a
                // character code and a base outside that range use the ESC value.
                let code = if !cell.is_spacer() && (0x20..=0xff).contains(&base) {
                    base as u16
                } else {
                    0x1b
                };
                let mut value = code;
                for (attribute, weight) in [
                    (flags::PROTECTED, 0x04),
                    (flags::INVISIBLE, 0x08),
                    (flags::UL_MASK, 0x10),
                    (flags::INVERSE, 0x20),
                    (flags::BLINK, 0x40),
                    (flags::BOLD, 0x80),
                ] {
                    if cell.flags & attribute != 0 {
                        value += weight;
                    }
                }
                checksum = checksum.wrapping_sub(value);
            }
        }
        Some(checksum)
    }

    /// DECCARA/DECRARA change only rendition, leaving the cursor and pending wrap alone.
    pub(crate) fn mark_rectangle(&mut self, bounds: [u16; 4], clear: u16, flip: u16) {
        let (rows, cols) = self.rectangle(bounds);
        if rows.is_empty() || cols.is_empty() || clear | flip == 0 {
            return;
        }
        let exact = self.attr_extent == 2;
        let width = self.cols;
        let (top, bottom) = (rows.start, rows.end - 1);
        let cost = if exact {
            rows.len() * cols.len()
        } else {
            (bottom - top) * width + cols.len()
        };
        if !self.spend_rectangle_work(cost) {
            return;
        }
        for row in rows {
            let left = if exact || row == top { cols.start } else { 0 };
            let right = if exact || row == bottom {
                cols.end
            } else {
                width
            };
            self.grid_mut()
                .mark_rect_row(row, left..right, exact, clear, flip);
            self.touch(row);
        }
    }

    /// DECCRA copies cells and their rendition within the active screen.
    pub(crate) fn copy_rectangle(&mut self, bounds: [u16; 4], top: u16, left: u16) {
        let (source_rows, source_cols) = self.rectangle(bounds);
        let (target_rows, target_cols) = self.rectangle([top, left, 0, 0]);
        let height = source_rows.len().min(target_rows.len());
        let width = source_cols.len().min(target_cols.len());
        if height == 0 || width == 0 || !self.spend_rectangle_work(height * width) {
            return;
        }

        // Work upwards when moving down, and buffer each row before writing it.
        // This protects unread source cells when the rectangles overlap.
        let mut cells = vec![Cell::BLANK; width];
        for offset in 0..height {
            let offset = if target_rows.start > source_rows.start {
                height - 1 - offset
            } else {
                offset
            };
            let source = source_rows.start + offset;
            let target = target_rows.start + offset;
            self.grid_mut().copy_rect_row(
                source,
                source_cols.start,
                target,
                target_cols.start,
                &mut cells,
            );
            self.touch(target);
        }
    }

    /// DECFRA and DECERA replace cells with the pen's rendition. DECSERA blanks only unprotected
    /// characters and retains their rendition. The cursor and its pending wrap stay in place.
    pub(crate) fn edit_rectangle(&mut self, bounds: [u16; 4], fill: Option<char>) {
        let (rows, cols) = self.rectangle(bounds);
        if rows.is_empty() || cols.is_empty() || !self.spend_rectangle_work(rows.len() * cols.len())
        {
            return;
        }
        let pen = self.cur.pen;
        let fill = fill.map(|ch| Cell {
            ch: ch as u32,
            fg: pen.fg,
            bg: pen.bg,
            flags: pen.flags,
            extra: pen.extra,
        });
        let keep_colors = pen.fg == Color::DEFAULT && pen.bg == Color::DEFAULT;
        for row in rows {
            self.grid_mut()
                .edit_rect_row(row, cols.clone(), fill, keep_colors);
            self.touch(row);
        }
    }

    /// Erases cells `from..to` of a row (bce), with the wide pairs at the edges. An erase that reaches the last
    /// column cuts a double row's hidden tail too.
    pub(crate) fn erase_cells(&mut self, row: usize, from: usize, to: usize) {
        let cols = self.cols;
        let to_end = to >= cols;
        let to = to.min(cols);
        if from >= to {
            return;
        }
        let blank = self.blank();
        if to_end {
            // its last column is blank now: nothing goes on from it into the next row
            self.clear_wrap(row);
            self.grid_mut().truncate_row(row, cols);
        }
        if from == 0 && to_end {
            // the whole row's cells (ED 0 from its first column, ED 1 from its last, EL 1 at the last column): no pair
            // is left to split, and another blank waits for the row's next read
            self.grid_mut().blank_cells(row, blank);
            self.touch(row);
            return;
        }
        // the cells from the row's mark on are its fill already: with the same blank they need no writing
        let end = if self.grid().fill(row) == blank {
            to.min(self.grid().occ(row))
        } else {
            to
        };
        if from < end {
            self.clear_pair_at(row, from);
            self.clear_pair_at(row, end - 1);
            self.grid_mut().row_mut_keep(row).cells[from..end].fill(blank);
        }
        self.grid_mut()
            .erased(row, from, to, end.saturating_sub(from), blank);
        self.touch(row);
    }

    /// A whole row erased is a new row: its flags (wrap, line size, Xiu's mark) and its first arrival go with its
    /// cells.
    fn erase_row(&mut self, row: usize) {
        self.erase_rows(row, row + 1);
    }

    /// [`Core::erase_row`] for rows `from..to`, their damage marked once.
    fn erase_rows(&mut self, from: usize, to: usize) {
        if from >= to {
            return;
        }
        let (cols, damage) = (self.cols, self.damage);
        let blank = self.blank();
        if from > 0 {
            self.clear_wrap(from - 1);
        }
        for row in from..to {
            self.grid_mut().reset_row(row, cols, blank, damage);
        }
        self.touch_rows(from, to - 1);
    }

    /// EL 0, 1 and 2. EL 0 from the first column leaves the wrap of the row above: readline sends it when a line gets
    /// one character shorter than its first row and one, and what is typed next goes on there.
    pub(crate) fn erase_line(&mut self, mode: u16) {
        let (row, col) = (self.cur.row, self.cur.col);
        match mode {
            0 => self.erase_cells(row, col, self.cols),
            1 => self.erase_cells(row, 0, col + 1),
            2 => self.erase_row(row),
            _ => return,
        }
        self.cur.pending = false;
    }

    /// DECSEL's and DECSED's erase of cells `from..to`: every cell but the protected ones (a wide pair goes or stays
    /// whole, its two cells protected alike). A range with no protected cell is an ordinary erase.
    fn selective_erase_cells(&mut self, row: usize, from: usize, to: usize) {
        let cols = self.cols;
        let to = to.min(cols);
        if from >= to {
            return;
        }
        // the cells from the row's mark on are its fill, an erased blank: never protected
        let n = self.grid().occ(row).min(to);
        let guarded = (from..n).any(|c| self.grid().cell(row, c).flags & flags::PROTECTED != 0);
        if !guarded {
            self.erase_cells(row, from, to);
            return;
        }
        if n < to {
            self.erase_cells(row, n, to);
        }
        let blank = self.blank();
        let r = self.grid_mut().row_mut_keep(row);
        for c in from..n {
            let cell = r.cells[c];
            if cell.flags & flags::PROTECTED != 0 {
                continue;
            }
            if cell.is_spacer() && c > 0 {
                r.cells[c - 1] = blank;
            } else if cell.is_wide() && c + 1 < cols {
                r.cells[c + 1] = blank;
            }
            r.cells[c] = blank;
        }
        self.touch(row);
    }

    /// DECSEL 0, 1 and 2.
    pub(crate) fn selective_erase_line(&mut self, mode: u16) {
        let (row, col) = (self.cur.row, self.cur.col);
        match mode {
            0 => self.selective_erase_cells(row, col, self.cols),
            1 => self.selective_erase_cells(row, 0, col + 1),
            2 => self.selective_erase_cells(row, 0, self.cols),
            _ => return,
        }
        self.cur.pending = false;
    }

    /// DECSED 0, 1 and 2: rows are erased cell by cell, none moved into the scrollback.
    pub(crate) fn selective_erase_display(&mut self, mode: u16) {
        let (row, col) = (self.cur.row, self.cur.col);
        let (cols, rows) = (self.cols, self.rows);
        match mode {
            0 => {
                self.selective_erase_cells(row, col, cols);
                (row + 1..rows).for_each(|r| self.selective_erase_cells(r, 0, cols));
            }
            1 => {
                (0..row).for_each(|r| self.selective_erase_cells(r, 0, cols));
                self.selective_erase_cells(row, 0, col + 1);
            }
            2 => (0..rows).for_each(|r| self.selective_erase_cells(r, 0, cols)),
            _ => return,
        }
        self.cur.pending = false;
    }

    /// ED 0, 1, 2 and 3. ED 2 on the primary screen first moves its rows up to the last that holds output into the
    /// scrollback (so Ctrl+L never loses output); ED 3 empties the scrollback.
    ///
    /// A row costs the cells written in it since it was last erased whole, never the screen's width: every cell an
    /// erase or a keep goes over was paid for by the bytes that wrote it, so ED is never cut and spends nothing of the
    /// work budget. A row erased with the pen's background and not written since holds no output: ED 2 lets it go
    /// rather than keeping it.
    pub(crate) fn erase_display(&mut self, mode: u16) {
        let (row, col) = (self.cur.row, self.cur.col);
        match mode {
            0 => {
                self.erase_line(0);
                self.erase_rows(row + 1, self.rows);
            }
            1 => {
                self.erase_rows(0, row);
                self.erase_cells(row, 0, col + 1);
            }
            2 => {
                if !self.alt_on
                    && let Some(last) = (0..self.rows).rev().find(|&r| self.primary.holds_output(r))
                {
                    for r in 0..=last {
                        self.push_to_scrollback(r);
                    }
                }
                self.erase_rows(0, self.rows);
            }
            3 => {
                self.sb.clear();
                self.selection = None;
            }
            _ => return,
        }
        self.cur.pending = false;
    }

    /// Clears the pair at `col` only when `col` is its right half: the edit there splits it. A wide character whose
    /// left half is at `col` moves whole.
    fn clear_split_pair_at(&mut self, row: usize, col: usize) {
        if col < self.cols && self.grid().cell(row, col).is_spacer() {
            self.clear_pair_at(row, col);
        }
    }

    /// Inserts `n` blanks at `col`, shifting the rest right; what passes the edge is lost.
    pub(crate) fn insert_blanks(&mut self, row: usize, col: usize, n: usize) {
        let cols = if col <= self.right {
            self.right + 1
        } else {
            self.cols
        };
        if col >= cols {
            return;
        }
        let n = n.min(cols - col);
        self.clear_split_pair_at(row, col);
        self.clear_split_pair_at(row, cols);
        let blank = self.blank();
        let r = self.grid_mut().row_mut(row);
        r.cells[col..cols].rotate_right(n);
        for c in &mut r.cells[col..col + n] {
            *c = blank;
        }
        // a wide character cut at the edge
        if r.cells[cols - 1].is_wide() {
            r.cells[cols - 1] = blank;
        }
        self.touch(row);
    }

    /// DCH: deletes `n` cells at the cursor, blanks come in at the end.
    pub(crate) fn delete_chars(&mut self, n: usize) {
        if self.hmargins() && !self.in_hmargins() {
            return;
        }
        let (row, col, cols) = (self.cur.row, self.cur.col, self.right + 1);
        let n = n.min(cols - col);
        self.clear_split_pair_at(row, cols);
        // the character at the cursor is deleted; the first one kept moves whole unless the deletion splits it
        self.clear_pair_at(row, col);
        if col + n < cols {
            self.clear_split_pair_at(row, col + n);
        }
        let blank = self.blank();
        let r = self.grid_mut().row_mut(row);
        // away from the edge the gap before a wide character that wrapped is a blank like any other
        r.cells[cols - 1].flags &= !flags::LEADING;
        r.cells[col..cols].rotate_left(n);
        for c in &mut r.cells[cols - n..cols] {
            *c = blank;
        }
        if cols == r.cells.len() {
            // blanks came in at the last column: the row no longer goes on into the next
            r.set_flag(WRAPPED, false);
        }
        self.cur.pending = false;
        self.touch(row);
    }

    /// IL and DL: only with the cursor inside the region.
    pub(crate) fn insert_lines(&mut self, n: usize) {
        if self.cur.row < self.top || self.cur.row > self.bottom || !self.in_hmargins() {
            return;
        }
        let top = self.top;
        self.top = self.cur.row;
        self.scroll_down_by(n, true);
        self.top = top;
        self.carriage_return();
    }

    pub(crate) fn delete_lines(&mut self, n: usize) {
        if self.cur.row < self.top || self.cur.row > self.bottom || !self.in_hmargins() {
            return;
        }
        // rows deleted inside the region never go into the scrollback
        let (top, bottom) = (self.cur.row, self.bottom);
        if self.hmargins() {
            self.rect_scroll(top, bottom, n, true);
        } else {
            self.region_up(top, bottom, n, true, false);
        }
        self.carriage_return();
    }

    /// DECALN: the screen filled with E, the region reset, the cursor home. The fill costs a screen of cells, taken
    /// from the work budget REP shares: when it does not cover them the fill is left out and counted, as a
    /// clamped REP is, so a stream of `ESC # 8` costs what plain text does; the region and the cursor still reset.
    pub(crate) fn alignment(&mut self) {
        let cost = self.rows * self.cols;
        if cost > self.work_budget {
            self.counts.work_clamped += 1;
        } else {
            self.work_budget -= cost;
            let e = Cell {
                ch: 'E' as u32,
                ..Cell::BLANK
            };
            for r in 0..self.rows {
                self.grid_mut().set_line_size(r, LineSize::Single);
                self.grid_mut().row_mut_whole(r).cells.fill(e);
                self.touch(r);
            }
        }
        self.top = 0;
        self.bottom = self.rows - 1;
        self.reset_hmargins();
        self.goto(0, 0);
    }

    /// The left and right margins back to the whole width.
    pub(crate) fn reset_hmargins(&mut self) {
        self.left = 0;
        self.right = self.cols - 1;
    }

    // ---- saved cursors, the alternate screen, resets ----

    pub(crate) fn save_cursor(&mut self) {
        let i = self.alt_on as usize;
        self.saved[i] = Saved {
            cursor: self.cur,
            origin: self.modes.origin,
        };
    }

    pub(crate) fn restore_cursor(&mut self) {
        let i = self.alt_on as usize;
        let s = self.saved[i];
        self.cur = s.cursor;
        self.modes.origin = s.origin;
        self.cur.row = self.cur.row.min(self.rows - 1);
        let cols = self.line_cols(self.cur.row);
        self.cur.col = self.cur.col.min(cols - 1);
        self.cur.pending = s.cursor.pending && self.cur.col == cols - 1;
    }

    /// Switches screens. Entering clears the alternate screen when `clear`.
    pub(crate) fn set_alt(&mut self, on: bool, clear: bool) {
        if on == self.alt_on {
            if on && clear {
                self.clear_alt();
            }
            return;
        }
        if on {
            self.primary_cur = self.cur;
            self.alt_on = true;
            if clear {
                self.clear_alt();
            }
        } else {
            if clear {
                self.clear_alt();
            }
            // kitty resets the alternate screen's keyboard flags on leaving it
            self.kitty[1] = Default::default();
            self.alt_on = false;
        }
        self.selection = None;
        self.touch_rows(0, self.rows - 1);
    }

    fn clear_alt(&mut self) {
        self.shell_marks[1] = [None; 3];
        let (cols, damage) = (self.cols, self.damage);
        let blank = self.blank();
        for r in 0..self.rows {
            self.alt.reset_row(r, cols, blank, damage);
        }
    }

    /// DECSTR (CSI ! p), the soft reset, item by item as xterm does it: the cursor shown, insert mode off, origin mode
    /// off, autowrap on (xterm's default), cursor keys and keypad normal, the region the whole screen, all character
    /// sets ASCII with G0 in GL, the pen reset, the active saved cursor home with the default state, the pending wrap gone.
    /// Xiu also releases the keyboard session here (the saved layout stays), the same as RIS.
    pub(crate) fn soft_reset(&mut self) {
        self.keyboard.release();
        self.modes.cursor_visible = true;
        self.modes.insert = false;
        self.modes.origin = false;
        self.modes.autowrap = true;
        self.modes.app_cursor = false;
        self.modes.app_keypad = false;
        self.top = 0;
        self.bottom = self.rows - 1;
        self.reset_hmargins();
        self.cur.g = [Charset::Ascii; 2];
        self.cur.g2_g3 = [Charset::Ascii; 2];
        self.cur.gl = 0;
        self.single_shift = None;
        self.cur.pen = Default::default();
        self.cur.pending = false;
        // The hidden primary's save is also where 1049 will return.
        self.saved[self.alt_on as usize] = Saved::default();
    }

    /// RIS: everything back to its start, both screens emptied; the scrollback stays.
    pub(crate) fn full_reset(&mut self) {
        self.shell_marks = Default::default();
        self.prompt_mark = None;
        self.keyboard.release();
        if self.alt_on {
            self.set_alt(false, true);
        }
        let (cols, damage) = (self.cols, self.damage);
        self.primary.reset_all(cols, damage);
        self.alt.reset_all(cols, damage);
        self.cur = Cursor::default();
        self.single_shift = None;
        self.saved = [Saved::default(); 2];
        self.modes = Modes::default();
        self.attr_extent = 0;
        self.modes.grapheme = self.cfg.grapheme_always_on;
        self.kitty = Default::default();
        self.keyboard.modify_other_keys = 0;
        self.top = 0;
        self.bottom = self.rows - 1;
        self.reset_hmargins();
        reset_tabs(&mut self.tabs, self.cols);
        self.title.clear();
        self.icon_title.clear();
        self.title_stack.clear();
        if self.palette != self.theme_palette {
            *self.palette = *self.theme_palette;
        }
        self.fg = self.cfg.theme.fg;
        self.osc_bg = None;
        self.cursor_color = self.cfg.theme.cursor;
        self.special_colors.fill(None);
        self.extra_dynamic_colors.fill(None);
        self.progress = None;
        self.cursor_shape = None;
        self.cursor_blink_set = None;
        self.blink_last = None;
        self.decscusr = 0;
        self.last_char = None;
        self.last_cluster = None;
        self.end_grapheme();
        self.selection = None;
        self.palette_dirty = true;
        self.touch_rows(0, self.rows - 1);
    }

    // ---- the pen's extras ----

    /// Sets the pen's underline colour or link and its extras' index; a full table is collected once (at most one
    /// scan per [`crate::term::ScanGate::BYTES`] while it stays full of live entries), then the extra is dropped
    /// and counted.
    pub(crate) fn set_pen_extra(&mut self, ul: crate::cell::Color, link: u16) {
        self.cur.pen.ul = ul;
        self.cur.pen.link = link;
        let e = Extra { ul, link };
        self.cur.pen.extra = match self.extras.intern(e) {
            Some(i) => i,
            None => {
                self.counts.extras_full += 1;
                if self.extra_gate.open() {
                    self.collect_extras();
                    self.extras.intern(e).unwrap_or(0)
                } else {
                    0
                }
            }
        };
    }

    fn collect_extras(&mut self) {
        let mut used = vec![false; self.extras.index_bound()];
        let mut mark = |i: u16| {
            if let Some(u) = used.get_mut(i as usize) {
                *u = true;
            }
        };
        for g in [&self.primary, &self.alt] {
            for r in g.iter() {
                for c in &r.cells {
                    mark(c.extra);
                }
            }
        }
        mark(self.cur.pen.extra);
        for s in &self.saved {
            mark(s.cursor.pen.extra);
        }
        self.counts.extra_scans += 1;
        let freed = self.extras.collect(&used);
        self.extra_gate
            .scanned(freed >= crate::tables::EXTRAS_MAX / 8);
    }

    /// The id of a link, the table collected once when full; 0 (and counted) when still full.
    pub(crate) fn link_id(&mut self, link: Link) -> u16 {
        if let Some(id) = self.links.intern(link.clone()) {
            return id;
        }
        self.counts.links_full += 1;
        if !self.link_gate.open() {
            return 0;
        }
        self.counts.link_scans += 1;
        let mut used = vec![false; self.links.id_bound()];
        for g in [&self.primary, &self.alt] {
            for r in g.iter() {
                for c in &r.cells {
                    let l = self.extras.get(c.extra).link as usize;
                    if let Some(u) = used.get_mut(l) {
                        *u = true;
                    }
                }
            }
        }
        for p in [
            self.cur.pen,
            self.saved[0].cursor.pen,
            self.saved[1].cursor.pen,
        ] {
            if let Some(u) = used.get_mut(p.link as usize) {
                *u = true;
            }
        }
        let before = self.links.bytes();
        let freed = self.links.collect(&used);
        let paid = freed >= crate::tables::LINKS_MAX / 8
            || before - self.links.bytes() >= crate::tables::LINK_BYTES_MAX / 8;
        self.link_gate.scanned(paid);
        self.links.intern(link).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use crate::cell::flags;
    use crate::{Config, Term};

    /// Two paints through the damage marks. 4×3, autowrap on: `abcd` then the cursor on row 2,
    /// then U+754C (界) in the one column left on row 0. That cell becomes LEADING and the
    /// character wraps onto row 1. Row 0 is neither cursor row, so the next paint redraws it
    /// only when the lead write touched it.
    #[test]
    fn wrapped_wide_character_marks_the_row_it_cleared() {
        let mut term = Term::new(Config {
            cols: 4,
            rows: 3,
            ..Config::default()
        });
        term.advance(b"abcd\x1b[3;1H");
        assert_eq!((term.cursor().row, term.cursor().col), (2, 0));
        assert_eq!(
            term.screen_lines(),
            vec!["abcd".to_string(), String::new(), String::new()]
        );
        let screen_damage = term.screen_damage();
        let marks: Vec<u32> = (0..term.rows()).map(|r| term.row(r).damage).collect();
        let cursor_was = term.cursor().row;

        term.advance("\x1b[1;4H\u{754c}".as_bytes());

        assert_eq!(term.screen_damage(), screen_damage);
        assert_eq!(
            term.screen_lines(),
            vec!["abc".to_string(), "界".to_string(), String::new()]
        );
        assert!(term.row_cells(0)[3].flags & flags::LEADING != 0);
        assert!(term.row(0).wrapped());
        assert_eq!((term.cursor().row, term.cursor().col), (1, 2));
        assert_ne!(cursor_was, 0);
        assert_ne!(term.cursor().row, 0);
        assert_eq!(term.row(0).damage, term.generation());

        let cursor_now = term.cursor().row;
        let repaint: Vec<usize> = (0..term.rows())
            .filter(|&row| {
                term.row(row).damage != marks[row] || row == cursor_now || row == cursor_was
            })
            .collect();
        assert!(
            repaint.contains(&0),
            "the LEADING cell is on row 0, which the next paint skipped: {repaint:?}"
        );
    }
}

#[cfg(test)]
mod grapheme_tests {
    use crate::{Config, Term};

    fn term(cols: usize, rows: usize) -> Term {
        Term::new(Config {
            cols,
            rows,
            scrollback_rows: 1,
            grapheme_always_on: true,
            ..Default::default()
        })
    }

    #[test]
    fn late_presentation_restores_margin_and_scrollback() {
        for mode in ["\x1b[?7h", "\x1b[?7l"] {
            let mut t = term(4, 1);
            t.advance(format!("old\r\nabcX{mode}\x1b[4G⌚").as_bytes());
            t.advance("\u{fe0e}".as_bytes());
            assert_eq!(t.screen_lines(), ["abc⌚︎"]);
            assert_eq!(t.scrollback_lines(), ["old"]);
            assert_eq!(t.counts().scrollback_evicted, 0);
            assert!(!t.row_cells(0)[3].is_wide());
            assert_eq!(t.cursor().pending, mode.ends_with('h'));
        }
        let mut t = term(4, 1);
        t.advance("abcX\x1b[?7l\x1b[4G❤".as_bytes());
        t.advance("\u{fe0f}".as_bytes());
        assert_eq!(t.screen_lines(), ["abcX"]);
    }

    #[test]
    fn narrowing_keeps_overwritten_and_inserted_neighbours() {
        for (mode, expected) in [("", "A⌚︎CDEF"), ("\x1b[4h", "A⌚︎BCDE")] {
            let mut t = term(6, 2);
            t.advance(format!("ABCDEF\x1b[2G{mode}⌚").as_bytes());
            t.advance("\u{fe0e}".as_bytes());
            assert_eq!(t.screen_lines()[0], expected);
        }
    }

    #[test]
    fn rep_spends_the_columns_of_the_whole_cluster() {
        let mut t = term(12, 2);
        t.advance("👩‍💻".as_bytes());
        t.core.work_budget = 5;
        t.core.repeat(4);
        assert_eq!(t.screen_lines()[0], "👩‍💻👩‍💻👩‍💻");
        assert_eq!(t.core.work_budget, 1);
        assert_eq!(t.counts().rep_clamped, 1);
    }

    #[test]
    fn prepend_character_joins_the_first_ascii_in_a_span() {
        let mut t = term(12, 2);
        t.advance("\u{0605}".as_bytes());
        t.advance(b"abcdefgh");
        let mut first = String::new();
        t.cell_text(&t.row_cells(0)[0], &mut first);
        assert_eq!(first, "\u{0605}a");
        assert_eq!(t.cursor().col, 8);
    }
}
