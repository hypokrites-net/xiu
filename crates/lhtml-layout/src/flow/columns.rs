//! Cuts what was laid out in one column into the columns of a multi-column container
//! (css-break-3 §3 to §5, css-multicol-1 §6 and §7).
//!
//! [`Walk::read`] turns every box and line of the single column into a [`Piece`] with its extent
//! there. [`Walk::place`] then gives each a place on one long axis on which the columns stand one
//! after another: a piece that may not be cut and does not fit moves on to the next column, and
//! what follows it in the same flow moves with it, while a float or the items beside it stay. A
//! box may be cut wherever a column ends between its pieces, or anywhere when it holds none.
//! [`Walk::cut`] makes the slices.
//!
//! A spanner ends a row of columns, and the next row starts after it. The rows are solved in
//! turn. The one before a spanner is balanced.
//!
//! All coordinates are logical: x runs along the lines and y across them.

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use lhtml_css::ComputedValues;
use lhtml_css::properties::{
    BoxSizing, BreakBetween, BreakInside, Clear, ColumnSpan, ComputedCornerRadius, Display, FlexWrap, Float, Position,
    WritingMode,
};

use super::multicol::{Container, is_multicol};
use super::{BlockMeasurements, Budget, independent, resolve_max, resolve_size};
use crate::Rect;
use crate::fragment::{BoxFragment, Fragment, FragmentKind};
use crate::inline::is_placeholder_line;
use lhtml_dom::NodeId;

/// Heights that add up to a column's in rounded numbers fill it.
const NEAR: f64 = 0.01;
/// What there has to be at least of a box that can be cut anywhere, so that it has started.
const SLIVER: f64 = 0.04;
/// Columns in a row. The last one takes the rest.
const MAX_COLUMNS: f64 = 1000.;
/// Rows of columns, one more than the spanners. Later spanners stay blocks in a column.
const MAX_ROWS: usize = 200;
/// Between two rows on the long axis, so that no place belongs to both.
const ROW_SPACE: f64 = 1.;
/// Containers in containers. One further in is not cut.
const MAX_DEPTH: usize = 4;
/// How many pieces may be placed in a document to find its heights, and how many more for each that
/// it has. After that they are only estimated.
const WORK: i64 = 250_000;
const WORK_EACH: i64 = 100;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// Where a positioned box would stand. It takes no room.
    Mark,
    /// Never cut: a line, an image, a scroll container, a block with other axes.
    Whole,
    /// Blocks or lines one after another, or nothing.
    Flow,
    /// The items of a flex or grid container. Those above one another follow each other; `lanes`
    /// says that only items which share room along the lines do.
    Items { lanes: bool },
    /// `column-span: all`.
    Spanner,
    /// Another multi-column container in this one, the one with this index in [`Walk::inner`]. Its
    /// columns end where the columns around it do, and go on in the next of those.
    Columns(usize),
}

#[derive(Debug)]
struct Piece {
    kind: Kind,
    /// The border box in the single column, or the line.
    top: f64,
    bottom: f64,
    left: f64,
    right: f64,
    /// Border and padding at both ends of the block axis.
    edges: (f64, f64),
    margins: (f64, f64),
    /// It clips what goes on below it, and what is around it does from here on.
    clips: bool,
    clipped: f64,
    /// The box keeps its own height, whatever happens to its contents.
    fixed: bool,
    /// The least its border box takes, from `min-height`, or nothing.
    least: f64,
    /// The most its border box may take, from `max-height`.
    cap: f64,
    /// An absolutely positioned box, with the piece of its containing block unless that is a line,
    /// and whether it stands where it would be in the flow, or from the end of that block.
    out: Option<Out>,
    /// It is in such a box.
    beside: bool,
    /// The element of a multi-column container, and its edges along the lines.
    columns: Option<NodeId>,
    sides: f64,
    /// The element of a positioned box.
    node: Option<NodeId>,
    float: Float,
    clear: Clear,
    /// Floats inside it end inside it.
    root: bool,
    /// Whether a column break is forced or avoided at either end, by it or by what it starts or
    /// ends with.
    before: BreakBetween,
    after: BreakBetween,
    avoids: bool,
    /// How many lines stay together before and after a break among its lines.
    lines: (usize, usize),
    /// One for each fragment in it.
    parts: Rc<[usize]>,
    is_line: bool,
    /// The edges that end after it, when it is the last in the boxes around it: they stay with it.
    tail: f64,
    /// The least that has to stand in the column where it starts, for the current column height,
    /// alone and with what may not be parted from it.
    lead: Need,
    chain: Need,
    /// What the next piece has to give up to stay with it.
    given: Given,
    /// Its place on the long axis, and the start of the first column it may be in: a negative
    /// margin after a break does not lead back.
    start: f64,
    end: f64,
    base: f64,
    /// How far it goes on below the ends of columns, with something in it that is never cut.
    over: Vec<(Place, f64)>,
}

#[derive(Clone, Copy, Debug)]
struct Out {
    around: Option<usize>,
    in_flow: bool,
    from_end: bool,
}

/// What has to stay together. Where a column is too short for all of it, `orphans` and `widows`
/// are given up first, and then `avoid` (css-break-3 §4.4).
#[derive(Clone, Copy, Default, Debug)]
struct Need {
    /// With every rule kept.
    strict: f64,
    /// Without `orphans` and `widows`.
    loose: f64,
    /// Without `avoid` as well.
    bare: f64,
}

/// How many kinds of rules are given up: 0, 1 or 2.
type Given = usize;

impl Need {
    fn both(size: f64) -> Self {
        Self {
            strict: size,
            loose: size,
            bare: size,
        }
    }

    fn at(self, given: Given) -> f64 {
        [self.strict, self.loose, self.bare][given]
    }

    /// The need of a piece and the next with it, where they may not be parted in a column of this
    /// height, and what the next one has to give up for that. Lines give up no more than `orphans`
    /// and `widows`.
    fn with(self, chain: Self, lines: bool, height: f64) -> (Self, Given) {
        let given = (0..3).find(|&given| chain.at(given) <= height + NEAR);
        let need = |level: Given| match given {
            Some(given) if !lines => chain.at(level.max(given)),
            Some(0) if level == 0 => chain.strict,
            _ => self.at(level),
        };
        let both = Self {
            strict: need(0),
            loose: need(1),
            bare: need(2),
        };
        let most = if lines { 1 } else { 2 };
        (both, given.unwrap_or_default().min(most))
    }

    fn map(self, f: impl Fn(f64) -> f64) -> Self {
        Self {
            strict: f(self.strict),
            loose: f(self.loose),
            bare: f(self.bare),
        }
    }

    fn max(self, other: Self) -> Self {
        Self {
            strict: self.strict.max(other.strict),
            loose: self.loose.max(other.loose),
            bare: self.bare.max(other.bare),
        }
    }
}

/// One row of columns.
#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    /// On the long axis: its start, and where its contents stopped for a spanner.
    start: f64,
    stop: f64,
    /// The height of its columns, and how much of it the container shows when that is less.
    height: f64,
    shown: Option<f64>,
    /// How many columns its contents reach.
    pub columns: usize,
    /// Its top in the container.
    pub y: f64,
    /// The column from which on lines need no company: what comes after it is not shown.
    unmatched: usize,
    /// The lines of its columns, when they wrap.
    wrap: Option<Wrap>,
}

/// Where lines of columns can stand (css-multicol-2 §3.5): one under another with a gap between
/// them, counted from the top of the container.
#[derive(Clone, Copy, Debug)]
pub(super) struct Tracks {
    pub height: f64,
    pub gap: f64,
}

impl Tracks {
    /// The track in which something this high can stand at `y` or the first one below, and where.
    fn place(self, y: f64, size: f64) -> (f64, f64) {
        let step = self.height + self.gap;
        let track = if step > 0. { ((y + NEAR) / step).floor() } else { 0. };
        let into = (y - track * step).max(0.);
        if into > NEAR && into + size > self.height + NEAR {
            (track + 1., (track + 1.) * step)
        } else {
            (track, y.max(track * step))
        }
    }
}

impl Tracks {
    /// Where something stands below a gap. A gap at a break is dropped.
    fn under(self, y: f64, gap: f64, size: f64) -> f64 {
        let (track, top) = self.place(y, NEAR * 2.);
        let start = track * (self.height + self.gap);
        if track > 0. && top <= start + NEAR {
            return top;
        }
        let (next, at) = self.place(top + gap, size);
        if next > track {
            next * (self.height + self.gap)
        } else {
            at
        }
    }
}

/// The lines of a row of columns.
#[derive(Clone, Copy, Debug)]
struct Wrap {
    tracks: Tracks,
    /// The tracks are the columns of a container around this one.
    nested: bool,
    /// The track of the first line, and the columns in a line.
    track: f64,
    columns: usize,
    /// The heights of the first line, of the others, and of the last with its index.
    first: f64,
    last: Option<(usize, f64)>,
    /// The line in which a container of a certain height ends, and how far down.
    end: Option<(usize, f64)>,
    /// Whether columns that do not fit in the last line go on beside it.
    stop: bool,
}

impl Wrap {
    fn height(&self, line: usize) -> f64 {
        match self.last {
            Some((last, height)) if line >= last => height,
            _ if line == 0 => self.first,
            _ => self.tracks.height.max(1.),
        }
    }

    /// Where a line starts on the long axis, from the start of the row.
    fn start(&self, line: usize) -> f64 {
        let columns = self.columns as f64;
        let full = line.min(self.last.map_or(usize::MAX, |last| last.0));
        let before = match full {
            0 => 0.,
            _ => self.first + (full - 1) as f64 * self.tracks.height.max(1.),
        };
        (before + (line - full) as f64 * self.height(line)) * columns
    }

    /// The line at a place on the long axis.
    fn at(&self, s: f64) -> usize {
        if s + NEAR < self.start(1) || self.stop && self.last.is_some_and(|last| last.0 == 0) {
            return 0;
        }
        if self.stop
            && let Some((last, _)) = self.last
            && s + NEAR >= self.start(last)
        {
            return last;
        }
        let after = |line: usize| {
            let size = self.height(line) * self.columns as f64;
            line + ((s + NEAR - self.start(line)) / size).floor().clamp(0., MAX_COLUMNS) as usize
        };
        match self.last {
            Some((last, _)) if s + NEAR >= self.start(last.max(1)) => after(last.max(1)),
            _ => after(1),
        }
    }
}

/// What the pieces in a box have around them.
#[derive(Clone, Copy)]
struct Inside {
    /// Whether a spanner here spans the columns.
    spans: bool,
    /// The containing blocks of absolutely positioned and of fixed boxes.
    around: [Option<usize>; 2],
    /// [`Piece::beside`]
    beside: bool,
    /// Where that is clipped in the single column.
    clipped: f64,
    /// What percentages of the block size are of.
    basis: Option<f32>,
    /// Whether the lines or rows of a flex or grid container grow with the items in them.
    grows: bool,
}

impl Default for Inside {
    fn default() -> Self {
        Self {
            spans: true,
            around: [None; 2],
            beside: false,
            clipped: f64::INFINITY,
            basis: None,
            grows: false,
        }
    }
}

impl Row {
    fn empty(self) -> Self {
        Self {
            stop: f64::INFINITY,
            columns: 0,
            ..self
        }
    }
}

impl Row {
    /// The line of a column and its place in it.
    pub fn line(&self, column: usize) -> (usize, usize) {
        match self.wrap {
            Some(wrap) => {
                let line = column / wrap.columns;
                let line = if wrap.stop {
                    line.min(wrap.last.map_or(line, |last| last.0))
                } else {
                    line
                };
                (line, column - line * wrap.columns)
            }
            None => (0, column),
        }
    }

    pub fn wraps(&self) -> bool {
        self.wrap.is_some()
    }

    /// Whether there is room between its lines.
    pub fn has_gaps(&self) -> bool {
        self.wrap.is_some_and(|wrap| wrap.tracks.gap > 0. || !wrap.nested)
    }

    /// How many lines so many columns fill.
    pub fn lines(&self, columns: usize) -> usize {
        if self.wrap.is_none() || columns == 0 {
            return 1;
        }
        self.line(columns - 1).0 + 1
    }

    pub fn columns_in(&self, line: usize, columns: usize) -> usize {
        let last = self.lines(columns) - 1;
        match self.wrap {
            _ if line > last => 0,
            Some(wrap) if line < last => wrap.columns,
            Some(wrap) => columns.saturating_sub(line * wrap.columns),
            None => columns,
        }
    }

    /// The top of a line in the container.
    pub fn top(&self, line: usize) -> f64 {
        match self.wrap {
            Some(wrap) if line > 0 => (wrap.track + line as f64) * (wrap.tracks.height + wrap.tracks.gap),
            _ => self.y,
        }
    }

    /// The height of a line, or with `full` of its track: at the end of the container it stays
    /// that high.
    pub fn height(&self, line: usize, full: bool) -> f64 {
        match self.wrap {
            Some(wrap) if full && !wrap.nested && line > 0 => wrap.tracks.height,
            Some(wrap) if full && !wrap.nested => {
                wrap.tracks.height - (self.y - wrap.track * (wrap.tracks.height + wrap.tracks.gap))
            }
            Some(wrap) if full && wrap.end.is_some() => Wrap { last: wrap.end, ..wrap }.height(line),
            Some(wrap) => {
                let last = line >= self.lines(self.columns) - 1;
                self.shown.filter(|_| last).unwrap_or(wrap.height(line))
            }
            None => self.shown.unwrap_or(self.height),
        }
    }

    /// Where its last line ends.
    pub fn bottom(&self, full: bool) -> f64 {
        if self.columns == 0 {
            return self.y;
        }
        let line = self.line(self.columns - 1).0;
        self.top(line) + self.height(line, full)
    }

    /// The start of a column on the long axis, and its height.
    fn column(&self, k: usize) -> (f64, f64) {
        match self.wrap {
            Some(wrap) => {
                let (line, column) = self.line(k);
                let height = wrap.height(line).max(NEAR * 10.);
                (self.start + wrap.start(line) + column as f64 * height, height)
            }
            None => {
                let height = self.height.max(NEAR * 10.);
                (self.start + k as f64 * height, height)
            }
        }
    }

    /// For a column in a first line that is lower than the next: where that starts, and its height.
    fn further(&self, column: usize) -> Option<(f64, f64)> {
        let wrap = self.wrap.filter(|wrap| wrap.last.is_none_or(|last| last.0 > 0))?;
        let height = wrap.height(1);
        let lower = self.line(column).0 == 0 && height > wrap.first + NEAR;
        lower.then(|| (self.start + wrap.start(1), height))
    }

    /// The column at a place on the long axis.
    fn at(&self, s: f64) -> usize {
        let from = s - self.start;
        let k = match self.wrap {
            Some(wrap) => {
                let line = wrap.at(from);
                let column = ((from - wrap.start(line) + NEAR) / wrap.height(line).max(NEAR * 10.)).floor();
                let most = if wrap.stop && wrap.last.is_some_and(|last| last.0 == line) {
                    MAX_COLUMNS
                } else {
                    wrap.columns as f64 - 1.
                };
                line as f64 * wrap.columns as f64 + column.clamp(0., most)
            }
            None => ((from + NEAR) / self.height.max(NEAR * 10.)).floor(),
        };
        k.clamp(0., MAX_COLUMNS - 1.) as usize
    }
}

/// How much of the columns is taken.
struct Taken {
    columns: Vec<usize>,
    reach: HashMap<Place, f64>,
    short: f64,
}

/// The walk met the spanner that ends the row it was looking at.
struct Stop;

/// A slice's row and column.
pub(super) type Place = (usize, usize);

/// Where a slice starts and ends in its column, unless the box is over before, and what is in it.
type Slice = (Option<(f64, f64)>, Vec<Fragment>);

/// How a row of columns gets its height.
#[derive(Clone, Copy)]
pub(super) struct Heights {
    /// The columns that fit side by side.
    pub columns: usize,
    /// The container's definite block size.
    pub definite: Option<f64>,
    /// That, or an upper bound of it.
    pub limit: Option<f64>,
    /// `column-fill: auto`.
    pub fill: bool,
    /// What does not fit in the columns is not shown.
    pub discard: bool,
    /// `column-height`
    pub height: Option<f64>,
    /// Columns that do not fit side by side go on under the others.
    pub tracks: Option<Tracks>,
    /// The height of the columns around the container, and where in one of them its contents
    /// start.
    pub around: Option<(f64, f64)>,
}

impl Heights {
    /// The lines that columns can go on in.
    fn lines(&self) -> Option<Tracks> {
        let around = self.around.map(|(height, _)| Tracks { height, gap: 0. });
        around.or(self.tracks)
    }
}

/// What the layout of the contents in a single column noted.
#[derive(Default)]
pub(crate) struct Noted {
    /// The multi-column containers among them.
    pub containers: HashMap<NodeId, Rc<Container>>,
    /// The flex and grid items without a height of their own that were given one. It is the least
    /// they have, and they grow with what is in them.
    pub stretched: Rc<HashSet<NodeId>>,
    /// How many more pieces may be placed, less [`WORK`].
    work: Rc<Cell<i64>>,
}

/// A container in the columns of another.
struct Inner {
    container: Rc<Container>,
    walk: Walk,
    /// [`Heights::around`] of the last time it was solved.
    solved: Option<(f64, f64)>,
}

pub(super) struct Walk {
    mode: WritingMode,
    stretched: Rc<HashSet<NodeId>>,
    pieces: Vec<Piece>,
    inner: Vec<Option<Inner>>,
    /// The spanners in order.
    spanners: Vec<usize>,
    /// In a container inside another, each as a container of one column, which the columns around
    /// cut.
    spanned: Vec<Inner>,
    pub rows: Vec<Row>,
    /// The row that ends the walk at its spanner.
    last: usize,
    /// [`Heights::discard`]
    discards: bool,
    /// The floats of the block formatting context, by [`float_end`] of their bottom in the single
    /// column: side, that bottom and how far it moved.
    floats: BTreeMap<i64, Vec<(Float, f64, f64)>>,
    /// The start of the column that the flow has come to.
    base: f64,
    /// The positioned boxes whose containing blocks, the keys, are not finished.
    waiting: HashMap<usize, Vec<usize>>,
    /// Where the last forced break led, and where the last thing went that did not fit.
    broke: f64,
    led: f64,
    /// The columns that forced breaks led to. Higher columns do not change what starts there.
    breaks: HashSet<Place>,
    /// [`Noted::work`]
    work: Rc<Cell<i64>>,
    /// How much higher the columns would have to be for something to change.
    short: f64,
    /// The same for the lines of columns before the last, which only a container around can grow.
    short_around: f64,
    /// [`Piece::over`] of what was placed last in the box at hand.
    over: Vec<(Place, f64)>,
    /// How far down each column is used. What a box holds counts before the box.
    reach: HashMap<Place, f64>,
    /// Where the walk to the row at hand can start.
    known: Option<Known>,
}

/// What a walk has come to at the last spanner among the blocks of the container itself.
struct Known {
    row: usize,
    /// Which part of the container the spanner is, and where the row after it starts.
    part: usize,
    start: f64,
    /// The rows before that, and what was found in them.
    rows: Vec<Row>,
    reach: HashMap<Place, f64>,
    waiting: HashMap<usize, Vec<usize>>,
    breaks: HashSet<Place>,
    short: (f64, f64),
}

impl Walk {
    pub fn new(container: &Container, noted: &Noted) -> Self {
        Self::deep(container, noted, 0, true)
    }

    fn deep(container: &Container, noted: &Noted, depth: usize, spans: bool) -> Self {
        let style = &container.style;
        let mut walk = Self {
            mode: style.writing_mode,
            stretched: noted.stretched.clone(),
            pieces: Vec::new(),
            inner: Vec::new(),
            spanners: Vec::new(),
            spanned: Vec::new(),
            rows: Vec::new(),
            last: 0,
            discards: false,
            floats: BTreeMap::new(),
            base: 0.,
            waiting: HashMap::new(),
            broke: 0.,
            led: 0.,
            breaks: HashSet::new(),
            work: noted.work.clone(),
            short: f64::INFINITY,
            short_around: f64::INFINITY,
            over: Vec::new(),
            reach: HashMap::new(),
            known: None,
        };
        walk.pieces.push(Piece {
            bottom: container.bottom.into(),
            root: true,
            lines: together(style),
            ..Piece::new(Kind::Flow)
        });
        let inside = Inside {
            spans,
            basis: container.definite,
            ..Default::default()
        };
        walk.read_parts(0, &container.children, (0., 0.), inside);
        // Each container inside is solved again wherever it comes to stand.
        let mut positioned = Vec::new();
        for piece in walk.pieces.iter_mut().filter(|_| depth < MAX_DEPTH) {
            if let Some(node) = piece.columns.take()
                && let Some(inner) = noted.containers.get(&node)
                && (inner.width() - (piece.right - piece.left)).abs() < 1. + piece.sides
            {
                // Those with their containing blocks inside it are its own.
                let own = |f: &&Fragment| stands_beside(f);
                let own: HashSet<NodeId> = inner.children.iter().filter(own).filter_map(node_of).collect();
                positioned.push((piece.parts.clone(), own));
                piece.kind = Kind::Columns(walk.inner.len());
                walk.inner.push(Some(Inner {
                    walk: Self::deep(inner, noted, depth + 1, true),
                    container: inner.clone(),
                    solved: None,
                }));
            }
        }
        for (parts, own) in positioned {
            for &part in parts.iter() {
                if walk.pieces[part].node.is_some_and(|node| own.contains(&node)) {
                    walk.pieces[part].out = None;
                }
            }
        }
        if (1..MAX_DEPTH).contains(&depth) {
            let mut boxes = Vec::new();
            spanners_in(&container.children, &walk, 0, &mut boxes);
            let whole = |mut spanner: BoxFragment| {
                let bounds = spanner.border_box();
                spanner.content.y -= bounds.y;
                let container = Container {
                    style: Arc::new(crate::box_tree::anonymous_style(style)),
                    children: vec![Fragment::Box(spanner)],
                    bottom: bounds.height,
                    columns: (1, container.width() as f32, 0.),
                    definite: None,
                    limit: None,
                };
                Inner {
                    walk: Self::deep(&container, noted, depth + 1, false),
                    container: Rc::new(container),
                    solved: None,
                }
            };
            walk.spanned = boxes.into_iter().map(whole).collect();
        }
        // The edges at the end of a box stay with the last thing in it.
        for at in 0..walk.pieces.len() {
            let piece = &walk.pieces[at];
            if piece.fixed || piece.kind != Kind::Flow {
                continue;
            }
            let (tail, end) = (piece.tail + piece.edges.1, piece.bottom - piece.edges.1);
            // but they are above what goes on below a `max-height`
            if let Some(&last) = piece.parts.iter().rfind(|&&i| walk.follows(i))
                && walk.pieces[last].bottom <= end + NEAR
            {
                walk.pieces[last].tail = tail;
            }
        }
        let more = WORK_EACH * walk.pieces.len() as i64;
        walk.work.set(walk.work.get() + more);
        walk
    }

    fn read_parts(&mut self, at: usize, children: &[Fragment], from: (f64, f64), inside: Inside) {
        let items = matches!(self.pieces[at].kind, Kind::Items { .. });
        let parts: Vec<usize> = children.iter().map(|f| self.read(f, from, items, inside)).collect();
        // CSS Fragmentation 3 §3.1: a break value at the start or the end of a box is its parent's.
        // Of a flex or grid container that is the first and the last row.
        let flow = || parts.iter().filter(|&&i| self.follows(i)).map(|&i| &self.pieces[i]);
        let (before, after) = if items {
            let top = flow().map(|p| p.top).fold(f64::INFINITY, f64::min);
            let last = flow().map(|p| p.top).fold(f64::NEG_INFINITY, f64::max);
            let row = |at: f64, value: fn(&Piece) -> BreakBetween| {
                let row = flow().filter(|p| (p.top - at).abs() < NEAR).map(value);
                row.fold(BreakBetween::Auto, joined)
            };
            (row(top, |p| p.before), row(last, |p| p.after))
        } else {
            let auto = BreakBetween::Auto;
            (
                flow().next().map_or(auto, |p| p.before),
                flow().next_back().map_or(auto, |p| p.after),
            )
        };
        // A break before the box keeps the margin that it shares with the first in it.
        let first = flow().next().map(|p| (p.top, p.margins.0));
        let piece = &mut self.pieces[at];
        if let Some((top, margin)) = first
            && !(items || piece.root)
            && piece.edges.0 == 0.
            && (top - piece.top).abs() < NEAR
        {
            let own = piece.margins.0;
            piece.margins.0 = own.max(margin).max(0.) + own.min(margin).min(0.);
        }
        piece.before = joined(piece.before, before);
        piece.after = joined(piece.after, after);
        piece.parts = parts.into();
    }

    /// Whether a piece is part of its parent's flow, and not beside it.
    fn follows(&self, i: usize) -> bool {
        let piece = &self.pieces[i];
        piece.kind != Kind::Mark && piece.float == Float::None && piece.out.is_none()
    }

    fn read(&mut self, f: &Fragment, (x, y): (f64, f64), item: bool, inside: Inside) -> usize {
        let at = self.pieces.len();
        let b = match f {
            Fragment::Box(b) => b,
            Fragment::Line(_) | Fragment::Text(_) => {
                let (rect, kind) = match f {
                    Fragment::Line(l) if is_placeholder_line(l) => (l.rect, Kind::Mark),
                    // Down to the floats that a `br` clears nothing has to stay together.
                    Fragment::Line(l) => {
                        let height = l.rect.height - l.cleared;
                        (Rect { height, ..l.rect }, Kind::Whole)
                    }
                    Fragment::Text(t) => (t.rect, Kind::Whole),
                    Fragment::Box(_) => unreachable!(),
                };
                self.pieces.push(Piece {
                    top: y + f64::from(rect.y),
                    bottom: y + f64::from(rect.bottom()),
                    is_line: kind == Kind::Whole,
                    beside: inside.beside,
                    ..Piece::new(kind)
                });
                return at;
            }
        };
        let style = &b.style;
        let bounds = b.border_box();
        let kind = kind_of(b, self.mode, item, inside.spans && self.spanners.len() + 1 < MAX_ROWS);
        let edges = (
            f64::from(b.border.top + b.padding.top),
            f64::from(b.border.bottom + b.padding.bottom),
        );
        let (size, min, max, start, end) = match self.mode {
            WritingMode::HorizontalTb => (
                style.height,
                style.min_height,
                style.max_height,
                style.top,
                style.bottom,
            ),
            WritingMode::VerticalRl | WritingMode::SidewaysRl => {
                (style.width, style.min_width, style.max_width, style.right, style.left)
            }
            _ => (style.width, style.min_width, style.max_width, style.left, style.right),
        };
        let max = f64::from(resolve_max(max, inside.basis));
        let stretched = inside.grows && b.node.is_some_and(|node| self.stretched.contains(&node));
        let fixed = !stretched && resolve_size(size, inside.basis).is_some();
        let min = if stretched { size } else { min };
        let min = resolve_size(min, inside.basis).filter(|&min| min > 0.);
        let outer = |size: f64| match style.box_sizing {
            BoxSizing::BorderBox => size.max(edges.0 + edges.1),
            BoxSizing::ContentBox => size + edges.0 + edges.1,
        };
        let least = min.map_or(0., |min| outer(min.into()));
        let cap = outer(max);
        let out = (style.position.is_absolute() && kind != Kind::Mark).then(|| Out {
            around: inside.around[usize::from(style.position == Position::Fixed)],
            in_flow: start.is_auto() && end.is_auto(),
            from_end: start.is_auto(),
        });
        let beside = inside.beside || out.is_some();
        self.pieces.push(Piece {
            top: y + f64::from(bounds.y),
            bottom: y + f64::from(bounds.bottom()),
            left: x + f64::from(bounds.x),
            right: x + f64::from(bounds.right()),
            edges,
            margins: (b.margin.top.into(), b.margin.bottom.into()),
            clips: match self.mode {
                WritingMode::HorizontalTb => style.painted_overflow().1,
                _ => style.painted_overflow().0,
            }
            .clips(),
            clipped: inside.clipped,
            fixed,
            least,
            cap,
            out,
            beside,
            columns: b.node.filter(|_| {
                kind == Kind::Whole
                    && b.kind != FragmentKind::Replaced
                    && is_multicol(style)
                    && !style.is_scroll_container()
                    && !style.contain.size
                    && style.writing_mode == self.mode
            }),
            node: b.node.filter(|_| out.is_some()),
            sides: f64::from(b.border.horizontal() + b.padding.horizontal()),
            float: if item || out.is_some() {
                Float::None
            } else {
                style.float
            },
            clear: style.clear,
            root: independent(style) || style.float != Float::None || item || out.is_some(),
            before: style.break_before,
            after: style.break_after,
            avoids: style.break_inside == BreakInside::Avoid,
            lines: together(style),
            ..Piece::new(kind)
        });
        match kind {
            Kind::Spanner => self.spanners.push(at),
            Kind::Flow | Kind::Items { .. } => {
                let holds_fixed = crate::positioned::holds_fixed(b);
                let mut around = inside.around;
                if holds_fixed || style.position != Position::Static {
                    around[0] = Some(at);
                }
                if holds_fixed {
                    around[1] = Some(at);
                }
                let inside = Inside {
                    spans: inside.spans && kind == Kind::Flow && !self.pieces[at].root && !holds_spanners(style),
                    around,
                    beside,
                    clipped: if self.pieces[at].clips {
                        inside.clipped.min(self.pieces[at].bottom)
                    } else {
                        inside.clipped
                    },
                    basis: fixed.then_some(b.content.height),
                    grows: matches!(kind, Kind::Items { .. }) && (!fixed || lines_of_their_own(style)),
                };
                let from = (x + f64::from(b.content.x), y + f64::from(b.content.y));
                self.read_parts(at, &b.children, from, inside);
            }
            Kind::Whole if self.pieces[at].columns.is_some() => {
                let holds = |fixed: bool| {
                    let holds = crate::positioned::holds_fixed(b) || !fixed && style.position != Position::Static;
                    if holds {
                        Some(at)
                    } else {
                        inside.around[usize::from(fixed)]
                    }
                };
                let inside = Inside {
                    around: [holds(false), holds(true)],
                    beside,
                    ..inside
                };
                let from = (x + f64::from(b.content.x), y + f64::from(b.content.y));
                let boxes: Vec<Fragment> = b.children.iter().filter(|f| stands_beside(f)).cloned().collect();
                self.read_parts(at, &boxes, from, inside);
            }
            _ => {}
        }
        at
    }

    /// Whether a row starts or ends at a block of the container itself, so that what is before or
    /// after it is in other boxes.
    fn parted(&self, spanner: Option<usize>) -> Option<usize> {
        let spanner = *self.spanners.get(spanner?)?;
        self.pieces[0].parts.binary_search(&spanner).is_ok().then_some(spanner)
    }

    /// [`Piece::lead`] and [`Piece::chain`] of what is in a row, for columns of a height. What
    /// cannot stay together in a column that high is let go.
    fn measure(&mut self, row: usize, height: f64) {
        let fits = |size: f64| size <= height + NEAR;
        let from = self.parted(row.checked_sub(1)).map_or(1, |before| before + 1);
        let to = self.parted(Some(row)).map_or(self.pieces.len(), |end| end + 1);
        self.work.set(self.work.get() - (to - from) as i64);
        for at in (from..to).rev().chain([0]) {
            let parts = self.pieces[at].parts.clone();
            let piece = &self.pieces[at];
            let size = piece.bottom - piece.top;
            let ended = if fits(size + piece.tail) {
                size + piece.tail
            } else {
                size
            };
            let lead = match piece.kind {
                Kind::Mark => Need::default(),
                Kind::Spanner => {
                    let index = self.spanners.binary_search(&at).unwrap_or(usize::MAX);
                    self.spanned.get_mut(index).map_or(Need::default(), |inner| {
                        inner.walk.measure(0, height);
                        inner.walk.pieces[0].lead
                    })
                }
                Kind::Whole => Need::both(ended),
                Kind::Columns(inner) => {
                    let first = self.inner[inner].as_mut().map_or(Need::default(), |inner| {
                        inner.walk.measure(0, height);
                        inner.walk.pieces[0].lead
                    });
                    let piece = &self.pieces[at];
                    first.map(|first| (piece.edges.0 + first).min(ended))
                }
                Kind::Flow => {
                    let lead = self.link(at, &parts, height);
                    if parts.iter().all(|&i| self.pieces[i].absent())
                        && size <= self.pieces[at].edges.0 + self.pieces[at].edges.1 + NEAR
                    {
                        // nothing but edges
                        Need::both(ended)
                    } else {
                        lead
                    }
                }
                Kind::Items { lanes } => {
                    self.link_items(&parts, lanes, height);
                    let piece = &self.pieces[at];
                    let items = || parts.iter().map(|&i| &self.pieces[i]).filter(|p| !p.absent());
                    let first = items().map(|p| p.top).fold(f64::INFINITY, f64::min);
                    items()
                        .filter(|p| p.top < first + NEAR)
                        .map(|p| p.chain.map(|chain| p.top - piece.top + chain))
                        .fold(Need::both(piece.edges.0), Need::max)
                }
            };
            let piece = &mut self.pieces[at];
            piece.given = 0;
            let lead = match piece.kind {
                Kind::Mark | Kind::Spanner => lead,
                _ => lead.map(|need| need.max(SLIVER.min(size))),
            };
            piece.lead = if piece.avoids && fits(size) {
                Need {
                    bare: lead.bare,
                    ..Need::both(ended)
                }
            } else {
                lead
            };
            // A float keeps its margins, whole if it is.
            let (above, below) = piece.float_margins();
            let whole = |need: f64| if need >= size - NEAR { need + below } else { need };
            piece.lead = piece.lead.map(|need| above + whole(need));
            piece.chain = piece.lead;
        }
    }

    /// Links the items of a flex or grid container that a break may not part. What an item has to
    /// give up for that is noted there.
    fn link_items(&mut self, parts: &[usize], lanes: bool, height: f64) {
        let order = self.in_order(parts);
        let rows: Vec<&[usize]> = if lanes {
            order.chunks(1).collect()
        } else {
            order
                .chunk_by(|&a, &b| self.pieces[b].top - self.pieces[a].top < NEAR)
                .collect()
        };
        for index in (0..rows.len()).rev() {
            let first = &self.pieces[rows[index][0]];
            let (left, right) = (first.left, first.right);
            let below = |row: &&[usize]| {
                let next = &self.pieces[row[0]];
                !lanes || next.top > first.bottom - NEAR && next.left < right - NEAR && next.right > left + NEAR
            };
            let Some(&next) = rows[index + 1..].iter().find(|row| below(row)) else {
                continue;
            };
            let avoids = |row: &[usize], value: fn(&Piece) -> BreakBetween| {
                row.iter().any(|&i| value(&self.pieces[i]) == BreakBetween::Avoid)
            };
            if !avoids(rows[index], |p| p.after) && !avoids(next, |p| p.before) {
                continue;
            }
            let chain = next
                .iter()
                .map(|&i| self.pieces[i].chain)
                .fold(Need::default(), Need::max);
            let lead = rows[index]
                .iter()
                .map(|&i| self.pieces[i].lead)
                .fold(Need::default(), Need::max);
            let apart = self.pieces[next[0]].top - first.top;
            let (chain, given) = lead.with(chain.map(|chain| apart + chain), false, height);
            for &i in rows[index] {
                self.pieces[i].chain = chain;
            }
            for &i in next {
                self.pieces[i].given = given;
            }
        }
    }

    /// The items among these from the top down.
    fn in_order(&self, parts: &[usize]) -> Vec<usize> {
        let mut order: Vec<usize> = parts.iter().copied().filter(|&i| !self.pieces[i].absent()).collect();
        order.sort_by(|&a, &b| self.pieces[a].top.total_cmp(&self.pieces[b].top));
        order
    }

    /// Links the parts of a block that a break may not part, and gives the block's own lead.
    fn link(&mut self, at: usize, parts: &[usize], height: f64) -> Need {
        let (orphans, widows) = self.pieces[at].lines;
        let count = parts.iter().filter(|&&i| self.pieces[i].is_line).count();
        // The next part in the flow and how many lines follow this one.
        let (mut next, mut after) = (None::<usize>, 0);
        for &i in parts.iter().rev() {
            if !self.follows(i) {
                continue;
            }
            let piece = &self.pieces[i];
            if piece.kind == Kind::Spanner {
                next = None;
                continue;
            }
            if let Some(following) = next.map(|next| &self.pieces[next]) {
                let lines = piece.is_line && following.is_line;
                let together = if lines {
                    count - after < orphans || after < widows
                } else {
                    joined(piece.after, following.before) == BreakBetween::Avoid
                };
                if together {
                    let chain = following.chain.map(|chain| following.top - piece.top + chain);
                    let (chain, given) = piece.lead.with(chain, lines, height);
                    let piece = &mut self.pieces[i];
                    (piece.chain, piece.given) = (chain, given);
                }
            }
            after += usize::from(self.pieces[i].is_line);
            next = Some(i);
        }
        let piece = &self.pieces[at];
        let first = parts.iter().map(|&i| &self.pieces[i]).find(|p| !p.absent());
        match first {
            Some(first) if first.kind != Kind::Spanner => first.chain.map(|chain| first.top - piece.top + chain),
            Some(spanner) => spanner.chain.map(|chain| piece.edges.0 + chain),
            None => Need::both(piece.edges.0),
        }
    }

    /// Finds the heights of the rows and places everything.
    pub fn solve(&mut self, mut heights: Heights) {
        // Keep wrapping and balancing within the same bounds as used_columns.
        heights.columns = heights.columns.clamp(1, MAX_COLUMNS as usize);
        let from = heights.around.map_or(0., |around| around.1);
        self.rows.clear();
        self.known = None;
        self.discards = heights.discard;
        let mut y = from;
        let mut margin = 0.;
        for row in 0..=self.spanners.len() {
            let start = self.rows.last().map_or(0., |r| self.after(r));
            self.rows.push(Row {
                start,
                stop: f64::INFINITY,
                height: 0.,
                shown: None,
                columns: 0,
                y,
                unmatched: if heights.discard {
                    heights.columns - 1
                } else {
                    usize::MAX
                },
                wrap: None,
            });
            let room = |size: Option<f64>| size.map(|h| (h + from - y).max(1.));
            let last = row == self.spanners.len();
            let limit = [heights.height, room(heights.limit)]
                .into_iter()
                .flatten()
                .reduce(f64::min);
            let definite = heights.height.or(room(heights.definite));
            match (heights.lines(), definite, limit) {
                (Some(tracks), ..) => self.wrap(row, heights, tracks, last),
                (_, Some(height), _) if last && heights.fill => self.walk(row, height),
                (_, _, Some(height)) if last && heights.fill => {
                    self.walk(row, height);
                    self.rows[row].shown = Some(self.used(row, usize::MAX));
                }
                _ => self.balance(row, heights.columns, limit),
            }
            let solved = &mut self.rows[row];
            if solved.columns == 0 {
                (solved.shown, solved.y) = (Some(0.), y);
            }
            let Some(&spanner) = self.spanners.get(row) else {
                break;
            };
            // Margins of spanners with nothing between them collapse.
            let empty = solved.columns == 0 && row > 0;
            let mut bottom = solved.bottom(false);
            let piece = &mut self.pieces[spanner];
            let size = piece.bottom - piece.top;
            let (top, below) = piece.margins;
            let gap = if empty && margin > 0. && top > 0. {
                (top - margin).max(0.)
            } else {
                top
            };
            if let Some(inner) = self.spanned.get_mut(row)
                && let Some((height, _)) = heights.around
            {
                let tracks = Tracks { height, gap: 0. };
                inner.walk.measure(0, height);
                let lead = inner.walk.pieces[0].lead.strict;
                piece.start = tracks.under(bottom, gap, lead);
                inner.walk.solve(Heights {
                    around: Some((height, piece.start)),
                    tracks: None,
                    ..inner.container.heights()
                });
                piece.end = inner.walk.bottom_of_first().unwrap_or(piece.start + size);
            } else {
                if let Some(tracks) = heights.lines() {
                    bottom = tracks.place(bottom, size).1;
                }
                piece.start = bottom + gap;
                piece.end = piece.start + size;
            }
            margin = below;
            y = piece.end + margin;
        }
    }

    /// Fills lines of columns, the last of them balanced unless it is to be filled.
    fn wrap(&mut self, row: usize, heights: Heights, tracks: Tracks, last_row: bool) {
        let n = heights.columns;
        let (track, y) = tracks.place(self.rows[row].y, NEAR * 2.);
        let step = tracks.height + tracks.gap;
        let mut wrap = Wrap {
            tracks,
            nested: heights.around.is_some(),
            track,
            columns: n,
            first: (tracks.height - (y - track * step)).max(1.),
            last: None,
            end: None,
            stop: false,
        };
        self.rows[row].y = y;
        // A container of a certain height ends in the middle of a column around it.
        let end = heights.definite.or(heights.limit).zip(heights.around);
        if let Some((height, (_, from))) = end {
            let line = ((height + from - NEAR) / step).floor().max(track) - track;
            let top = if line > 0. { (track + line) * step } else { y };
            wrap.last = Some((line as usize, (height + from - top).max(1.)));
            wrap.end = wrap.last.filter(|_| heights.definite.is_some());
            wrap.stop = true;
        }
        self.rows[row].wrap = Some(wrap);
        self.walk(row, tracks.height.max(1.));
        let columns = self.rows[row].columns;
        if columns == 0 {
            return;
        }
        if last_row && heights.fill && heights.around.is_some() && heights.definite.is_none() {
            // Only a single column can end before the one around it.
            let (line, column) = self.rows[row].line(columns - 1);
            if column == 0 {
                let used = self.reach.get(&(row, columns - 1)).copied();
                self.rows[row].shown = Some(used.unwrap_or(0.).min(wrap.height(line)));
            }
            return;
        }
        let filled = heights.fill && (heights.definite.is_some() && last_row || heights.around.is_none());
        if filled {
            return;
        }
        let last = self.rows[row].lines(columns) - 1;
        let full = wrap.height(last);
        // What is in the last line, shared by its columns
        let line = |walk: &Self, k: usize| walk.rows[row].line(k).0 == last;
        let here = self
            .reach
            .iter()
            .filter(|(place, _)| place.0 == row && line(self, place.1));
        let height = here.map(|(_, reach)| reach).sum::<f64>() / n as f64;
        let within = self.pieces[self.between(row)].iter().filter(|p| {
            if p.kind == Kind::Mark || p.beside {
                return false;
            }
            let (place, ..) = self.column_from(p.base, p.start);
            place.0 == row && line(self, place.1)
        });
        let mut height = within.map(|p| p.chain.strict).fold(height, f64::max).min(full);
        for step in 0.. {
            if step == 40 || self.spent() {
                height = full;
            }
            if let Some(wrap) = &mut self.rows[row].wrap {
                wrap.last = Some((last, height.max(NEAR * 10.)));
            }
            self.walk(row, tracks.height.max(1.));
            if self.rows[row].columns <= (last + 1) * n || height >= full || !self.short.is_finite() {
                break;
            }
            height = (height + self.short).min(full);
        }
    }

    /// Where the first piece ends in the container.
    fn bottom_of_first(&self) -> Option<f64> {
        let piece = &self.pieces[*self.pieces[0].parts.first()?];
        let (place, start, _) = self.column_from(piece.base, (piece.end - 2. * NEAR).max(piece.start));
        let row = &self.rows[place.0];
        Some(row.top(row.line(place.1).0) + piece.end - start)
    }

    /// Where the blocks around the spanner before a row end.
    fn end_around(&self, row: usize) -> f64 {
        let Some(&spanner) = row.checked_sub(1).and_then(|before| self.spanners.get(before)) else {
            return 0.;
        };
        let (mut at, mut end) = (0, 0.);
        while let Some(&part) = self.pieces[at].parts.iter().rfind(|&&part| part <= spanner)
            && part != spanner
        {
            at = part;
            end = f64::max(end, self.pieces[at].bottom);
        }
        end
    }

    /// The pieces that start in a row.
    fn between(&self, row: usize) -> std::ops::Range<usize> {
        let from = row.checked_sub(1).map_or(0, |before| self.spanners[before]);
        from + 1..self.spanners.get(row).copied().unwrap_or(self.pieces.len())
    }

    fn after(&self, row: &Row) -> f64 {
        let (start, height) = row.column(row.columns.max(1) - 1);
        start + height.max(1.) + ROW_SPACE
    }

    /// The smallest height at which the contents of a row need no more than `n` columns
    /// (css-multicol-1 §7.1).
    fn balance(&mut self, row: usize, n: usize, room: Option<f64>) {
        let room = room.unwrap_or(f64::INFINITY);
        self.measure(row, f64::INFINITY);
        // The row in the single column, from the spanner before it to the one after.
        let from = row
            .checked_sub(1)
            .map(|r| &self.pieces[self.spanners[r]])
            .map_or(self.pieces[0].top, |p| p.bottom + p.margins.1.max(0.));
        let to = self.spanners.get(row).map(|&i| &self.pieces[i]);
        let last = to.is_none();
        // A block that holds the spanner before may go on without another in it.
        let to = to.map_or(self.end_around(row), |p| p.top - p.margins.0.max(0.));
        let here = &self.pieces[self.between(row)];
        // What overflows its box takes room as well.
        let real = |p: &&Piece| p.kind != Kind::Mark;
        let within = |p: &&Piece| real(p) && !p.beside;
        let ends = here
            .iter()
            .filter(within)
            .filter(|p| last || p.parts.is_empty())
            .map(|p| (p.bottom + p.tail).min(p.clipped));
        let to = ends.fold(to.max(from), f64::max);
        let tallest = here
            .iter()
            .filter(real)
            .map(|p| p.chain.strict.min(p.clipped - p.top) + (p.top - p.float_margins().0 - from).min(0.))
            .fold(0., f64::max);
        // Each break may drop a margin.
        let margins = here.iter().filter(within).map(|p| p.margins.0.max(p.margins.1));
        let margin = margins.fold(0., f64::max);
        // Forced breaks part it into runs. The columns left over go to the tallest of them.
        let mut cuts: Vec<f64> = vec![from];
        let forced = |p: &&Piece| p.before == BreakBetween::Forced;
        cuts.extend(here.iter().filter(within).filter(forced).map(|p| p.top));
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        cuts.push(to);
        let mut runs: Vec<(f64, usize)> = cuts.windows(2).map(|w| ((w[1] - w[0]).max(0.), 1)).collect();
        for _ in runs.len()..n {
            let share = |run: &(f64, usize)| run.0 / run.1 as f64;
            if let Some(run) = runs.iter_mut().max_by(|a, b| share(a).total_cmp(&share(b))) {
                run.1 += 1;
            }
        }
        let level = runs.iter().map(|run| run.0 / run.1 as f64 - margin).fold(0., f64::max);
        let least = if to - from > NEAR { 1. } else { 0. };
        // The margin after the last block counts as if it was spread over the columns too.
        let after = (self.pieces[0].bottom - to).max(0.);
        let even = runs.last().map_or(0., |run| (run.0 + after) / run.1 as f64).min(room);
        let mut height = level.max(tallest).max(least).min(room);
        // In columns that high all that no forced break parts fits in one, whatever margins it has.
        let below = here.iter().map(|p| p.bottom).fold(to, f64::max);
        let whole = here
            .iter()
            .map(|p| p.margins.0.abs() + p.margins.1.abs())
            .fold(below - from + height, |sum, margins| sum + margins);
        let mut best = (usize::MAX, height);
        for step in 0.. {
            self.walk(row, height);
            let columns = self.rows[row].columns;
            if columns < best.0 {
                best = (columns, height);
            }
            let few = columns <= n;
            let trailing = if few && row == self.spanners.len() {
                self.trailing(n)
            } else {
                0.
            };
            if trailing > NEAR && height < even - NEAR && step < 100 && !self.spent() {
                height = (height + trailing).min(even);
                continue;
            }
            if few || height >= room || !self.short.is_finite() {
                break;
            }
            if height > whole {
                // Breaks make more columns than fit side by side, whatever the height.
                height = best.1;
                self.walk(row, height);
                break;
            }
            // Twice the height takes away at most three columns of four.
            height = if step >= 100 || columns > 4 * n {
                height.max(1.) * 2.
            } else if self.spent() {
                height.max(1.) * 1.25
            } else {
                height + self.short
            }
            .min(room);
        }
        if n == 1 && self.rows[row].columns == 1 && room.is_infinite() {
            // Nothing says where the only column ends: a positioned box runs on below it.
            let bottom = self.pieces.iter().map(|p| p.bottom).fold(height, f64::max);
            self.walk(row, bottom * 2.);
            self.rows[row].shown = Some(height);
        } else if self.rows[row].columns > n && height >= room {
            // Rather than in a column that has no room, lines stand alone. Where such a column is
            // not shown, what is before it always takes all the room.
            let strict = std::mem::replace(&mut self.rows[row].unmatched, 0);
            self.walk(row, height);
            if self.rows[row].columns > n && strict == usize::MAX {
                self.rows[row].unmatched = strict;
                self.walk(row, height);
            }
        }
    }

    /// How far the margin after the last block goes below the last column. No break follows that
    /// would take it away.
    fn trailing(&self, n: usize) -> f64 {
        let root = &self.pieces[0];
        let last = root.parts.iter().rfind(|&&i| self.follows(i)).map(|&i| &self.pieces[i]);
        let Some(last) = last.filter(|last| last.kind != Kind::Spanner) else {
            return 0.;
        };
        let (place, _, next) = self.column_from(last.base, (last.end - 2. * NEAR).max(last.start));
        let margin = root.bottom - last.bottom;
        if place == (self.rows.len() - 1, n - 1) && margin > 0. {
            last.end + margin - next
        } else {
            0.
        }
    }

    /// Places everything up to the end of a row whose columns are this high.
    fn walk(&mut self, row: usize, height: f64) {
        self.rows[row].height = height;
        self.last = row;
        let rows = std::mem::take(&mut self.rows);
        self.floats.clear();
        self.over.clear();
        // The rows before are as they were, and so is what has been placed there.
        self.known = self.known.take().filter(|known| known.row <= row);
        if let Some(known) = &self.known {
            let start = known.start;
            self.rows.clone_from(&known.rows);
            self.rows.push(Row {
                start,
                ..rows[known.row].empty()
            });
            self.reach.clone_from(&known.reach);
            self.waiting.clone_from(&known.waiting);
            self.breaks.clone_from(&known.breaks);
            (self.short, self.short_around) = known.short;
            (self.base, self.broke, self.led) = (start, start, start);
            self.measure(known.row, rows[known.row].height);
        } else {
            self.rows.push(rows[0].empty());
            self.reach.clear();
            self.waiting.clear();
            self.breaks.clear();
            (self.short, self.short_around) = (f64::INFINITY, f64::INFINITY);
            (self.base, self.broke, self.led) = (0., 0., 0.);
            self.measure(0, rows[0].height);
        }
        // Stopping at the spanner after the row is as good as reaching the end.
        let _ = self.flow(0, 0., 0, &rows);
    }

    /// Whether the document has had its share of looking for the least height of columns. What is
    /// left gets heights that are good enough.
    fn spent(&self) -> bool {
        self.work.get() < -WORK
    }

    fn row(&self) -> &Row {
        self.rows.last().expect("a walk has a row")
    }

    /// The row and the column of a place, and where that column starts and ends. A place at the end
    /// of a column is at the start of the next.
    fn column(&self, s: f64) -> (Place, f64, f64) {
        self.column_from(self.base, s)
    }

    /// The same, but in no column before the one at `base`.
    fn column_from(&self, base: f64, s: f64) -> (Place, f64, f64) {
        let s = s.max(base);
        let row = self.rows.iter().rposition(|r| r.start <= s + NEAR).unwrap_or(0);
        let k = self.rows[row].at(s);
        let (start, height) = self.rows[row].column(k);
        let last = k + 1 >= MAX_COLUMNS as usize;
        ((row, k), start, if last { f64::INFINITY } else { start + height })
    }

    fn need(&mut self, more: f64) {
        // Only the last line of columns can still change.
        let (place, ..) = self.column(self.base);
        let row = &self.rows[place.0];
        let settled = row
            .wrap
            .and_then(|wrap| wrap.last)
            .is_some_and(|last| row.line(place.1).0 < last.0);
        if more > NEAR {
            // not one sliver after another
            let more = if more < SLIVER + 2. * NEAR { 1. } else { more };
            let short = if settled {
                &mut self.short_around
            } else {
                &mut self.short
            };
            *short = short.min(more);
        }
    }

    /// Counts the columns that a piece reaches, and how far down in the last of them.
    fn touch(&mut self, from: f64, to: f64) {
        // What has no height still ends the column before, but after a forced break.
        let (place, start, _) = self.column(from);
        if to - from < NEAR
            && place.1 > 0
            && from <= start + NEAR
            && !self.breaks.contains(&place)
            && !self.reach.contains_key(&place)
        {
            return;
        }
        for (place, _, to) in self.slices(self.base, from, to) {
            let columns = &mut self.rows[place.0].columns;
            *columns = (*columns).max(place.1 + 1);
            let reach = self.reach.entry(place).or_default();
            *reach = reach.max(to);
        }
    }

    /// The start of the next column, or of this one while nothing has started in it.
    fn broken(&mut self, s: f64) -> f64 {
        let (place, start, end) = self.column(s);
        self.broke = if s <= start + NEAR && !self.reach.contains_key(&place) {
            start
        } else {
            end
        };
        self.breaks.insert(self.column(self.broke).0);
        self.broke
    }

    /// Where a piece can start that takes this much without a break, and what it gave up for that.
    /// What starts a box that already gave up something stays with it.
    /// After a negative margin it may stick out above its column.
    fn fit(&mut self, mut s: f64, need: Need, mut given: Given) -> (f64, Given) {
        loop {
            let (place, start, end) = self.column(s);
            let row = self.rows[place.0];
            let further = row.further(place.1);
            let height = further.map_or(end - start, |(_, height)| height) + NEAR;
            let open = s <= start + NEAR;
            if open && place.1 > 0 && !self.breaks.contains(&place) && self.led != start {
                // What is before it filled the column to the end.
                let need = need.at(given);
                if need > SLIVER + NEAR {
                    self.need(need);
                }
            }
            let given_here = if !open && (need.strict > height || place.1 >= row.unmatched) {
                given.max(1)
            } else {
                given
            };
            let over = s + need.at(given_here) - end;
            if over <= NEAR {
                return (s, given_here);
            }
            if open || self.reach.get(&place).is_none_or(|reach| *reach <= NEAR) {
                // Only a line of taller columns can help, when it is not the container around that
                // should have gone there.
                match further {
                    Some((next, height)) if need.at(given_here) <= height + NEAR && !self.reach.is_empty() => s = next,
                    _ => return (s, given_here),
                }
            } else {
                self.need(over);
                s = end;
                self.led = s;
            }
            given = 0;
            if row.wrap.is_none() {
                return (s, given);
            }
        }
    }

    /// Where the piece after a gap starts: a margin at a break is dropped (css-break-3 §5.2).
    fn past(&self, end: f64, gap: f64) -> f64 {
        let (_, column, next) = self.column(end);
        if gap <= 0. || end > self.row().start + NEAR && end <= column + NEAR {
            return if gap > 0. { end } else { end + gap };
        }
        if end + gap >= next - NEAR { next } else { end + gap }
    }

    /// The place that is `by` after another, over the spanners between them.
    fn along(&self, mut s: f64, mut by: f64) -> f64 {
        let from = self.rows.iter().rposition(|r| r.start <= s + NEAR).unwrap_or(0);
        for r in self.rows[from..].windows(2) {
            if s + by <= r[0].stop {
                break;
            }
            by -= (r[0].stop - s).max(0.);
            s = r[1].start;
        }
        s + by
    }

    /// Places a piece and all in it, and gives where the next one in the flow would touch it.
    fn place(&mut self, at: usize, s: f64, given: Given, rows: &[Row]) -> Result<f64, Stop> {
        let known = self.pieces[at].clips.then(|| self.taken());
        let end = self.place_here(at, s, given, rows)?;
        if let Some(known) = known {
            self.clip(at, known);
        }
        // What overflowed the box is not in the way of what follows it.
        let start = self.pieces[at].start;
        self.base = self.pieces[at].base;
        self.base = self.column((end - 2. * NEAR).max(start)).1;
        Ok(end)
    }

    fn taken(&self) -> Taken {
        Taken {
            columns: self.rows.iter().map(|row| row.columns).collect(),
            reach: self.reach.clone(),
            short: self.short,
        }
    }

    /// What a box clips below its end uses no columns.
    fn clip(&mut self, at: usize, before: Taken) {
        let piece = &self.pieces[at];
        let (last, ..) = self.column_from(piece.base, (piece.end - 2. * NEAR).max(piece.start));
        let mut clipped = false;
        for (index, row) in self.rows.iter_mut().enumerate().skip(last.0) {
            let known = before.columns.get(index).copied().unwrap_or(0);
            let most = if index == last.0 { known.max(last.1 + 1) } else { known };
            clipped |= row.columns > most;
            row.columns = row.columns.min(most);
        }
        if clipped {
            if last == self.column_from(self.pieces[at].base, self.pieces[at].start).0 {
                self.short = before.short;
            }
            self.reach
                .retain(|place, _| *place <= last || before.reach.contains_key(place));
        }
    }

    fn place_here(&mut self, at: usize, s: f64, given: Given, rows: &[Row]) -> Result<f64, Stop> {
        let (s, given) = self.fit(s, self.pieces[at].chain, given);
        let (top, below) = self.pieces[at].float_margins();
        let s = s + top;
        let (place, base, next) = self.column(s);
        self.base = base;
        let known = self.over.len();
        let piece = &mut self.pieces[at];
        piece.start = s;
        piece.base = base;
        let (top, bottom, edges) = (piece.top, piece.bottom, piece.edges);
        let (kind, fixed, least) = (piece.kind, piece.fixed, piece.least);
        let size = bottom - top;
        if kind == Kind::Whole {
            // What is too tall for any column runs over the end of its own.
            piece.end = s + size;
            if s + size > next + NEAR {
                self.over.push((place, s + size - next));
            }
            self.touch(s, (s + size + below).min(next));
            return Ok((s + size).min(next));
        }
        if let Kind::Columns(inner) = kind {
            let end = self.place_columns(at, inner, s);
            self.touch(s, end);
            for &i in self.pieces[at].parts.clone().iter() {
                if self.pieces[i].out.is_some() {
                    let here = self.along(s, self.pieces[i].top - top);
                    self.beside(i, here, rows)?;
                }
            }
            self.place_waiting(at, rows)?;
            return Ok(end);
        }
        let empty = self.pieces[at].parts.iter().all(|&i| self.pieces[i].absent());
        let inside = match kind {
            Kind::Items { lanes } => self.items(at, s, lanes, rows)?,
            _ => self.flow(at, s, given, rows)?,
        };
        // A box at its largest size keeps that as if it was its own.
        let mut kept = fixed || size >= self.pieces[at].cap - NEAR;
        let mut end = match inside {
            Some((moved, last)) if !kept => {
                let end = bottom - edges.1 + moved;
                // only a margin stands between the last piece and the end
                let end = if least > 0. {
                    end
                } else if let Some(under) = self.below_floats(bottom - edges.1, |_| true).filter(|_| end > last) {
                    under
                } else {
                    self.past(last, end - last)
                };
                let most = self.along(s, self.pieces[at].cap - edges.1);
                kept = end >= most;
                end.min(most)
            }
            _ => self.along(s, size - edges.1),
        }
        .max(s + edges.0.min(size));
        // What went on below the end of a column took of the height there.
        let mut over = self.over.split_off(known);
        let mut closed = false;
        for (place, by) in &mut over {
            let (start, height) = self.rows[place.0].column(place.1);
            let rest = end + edges.1 - start - height;
            if kept && rest <= *by + NEAR {
                (*by, end, closed) = (rest.max(0.), end.min(start + height), true);
            } else if kept {
                end -= *by;
            } else {
                *by = by.min(self.pieces[at].cap - (start + height - s)).max(0.);
            }
        }
        over.retain(|(_, by)| *by > NEAR);
        self.over.extend_from_slice(&over);
        self.pieces[at].over = over;
        // The box ends there, whatever goes on below that.
        let (_, column, next) = self.column_from(base, end);
        if edges.1 > 0. && !closed && end + edges.1 > next + NEAR && end > column + NEAR && edges.1 <= next - column {
            self.need(end + edges.1 - next);
            end = next;
        }
        if !closed {
            end += edges.1;
        }
        self.pieces[at].end = end;
        if empty || kept {
            let first = self.column(s).0;
            let (last, start, _) = self.column((end - 2. * NEAR).max(s));
            if last != first {
                // It can be cut anywhere, so each column since the last break takes a share.
                let row = &self.rows[last.0];
                let since = if self.broke.max(self.led) > row.start {
                    row.at(self.broke.max(self.led))
                } else {
                    0
                };
                self.need((end - start) / last.1.saturating_sub(since).max(1) as f64);
            }
        }
        self.touch(s, end + below.max(0.));
        self.place_waiting(at, rows)?;
        Ok(end)
    }

    /// Solves a container inside for the columns from here on, and gives where it ends.
    fn place_columns(&mut self, at: usize, index: usize, s: f64) -> f64 {
        let (place, start, next) = self.column(s);
        let piece = &self.pieces[at];
        let (size, edges, fixed) = (piece.bottom - piece.top, piece.edges, piece.fixed);
        let Some(mut inner) = self.inner[index].take() else {
            return s + size;
        };
        // The columns after this one may be of another height, which is the one they all get.
        let height = if next.is_finite() {
            next - start
        } else {
            size + s - start
        };
        let after = self.column(next).2 - next;
        let height = if after.is_finite() && self.rows[place.0].wrap.is_some() {
            after
        } else {
            height
        };
        let into = s - start + edges.0 + (height - (next - start).min(height)).max(0.);
        if inner.solved != Some((height, into)) {
            inner.solved = Some((height, into));
            inner.walk.solve(Heights {
                around: inner.solved,
                tracks: None,
                ..inner.container.heights()
            });
        }
        let used = inner.walk.rows.last().map_or(into, |row| row.bottom(false));
        let short = inner.walk.short.min(inner.walk.short_around);
        let held = inner.walk.held();
        self.inner[index] = Some(inner);
        let mut end = if fixed {
            s + size - edges.1
        } else {
            s + edges.0 + used - into
        };
        end = end.max(s + self.pieces[at].least - edges.1);
        let (_, column, next) = self.column(end);
        if edges.1 > 0. && end + edges.1 > next + NEAR && end > column + NEAR && edges.1 <= next - column {
            end = next;
        }
        end += edges.1;
        self.pieces[at].end = end;
        let (_, column, _) = self.column((end - 2. * NEAR).max(s));
        if column > start {
            if !held {
                self.need(end - column);
            }
            self.need(short);
        }
        end
    }

    /// Whether forced breaks alone take the last row to its last line of columns.
    fn held(&self) -> bool {
        let last = self.rows.len() - 1;
        let row = &self.rows[last];
        let breaks = self.breaks.iter().filter(|place| place.0 == last).count();
        breaks > 0 && row.lines(row.columns) > 1 && row.lines(breaks + 1) >= row.lines(row.columns)
    }

    /// Places the positioned boxes whose containing block is finished.
    fn place_waiting(&mut self, around: usize, rows: &[Row]) -> Result<(), Stop> {
        while let Some(boxes) = self.waiting.remove(&around) {
            for at in boxes {
                let (block, piece) = (&self.pieces[around], &self.pieces[at]);
                let start = if piece.out.is_some_and(|out| out.from_end) {
                    block.end - (block.bottom - piece.top)
                } else {
                    self.along(block.start, piece.top - block.top)
                };
                let base = block.base;
                self.place_beside(at, start, base, rows)?;
            }
        }
        Ok(())
    }

    /// Places a positioned box. It needs columns, and balanced ones as high as it takes, but it
    /// moves no other box.
    fn place_beside(&mut self, at: usize, s: f64, base: f64, rows: &[Row]) -> Result<(), Stop> {
        let (floats, reach) = (std::mem::take(&mut self.floats), std::mem::take(&mut self.reach));
        let back = (self.base, self.broke, self.led);
        // Above the place where its containing block starts it may be in a column before, unless it
        // is to go with that block.
        let row = self.column(base).0.0;
        self.base = if s < base && !self.discards {
            self.rows[row].start
        } else {
            base
        };
        let over = self.over.len();
        self.place(at, s, 0, rows)?;
        self.over.truncate(over);
        (self.floats, self.reach) = (floats, reach);
        (self.base, self.broke, self.led) = back;
        Ok(())
    }

    /// Places a positioned box that stands where the flow has come to, and notes any other.
    fn beside(&mut self, at: usize, here: f64, rows: &[Row]) -> Result<(), Stop> {
        match self.pieces[at].out {
            Some(Out {
                around: Some(around),
                in_flow: false,
                ..
            }) => {
                self.waiting.entry(around).or_default().push(at);
                Ok(())
            }
            _ => self.place_beside(at, here, self.base, rows),
        }
    }

    /// Places the parts of a block one after another. Gives how far the last one moved from the
    /// single column and its end, if there is one.
    fn flow(&mut self, at: usize, s: f64, given: Given, rows: &[Row]) -> Result<Option<(f64, f64)>, Stop> {
        let parts = self.pieces[at].parts.clone();
        let root = self.pieces[at].root;
        let around = root.then(|| std::mem::take(&mut self.floats));
        let mut done = self.flow_parts(at, &parts, s, given, rows);
        if let Ok(last) = &mut done
            && root
        {
            // the box reaches down to the end of its floats
            for &(_, below, moved) in self.floats.values().flatten() {
                if last.is_none_or(|(by, end)| below > end - by && below + moved > end) {
                    *last = Some((moved, below + moved));
                }
            }
        }
        if let Some(floats) = around {
            self.floats = floats;
        }
        done
    }

    fn flow_parts(
        &mut self,
        at: usize,
        parts: &[usize],
        s: f64,
        mut given: Given,
        rows: &[Row],
    ) -> Result<Option<(f64, f64)>, Stop> {
        let mut moved = s - self.pieces[at].top;
        // the end of the last piece on the long axis and in the single column
        let mut last: Option<(f64, f64)> = None;
        let mut forced = false;
        let mut spanned = false;
        let mut parts = parts;
        if at == 0
            && let Some(known) = &self.known
        {
            let bottom = self.pieces[parts[known.part]].bottom;
            (moved, last, spanned) = (known.start - bottom, Some((known.start, bottom)), true);
            parts = &parts[known.part + 1..];
        }
        let content = (
            self.pieces[at].top + self.pieces[at].edges.0,
            s + self.pieces[at].edges.0,
        );
        for (index, &i) in parts.iter().enumerate() {
            let piece = &self.pieces[i];
            let (top, bottom) = (piece.top, piece.bottom);
            // what is above it in the block: where that ends, in the single column too
            let (below, floor) = last.map_or(content, |(end, below)| (below, end));
            if piece.absent() {
                let start = match last {
                    Some((end, below)) => self.past(end, top - below),
                    None => top + moved,
                };
                if piece.out.is_some() {
                    self.beside(i, start, rows)?;
                } else {
                    (self.pieces[i].start, self.pieces[i].base) = (start, self.base);
                }
                continue;
            }
            if piece.float != Float::None && piece.kind != Kind::Spanner {
                let float = piece.float;
                let above = piece.margins.0;
                let after = last.map(|(end, below)| (self.past(end, top - above - below), below));
                let start = match (self.below_floats(top - above, |_| true), after) {
                    (Some(under), Some((after, below))) if top - above < below + NEAR => under.max(after),
                    (Some(under), _) => under.max(floor),
                    (None, Some((after, _))) => after,
                    (None, None) => top - above + moved,
                };
                let (base, over) = (self.base, self.over.len());
                let end = self.place(i, start, given, rows)?;
                self.base = base;
                self.over.truncate(over);
                let below = bottom + self.pieces[i].margins.1;
                self.floats
                    .entry(float_end(below))
                    .or_default()
                    .push((float, below, end - bottom));
                continue;
            }
            if piece.kind == Kind::Spanner {
                // The row holds the floats before the spanner too.
                let stop = last.map_or(s + self.pieces[at].edges.0, |(end, _)| end);
                let stop = self.floats.values().flatten().map(|f| f.1 + f.2).fold(stop, f64::max);
                let start = self.next_row(stop, rows)?;
                (self.broke, self.led) = (start, start);
                if at == 0 {
                    let (last, before) = self.rows.split_last().expect("a walk has a row");
                    self.known = Some(Known {
                        row: before.len(),
                        part: self.pieces[0].parts.len() - parts.len() + index,
                        start: last.start,
                        rows: before.to_vec(),
                        reach: self.reach.clone(),
                        waiting: self.waiting.clone(),
                        breaks: self.breaks.clone(),
                        short: (self.short, self.short_around),
                    });
                }
                moved = start - bottom;
                last = Some((start, bottom));
                (forced, spanned) = (false, true);
                continue;
            }
            let (clear, margin) = (piece.clear, piece.margins.0);
            let (before, after) = (piece.before, piece.after);
            let mut start = match last {
                Some((end, _)) if spanned => end + margin.max(0.),
                Some((end, below)) => self.past(end, top - below),
                None => top + moved,
            };
            // Only floats, cleared or without room beside them, part it from what it touches there.
            let gap = top > below + NEAR;
            let under = self.below_floats(top, |side| match clear {
                Clear::None => gap,
                Clear::Left => gap || side == Float::Left,
                Clear::Right => gap || side == Float::Right,
                Clear::Both => true,
            });
            if let Some(under) = under.filter(|_| !spanned) {
                start = under.max(if gap { floor } else { start });
            }
            spanned = false;
            let row = self.rows.len() - 1;
            if (forced || before == BreakBetween::Forced) && self.reach.keys().any(|place| place.0 == row) {
                // css-break-3 §5.2: the margin after a forced break is kept
                start = self.broken(start) + margin.max(0.);
            }
            let end = self.place(i, start, given, rows)?;
            let piece = &self.pieces[i];
            // Lines that cannot all stay together fill the column.
            given = if piece.is_line && piece.start == start {
                given.max(piece.given)
            } else {
                piece.given
            };
            moved = end - bottom;
            last = Some((end, bottom));
            forced = after == BreakBetween::Forced;
        }
        Ok(last.map(|(end, _)| (moved, end)))
    }

    /// Where a piece stands whose top is at the bottom of floats.
    fn below_floats(&self, top: f64, side: impl Fn(Float) -> bool) -> Option<f64> {
        let near = self.floats.range(float_end(top - 0.02)..=float_end(top + 0.02));
        let over = near.flat_map(|(_, floats)| floats);
        over.filter(|f| side(f.0) && (f.1 - top).abs() < 0.02)
            .map(|f| top + f.2)
            .reduce(f64::max)
    }

    /// Ends the row at a spanner, and gives the start of the next one.
    fn next_row(&mut self, stop: f64, rows: &[Row]) -> Result<f64, Stop> {
        let index = self.rows.len() - 1;
        self.rows[index].stop = stop;
        if index == self.last {
            return Err(Stop);
        }
        let start = self.after(&self.rows[index]);
        let row = Row {
            start,
            ..rows[index + 1].empty()
        };
        self.measure(index + 1, row.height);
        self.rows.push(row);
        self.base = start;
        Ok(start)
    }

    /// Places the items of a flex or grid container. An item starts after all that ended above it.
    fn items(&mut self, at: usize, s: f64, lanes: bool, rows: &[Row]) -> Result<Option<(f64, f64)>, Stop> {
        let base = s - self.pieces[at].top;
        let column = self.base;
        for &i in self.pieces[at].parts.clone().iter() {
            let piece = &mut self.pieces[i];
            if piece.out.is_some() {
                let here = piece.top + base;
                self.beside(i, here, rows)?;
            } else if piece.kind == Kind::Mark {
                (piece.start, piece.base) = (piece.top + base, column);
            }
        }
        let order = self.in_order(&self.pieces[at].parts);
        // what is finished, in all or in each stretch along the lines
        let mut done: Vec<Lane> = Vec::new();
        let mut rest = order.as_slice();
        while let Some(&first) = rest.first() {
            let top = self.pieces[first].top;
            let (left, right) = (self.pieces[first].left, self.pieces[first].right);
            let count = if lanes {
                1
            } else {
                rest.iter().take_while(|&&i| self.pieces[i].top < top + NEAR).count()
            };
            let (group, others) = rest.split_at(count);
            rest = others;
            self.base = column;
            let (mut moved, mut end, mut forced) = (None::<f64>, f64::NEG_INFINITY, false);
            let beside = |lane: &&mut Lane| !lanes || lane.left < right - NEAR && lane.right > left + NEAR;
            for lane in done.iter_mut().filter(beside) {
                if let Some(above) = lane.above(top) {
                    moved = Some(moved.map_or(above.moved, |m| m.max(above.moved)));
                    end = end.max(above.end);
                    forced |= above.forced;
                }
            }
            let mut start = match moved {
                Some(moved) => self.past(end, top + moved - end),
                None => top + base,
            };
            forced |= group.iter().any(|&i| self.pieces[i].before == BreakBetween::Forced);
            if forced && !done.is_empty() {
                start = self.broken(start);
            }
            let need = group
                .iter()
                .map(|&i| self.pieces[i].chain)
                .fold(Need::default(), Need::max);
            let given = group.iter().map(|&i| self.pieces[i].given).max().unwrap_or(0);
            let (start, given) = self.fit(start, need, given);
            let mut ends = Vec::with_capacity(group.len());
            for &i in group {
                self.base = column;
                ends.push(self.place(i, start, given, rows)? + self.pieces[i].margins.1);
            }
            // An item that is as high as its row stays so.
            let row_end = ends.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let bottoms = group.iter().map(|&i| self.pieces[i].bottom + self.pieces[i].margins.1);
            let row_bottom = bottoms.fold(f64::NEG_INFINITY, f64::max);
            for (&i, end) in group.iter().zip(ends) {
                let piece = &mut self.pieces[i];
                let mut end = end - piece.margins.1;
                let stretched = matches!(piece.kind, Kind::Flow | Kind::Items { .. }) && !piece.fixed;
                if stretched && piece.bottom + piece.margins.1 > row_bottom - NEAR && row_end - piece.margins.1 > end {
                    end = row_end - piece.margins.1;
                    piece.end = end;
                    let from = piece.start;
                    self.base = column;
                    self.touch(from, end);
                }
                let piece = &self.pieces[i];
                let item = Above {
                    moved: end - piece.bottom,
                    end,
                    forced: piece.after == BreakBetween::Forced,
                };
                let same = |lane: &Lane| !lanes || lane.left == piece.left && lane.right == piece.right;
                let index = done.iter().position(same).unwrap_or_else(|| {
                    done.push(Lane::new(piece.left, piece.right));
                    done.len() - 1
                });
                done[index].push(piece.bottom, item);
            }
        }
        self.base = column;
        let all = || done.iter().flat_map(|lane| &lane.all).map(|(_, item)| item);
        let moved = all().map(|item| item.moved).reduce(f64::max);
        // Below the last items there may be room of the container, or nothing but their margins.
        let bottom = self.pieces[at].bottom - self.pieces[at].edges.1;
        let ends = order
            .iter()
            .map(|&i| self.pieces[i].bottom + self.pieces[i].margins.1.max(0.));
        let end = if ends.fold(f64::NEG_INFINITY, f64::max) >= bottom - NEAR {
            all().map(|item| item.end).reduce(f64::max)
        } else {
            moved.map(|moved| bottom + moved)
        };
        Ok(moved.zip(end))
    }

    /// How far down the first `n` columns of a row are used.
    pub fn used(&self, row: usize, n: usize) -> f64 {
        let kept = self.reach.iter().filter(|(place, _)| place.0 == row && place.1 < n);
        kept.map(|(_, reach)| *reach).fold(0., f64::max)
    }
}

/// How far finished items moved from the single column at most, the end of the last of them, and
/// whether a break is forced after one.
#[derive(Clone, Copy)]
struct Above {
    moved: f64,
    end: f64,
    forced: bool,
}

/// Finished items with the same extent along the lines.
struct Lane {
    left: f64,
    right: f64,
    /// Each with its bottom in the single column.
    all: Vec<(f64, Above)>,
    /// Those not yet in `above`, the one that ends first on top.
    items: BinaryHeap<Reverse<(i64, usize)>>,
    above: Option<Above>,
}

impl Lane {
    fn new(left: f64, right: f64) -> Self {
        Self {
            left,
            right,
            all: Vec::new(),
            items: BinaryHeap::new(),
            above: None,
        }
    }

    fn push(&mut self, bottom: f64, item: Above) {
        self.items.push(Reverse((in_total_order(bottom), self.all.len())));
        self.all.push((bottom, item));
    }

    /// What ends above a place in the single column. The places come from the top down.
    fn above(&mut self, top: f64) -> Option<Above> {
        while let Some(Reverse((_, index))) = self.items.peek()
            && let (bottom, item) = self.all[*index]
            && bottom <= top + NEAR
        {
            self.items.pop();
            self.above = Some(self.above.map_or(item, |above| Above {
                moved: above.moved.max(item.moved),
                end: above.end.max(item.end),
                forced: above.forced || item.forced,
            }));
        }
        self.above
    }
}

/// A key with the order of [`f64::total_cmp`].
fn in_total_order(value: f64) -> i64 {
    let bits = value.to_bits() as i64;
    bits ^ (((bits >> 63) as u64) >> 1) as i64
}

impl Piece {
    /// The margins that a break does not take away.
    fn float_margins(&self) -> (f64, f64) {
        if self.float == Float::None {
            (0., 0.)
        } else {
            self.margins
        }
    }

    /// Whether the flow goes on as if it was not there.
    fn absent(&self) -> bool {
        self.kind == Kind::Mark || self.out.is_some()
    }

    fn new(kind: Kind) -> Self {
        Self {
            kind,
            top: 0.,
            bottom: 0.,
            left: 0.,
            right: 0.,
            edges: (0., 0.),
            margins: (0., 0.),
            clips: false,
            clipped: f64::INFINITY,
            fixed: false,
            least: 0.,
            cap: f64::INFINITY,
            out: None,
            beside: false,
            columns: None,
            sides: 0.,
            node: None,
            float: Float::None,
            clear: Clear::None,
            root: false,
            before: BreakBetween::Auto,
            after: BreakBetween::Auto,
            avoids: false,
            lines: (1, 1),
            parts: Rc::default(),
            is_line: false,
            tail: 0.,
            lead: Need::default(),
            chain: Need::default(),
            given: 0,
            start: 0.,
            end: 0.,
            base: 0.,
            over: Vec::new(),
        }
    }
}

/// Whether a spanner in a box with this style stays in it: the box is the containing block of what
/// is fixed in it (css-multicol-1 §6.1).
pub(super) fn holds_spanners(style: &ComputedValues) -> bool {
    style.contain.any || style.is_transformed() || style.will_change.transform || !style.filter.is_empty()
}

/// A box has no round corners where it is cut, at its start or its end.
fn square_corners(style: &mut Arc<ComputedValues>, mode: WritingMode, (start, end): (bool, bool)) {
    const NONE: ComputedCornerRadius = ComputedCornerRadius::ZERO;
    let round = |s: &ComputedValues| {
        let top = s.border_top_left_radius != NONE || s.border_top_right_radius != NONE;
        top || s.border_bottom_left_radius != NONE || s.border_bottom_right_radius != NONE
    };
    if !(start || end) || !round(style) {
        return;
    }
    let style = Arc::make_mut(style);
    // Which corners are at the start of the block axis: top left, top right, bottom left.
    let at_start = match mode {
        WritingMode::HorizontalTb => [true, true, false],
        WritingMode::VerticalRl | WritingMode::SidewaysRl => [false, true, false],
        _ => [true, false, true],
    };
    let square = |corner: bool| if corner { start } else { end };
    if square(at_start[0]) {
        style.border_top_left_radius = NONE;
    }
    if square(at_start[1]) {
        style.border_top_right_radius = NONE;
    }
    if square(at_start[2]) {
        style.border_bottom_left_radius = NONE;
    }
    if square(mode != WritingMode::HorizontalTb && !at_start[0]) {
        style.border_bottom_right_radius = NONE;
    }
}

/// Whether it is a positioned box in its place.
fn stands_beside(f: &Fragment) -> bool {
    matches!(f, Fragment::Box(b) if b.style.position.is_absolute() && !crate::positioned::is_placeholder(b))
}

fn node_of(f: &Fragment) -> Option<NodeId> {
    match f {
        Fragment::Box(b) => b.node,
        _ => None,
    }
}

/// A place as a key to look for.
fn float_end(bottom: f64) -> i64 {
    (bottom * 1024.) as i64
}

fn together(style: &ComputedValues) -> (usize, usize) {
    (style.orphans.max(1) as usize, style.widows.max(1) as usize)
}

fn joined(a: BreakBetween, b: BreakBetween) -> BreakBetween {
    match (a, b) {
        (BreakBetween::Forced, _) | (_, BreakBetween::Forced) => BreakBetween::Forced,
        (BreakBetween::Avoid, _) | (_, BreakBetween::Avoid) => BreakBetween::Avoid,
        _ => BreakBetween::Auto,
    }
}

fn kind_of(b: &BoxFragment, mode: WritingMode, item: bool, spans: bool) -> Kind {
    let style = &b.style;
    match b.kind {
        FragmentKind::Placeholder(_) | FragmentKind::FlexPlaceholder(..) | FragmentKind::GridPlaceholder(..) => {
            return Kind::Mark;
        }
        _ if spans
            && !style.position.is_absolute()
            && style.column_span == ColumnSpan::All
            && style.float == Float::None =>
        {
            return Kind::Spanner;
        }
        FragmentKind::Block | FragmentKind::AnonymousBlock => {}
        FragmentKind::InlineBlock if item || style.position.is_absolute() => {}
        _ => return Kind::Whole,
    }
    if style.writing_mode != mode
        || style.is_scroll_container()
        || style.contain.size
        || is_multicol(style)
        || b.border_gap.is_some()
        || control(b)
    {
        return Kind::Whole;
    }
    match style.display {
        // an inline box around blocks is cut like them
        Display::Block | Display::ListItem | Display::FlowRoot | Display::InlineBlock | Display::Inline => Kind::Flow,
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid => {
            // Grid lanes are grids by now. Where they are rows, items beside each other share them.
            let lanes = style.grid_flow.lanes && !style.grid_flow.column;
            Kind::Items {
                lanes: lanes || stacked(style),
            }
        }
        _ => Kind::Whole,
    }
}

/// Whether a box shows the value of a form control, which has no text of its own node otherwise.
fn control(b: &BoxFragment) -> bool {
    let shown = |children: &[Fragment]| {
        children.iter().any(|f| match f {
            Fragment::Line(l) => l
                .children
                .iter()
                .any(|f| matches!(f, Fragment::Text(t) if t.node.is_some() && t.node == b.node)),
            _ => false,
        })
    };
    b.style.text_field
        || shown(&b.children)
        || b.children
            .iter()
            .any(|f| matches!(f, Fragment::Box(inner) if inner.node.is_none() && shown(&inner.children)))
}

/// Whether the lines of a flex container have heights of their own, whatever that of the container
/// is.
fn lines_of_their_own(style: &ComputedValues) -> bool {
    let flex = matches!(style.display, Display::Flex | Display::InlineFlex);
    flex && (stacked(style) || style.used_flex_wrap() != FlexWrap::Nowrap)
}

/// Whether the lines of a flex container stand beside each other in the block direction.
fn stacked(style: &ComputedValues) -> bool {
    matches!(style.display, Display::Flex | Display::InlineFlex) && !style.flex_direction.row()
}

/// Cuts the fragments where [`Walk::solve`] put their pieces.
pub(super) struct Cutter<'a> {
    pub walk: &'a Walk,
    pub budget: &'a mut Budget,
    pub measurements: &'a mut BlockMeasurements,
    /// The slices of the spanners found on the way, each with its top in the container.
    pub spanners: Vec<Vec<(f64, Fragment)>>,
}

impl Cutter<'_> {
    pub fn root(&mut self, children: Vec<Fragment>) -> Vec<(Place, Fragment)> {
        let parts = &self.walk.pieces[0].parts;
        let mut out = Vec::new();
        for (child, &at) in children.into_iter().zip(parts.iter()) {
            out.extend(self.cut(child, at, 0.));
        }
        out
    }

    /// The slices of a fragment, each with its block position from the top of its column. `y` is
    /// the content top of its parent in the single column.
    fn cut(&mut self, mut f: Fragment, at: usize, y: f64) -> Vec<(Place, Fragment)> {
        let walk = self.walk;
        let piece = &walk.pieces[at];
        // Reuse restores only the measured y, and a box dealt into columns may have another
        // width, sliced descendants or a marker on its last line.
        if let Fragment::Box(b) = &f
            && let Some(node) = b.node
        {
            self.measurements.measured.remove(&node);
        }
        if piece.kind == Kind::Spanner {
            let slices = match walk.spanned.get(self.spanners.len()) {
                Some(inner) => self.arranged(inner),
                None => {
                    move_down(&mut f, y - piece.top);
                    vec![(piece.start, f)]
                }
            };
            self.spanners.push(slices);
            return Vec::new();
        }
        let Fragment::Box(b) = &mut f else {
            let (place, start, _) = walk.column_from(piece.base, piece.start);
            move_down(&mut f, piece.start - start - (piece.top - y));
            return vec![(place, f)];
        };
        if matches!(piece.kind, Kind::Whole | Kind::Mark) {
            let (place, start, _) = walk.column_from(piece.base, piece.start);
            move_down(&mut f, piece.start - start - (piece.top - y));
            return vec![(place, f)];
        }
        let content = y + f64::from(b.content.y);
        let mut groups: BTreeMap<Place, Slice> = BTreeMap::new();
        for (place, from, to) in walk.slices(piece.base, piece.start, piece.end) {
            groups.entry(place).or_default().0 = Some((from, to));
        }
        for (place, by) in &piece.over {
            if let Some((Some((_, to)), _)) = groups.get_mut(place) {
                *to += by;
            }
        }
        let first = walk.column_from(piece.base, piece.start).0;
        let last = groups.last_key_value().map_or(first, |(&place, _)| place);
        let children = std::mem::take(Arc::make_mut(&mut b.children));
        if let Kind::Columns(inner) = piece.kind
            && let Some(inner) = &walk.inner[inner]
        {
            let (_, start, next) = walk.column_from(piece.base, piece.start);
            let positioned: HashSet<NodeId> = children
                .iter()
                .filter(|f| stands_beside(f))
                .filter_map(node_of)
                .collect();
            for (track, slice) in self.nested(inner, next - start) {
                // The place of a box that has been positioned since.
                if matches!(&slice, Fragment::Box(b) if crate::positioned::is_placeholder(b))
                    && node_of(&slice).is_some_and(|node| positioned.contains(&node))
                {
                    continue;
                }
                let place = (first.0, first.1 + track);
                groups.entry(place).or_default().1.push(slice);
            }
        }
        let nested = matches!(piece.kind, Kind::Columns(_));
        let children = children.into_iter().filter(|f| !nested || stands_beside(f));
        for (child, &part) in children.zip(piece.parts.iter()) {
            if nested && walk.pieces[part].out.is_none() {
                continue;
            }
            for (place, slice) in self.cut(child, part, content) {
                groups.entry(place).or_default().1.push(slice);
            }
        }
        let count = groups.len();
        let mut out = Vec::with_capacity(count);
        for (i, (place, (extent, mut kids))) in groups.into_iter().enumerate() {
            if !self.take_slice(b, i, count) {
                break;
            }
            let mut slice = b.clone();
            // What a box of a fixed height cannot hold goes on in columns past its end.
            let (from, to) = extent.unwrap_or_default();
            let cut = (extent.is_none() || place != first, extent.is_none() || place != last);
            square_corners(&mut slice.style, walk.mode, cut);
            if cut.0 {
                (slice.border.top, slice.padding.top, slice.margin.top) = (0., 0., 0.);
            }
            if cut.1 {
                (slice.border.bottom, slice.padding.bottom, slice.margin.bottom) = (0., 0., 0.);
            }
            let top = from as f32 + slice.border.top + slice.padding.top;
            let bottom = to as f32 - slice.border.bottom - slice.padding.bottom;
            for kid in &mut kids {
                move_down(kid, -f64::from(top));
            }
            slice.content.y = top;
            if count > 1 || (piece.end - piece.start - (piece.bottom - piece.top)).abs() > 0.001 {
                slice.content.height = (bottom - top).max(0.);
            }
            slice.children = Arc::new(kids);
            out.push((place, Fragment::Box(slice)));
        }
        out
    }

    /// What a container inside holds, each part with its place on the columns around it.
    fn arranged(&mut self, inner: &Inner) -> Vec<(f64, Fragment)> {
        let mut cutter = Cutter {
            walk: &inner.walk,
            budget: self.budget,
            measurements: self.measurements,
            spanners: Vec::new(),
        };
        let slices = cutter.root(inner.container.children.clone());
        let spanners = cutter.spanners;
        inner
            .container
            .arrange(&inner.walk, slices, spanners, None, self.budget)
    }

    /// The same, each part with how many columns after the first it stands and placed from the top
    /// of that.
    fn nested(&mut self, inner: &Inner, first: f64) -> Vec<(usize, Fragment)> {
        let placed = self.arranged(inner);
        let height = inner.walk.rows[0].wrap.map_or(f64::INFINITY, |wrap| wrap.tracks.height);
        let place = |(top, mut slice): (f64, Fragment)| {
            let track = ((top + NEAR) / height).floor().max(0.);
            // the first column may be lower than the others, and ends where they do
            let above = if track > 0. {
                track * height
            } else {
                (height - first).max(0.)
            };
            move_down(&mut slice, if height.is_finite() { top - above } else { top });
            (track as usize, slice)
        };
        placed.into_iter().map(place).collect()
    }

    /// The single-column pass already charged one box to the document.
    /// A split node's own limit applies to all its slices, including the first.
    fn take_slice(&mut self, b: &BoxFragment, index: usize, count: usize) -> bool {
        count == 1 || (self.budget.take_node(b.node, 1) && (index == 0 || self.budget.take(1, 0)))
    }
}

impl Walk {
    /// The columns between two places, each with the part of it, from its top.
    fn slices(&self, base: f64, from: f64, to: f64) -> Vec<(Place, f64, f64)> {
        let mut out = Vec::new();
        let (first, ..) = self.column_from(base, from);
        for (index, row) in self.rows.iter().enumerate().skip(first.0) {
            if index > first.0 && row.start > to + NEAR {
                break;
            }
            // The first part may stick out above its column.
            let mut at = if index == first.0 { from } else { row.start };
            let stop = to.min(row.stop).max(at);
            loop {
                let ((_, k), start, end) = self.column_from(base, at);
                let until = stop.min(end);
                out.push(((index, k), at - start, until - start));
                if stop <= end + NEAR {
                    break;
                }
                at = end;
            }
        }
        out
    }
}

/// The boxes of the spanners in what the piece at `at` holds, in order.
fn spanners_in(children: &[Fragment], walk: &Walk, at: usize, out: &mut Vec<BoxFragment>) {
    for (child, &part) in children.iter().zip(walk.pieces[at].parts.iter()) {
        if let Fragment::Box(b) = child {
            match walk.pieces[part].kind {
                Kind::Spanner => out.push(b.clone()),
                Kind::Flow => spanners_in(&b.children, walk, part, out),
                _ => {}
            }
        }
    }
}

fn move_down(f: &mut Fragment, by: f64) {
    let by = by as f32;
    match f {
        Fragment::Box(b) => b.content.y += by,
        Fragment::Line(l) => l.rect.y += by,
        Fragment::Text(t) => t.rect.y += by,
    }
}
