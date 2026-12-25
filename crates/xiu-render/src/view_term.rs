//! The line shell owns the columns of its View. Encode that layout as VT output for the
//! same screen and cell painter that a program tab uses.

use std::fmt::Write;
use xiu_core::shell::View;
use xiu_core::text::cells;
use xiu_term::{CursorShape, MAX_COLS, MAX_ROWS, MIN_COLS, MIN_ROWS, Term, width::Widths};

use crate::paint::line_colour;

pub(crate) struct ViewTerm {
    term: Term,
    last: Option<View>,
    // Reuse the VT buffer on changes. Idle frames do not even encode it.
    bytes: String,
    #[cfg(test)]
    advances: usize,
    #[cfg(test)]
    clones: usize,
    #[cfg(test)]
    compares: usize,
}

impl Default for ViewTerm {
    fn default() -> Self {
        Self {
            term: xiu_term::Term::new(xiu_term::Config {
                cols: MIN_COLS,
                rows: MIN_ROWS,
                grapheme_always_on: true,
                scrollback_rows: 0,
                scrollback_bytes: 0,
                budget: None,
                theme: xiu_term::Theme::default(),
                cursor_shape: CursorShape::Block,
                cursor_blink: false,
                ..Default::default()
            }),
            last: None,
            bytes: String::new(),
            #[cfg(test)]
            advances: 0,
            #[cfg(test)]
            clones: 0,
            #[cfg(test)]
            compares: 0,
        }
    }
}

impl ViewTerm {
    pub(crate) fn term(&self) -> &Term {
        &self.term
    }

    #[cfg(test)]
    pub(crate) fn view_clones(&self) -> usize {
        self.clones
    }

    #[cfg(test)]
    pub(crate) fn view_compares(&self) -> usize {
        self.compares
    }

    pub(crate) fn lay(&mut self, view: &View, cols: usize, rows: usize) -> bool {
        let cols = cols.clamp(MIN_COLS, MAX_COLS);
        let rows = rows.clamp(MIN_ROWS, MAX_ROWS);
        #[cfg(test)]
        {
            self.compares += usize::from(self.last.is_some());
        }
        let changed = self.last.as_ref() != Some(view);
        if !changed && (cols, rows) == (self.term.cols(), self.term.rows()) {
            self.bytes.clear();
            xiu_perf::counter("view.vt.sent.bytes", 0);
            return false;
        }
        self.write_view(view, cols, rows);
        if changed {
            self.last = Some(view.clone());
            #[cfg(test)]
            {
                self.clones += 1;
            }
        }
        true
    }

    /// A generation-keyed caller already knows the View needs laying, and can move it here.
    pub(crate) fn lay_owned(&mut self, view: View, cols: usize, rows: usize) {
        self.write_view(
            &view,
            cols.clamp(MIN_COLS, MAX_COLS),
            rows.clamp(MIN_ROWS, MAX_ROWS),
        );
        self.last = Some(view);
    }

    fn write_view(&mut self, view: &View, cols: usize, rows: usize) {
        let resized = (cols, rows) != (self.term.cols(), self.term.rows());
        if resized {
            self.term.resize(cols, rows);
        }
        let bytes = &mut self.bytes;
        bytes.clear();
        let previous = self.last.as_ref().filter(|_| !resized);
        if previous.is_none() {
            bytes.push_str("\x1b[?7l\x1b[H\x1b[J");
        }
        let up = usize::from(previous.is_some_and(|old| {
            rows > 1
                && old.rows.len() >= rows
                && view.rows.len() >= rows
                && old.rows[0] != view.rows[0]
                && (0..rows - 1).all(|r| same_row(old, r + 1, view, r))
        }));
        if up != 0 {
            bytes.push_str("\x1b[S");
        }
        // Preedit can span adjacent graphemes and rows. Mark its actual columns once per row.
        let mut underline = [false; MAX_COLS];
        let last_len = previous.map_or(0, |v| v.rows.len());
        for r in 0..rows.min(view.rows.len().max(last_len)) {
            let row = view.rows.get(r);
            if r + up < rows && previous.is_some_and(|v| same_row(v, r + up, view, r)) {
                continue;
            }
            cup(bytes, r, 0);
            bytes.push_str("\x1b[2K");
            let Some(row) = row else { continue };
            let mut end = 0;
            for span in view.underlines.iter().filter(|span| span.row == r) {
                let start = span.col.min(cols);
                let stop = span.col.saturating_add(span.width).min(cols);
                underline[start..stop].fill(true);
                end = end.max(stop);
            }
            let (red, green, blue) = line_colour(row.kind);
            write!(bytes, "\x1b[38;2;{red};{green};{blue}m").unwrap();
            let mut underlined = false;
            let mut next = 0;
            for (col, grapheme, width) in cells(&row.text) {
                if col + width > cols {
                    break;
                }
                if underline[col] != underlined {
                    underlined = underline[col];
                    bytes.push_str(if underlined { "\x1b[4m" } else { "\x1b[24m" });
                }
                if next != col {
                    cup(bytes, r, col);
                }
                next = col + write_grapheme(bytes, grapheme, width);
                // Width overrides can leave a column unused. Keep its preedit underline.
                if underlined {
                    while next < col + width {
                        bytes.push(' ');
                        next += 1;
                    }
                }
            }
            // Underlines on trailing blanks also belong to the View.
            for (col, &marked) in underline[..end].iter().enumerate().skip(next) {
                if marked {
                    if !underlined {
                        bytes.push_str("\x1b[4m");
                        underlined = true;
                    }
                    if col != next {
                        cup(bytes, r, col);
                    }
                    bytes.push(' ');
                    next = col + 1;
                }
            }
            bytes.push_str("\x1b[0m");
            underline[..end].fill(false);
        }
        let cursor = view.cursor.filter(|cursor| cursor.row < rows);
        if let Some(cursor) = cursor {
            let col = cursor.col.min(cols - 1);
            if !bytes.is_empty()
                || (cursor.row, col) != (self.term.cursor().row, self.term.cursor().col)
            {
                cup(bytes, cursor.row, col);
            }
        }
        if cursor.is_some() != self.term.modes().cursor_visible {
            bytes.push_str(if cursor.is_some() {
                "\x1b[?25h"
            } else {
                "\x1b[?25l"
            });
        }
        xiu_perf::counter("view.vt.sent.bytes", bytes.len() as u64);
        if bytes.is_empty() {
            return;
        }
        self.term.advance(bytes.as_bytes());
        #[cfg(test)]
        {
            self.advances += 1;
        }
        self.term.take_replies();
        self.term.take_events();
    }
}

fn same_row(previous: &View, old: usize, view: &View, row: usize) -> bool {
    previous.rows.get(old) == view.rows.get(row)
        && row_spans(previous, old).eq(row_spans(view, row))
}

fn row_spans(view: &View, row: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
    view.underlines
        .iter()
        .filter(move |u| u.row == row)
        .map(|u| (u.col, u.width))
}

fn cup(bytes: &mut String, row: usize, col: usize) {
    write!(bytes, "\x1b[{};{}H", row + 1, col + 1).unwrap();
}

/// Send a whole cluster when the Program width fits the shell's columns. A control in a
/// View occupies a blank and never enters the terminal parser as a command.
fn write_grapheme(bytes: &mut String, grapheme: &str, width: usize) -> usize {
    if let [b' '..=b'~'] = grapheme.as_bytes() {
        bytes.push_str(grapheme);
        return 1;
    }
    if grapheme.chars().any(char::is_control) {
        bytes.push(' ');
        return 1;
    }
    let used = Widths::default().cluster_width(grapheme);
    if used > width {
        return 0;
    }
    bytes.push_str(grapheme);
    used
}

#[cfg(test)]
pub(crate) use tests::{corpus, cursor_positions};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::{CellLayers, CellLook, prepare_cells};
    use crate::paint::{BACKGROUND, CURSOR, Rgb};
    use xiu_core::grid::{CellSize, Margins, cell_origin};
    use xiu_core::shell::{Cursor, LineKind, Underline, ViewRow};
    #[derive(Debug)]
    struct OldQuad {
        pub grapheme: Option<Box<str>>,
        pub left: f32,
        pub top: f32,
        pub width: f32,
        pub height: f32,
        pub color: Rgb,
    }

    /// The boxes to draw for `view` on a grid of `cell`s inside `margins`: the cursor and the
    /// underlines first (solid boxes), then each character in its cells, the one under the cursor
    /// in the background's colour. A space draws nothing.
    fn old_lay_out(view: &View, cell: CellSize, margins: Margins, scale: f64) -> Vec<OldQuad> {
        let estimated: usize = usize::from(view.cursor.is_some())
            + view.underlines.len()
            + view.rows.iter().map(|r| r.text.len()).sum::<usize>();
        let mut drawn = Vec::with_capacity(estimated);
        let boxed = |row: usize, col: usize, cols: usize, top: u32, height: u32, rgb: Rgb| {
            let (x, y) = cell_origin(row, col, cell, margins);
            OldQuad {
                grapheme: None,
                left: x as f32,
                top: (y + top) as f32,
                width: (cols as u32 * cell.width) as f32,
                height: height as f32,
                color: rgb,
            }
        };
        if let Some(c) = view.cursor {
            drawn.push(boxed(c.row, c.col, c.width, 0, cell.height, CURSOR));
        }
        // an underline one pixel thick at scale 1, two at scale 2
        let thickness = scale.max(1.0).round() as u32;
        for u in &view.underlines {
            let kind = view.rows.get(u.row).map_or(LineKind::Input, |r| r.kind);
            let top = cell.height.saturating_sub(thickness);
            drawn.push(boxed(
                u.row,
                u.col,
                u.width,
                top,
                thickness,
                line_colour(kind),
            ));
        }
        for (r, row) in view.rows.iter().enumerate() {
            for (col, grapheme, width) in cells(&row.text) {
                if grapheme.trim().is_empty() {
                    continue;
                }
                let under_cursor = view.cursor.is_some_and(|c| c.row == r && c.col == col);
                let rgb = if under_cursor {
                    BACKGROUND
                } else {
                    line_colour(row.kind)
                };
                let (x, y) = cell_origin(r, col, cell, margins);
                drawn.push(OldQuad {
                    grapheme: Some(grapheme.into()),
                    left: x as f32,
                    top: y as f32,
                    width: (width as u32 * cell.width) as f32,
                    height: cell.height as f32,
                    color: rgb,
                });
            }
        }
        drawn
    }

    const COLS: usize = 12;
    pub(crate) fn corpus(cursor: Option<Cursor>) -> View {
        let rows = [
            ("Xiu \u{e0b0}", LineKind::Banner),
            ("a修be\u{301}", LineKind::Input),
            ("👩\u{200d}💻x⚠\u{fe0f}y", LineKind::Output),
            ("±·λ\u{3248}z", LineKind::Error),
            ("", LineKind::Input),
            ("123456789abc", LineKind::Output),  // exactly full
            ("123456789ab修", LineKind::Output), // a wide glyph cannot straddle the margin
            ("end", LineKind::Input),
        ]
        .into_iter()
        .map(|(text, kind)| ViewRow {
            text: text.into(),
            kind,
        })
        .collect();
        View {
            rows,
            underlines: vec![
                Underline {
                    row: 1,
                    col: 1,
                    width: 3,
                }, // wide and narrow in a single preedit
                Underline {
                    row: 2,
                    col: 3,
                    width: 2,
                }, // VS16 includes its reserved column
            ],
            cursor,
        }
    }

    pub(crate) fn cursor_positions() -> [Option<Cursor>; 6] {
        [
            None,
            Some(Cursor {
                row: 7,
                col: 3,
                width: 1,
            }), // after "end"
            Some(Cursor {
                row: 5,
                col: COLS,
                width: 1,
            }), // after a full row
            Some(Cursor {
                row: 7,
                col: 1,
                width: 1,
            }),
            Some(Cursor {
                row: 1,
                col: 1,
                width: 2,
            }),
            Some(Cursor {
                row: 4,
                col: 0,
                width: 1,
            }), // empty row
        ]
    }

    #[test]
    fn view_columns_colours_underlines_and_cursor_survive_vt_layout() {
        use xiu_term::cell::{Color, flags};
        let mut screen = ViewTerm::default();
        for cursor in cursor_positions() {
            let view = corpus(cursor);
            assert!(screen.lay(&view, COLS, view.rows.len()));
            let term = screen.term();
            assert_eq!(term.cursor_style(), (CursorShape::Block, false));
            assert_eq!(term.modes().cursor_visible, cursor.is_some());
            if let Some(c) = cursor {
                assert_eq!(
                    (term.cursor().row, term.cursor().col),
                    (c.row, c.col.min(COLS - 1))
                );
            }
            assert!(!term.modes().autowrap);
            for (r, row) in view.rows.iter().enumerate() {
                let (red, green, blue) = line_colour(row.kind);
                let fg = Color::rgb(red, green, blue);
                for (col, grapheme, width) in cells(&row.text) {
                    let cell = &term.row_cells(r)[col];
                    let mut text = String::new();
                    term.cell_text(cell, &mut text);
                    if col + width > COLS || grapheme == "\u{3248}" {
                        assert_eq!(text, " ", "unfittable {grapheme} left blank");
                        assert!(!cell.is_wide());
                        continue;
                    }
                    assert_eq!(text, grapheme, "row {r} col {col}");
                    assert_eq!(cell.fg, fg);
                    let wide = width == 2;
                    assert_eq!(cell.is_wide(), wide);
                    if wide {
                        assert!(term.row_cells(r)[col + 1].is_spacer());
                    }
                    for (i, cell) in term.row_cells(r)[col..col + width].iter().enumerate() {
                        let underlined = view
                            .underlines
                            .iter()
                            .any(|u| u.row == r && (u.col..u.col + u.width).contains(&(col + i)));
                        assert_eq!(
                            cell.flags & flags::UL_MASK != 0,
                            underlined,
                            "row {r} col {}",
                            col + i
                        );
                    }
                }
            }
            assert!(term.row_cells(4).iter().all(|c| c.is_plain_blank()));
            assert!(term.scrollback().is_empty());
        }
    }

    #[test]
    fn typing_and_preedit_damage_only_the_changed_view_rows() {
        let mut adapter = ViewTerm::default();
        let mut v = corpus(Some(Cursor {
            row: 2,
            col: 1,
            width: 1,
        }));
        v.rows.truncate(3);
        adapter.lay(&v, 12, 3);
        let damage = |a: &ViewTerm| -> [u32; 3] { std::array::from_fn(|r| a.term().row(r).damage) };
        let before = damage(&adapter);
        v.rows[2].text.push('q');
        v.cursor.as_mut().unwrap().col += 1;
        adapter.lay(&v, 12, 3);
        let after = damage(&adapter);
        assert_eq!(before[..2], after[..2]);
        assert_ne!(before[2], after[2]);
        v.underlines.retain(|u| u.row != 1);
        adapter.lay_owned(v.clone(), 12, 3);
        let underlined = damage(&adapter);
        assert_ne!(after[1], underlined[1]);
        assert_eq!((after[0], after[2]), (underlined[0], underlined[2]));
        v.rows.pop();
        adapter.lay(&v, 12, 3);
        assert!(
            adapter
                .term()
                .row_cells(2)
                .iter()
                .all(|c| c.is_plain_blank())
        );
        let before = damage(&adapter);
        adapter.lay(&v, 13, 3);
        assert!(damage(&adapter).iter().zip(before).all(|(&a, b)| a != b));
    }

    #[test]
    fn scrolling_a_full_view_sends_one_scroll_and_the_new_line() {
        let (cols, rows) = (80, 24);
        let mut adapter = ViewTerm::default();
        let mut view = View {
            rows: (0..rows)
                .map(|r| ViewRow {
                    text: format!("line {r:02} {}", "x".repeat(62)),
                    kind: LineKind::Output,
                })
                .collect(),
            underlines: vec![Underline {
                row: 2,
                col: 3,
                width: 2,
            }],
            cursor: None,
        };
        adapter.lay(&view, cols, rows);
        let full = adapter.bytes.len();
        view.rows.rotate_left(1);
        view.rows[rows - 1].text = "new line".into();
        view.underlines[0].row -= 1;
        adapter.lay(&view, cols, rows);
        assert!(adapter.bytes.starts_with("\x1b[S"));
        assert!(adapter.bytes.len() < 50);
        eprintln!(
            "scrolling shell view: {full} initial VT bytes, {} after one new line",
            adapter.bytes.len()
        );
        assert!(adapter.term().scrollback().is_empty());
        let mut fresh = ViewTerm::default();
        fresh.lay(&view, cols, rows);
        for row in 0..rows {
            assert_eq!(
                adapter.term().row_cells(row),
                fresh.term().row_cells(row),
                "row {row}"
            );
        }
        assert!(!adapter.lay(&view, cols, rows));
        assert!(adapter.bytes.is_empty());
    }

    #[test]
    fn equal_view_feeds_and_clones_nothing_but_a_resize_relays() {
        let mut screen = ViewTerm::default();
        let view = corpus(None);
        assert!(screen.lay(&view, 5, 1));
        let previous = screen.term().generation();
        for _ in 0..10 {
            assert!(!screen.lay(&view, 5, 1));
        }
        assert_eq!(screen.term().generation(), previous);
        assert_eq!(
            (
                screen.advances,
                screen.view_clones(),
                screen.view_compares()
            ),
            (1, 1, 10)
        );
        assert!(screen.lay(&view, COLS, 2));
        assert_eq!((screen.advances, screen.view_clones()), (2, 1));
        assert_eq!(screen.term().row_cells(1)[1].char(), Some('修'));
        let empty = View {
            rows: vec![],
            cursor: None,
            underlines: vec![],
        };
        assert!(screen.lay(&empty, COLS, 2));
        assert_eq!((screen.advances, screen.view_clones()), (3, 2));
        assert!(
            screen
                .term()
                .row_cells(1)
                .iter()
                .all(|c| c.is_plain_blank())
        );
    }

    #[test]
    fn terminal_theme_matches_the_line_shell() {
        let (_, bg, cursor) = ViewTerm::default().term().default_colors();
        assert_eq!(bg, [BACKGROUND.0, BACKGROUND.1, BACKGROUND.2]);
        assert_eq!(cursor, [CURSOR.0, CURSOR.1, CURSOR.2]);
    }

    #[test]
    fn marks_in_the_last_column_join_their_own_base_and_controls_stay_text() {
        let view = View {
            rows: vec![ViewRow {
                text: "a\x1b[He\u{301}".into(),
                kind: LineKind::Input,
            }],
            cursor: None,
            underlines: vec![],
        };
        let mut screen = ViewTerm::default();
        screen.lay(&view, 5, 1);
        let term = screen.term();
        let row = term.row_cells(0);
        let mut last = String::new();
        term.cell_text(&row[4], &mut last);
        assert_eq!(last, "e\u{301}");
        assert_eq!(row[0].char(), Some('a'));
        assert_eq!(row[1].char(), Some(' '));
        assert_eq!(row[2].char(), Some('['));
        assert_eq!(row[3].char(), Some('H'));
        assert!(!term.modes().autowrap);
    }

    #[test]
    fn grid_limits_drop_the_right_and_bottom_tails() {
        let mut view = View {
            rows: vec![
                ViewRow {
                    text: String::new(),
                    kind: LineKind::Output,
                };
                MAX_ROWS + 1
            ],
            cursor: Some(Cursor {
                row: MAX_ROWS,
                col: 0,
                width: 1,
            }),
            underlines: vec![],
        };
        view.rows[0].text = "x".repeat(MAX_COLS) + "y";
        view.rows[MAX_ROWS - 1].text = "last".into();
        view.rows[MAX_ROWS].text = "dropped".into();
        let mut screen = ViewTerm::default();
        screen.lay(&view, usize::MAX, usize::MAX);
        let term = screen.term();
        assert_eq!((term.cols(), term.rows()), (MAX_COLS, MAX_ROWS));
        assert_eq!(term.row_cells(0)[MAX_COLS - 1].char(), Some('x'));
        assert_eq!(term.row_cells(1)[0].char(), Some(' '));
        assert_eq!(term.row_cells(MAX_ROWS - 1)[0].char(), Some('l'));
        assert!(!term.modes().cursor_visible);
        screen.lay(&view, 0, 0);
        assert_eq!(
            (screen.term().cols(), screen.term().rows()),
            (MIN_COLS, MIN_ROWS)
        );
    }

    #[derive(Debug, PartialEq)]
    struct Sample {
        rect: [f32; 4],
        tint: [f32; 4],
        text: Option<String>,
    }

    /// Differences allowed against the plain layout above, checked individually below:
    /// - Block cursor: original-ink text plus a background-ink redraw in front.
    /// - Preedit: same bottom pixels and tint, now on top of text. Where ink covers a
    ///   bottom pixel the underline wins; the rectangles alone cannot predict font ink.
    /// - Ambiguous ±, · and λ stay one column. The glibc-wide U+3248..U+324F cannot
    ///   fit the View's single column, so their ink is omitted.
    /// - Screen bounds: drop a wide glyph straddling the right edge; clamp an end-of-full-row
    ///   cursor to the last column, where it also redraws that cell.
    #[test]
    fn cell_layers_match_old_layout_for_the_line_shell() {
        let cell = CellSize {
            width: 9,
            height: 21,
        };
        let mut screen = ViewTerm::default();
        let look = CellLook {
            identity: 0,
            cursor_visible: true,
            blink_on: true,
        };
        for cursor in cursor_positions() {
            let view = corpus(cursor);
            screen.lay(&view, COLS, view.rows.len());
            // Apply the explicit cursor clamp to the plain layout as well.
            let mut bounded = view.clone();
            if let Some(c) = &mut bounded.cursor {
                c.col = c.col.min(COLS - 1);
            }
            for (scale, srgb) in [(1.0, false), (1.5, true), (2.0, false)] {
                let margin = xiu_core::grid::margins(scale);
                let tint = |(r, g, b): Rgb| {
                    let [r, g, b] = xiu_scheme::Theme::colour([r, g, b], srgb);
                    [r, g, b, 1.0]
                };
                let mut text = Vec::new();
                let mut front = Vec::new();
                let mut cursor_box = None;
                let mut cursor_text = None;
                for q in old_lay_out(&bounded, cell, margin, scale) {
                    let mut sample = Sample {
                        rect: [q.left, q.top, q.width, q.height],
                        tint: tint(q.color),
                        text: q.grapheme.map(String::from),
                    };
                    match sample.text.as_deref() {
                        None if q.color == CURSOR => cursor_box = Some(sample),
                        None => front.push(sample),
                        Some("\u{3248}") => (), // doesn't fit one column
                        Some(_)
                            if q.left + q.width
                                > (margin.left + COLS as u32 * cell.width) as f32 => {}
                        Some(_) => {
                            if q.color == BACKGROUND {
                                cursor_text = Some(Sample {
                                    text: sample.text.clone(),
                                    ..sample
                                });
                                let row = bounded.cursor.unwrap().row;
                                sample.tint = tint(line_colour(bounded.rows[row].kind));
                            }
                            text.push(sample);
                        }
                    }
                }
                front.extend(cursor_box);
                front.extend(cursor_text);
                let mut actual = CellLayers::default();
                prepare_cells(screen.term(), look, cell, margin, scale, srgb, &mut actual);
                let read = |v: &crate::cells::CellInstance| Sample {
                    rect: v.rect,
                    tint: v.tint,
                    text: v
                        .glyph
                        .map(|g| g.text(screen.term(), &mut String::new()).to_owned()),
                };
                assert!(actual.back.is_empty());
                assert_eq!(
                    actual.text.iter().map(read).collect::<Vec<_>>(),
                    text,
                    "{cursor:?}"
                );
                assert_eq!(
                    actual.front.iter().map(read).collect::<Vec<_>>(),
                    front,
                    "{cursor:?}"
                );
            }
        }
    }
}
