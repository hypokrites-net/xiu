use super::*;

impl Term {
    /// Like a character drag, with open edges for a hard newline. Call
    /// with a fresh read under the same lock as this change.
    pub fn select_accessible(&mut self, text: &Text, range: Range<usize>) -> Option<()> {
        let (top, alt) = text.origin?;
        if alt != self.alt_screen() || text.concealed || range.is_empty() {
            return None;
        }
        // Output can have joined a combining mark to the old last cell.
        // Recheck both boundaries before widening either end to a whole cell.
        for offset in [range.start, range.end] {
            let (row, col, _) = text.cell(offset)?;
            if text.offset(row, col)? != offset
                && !matches!(text.text.chars().nth(offset), None | Some('\n'))
            {
                return None;
            }
        }
        let endpoint = |offset: usize, start: bool| {
            let (row, col, _) = text.cell(offset)?;
            let line = top + row as u64;
            let mut point = self.view_point(line, col)?;
            if text.text.chars().nth(offset)? == '\n' {
                // There may be no padding cell after a full row.
                point.col = if start { self.cols() } else { usize::MAX };
            }
            Some(point)
        };
        let a = endpoint(range.start, true)?;
        let b = endpoint(range.end - 1, false)?;
        if a.col < self.cols() && b.col < self.cols() {
            self.select_start(a, SelKind::Chars);
            self.select_extend(b);
        } else {
            self.clear_selection();
            self.core.selection = Some(crate::select::Selection {
                alt,
                kind: SelKind::Chars,
                anchor: a,
                head: b,
            });
        }
        Some(())
    }
}

#[test]
fn joining_a_mark_invalidates_the_old_end() {
    let mut term = Term::new(crate::Config::default());
    term.advance("e\u{301}".as_bytes());
    let text = term.accessible(0);
    assert!(term.select_accessible(&text, 0..1).is_none());
    assert!(term.selection().is_none());
}

#[test]
fn a_break_is_selectable_even_after_a_full_row() {
    let mut term = Term::new(crate::Config {
        cols: 4,
        rows: 3,
        ..Default::default()
    });
    term.advance(b"full\r\nx\r\n");
    let view = term.accessible(0);
    for (at, expected) in [(4..5, "\n"), (0..7, "full\nx\n"), (4..6, "\nx")] {
        term.select_accessible(&view, at.clone()).unwrap();
        assert_eq!(term.selection_text().as_deref(), Some(expected));
        assert_eq!(term.accessible(0).selection, vec![at]);
    }
}
