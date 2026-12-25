//! Map a row on the panel to immutable history or the live screen.
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use xiu_core::grid::{CellSize, Margins};
use xiu_core::menu::Rect;
use xiu_term::cell::{CLUSTER_BIT, Cell, Color};
use xiu_term::scrollback::{Tables, expand};
use xiu_term::select::Match;
use xiu_term::tables::{Clusters, Extras, Link, Links};
use xiu_term::width::Widths;
use xiu_term::{LineSize, Term};

#[derive(Clone, Copy, Debug)]
pub struct TermExtras<'a> {
    /// Absolute top history row. Rows are padded or clipped to the current width.
    pub scroll_top: Option<u64>,
    /// Advance on every grid reflow or session replacement. A reflow can reuse
    /// absolute row numbers, even when two resizes restore the old dimensions.
    pub history_epoch: u64,
    pub new_output: bool,
    pub focused: bool,
    pub preedit: &'a str,
    /// The input method's caret, a byte offset in `preedit`.
    pub preedit_caret: usize,
    /// Local milliseconds since midnight at the terminal clock's origin.
    /// None leaves all the columns to the terminal.
    pub times: Option<u64>,
    /// Ordered, inclusive matches returned by the terminal's logical-line search.
    pub matches: &'a [Match],
    pub current_match: Option<Match>,
}

impl Default for TermExtras<'_> {
    fn default() -> Self {
        Self {
            scroll_top: None,
            history_epoch: 0,
            new_output: false,
            focused: true,
            preedit: "",
            preedit_caret: 0,
            times: None,
            matches: &[],
            current_match: None,
        }
    }
}

impl TermExtras<'_> {
    /// Twelve digits and separators, then a gap before the first terminal cell.
    pub(crate) const TIME_COLS: u32 = 13;

    /// Size the PTY, the painted cells and the presented hit grid identically.
    /// At very small widths keep the terminal usable by hiding the gutter.
    pub fn margins(mut base: Margins, cell: CellSize, width: u32, times: bool) -> Margins {
        let room = width.saturating_sub(base.left.saturating_add(base.right));
        if times && room / cell.width.max(1) >= Self::TIME_COLS + xiu_term::MIN_COLS as u32 {
            base.left += Self::TIME_COLS * cell.width;
        }
        base
    }

    /// The column and width of the cell an input method's candidates belong beside: the cursor's,
    /// or while text is composed its caret, as painted. What the row has no room for is not
    /// painted, so the caret stays on the row's last cell then.
    pub fn caret(&self, term: &Term) -> (usize, usize) {
        let cells = term.row_cells(term.cursor().row);
        let start = composition_start(term, cells);
        let mut end = start;
        for (text, col, width) in preedit_cells(term, start, self.preedit) {
            if text.start >= self.preedit_caret {
                return (col, width);
            }
            end = col + width;
        }
        if end == start {
            (start, 1 + usize::from(cells[start].is_wide()))
        } else {
            (end.min(term.cols() - 1), 1)
        }
    }

    /// Freeze the same absolute origin for painting and native pointing.
    pub fn first_line(&self, term: &Term) -> u64 {
        Viewport::new(term, *self).first_line
    }
}

/// Composed text starts on the cursor's cell, on the first half of a wide one.
pub(crate) fn composition_start(term: &Term, cells: &[Cell]) -> usize {
    let col = term.cursor().col;
    col - usize::from(col > 0 && cells[col].is_spacer())
}

/// Where the composed text's characters, with their marks, are painted on the cursor's row: their
/// bytes, first column and width, up to the first that does not fit.
pub(crate) fn preedit_cells<'a>(
    term: &'a Term,
    mut col: usize,
    text: &'a str,
) -> impl Iterator<Item = (std::ops::Range<usize>, usize, usize)> + 'a {
    let widths = term.widths();
    let mut chars = text
        .char_indices()
        .filter(|(_, c)| !c.is_control())
        .peekable();
    std::iter::from_fn(move || {
        let (start, c) = chars.next()?;
        let width = widths.width(c).max(1);
        if col + width > term.cols() {
            return None;
        }
        let mut end = start + c.len_utf8();
        while let Some((i, mark)) = chars.next_if(|&(i, mark)| i == end && widths.width(mark) == 0)
        {
            end = i + mark.len_utf8();
        }
        let at = col;
        col += width;
        Some((start..end, at, width))
    })
}

/// A fixed query's starts and ends are both monotone, even for overlapping
/// matches. Never scan (or retain in the renderer) all of scrollback.
pub(crate) fn matches_in(matches: &[Match], first: u64, last: u64) -> &[Match] {
    let from = matches.partition_point(|m| m.end.line < first);
    let remaining = &matches[from..];
    &remaining[..remaining.partition_point(|m| m.start.line <= last)]
}

#[derive(Clone, Copy)]
pub struct Viewport<'a> {
    pub extras: TermExtras<'a>,
    pub top: Option<u64>,
    /// Absolute line at row zero, including when the live screen fills the panel.
    pub first_line: u64,
    pub history_rows: usize,
}

impl<'a> Viewport<'a> {
    pub fn new(term: &Term, extras: TermExtras<'a>) -> Self {
        let sb = term.scrollback();
        let end = sb.first_abs() + sb.len() as u64;
        let top = extras
            .scroll_top
            .filter(|_| !term.alt_screen() && !sb.is_empty())
            .map(|top| top.clamp(sb.first_abs(), end - 1));
        let history_rows = top.map_or(0, |top| (end - top).min(term.rows() as u64) as usize);
        Self {
            extras,
            top,
            first_line: top.unwrap_or_else(|| term.line_of(0, 0)),
            history_rows,
        }
    }

    pub fn screen_row(self, row: usize) -> Option<usize> {
        row.checked_sub(self.history_rows)
    }

    pub fn arrival(self, term: &Term, row: usize) -> u64 {
        if let Some(live) = self.screen_row(row) {
            return term.row(live).time;
        }
        let sb = term.scrollback();
        let offset = (self.first_line - sb.first_abs()) as usize;
        sb.get(offset + row).unwrap().time
    }

    pub fn cursor_row(self, term: &Term) -> Option<usize> {
        let row = self.history_rows + term.cursor().row;
        (row < term.rows()).then_some(row)
    }

    pub fn scrollbar(
        self,
        term: &Term,
        size: (u32, u32),
        cell: CellSize,
        margins: Margins,
        scale: f64,
    ) -> Option<Rect> {
        let abs = self.top?;
        let history = term.scrollback();
        let rows = term.rows() as u64;
        let lines = history.len() as u64;
        let track =
            (rows * u64::from(cell.height)).min(u64::from(size.1.saturating_sub(margins.top)));
        let width = ((2. * scale).round() as u32).max(1).min(size.0);
        if width == 0 || track == 0 {
            return None;
        }
        let min_height = (6. * scale).round() as u64;
        let height = (track * rows / (rows + lines)).clamp(min_height.max(1).min(track), track);
        let offset = (track - height) * (abs - history.first_abs()) / lines;
        Some(Rect {
            x: size.0 - width,
            y: margins.top + offset as u32,
            width,
            height: height as u32,
        })
    }
}

const CACHE_ROWS: usize = 32;

#[derive(Default)]
struct Interns {
    clusters: Clusters,
    extras: Extras,
    links: Links,
}

#[derive(Default)]
pub struct RowCache {
    key: Option<(u64, u64, usize, usize, Widths)>,
    rows: HashMap<u64, Vec<Cell>>,
    tables: Interns,
}

#[derive(Clone, Copy)]
pub struct Row<'a> {
    pub cells: &'a [Cell],
    history: Option<&'a Interns>,
    /// The row's DEC line size: a double row draws its first half of the columns, each cell two wide.
    pub size: LineSize,
}

impl<'a> Row<'a> {
    pub fn screen(term: &'a Term, row: usize) -> Self {
        Self {
            cells: term.row_cells(row),
            history: None,
            size: term.line_size(row),
        }
    }

    pub fn cell_text(self, term: &Term, cell: &Cell, out: &mut String) {
        if let Some(c) = cell.char() {
            out.push(c);
        } else if let Some(tables) = self.history {
            out.extend(tables.clusters.get(cell.ch & !CLUSTER_BIT));
        } else {
            term.cell_text(cell, out);
        }
    }

    /// A history cell's extra and its link refer to the same expansion's tables.
    pub fn decoration(self, term: &Term, cell: &Cell) -> (Color, Option<&'a Link>) {
        if let Some(tables) = self.history {
            let extra = tables.extras.get(cell.extra);
            (extra.ul, tables.links.get(extra.link))
        } else {
            (term.cell_extra(cell).ul, None)
        }
    }

    /// Compare a live row with the same absolute line after it enters history.
    /// Table indices can change at that boundary; hash the resolved visual data.
    pub fn pixels_key(self, term: &Term) -> u64 {
        let mut key = DefaultHasher::new();
        let mut cluster = String::new();
        self.size.hash(&mut key);
        for cell in self.cells {
            (cell.flags, cell.fg, cell.bg, self.decoration(term, cell).0).hash(&mut key);
            if let Some(c) = cell.char() {
                c.hash(&mut key);
            } else {
                cluster.clear();
                self.cell_text(term, cell, &mut cluster);
                cluster.hash(&mut key);
            }
        }
        key.finish()
    }
}

impl RowCache {
    pub fn visible<'a>(
        &'a mut self,
        term: &'a Term,
        identity: u64,
        view: Viewport,
        row: usize,
    ) -> Row<'a> {
        if let Some(screen) = view.screen_row(row) {
            return Row::screen(term, screen);
        }
        let abs = view.first_line + row as u64;
        let key = (
            identity,
            view.extras.history_epoch,
            term.cols(),
            term.rows(),
            term.widths(),
        );
        if self.key != Some(key) || (self.rows.len() == CACHE_ROWS && !self.rows.contains_key(&abs))
        {
            self.rows.clear();
            self.tables.clusters.clear();
            self.tables.extras.clear();
            self.tables.links.clear();
            self.key = Some(key);
        }
        let sb_index = (abs - term.scrollback().first_abs()) as usize;
        let cells = self.rows.entry(abs).or_insert_with(|| {
            let sb = term.scrollback();
            let mut out = Vec::new();
            expand(
                sb.get((abs - sb.first_abs()) as usize).unwrap(),
                term.widths(),
                &mut Tables {
                    widths: term.widths(),
                    clusters: &mut self.tables.clusters,
                    extras: &mut self.tables.extras,
                    links: &mut self.tables.links,
                },
                &mut out,
            );
            out.resize(term.cols(), Cell::BLANK);
            out
        });
        Row {
            cells,
            history: Some(&self.tables),
            size: term.history_line_size(sb_index),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiu_term::{Config, cell::flags};

    #[test]
    fn a_double_row_in_the_scrollback_draws_double() {
        let mut t = Term::new(Config {
            cols: 8,
            rows: 2,
            ..Default::default()
        });
        t.advance(b"\x1b#6ab\r\n\x1b#3cd\r\nef\r\ngh");
        assert_eq!(t.scrollback().len(), 2);
        let extras = TermExtras {
            scroll_top: Some(0),
            ..Default::default()
        };
        let view = Viewport::new(&t, extras);
        let mut cache = RowCache::default();
        let sizes: Vec<_> = (0..2).map(|r| cache.visible(&t, 1, view, r).size).collect();
        assert_eq!(sizes, [LineSize::DoubleWidth, LineSize::DoubleTop]);
        assert_eq!(cache.visible(&t, 1, view, 0).cells[0].char(), Some('a'));
    }

    #[test]
    fn a_row_pulled_back_edited_and_returned_at_the_same_absolute_index_is_rebuilt() {
        let mut t = Term::new(Config {
            cols: 8,
            rows: 2,
            ..Default::default()
        });
        t.advance(b"old\r\nb\r\nc");
        let mut extras = TermExtras {
            scroll_top: Some(0),
            ..Default::default()
        };
        let mut cache = RowCache::default();
        let view = Viewport::new(&t, extras);
        assert_eq!(cache.visible(&t, 1, view, 0).cells[0].char(), Some('o'));
        let look = crate::CellLook::LINE_SHELL;
        let size = (80, 28);
        let painted = crate::console::Painted::capture_view(&t, look, size, 1., view);
        t.resize(8, 3);
        t.advance(b"\x1b[1;1Hnew\x1b[3;1H");
        t.resize(8, 2);
        extras.history_epoch += 2;
        let view = Viewport::new(&t, extras);
        assert_eq!(view.top, Some(0));
        assert_eq!(
            crate::console::view_damage(Some(&painted), &t, look, size, 1., view, &mut cache),
            crate::console::Repaint::All
        );
        assert_eq!(cache.visible(&t, 1, view, 0).cells[0].char(), Some('n'));
    }

    #[test]
    fn damage_tracks_a_mixed_view_as_its_live_rows_move_into_history() {
        use crate::{
            CellLook,
            console::{Painted, Repaint, view_damage},
        };
        let mut term = Term::new(Config {
            cols: 8,
            rows: 4,
            ..Default::default()
        });
        term.advance(b"\x1b[?25lfirst\r\ntwo\r\nthree\r\nfour\r\nfive");
        let extras = TermExtras {
            scroll_top: Some(0),
            ..Default::default()
        };
        let view = Viewport::new(&term, extras);
        let size = (128, 100);
        let look = CellLook::LINE_SHELL;
        let mut cache = RowCache::default();
        let last = Painted::capture_view(&term, look, size, 1., view);
        assert_eq!(view.history_rows, 1);
        term.advance(b"\r\nsix");
        let view = Viewport::new(&term, extras);
        assert_eq!(view.history_rows, 2);
        assert_eq!(
            view_damage(Some(&last), &term, look, size, 1., view, &mut cache),
            Repaint::None
        );
        term.advance(b"\x1b[1;1Hnew\x1b[4;4H");
        assert_eq!(
            view_damage(Some(&last), &term, look, size, 1., view, &mut cache),
            Repaint::Rows(vec![2])
        );
        let moved = Viewport::new(
            &term,
            TermExtras {
                scroll_top: Some(1),
                ..extras
            },
        );
        assert_eq!(
            view_damage(Some(&last), &term, look, size, 1., moved, &mut cache),
            Repaint::All
        );
        term.advance(b"\x1b[?1049h");
        assert_eq!(Viewport::new(&term, extras).top, None);
        term.advance(b"\x1b[?1049l");
        assert_eq!(Viewport::new(&term, extras).top, Some(0));
    }

    #[test]
    fn expanded_rows_keep_wide_clusters_underlines_and_links_in_their_own_tables() {
        let mut term = Term::new(Config {
            cols: 8,
            rows: 2,
            ..Default::default()
        });
        for i in 0..128 {
            let base = char::from(b'a' + (i % 23) as u8);
            term.advance(format!("\x1b]8;id=r{i};https://example.org/{i}\x07\x1b[4:3;58;2;4;5;6m界{base}\u{301}\x1b[0m\x1b]8;;\x07\r\n").as_bytes());
        }
        let mut cache = RowCache::default();
        for i in 0..120u64 {
            let view = Viewport::new(
                &term,
                TermExtras {
                    scroll_top: Some(i),
                    ..Default::default()
                },
            );
            let row = cache.visible(&term, 1, view, 0);
            assert_eq!(row.cells.len(), 8);
            assert!(row.cells[0].is_wide() && row.cells[1].is_spacer());
            assert_eq!(row.cells[0].char(), Some('界'));
            let mut cluster = String::new();
            row.cell_text(&term, &row.cells[2], &mut cluster);
            assert_eq!(
                cluster,
                format!("{}\u{301}", char::from(b'a' + (i % 23) as u8))
            );
            assert_eq!((row.cells[2].flags & flags::UL_MASK) >> flags::UL_SHIFT, 3);
            let (ul, link) = row.decoration(&term, &row.cells[2]);
            assert_eq!(ul, Color::rgb(4, 5, 6));
            assert_eq!(
                link.unwrap().uri.as_ref(),
                format!("https://example.org/{i}")
            );
            assert!(cache.rows.len() <= CACHE_ROWS);
            assert_eq!(cache.tables.clusters.len(), cache.rows.len());
            assert_eq!(cache.tables.extras.len(), cache.rows.len());
            assert_eq!(cache.tables.links.len(), cache.rows.len());
        }
    }
}
