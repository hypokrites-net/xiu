//! The scrollback: rows that left the primary screen, kept compactly as UTF-8 text and style runs, with their `wrapped`
//! flag and DEC line size and their arrival time. Capped by rows and bytes per tab (10,000 rows, 32 MiB), and by a
//! total over all tabs (256 MiB) through a shared [`Budget`]: when that is reached, the native window takes the oldest
//! inactive rows first.

use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicUsize, Ordering},
};

use crate::cell::{Cell, Color, flags};
use crate::grid::{Row, WRAPPED};
use crate::tables::{Clusters, Extra, Extras, Link, Links};
use crate::width::Widths;

pub const ROWS_MAX: usize = 10_000;
pub const BYTES_MAX: usize = 32 << 20;
pub const TOTAL_MAX: usize = 256 << 20;

/// A run of cells with one style. Scrollback rows keep a link's address itself, never a table id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleRun {
    /// Cells, wide characters' spacers included.
    pub cells: u16,
    pub fg: Color,
    pub bg: Color,
    /// Style bits, and LEADING for the blank a wrapped wide character left.
    pub flags: u16,
    pub ul: Color,
    pub link: Option<Link>,
}

/// A cell whose boundaries or width differ from the tab's scalar-width rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClusterSpan {
    start: u32,
    bytes: u8,
    width: u8,
}

/// A row's style runs: most rows have one, kept without an allocation of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Runs {
    One(StyleRun),
    Many(Vec<StyleRun>),
    /// Only rows with geometry that scalar widths cannot reproduce need this allocation.
    WithLayout {
        runs: Vec<StyleRun>,
        spans: Vec<ClusterSpan>,
    },
}

impl std::ops::Deref for Runs {
    type Target = [StyleRun];

    fn deref(&self) -> &[StyleRun] {
        match self {
            Runs::One(r) => std::slice::from_ref(r),
            Runs::Many(b) | Runs::WithLayout { runs: b, .. } => b,
        }
    }
}

impl From<Vec<StyleRun>> for Runs {
    fn from(mut v: Vec<StyleRun>) -> Runs {
        if v.len() == 1 {
            Runs::One(v.pop().unwrap())
        } else {
            Runs::Many(v)
        }
    }
}

/// One row in the scrollback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbRow {
    /// One character per cell (a cluster's in full), none for a wide character's spacer.
    pub text: String,
    pub runs: Runs,
    pub flags: u8,
    pub time: u64,
}

impl SbRow {
    fn empty() -> SbRow {
        SbRow {
            text: String::new(),
            runs: Runs::Many(Vec::new()),
            flags: 0,
            time: 0,
        }
    }

    pub fn wrapped(&self) -> bool {
        self.flags & WRAPPED != 0
    }

    /// The DEC line size the row had on the screen (kept in the scrollback and brought back with it).
    pub fn line_size(&self) -> crate::grid::LineSize {
        crate::grid::LineSize::from_flags(self.flags)
    }

    /// What it costs, for the caps: its links' addresses and ids too, counted per run, so a string runs share is
    /// counted more than once and never less.
    pub fn bytes(&self) -> usize {
        let runs = match &self.runs {
            Runs::One(_) => 0,
            Runs::Many(b) => b.len() * std::mem::size_of::<StyleRun>(),
            Runs::WithLayout { runs, spans } => {
                std::mem::size_of_val(&runs[..]) + std::mem::size_of_val(&spans[..])
            }
        };
        let links: usize = self
            .runs
            .iter()
            .filter_map(|r| r.link.as_ref())
            .map(Link::bytes)
            .sum();
        std::mem::size_of::<SbRow>() + self.text.len() + runs + links
    }

    pub fn cells(&self) -> usize {
        self.runs.iter().map(|r| r.cells as usize).sum()
    }

    /// What its buffers hold beyond [`SbRow::bytes`]: the room a recycled row kept from a longer one.
    fn spare(&self) -> usize {
        let runs = match &self.runs {
            Runs::One(_) => 0,
            Runs::Many(v) => spare_of(v),
            Runs::WithLayout { runs, spans } => spare_of(runs) + spare_of(spans),
        };
        self.text.capacity() - self.text.len() + runs
    }

    fn release_spare(&mut self) {
        self.text.shrink_to_fit();
        match &mut self.runs {
            Runs::One(_) => {}
            Runs::Many(v) => v.shrink_to_fit(),
            Runs::WithLayout { runs, spans } => {
                runs.shrink_to_fit();
                spans.shrink_to_fit();
            }
        }
    }

    /// Ordinary lines vary in length, and keeping some room lets a full history take them without allocating. A
    /// buffer mostly unused goes back: ten thousand prompts must not hold the room of the ten thousand wide lines
    /// they replaced.
    fn trim_spare(&mut self) {
        if self.text.capacity() > 2 * self.text.len() + KEEP_TEXT {
            self.text.shrink_to_fit();
        }
        if let Runs::Many(v) | Runs::WithLayout { runs: v, .. } = &mut self.runs
            && v.capacity() > 2 * v.len() + KEEP_RUNS
        {
            v.shrink_to_fit();
        }
    }
}

fn spare_of<T>(v: &Vec<T>) -> usize {
    (v.capacity() - v.len()) * std::mem::size_of::<T>()
}

/// Walk saved text and cell boundaries together for copy, search and reflow.
pub(crate) struct RowReader<'a> {
    text: &'a str,
    offset: usize,
    spans: &'a [ClusterSpan],
    widths: Widths,
}

impl SbRow {
    pub(crate) fn reader(&self, widths: Widths) -> RowReader<'_> {
        let spans = match &self.runs {
            Runs::WithLayout { spans, .. } => spans.as_slice(),
            _ => &[],
        };
        RowReader {
            text: &self.text,
            offset: 0,
            spans,
            widths,
        }
    }
}

impl<'a> RowReader<'a> {
    fn next_cell(&mut self) -> (&'a str, usize) {
        let Some(c) = self.text.chars().next() else {
            return ("", 1);
        };
        let mut bytes = c.len_utf8();
        let mut width = self.widths.width(c).max(1);
        if let Some((span, rest)) = self.spans.split_first()
            && span.start as usize == self.offset
        {
            bytes = usize::from(span.bytes);
            width = usize::from(span.width);
            self.spans = rest;
        } else if self.widths.joins_zero_width() {
            // A saved cell may start with a combining mark printed after a cursor movement.
            let limit = self.spans.first().map_or(self.text.len(), |s| {
                (s.start as usize).saturating_sub(self.offset)
            });
            for mark in self.text[bytes..].chars() {
                if bytes >= limit || self.widths.width(mark) != 0 {
                    break;
                }
                bytes += mark.len_utf8();
            }
        }
        // SbRow::text is public. Replacing it can invalidate a saved byte boundary.
        let (cell, rest) = self
            .text
            .split_at_checked(bytes)
            .unwrap_or_else(|| self.text.split_at(c.len_utf8()));
        self.text = rest;
        self.offset += cell.len();
        (cell, width)
    }

    pub(crate) fn run(&mut self, run: &StyleRun) -> impl Iterator<Item = (&'a str, usize)> {
        let mut left = usize::from(run.cells);
        std::iter::from_fn(move || {
            if left == 0 {
                return None;
            }
            let (s, w) = self.next_cell();
            let width = if run.flags & flags::LEADING != 0 {
                1
            } else {
                w
            };
            left = left.saturating_sub(width);
            Some((s, width))
        })
    }
}

impl Runs {
    /// Release the sparse layout before recycling a compact row's text and style buffers.
    fn discard_layout(&mut self) {
        if let Runs::WithLayout { runs, .. } = self {
            *self = Runs::Many(std::mem::take(runs));
        }
    }
}

/// The tables a row's cells point into.
pub struct Tables<'a> {
    pub widths: Widths,
    pub clusters: &'a mut Clusters,
    pub extras: &'a mut Extras,
    pub links: &'a mut Links,
}

/// The cells of a row a reader or a reflow keeps: all of a wrapped row but a final leading blank, else up to the last
/// cell that is not a plain blank.
pub fn kept_len(row: &Row) -> usize {
    kept_len_within(row, row.cells.len())
}

/// [`kept_len`] when the cells from `n` on are exactly [`Cell::BLANK`].
fn kept_len_within(row: &Row, n: usize) -> usize {
    if row.wrapped() {
        let n = row.cells.len();
        if n > 0 && row.cells[n - 1].flags & flags::LEADING != 0 {
            n - 1
        } else {
            n
        }
    } else {
        row.used_len_within(n)
    }
}

/// A screen row made compact.
pub fn compact(row: &Row, t: &Tables) -> SbRow {
    compact_within(row, row.cells.len(), t)
}

/// Maximum recycled `SbRow::text` capacity kept across evictions: covers any normal line
/// (`MAX_COLS = 1000`) while releasing rare multi-byte cluster outliers.
const RECYCLE_TEXT_CAP_MAX: usize = 2048;
/// Maximum recycled `Runs::Many` `Vec<StyleRun>` capacity kept across evictions.
const RECYCLE_RUNS_CAP_MAX: usize = 64;
/// The room any stored row may keep beyond twice what it uses, in bytes of text and in style runs.
const KEEP_TEXT: usize = 64;
const KEEP_RUNS: usize = 4;

#[inline]
fn stash_runs(mut v: Vec<StyleRun>, spare_runs: &mut Vec<StyleRun>) {
    v.clear();
    if v.capacity() <= RECYCLE_RUNS_CAP_MAX && v.capacity() > spare_runs.capacity() {
        *spare_runs = v;
    }
}

/// Compacts `row` (whose cells from `n` on are [`Cell::BLANK`]) into `out`, reusing `out.text`
/// and any `Vec<StyleRun>` buffer from `out.runs` or `spare_runs`.
fn compact_within_into(
    row: &Row,
    n: usize,
    t: &Tables,
    out: &mut SbRow,
    spare_runs: &mut Vec<StyleRun>,
) {
    fill_compact(row, n, t, out, spare_runs);
    out.trim_spare();
}

fn fill_compact(row: &Row, n: usize, t: &Tables, out: &mut SbRow, spare_runs: &mut Vec<StyleRun>) {
    out.runs.discard_layout();
    let len = kept_len_within(row, n);
    let cells = &row.cells[..len];
    let row_flags = row.flags & (WRAPPED | crate::grid::XIU_WROTE | crate::grid::LINE_SIZE);
    out.flags = row_flags;
    out.time = row.time;

    if out.text.capacity() > RECYCLE_TEXT_CAP_MAX {
        out.text = String::new();
    }

    let Some(&first) = cells.first() else {
        out.text.clear();
        match &mut out.runs {
            Runs::Many(v) => {
                v.clear();
                if v.capacity() > RECYCLE_RUNS_CAP_MAX {
                    *v = Vec::new();
                }
            }
            Runs::One(_) | Runs::WithLayout { .. } => out.runs = Runs::Many(Vec::new()),
        }
        return;
    };

    let first_fg = first.fg;
    let first_bg = first.bg;
    let first_style = first.flags & (flags::STYLE | flags::LEADING);
    let first_extra = first.extra;

    // The common row: ASCII bytes in one style (and no wide spacer), checked 8 cells at a time.
    let mut plain_ascii = true;
    let (chunks, rem) = cells.as_chunks::<8>();
    for chunk in chunks {
        let mut d = 0u32;
        for c in chunk {
            d |= (c.ch & !0x7F)
                | (c.fg.0 ^ first_fg.0)
                | (c.bg.0 ^ first_bg.0)
                | (((c.flags ^ first_style) & (flags::STYLE | flags::LEADING | flags::SPACER))
                    as u32)
                | ((c.extra ^ first_extra) as u32);
        }
        if d != 0 {
            plain_ascii = false;
            break;
        }
    }
    if plain_ascii {
        let mut d = 0u32;
        for c in rem {
            d |= (c.ch & !0x7F)
                | (c.fg.0 ^ first_fg.0)
                | (c.bg.0 ^ first_bg.0)
                | (((c.flags ^ first_style) & (flags::STYLE | flags::LEADING | flags::SPACER))
                    as u32)
                | ((c.extra ^ first_extra) as u32);
        }
        if d != 0 {
            plain_ascii = false;
        }
    }

    if plain_ascii {
        let mut bytes = std::mem::take(&mut out.text).into_bytes();
        bytes.clear();
        bytes.reserve_exact(cells.len());
        bytes.extend(cells.iter().map(|c| c.ch as u8));
        out.text = String::from_utf8(bytes).unwrap_or_default();
        let (ul, link) = if first_extra == 0 {
            (Color::DEFAULT, None)
        } else {
            let extra = t.extras.get(first_extra);
            (extra.ul, t.links.get(extra.link).cloned())
        };
        let run = StyleRun {
            cells: cells.len().min(u16::MAX as usize) as u16,
            fg: first_fg,
            bg: first_bg,
            flags: first_style,
            ul,
            link,
        };
        match &mut out.runs {
            Runs::One(existing) => *existing = run,
            Runs::Many(v) | Runs::WithLayout { runs: v, .. } => {
                let old = std::mem::take(v);
                stash_runs(old, spare_runs);
                out.runs = Runs::One(run);
            }
        }
        return;
    }

    // General row: multiple style runs, non-ASCII, wide characters, or combining clusters.
    out.text.clear();
    out.text.reserve_exact(cells.len());
    let mut runs = match std::mem::replace(&mut out.runs, Runs::Many(Vec::new())) {
        Runs::Many(mut v) if v.capacity() > 0 && v.capacity() <= RECYCLE_RUNS_CAP_MAX => {
            v.clear();
            v
        }
        _ => {
            let mut v = std::mem::take(spare_runs);
            v.clear();
            v
        }
    };

    let mut prev_fg = Color::DEFAULT;
    let mut prev_bg = Color::DEFAULT;
    let mut prev_style = 0u16;
    let mut prev_extra = 0u16;
    let mut spans = Vec::new();
    for (i, cell) in cells.iter().enumerate() {
        let style = cell.flags & (flags::STYLE | flags::LEADING);
        let start = out.text.len();
        let width = 1 + usize::from(cell.is_wide());
        let save = if cell.is_spacer() {
            false
        } else if cell.is_cluster() {
            let chars = t.clusters.get(cell.ch & !crate::cell::CLUSTER_BIT);
            out.text.extend(chars);
            chars.split_first().is_some_and(|(base, tail)| {
                !t.widths.joins_zero_width()
                    || t.widths.width(*base) != width
                    || tail.iter().any(|&c| t.widths.width(c) != 0)
            })
        } else {
            let c = cell.char().unwrap_or(' ');
            out.text.push(c);
            // A zero-width scalar can start its own cell after a control in 2027.
            !c.is_ascii() && t.widths.width(c) != width
        };
        if save {
            spans.push(ClusterSpan {
                start: start as u32,
                bytes: (out.text.len() - start) as u8, // at most CLUSTER_MAX UTF-8 scalars
                width: width as u8,
            });
        }
        let same = i > 0
            && cell.fg == prev_fg
            && cell.bg == prev_bg
            && style == prev_style
            && cell.extra == prev_extra
            && runs.last().is_some_and(|r| r.cells < u16::MAX);
        if same {
            runs.last_mut().unwrap().cells += 1;
        } else {
            let (ul, link) = if cell.extra == 0 {
                (Color::DEFAULT, None)
            } else {
                let extra = t.extras.get(cell.extra);
                (extra.ul, t.links.get(extra.link).cloned())
            };
            runs.push(StyleRun {
                cells: 1,
                fg: cell.fg,
                bg: cell.bg,
                flags: style,
                ul,
                link,
            });
            prev_fg = cell.fg;
            prev_bg = cell.bg;
            prev_style = style;
            prev_extra = cell.extra;
        }
    }
    if !spans.is_empty() {
        out.runs = Runs::WithLayout { runs, spans };
    } else if runs.len() == 1 {
        let only = runs.pop().unwrap();
        stash_runs(runs, spare_runs);
        out.runs = Runs::One(only);
    } else {
        out.runs = Runs::Many(runs);
    }
}

/// [`compact`] when the cells from `n` on are exactly [`Cell::BLANK`] (the scroll's own scan found `n`).
pub fn compact_within(row: &Row, n: usize, t: &Tables) -> SbRow {
    let mut out = SbRow::empty();
    let mut spare = Vec::new();
    compact_within_into(row, n, t, &mut out, &mut spare);
    out
}

/// The cells of a compact row again, as many as it holds (a logical line's piece; the caller pads or splits).
pub fn expand(sb: &SbRow, widths: Widths, t: &mut Tables, out: &mut Vec<Cell>) {
    #[cfg(test)]
    EXPANDED.set(EXPANDED.get() + 1);
    let mut reader = sb.reader(widths);
    for r in sb.runs.iter() {
        let link = r.link.clone().and_then(|l| t.links.intern(l)).unwrap_or(0);
        let extra = t.extras.intern(Extra { ul: r.ul, link }).unwrap_or(0);
        let style = r.flags;
        for (s, w) in reader.run(r) {
            let first = s.chars().next().unwrap_or(' ');
            let mut ch = first as u32;
            if s.len() > first.len_utf8()
                && let Some(i) = t
                    .clusters
                    .add(s.chars().take(crate::tables::CLUSTER_MAX).collect())
            {
                ch = crate::cell::CLUSTER_BIT | i;
            }
            let cell = Cell {
                ch,
                fg: r.fg,
                bg: r.bg,
                flags: style | if w == 2 { flags::WIDE } else { 0 },
                extra,
            };
            out.push(cell);
            if w == 2 {
                out.push(Cell {
                    ch: ' ' as u32,
                    flags: style | flags::SPACER,
                    ..cell
                });
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static WRAPPED_LINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static INDEXED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static EXPANDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Owners without a focus model use largest-first. Native windows choose
/// victims when polling, never on a PTY reader thread.
#[derive(Debug)]
pub struct Budget {
    cap: usize,
    window_managed: bool,
    inner: Mutex<BudgetInner>,
}

#[derive(Debug, Default)]
struct BudgetInner {
    next: u64,
    sizes: HashMap<u64, usize>,
}

impl Budget {
    pub fn new(cap: usize) -> Arc<Budget> {
        Arc::new(Budget {
            cap,
            window_managed: false,
            inner: Mutex::default(),
        })
    }

    pub fn for_tabs(cap: usize) -> Arc<Budget> {
        Arc::new(Budget {
            cap,
            window_managed: true,
            inner: Mutex::default(),
        })
    }

    pub fn excess(&self) -> usize {
        self.total().saturating_sub(self.cap)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BudgetInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn join(&self) -> u64 {
        let mut b = self.lock();
        b.next += 1;
        let id = b.next;
        b.sizes.insert(id, 0);
        id
    }

    fn leave(&self, id: u64) {
        self.lock().sizes.remove(&id);
    }

    /// Reports a tab's size; answers how many bytes this tab must let go now: what the total is over by, when this
    /// tab is the largest. Decided afresh each time, so a tab gives nothing for an excess that is already gone.
    fn report(&self, id: u64, bytes: usize) -> usize {
        let mut b = self.lock();
        b.sizes.insert(id, bytes);
        if self.window_managed {
            return 0;
        }
        let total: usize = b.sizes.values().sum();
        let largest = b
            .sizes
            .iter()
            .max_by_key(|(k, v)| (**v, std::cmp::Reverse(**k)))
            .map(|(k, _)| *k);
        if largest == Some(id) {
            total.saturating_sub(self.cap)
        } else {
            0
        }
    }

    pub fn total(&self) -> usize {
        self.lock().sizes.values().sum()
    }
}

/// Local cap evictions caused by a wide prefix wrapping at the bottom margin. A later
/// presentation selector can narrow it back onto the original row. Only displaced rows
/// are held, and dropping this record commits the scroll.
#[derive(Debug)]
pub(crate) struct ScrollUndo {
    displaced: Vec<SbRow>,
    first_remaining: u64,
}

// A page ends at a logical-line boundary. It owns one compact representation:
// either the previous width (pending) or the rows readers can borrow. Moving
// the source out on first access keeps successive resizes from stacking copies.

// Pages not read at this width need no visit even on the next resize. Only
// pages lent to a reader must put their rows back in pending. Page numbers
// stay stable as the ring drops its oldest entries.
#[derive(Debug, Default)]
struct Layout {
    cols: usize,
    widths: Widths,
    epoch: u64,
    visited: Mutex<std::collections::BTreeSet<usize>>,
    ends: OnceLock<Vec<usize>>,
    // Actual compact storage can be larger than the projection after widening,
    // and recycled rows keep some room: both are in here.
    // A read replaces the source through &self, so update its charge atomically.
    resident: AtomicUsize,
}

#[derive(Debug, Default)]
struct Page {
    id: usize,
    pending: Mutex<VecDeque<SbRow>>,
    ready: OnceLock<VecDeque<SbRow>>,
    sizes: Vec<Size>,
    original: Size,
    // The room its rows' buffers keep beyond their contents. A rewrap drops it.
    spare: AtomicUsize,
    epoch: u64,
    trim_end: bool,
    dirty: bool,
}

impl Page {
    fn size(&self, layout: &Layout) -> Size {
        if self.epoch == layout.epoch {
            self.original
        } else {
            self.sizes[layout.cols.min(self.sizes.len() - 1)]
        }
    }

    fn stored_bytes(&self, layout: &Layout) -> usize {
        let used = if self.ready.get().is_some() {
            self.size(layout).bytes
        } else {
            self.original.bytes
        };
        used + self.spare.load(Ordering::Relaxed)
    }

    /// Give back what is held beyond the rows at the current width.
    fn release(&mut self, layout: &Layout) {
        if self.epoch != layout.epoch {
            self.rows(layout);
        }
        let spare = std::mem::take(self.spare.get_mut());
        if spare == 0 {
            return;
        }
        let rows = match self.ready.get_mut() {
            Some(ready) => ready,
            None => self.pending.get_mut().unwrap_or_else(|e| e.into_inner()),
        };
        rows.iter_mut().for_each(SbRow::release_spare);
        layout.resident.fetch_sub(spare, Ordering::Relaxed);
    }

    /// The unused part of what finding its rows takes: the ring's empty places and the sizes by width.
    fn index_bytes(&self) -> usize {
        let ring = match self.ready.get() {
            Some(ready) => ready.capacity() - ready.len(),
            None => {
                let rows = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                rows.capacity() - rows.len()
            }
        };
        ring * std::mem::size_of::<SbRow>() + self.sizes.capacity() * std::mem::size_of::<Size>()
    }

    fn rows(&self, layout: &Layout) -> &VecDeque<SbRow> {
        self.ready.get_or_init(|| {
            layout
                .visited
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(self.id);
            let rows = std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
            if self.epoch == layout.epoch {
                return rows;
            }
            let size = self.size(layout);
            let out = Self::wrap(rows, size, layout);
            let spare = self.spare.swap(0, Ordering::Relaxed);
            layout.resident.fetch_add(
                size.bytes
                    .wrapping_sub(self.original.bytes)
                    .wrapping_sub(spare),
                Ordering::Relaxed,
            );
            debug_assert_eq!(out.len(), size.rows);
            debug_assert_eq!(out.iter().map(SbRow::bytes).sum::<usize>(), size.bytes);
            out
        })
    }

    fn wrap(mut source: VecDeque<SbRow>, size: Size, layout: &Layout) -> VecDeque<SbRow> {
        let mut out = VecDeque::with_capacity(size.rows);
        while !source.is_empty() {
            let n = line_len(source.iter());
            wrap_history(source.drain(..n), layout.cols, layout.widths, &mut out);
        }
        out.iter_mut().for_each(SbRow::release_spare);
        out
    }

    fn into_rows(self, layout: &Layout) -> VecDeque<SbRow> {
        let size = self.size(layout);
        if let Some(ready) = self.ready.into_inner() {
            return ready;
        }
        let rows = self.pending.into_inner().unwrap_or_else(|e| e.into_inner());
        if self.epoch == layout.epoch {
            rows
        } else {
            Self::wrap(rows, size, layout)
        }
    }

    fn invalidate(&mut self) {
        let rows = self.pending.get_mut().unwrap_or_else(|e| e.into_inner());
        if let Some(ready) = self.ready.take() {
            *rows = ready;
        }
    }
}

fn fixed(row: &SbRow) -> bool {
    row.flags & crate::grid::LINE_SIZE != 0
}

fn line_len<'a>(mut rows: impl Iterator<Item = &'a SbRow>) -> usize {
    let Some(first) = rows.next() else { return 0 };
    let mut open = first.wrapped() && !fixed(first);
    let mut n = 1;
    for row in rows {
        if !open || fixed(row) {
            break;
        }
        n += 1;
        open = row.wrapped();
    }
    n
}

// The same cuts as the screen, but without allocating cells or interning
// scrollback-only hyperlinks and clusters in the live terminal's tables.
fn wrap_history(
    mut input: impl Iterator<Item = SbRow>,
    cols: usize,
    widths: Widths,
    out: &mut VecDeque<SbRow>,
) {
    #[cfg(test)]
    WRAPPED_LINES.set(WRAPPED_LINES.get() + 1);
    let mut first = input.next().unwrap();
    if fixed(&first) {
        first.flags &= !WRAPPED;
        out.push_back(first);
        return;
    }
    let start = out.len();
    let time = first.time;
    let mut wrote = 0;
    let mut text = String::new();
    let mut runs: Vec<StyleRun> = Vec::new();
    let mut spans = Vec::new();
    let mut used = 0;
    let finish =
        |text: &mut String, runs: &mut Vec<StyleRun>, spans: &mut Vec<ClusterSpan>, wrapped| {
            let runs = std::mem::take(runs);
            SbRow {
                text: std::mem::take(text),
                runs: if spans.is_empty() {
                    runs.into()
                } else {
                    Runs::WithLayout {
                        runs,
                        spans: std::mem::take(spans),
                    }
                },
                flags: if wrapped { WRAPPED } else { 0 },
                time,
            }
        };
    for row in std::iter::once(first).chain(input) {
        wrote |= row.flags & crate::grid::XIU_WROTE;
        let mut reader = row.reader(widths);
        for run in row.runs.iter() {
            let mut left = run.cells as usize;
            while left > 0 {
                let span = reader
                    .spans
                    .first()
                    .filter(|s| s.start as usize == reader.offset)
                    .copied();
                let (s, w) = reader.next_cell();
                left = left.saturating_sub(w);
                if run.flags & flags::LEADING != 0 {
                    continue;
                }
                if used + w > cols {
                    out.push_back(finish(&mut text, &mut runs, &mut spans, true));
                    used = 0;
                }
                if let Some(mut span) = span {
                    span.start = text.len() as u32;
                    spans.push(span);
                }
                text.push_str(s);
                used += w;
                if let Some(prev) = runs.last_mut().filter(|r| same_style(r, run)) {
                    prev.cells += w as u16;
                } else {
                    runs.push(StyleRun {
                        cells: w as u16,
                        ..run.clone()
                    });
                }
            }
        }
    }
    out.push_back(finish(&mut text, &mut runs, &mut spans, false));
    for row in out.range_mut(start..) {
        row.flags |= wrote;
    }
}

fn trailing_blanks(row: &SbRow) -> usize {
    let Some(run) = row.runs.last() else { return 0 };
    if run.flags == 0
        && run.fg == Color::DEFAULT
        && run.bg == Color::DEFAULT
        && run.ul == Color::DEFAULT
        && run.link.is_none()
    {
        row.text
            .bytes()
            .rev()
            .take(run.cells as usize)
            .take_while(|&b| b == b' ')
            .count()
    } else {
        0
    }
}

fn trim_last(row: &mut SbRow) {
    let n = trailing_blanks(row);
    if n == 0 {
        return;
    }
    row.text.truncate(row.text.len() - n);
    let mut runs = row.runs.to_vec();
    let last = runs.last_mut().unwrap();
    last.cells -= n as u16;
    if last.cells == 0 {
        runs.pop();
    }
    match &mut row.runs {
        Runs::WithLayout { runs: current, .. } => *current = runs,
        _ => row.runs = runs.into(),
    }
}

fn same_style(a: &StyleRun, b: &StyleRun) -> bool {
    a.fg == b.fg && a.bg == b.bg && a.flags == b.flags && a.ul == b.ul && a.link == b.link
}

// Project row counts and charged bytes without creating any output rows.
// Counts stop changing once a logical line fits. Wide spacers mark the cuts
// that have to move one cell to the left.
#[derive(Clone, Copy, Debug, Default)]
struct Size {
    rows: usize,
    bytes: usize,
}

#[derive(Default)]
struct Geometry {
    cells: usize,
    text: usize,
    wide: Vec<bool>,
    styles: Vec<(usize, usize)>,
    spans: Vec<usize>,
}

impl Geometry {
    fn measure<'a>(&mut self, line: impl Iterator<Item = &'a SbRow>, widths: Widths) {
        self.cells = 0;
        self.text = 0;
        self.wide.clear();
        self.styles.clear();
        self.spans.clear();
        let mut prev = None;
        for row in line {
            let mut reader = row.reader(widths);
            self.text += row.text.len();
            let ascii = row.text.is_ascii()
                && !matches!(row.runs, Runs::WithLayout { .. })
                && row.runs.iter().all(|r| r.flags & flags::LEADING == 0);
            for run in row.runs.iter() {
                if run.flags & flags::LEADING == 0 && prev.is_none_or(|p| !same_style(p, run)) {
                    self.styles
                        .push((self.cells, run.link.as_ref().map_or(0, Link::bytes)));
                    prev = Some(run);
                }
                if ascii {
                    self.cells += run.cells as usize;
                    continue;
                }
                let mut left = run.cells as usize;
                while left > 0 {
                    if reader
                        .spans
                        .first()
                        .is_some_and(|s| s.start as usize == reader.offset)
                    {
                        self.spans.push(self.cells);
                    }
                    let (s, w) = reader.next_cell();
                    left = left.saturating_sub(w);
                    if run.flags & flags::LEADING != 0 {
                        self.text -= s.len();
                        continue;
                    }
                    self.cells += w;
                    if w == 2 {
                        self.wide.resize(self.cells, false);
                        self.wide[self.cells - 1] = true;
                    }
                }
            }
        }
    }

    fn size(&self, cols: usize) -> Size {
        let row = std::mem::size_of::<SbRow>();
        if self.styles.len() <= 1 && self.spans.is_empty() {
            let count = if self.wide.is_empty() {
                self.cells.div_ceil(cols).max(1)
            } else {
                let mut count = 1;
                let mut end = cols;
                while end < self.cells {
                    end += cols - usize::from(self.wide.get(end) == Some(&true));
                    count += 1;
                }
                count
            };
            return Size {
                rows: count,
                bytes: self.text + count * (row + self.styles.first().map_or(0, |s| s.1)),
            };
        }
        let mut size = Size {
            rows: 0,
            bytes: self.text + self.spans.len() * std::mem::size_of::<ClusterSpan>(),
        };
        let (mut pos, mut style, mut span) = (0, 0, 0);
        while pos < self.cells {
            let mut end = pos + cols;
            if self.wide.get(end) == Some(&true) {
                end -= 1;
            }
            let first = style;
            size.bytes += row + self.styles[style].1;
            while style + 1 < self.styles.len() && self.styles[style + 1].0 < end {
                style += 1;
                size.bytes += self.styles[style].1;
            }
            let before = span;
            while span < self.spans.len() && self.spans[span] < end {
                span += 1;
            }
            if before != span || first != style {
                size.bytes += (style + 1 - first) * std::mem::size_of::<StyleRun>();
            }
            if style + 1 < self.styles.len() && self.styles[style + 1].0 == end {
                style += 1;
            }
            pos = end;
            size.rows += 1;
        }
        size
    }
}

const PAGE_ROWS: usize = 128;

impl Page {
    fn account(&self, totals: &mut Vec<Size>, add: bool) {
        if totals.is_empty() {
            totals.resize(crate::MAX_COLS + 1, Size::default());
        }
        for (cols, total) in totals.iter_mut().enumerate() {
            let size = self.sizes[cols.min(self.sizes.len() - 1)];
            if add {
                total.rows += size.rows;
                total.bytes += size.bytes;
            } else {
                total.rows -= size.rows;
                total.bytes -= size.bytes;
            }
        }
    }

    fn index(&mut self, widths: Widths) {
        let rows = match self.ready.get() {
            Some(ready) => ready,
            None => self.pending.get_mut().unwrap_or_else(|e| e.into_inner()),
        };
        #[cfg(test)]
        INDEXED.set(INDEXED.get() + rows.len());
        self.trim_end = false;
        self.sizes.clear();
        self.sizes.push(Size::default());
        let mut g = Geometry::default();
        let mut i = 0;
        while i < rows.len() {
            let n = line_len(rows.range(i..));
            let line = rows.range(i..i + n);
            let single = fixed(&rows[i]);
            if !single {
                // An empty hard break can follow a wrapped row ending in
                // plain spaces. Only spaces on the last new row are lost,
                // so this uncommon case depends on intermediate widths.
                if let Some(last) = line.clone().rfind(|r| !r.text.is_empty()) {
                    self.trim_end |= trailing_blanks(last) > 0;
                }
                g.measure(line, widths);
            }
            let last = if single {
                0
            } else {
                g.cells.min(crate::MAX_COLS)
            };
            if last >= self.sizes.len() {
                self.sizes.resize(last + 1, *self.sizes.last().unwrap());
            }
            let flat = if single {
                Size {
                    rows: 1,
                    bytes: rows[i].bytes(),
                }
            } else {
                g.size(crate::MAX_COLS)
            };
            for (w, total) in self.sizes.iter_mut().enumerate() {
                let size = if single || w < crate::MIN_COLS || w >= g.cells {
                    flat
                } else {
                    g.size(w)
                };
                total.rows += size.rows;
                total.bytes += size.bytes;
            }
            i += n;
        }
    }
}

/// A tab's scrollback.
#[derive(Debug)]
pub struct Scrollback {
    pages: VecDeque<Page>,
    layout: Layout,
    paged: usize,
    paged_bytes: usize,
    // Sums of page sizes by destination width, so even len() stays O(1).
    totals: Vec<Size>,
    rows: VecDeque<SbRow>,
    bytes: usize,
    /// The room the unpaged rows' buffers keep beyond their contents.
    rows_spare: usize,
    /// The highest charge since freed memory was last given back.
    high: usize,
    pub max_rows: usize,
    pub max_bytes: usize,
    /// Rows ever let go from the front: the absolute line number of the first row kept.
    evicted: u64,
    budget: Option<(Arc<Budget>, u64)>,
    /// Rows let go for the total's sake (counted for `term.cap`).
    pub budget_evicted: u64,
    /// One evicted row kept for buffer reuse (e.g. under `max_bytes` or `Budget` eviction), links cleared.
    spare: Option<SbRow>,
    /// A recycled `StyleRun` buffer saved when a multi-run row is overwritten by a single-run row.
    spare_runs: Vec<StyleRun>,
    /// Allocations on [`Scrollback::push_compact`] (new row shells, text/runs growth, ring growth),
    /// for tests that pin zero-allocation ring reuse at capacity.
    #[cfg(test)]
    pub(crate) push_allocs: u64,
}

impl Drop for Scrollback {
    fn drop(&mut self) {
        self.leave_budget();
        if self.charge() >= RETURN_FROM {
            self.pages = VecDeque::new();
            self.rows = VecDeque::new();
            return_freed_memory();
        }
    }
}

/// A closed tab's history from this size on is worth asking the allocator to give back.
const RETURN_FROM: usize = 1 << 20;
/// So is this much less history in an open one. Output that only replaces rows never gets here.
const RETURN_FALL: usize = 4 << 20;

/// glibc gives memory back only from the end of its heap, so one small allocation made after a long history kept all of
/// it in the process when the history went. Other allocators return what is free by themselves.
fn return_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim takes the allocator's own locks and touches free memory only.
    unsafe {
        libc::malloc_trim(0);
    }
}

impl Scrollback {
    pub fn new(max_rows: usize, max_bytes: usize, budget: Option<Arc<Budget>>) -> Scrollback {
        let budget = budget.map(|b| {
            let id = b.join();
            (b, id)
        });
        Scrollback {
            pages: VecDeque::new(),
            layout: Layout::default(),
            paged: 0,
            paged_bytes: 0,
            totals: Vec::new(),
            rows: VecDeque::new(),
            bytes: 0,
            rows_spare: 0,
            high: 0,
            max_rows,
            max_bytes,
            evicted: 0,
            budget,
            budget_evicted: 0,
            spare: None,
            spare_runs: Vec::new(),
            #[cfg(test)]
            push_allocs: 0,
        }
    }

    // Leave the unfinished logical line in the ring. Resizing it together
    // with row zero is necessary for cursor placement and wide-cell cuts.
    pub(crate) fn take_open_line(&mut self) -> Vec<SbRow> {
        let mut prefix = Vec::new();
        while self.rows.back().is_some_and(|r| r.wrapped() && !fixed(r)) {
            prefix.push(self.pop_back().unwrap());
        }
        prefix.reverse();
        prefix
    }

    fn seal(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        let id = self.pages.back().map_or(0, |p| p.id + 1);
        let mut page = Page {
            id,
            original: Size {
                rows: self.rows.len(),
                bytes: self.rows.iter().map(SbRow::bytes).sum(),
            },
            spare: AtomicUsize::new(std::mem::take(&mut self.rows_spare)),
            epoch: self.layout.epoch,
            pending: Mutex::new(std::mem::take(&mut self.rows)),
            ..Default::default()
        };
        page.index(self.layout.widths);
        if page.trim_end {
            self.layout
                .visited
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id);
        }
        self.layout.ends.take();
        self.paged += page.original.rows;
        self.paged_bytes += page.original.bytes;
        *self.layout.resident.get_mut() += page.stored_bytes(&self.layout);
        page.account(&mut self.totals, true);
        self.pages.push_back(page);
    }

    pub(crate) fn reflow(&mut self, cols: usize, widths: Widths) {
        self.layout.widths = widths;
        self.seal();
        // An eviction can leave a partial page at the front. Re-index just
        // that page once, even after many intervening pushes.
        let first = self.pages.front().map_or(0, |p| p.id);
        for id in std::mem::take(
            self.layout
                .visited
                .get_mut()
                .unwrap_or_else(|e| e.into_inner()),
        ) {
            let page = &mut self.pages[id - first];
            if page.dirty {
                page.account(&mut self.totals, false);
                page.index(widths);
                page.account(&mut self.totals, true);
                page.dirty = false;
            }
            if page.ready.get().is_some() {
                page.original = page.size(&self.layout);
            }
            page.invalidate();
            if page.trim_end {
                page.account(&mut self.totals, false);
                let rows = page.pending.get_mut().unwrap_or_else(|e| e.into_inner());
                let mut out = VecDeque::new();
                while !rows.is_empty() {
                    let n = line_len(rows.iter());
                    wrap_history(rows.drain(..n), cols, widths, &mut out);
                    trim_last(out.back_mut().unwrap());
                }
                out.iter_mut().for_each(SbRow::release_spare);
                *self.layout.resident.get_mut() -=
                    page.original.bytes + std::mem::take(page.spare.get_mut());
                page.original = Size {
                    rows: out.len(),
                    bytes: out.iter().map(SbRow::bytes).sum(),
                };
                *self.layout.resident.get_mut() += page.original.bytes;
                page.epoch = self.layout.epoch + 1;
                *rows = out;
                page.index(widths);
                page.account(&mut self.totals, true);
                if page.trim_end {
                    self.layout
                        .visited
                        .get_mut()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(id);
                }
            }
        }
        self.layout.epoch += 1;
        self.layout.cols = cols;
        self.layout.ends.take();
        let size = self.totals.get(cols).copied().unwrap_or_default();
        self.paged = size.rows;
        self.paged_bytes = size.bytes;
        self.bytes = size.bytes;
    }

    fn detach(&mut self, page: &Page) {
        self.layout.ends.take();
        self.layout
            .visited
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&page.id);
        page.account(&mut self.totals, false);
        self.paged -= page.size(&self.layout).rows;
        self.paged_bytes -= page.size(&self.layout).bytes;
        *self.layout.resident.get_mut() -= page.stored_bytes(&self.layout);
    }

    pub(crate) fn trim(&mut self) -> usize {
        let mut gone = 0;
        while let Some(page) = self.pages.front() {
            let size = page.size(&self.layout);
            if self.len() - size.rows < self.max_rows && self.bytes - size.bytes < self.max_bytes {
                break;
            }
            let page = self.pages.pop_front().unwrap();
            self.detach(&page);
            self.bytes -= size.bytes;
            self.evicted += size.rows as u64;
            gone += size.rows;
        }
        while (self.len() > self.max_rows || self.bytes > self.max_bytes) && self.pop_front() {
            gone += 1;
        }
        gone + self.report()
    }

    fn remove_first(&mut self) -> Option<SbRow> {
        let Some(page) = self.pages.front_mut() else {
            let r = self.rows.pop_front()?;
            self.rows_spare -= r.spare();
            return Some(r);
        };
        self.layout.ends.take();
        page.rows(&self.layout);
        let r = page.ready.get_mut().unwrap().pop_front()?;
        let size = page.size(&self.layout);
        if size.rows == 1 {
            let page = self.pages.pop_front().unwrap();
            self.detach(&page);
        } else {
            self.paged -= 1;
            self.paged_bytes -= r.bytes();
            *self.layout.resident.get_mut() -= r.bytes() + r.spare();
            *page.spare.get_mut() -= r.spare();
            page.original = Size {
                rows: size.rows - 1,
                bytes: size.bytes - r.bytes(),
            };
            page.epoch = self.layout.epoch;
            page.dirty = true;
        }
        Some(r)
    }

    fn restore_first(&mut self, row: SbRow) {
        if let Some(page) = self.pages.front_mut() {
            self.layout.ends.take();
            page.rows(&self.layout);
            self.paged += 1;
            self.paged_bytes += row.bytes();
            *self.layout.resident.get_mut() += row.bytes() + row.spare();
            *page.spare.get_mut() += row.spare();
            let size = page.size(&self.layout);
            page.original = Size {
                rows: size.rows + 1,
                bytes: size.bytes + row.bytes(),
            };
            page.epoch = self.layout.epoch;
            page.dirty = true;
            page.ready.get_mut().unwrap().push_front(row);
        } else {
            self.rows_spare += row.spare();
            self.rows.push_front(row);
        }
    }

    pub fn len(&self) -> usize {
        self.paged + self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pages.is_empty() && self.rows.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn first_abs(&self) -> u64 {
        self.evicted
    }

    pub fn get(&self, i: usize) -> Option<&SbRow> {
        let paged = self.paged;
        if i >= paged {
            return self.rows.get(i - paged);
        }

        let ends = self.layout.ends.get_or_init(|| {
            let mut end = 0;
            self.pages
                .iter()
                .map(|p| {
                    end += p.size(&self.layout).rows;
                    end
                })
                .collect()
        });
        let page = ends.partition_point(|&end| end <= i);
        let start = if page == 0 { 0 } else { ends[page - 1] };
        self.page_rows(&self.pages[page]).get(i - start)
    }

    // The first reader after a resize replaces the old buffers. This
    // changes the shared charge even when no more output ever arrives.
    fn page_rows<'a>(&self, page: &'a Page) -> &'a VecDeque<SbRow> {
        if let Some(rows) = page.ready.get() {
            return rows;
        }
        let rows = page.rows(&self.layout);
        self.update_charge();
        rows
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &SbRow> {
        self.pages
            .iter()
            .flat_map(|p| self.page_rows(p))
            .chain(self.rows.iter())
    }

    fn save_spare(&mut self, mut r: SbRow) {
        r.runs.discard_layout();
        // Release any Link Arcs before parking the row shell in `spare`.
        match &mut r.runs {
            Runs::One(run) => run.link = None,
            Runs::Many(v) | Runs::WithLayout { runs: v, .. } => {
                if v.capacity() > RECYCLE_RUNS_CAP_MAX {
                    *v = Vec::new();
                } else {
                    v.clear();
                }
            }
        }
        r.text.clear();
        if r.text.capacity() > RECYCLE_TEXT_CAP_MAX {
            r.text = String::new();
        }
        let replace = self
            .spare
            .as_ref()
            .is_none_or(|s| r.text.capacity() > s.text.capacity());
        if replace {
            if let Some(old) = self.spare.replace(r)
                && let Runs::Many(v) = old.runs
            {
                stash_runs(v, &mut self.spare_runs);
            }
        } else if let Runs::Many(v) = r.runs {
            stash_runs(v, &mut self.spare_runs);
        }
    }

    fn pop_front_row(&mut self) -> Option<SbRow> {
        let r = self.remove_first()?;
        self.bytes -= r.bytes();
        self.evicted += 1;
        Some(r)
    }

    fn pop_front(&mut self) -> bool {
        match self.pop_front_row() {
            Some(r) => {
                self.save_spare(r);
                true
            }
            None => false,
        }
    }

    /// Adds a row at the bottom; the oldest go past the caps. Answers how many rows went.
    pub fn push(&mut self, row: SbRow) -> usize {
        if self.max_rows == 0 {
            self.evicted += 1;
            return 1 + self.report();
        }
        let mut gone = 0;
        while self.len() >= self.max_rows && self.pop_front() {
            gone += 1;
        }
        self.bytes += row.bytes();
        self.rows_spare += row.spare();
        self.rows.push_back(row);
        while (self.len() > self.max_rows || self.bytes > self.max_bytes) && self.pop_front() {
            gone += 1;
        }
        gone + self.report()
    }

    pub(crate) fn push_reversible(&mut self, row: SbRow) -> (usize, ScrollUndo) {
        let mut displaced = Vec::new();
        let incoming = row.bytes();
        while !self.is_empty()
            && (self.len() >= self.max_rows || self.bytes.saturating_add(incoming) > self.max_bytes)
        {
            let old = self.remove_first().unwrap();
            self.bytes -= old.bytes();
            self.evicted += 1;
            displaced.push(old);
        }
        let first_remaining = self.evicted;
        let gone = displaced.len() + self.push(row);
        (
            gone,
            ScrollUndo {
                displaced,
                first_remaining,
            },
        )
    }

    /// Take the provisional row back.
    /// Shared-budget evictions may have taken additional history between input chunks.
    pub(crate) fn rollback(&mut self, undo: ScrollUndo) -> i64 {
        let before = self.evicted;
        if self.pop_back().is_none() {
            // The cap also removed the provisional row. It now belongs to the screen again.
            self.evicted -= 1;
        }
        if self.evicted == undo.first_remaining {
            for row in undo.displaced.into_iter().rev() {
                self.bytes += row.bytes();
                self.restore_first(row);
                self.evicted -= 1;
            }
        }
        self.report();
        self.evicted as i64 - before as i64
    }

    /// Compacts a screen row directly into the scrollback, reusing an evicted row's storage when
    /// at capacity so steady-state scrolling allocates nothing per line. Answers how many rows went.
    pub fn push_compact(&mut self, row: &Row, n: usize, t: &Tables) -> usize {
        if self.max_rows == 0 {
            self.evicted += 1;
            return 1 + self.report();
        }
        let mut gone = 0;
        let mut recycled: Option<SbRow> = None;
        while self.len() >= self.max_rows {
            let Some(r) = self.pop_front_row() else {
                break;
            };
            gone += 1;
            if let Some(prev) = recycled.replace(r) {
                self.save_spare(prev);
            }
        }
        let recycled = recycled.or_else(|| self.spare.take());
        let mut slot = match recycled {
            Some(s) => s,
            None => {
                #[cfg(test)]
                {
                    self.push_allocs += 1;
                }
                SbRow::empty()
            }
        };
        #[cfg(test)]
        let text_before = (slot.text.as_ptr(), slot.text.capacity());
        #[cfg(test)]
        let runs_before = match &slot.runs {
            Runs::Many(v) if v.capacity() > 0 && v.capacity() <= RECYCLE_RUNS_CAP_MAX => {
                (v.as_ptr(), v.capacity())
            }
            _ => (self.spare_runs.as_ptr(), self.spare_runs.capacity()),
        };
        compact_within_into(row, n, t, &mut slot, &mut self.spare_runs);
        #[cfg(test)]
        {
            if slot.text.capacity() != text_before.1
                || (text_before.1 > 0 && slot.text.as_ptr() != text_before.0)
            {
                self.push_allocs += 1;
            }
            if let Runs::Many(v) = &slot.runs
                && v.capacity() > 0
                && (v.capacity() != runs_before.1 || v.as_ptr() != runs_before.0)
            {
                self.push_allocs += 1;
            }
        }
        self.layout.widths = t.widths;
        self.bytes += slot.bytes();
        self.rows_spare += slot.spare();
        #[cfg(test)]
        let deque_cap_before = self.rows.capacity();
        self.rows.push_back(slot);
        #[cfg(test)]
        if self.rows.capacity() != deque_cap_before {
            self.push_allocs += 1;
        }
        while (self.len() > self.max_rows || self.bytes > self.max_bytes) && self.pop_front() {
            gone += 1;
        }
        if self.rows.len() >= PAGE_ROWS && self.rows.back().is_some_and(|r| !r.wrapped()) {
            self.seal();
        }
        gone + self.report()
    }

    /// What the rows hold in memory, for the caps and the shared total: their contents ([`Scrollback::bytes`]), the
    /// room recycled buffers keep, and rows from before a resize that no reader has had rewrapped yet.
    pub fn charge(&self) -> usize {
        self.bytes - self.paged_bytes
            + self.rows_spare
            + self
                .paged_bytes
                .max(self.layout.resident.load(Ordering::Relaxed))
    }

    /// What finding the rows takes beside them. Outside the charge: it follows the number of rows, so the rows' cap
    /// bounds it.
    pub fn index_bytes(&self) -> usize {
        self.pages.capacity() * std::mem::size_of::<Page>()
            + self.pages.iter().map(Page::index_bytes).sum::<usize>()
            + self.totals.capacity() * std::mem::size_of::<Size>()
            + (self.rows.capacity() - self.rows.len()) * std::mem::size_of::<SbRow>()
    }

    /// The counters against the buffers themselves, each row visited where it is kept.
    #[cfg(test)]
    pub(crate) fn check_charge(&self) {
        let held =
            |rows: &VecDeque<SbRow>| -> usize { rows.iter().map(|r| r.bytes() + r.spare()).sum() };
        let paged: usize = self
            .pages
            .iter()
            .map(|p| match p.ready.get() {
                Some(ready) => held(ready),
                None => held(&p.pending.lock().unwrap()),
            })
            .sum();
        assert_eq!(self.layout.resident.load(Ordering::Relaxed), paged, "pages");
        assert_eq!(
            self.bytes - self.paged_bytes + self.rows_spare,
            held(&self.rows),
            "unpaged rows"
        );
        assert!(self.charge() >= paged + held(&self.rows));
        assert!(self.charge() <= self.max_bytes);
    }

    // After widening, old narrow rows can occupy more space than their
    // replacements, and recycled rows keep some room. Reclaim both before
    // allowing new output to exceed a byte cap, without discarding any
    // still-reachable rows. The newest row is first: at the cap it is the one
    // that brought its room along.
    fn reclaim(&mut self, limit: usize) {
        if self.charge() <= limit {
            return;
        }
        for i in (0..self.rows.len()).rev() {
            if self.rows_spare == 0 {
                break;
            }
            self.rows_spare -= self.rows[i].spare();
            self.rows[i].release_spare();
            if self.charge() <= limit {
                return;
            }
        }
        for i in 0..self.pages.len() {
            let page = &mut self.pages[i];
            if page.stored_bytes(&self.layout) > page.size(&self.layout).bytes {
                page.release(&self.layout);
                if self.charge() <= limit {
                    break;
                }
            }
        }
    }

    fn report(&mut self) -> usize {
        let gone = self.settle_charge();
        self.return_after_a_fall();
        gone
    }

    fn return_after_a_fall(&mut self) {
        let charge = self.charge();
        self.high = self.high.max(charge);
        if self.high - charge >= RETURN_FALL {
            self.high = charge;
            return_freed_memory();
        }
    }

    fn settle_charge(&mut self) -> usize {
        self.reclaim(self.max_bytes);
        let Some((b, id)) = self.budget.clone() else {
            return 0;
        };
        let held = self.charge();
        let over = b.report(id, held);
        if over == 0 {
            return 0;
        }
        // The largest pays all of the excess now. Giving back its room can leave it smaller than a tab that has
        // already had its turn; stopping there would leave the total over until the window's next round.
        self.reclaim(held.saturating_sub(over));
        let mut gone = 0;
        while self.charge() > held.saturating_sub(over) && self.pop_front() {
            gone += 1;
        }
        self.budget_evicted += gone as u64;
        b.report(id, self.charge());
        gone
    }

    pub(crate) fn leave_budget(&mut self) {
        if let Some((b, id)) = self.budget.take() {
            b.leave(id);
        }
    }

    fn update_charge(&self) {
        if let Some((b, id)) = &self.budget {
            b.report(*id, self.charge());
        }
    }

    /// Peeking may materialize a resized page and release some of its charge.
    pub(crate) fn budget_front(&self) -> Option<u64> {
        let row = match self.pages.front() {
            Some(page) => self.page_rows(page).front(),
            None => self.rows.front(),
        };
        row.map(|r| r.time)
    }

    pub(crate) fn evict_oldest(&mut self) -> bool {
        if !self
            .budget
            .as_ref()
            .is_some_and(|(b, _)| b.window_managed && b.excess() > 0)
            || !self.pop_front()
        {
            return false;
        }
        self.budget_evicted += 1;
        self.update_charge();
        self.return_after_a_fall();
        true
    }

    /// Refresh the charge, including any pages read since the last output.
    pub fn apply_budget(&mut self) -> usize {
        self.report()
    }

    /// Takes the last row back (a taller Linux screen pulls rows back).
    pub fn pop_back(&mut self) -> Option<SbRow> {
        if self.rows.is_empty() {
            let page = self.pages.pop_back()?;
            self.detach(&page);
            self.rows = page.into_rows(&self.layout);
            self.rows_spare = self.rows.iter().map(SbRow::spare).sum();
        }
        let r = self.rows.pop_back()?;
        self.rows_spare -= r.spare();
        self.bytes -= r.bytes();
        self.update_charge();
        Some(r)
    }

    /// Takes every row out (a reflow), keeping the count of those let go before.
    pub fn take_all(&mut self) -> Vec<SbRow> {
        self.bytes = 0;
        let mut rows = Vec::with_capacity(self.len());
        while let Some(page) = self.pages.pop_front() {
            self.detach(&page);
            rows.extend(page.into_rows(&self.layout));
        }
        rows.extend(self.rows.drain(..));
        self.rows_spare = 0;
        self.update_charge();
        rows
    }

    /// ED 3: every row let go.
    pub fn clear(&mut self) {
        while self.pop_front() {}
        if let Some((b, id)) = &self.budget {
            b.report(*id, 0);
        }
        self.return_after_a_fall();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str) -> SbRow {
        SbRow {
            text: text.into(),
            runs: vec![StyleRun {
                cells: text.chars().count() as u16,
                fg: Color::DEFAULT,
                bg: Color::DEFAULT,
                flags: 0,
                ul: Color::DEFAULT,
                link: None,
            }]
            .into(),
            flags: 0,
            time: 0,
        }
    }

    #[test]
    fn reading_a_resized_history_page_updates_its_shared_charge() {
        use crate::{Config, Term};
        let budget = Budget::for_tabs(TOTAL_MAX);
        let mut term = Term::new(Config {
            cols: 5,
            rows: 4,
            budget: Some(budget.clone()),
            ..Default::default()
        });
        term.advance("abcdefghijklmno\r\n".repeat(300).as_bytes());
        term.resize(80, 4);
        let sb = term.scrollback();
        assert_eq!(budget.total(), sb.charge());
        let before = sb.charge();
        sb.get(0).unwrap();
        assert!(sb.charge() < before);
        assert_eq!(budget.total(), sb.charge());
        assert_eq!(sb.iter().count(), sb.len());
        assert_eq!(budget.total(), sb.charge());
    }

    #[test]
    fn removing_rows_for_screen_growth_or_reflow_releases_the_charge_immediately() {
        let b = Budget::new(1 << 20);
        let mut sb = Scrollback::new(10, usize::MAX, Some(b.clone()));
        for text in ["one", "two"] {
            sb.push(row(text));
        }
        sb.pop_back().unwrap();
        assert_eq!(b.total(), sb.charge());
        sb.take_all();
        assert_eq!(b.total(), 0);
    }

    #[test]
    fn rows_cap_lets_the_oldest_go() {
        let mut sb = Scrollback::new(3, usize::MAX, None);
        for i in 0..5 {
            sb.push(row(&format!("r{i}")));
        }
        assert_eq!(sb.len(), 3);
        assert_eq!(&*sb.get(0).unwrap().text, "r2");
        assert_eq!(sb.first_abs(), 2);
    }

    #[test]
    fn narrowing_a_wrap_restores_history_and_budget() {
        for max_bytes in [row("a").bytes(), usize::MAX] {
            let budget = Budget::new(1 << 20);
            let mut sb = Scrollback::new(1, max_bytes, Some(budget.clone()));
            let old = row("a");
            let initial_bytes = old.bytes();
            sb.push(old);

            let (gone, undo) = sb.push_reversible(row("longer"));
            assert_eq!(sb.rollback(undo), -(gone as i64));
            let restored = sb.get(0).unwrap();
            assert_eq!(restored.text, "a");
            assert_eq!(sb.first_abs(), 0);
            assert_eq!(sb.bytes(), initial_bytes);
            assert_eq!(budget.total(), initial_bytes);
        }
    }

    #[test]
    fn bytes_cap_lets_the_oldest_go() {
        let one = row("x").bytes();
        let mut sb = Scrollback::new(usize::MAX, one * 2, None);
        for _ in 0..4 {
            sb.push(row("x"));
        }
        assert_eq!(sb.len(), 2);
        assert!(sb.bytes() <= one * 2);
    }

    /// The total over all tabs: the largest scrollback lets its oldest rows go, the others keep theirs.
    #[test]
    fn the_total_takes_from_the_largest() {
        let one = row("x").bytes();
        let b = Budget::new(one * 10);
        let mut big = Scrollback::new(usize::MAX, usize::MAX, Some(b.clone()));
        let mut small = Scrollback::new(usize::MAX, usize::MAX, Some(b.clone()));
        for _ in 0..8 {
            big.push(row("x"));
        }
        for _ in 0..2 {
            small.push(row("x"));
        }
        assert_eq!(b.total(), one * 10);
        // the small one goes over the total: the big one is asked, the small keeps its rows
        small.push(row("x"));
        assert_eq!(small.len(), 3);
        assert_eq!(big.apply_budget(), 1);
        assert_eq!(big.len(), 7);
        assert_eq!(b.total(), one * 10);
        assert_eq!(big.budget_evicted, 1);
        // the big one going over lets its own go at once
        big.push(row("x"));
        assert_eq!(big.len(), 7);
        drop(big);
        assert_eq!(b.total(), one * 3);
    }

    /// A tab asked for nothing keeps its rows: the excess it was the largest for went away with another tab.
    #[test]
    fn an_excess_that_is_gone_takes_nothing() {
        let one = row("x").bytes();
        let b = Budget::new(one * 10);
        let mut tabs: Vec<_> = (0..3)
            .map(|_| Scrollback::new(usize::MAX, usize::MAX, Some(b.clone())))
            .collect();
        for (i, n) in [(0, 6), (1, 4), (2, 3)] {
            for _ in 0..n {
                tabs[i].push(row("x"));
            }
        }
        assert_eq!(b.total(), one * 13, "over while the largest is quiet");
        tabs.pop();
        assert_eq!(tabs[0].apply_budget(), 0);
        assert_eq!(tabs[0].len(), 6);
    }

    /// Giving back its room leaves the largest tab smaller than one that had its turn before it in the round.
    #[test]
    fn one_round_brings_the_total_under_the_cap() {
        let one = row("x").bytes();
        let b = Budget::new(one * 10);
        let mut first = Scrollback::new(usize::MAX, usize::MAX, Some(b.clone()));
        let mut roomy = Scrollback::new(usize::MAX, usize::MAX, Some(b.clone()));
        for _ in 0..4 {
            let mut r = row("x");
            r.text.reserve_exact(one);
            roomy.push(r);
        }
        for _ in 0..7 {
            first.push(row("x"));
        }
        assert!(b.total() > one * 14 && roomy.charge() > first.charge());
        assert_eq!(first.apply_budget(), 0);
        roomy.apply_budget();
        assert!(b.total() <= one * 10, "{} rows' worth", b.total() / one);
        assert_eq!(first.len(), 7);
    }

    #[test]
    fn push_compact_at_capacity_reuses_storage_without_allocations() {
        let mut clusters = Clusters::default();
        let mut extras = Extras::default();
        let mut links = Links::default();
        let t = Tables {
            widths: Widths::default(),
            clusters: &mut clusters,
            extras: &mut extras,
            links: &mut links,
        };
        let cap = 16;
        let mut sb = Scrollback::new(cap, usize::MAX, None);
        let make_row = |s: &str| {
            let mut r = Row::new(80);
            for (i, b) in s.bytes().enumerate() {
                r.cells[i].ch = b as u32;
            }
            r
        };
        // Fill the ring to capacity with 60-byte ASCII rows.
        for i in 0..cap {
            let text = format!("init-{i:04}-{}", "a".repeat(50));
            let r = make_row(&text);
            assert_eq!(sb.push_compact(&r, text.len(), &t), 0);
        }
        assert_eq!(sb.len(), cap);
        let ptrs: std::collections::HashSet<usize> =
            sb.iter().map(|r| r.text.as_ptr() as usize).collect();
        let allocs_before = sb.push_allocs;
        // Push N more lines of <= 60 bytes: every slot reuses its evicted buffer (zero allocations).
        let n = 200;
        for i in 0..n {
            let pad = 20 + (i % 30);
            let text = format!("line-{i:04}-{}", "b".repeat(pad));
            let r = make_row(&text);
            assert_eq!(sb.push_compact(&r, text.len(), &t), 1);
        }
        assert_eq!(
            sb.push_allocs,
            allocs_before,
            "scrollback at capacity allocated {} times across {n} pushes",
            sb.push_allocs - allocs_before
        );
        assert_eq!(sb.len(), cap);
        assert_eq!(sb.first_abs(), n as u64);
        for (idx, row) in sb.iter().enumerate() {
            assert!(
                ptrs.contains(&(row.text.as_ptr() as usize)),
                "row {idx} did not reuse one of the ring's existing text buffers"
            );
            let line_no = n - cap + idx;
            let pad = 20 + (line_no % 30);
            let expected = format!("line-{line_no:04}-{}", "b".repeat(pad));
            assert_eq!(row.text, expected);
        }
    }
}
