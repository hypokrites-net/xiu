//! Text on the shell's grid: how many columns a piece of UTF-8 text takes, and how a line is
//! wrapped into rows of the grid's width.
//!
//! The unit is the grapheme cluster (what a reader sees as one character: "e" with its accent,
//! a flag, a family emoji), never a byte or a `char`. A wide grapheme (修 and the other CJK
//! ideographs, kana, hangul, most emoji) takes two columns, every other one takes one. A
//! grapheme Unicode gives no width (a lone combining mark, a zero-width space) still takes one
//! column, so that the cursor can stand on it and nothing is drawn on top of its neighbour.

use unicode_segmentation::{Graphemes, UnicodeSegmentation};
use unicode_width::UnicodeWidthStr;

/// The columns one grapheme takes: 2 when it is wide, else 1.
pub fn grapheme_width(grapheme: &str) -> usize {
    UnicodeWidthStr::width(grapheme).clamp(1, 2)
}

/// The columns a whole string takes, grapheme by grapheme.
pub fn str_width(text: &str) -> usize {
    text.graphemes(true).map(grapheme_width).sum()
}

enum Cells<'a> {
    Ascii {
        text: &'a str,
        pos: usize,
    },
    Unicode {
        graphemes: Graphemes<'a>,
        col: usize,
    },
}

impl<'a> Iterator for Cells<'a> {
    type Item = (usize, &'a str, usize);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Ascii { text, pos } => {
                let i = *pos;
                if i >= text.len() {
                    return None;
                }
                *pos = i + 1;
                Some((i, &text[i..i + 1], 1))
            }
            Self::Unicode { graphemes, col } => {
                let g = graphemes.next()?;
                let width = grapheme_width(g);
                let at = *col;
                *col += width;
                Some((at, g, width))
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Ascii { text, pos } => {
                let rem = text.len() - *pos;
                (rem, Some(rem))
            }
            Self::Unicode { graphemes, .. } => graphemes.size_hint(),
        }
    }
}

fn is_printable_ascii(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii() && !b.is_ascii_control())
}

fn cells_unicode(text: &str) -> Cells<'_> {
    Cells::Unicode {
        graphemes: text.graphemes(true),
        col: 0,
    }
}

fn cells_iter(text: &str) -> Cells<'_> {
    if is_printable_ascii(text) {
        Cells::Ascii { text, pos: 0 }
    } else {
        cells_unicode(text)
    }
}

/// Each grapheme of a row's text with the column it starts at and its width, for drawing the
/// row cell by cell.
pub fn cells(text: &str) -> impl Iterator<Item = (usize, &str, usize)> {
    cells_iter(text)
}

/// Where one grapheme of a wrapped string lands: its byte range in the string, and its row and
/// column on the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub start: usize,
    pub end: usize,
    pub row: usize,
    pub col: usize,
    pub width: usize,
}

/// A string wrapped to `cols` columns: its rows, and where each grapheme landed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wrapped {
    pub rows: Vec<String>,
    pub placed: Vec<Placed>,
    /// Where the text ends: the row and column just after its last grapheme. When the last row
    /// is exactly full, that is the start of the next row, which is not in `rows`.
    pub end: (usize, usize),
}

/// Wraps `text` into rows of at most `cols` columns (at least one row, empty when the text is).
/// A wide grapheme that does not fit in what is left of a row starts the next one. With fewer
/// than two columns a wide grapheme still gets a row of its own (it overflows it).
pub fn wrap(text: &str, cols: usize) -> Wrapped {
    let cols = cols.max(1);
    let mut rows = vec![String::new()];
    let mut placed = Vec::new();
    let (mut row, mut col) = (0usize, 0usize);
    for (start, g) in text.grapheme_indices(true) {
        let width = grapheme_width(g);
        if col > 0 && col + width > cols {
            rows.push(String::new());
            row += 1;
            col = 0;
        }
        rows[row].push_str(g);
        placed.push(Placed {
            start,
            end: start + g.len(),
            row,
            col,
            width,
        });
        col += width;
    }
    let end = if col >= cols {
        (row + 1, 0)
    } else {
        (row, col)
    };
    Wrapped { rows, placed, end }
}

/// Wraps `text` into rows of at most `cols` columns (at least one row, empty when the text is),
/// passing each wrapped row to `out` without allocating a [`Placed`] list. Returns the number of
/// rows produced.
pub fn wrap_rows_only(text: &str, cols: usize, mut out: impl FnMut(String)) -> usize {
    let cols = cols.max(1);
    if is_printable_ascii(text) {
        if text.is_empty() {
            out(String::new());
            return 1;
        }
        let mut count = 0usize;
        let mut start = 0usize;
        while start < text.len() {
            let end = start.saturating_add(cols).min(text.len());
            out(text[start..end].to_owned());
            start = end;
            count += 1;
        }
        return count;
    }
    let mut row_start = 0usize;
    let mut col = 0usize;
    let mut count = 0usize;
    for (start, g) in text.grapheme_indices(true) {
        let width = grapheme_width(g);
        if col > 0 && col + width > cols {
            out(text[row_start..start].to_owned());
            count += 1;
            row_start = start;
            col = 0;
        }
        col += width;
    }
    out(text[row_start..].to_owned());
    count + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_and_emoji_take_two_columns_and_the_rest_one() {
        assert_eq!(grapheme_width("修"), 2);
        assert_eq!(grapheme_width("あ"), 2);
        assert_eq!(grapheme_width("한"), 2);
        assert_eq!(grapheme_width("😀"), 2);
        assert_eq!(grapheme_width("a"), 1);
        assert_eq!(grapheme_width("·"), 1);
        assert_eq!(grapheme_width("λ"), 1);
        // "e" with a combining acute accent is one grapheme of one column
        assert_eq!(grapheme_width("e\u{301}"), 1);
        // nothing takes no column: the cursor can always stand on it
        assert_eq!(grapheme_width("\u{200B}"), 1);
        assert_eq!(str_width("Liminal 修"), 10);
        assert_eq!(str_width("e\u{301}x"), 2);
    }

    #[test]
    fn a_line_wraps_at_the_grid_width() {
        let w = wrap("abcdefg", 3);
        assert_eq!(w.rows, vec!["abc", "def", "g"]);
        assert_eq!(w.end, (2, 1));
        assert_eq!(
            w.placed[3],
            Placed {
                start: 3,
                end: 4,
                row: 1,
                col: 0,
                width: 1
            }
        );
    }

    #[test]
    fn a_wide_character_that_does_not_fit_starts_the_next_row() {
        // a修: 'a' at column 0, 修 needs columns 1-2 of a 2-column row: it moves down
        let w = wrap("a修b", 2);
        assert_eq!(w.rows, vec!["a", "修", "b"]);
        assert_eq!(
            w.placed[1],
            Placed {
                start: 1,
                end: 4,
                row: 1,
                col: 0,
                width: 2
            }
        );
        assert_eq!(w.end, (2, 1));
        // where it fits it stays: "修修" in 4 columns is one full row, the end on the next
        let w = wrap("修修", 4);
        assert_eq!(w.rows, vec!["修修"]);
        assert_eq!(w.end, (1, 0));
    }

    #[test]
    fn a_full_last_row_puts_the_end_at_the_start_of_the_next() {
        let w = wrap("abc", 3);
        assert_eq!(w.rows, vec!["abc"]);
        assert_eq!(w.end, (1, 0));
        let w = wrap("ab", 3);
        assert_eq!(w.end, (0, 2));
    }

    #[test]
    fn cells_place_each_grapheme_by_its_width() {
        let placed: Vec<(usize, &str, usize)> = cells("a修b").collect();
        assert_eq!(placed, [(0, "a", 1), (1, "修", 2), (3, "b", 1)]);
    }

    #[test]
    fn ascii_cells_match_unicode_path_over_printable_tabs_and_controls() {
        let all_printable: String = (0x20u8..=0x7Eu8).map(char::from).collect();
        let wide_row = "abcXYZ012!@# ".repeat(16);
        for sample in [
            "",
            " ",
            "hello world",
            all_printable.as_str(),
            wide_row.as_str(),
        ] {
            assert!(
                matches!(cells_iter(sample), Cells::Ascii { .. }),
                "expected ASCII fast path for {sample:?}"
            );
            let fast: Vec<_> = cells(sample).collect();
            let slow: Vec<_> = cells_unicode(sample).collect();
            assert_eq!(fast, slow, "mismatch for {sample:?}");
        }

        // Tabs and control characters (including CRLF and DEL) keep the Unicode path's handling.
        let all_controls: String = (0x00u8..=0x1Fu8)
            .chain(std::iter::once(0x7Fu8))
            .map(char::from)
            .collect();
        for sample in [
            "\t",
            "a\tb\tc",
            "\r\n",
            "line1\r\nline2",
            "a\nb\rc",
            "\x00a\x07b\x08c\x1b[31mred\x1b[0m\x7f",
            all_controls.as_str(),
        ] {
            assert!(
                matches!(cells_iter(sample), Cells::Unicode { .. }),
                "control characters must keep the Unicode path for {sample:?}"
            );
            let got: Vec<_> = cells(sample).collect();
            let expected: Vec<_> = cells_unicode(sample).collect();
            assert_eq!(got, expected, "mismatch for {sample:?}");
        }
        assert_eq!(
            cells("a\r\nb").collect::<Vec<_>>(),
            [(0, "a", 1), (1, "\r\n", 1), (2, "b", 1)]
        );
    }

    #[test]
    fn empty_text_is_one_empty_row() {
        let w = wrap("", 10);
        assert_eq!(w.rows, vec![""]);
        assert!(w.placed.is_empty());
        assert_eq!(w.end, (0, 0));
    }

    #[test]
    fn one_column_still_shows_a_wide_character_on_its_own_row() {
        let w = wrap("修a", 1);
        assert_eq!(w.rows, vec!["修", "a"]);
        assert_eq!(w.end, (2, 0));
        // zero columns are taken as one
        assert_eq!(wrap("ab", 0).rows, vec!["a", "b"]);
    }

    #[test]
    fn a_grapheme_is_never_split_across_rows() {
        let flag = "\u{1F1EF}\u{1F1F5}"; // 🇯🇵, two code points, one grapheme of two columns
        let w = wrap(&format!("ab{flag}"), 3);
        assert_eq!(w.rows, vec!["ab".to_string(), flag.to_string()]);
        let w = wrap("e\u{301}e\u{301}e\u{301}", 2);
        assert_eq!(w.rows, vec!["e\u{301}e\u{301}", "e\u{301}"]);
    }

    #[test]
    fn wrap_rows_only_matches_wrap_across_ascii_unicode_and_edge_cases() {
        let flag = "\u{1F1EF}\u{1F1F5}";
        let flagged = format!("ab{flag}cd");
        let long_ascii = "abcdefghij0123456789 ".repeat(12);
        let samples = [
            "",
            " ",
            "a",
            "abc",
            "abcdefg",
            long_ascii.as_str(),
            "a修b",
            "修修",
            "修a",
            "Liminal 修 0.22.0",
            flagged.as_str(),
            "e\u{301}e\u{301}e\u{301}",
            "\u{200B}x",
            "\t",
            "a\r\nb",
            "\x1b[31mred\x1b[0m",
        ];
        for text in samples {
            for cols in [0, 1, 2, 3, 4, 10, 40, 200] {
                let expected = wrap(text, cols).rows;
                let mut got = Vec::new();
                let count = wrap_rows_only(text, cols, |row| got.push(row));
                assert_eq!(
                    got, expected,
                    "wrap_rows_only rows mismatch for {text:?} at cols={cols}"
                );
                assert_eq!(
                    count,
                    expected.len(),
                    "wrap_rows_only count mismatch for {text:?} at cols={cols}"
                );
            }
        }
        // Guard against cols == usize::MAX overflow on the ASCII fast path.
        let mut got = Vec::new();
        let count = wrap_rows_only("hello", usize::MAX, |row| got.push(row));
        assert_eq!(got, vec!["hello"]);
        assert_eq!(count, 1);
    }
}
