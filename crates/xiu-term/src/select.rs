//! Selection, copy and find, all reading rows through one function, [`Term::row_text`]: it takes a
//! substitution for runs of cells, so that a run can be given another text through this one door,
//! and everything else stays text. Xiu itself gives none.
//!
//! Places are absolute: a selection keeps the scrollback's line numbers, so it survives scrolling and new output, and
//! is cleared when output changes the cells it covers.

use std::collections::VecDeque;
use std::ops::{Range, RangeInclusive};

use crate::cell::{CLUSTER_BIT, Cell, flags};
use crate::grid::Row;
use crate::scrollback::SbRow;
use crate::tables::{Clusters, Link};
use crate::term::Term;
use crate::width::Widths;

/// A cell's place: an absolute line (the scrollback's numbering on the primary screen, the row on the alternate one)
/// and a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub line: u64,
    pub col: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelKind {
    /// By drag.
    Chars,
    /// Double click: a word.
    Words,
    /// Triple click: the logical line, across its wraps.
    Lines,
    /// Alt+drag: a block.
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub kind: SelKind,
    pub alt: bool,
    pub anchor: Point,
    pub head: Point,
}

impl Selection {
    pub fn ordered(&self) -> (Point, Point) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub(crate) fn covers_row(&self, line: u64, alt: bool) -> bool {
        let (a, b) = self.ordered();
        alt == self.alt && a.line <= line && line <= b.line
    }

    /// Half-open columns before widening to whole cells, for comparing damage
    /// without unpacking history. An open right edge extends to the end of the row.
    pub fn columns(&self, line: u64) -> Option<Range<usize>> {
        let (a, b) = self.ordered();
        if !(a.line..=b.line).contains(&line) {
            return None;
        }
        if self.kind == SelKind::Block {
            return Some(a.col.min(b.col)..a.col.max(b.col).saturating_add(1));
        }
        let start = if line == a.line { a.col } else { 0 };
        let end = if line == b.line {
            b.col.saturating_add(1)
        } else {
            usize::MAX
        };
        Some(start..end)
    }
}

/// A keyboard mark mode move: the mark walks cells, rows and words through history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkMove {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    WordLeft,
    WordRight,
}

/// A run of cells a substitution replaces with its own text.
pub trait RunSubst {
    /// True only when every cell is guaranteed to keep its original text.
    fn is_identity(&self) -> bool {
        false
    }

    /// At `col` of a row: the cells the run covers and its text, or None.
    fn run(&self, col: usize) -> Option<(usize, String)>;
}

/// No substitution: every cell is its text.
pub struct NoSubst;

impl RunSubst for NoSubst {
    fn is_identity(&self) -> bool {
        true
    }

    fn run(&self, _col: usize) -> Option<(usize, String)> {
        None
    }
}

/// A match of find: from `start` to `end`, both cells included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: Point,
    pub end: Point,
}

const SEPARATORS: &str = "()[]{}<>'\"`|;:,";

#[derive(PartialEq, Eq)]
enum WordClass {
    Word,
    Space,
    Other(Option<char>),
}

pub(crate) fn push_cell(clusters: &Clusters, cell: &Cell, out: &mut String) {
    if cell.is_cluster() {
        out.extend(clusters.get(cell.ch & !CLUSTER_BIT));
    } else {
        out.push(char::from_u32(cell.ch).unwrap_or(' '));
    }
}

enum SourceRow<'a> {
    Screen(&'a Row),
    History(&'a SbRow),
}

/// One cell of a row as text: its column and its text's byte range in a buffer.
#[derive(Clone, Debug)]
struct TextCell {
    col: usize,
    text: Range<usize>,
}

/// A row as cells of text.
struct RowText {
    buf: String,
    cells: Vec<TextCell>,
    wrapped: bool,
    /// The row's width in cells.
    width: usize,
}

impl RowText {
    fn text(&self) -> &str {
        let end = self.cells.last().map_or(0, |cell| cell.text.end);
        &self.buf[..end]
    }

    fn clip(&mut self, width: usize) {
        self.width = self.width.min(width);
        self.cells
            .truncate(self.cells.partition_point(|c| c.col < self.width));
    }

    fn append(&self, cols: Range<usize>, out: &mut String) -> bool {
        let start = out.len();
        for cell in &self.cells {
            if cell.col < cols.start {
                continue;
            }
            if cell.col >= cols.end {
                break;
            }
            out.push_str(&self.buf[cell.text.clone()]);
        }
        if !self.wrapped || cols.end < self.width {
            out.truncate(start + out[start..].trim_end_matches(' ').len());
        }
        self.wrapped
    }
}

fn screen_row_text(clusters: &Clusters, cells: &[Cell], wrapped: bool) -> RowText {
    let mut buf = String::new();
    let mut out = Vec::with_capacity(cells.len());
    for (col, c) in cells.iter().enumerate() {
        if c.is_spacer() || c.flags & flags::LEADING != 0 {
            continue;
        }
        let s = buf.len();
        push_cell(clusters, c, &mut buf);
        out.push(TextCell {
            col,
            text: s..buf.len(),
        });
    }
    RowText {
        buf,
        cells: out,
        wrapped,
        width: cells.len(),
    }
}

fn sb_row_text(sb: &SbRow, widths: Widths) -> RowText {
    let mut out = Vec::new();
    let mut reader = sb.reader(widths);
    let mut offset = 0;
    let mut col = 0;
    for run in sb.runs.iter() {
        for (s, width) in reader.run(run) {
            let end = offset + s.len();
            if run.flags & flags::LEADING == 0 {
                out.push(TextCell {
                    col,
                    text: offset..end,
                });
            }
            offset = end;
            col += width;
        }
    }
    RowText {
        buf: sb.text.clone(),
        cells: out,
        wrapped: sb.wrapped(),
        width: sb.cells(),
    }
}

impl Term {
    /// The rows a selection or find can reach: the scrollback's and the screen's on the primary screen.
    pub fn first_line(&self) -> u64 {
        if self.core.alt_on {
            0
        } else {
            self.core.sb.first_abs()
        }
    }

    pub fn last_line(&self) -> u64 {
        if self.core.alt_on {
            self.core.rows as u64 - 1
        } else {
            self.core.abs_row(self.core.rows - 1)
        }
    }

    /// The absolute line of a screen row seen `scrolled` rows back.
    pub fn line_of(&self, screen_row: usize, scrolled: usize) -> u64 {
        if self.core.alt_on {
            screen_row as u64
        } else {
            self.core
                .abs_row(screen_row)
                .saturating_sub(scrolled as u64)
        }
    }

    fn source_row(&self, line: u64) -> Option<SourceRow<'_>> {
        let top = self.line_of(0, 0);
        if line < top {
            let i = usize::try_from(line.checked_sub(self.first_line())?).ok()?;
            return self.scrollback().get(i).map(SourceRow::History);
        }
        let r = usize::try_from(line - top).ok()?;
        (r < self.rows()).then(|| SourceRow::Screen(self.row(r)))
    }

    fn row_text_at(&self, line: u64) -> Option<RowText> {
        let row = match self.source_row(line)? {
            SourceRow::History(sb) => return Some(sb_row_text(sb, self.widths())),
            SourceRow::Screen(row) => row,
        };
        Some(screen_row_text(
            &self.core.clusters,
            &row.cells[..self.cols()],
            row.wrapped(),
        ))
    }

    /// The one door rows are read through: a row's text and its column map, through `subst`. A substituted run is one
    /// piece of text at its first column standing for all its cells. Copy ([`Term::row_text`]), find and word edges all
    /// read here, so they see the same text.
    fn row_door(&self, line: u64, subst: &dyn RunSubst) -> Option<RowText> {
        let rt = self.row_text_at(line)?;
        let mut runs: Vec<(usize, usize, String)> = Vec::new();
        let mut skip_to = 0;
        for (k, cell) in rt.cells.iter().enumerate() {
            if cell.col < skip_to {
                continue;
            }
            if let Some((n, s)) = subst.run(cell.col) {
                skip_to = cell.col + n.max(1);
                runs.push((k, skip_to, s));
            }
        }
        if runs.is_empty() {
            return Some(rt);
        }
        let mut buf = String::with_capacity(rt.buf.len());
        let mut cells = Vec::with_capacity(rt.cells.len());
        let mut runs = runs.into_iter().peekable();
        let mut skip_to = 0;
        for (k, cell) in rt.cells.iter().enumerate() {
            if cell.col < skip_to {
                continue;
            }
            let s = buf.len();
            match runs.next_if(|r| r.0 == k) {
                Some((_, end, text)) => {
                    buf.push_str(&text);
                    skip_to = end;
                }
                None => buf.push_str(&rt.buf[cell.text.clone()]),
            }
            cells.push(TextCell {
                col: cell.col,
                text: s..buf.len(),
            });
        }
        Some(RowText { buf, cells, ..rt })
    }

    /// The text of one row's cells in `cols`, through `subst`. Trailing blanks are trimmed when the range reaches the
    /// end of a row that does not wrap. Answers whether the row wraps.
    pub fn row_text(
        &self,
        line: u64,
        cols: Range<usize>,
        subst: &dyn RunSubst,
        out: &mut String,
    ) -> bool {
        self.row_door(line, subst)
            .is_some_and(|row| row.append(cols, out))
    }

    fn visible_row_text(&self, line: u64, subst: &dyn RunSubst) -> Option<RowText> {
        let mut row = self.row_door(line, subst)?;
        if self.line_size_at(line).is_double() {
            row.clip((self.cols() / 2).max(1));
        }
        Some(row)
    }

    // ---- selection ----

    /// Look up one cell using the same boundaries as copy. History owns its link
    /// addresses and saved cluster spans, independently of the live intern tables.
    fn cell_span(&self, line: u64, col: usize) -> Option<(Range<usize>, Option<&Link>)> {
        if col >= self.cols() {
            return None;
        }
        match self.source_row(line)? {
            SourceRow::Screen(row) => {
                let start = col.checked_sub(usize::from(row.cells[col].is_spacer()))?;
                let cell = &row.cells[start];
                let link = self.core.links.get(self.cell_extra(cell).link);
                Some((start..start + 1 + usize::from(cell.is_wide()), link))
            }
            SourceRow::History(row) => {
                let mut reader = row.reader(self.widths());
                let mut start = 0;
                for run in row.runs.iter() {
                    for (_, width) in reader.run(run) {
                        if col < start + width {
                            return Some((start..start + width, run.link.as_ref()));
                        }
                        start += width;
                    }
                }
                // Compact history omits plain trailing blanks. The panel pads them.
                Some((col..col + 1, None))
            }
        }
    }

    /// A visible column on an absolute row, snapped to the lead of a wide cell.
    pub fn selection_point(&self, line: u64, col: usize) -> Option<Point> {
        let (span, _) = self.cell_span(line, col)?;
        Some(Point {
            line,
            col: span.start,
        })
    }

    /// An absolute row's DEC line size, on the screen or in the scrollback (single past either).
    pub fn line_size_at(&self, line: u64) -> crate::grid::LineSize {
        match self.source_row(line) {
            Some(SourceRow::Screen(row)) => row.line_size(),
            Some(SourceRow::History(sb)) => sb.line_size(),
            None => crate::grid::LineSize::Single,
        }
    }

    /// [`Term::selection_point`] for the cell drawn under a point: a double row draws each of its columns two cells
    /// wide, so the drawn cell `col` is its column `col / 2`.
    pub fn view_point(&self, line: u64, col: usize) -> Option<Point> {
        self.view_selection_point(line, col, SelKind::Chars)
    }

    /// A block uses the exact pointed-at column. Each row then widens its own edges to whole cells.
    pub fn view_selection_point(&self, line: u64, col: usize, kind: SelKind) -> Option<Point> {
        let col = if self.line_size_at(line).is_double() {
            col / 2
        } else {
            col
        };
        let point = self.selection_point(line, col)?;
        Some(if kind == SelKind::Block {
            Point { line, col }
        } else {
            point
        })
    }

    /// The untrusted OSC 8 address at a point, without acting on it.
    pub fn link_at_point(&self, p: Point) -> Option<&str> {
        Some(&self.hyperlink_at_point(p)?.uri)
    }

    /// The OSC 8 identity is the pair of its explicit id and target, including across rows.
    pub fn hyperlink_at_point(&self, p: Point) -> Option<&Link> {
        self.cell_span(p.line, p.col)?.1
    }

    /// A printed HTTP(S) URL under this cell. Explicit OSC 8 links take precedence in the viewer.
    pub fn detected_url_at_point(&self, p: Point) -> Option<String> {
        let point = self.selection_point(p.line, p.col)?;
        let row = self.visible_row_text(p.line, &NoSubst)?;
        let index = row.cells.binary_search_by_key(&point.col, |c| c.col).ok()?;
        let at = row.cells[index].text.start;
        if !row.wrapped && (p.line == self.first_line() || !self.wraps(p.line - 1)) {
            return crate::links::url_at(row.text(), at).map(str::to_owned);
        }

        // A URL can begin or end at most URI_MAX bytes from the hit. Keep context past the
        // limit so the edge of the search cannot make an overlong URL appear shorter.
        let limit = crate::links::URI_MAX;
        let mut before = Vec::new();
        let mut left = at;
        let mut line = p.line;
        while left <= limit && line > self.first_line() && self.wraps(line - 1) {
            line -= 1;
            let prev = self.visible_row_text(line, &NoSubst)?;
            left += prev.text().len().max(1);
            before.push(prev);
        }
        let mut text = String::new();
        for prev in before.iter().rev() {
            text.push_str(prev.text());
        }
        let at = text.len() + at;
        text.push_str(row.text());
        let mut right = text.len() - at;
        let mut line = p.line;
        while right <= limit && line < self.last_line() && self.wraps(line) {
            line += 1;
            let next = self.visible_row_text(line, &NoSubst)?;
            right += next.text().len().max(1);
            text.push_str(next.text());
        }
        crate::links::url_at(&text, at).map(str::to_owned)
    }

    /// The web addresses that a program's link shows at a point: the one printed under the point, whichever links its
    /// cells belong to, and those in the link's own text, with the rows above and below on which it goes on. None
    /// without a link: a printed address leads where it says.
    pub fn addresses_shown_at(&self, p: Point) -> Vec<String> {
        const ROWS_MAX: u64 = 64;
        let Some(link) = self.hyperlink_at_point(p) else {
            return Vec::new();
        };
        // What a row shows of the link, a space where other text is between.
        let part = |line: u64| -> Option<String> {
            let row = self.visible_row_text(line, &NoSubst)?;
            let mut text = String::new();
            let mut next = None;
            for (i, cell) in row.cells.iter().enumerate() {
                if self.cell_span(line, cell.col).and_then(|(_, l)| l) == Some(link) {
                    if next.is_some_and(|n| n != i) {
                        text.push(' ');
                    }
                    text.push_str(&row.buf[cell.text.clone()]);
                    next = Some(i + 1);
                }
            }
            next.map(|_| text)
        };
        let mut text = part(p.line).unwrap_or_default();
        let mut line = p.line;
        while line > self.first_line().max(p.line.saturating_sub(ROWS_MAX))
            && let Some(above) = part(line - 1)
        {
            line -= 1;
            let gap = if self.wraps(line) { "" } else { " " };
            text = format!("{above}{gap}{text}");
        }
        let mut line = p.line;
        while line < self.last_line().min(p.line + ROWS_MAX)
            && let Some(below) = part(line + 1)
        {
            text.push_str(if self.wraps(line) { "" } else { " " });
            text.push_str(&below);
            line += 1;
        }
        let mut shown = crate::links::addresses(&text);
        if let Some(printed) = self.detected_url_at_point(p)
            && !shown.contains(&printed)
        {
            shown.insert(0, printed);
        }
        shown
    }

    pub fn selection(&self) -> Option<&Selection> {
        self.core.selection.as_ref()
    }

    /// Columns to highlight and copy. A rectangular edge may cut a different
    /// wide cell in each row. Include both halves wherever that happens.
    pub fn selected_columns(&self, line: u64) -> Option<Range<usize>> {
        self.selected_ranges(line).next()
    }

    /// The ranges to highlight on a row. A reflowed block can have gaps on the same row.
    pub fn selected_ranges(&self, line: u64) -> impl Iterator<Item = Range<usize>> + '_ {
        let segments = &self.core.selection_segments;
        let segment = self.selection().filter(|_| segments.is_empty());
        let segments = if self.selection().is_some() {
            let start = segments.partition_point(|s| s.head.line < line);
            &segments[start..]
        } else {
            &[]
        };
        segment
            .into_iter()
            .chain(segments.iter().take_while(move |s| s.anchor.line <= line))
            .filter_map(move |s| self.widen_columns(line, s.columns(line)?))
    }

    fn widen_columns(&self, line: u64, mut cols: Range<usize>) -> Option<Range<usize>> {
        if cols.start > 0 && cols.start != self.cols() {
            cols.start = self.cell_span(line, cols.start)?.0.start;
        }
        if cols.end < self.cols() {
            cols.end = self.cell_span(line, cols.end - 1)?.0.end;
        }
        Some(cols)
    }

    pub fn clear_selection(&mut self) {
        self.core.selection = None;
        self.core.selection_segments.clear();
    }

    /// Starts a selection at `p`.
    pub fn select_start(&mut self, p: Point, kind: SelKind) {
        if !(self.first_line()..=self.last_line()).contains(&p.line) || p.col >= self.cols() {
            self.clear_selection();
            return;
        }
        self.core.selection_segments.clear();
        let alt = self.core.alt_on;
        let mut s = Selection {
            kind,
            alt,
            anchor: p,
            head: p,
        };
        self.expand_selection(&mut s);
        self.core.selection = Some(s);
    }

    /// Moves the selection's free end (a drag, or Shift+click).
    pub fn select_extend(&mut self, p: Point) {
        if !(self.first_line()..=self.last_line()).contains(&p.line) || p.col >= self.cols() {
            return;
        }
        if let Some(mut s) = self.core.selection {
            self.core.selection_segments.clear();
            s.head = p;
            self.expand_selection(&mut s);
            self.core.selection = Some(s);
        }
    }

    fn expand_selection(&self, s: &mut Selection) {
        let forward = s.anchor <= s.head;
        let (mut a, mut b) = s.ordered();
        match s.kind {
            SelKind::Chars | SelKind::Block => {}
            SelKind::Words => {
                a = self.word_edge(a, false);
                b = self.word_edge(b, true);
            }
            SelKind::Lines => {
                while a.line > self.first_line() && self.wraps(a.line - 1) {
                    a.line -= 1;
                }
                while self.wraps(b.line) && b.line < self.last_line() {
                    b.line += 1;
                }
                a.col = 0;
                b.col = usize::MAX;
            }
        }
        if forward {
            s.anchor = a;
            s.head = b;
        } else {
            s.anchor = b;
            s.head = a;
        }
    }

    fn wraps(&self, line: u64) -> bool {
        match self.source_row(line) {
            Some(SourceRow::Screen(row)) => row.wrapped(),
            Some(SourceRow::History(row)) => row.wrapped(),
            None => false,
        }
    }

    fn word_row(&self, line: u64) -> Option<RowText> {
        let mut row = self.visible_row_text(line, &NoSubst)?;
        // Restore plain blanks discarded by compaction for double clicks in
        // padding. A wrapped row's final gap before a wide cell is not text.
        let width = if self.line_size_at(line).is_double() {
            (self.cols() / 2).max(1)
        } else {
            self.cols()
        };
        if !row.wrapped && row.width < width {
            let space = row.buf.len();
            row.buf.push(' ');
            row.cells.extend((row.width..width).map(|col| TextCell {
                col,
                text: space..space + 1,
            }));
        }
        Some(row)
    }

    /// The edge of the word at `p`, across wrapped rows.
    fn word_edge(&self, p: Point, right: bool) -> Point {
        let class = |s: &str| {
            if let Some(extra) = &self.core.cfg.select_by_word_characters {
                if s.chars().any(|c| c.is_alphanumeric() || extra.contains(c)) {
                    WordClass::Word
                } else if s.chars().all(char::is_whitespace) {
                    WordClass::Space
                } else {
                    WordClass::Other(s.chars().next())
                }
            } else if s
                .chars()
                .all(|c| c.is_whitespace() || SEPARATORS.contains(c))
            {
                WordClass::Space
            } else {
                WordClass::Word
            }
        };
        let Some(rt) = self.word_row(p.line) else {
            return p;
        };
        let Some(k) = rt.cells.iter().rposition(|c| c.col <= p.col) else {
            return p;
        };
        let word = class(&rt.buf[rt.cells[k].text.clone()]);
        let mut line = p.line;
        let mut rt = rt;
        let mut k = k;
        loop {
            if right {
                if k + 1 < rt.cells.len() {
                    if class(&rt.buf[rt.cells[k + 1].text.clone()]) != word {
                        break;
                    }
                    k += 1;
                } else if rt.wrapped && line < self.last_line() {
                    let Some(next) = self.word_row(line + 1) else {
                        break;
                    };
                    if next
                        .cells
                        .first()
                        .is_none_or(|c| class(&next.buf[c.text.clone()]) != word)
                    {
                        break;
                    }
                    line += 1;
                    rt = next;
                    k = 0;
                } else {
                    break;
                }
            } else if k > 0 {
                if class(&rt.buf[rt.cells[k - 1].text.clone()]) != word {
                    break;
                }
                k -= 1;
            } else if line > self.first_line() && self.wraps(line - 1) {
                let Some(prev) = self.word_row(line - 1) else {
                    break;
                };
                if prev
                    .cells
                    .last()
                    .is_none_or(|c| class(&prev.buf[c.text.clone()]) != word)
                {
                    break;
                }
                line -= 1;
                k = prev.cells.len() - 1;
                rt = prev;
            } else {
                break;
            }
        }
        // a wide character's spacer belongs to its cell: copy reads the cell whole
        Point {
            line,
            col: rt.cells[k].col,
        }
    }

    // ---- keyboard mark ----

    /// Where mark mode starts: the terminal cursor's cell, snapped to the lead of a wide cell.
    pub fn mark_start(&self) -> Point {
        let cur = self.cursor();
        let line = self.line_of(cur.row.min(self.rows() - 1), 0);
        let col = cur.col.min(self.cols() - 1);
        self.selection_point(line, col)
            .unwrap_or(Point { line, col })
    }

    /// The mark after one move. Left and right step whole cells (a wide cluster is one step) and cross row edges;
    /// up, down and the page moves keep the column; word moves cross soft wraps. Lines stay in history and screen.
    pub fn mark_move(&self, p: Point, m: MarkMove) -> Point {
        let (first, last) = (self.first_line(), self.last_line());
        let cols = self.cols();
        let page = self.rows().saturating_sub(1).max(1) as u64;
        let at = |line: u64, col: usize| {
            let line = line.clamp(first, last);
            let col = col.min(cols - 1);
            self.selection_point(line, col)
                .unwrap_or(Point { line, col })
        };
        let right = |p: Point| {
            let end = self
                .cell_span(p.line, p.col)
                .map_or(p.col + 1, |(s, _)| s.end);
            if end < cols {
                at(p.line, end)
            } else if p.line < last {
                at(p.line + 1, 0)
            } else {
                p
            }
        };
        let left = |p: Point| {
            if p.col > 0 {
                at(p.line, p.col - 1)
            } else if p.line > first {
                at(p.line - 1, cols - 1)
            } else {
                p
            }
        };
        match m {
            MarkMove::Left => left(p),
            MarkMove::Right => right(p),
            MarkMove::Up => at(p.line.saturating_sub(1), p.col),
            MarkMove::Down => at(p.line.saturating_add(1), p.col),
            MarkMove::Home => at(p.line, 0),
            MarkMove::End => at(p.line, cols - 1),
            MarkMove::PageUp => at(p.line.saturating_sub(page), p.col),
            MarkMove::PageDown => at(p.line.saturating_add(page), p.col),
            MarkMove::WordRight => {
                let end = self.word_edge(p, true);
                if end != p {
                    return end;
                }
                let next = right(p);
                if next == p {
                    p
                } else {
                    self.word_edge(next, true)
                }
            }
            MarkMove::WordLeft => {
                let start = self.word_edge(p, false);
                if start != p {
                    return start;
                }
                let prev = left(p);
                if prev == p {
                    p
                } else {
                    self.word_edge(prev, false)
                }
            }
        }
    }

    /// The selection as text: wrapped rows join without a newline, trailing blanks trimmed, spacers
    /// skipped, clusters whole, a block line by line.
    pub fn selection_text(&self) -> Option<String> {
        self.selection_text_with(&NoSubst)
    }

    /// [`Term::selection_text`] through a substitution.
    pub fn selection_text_with(&self, subst: &dyn RunSubst) -> Option<String> {
        let s = self.selection()?;
        let mut out = String::new();
        if !self.core.selection_segments.is_empty() {
            for (i, segment) in self.core.selection_segments.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                self.copy_selection(segment, true, subst, &mut out)?;
            }
        } else {
            self.copy_selection(s, s.kind == SelKind::Block, subst, &mut out)?;
        }
        Some(out)
    }

    fn copy_selection(
        &self,
        s: &Selection,
        block: bool,
        subst: &dyn RunSubst,
        out: &mut String,
    ) -> Option<()> {
        let (a, b) = s.ordered();
        let start = out.len();
        for line in a.line..=b.line {
            let row_start = out.len();
            let cols = self.widen_columns(line, s.columns(line)?)?;
            let wraps = self.visible_row_text(line, subst)?.append(cols, out);
            if s.kind == SelKind::Block {
                out.truncate(row_start + out[row_start..].trim_end_matches(' ').len());
            }
            // A reader can select the hard break itself, up to the open
            // right edge of the last row. Drags end on a cell.
            let through_break = s.kind == SelKind::Chars && b.col == usize::MAX;
            if (line != b.line || through_break) && (s.kind == SelKind::Block || (!block && !wraps))
            {
                out.push('\n');
            }
        }
        if block {
            out.truncate(start + out[start..].trim_end_matches(' ').len());
        }
        Some(())
    }

    // ---- find ----

    /// Every match of `query` (plain text, case ignored) over the scrollback and the screen, by logical lines.
    pub fn find_all(&self, query: &str) -> Vec<Match> {
        self.find_all_with(query, &NoSubst)
    }

    /// [`Term::find_all`] through a substitution: find sees what copy gives.
    pub fn find_all_with(&self, query: &str, subst: &dyn RunSubst) -> Vec<Match> {
        let mut found = Vec::new();
        self.find_rows(
            query,
            false,
            self.first_line()..=self.last_line(),
            subst,
            |m| found.push(m),
        );
        found
    }

    /// Visit overlapping matches wholly within these absolute rows, in reading order.
    /// Both endpoints refer to the lead cell, even if the query starts or ends inside
    /// a grapheme. The window can count all results but only keep visible highlights.
    pub fn find_rows(
        &self,
        query: &str,
        case_sensitive: bool,
        rows: RangeInclusive<u64>,
        subst: &dyn RunSubst,
        mut visit: impl FnMut(Match),
    ) {
        let key = |ch| if case_sensitive { ch } else { fold(ch) };
        let q: Vec<_> = query.chars().map(key).collect();
        if q.is_empty() {
            return;
        }
        // KMP keeps even a single wrapped logical line of repeated letters linear.
        // Retain only the last query-length positions, never the whole scrollback.
        let mut prefix = vec![0; q.len()];
        let advance = |prefix: &[usize], mut n: usize, ch: char| {
            while n > 0 && q[n] != ch {
                n = prefix[n - 1];
            }
            n + usize::from(q[n] == ch)
        };
        for (i, &ch) in q.iter().enumerate().skip(1) {
            prefix[i] = advance(&prefix, prefix[i - 1], ch);
        }
        let mut cells = VecDeque::with_capacity(q.len());
        let mut n = 0;
        let first = (*rows.start()).max(self.first_line());
        let last = (*rows.end()).min(self.last_line());
        let plain = subst.is_identity();
        for line in first..=last {
            // On a complete ASCII history line byte offsets already are
            // columns. Reuse the same KMP prefix table without building a
            // cell map, cloning the text or tracking a queue of positions.
            // Keep the mapped path for matches spanning a soft wrap.
            if plain
                && n == 0
                && line < self.line_of(0, 0)
                && let Some(SourceRow::History(row)) = self.source_row(line)
                && !row.wrapped()
                && row.text.is_ascii()
                && !matches!(row.runs, crate::scrollback::Runs::WithLayout { .. })
                && row.runs.iter().all(|r| r.flags & flags::LEADING == 0)
            {
                for (col, byte) in row.text.bytes().enumerate() {
                    let ch = if case_sensitive {
                        byte
                    } else {
                        byte.to_ascii_lowercase()
                    };
                    n = advance(&prefix, n, char::from(ch));
                    if n == q.len() {
                        visit(Match {
                            start: Point {
                                line,
                                col: col + 1 - n,
                            },
                            end: Point { line, col },
                        });
                        n = prefix[n - 1];
                    }
                }
                n = 0;
                continue;
            }
            let Some(row) = self.row_door(line, subst) else {
                n = 0;
                continue;
            };
            for cell in row.cells {
                let p = Point {
                    line,
                    col: cell.col,
                };
                for ch in row.buf[cell.text].chars() {
                    if cells.len() == q.len() {
                        cells.pop_front();
                    }
                    cells.push_back(p);
                    n = advance(&prefix, n, key(ch));
                    if n == q.len() {
                        visit(Match {
                            start: cells[0],
                            end: p,
                        });
                        n = prefix[n - 1];
                    }
                }
            }
            if !row.wrapped {
                n = 0;
            }
        }
    }

    /// The next match after `from` (Enter), or the one before it (Shift+Enter), wrapping around.
    pub fn find_next(&self, query: &str, from: Point, backward: bool) -> Option<Match> {
        let all = self.find_all(query);
        if backward {
            all.iter()
                .rev()
                .find(|m| m.start < from)
                .or(all.last())
                .copied()
        } else {
            all.iter().find(|m| m.start > from).or(all.first()).copied()
        }
    }
}

/// Case folded, one character for one (plain find).
fn fold(c: char) -> char {
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}
