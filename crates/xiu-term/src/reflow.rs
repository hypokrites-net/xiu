//! Resizing, with rules of its own for inbox ConPTY tabs, found by recording what conhost does.
//!
//! - **A change of width** rewraps the primary screen and the scrollback together by logical lines (rows joined
//!   through `wrapped`), and the cursor keeps its place in its logical line. A double row is a line of its own:
//!   narrower it is clipped (its tail kept), wider again it is whole.
//!   For an unmarked primary-screen editor in bracketed paste mode, keep the cursor's old row offset from the
//!   start of the final logical line until the editor redraws. Readline starts at that offset, clears the old cursor
//!   row, then goes up to clear and redraw the prompt. Reflow the text from its start and leave any now-unused rows
//!   below it available to this repaint. Keep the logical cursor for another resize before output arrives, or
//!   for output that doesn't begin with the editor's carriage return.
//! - **Shorter:** blank rows below the cursor go first, then the top rows move into the scrollback. On inbox ConPTY
//!   tabs that is what conhost does with its own viewport (it keeps the rows that fit, counted back from the
//!   cursor's), so its repaint then lands on a screen that already matches.
//! - **Taller:** on Linux tabs rows come back from the scrollback, as Windows Terminal and Alacritty do; on
//!   inbox ConPTY tabs never (conhost repaints the same rows at the top with blanks below).
//! - **The alternate screen** is cut or padded; the program redraws.

use crate::cell::{Cell, flags};
use crate::grid::{LINE_SIZE, Row, WRAPPED};
use crate::scrollback::{SbRow, Tables, compact, expand, kept_len};
use crate::select::{Point, SelKind, Selection};
use crate::term::{Core, MAX_COLS, MAX_ROWS, MIN_COLS, MIN_ROWS, TabKind};

/// A logical line taken apart for rewrapping.
struct Line {
    cells: Vec<Cell>,
    never: bool,
    /// The first row's DEC line size, kept for its row (a double row is a line of its own).
    keep: u8,
    time: u64,
    xiu: bool,
}

/// A place in a logical line: the line, and the cells before it.
#[derive(Clone, Copy, Debug)]
struct Mark {
    line: usize,
    offset: usize,
    pending: bool,
}

impl Core {
    pub(crate) fn resume_after_resize(&mut self, bytes: &[u8]) {
        if let Some(&first) = bytes.first()
            && let Some((logical, _)) = self.editor_resize.take()
            && first != b'\r'
        {
            self.cur = logical;
        }
    }

    pub(crate) fn resize(&mut self, cols: usize, rows: usize) {
        self.resize_using(cols, rows, crate::scrollback::Scrollback::take_open_line);
    }

    fn resize_using(
        &mut self,
        cols: usize,
        rows: usize,
        history: fn(&mut crate::scrollback::Scrollback) -> Vec<SbRow>,
    ) {
        let cols = cols.clamp(MIN_COLS, MAX_COLS);
        let rows = rows.clamp(MIN_ROWS, MAX_ROWS);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.end_grapheme();
        // the primary screen's cursor: while the alternate screen is shown, the one it had when the screens switched
        // (47 and 1047 save nothing, so not DECSC's)
        let anchor = if self.alt_on {
            self.primary_cur
        } else {
            self.editor_resize.map_or(self.cur, |(logical, _)| logical)
        };
        // 1049 saved that same cursor: it follows the rewrap too
        let saved_is_anchor = self.alt_on && self.saved[0].cursor == self.primary_cur;
        let (r, c, p) = if cols == self.cols {
            let physical = if self.alt_on { anchor } else { self.cur };
            let position = self.resize_height(rows, physical.row, physical.col, physical.pending);
            if let Some((logical, _)) = &mut self.editor_resize {
                logical.row = (logical.row + position.0)
                    .saturating_sub(physical.row)
                    .min(rows - 1);
            }
            position
        } else {
            // Only an open logical line can affect where the screen breaks.
            // A selection may start in any line and is mapped to its text, so
            // it takes the whole history along.
            let first = self.sb.first_abs();
            let prefix = if self.selection.is_some_and(|s| !s.alt) {
                self.sb.take_all()
            } else {
                history(&mut self.sb)
            };
            self.rewrap(cols, rows, anchor, prefix, first)
        };
        // a guard: the primary cursor on the screen whatever the rewrap answered
        let (r, c) = (r.min(rows - 1), c.min(cols - 1));
        let selection = self.selection.take().filter(|s| {
            let (a, b) = s.ordered();
            if s.alt {
                b.line < rows as u64
                    && (a.line..=b.line).all(|line| {
                        let range = s.columns(line).unwrap();
                        if cols >= self.cols {
                            return true;
                        }
                        let end = range.end.min(self.cols);
                        end <= cols
                            && (end != cols
                                || !self.alt.row(line as usize).cells[cols - 1].is_wide())
                    })
            } else {
                a.line >= self.sb.first_abs() && b.line < self.abs_row(rows)
            }
        });
        if self.alt_on {
            self.primary_cur.row = r;
            self.primary_cur.col = c;
            self.primary_cur.pending = p;
            if saved_is_anchor {
                self.saved[0].cursor = self.primary_cur;
            }
        } else {
            self.cur.row = r;
            self.cur.col = c;
            self.cur.pending = p;
        }
        self.resize_alt(cols, rows);
        let old_cols = self.cols;
        self.cols = cols;
        self.rows = rows;
        let mut tabs = crate::term::default_tabs(cols);
        tabs[..old_cols.min(cols)].copy_from_slice(&self.tabs[..old_cols.min(cols)]);
        self.tabs = tabs;
        self.top = 0;
        self.bottom = rows - 1;
        self.left = 0;
        self.right = cols - 1;
        if self.alt_on {
            self.cur.row = self.cur.row.min(rows - 1);
            self.cur.col = self.cur.col.min(cols - 1);
            self.cur.pending = false;
        }
        for s in &mut self.saved {
            s.cursor.row = s.cursor.row.min(rows - 1);
            s.cursor.col = s.cursor.col.min(cols - 1);
        }
        // on a double row the cursor keeps to its half
        let last = self.line_cols(self.cur.row) - 1;
        if self.cur.col > last {
            self.cur.col = last;
            self.cur.pending = false;
        }
        self.touch_rows(0, rows - 1);
        self.selection = selection;
    }

    fn resize_alt(&mut self, cols: usize, rows: usize) {
        let damage = self.damage;
        let mut all = self.alt.take_rows();
        while all.len() > rows {
            all.pop();
        }
        while all.len() < rows {
            all.push(Row::new(cols));
        }
        for r in &mut all {
            if r.cells.len() > cols {
                r.cells.truncate(cols);
                // a screen once a thousand columns wide does not keep that room
                r.cells.shrink_to_fit();
                if r.cells[cols - 1].is_wide() {
                    r.cells[cols - 1] = Cell::BLANK;
                }
            }
            if r.cells.len() < cols {
                r.cells.resize(cols, Cell::BLANK);
            }
            r.damage = damage;
        }
        self.alt.set_rows(all, cols);
    }

    fn restore_row(&mut self, sb: SbRow, cols: usize) -> Row {
        let mut cells = Vec::with_capacity(cols);
        {
            let mut t = Tables {
                widths: self.widths,
                clusters: &mut self.clusters,
                extras: &mut self.extras,
                links: &mut self.links,
            };
            expand(&sb, self.widths, &mut t, &mut cells);
        }
        if cells.len() < cols {
            cells.resize(cols, Cell::BLANK);
        }
        Row {
            cells,
            flags: sb.flags,
            damage: self.damage,
            time: sb.time,
            occ: 0,
            stale: false,
        }
    }

    /// Only the height changes: no rewrap.
    fn resize_height(
        &mut self,
        rows: usize,
        mut row: usize,
        col: usize,
        pending: bool,
    ) -> (usize, usize, bool) {
        let cols = self.cols;
        let mut all = self.primary.take_rows();
        if rows < all.len() {
            let mut excess = all.len() - rows;
            // blank rows below the cursor first
            while excess > 0 && all.len() - 1 > row && all.last().is_some_and(|r| r.is_blank()) {
                all.pop();
                excess -= 1;
            }
            // then the top rows into the scrollback, down to the cursor's row and never that row itself
            let up = excess.min(row);
            for r in all.drain(..up) {
                let sb = {
                    let t = Tables {
                        widths: self.widths,
                        clusters: &mut self.clusters,
                        extras: &mut self.extras,
                        links: &mut self.links,
                    };
                    compact(&r, &t)
                };
                let gone = self.sb.push(sb);
                self.counts.scrollback_evicted += gone as u64;
            }
            row -= up;
            // what is still over lies below the cursor: let it go (the shell redraws it)
            all.truncate(rows);
        } else {
            let mut more = rows - all.len();
            if self.cfg.kind == TabKind::Program {
                while more > 0 {
                    let Some(sb) = self.sb.pop_back() else { break };
                    let r = self.restore_row(sb, cols);
                    all.insert(0, r);
                    row += 1;
                    more -= 1;
                }
            }
            for _ in 0..more {
                all.push(Row::new(cols));
            }
        }
        self.primary.set_rows(all, cols);
        (row, col, pending)
    }

    /// The width changes: the scrollback and the primary screen rewrapped together by logical lines.
    fn rewrap(
        &mut self,
        cols: usize,
        rows: usize,
        anchor: crate::Cursor,
        sb_rows: Vec<SbRow>,
        first: u64,
    ) -> (usize, usize, bool) {
        let (crow, ccol, cpending) = (anchor.row, anchor.col, anchor.pending);
        let old_cols = self.cols;
        let widths = self.widths;
        let autowrap = self.modes.autowrap || self.alt_on;
        let mut lines: Vec<Line> = Vec::new();
        let mut open = false;
        let selection = self.selection.filter(|s| !s.alt);
        let old_segments = std::mem::take(&mut self.selection_segments);
        let bounds = selection.map(|s| s.ordered());
        // The untouched history prefix can itself change length. Track
        // shell boundaries relative to the rewrapped screen, like the cursor.
        let origin = first + self.sb.len() as u64;
        let mut shell = [None; 3];
        let old_shell = self.shell_marks[0];
        let mut marks = bounds.map_or_else(Vec::new, |(a, b)| {
            vec![None; (b.line - a.line + 1) as usize]
        });
        let mut track = |row: usize, line: usize, base: usize, cells: usize| {
            for (mark, point) in shell.iter_mut().zip(old_shell) {
                if let Some(p) = point.filter(|p| p.line == origin + row as u64) {
                    *mark = Some(Mark {
                        line,
                        offset: base + p.col.min(cells),
                        pending: p.col == old_cols,
                    });
                }
            }
            if let Some((a, b)) = bounds
                && (a.line..=b.line).contains(&(first + row as u64))
            {
                marks[(first + row as u64 - a.line) as usize] = Some((line, base, cells));
            }
        };
        let screen = self.primary.take_rows();
        // where the old screen began, and the cursor
        let mut screen_top = Mark {
            line: 0,
            offset: 0,
            pending: false,
        };
        let mut cursor = Mark {
            line: 0,
            offset: 0,
            pending: false,
        };
        let mut editor_offset = 0;
        let last_screen = screen
            .iter()
            .rposition(|r| !r.is_blank())
            .unwrap_or(0)
            .max(crow);
        {
            let mut t = Tables {
                widths: self.widths,
                clusters: &mut self.clusters,
                extras: &mut self.extras,
                links: &mut self.links,
            };
            for (i, sb) in sb_rows.iter().enumerate() {
                let sized = sb.flags & LINE_SIZE;
                let never = sized != 0;
                if !open || never {
                    lines.push(Line {
                        cells: Vec::new(),
                        never,
                        keep: sized,
                        time: sb.time,
                        xiu: false,
                    });
                }
                let li = lines.len() - 1;
                let line = &mut lines[li];
                line.xiu |= sb.flags & crate::grid::XIU_WROTE != 0;
                let base = line.cells.len();
                expand(sb, widths, &mut t, &mut line.cells);
                track(i, li, base, line.cells.len() - base);
                open = sb.wrapped() && !never;
            }
        }
        if self.cfg.kind == TabKind::ConptyInbox {
            // conhost's buffer is only the screen: its top row begins a line for conhost, whatever wrapped into it
            // from the scrollback. Joined, the line's head would come onto the screen and conhost's repaint would
            // write over it (as in tests/conhost/inbox.jsonl)
            open = false;
        }
        let mut cursor_line_start = 0;
        for (i, r) in screen.into_iter().enumerate() {
            if i > last_screen {
                break;
            }
            let sized = r.flags & LINE_SIZE;
            let never = sized != 0;
            if !open || never {
                cursor_line_start = i;
                lines.push(Line {
                    cells: Vec::new(),
                    never,
                    keep: sized,
                    time: r.time,
                    xiu: false,
                });
            }
            let li = lines.len() - 1;
            let line = &mut lines[li];
            let base = line.cells.len();
            if i == 0 {
                screen_top = Mark {
                    line: li,
                    offset: base,
                    pending: false,
                };
            }
            line.xiu |= r.flags & crate::grid::XIU_WROTE != 0;
            let keep = if never { r.cells.len() } else { kept_len(&r) };
            if i == crow {
                editor_offset = i - cursor_line_start;
                let at = if cpending && ccol + 1 >= old_cols {
                    old_cols
                } else {
                    ccol
                };
                cursor = Mark {
                    line: li,
                    offset: base + at,
                    pending: cpending,
                };
                // the cursor's line holds at least the cells before it
                let keep = keep.max(at.min(r.cells.len()));
                line.cells.extend_from_slice(&r.cells[..keep]);
                if line.cells.len() < base + at {
                    line.cells.resize(base + at, Cell::BLANK);
                }
            } else {
                line.cells.extend_from_slice(&r.cells[..keep]);
            }
            track(sb_rows.len() + i, li, base, line.cells.len() - base);
            open = r.wrapped() && !never;
        }
        if lines.is_empty() {
            lines.push(Line {
                cells: Vec::new(),
                never: false,
                keep: 0,
                time: 0,
                xiu: false,
            });
        }
        // rewrap
        let damage = self.damage;
        let mut out: Vec<Row> = Vec::new();
        let mut first_row = Vec::with_capacity(lines.len());
        for line in &lines {
            first_row.push(out.len());
            let xiu = if line.xiu { crate::grid::XIU_WROTE } else { 0 };
            if line.never {
                let mut cells = line.cells.clone();
                if cells.len() < cols {
                    cells.resize(cols, Cell::BLANK);
                }
                out.push(Row {
                    cells,
                    flags: line.keep | xiu,
                    damage,
                    time: line.time,
                    occ: 0,
                    stale: false,
                });
                continue;
            }
            let mut i = 0;
            let n = line.cells.len();
            loop {
                let mut row = Vec::with_capacity(cols);
                while i < n && row.len() < cols {
                    let c = line.cells[i];
                    if c.flags & flags::LEADING != 0 {
                        i += 1;
                        continue;
                    }
                    if c.is_wide() && row.len() + 1 == cols {
                        // a wide character that does not fit: a leading blank, and it wraps
                        if cols >= 2 {
                            row.push(Cell {
                                flags: flags::LEADING,
                                ..Cell::BLANK
                            });
                        }
                        break;
                    }
                    row.push(c);
                    if c.is_wide() {
                        i += 1;
                        if i < n && line.cells[i].is_spacer() {
                            row.push(line.cells[i]);
                        } else {
                            row.push(Cell {
                                flags: flags::SPACER,
                                ..c
                            });
                        }
                    }
                    i += 1;
                }
                let more = i < n;
                row.resize(cols, Cell::BLANK);
                let fl = if more { WRAPPED } else { 0 } | xiu;
                out.push(Row {
                    cells: row,
                    flags: fl,
                    damage,
                    time: line.time,
                    occ: 0,
                    stale: false,
                });
                if !more {
                    break;
                }
            }
        }
        // the marks after rewrapping
        let place = |m: Mark, lines: &[Line], out: &[Row]| -> (usize, usize, bool) {
            let r0 = first_row[m.line];
            let line = &lines[m.line];
            if line.never {
                return (r0, m.offset.min(cols - 1), false);
            }
            // walk the line's rows as they were cut (leading blanks and wide characters make rows shorter)
            let mut left = m.offset;
            let mut r = r0;
            loop {
                let len = if out[r].wrapped() {
                    out[r]
                        .cells
                        .iter()
                        .take_while(|c| c.flags & flags::LEADING == 0)
                        .count()
                } else {
                    usize::MAX
                };
                if left < len || !out[r].wrapped() {
                    break;
                }
                if left == len && m.pending {
                    return (r, cols - 1, true);
                }
                left -= len;
                r += 1;
            }
            if left >= cols {
                // just after a full row's last cell: xterm's pending wrap (with autowrap; without it the cursor
                // stands on the last cell)
                return (r, cols - 1, autowrap);
            }
            (r, left, false)
        };
        let (logical_row, cur_col, cur_pending) = place(cursor, &lines, &out);
        let boundary = place(screen_top, &lines, &out).0;
        let previous_editor = self.editor_resize.take();
        let editor = self.cfg.kind == TabKind::Program
            && !self.alt_on
            && self.modes.bracketed_paste
            && self.prompt_mark.is_none()
            && !lines[cursor.line].never
            && cursor.line + 1 == lines.len();
        let editor_offset = previous_editor.map_or(editor_offset, |(_, offset)| offset);
        let cur_row = if editor {
            first_row[cursor.line].max(boundary) + editor_offset.min(rows - 1)
        } else {
            logical_row
        };
        let end = out.len().max(cur_row + 1);
        let mut start = end.saturating_sub(rows);
        if self.cfg.kind == TabKind::ConptyInbox {
            // never pull rows back from the scrollback
            start = start.max(boundary);
        }
        // the cursor stays on the screen: rows past it then fall off the bottom
        start = start.min(cur_row.min(logical_row));
        // These rows are part of the old editor footprint, even when the new text ends earlier.
        out.resize_with(end, || Row::new(cols));
        if let Some(mut s) = selection {
            self.selection = (|| {
                let (a, b) = bounds?;
                let map = |old: Point, kind: SelKind, start_of_range: bool| {
                    let (line, base, cells) = marks[(old.line - a.line) as usize]?;
                    // A position in discarded padding must not select the last glyph.
                    let padding = start_of_range && kind != SelKind::Lines && old.col >= cells;
                    if padding && base + cells < lines[line].cells.len() {
                        return None;
                    }
                    let m = Mark {
                        line,
                        offset: base
                            + if padding {
                                cells
                            } else {
                                old.col.min(cells.saturating_sub(1))
                            },
                        pending: false,
                    };
                    let (row, mut col, _) = place(m, &lines, &out);
                    if row >= start + rows || (padding && out[row].cells[col] != Cell::BLANK) {
                        return None;
                    }
                    if kind == SelKind::Lines {
                        col = if old.col == 0 { 0 } else { usize::MAX };
                    }
                    Some(Point {
                        line: first + row as u64,
                        col,
                    })
                };
                if s.kind == SelKind::Block {
                    let ranges = if old_segments.is_empty() {
                        (a.line..=b.line)
                            .map(|line| {
                                let cols = s.columns(line).unwrap();
                                Selection {
                                    kind: SelKind::Chars,
                                    anchor: Point {
                                        line,
                                        col: cols.start,
                                    },
                                    head: Point {
                                        line,
                                        col: cols.end - 1,
                                    },
                                    ..s
                                }
                            })
                            .collect()
                    } else {
                        old_segments
                    };
                    let segments: Vec<_> = ranges
                        .into_iter()
                        .map(|mut segment| {
                            segment.anchor = map(segment.anchor, SelKind::Chars, true)?;
                            segment.head =
                                map(segment.head, SelKind::Chars, false)?.max(segment.anchor);
                            Some(segment)
                        })
                        .collect::<Option<_>>()?;
                    let ends = (segments.first()?.anchor, segments.last()?.head);
                    (s.anchor, s.head) = if s.anchor <= s.head {
                        ends
                    } else {
                        (ends.1, ends.0)
                    };
                    self.selection_segments = segments;
                } else {
                    let from = map(a, s.kind, true)?;
                    let to = map(b, s.kind, false)?.max(from);
                    (s.anchor, s.head) = if s.anchor <= s.head {
                        (from, to)
                    } else {
                        (to, from)
                    };
                }
                Some(s)
            })();
        }
        let placed = shell.map(|m| m.map(|m| place(m, &lines, &out)));
        let mut screen_rows: Vec<Row> = out.split_off(start);
        self.sb.reflow(cols, widths);
        // Widening can leave room above the screen. Pull from the new layout
        // before enforcing history caps, just as splitting the full output would.
        let mut pulled = Vec::new();
        if self.cfg.kind == TabKind::Program {
            while screen_rows.len() + pulled.len() < rows {
                let Some(sb) = self.sb.pop_back() else { break };
                // Compact wrapped rows omit the leading blank before a wide cell.
                let leading = sb.wrapped() && sb.cells() + 1 == cols;
                let mut row = self.restore_row(sb, cols);
                if leading {
                    row.cells[cols - 1].flags |= flags::LEADING;
                }
                pulled.push(row);
            }
        }
        let up = pulled.len();
        if up != 0 {
            pulled.reverse();
            pulled.append(&mut screen_rows);
            screen_rows = pulled;
        }
        self.counts.scrollback_evicted += self.sb.trim() as u64;
        for r in out {
            let sb = {
                let t = Tables {
                    widths: self.widths,
                    clusters: &mut self.clusters,
                    extras: &mut self.extras,
                    links: &mut self.links,
                };
                compact(&r, &t)
            };
            let gone = self.sb.push(sb);
            self.counts.scrollback_evicted += gone as u64;
        }
        while screen_rows.len() > rows {
            // rows below the cursor that no longer fit
            screen_rows.pop();
        }
        while screen_rows.len() < rows {
            screen_rows.push(Row::new(cols));
        }
        self.primary.set_rows(screen_rows, cols);
        let top = self.abs_row(up);
        self.shell_marks[0] = placed.map(|pos| {
            let (row, col, pending) = pos?;
            Some(Point {
                line: top.checked_add(row as u64)?.checked_sub(start as u64)?,
                col: col + usize::from(pending),
            })
        });
        if editor && cur_row != logical_row {
            self.editor_resize = Some((
                crate::Cursor {
                    row: (logical_row - start + up).min(rows - 1),
                    col: cur_col,
                    pending: cur_pending,
                    ..anchor
                },
                editor_offset,
            ));
        }
        (
            cur_row - start + up,
            cur_col,
            cur_pending && cur_row == logical_row,
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        Config, Term,
        scrollback::{EXPANDED, INDEXED, WRAPPED_LINES},
    };

    fn history(lines: usize, each: bool) -> Term {
        let mut t = Term::new(Config {
            cols: 40,
            rows: 24,
            scrollback_rows: 5 * lines,
            scrollback_bytes: 128 << 20,
            ..Default::default()
        });
        let line = format!("{}\r\n", "abc界def".repeat(9));
        let input = line.repeat(lines + 12);
        if each {
            for b in input.as_bytes() {
                t.advance(std::slice::from_ref(b));
            }
        } else {
            t.advance(input.as_bytes());
        }
        assert_eq!(t.scrollback().len(), 2 * lines + 1);
        t
    }

    #[test]
    fn resize_touches_only_visible_lines() {
        for each in [false, true] {
            let lines = 10_000;
            let mut t = history(lines, each);
            let counts = || {
                (
                    EXPANDED.replace(0),
                    INDEXED.replace(0),
                    WRAPPED_LINES.replace(0),
                )
            };
            counts();
            t.resize(19, 24);
            assert_eq!(t.scrollback().len(), 4 * lines + 25);
            assert_eq!(counts(), (1, 32, 0));
            t.resize(96, 24);
            // Only the open row and the rows needed at the top expand to
            // cells. Compact work covers the tail and one 64-line page.
            assert_eq!(counts(), (18, 24, 22));
            assert_eq!(t.scrollback().get(0).unwrap().cells(), 72);
            assert_eq!(counts(), (0, 0, 64));
            assert_eq!(t.scrollback().get(1).unwrap().cells(), 72);
            assert_eq!(counts(), (0, 0, 0));
        }
    }

    #[test]
    #[ignore = "release timing, run with --ignored --nocapture"]
    fn measure_history_resize() {
        for n in [10_000, 100_000] {
            for cols in [19, 96] {
                let mut t = history(n, false);
                EXPANDED.set(0);
                let start = std::time::Instant::now();
                t.resize(cols, 24);
                let elapsed = start.elapsed();
                println!(
                    "{n} lines 40 -> {cols}: {elapsed:?}, expanded {}",
                    EXPANDED.get()
                );
                std::hint::black_box(&t);
            }
        }
    }

    fn compare(actual: &mut Term, full: &mut Term, rng: &mut crate::testing::Rng, case: usize) {
        use crate::select::{Point, SelKind};
        assert_eq!(actual.cursor(), full.cursor(), "case {case}");
        assert_eq!(actual.screen_lines(), full.screen_lines(), "case {case}");
        for row in 0..actual.rows() {
            assert_eq!(actual.row(row).flags, full.row(row).flags, "case {case}");
            assert_eq!(actual.row(row).time, full.row(row).time, "case {case}");
        }
        let a = actual.scrollback();
        let f = full.scrollback();
        assert_eq!(a.first_abs(), f.first_abs(), "case {case}");
        assert_eq!(a.len(), f.len(), "case {case}");

        for i in (0..f.len()).rev() {
            let row = f.get(i).unwrap();
            assert_eq!(a.get(i), Some(row), "case {case} row {i}");
        }
        assert!(a.iter().eq(f.iter()));
        assert_eq!(a.bytes(), f.bytes(), "case {case}");
        assert!(a.len() <= a.max_rows && a.bytes() <= a.max_bytes);
        let mut point = || Point {
            line: full.first_line() + rng.below(full.last_line() + 1 - full.first_line()),
            col: rng.below(full.cols() as u64) as usize,
        };
        let (anchor, head) = (point(), point());
        let kind = *rng.pick(&[
            SelKind::Chars,
            SelKind::Block,
            SelKind::Words,
            SelKind::Lines,
        ]);
        for t in [&mut *actual, &mut *full] {
            t.select_start(anchor, kind);
            t.select_extend(head);
        }
        assert_eq!(actual.selection(), full.selection(), "case {case}");
        assert_eq!(
            actual.selection_text(),
            full.selection_text(),
            "case {case}"
        );
        // A selection makes the next resize a full one. Leave it in some cases.
        if !case.is_multiple_of(4) {
            actual.clear_selection();
            full.clear_selection();
        }
    }

    #[test]
    fn unread_pages_stay_within_the_budget_after_widening() {
        use crate::scrollback::Budget;
        let cap = 64 << 10;
        for each in [false, true] {
            let budget = Budget::new(cap);
            let mut t = Term::new(Config {
                cols: 5,
                rows: 4,
                scrollback_bytes: cap,
                budget: Some(budget.clone()),
                ..Default::default()
            });
            for (next, n) in [(80, 120), (17, 240), (4, 50), (40, 250)] {
                let text = "abcd\u{754c}efghijklmnop\r\n".repeat(n);
                if each {
                    for b in text.as_bytes() {
                        t.advance(std::slice::from_ref(b));
                    }
                } else {
                    t.advance(text.as_bytes());
                }
                t.resize(next, 4);
                assert!(budget.total() <= cap);
                assert!(t.scrollback().bytes() <= budget.total());
                assert_eq!(t.counts().scrollback_evicted, t.scrollback().first_abs());
            }
            let s = t.scrollback();
            assert_eq!(s.len(), s.iter().count());
            assert_eq!(s.bytes(), s.iter().map(|r| r.bytes()).sum::<usize>());
        }
    }

    #[test]
    fn deferred_history_matches_full_reflow() {
        use crate::{TabKind, scrollback::Scrollback, testing::Rng};
        for each in [false, true] {
            let mut rng = Rng(1650);
            for case in 0..64 {
                let cfg = Config {
                    cols: 2 + rng.below(35) as usize,
                    rows: 1 + rng.below(10) as usize,
                    kind: *rng.pick(&[TabKind::Program, TabKind::ConptyInbox]),
                    scrollback_rows: *rng.pick(&[15, 173, 1024]),
                    scrollback_bytes: *rng.pick(&[4096, 1 << 20]),
                    ..Default::default()
                };
                let mut actual = Term::new(Config {
                    budget: Some(crate::scrollback::Budget::new(1 << 22)),
                    ..cfg.clone()
                });
                let mut full = Term::new(cfg);
                for round in 0..5 {
                    let mut data = String::new();
                    for _ in 0..if round == 0 { 1200 } else { rng.below(80) } {
                        data.push_str(rng.pick::<&str>(&[
                            "x",
                            "\x1b[?2027h\u{1f469}\u{200d}\u{1f4bb}",
                            "\x1b]8;;https://example.org\x07ab\x1b]8;;\x07",
                            "abc",
                            " ",
                            "\u{754c}",
                            "\u{1f600}",
                            "e\u{301}",
                            "\r\n",
                            "\r\n",
                            "\x1b[31m",
                            "\x1b[m",
                        ]));
                    }
                    for t in [&mut actual, &mut full] {
                        if each {
                            for b in data.as_bytes() {
                                t.advance_at(round, std::slice::from_ref(b));
                            }
                        } else {
                            t.advance_at(round, data.as_bytes());
                        }
                    }
                    let cols = 2 + rng.below(45) as usize;
                    let rows = 1 + rng.below(18) as usize;
                    actual.resize(cols, rows);
                    full.core.resize_using(cols, rows, Scrollback::take_all);
                    actual.core.sb.check_charge();
                    full.core.sb.check_charge();
                    if round % 2 == 0 {
                        compare(&mut actual, &mut full, &mut rng, case);
                    }
                }
            }
        }
    }
}
