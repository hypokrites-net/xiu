//! A read of the presented viewport. No input buffer, clipboard, replies or raw OSC payloads.
mod selection;
use crate::{
    Term,
    cell::flags,
    select::{Point, SelKind, push_cell},
    term::Core,
};
use std::ops::Range;

/// Offsets and half-open ranges count Unicode scalars, including hard newlines.
/// Deliberately has no Debug implementation.
#[derive(Default)]
pub struct Text {
    pub text: String,
    pub caret: Option<usize>,
    pub selection: Vec<Range<usize>>,
    pub prompt: Option<Range<usize>>,
    pub command: Option<Range<usize>>,
    /// Absolute origin when following live primary output. Even identical
    /// viewport contents can hide a flood of scrolled lines.
    pub live_top: Option<u64>,
    /// Absolute first row and alternate-screen flag. Absent on nonterminal views.
    pub origin: Option<(u64, bool)>,
    /// A mouse selection could copy something that is withheld from the reader.
    pub concealed: bool,
    rows: Vec<Row>,
}

struct Row {
    // Boundary before each terminal column and one past the last. Spacers
    // repeat their lead's offset. Trimmed padding repeats the end offset.
    offsets: Vec<usize>,
    scale: usize,
}

impl Row {
    fn end(&self) -> usize {
        *self.offsets.last().unwrap()
    }
    fn boundary(&self, col: usize) -> usize {
        self.offsets.get(col).copied().unwrap_or_else(|| self.end())
    }
}

impl Text {
    /// The same model for rows that Xiu itself draws, without an emulator: the graphemes of each
    /// row with their widths, on a grid of `cols` columns, and the caret's row and column.
    pub fn drawn<'a, R>(
        rows: impl IntoIterator<Item = R>,
        cols: usize,
        caret: Option<(usize, usize)>,
    ) -> Self
    where
        R: IntoIterator<Item = (&'a str, usize)>,
    {
        let mut view = Text::default();
        let mut offset = 0;
        for (i, cells) in rows.into_iter().enumerate() {
            if i > 0 {
                view.text.push('\n');
                offset += 1;
            }
            let mut offsets = Vec::with_capacity(cols + 1);
            for (label, width) in cells {
                if offsets.len() + width > cols {
                    break;
                }
                offsets.extend(std::iter::repeat_n(offset, width));
                view.text.push_str(label);
                offset += label.chars().count();
            }
            offsets.resize(cols + 1, offset);
            view.rows.push(Row { offsets, scale: 1 });
        }
        view.caret = caret.and_then(|(row, col)| Some(view.rows.get(row)?.boundary(col)));
        view
    }

    /// Where each row shown starts, in order.
    pub fn row_starts(&self) -> impl Iterator<Item = usize> {
        self.rows.iter().map(|r| r.offsets[0])
    }

    /// Viewport coordinates in drawn cells, including DEC double columns.
    pub fn offset(&self, row: usize, col: usize) -> Option<usize> {
        let row = self.rows.get(row)?;
        let col = col / row.scale;
        (col < row.offsets.len() - 1).then(|| row.offsets[col])
    }

    /// Row, first drawn column and width. A scalar inside a cluster
    /// addresses the entire glyph. At EOL prefer the first padding cell.
    pub fn cell(&self, offset: usize) -> Option<(usize, usize, usize)> {
        if offset > self.rows.last()?.end() {
            return None;
        }
        // At a wrap the next row owns the boundary. A hard newline
        // instead occupies the preceding row's end offset.
        let index = self.rows.partition_point(|r| r.offsets[0] <= offset) - 1;
        let row = &self.rows[index];
        let right = row.offsets.partition_point(|&n| n <= offset);
        let right = if row.offsets[row.offsets.len() - 2] < offset && offset == row.end() {
            // A full line has no padding. Use the complete last glyph.
            right - 1
        } else {
            right
        };
        let start = row.offsets.partition_point(|&n| n < row.offsets[right - 1]);
        let width = if row.offsets[start] == row.end() {
            1
        } else {
            right - start
        };
        Some((index, start * row.scale, width * row.scale))
    }
}

impl Core {
    pub(crate) fn shell_mark(&mut self, mark: u8) {
        self.prompt_mark = Some(char::from(mark));
        let line = if self.alt_on {
            self.cur.row as u64
        } else {
            self.abs_row(self.cur.row)
        };
        let at = Some(Point {
            line,
            col: self.cur.col + usize::from(self.cur.pending),
        });
        let marks = &mut self.shell_marks[usize::from(self.alt_on)];
        match mark {
            b'A' => *marks = [at, None, None],
            b'B' => *marks = [marks[0], at, None],
            b'C' => marks[2] = at,
            _ => *marks = [None; 3],
        }
    }
}

impl Term {
    /// Read only the rows shown, clipping history and never-rewrap tails
    /// to the panel. Concealed cells contribute geometry but no characters.
    pub fn accessible(&self, top: u64) -> Text {
        let live = self.line_of(0, 0);
        let top = top.clamp(self.first_line(), live);
        let mut view = Text {
            origin: Some((top, self.alt_screen())),
            live_top: (top == live && !self.alt_screen()).then_some(top),
            ..Text::default()
        };
        let mut offset = 0;
        let cursor = self.cursor();
        let caret_line = self.line_of(cursor.row, 0);
        let block = self.selection().is_some_and(|s| s.kind == SelKind::Block);
        for i in 0..self.rows() {
            let line = top + i as u64;
            let scale = if self.line_size_at(line).is_double() {
                2
            } else {
                1
            };
            let cols = self.cols() / scale;
            let mut offsets = Vec::with_capacity(cols + 1);
            let row_start = view.text.len();
            let mut add = |width: usize, style: u16, write: &dyn Fn(&mut String)| {
                if offsets.len() + width > cols {
                    offsets.resize(cols, offset);
                    return;
                }
                offsets.extend(std::iter::repeat_n(offset, width));
                if style & flags::LEADING != 0 {
                    return;
                }
                let start = view.text.len();
                if style & flags::INVISIBLE != 0 {
                    view.concealed = true;
                    view.text.extend(std::iter::repeat_n(' ', width));
                } else {
                    write(&mut view.text);
                }
                offset += view.text[start..].chars().count();
            };
            let wraps = if line < live {
                let row = self
                    .scrollback()
                    .get((line - self.first_line()) as usize)
                    .unwrap();
                let mut reader = row.reader(self.widths());
                for run in row.runs.iter() {
                    for (s, width) in reader.run(run) {
                        add(width, run.flags, &|out| out.push_str(s));
                    }
                }
                row.wrapped()
            } else {
                let r = (line - live) as usize;
                for cell in &self.row_cells(r)[..cols] {
                    if !cell.is_spacer() {
                        add(1 + usize::from(cell.is_wide()), cell.flags, &|out| {
                            push_cell(&self.core.clusters, cell, out)
                        });
                    }
                }
                self.row(r).wrapped()
            };
            if !wraps {
                let end = row_start + view.text[row_start..].trim_end_matches(' ').len();
                offset -= view.text.len() - end;
                view.text.truncate(end);
                for n in offsets.iter_mut().rev().take_while(|n| **n > offset) {
                    *n = offset;
                }
            }
            offsets.resize(cols + 1, offset);
            let row = Row { offsets, scale };
            if line == caret_line && self.modes().cursor_visible {
                view.caret = Some(row.boundary(cursor.col + usize::from(cursor.pending)));
            }
            for cols in self.selected_ranges(line) {
                let start = row.boundary(cols.start);
                let mut end = row.boundary(cols.end);
                if !block && !wraps && cols.end == usize::MAX && i + 1 < self.rows() {
                    end += 1;
                }
                if start < end {
                    if !block
                        && let Some(last) = view.selection.last_mut().filter(|r| r.end == start)
                    {
                        last.end = end;
                    } else {
                        view.selection.push(start..end);
                    }
                }
            }
            view.rows.push(row);
            if !wraps && i + 1 < self.rows() {
                view.text.push('\n');
                offset += 1;
            }
        }
        let boundary = |p: Point| {
            if p.line < top {
                0
            } else {
                view.rows
                    .get((p.line - top) as usize)
                    .map_or(offset, |r| r.boundary(p.col))
            }
        };
        let [a, b, c] =
            self.core.shell_marks[usize::from(self.alt_screen())].map(|p| p.map(boundary));
        let cursor = boundary(Point {
            line: caret_line,
            col: cursor.col + usize::from(cursor.pending),
        });
        let range = |start: Option<usize>, end: usize| start.filter(|&n| n < end).map(|n| n..end);
        view.prompt = range(a, b.or(c).unwrap_or(cursor));
        view.command = range(b, c.unwrap_or(cursor));
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, select::SelKind};

    fn script(cols: usize, rows: usize, data: &str) -> Term {
        let mut t = Term::new(Config {
            cols,
            rows,
            ..Default::default()
        });
        t.advance(data.as_bytes());
        t
    }

    #[test]
    fn copy_wraps_clusters_padding_and_caret() {
        let mut t = script(5, 4, "abcd界e\u{301}  z\r\nq  ");
        t.select_start(Point { line: 0, col: 0 }, SelKind::Chars);
        t.select_extend(Point { line: 3, col: 4 });
        let v = t.accessible(0);
        assert_eq!(v.text, "abcd界e\u{301}  z\nq");
        assert_eq!(Some(&v.text), t.selection_text().as_ref());
        assert_eq!(v.selection, vec![0..12]);
        assert_eq!(v.caret, Some(12));
        assert_eq!(v.row_starts().collect::<Vec<_>>(), [0, 4, 9, 11]);
        assert_eq!(v.offset(1, 1), Some(4));
        assert_eq!(v.cell(4), Some((1, 0, 2)));
        assert_eq!(v.cell(6), Some((1, 2, 1)));
        assert_eq!(v.offset(1, 3), Some(7));
        assert_eq!(v.offset(3, 4), Some(12));
        assert_eq!(v.offset(0, 5), None);
        assert_eq!(v.cell(13), None);
        let full = script(3, 1, "a界").accessible(0);
        assert_eq!(full.caret, Some(2));
        assert_eq!(full.cell(2), Some((0, 1, 2)));
        assert_eq!(full.offset(0, usize::MAX), None);
    }

    #[test]
    fn rows_drawn_without_an_emulator_answer_the_same_questions() {
        let rows = [
            vec![("λ", 1), (" ", 1), ("界", 2), ("e\u{301}", 1), ("x", 1)],
            vec![],
            vec![("z", 1)],
        ];
        let v = Text::drawn(rows, 5, Some((0, 4)));
        assert_eq!(v.text, "λ 界e\u{301}\n\nz");
        assert_eq!(v.caret, Some(3));
        assert_eq!(v.offset(0, 3), Some(2));
        assert_eq!(v.cell(2), Some((0, 2, 2)));
        assert_eq!(v.cell(4), Some((0, 4, 1)));
        assert_eq!(v.offset(1, 2), Some(6));
        assert_eq!(v.cell(7), Some((2, 0, 1)));
        assert_eq!(v.offset(3, 0), None);
        assert_eq!(Text::drawn([[]; 1], 5, Some((4, 0))).caret, None);
        assert_eq!(Text::drawn([[]; 0], 5, None).cell(0), None);
    }

    #[test]
    fn block_and_double_rows() {
        let mut t = script(10, 2, "a界b\r\n\x1b#6xyz");
        t.select_start(Point { line: 0, col: 2 }, SelKind::Block);
        t.select_extend(Point { line: 1, col: 2 });
        let v = t.accessible(0);
        assert_eq!(v.selection, vec![1..2, 6..7]);
        assert_eq!(v.offset(1, 5), Some(6));
        assert_eq!(v.cell(6), Some((1, 4, 2)));
        t.advance(b"\x1b[?25l");
        assert_eq!(t.accessible(0).caret, None);
    }

    #[test]
    fn concealment_in_history_and_live_cells() {
        let mut t = script(
            16,
            2,
            "a\x1b[8m界e\u{301}\x1b[28mb\r\nc\x1b[8m\u{301}hidden\x1b[0m",
        );
        let visible = t.accessible(0);
        assert_eq!(visible.text, "a   b\nc");
        t.advance(b"\r\nlast");
        let history = t.accessible(0);
        assert_eq!(history.text, visible.text);
        assert_eq!(history.caret, None);
        assert_eq!(t.accessible(1).text, "c\nlast");
    }

    #[test]
    fn shell_marks_clip_to_visible_history_and_reset() {
        let mut t = script(
            8,
            2,
            "old\r\n\x1b]133;A\x07$ \x1b]133;B\x07go\x1b]133;C\x07\r\nout",
        );
        let live = t.accessible(t.line_of(0, 0));
        assert_eq!(live.prompt, Some(0..2));
        assert_eq!(live.command, Some(2..4));
        let scrolled = t.accessible(0);
        assert_eq!(scrolled.text, "old\n$ go");
        assert_eq!(scrolled.command, Some(6..8));
        t.advance(b"\x1bcnew");
        let reset = t.accessible(t.line_of(0, 0));
        assert_eq!((reset.prompt, reset.command), (None, None));
    }

    #[test]
    fn shell_boundaries_follow_rewrap_and_screen_switch() {
        let mut t = script(12, 3, "\x1b]133;A\x07$ \x1b]133;B\x07echo 界");
        let v = t.accessible(0);
        assert_eq!(v.prompt, Some(0..2));
        assert_eq!(v.command, Some(2..8));
        t.advance(b"\x1b]133;C\x07\r\nok");
        t.resize(5, 4);
        let v = t.accessible(0);
        assert_eq!(v.prompt, Some(0..2));
        assert_eq!(v.command, Some(2..8));
        assert!(v.text.starts_with("$ echo 界\nok"));
        t.advance(b"\x1b[?1049h\x1b[Halt");
        let v = t.accessible(0);
        assert_eq!((v.prompt, v.command), (None, None));
        assert_eq!(v.text, "alt\n\n\n");
        t.advance(b"\x1b[?1049l");
        assert_eq!(t.accessible(0).command, Some(2..8));
        t.advance(b"\x1b]133;D;0\x07");
        assert_eq!(t.accessible(0).command, None);
    }
}
