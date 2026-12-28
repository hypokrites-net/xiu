//! Screen cells to physical-pixel rectangles. Atlas lookup happens after these three
//! layers are built, so grouping glyphs by atlas page cannot reorder the layers.

use std::ops::Range;
use xiu_core::grid::{CellSize, Margins, cell_origin};
use xiu_scheme::Theme;
use xiu_term::cell::{Cell, Color, Underline, flags};
use xiu_term::select::Match;
use xiu_term::{CursorShape, LineSize, Term};

use crate::contrast::{legible, luminance, mix, readable, strength};
use crate::glass::Glass;
use crate::glyphs::Face;
use crate::viewport::{Row, TermExtras, Viewport, composition_start, matches_in, preedit_cells};

/// Presentation state owned by the tab or line shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellLook {
    /// A stable, distinct ID for each terminal: zero for the window's console, others for the tabs. The last
    /// number there is belongs to the painter's line shell.
    pub identity: u64,
    pub cursor_visible: bool,
    /// The current cursor blink phase. Steady cursors ignore it.
    pub blink_on: bool,
}

impl CellLook {
    pub const LINE_SHELL: Self = Self {
        identity: u64::MAX,
        cursor_visible: true,
        blink_on: true,
    };

    /// Whether the cursor's row is on screen at this scroll position.
    pub fn cursor_in_view(term: &Term, scroll_top: Option<u64>) -> bool {
        let extras = TermExtras {
            scroll_top,
            ..TermExtras::default()
        };
        Viewport::new(term, extras).cursor_row(term).is_some()
    }

    pub(crate) fn shows_cursor(self, term: &Term, focused: bool, blinks: bool) -> bool {
        self.cursor_visible && term.modes().cursor_visible && (!focused || !blinks || self.blink_on)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlyphRef {
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub face: Face,
    /// The row's line size: a double glyph is rasterized at its single size and stretched over its rectangle (only
    /// its top or bottom half on a double-height row), as xterm draws DECDWL and DECDHL.
    pub size: LineSize,
    source: GlyphText,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GlyphText {
    Cell,
    Preedit(usize, usize),
    Time(char),
}

impl GlyphRef {
    #[cfg(test)]
    pub fn text<'a>(self, term: &Term, scratch: &'a mut String) -> &'a str {
        self.visible_text(term, None, "", scratch)
    }

    pub fn visible_text<'a>(
        self,
        term: &Term,
        source: Option<Row>,
        preedit: &'a str,
        scratch: &'a mut String,
    ) -> &'a str {
        match self.source {
            GlyphText::Preedit(start, end) => return &preedit[start..end],
            GlyphText::Time(c) => {
                scratch.clear();
                scratch.push(c);
                return scratch;
            }
            GlyphText::Cell => {}
        }
        let row = source.unwrap_or_else(|| Row::screen(term, self.row));
        scratch.clear();
        row.cell_text(term, &row.cells[self.col], scratch);
        scratch
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellInstance {
    pub rect: [f32; 4],
    pub tint: [f32; 4],
    pub glyph: Option<GlyphRef>,
}

#[derive(Debug, Default)]
pub struct CellLayers {
    pub back: Vec<CellInstance>,
    pub text: Vec<CellInstance>,
    pub front: Vec<CellInstance>,
}

pub(crate) const ACCENT: [u8; 3] = [126, 200, 255];
/// The accent's dark counterpart: one of the two is readable on any ground.
const SHADE: Rgb = [0, 30, 60];
/// The selection's strength, of 255: the least that shows the accent on black. Without a scheme
/// the window is black where nothing is painted, whatever the palette's own ground is.
const SELECTION: u8 = 118;
/// The window's own ground, where no cell paints one.
const GROUND: Rgb = [0; 3];
/// The most light a scheme leaves under the text, in levels ([`crate::paint`] dims it so).
const SCHEME_LIGHT: f32 = 56.;

type Rgb = [u8; 3];

#[derive(Clone, Copy)]
struct Ink {
    fg: Rgb,
    bg: Rgb,
    solid_bg: bool,
    /// Its ground has the colour that the tab's own ground has.
    on_ground: bool,
}

impl Ink {
    fn of(term: &Term, cell: &Cell) -> Self {
        let reverse = term.modes().reverse;
        // DECSCNM swaps just the two defaults. SGR inverse then swaps the resolved pair.
        let mut fg = term.color_of(cell.fg, !reverse);
        let mut bg = term.color_of(cell.bg, reverse);
        let inverse = cell.flags & flags::INVERSE != 0;
        if inverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.flags & flags::FAINT != 0 {
            fg = std::array::from_fn(|i| fg[i].midpoint(bg[i]));
        }
        Self {
            fg,
            bg,
            solid_bg: cell.bg != Color::DEFAULT
                || inverse
                || reverse
                || term.background_override().is_some(),
            // A program that fills the window with its own theme says that colour once for the
            // window and again for each cell: that is the ground, not a mark on it.
            on_ground: !inverse && !reverse && bg == term.color_of(Color::DEFAULT, false),
        }
    }
}

/// The selection above a cell.
struct Selected {
    tint: Rgb,
    alpha: u8,
    /// The luminance of the cell's ground under the tint.
    ground: f32,
    /// The colour the ink needs above the tint, where it is not readable through it.
    ink: Option<Rgb>,
}

/// What is drawn of a cell: a box, with its alpha, and the colour of the ink above it.
struct Drawn {
    back: Option<(Rgb, u8)>,
    ink: Option<Rgb>,
    /// The luminance of a ground that an underline of its own colour has to be readable on too.
    ground: Option<f32>,
}

fn underline(flags: u16) -> Underline {
    match (flags & flags::UL_MASK) >> flags::UL_SHIFT {
        1 => Underline::Single,
        2 => Underline::Double,
        3 => Underline::Curly,
        4 => Underline::Dotted,
        5 => Underline::Dashed,
        _ => Underline::None,
    }
}

/// Whether a line is drawn under, through or over the cell.
fn lined(cell: &Cell) -> bool {
    underline(cell.flags) != Underline::None || cell.flags & (flags::STRIKE | flags::OVERLINE) != 0
}

fn face(flags: u16) -> Face {
    match (flags & flags::BOLD != 0, flags & flags::ITALIC != 0) {
        (false, false) => Face::Regular,
        (true, false) => Face::Bold,
        (false, true) => Face::Italic,
        (true, true) => Face::BoldItalic,
    }
}

fn has_ink(c: char) -> bool {
    !c.is_whitespace() && !c.is_control() && !xiu_term::default_ignorable(c)
}

fn glyph(
    term: &Term,
    source: Row,
    row: usize,
    col: usize,
    cell: &Cell,
    cluster: &mut String,
) -> Option<GlyphRef> {
    if cell.flags & (flags::SPACER | flags::LEADING | flags::INVISIBLE) != 0 {
        return None;
    }
    let visible = if let Some(c) = cell.char() {
        has_ink(c)
    } else {
        cluster.clear();
        source.cell_text(term, cell, cluster);
        cluster.chars().any(has_ink)
    };
    visible.then(|| GlyphRef {
        row,
        col,
        width: (1 + usize::from(cell.is_wide())).min(term.cols() - col),
        face: face(cell.flags),
        size: source.size,
        source: GlyphText::Cell,
    })
}

#[derive(Clone, Copy)]
pub struct Grid {
    pub cell: CellSize,
    pub margins: Margins,
    pub scale: f64,
    pub srgb: bool,
    /// The window's ground lets through what is behind it ([`crate::glass`]); none in a solid
    /// window, whose cells are prepared as ever.
    pub glass: Option<Glass>,
    /// A scheme's light can be under the letters.
    pub lit: bool,
}

/// The last answer of [`strength`]: the cells of a row mostly share their colours.
#[derive(Default)]
struct Asked(std::cell::Cell<Option<((Rgb, Rgb), u8)>>);

impl Asked {
    fn strength(&self, ink: Rgb, ground: Rgb, least: u8, behind: f32) -> u8 {
        if let Some((pair, known)) = self.0.get()
            && pair == (ink, ground)
        {
            return known;
        }
        let found = strength(ink, ground, least, behind);
        self.0.set(Some(((ink, ground), found)));
        found
    }
}

impl Grid {
    #[cfg(test)]
    pub fn flat(cell: CellSize, scale: f64) -> Self {
        Self {
            cell,
            margins: Margins::even(0),
            scale,
            srgb: false,
            glass: None,
            lit: false,
        }
    }

    /// More of the window's ground under the letters of a row that stand on it, where they
    /// could not be read on what a see-through ground lets through: each run of such cells gets
    /// a box of the ground, as strong as its ink needs. A single empty cell between two of them
    /// is bridged, so a line of words has one ground.
    fn plates(
        self,
        glass: Glass,
        term: &Term,
        source: Row,
        row: usize,
        cluster: &mut String,
        back: &mut Vec<CellInstance>,
    ) {
        let base = glass.strength();
        let cells = &source.cells[..shown_cols(source.cells.len(), source.size)];
        let asked = Asked::default();
        // For each cell on the window's ground how much of it the cell needs (0: no letter).
        let mut needs: Vec<Option<u8>> = Vec::with_capacity(cells.len());
        for (col, cell) in cells.iter().enumerate() {
            if cell.is_spacer() {
                needs.push(needs.last().copied().flatten());
                continue;
            }
            let ink = Ink::of(term, cell);
            needs.push((!ink.solid_bg).then(|| {
                let lettered = cell.flags & flags::INVISIBLE == 0
                    && (lined(cell) || glyph(term, source, row, col, cell, cluster).is_some());
                if lettered {
                    asked.strength(ink.fg, GROUND, base, self.behind(glass))
                } else {
                    0
                }
            }));
        }
        for col in 1..needs.len().saturating_sub(1) {
            if let (Some(left), Some(0), Some(right)) = (needs[col - 1], needs[col], needs[col + 1])
                && left > 0
                && right > 0
            {
                needs[col] = Some(left.min(right));
            }
        }
        let mut plate = Run::new();
        for col in 0..=needs.len() {
            let more = needs.get(col).copied().flatten().filter(|n| *n > base);
            plate.change(col, more, |cols, needed| {
                let rect = self.sized_rect(row, cols, source.size);
                back.push(self.plate(base, needed, rect));
            });
        }
    }

    /// The lightest there can be behind the window's ground, in levels: a white desktop, and a
    /// scheme's light on the ground, counted as light behind it.
    fn behind(self, glass: Glass) -> f32 {
        let share = f32::from(glass.strength()) / 255.;
        if self.lit && share < 1. {
            255. + SCHEME_LIGHT * share / (1. - share)
        } else {
            255.
        }
    }

    /// A box of the window's ground that brings it from `base` to `needed`, of 255.
    fn plate(self, base: u8, needed: u8, rect: [u32; 4]) -> CellInstance {
        let over = u32::from(needed - base) * 255;
        let alpha = over.div_ceil(u32::from(255 - base)).min(255);
        let mut quad = self.instance(rect, GROUND, None);
        quad.tint[3] = alpha as f32 / 255.;
        quad
    }

    /// How strong a cell's own ground is drawn, of 255: all of it, unless it has the colour of
    /// the tab's ground or the window lets such cells through too. Then it is as strong as the
    /// window's ground, and stronger under a letter that needs it.
    fn own_ground(self, ink: Ink, cell: &Cell, asked: &Asked) -> u8 {
        let Some(glass) = self.glass.filter(|glass| glass.cells || ink.on_ground) else {
            return 255;
        };
        let base = glass.strength();
        let lettered = cell.flags & (flags::SPACER | flags::LEADING | flags::INVISIBLE) == 0
            && cell.char().is_none_or(has_ink);
        if !(glass.readable && lettered) {
            return base;
        }
        // Behind it is the window's ground, and what that lets through of a white desktop and
        // of a scheme's light.
        let through = self.behind(glass) * (1. - f32::from(base) / 255.);
        asked.strength(ink.fg, ink.bg, base, through)
    }

    fn rect(self, row: usize, cols: Range<usize>) -> [u32; 4] {
        let (x, y) = cell_origin(row, cols.start, self.cell, self.margins);
        [x, y, cols.len() as u32 * self.cell.width, self.cell.height]
    }

    /// [`Grid::rect`] for columns of a row of line size `size`: a double row's cells are two columns wide.
    fn sized_rect(self, row: usize, cols: Range<usize>, size: LineSize) -> [u32; 4] {
        if size.is_double() {
            self.rect(row, 2 * cols.start..2 * cols.end)
        } else {
            self.rect(row, cols)
        }
    }

    fn instance(self, rect: [u32; 4], rgb: Rgb, glyph: Option<GlyphRef>) -> CellInstance {
        let [r, g, b] = Theme::colour(rgb, self.srgb);
        CellInstance {
            rect: rect.map(|n| n as f32),
            tint: [r, g, b, 1.0],
            glyph,
        }
    }

    fn thickness(self) -> u32 {
        (self.scale.max(1.0).round() as u32).min(self.cell.height)
    }

    fn draw_underline(
        self,
        rect: [u32; 4],
        style: Underline,
        rgb: Rgb,
        front: &mut Vec<CellInstance>,
    ) {
        let [x, y, width, height] = rect;
        let t = self.thickness();
        let bottom = y + height - t;
        let mut line = |x, y, width| front.push(self.instance([x, y, width, t], rgb, None));
        match style {
            Underline::None => {}
            Underline::Single => line(x, bottom, width),
            Underline::Double => {
                let upper = y + height.saturating_sub(3 * t);
                if upper < bottom {
                    line(x, upper, width);
                }
                line(x, bottom, width);
            }
            Underline::Curly => {
                // Alternate two-thickness steps between the bottom two bands.
                let upper = y + height.saturating_sub(2 * t);
                for (i, dx) in (0..width).step_by((2 * t) as usize).enumerate() {
                    line(
                        x + dx,
                        if i % 2 == 0 { upper } else { bottom },
                        (2 * t).min(width - dx),
                    );
                }
            }
            Underline::Dotted | Underline::Dashed => {
                let (ink, gap) = if style == Underline::Dotted {
                    (t, t)
                } else {
                    (3 * t, 2 * t)
                };
                for dx in (0..width).step_by((ink + gap) as usize) {
                    line(x + dx, bottom, ink.min(width - dx));
                }
            }
        }
    }
}

/// An independent run for each kind of rectangle. A colour or style change in one
/// does not break a run of another kind (e.g. an underline beneath two backgrounds).
struct Run<T> {
    start: usize,
    value: Option<T>,
}

impl<T: Copy + PartialEq> Run<T> {
    fn new() -> Self {
        Self {
            start: 0,
            value: None,
        }
    }

    fn change(&mut self, col: usize, next: Option<T>, draw: impl FnOnce(Range<usize>, T)) {
        if self.value != next {
            if let Some(value) = self.value {
                draw(self.start..col, value);
            }
            self.start = col;
            self.value = next;
        }
    }
}

/// Append one row's background, glyph and decoration instances. The cursor is appended
/// after *all* rows.
fn prepare_row(
    term: &Term,
    source: Row,
    row: usize,
    grid: Grid,
    cluster: &mut String,
    out: &mut CellLayers,
) {
    let cols = 0..shown_cols(source.cells.len(), source.size);
    if let Some(glass) = grid.glass.filter(|glass| glass.readable) {
        grid.plates(glass, term, source, row, cluster, &mut out.back);
    }
    let asked = Asked::default();
    let drawn = |cell: &Cell| {
        let ink = Ink::of(term, cell);
        Drawn {
            back: ink
                .solid_bg
                .then(|| (ink.bg, grid.own_ground(ink, cell, &asked))),
            ink: Some(ink.fg),
            ground: None,
        }
    };
    draw_cells(term, source, (row, cols), grid, cluster, out, drawn);
}

/// Append what `drawn` says of each cell of `cols`. The final column boundary closes any
/// remaining runs.
fn draw_cells(
    term: &Term,
    source: Row,
    (row, cols): (usize, Range<usize>),
    grid: Grid,
    cluster: &mut String,
    out: &mut CellLayers,
    drawn: impl Fn(&Cell) -> Drawn,
) {
    let mut background = Run::new();
    let mut under = Run::new();
    let mut strike = Run::new();
    let mut over = Run::new();
    let cells = &source.cells[..cols.end];
    let rect = |cols: Range<usize>| grid.sized_rect(row, cols, source.size);
    for col in cols.start..=cols.end {
        let mut bg = None;
        let mut ul = None;
        let mut strike_colour = None;
        let mut over_colour = None;
        if let Some(cell) = cells.get(col) {
            if cell.is_spacer() {
                // The first half owns the pen and spans both columns, including its decorations.
                continue;
            }
            let Drawn { back, ink, ground } = drawn(cell);
            bg = back;
            if let Some(ink) = ink.filter(|_| cell.flags & flags::INVISIBLE == 0) {
                let style = underline(cell.flags);
                if style != Underline::None {
                    let (colour, _) = source.decoration(term, cell);
                    ul = Some((
                        style,
                        if colour == Color::DEFAULT {
                            ink
                        } else {
                            let own = term.color_of(colour, true);
                            ground.map_or(own, |ground| legible(own, ground))
                        },
                    ));
                }
                strike_colour = (cell.flags & flags::STRIKE != 0).then_some(ink);
                over_colour = (cell.flags & flags::OVERLINE != 0).then_some(ink);
                if let Some(g) = glyph(term, source, row, col, cell, cluster) {
                    out.text.push(grid.instance(
                        rect(col..col + g.width.min(cells.len() - col)),
                        ink,
                        Some(g),
                    ));
                }
            }
        }
        background.change(col, bg, |cols, (rgb, alpha)| {
            let mut quad = grid.instance(rect(cols), rgb, None);
            quad.tint[3] = f32::from(alpha) / 255.;
            out.back.push(quad);
        });
        under.change(col, ul, |cols, (style, rgb)| {
            grid.draw_underline(rect(cols), style, rgb, &mut out.front)
        });
        strike.change(col, strike_colour, |cols, rgb| {
            let [x, y, w, h] = rect(cols);
            let t = grid.thickness();
            out.front
                .push(grid.instance([x, y + (h / 2).min(h - t), w, t], rgb, None));
        });
        over.change(col, over_colour, |cols, rgb| {
            let [x, y, w, _] = rect(cols);
            out.front
                .push(grid.instance([x, y, w, grid.thickness()], rgb, None));
        });
    }
}

fn prepare_cursor(
    term: &Term,
    look: CellLook,
    view: Viewport,
    grid: Grid,
    cluster: &mut String,
    front: &mut Vec<CellInstance>,
) {
    let Some(row) = view.cursor_row(term) else {
        return;
    };
    let (shape, blinks) = term.cursor_style();
    if !look.shows_cursor(term, view.extras.focused, blinks) {
        return;
    }
    let cursor = term.cursor();
    let cells = term.row_cells(cursor.row);
    let col = if cells[cursor.col].is_spacer() {
        cursor.col.saturating_sub(1)
    } else {
        cursor.col
    };
    let cell = &cells[col];
    let ink = Ink::of(term, cell);
    let selected = term
        .selected_ranges(view.first_line + row as u64)
        .any(|cols| cols.contains(&col));
    let colour = legible(
        term.default_colors().2,
        if selected {
            grid.selected(ink).ground
        } else {
            luminance(ink.bg)
        },
    );
    let size = term.line_size(cursor.row);
    let shown = if size.is_double() {
        cells.len() / 2
    } else {
        cells.len()
    };
    let width = (1 + usize::from(cell.is_wide())).min(shown.max(col + 1) - col);
    let [x, y, w, h] = grid.sized_rect(row, col..col + width, size);
    if let Some(glass) = grid.glass.filter(|glass| glass.readable)
        && !selected
    {
        // The empty cells beside the cursor, and its own, get the ground it needs to be found
        // on what is let through. Cells with ink have theirs already.
        let base = glass.strength();
        let needed = strength(colour, GROUND, base, grid.behind(glass));
        let line = view.first_line + row as u64;
        let source = Row::screen(term, cursor.row);
        let marked = |at: usize| {
            let found = matches_in(view.extras.matches, line, line).iter();
            let mut found = found.map(|m| found_cols(m, line, source));
            found.any(|cols| cols.contains(&at))
                || term.selected_ranges(line).any(|cols| cols.contains(&at))
        };
        let end = (col + width + 1).min(shown);
        let near = cells.iter().enumerate().take(end);
        for (at, cell) in near.skip(col.saturating_sub(1)) {
            let empty = !cell.is_spacer()
                && !lined(cell)
                && !Ink::of(term, cell).solid_bg
                && glyph(term, source, row, at, cell, cluster).is_none();
            if needed > base && empty && !marked(at) {
                let rect = grid.sized_rect(row, at..at + 1, size);
                front.push(grid.plate(base, needed, rect));
            }
        }
    }
    if !view.extras.focused {
        let t = grid.thickness().min(w).max(1);
        for edge in [
            [x, y, w, t],
            [x, y + h - t, w, t],
            [x, y, t, h],
            [x + w - t, y, t, h],
        ] {
            front.push(grid.instance(edge, colour, None));
        }
        return;
    }
    let rect = match shape {
        CursorShape::Block => [x, y, w, h],
        CursorShape::Underline => {
            let t = ((2.0 * grid.scale).round() as u32).max(2).min(h);
            [x, y + h - t, w, t]
        }
        CursorShape::Bar => [x, y, (grid.scale.round() as u32).max(1).min(w), h],
    };
    front.push(grid.instance(rect, colour, None));
    if shape == CursorShape::Block
        && let Some(g) = glyph(term, Row::screen(term, cursor.row), row, col, cell, cluster)
    {
        front.push(grid.instance(rect, legible(ink.bg, luminance(colour)), Some(g)));
    }
}

/// The columns of the row `line` that a match of the search covers. Its end column denotes a
/// lead cell, whose continuation belongs to the same match, even on expanded history.
fn found_cols(m: &Match, line: u64, source: Row) -> Range<usize> {
    let cells = &source.cells[..shown_cols(source.cells.len(), source.size)];
    let start = if m.start.line == line { m.start.col } else { 0 };
    let end = if m.end.line == line && m.end.col < cells.len() {
        (m.end.col + 1 + usize::from(cells[m.end.col].is_wide())).min(cells.len())
    } else {
        cells.len()
    };
    start..end
}

/// The columns a row of `cols` cells shows at line size `size`: the first half on a double row. The rest are kept,
/// unshown (xterm).
fn shown_cols(cols: usize, size: LineSize) -> usize {
    if size.is_double() {
        (cols / 2).max(1).min(cols)
    } else {
        cols
    }
}

impl Grid {
    fn gutter(self, row: usize, epoch: u64, arrival: u64, out: &mut CellLayers) {
        const INK: Rgb = [164, 169, 177];
        if arrival == 0 {
            return;
        }
        let mut gutter = self;
        gutter.margins.left -= TermExtras::TIME_COLS * self.cell.width;
        let ms = epoch.saturating_add(arrival) % 86_400_000;
        let stamp = format!(
            "{:02}:{:02}:{:02}.{:03}",
            ms / 3_600_000,
            ms / 60_000 % 60,
            ms / 1_000 % 60,
            ms % 1_000,
        );
        if let Some(glass) = self.glass.filter(|glass| glass.readable) {
            let base = glass.strength();
            let needed = strength(INK, GROUND, base, self.behind(glass));
            if needed > base {
                let rect = gutter.rect(row, 0..stamp.len());
                out.back.push(self.plate(base, needed, rect));
            }
        }
        for (col, c) in stamp.chars().enumerate() {
            out.text.push(self.instance(
                gutter.rect(row, col..col + 1),
                INK,
                Some(GlyphRef {
                    row,
                    col,
                    width: 1,
                    face: Face::Regular,
                    size: LineSize::Single,
                    source: GlyphText::Time(c),
                }),
            ));
        }
    }

    /// Find's end column denotes a lead cell. Its continuation belongs to the
    /// same match, even on expanded history. Shade overlaps only once and give
    /// the active match an additional layer.
    fn find(self, view: Viewport, row: usize, source: Row, front: &mut Vec<CellInstance>) {
        let line = view.first_line + row as u64;
        let size = source.size;
        let mut painted = 0;
        let mut shade = |cols: Range<usize>, alpha| {
            if !cols.is_empty() {
                let mut quad =
                    self.instance(self.sized_rect(row, cols, size), [250, 200, 100], None);
                quad.tint[3] = alpha;
                front.push(quad);
            }
        };
        for m in matches_in(view.extras.matches, line, line) {
            let Range { start, end } = found_cols(m, line, source);
            shade(start.max(painted)..end, 0.2);
            painted = painted.max(end);
            if view.extras.current_match == Some(*m) {
                shade(start..end, 0.4);
            }
        }
    }

    /// The luminance of `under` with `over` blended on it, as the target does it.
    fn blended(self, under: Rgb, over: Rgb, alpha: u8) -> f32 {
        if self.srgb {
            let alpha = f32::from(alpha) / 255.;
            return luminance(under) * (1. - alpha) + luminance(over) * alpha;
        }
        luminance(mix(under, over, alpha))
    }

    /// The accent, or its dark counterpart on a ground too light for it, stronger where the
    /// cell's ground needs it to show.
    fn selected(self, ink: Ink) -> Selected {
        let under = luminance(ink.bg);
        let tint = if readable(luminance(ACCENT), under) {
            ACCENT
        } else {
            SHADE
        };
        let alpha = (SELECTION..255)
            .step_by(8)
            .find(|&alpha| readable(self.blended(ink.bg, tint, alpha), under))
            .unwrap_or(255);
        let ground = self.blended(ink.bg, tint, alpha);
        let through = self.blended(ink.fg, tint, alpha);
        Selected {
            tint,
            alpha,
            ground,
            ink: (!readable(through, ground)).then(|| legible(ink.fg, ground)),
        }
    }

    /// Translucent selection accents above ink and below the cursor, and the ink once more
    /// where it would be lost under them.
    fn highlight(
        self,
        term: &Term,
        row: usize,
        view: Viewport,
        source: Row,
        cluster: &mut String,
        front: &mut Vec<CellInstance>,
    ) {
        let drawn = |cell: &Cell| {
            let over = self.selected(Ink::of(term, cell));
            Drawn {
                back: Some((over.tint, over.alpha)),
                ink: over.ink,
                ground: Some(over.ground),
            }
        };
        let mut over = CellLayers::default();
        for mut cols in term.selected_ranges(view.first_line + row as u64) {
            cols.end = cols.end.min(shown_cols(term.cols(), source.size));
            draw_cells(term, source, (row, cols), self, cluster, &mut over, drawn);
        }
        front.extend(over.back.into_iter().chain(over.text).chain(over.front));
    }

    /// The selected cells of a row and the matches of the search in it once more as a solid
    /// window has them, above what is drawn of them on a see-through ground: all of their
    /// ground, then their ink. What is laid on them after this then looks as it does in a solid
    /// window, also where a match is selected.
    fn whole_under(
        self,
        term: &Term,
        row: usize,
        view: Viewport,
        source: Row,
        cluster: &mut String,
        front: &mut Vec<CellInstance>,
    ) {
        let line = view.first_line + row as u64;
        let shown = shown_cols(term.cols(), source.size);
        let found = matches_in(view.extras.matches, line, line)
            .iter()
            .map(|m| found_cols(m, line, source));
        let selected = term.selected_ranges(line);
        let drawn = |cell: &Cell| {
            let ink = Ink::of(term, cell);
            Drawn {
                back: Some((if ink.solid_bg { ink.bg } else { GROUND }, 255)),
                ink: Some(ink.fg),
                ground: None,
            }
        };
        // Each cell once, also where a match is selected or two matches overlap: ink drawn
        // twice would be heavier at its edges.
        let mut spans: Vec<Range<usize>> = found
            .chain(selected)
            .map(|cols| cols.start.min(shown)..cols.end.min(shown))
            .filter(|cols| !cols.is_empty())
            .collect();
        spans.sort_by_key(|cols| cols.start);
        let mut whole = CellLayers::default();
        let mut drawn_to = 0;
        for cols in spans {
            let cols = cols.start.max(drawn_to)..cols.end;
            if !cols.is_empty() {
                drawn_to = cols.end;
                draw_cells(term, source, (row, cols), self, cluster, &mut whole, drawn);
            }
        }
        front.extend(whole.back.into_iter().chain(whole.text).chain(whole.front));
    }

    fn preedit(
        self,
        term: &Term,
        row: usize,
        source: Row,
        text: &str,
        front: &mut Vec<CellInstance>,
    ) {
        let start = composition_start(term, source.cells);
        for (bytes, col, width) in preedit_cells(term, start, text) {
            let rect = self.rect(row, col..col + width);
            let ink = Ink::of(term, &source.cells[col]);
            for (column, cell) in source.cells.iter().enumerate().skip(col).take(width) {
                let bg = Ink::of(term, cell).bg;
                front.push(self.instance(self.rect(row, column..column + 1), bg, None));
            }
            if text[bytes.clone()].chars().next().is_some_and(has_ink) {
                front.push(self.instance(
                    rect,
                    ink.fg,
                    Some(GlyphRef {
                        row,
                        col,
                        width,
                        face: Face::Regular,
                        size: LineSize::Single,
                        source: GlyphText::Preedit(bytes.start, bytes.end),
                    }),
                ));
            }
            self.draw_underline(rect, Underline::Single, ink.fg, front);
        }
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        self,
        term: &Term,
        row: usize,
        look: CellLook,
        view: Viewport,
        source: Row,
        cluster: &mut String,
        out: &mut CellLayers,
    ) {
        self.prepare_base(term, view, source, (row, row), cluster, out);
        self.prepare_overlay(term, row, look, view, source, cluster, &mut out.front);
    }

    pub(crate) fn prepare_base(
        self,
        term: &Term,
        view: Viewport,
        source: Row,
        (row, position): (usize, usize),
        cluster: &mut String,
        out: &mut CellLayers,
    ) -> usize {
        out.back.clear();
        out.text.clear();
        out.front.clear();
        if self.cell.width == 0 || self.cell.height == 0 {
            return 0;
        }
        prepare_row(term, source, position, self, cluster, out);
        if let Some(epoch) = view.extras.times {
            self.gutter(position, epoch, view.arrival(term, row), out);
        }
        if source.size.is_double() {
            source.cells.len() / 2
        } else {
            source.cells.len()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_overlay(
        self,
        term: &Term,
        row: usize,
        look: CellLook,
        view: Viewport,
        source: Row,
        cluster: &mut String,
        front: &mut Vec<CellInstance>,
    ) {
        if self.cell.width == 0 || self.cell.height == 0 {
            return;
        }
        if self.glass.is_some() {
            self.whole_under(term, row, view, source, cluster, front);
        }
        self.find(view, row, source, front);
        self.highlight(term, row, view, source, cluster, front);
        if view.cursor_row(term) == Some(row) {
            prepare_cursor(term, look, view, self, cluster, front);
            self.preedit(term, row, source, view.extras.preedit, front);
        }
        if row + 1 == term.rows() && view.top.is_some() && view.extras.new_output {
            // A downward chevron at the lower right points to incoming output.
            let [x, y, w, h] = self.rect(row, term.cols() - 1..term.cols());
            let t = self.thickness().min(w);
            for i in 0..3 {
                let inset = i * t;
                if 2 * inset >= w || (4 - i) * t > h {
                    continue;
                }
                front.push(self.instance(
                    [x + inset, y + h - (4 - i) * t, w - 2 * inset, t],
                    term.default_colors().2,
                    None,
                ));
            }
        }
    }
}

#[cfg(test)]
pub fn prepare_cells(
    term: &Term,
    look: CellLook,
    cell: CellSize,
    margins: Margins,
    scale: f64,
    srgb: bool,
    out: &mut CellLayers,
) {
    out.back.clear();
    out.text.clear();
    out.front.clear();
    if cell.width == 0 || cell.height == 0 {
        return;
    }
    let grid = Grid {
        cell,
        margins,
        scale,
        srgb,
        glass: None,
        lit: false,
    };
    let mut cluster = String::new();
    let view = Viewport::new(term, Default::default());
    for row in 0..term.rows() {
        // Check every row of every layout used by the tests against its scissor.
        let mut single = CellLayers::default();
        let source = Row::screen(term, row);
        grid.prepare(term, row, look, view, source, &mut cluster, &mut single);
        let top = (grid.margins.top + row as u32 * cell.height) as f32;
        for instance in single.back.iter().chain(&single.text).chain(&single.front) {
            assert!(
                instance.rect[1] >= top
                    && instance.rect[1] + instance.rect[3] <= top + cell.height as f32
            );
        }
        prepare_row(term, source, row, grid, &mut cluster, out);
        grid.highlight(term, row, view, source, &mut cluster, &mut out.front);
    }
    prepare_cursor(term, look, view, grid, &mut cluster, &mut out.front);
}

#[cfg(test)]
mod pixels;
#[cfg(test)]
mod tests {
    use super::*;
    use xiu_term::Config;

    const CELL: CellSize = CellSize {
        width: 6,
        height: 10,
    };
    const MARGINS: Margins = Margins {
        left: 3,
        top: 3,
        right: 3,
        bottom: 3,
    };

    fn screen(cols: usize, rows: usize, bytes: &str) -> Term {
        let mut term = Term::new(Config {
            cols,
            rows,
            ..Config::default()
        });
        term.advance(bytes.as_bytes());
        term
    }

    fn frame(term: &Term) -> CellLayers {
        let mut out = CellLayers::default();
        prepare_cells(
            term,
            CellLook::LINE_SHELL,
            CELL,
            MARGINS,
            1.0,
            false,
            &mut out,
        );
        out
    }

    fn tint(rgb: Rgb) -> [f32; 4] {
        let [r, g, b] = rgb.map(|v| f32::from(v) / 255.0);
        [r, g, b, 1.]
    }

    fn rects(quads: &[CellInstance]) -> Vec<[f32; 4]> {
        quads.iter().map(|q| q.rect).collect()
    }

    #[test]
    fn gutter_reserves_thirteen_columns_only_when_the_terminal_still_fits() {
        let margins = |width, times| TermExtras::margins(MARGINS, CELL, width, times);
        assert_eq!(margins(96, false), MARGINS);
        assert_eq!(margins(95, true), MARGINS);
        let grid = Grid {
            margins: margins(96, true),
            ..Grid::flat(CELL, 1.)
        };
        assert_eq!(grid.rect(0, 0..1), [81, 3, 6, 10]);
        let mut out = CellLayers::default();
        grid.gutter(0, 86_399_500, 0, &mut out);
        assert!(out.text.is_empty(), "unset times must stay blank");
        let t = screen(2, 2, "");
        for (arrival, expected) in [(123, "23:59:59.623"), (501, "00:00:00.001")] {
            out.text.clear();
            grid.gutter(1, 86_399_500, arrival, &mut out);
            assert!(
                out.back.is_empty(),
                "a solid window lays nothing under them"
            );
            let text = &out.text;
            let stamp: String = text
                .iter()
                .map(|q| {
                    q.glyph
                        .unwrap()
                        .text(&t, &mut String::new())
                        .chars()
                        .next()
                        .unwrap()
                })
                .collect();
            assert_eq!(stamp, expected);
            assert_eq!(text[0].rect, [3., 13., 6., 10.]);
            assert_eq!(text[11].rect, [69., 13., 6., 10.]);
        }
        // on a see-through ground the times get as much of it as their colour needs, in one box
        let through = Grid {
            glass: Glass::new(50, false, true),
            ..grid
        };
        through.gutter(1, 86_399_500, 123, &mut out);
        let [plate] = out.back[..] else {
            panic!("{:?}", out.back)
        };
        assert_eq!(plate.rect, [3., 13., 72., 10.]);
        assert_eq!(plate.tint[..3], [0.; 3]);
        // half a ground and this much of what is left: what the times' grey needs on white
        let whole = 128. + plate.tint[3] * 127.;
        let needed = strength([164, 169, 177], GROUND, 128, 255.);
        assert!(
            needed > 128 && (whole - f32::from(needed)).abs() <= 1.,
            "{whole} {needed}"
        );
        // and nothing where the ground is not asked to be readable, or is strong enough
        for glass in [Glass::new(50, false, false), Glass::new(90, false, true)] {
            out.back.clear();
            Grid { glass, ..grid }.gutter(1, 86_399_500, 123, &mut out);
            assert!(out.back.is_empty(), "{glass:?}");
        }
    }

    #[test]
    fn overlaps_shade_each_cell_once_and_whole_clusters_get_the_active_tint() {
        let t = screen(8, 1, "\x1b[?2027h👩‍💻👩‍💻👩‍💻");
        let matches = t.find_all("👩‍💻👩‍💻");
        assert_eq!(matches.len(), 2);
        let view = Viewport::new(
            &t,
            TermExtras {
                matches: &matches,
                current_match: Some(matches[1]),
                ..Default::default()
            },
        );
        let mut front = Vec::new();
        Grid {
            margins: MARGINS,
            ..Grid::flat(CELL, 1.)
        }
        .find(view, 0, Row::screen(&t, 0), &mut front);
        assert_eq!(
            rects(&front),
            [[3., 3., 24., 10.], [27., 3., 12., 10.], [15., 3., 24., 10.],]
        );
        assert_eq!(front[2].tint[3], 0.4);
    }

    #[test]
    fn block_highlight_at_live_bottom_includes_both_halves_of_intersected_cells() {
        use xiu_term::select::{Point, SelKind};

        let mut t = screen(8, 4, "\x1b[?25lold\r\nfirst\r\nab界x\r\nabcx界\r\nlast");
        assert_eq!(t.line_of(0, 0), 1);
        t.select_start(Point { line: 1, col: 3 }, SelKind::Block);
        t.select_extend(Point { line: 4, col: 4 });
        let front = frame(&t).front;
        assert_eq!(
            rects(&front),
            [
                [21., 3., 12., 10.],
                [15., 13., 18., 10.],
                [21., 23., 18., 10.],
                [21., 33., 12., 10.],
            ]
        );
        // the accent, as strong as black needs it, and no ink of its own
        let [r, g, b, _] = tint(ACCENT);
        assert!(
            front
                .iter()
                .all(|q| q.glyph.is_none() && q.tint == [r, g, b, 118. / 255.])
        );
    }

    fn select_all(term: &mut Term) {
        use xiu_term::select::{Point, SelKind};
        let line = term.line_of(0, 0);
        term.select_start(Point { line, col: 0 }, SelKind::Lines);
    }

    #[test]
    fn a_selection_is_one_box_until_the_ground_needs_another() {
        let mut term = screen(9, 1, "\x1b[?25lab\x1b[32mc\x1b[0;44md\x1b[47;30mef");
        select_all(&mut term);
        let front = frame(&term).front;
        let boxes: Vec<_> = front.iter().filter(|q| q.glyph.is_none()).collect();
        assert_eq!(
            boxes.iter().map(|q| q.rect).collect::<Vec<_>>(),
            [
                [3., 3., 18., 10.],
                [21., 3., 6., 10.],
                [27., 3., 12., 10.],
                [39., 3., 18., 10.]
            ]
        );
        // light on the dark ground, dark on the others
        let shades = boxes.iter().map(|q| q.tint[..3] == tint(SHADE)[..3]);
        assert_eq!(shades.collect::<Vec<_>>(), [false, true, true, false]);
    }

    #[test]
    fn ink_lost_in_the_selection_is_drawn_again_with_its_lines_under_the_cursor() {
        // blue on black, struck and with a red underline; plain text; concealed blue
        let sent = "\x1b[34;4;9;58;5;1mab\x1b[0mcd\x1b[34;4;8me\x1b[6 q\x1b[H";
        let mut term = screen(6, 1, sent);
        select_all(&mut term);
        let front = frame(&term).front;
        let ground = luminance([58, 93, 118]);
        let [blue, red] = [4, 1].map(|i| {
            assert!(!readable(luminance(term.palette(i)), ground));
            tint(legible(term.palette(i), ground))
        });
        // the lines and the selection's box as they were, then the ink again, the cursor on top
        let again: Vec<_> = front[3..].iter().map(|q| (q.rect, q.tint)).collect();
        assert_eq!(
            again,
            [
                ([3., 3., 6., 10.], blue),
                ([9., 3., 6., 10.], blue),
                ([3., 12., 12., 1.], red),
                ([3., 8., 12., 1.], blue),
                ([3., 3., 1., 10.], tint([220; 3])),
            ]
        );
        assert!(front[3..5].iter().all(|q| q.glyph.is_some()));
    }

    #[test]
    fn a_selection_shows_on_the_windows_black_and_in_a_linear_target_too() {
        let selected = |srgb, fg, bg| {
            let grid = Grid {
                srgb,
                ..Grid::flat(CELL, 1.)
            };
            grid.selected(Ink {
                fg,
                bg,
                solid_bg: false,
                on_ground: false,
            })
        };
        // a palette's ground is the window's black where no cell paints it
        for ground in [[0; 3], [29, 21, 14], [12, 25, 38]] {
            let alpha = selected(false, [200; 3], ground).alpha;
            assert_eq!(alpha, 118);
            assert!(readable(luminance(mix([0; 3], ACCENT, alpha)), 0.));
        }
        // light that is blended in linear light shows more of the accent, and dark less
        for (ground, tint) in [([0; 3], ACCENT), ([255; 3], SHADE)] {
            for level in (0..=255).step_by(15) {
                let there = selected(true, [level; 3], ground);
                let [on, ground, through] = [tint, ground, [level; 3]].map(luminance);
                let part = f32::from(there.alpha) / 255.;
                let seen = |under: f32| under + (on - under) * part;
                assert!(readable(seen(ground), ground));
                let ink = there.ink.map_or(seen(through), luminance);
                assert!(readable(ink, seen(ground)), "{level}");
            }
        }
    }

    #[test]
    fn background_runs_merge_equal_colours_and_leave_default_cells_clear() {
        let mut term = screen(11, 1, "\x1b[?25l\x1b[41mABCDE\x1b[0m123\x1b[42mXY");
        let bg = frame(&term).back;
        assert_eq!(rects(&bg), [[3., 3., 30., 10.], [51., 3., 12., 10.]]);
        assert_eq!(bg[0].tint, tint(term.palette(1)));
        assert_eq!(bg[1].tint, tint(term.palette(2)));
        assert!(bg.iter().all(|q| q.glyph.is_none()));

        // The indexed and truecolour pens resolve to the same red, so the run stays whole.
        term.advance(b"\x1b[1;3H\x1b[48;2;205;49;49m!");
        assert_eq!(rects(&frame(&term).back), rects(&bg));
    }

    #[test]
    fn inverse_and_reverse_resolve_defaults_before_the_cell_swap() {
        let mut term = screen(5, 1, "\x1b[?25l\x1b[7mi\x1b[0ma\x1b[31mr");
        let (fg, bg, _) = term.default_colors();
        let normal = frame(&term);
        assert_eq!(rects(&normal.back), [[3., 3., 6., 10.]]);
        assert_eq!(normal.back[0].tint, tint(fg));
        assert_eq!(normal.text[0].tint, tint(bg));

        term.advance(b"\x1b[?5h");
        let reversed = frame(&term);
        // Every default-background cell, including the two trailing blanks, covers the scheme.
        assert_eq!(
            rects(&reversed.back),
            [[3., 3., 6., 10.], [9., 3., 24., 10.]]
        );
        assert_eq!(reversed.back[0].tint, tint(bg));
        assert_eq!(reversed.back[1].tint, tint(fg));
        assert_eq!(reversed.text[0].tint, tint(fg));
        assert_eq!(reversed.text[1].tint, tint(bg));
        assert_eq!(reversed.text[2].tint, tint(term.palette(1)));
    }

    #[test]
    fn cell_colours_resolve_the_palette_truecolour_faint_and_osc4() {
        let mut term = screen(
            12,
            1,
            "\x1b[?25l\x1b[1;31ma\x1b[22;91mb\x1b[38;5;203mc\x1b[38;2;10;9;40md\x1b[48;2;101;22;1;2me\x1b[8;4;9;53mf",
        );
        let value = frame(&term);
        // Bold keeps ANSI red. The next glyph explicitly requests bright red.
        assert_eq!(
            value.text.iter().map(|q| q.tint).collect::<Vec<_>>(),
            [
                tint([205, 49, 49]),
                tint([241, 76, 76]),
                tint([255, 95, 95]),
                tint([10, 9, 40]),
                tint([55, 15, 20]),
            ]
        );
        assert_eq!(rects(&value.back), [[27., 3., 12., 10.]]);
        assert_eq!(value.back[0].tint, tint([101, 22, 1]));
        assert!(
            value.front.is_empty(),
            "invisible ink includes all three decorations"
        );

        let generation = term.generation();
        term.advance(b"\x1b]4;203;#abcdef\x07");
        assert_ne!(term.generation(), generation);
        let mut srgb = CellLayers::default();
        prepare_cells(
            &term,
            CellLook::LINE_SHELL,
            CELL,
            MARGINS,
            1.,
            true,
            &mut srgb,
        );
        let [r, g, b] = Theme::colour([171, 205, 239], true);
        assert_eq!(srgb.text[2].tint, [r, g, b, 1.]);
    }

    #[test]
    fn osc4_sets_one_index_and_osc104_resets_one_or_all() {
        // cells written with 38;5;n before OSC 4 changes the palette: the renderer resolves the index at draw time
        let mut term = screen(4, 1, "\x1b[?25l\x1b[38;5;1ma\x1b[38;5;2mb\x1b[38;5;200mc");
        let theme = [term.palette(1), term.palette(2), term.palette(200)];
        let inks = |term: &Term| frame(term).text.iter().map(|q| q.tint).collect::<Vec<_>>();
        assert_eq!(inks(&term), theme.map(tint));

        term.advance(b"\x1b]4;1;#010203;2;rgb:04/05/06\x07\x1b]4;200;#0a0b0c\x07");
        assert_eq!(
            inks(&term),
            [tint([1, 2, 3]), tint([4, 5, 6]), tint([10, 11, 12])]
        );

        // OSC 104;2 resets index 2 only
        term.advance(b"\x1b]104;2\x07");
        assert_eq!(
            inks(&term),
            [tint([1, 2, 3]), tint(theme[1]), tint([10, 11, 12])]
        );

        // a bare OSC 104 resets every index
        term.advance(b"\x1b]104\x07");
        assert_eq!(inks(&term), theme.map(tint));
    }

    #[test]
    fn osc_defaults_change_existing_cells_and_reset_independently() {
        let mut term = screen(
            4,
            1,
            "a\x1b[38:2::10:20:30;48:2::40:50:60mb\x1b[39;49mc\x1b[H",
        );
        for (osc, fg, bg, cursor) in [
            ("", [196; 3], [0; 3], [220; 3]),
            (
                "\x1b]10;#112233\x07\x1b]11;#334455\x07\x1b]12;#aabbcc\x07",
                [17, 34, 51],
                [51, 68, 85],
                [170, 187, 204],
            ),
            ("\x1b]110\x07", [196; 3], [51, 68, 85], [170, 187, 204]),
            ("\x1b]111\x07", [196; 3], [0; 3], [170, 187, 204]),
            ("\x1b]112\x07", [196; 3], [0; 3], [220; 3]),
        ] {
            term.advance(osc.as_bytes());
            let layers = frame(&term);
            assert_eq!(
                layers.text.iter().map(|q| q.tint).collect::<Vec<_>>(),
                [tint(fg), tint([10, 20, 30]), tint(fg)]
            );
            let back: Vec<_> = layers.back.iter().map(|q| q.tint).collect();
            if osc.contains("]11;") || osc.contains("]110") {
                assert_eq!(back, [tint(bg), tint([40, 50, 60]), tint(bg)]);
            } else {
                assert_eq!(back, [tint([40, 50, 60])]);
            }
            assert_eq!(layers.front[0].tint, tint(cursor));
            assert_eq!(layers.front[1].tint, tint(bg));
        }
    }

    #[test]
    fn setting_the_theme_background_explicitly_covers_the_scheme_until_reset() {
        let mut term = screen(4, 1, "\x1b[?25l\x1b]11;#000000\x07");
        assert_eq!(frame(&term).back[0].tint, tint([0; 3]));
        for reset in [b"\x1b]111\x07".as_slice(), b"\x1bc"] {
            term.advance(reset);
            assert!(frame(&term).back.is_empty());
            term.advance(b"\x1b]11;#000000\x07");
        }
    }

    #[test]
    fn unfocused_cursor_outline_keeps_its_colour_in_both_blink_phases() {
        let term = screen(3, 1, "\x1b]12;#667788\x07\x1b[1 qx\x1b[H");
        let grid = Grid::flat(CELL, 1.);
        for blink_on in [true, false] {
            let view = Viewport::new(
                &term,
                TermExtras {
                    focused: false,
                    ..Default::default()
                },
            );
            let mut front = Vec::new();
            prepare_cursor(
                &term,
                CellLook {
                    blink_on,
                    ..CellLook::LINE_SHELL
                },
                view,
                grid,
                &mut String::new(),
                &mut front,
            );
            assert_eq!(front.len(), 4);
            assert!(front.iter().all(|edge| edge.tint == tint([102, 119, 136])));
        }
    }

    #[test]
    fn blinking_cursor_repaints_only_its_row_on_each_phase_change() {
        use crate::console::{Painted, damage_plan};

        let term = screen(12, 3, "\x1b[5msteady\x1b[2;5H\x1b[5 q");
        let size = (160, 89);
        let mut previous = CellLook {
            identity: 1,
            ..CellLook::LINE_SHELL
        };
        let visible = frame(&term);
        assert_eq!(rects(&visible.front), [[27., 13., 1., 10.]]);
        let mut hidden = CellLayers::default();
        prepare_cells(
            &term,
            CellLook {
                blink_on: false,
                ..previous
            },
            CELL,
            MARGINS,
            1.,
            false,
            &mut hidden,
        );
        assert!(hidden.front.is_empty());
        assert_eq!(hidden.back, visible.back);
        assert_eq!(hidden.text, visible.text);
        for (blink_on, expected) in [(false, &[1][..]), (false, &[]), (true, &[1]), (true, &[])] {
            let last = Painted::capture(&term, previous, size, 1.);
            let look = CellLook {
                blink_on,
                ..previous
            };
            let plan = damage_plan(Some(&last), &term, look, size, 1.);
            assert_eq!(plan.rows(term.rows()).collect::<Vec<_>>(), expected);
            previous = look;
        }
    }

    #[test]
    fn truecolour_indexed_inverse_and_faint_resolve_to_final_rgb() {
        let term = screen(
            6,
            1,
            "\x1b[?25l\x1b[38;2;200;100;50;48;2;0;20;40mt\x1b[0;38;5;21mx\x1b[0;38;2;200;100;50;48;2;0;20;40;7mi\x1b[0;2;38;2;200;100;50;48;2;0;20;40mf\x1b[0;2;7;38;2;200;100;50;48;2;0;20;40mg",
        );
        let value = frame(&term);
        assert_eq!(
            value.text.iter().map(|q| q.tint).collect::<Vec<_>>(),
            [
                tint([200, 100, 50]),
                // 21 is the cube's (0, 0, 5)
                tint([0, 0, 255]),
                // inverse swaps the pair
                tint([0, 20, 40]),
                // faint halves the way to the background
                tint([100, 60, 45]),
                // inverse first, then faint toward the new background
                tint([100, 60, 45]),
            ]
        );
        assert_eq!(
            value.back.iter().map(|q| q.tint).collect::<Vec<_>>(),
            [
                tint([0, 20, 40]),
                tint([200, 100, 50]),
                tint([0, 20, 40]),
                tint([200, 100, 50]),
            ]
        );
    }

    #[test]
    fn sgr_selects_four_faces_and_blinking_text_is_steady() {
        let term = screen(5, 1, "\x1b[?25l\x1b[5ma\x1b[1ma\x1b[22;3ma\x1b[1ma");
        let look = CellLook {
            blink_on: false,
            ..CellLook::LINE_SHELL
        };
        let mut out = CellLayers::default();
        prepare_cells(&term, look, CELL, MARGINS, 1., false, &mut out);
        assert_eq!(
            out.text
                .iter()
                .map(|q| q.glyph.unwrap().face)
                .collect::<Vec<_>>(),
            [Face::Regular, Face::Bold, Face::Italic, Face::BoldItalic]
        );
    }

    #[test]
    fn underline_styles_are_row_local_runs_with_explicit_geometry() {
        // One 18px run across three differently coloured backgrounds. The gap/phase of
        // the wave, dots and dashes continues across the internal cell boundaries.
        let expected: &[&[(u32, u32, u32)]] = &[
            &[(0, 9, 18)],
            &[(0, 7, 18), (0, 9, 18)],
            &[
                (0, 8, 2),
                (2, 9, 2),
                (4, 8, 2),
                (6, 9, 2),
                (8, 8, 2),
                (10, 9, 2),
                (12, 8, 2),
                (14, 9, 2),
                (16, 8, 2),
            ],
            &[
                (0, 9, 1),
                (2, 9, 1),
                (4, 9, 1),
                (6, 9, 1),
                (8, 9, 1),
                (10, 9, 1),
                (12, 9, 1),
                (14, 9, 1),
                (16, 9, 1),
            ],
            &[(0, 9, 3), (5, 9, 3), (10, 9, 3), (15, 9, 3)],
        ];
        for (i, pattern) in expected.iter().enumerate() {
            let term = screen(
                6,
                2,
                &format!("\x1b[?25l\x1b[2;2H\x1b[4:{};41ma\x1b[42mb\x1b[43mc", i + 1),
            );
            let out = frame(&term);
            let geometry: Vec<_> = pattern
                .iter()
                .map(|&(x, y, w)| [(9 + x) as f32, (13 + y) as f32, w as f32, 1.])
                .collect();
            assert_eq!(rects(&out.front), geometry, "underline style {}", i + 1);
            assert!(
                out.front
                    .iter()
                    .all(|q| q.glyph.is_none() && q.tint == tint(term.default_colors().0))
            );
            // With less height than the normal pattern, it must stay inside the cell.
            let mut tiny = CellLayers::default();
            prepare_cells(
                &term,
                CellLook::LINE_SHELL,
                CellSize {
                    width: 6,
                    height: 1,
                },
                MARGINS,
                3.,
                false,
                &mut tiny,
            );
            assert!(
                tiny.front
                    .iter()
                    .all(|q| q.rect[1] == 4. && q.rect[3] == 1.)
            );
        }
    }

    #[test]
    fn underline_colour_resets_and_strike_and_overline_merge_independently() {
        let term = screen(
            8,
            1,
            "\x1b[?25l\x1b[4;9;53;31;58;2;2;3;4mab\x1b[59mcd\x1b[8me",
        );
        let out = frame(&term);
        assert_eq!(
            rects(&out.front),
            [
                [3., 12., 12., 1.],
                [15., 12., 12., 1.],
                [3., 8., 24., 1.],
                [3., 3., 24., 1.],
            ]
        );
        assert_eq!(out.front[0].tint, tint([2, 3, 4]));
        assert!(
            out.front[1..]
                .iter()
                .all(|q| q.tint == tint(term.palette(1)))
        );
    }

    #[test]
    fn cursor_shapes_cover_the_wide_cell_and_only_a_block_redraws_ink() {
        let mut term = screen(6, 2, "\x1b[48;2;42;31;20m界\x1b[1;1H");
        term.advance(b"\x1b]12;#8899aa\x07");
        for (csi, rect, count) in [
            ("\x1b[2 q", [3., 3., 12., 10.], 2),
            ("\x1b[4 q", [3., 10., 12., 3.], 1),
            ("\x1b[6 q", [3., 3., 2., 10.], 1),
        ] {
            term.advance(csi.as_bytes());
            let mut out = CellLayers::default();
            prepare_cells(
                &term,
                CellLook::LINE_SHELL,
                CELL,
                MARGINS,
                1.5,
                false,
                &mut out,
            );
            assert_eq!(out.front.len(), count);
            assert_eq!(out.front[0].rect, rect);
            assert_eq!(out.front[0].tint, tint([136, 153, 170]));
            assert!(out.front[0].glyph.is_none());
            if count == 2 {
                assert_eq!(out.front[1].glyph, out.text[0].glyph);
                assert_eq!(out.front[1].rect, rect);
                assert_eq!(out.front[1].tint, tint([42, 31, 20]));
            }
        }
        term.advance(b"\x1b[2 q\x1b[1;2H");
        assert_eq!(
            frame(&term).front[1].rect,
            [3., 3., 12., 10.],
            "cursor on spacer"
        );
        let mut out = CellLayers::default();
        prepare_cells(
            &term,
            CellLook {
                cursor_visible: false,
                ..CellLook::LINE_SHELL
            },
            CELL,
            MARGINS,
            1.,
            false,
            &mut out,
        );
        assert!(out.front.is_empty());
        term.advance(b"\x1b[?25l");
        assert!(frame(&term).front.is_empty());
    }

    #[test]
    fn double_rows_draw_their_half_two_cells_wide() {
        // ESC # 6 over "abcdefgh": the first four cells, each two wide; ESC # 3 with an underline below
        let term = screen(8, 2, "\x1b[?25labcdefgh\x1b#6\x1b[2;1H\x1b#3\x1b[4mcd");
        let out = frame(&term);
        assert_eq!(
            rects(&out.text),
            [
                [3., 3., 12., 10.],
                [15., 3., 12., 10.],
                [27., 3., 12., 10.],
                [39., 3., 12., 10.],
                [3., 13., 12., 10.],
                [15., 13., 12., 10.]
            ]
        );
        let sizes: Vec<_> = out.text.iter().map(|q| q.glyph.unwrap().size).collect();
        assert_eq!(sizes[..4], [LineSize::DoubleWidth; 4]);
        assert_eq!(sizes[4..], [LineSize::DoubleTop; 2]);
        assert_eq!(rects(&out.front), [[3., 22., 24., 1.]]);
    }

    #[test]
    fn selection_on_a_double_row_covers_two_cells_per_column() {
        use xiu_term::select::{Point, SelKind};

        // columns 2..=4 of a DECDWL row are cells 4..10; the same columns of a single row stay 2..5
        let mut t = screen(12, 2, "\x1b[?25l\x1b#6abcdef\r\nabcdef");
        for (line, x, w) in [(0, 27., 36.), (1, 15., 18.)] {
            t.select_start(Point { line, col: 2 }, SelKind::Chars);
            t.select_extend(Point { line, col: 4 });
            let y = 3. + 10. * line as f32;
            assert_eq!(rects(&frame(&t).front), [[x, y, w, 10.]], "line {line}");
        }
        // past the shown half nothing more is painted
        t.select_start(Point { line: 0, col: 4 }, SelKind::Chars);
        t.select_extend(Point { line: 0, col: 11 });
        assert_eq!(rects(&frame(&t).front), [[51., 3., 24., 10.]]);
    }

    #[test]
    fn find_on_a_double_height_pair_shades_the_double_span() {
        let t = screen(12, 3, "\x1b#3abcd\r\n\x1b#4abcd\r\nabcd");
        let matches = t.find_all("bc");
        assert_eq!(matches.len(), 3);
        let view = Viewport::new(
            &t,
            TermExtras {
                matches: &matches,
                ..Default::default()
            },
        );
        let grid = Grid {
            margins: MARGINS,
            ..Grid::flat(CELL, 1.)
        };
        let mut front = Vec::new();
        for row in 0..3 {
            grid.find(view, row, Row::screen(&t, row), &mut front);
        }
        assert_eq!(
            rects(&front),
            [
                [15., 3., 24., 10.],
                [15., 13., 24., 10.],
                [9., 23., 12., 10.]
            ]
        );
    }

    #[test]
    fn wide_ink_is_drawn_once_in_two_cells_and_a_leading_pad_has_no_glyph() {
        let term = screen(4, 2, "\x1b[?25labc\x1b[4;41m界");
        assert_ne!(term.row_cells(0)[3].flags & flags::LEADING, 0);
        assert!(term.row_cells(1)[1].is_spacer());
        let out = frame(&term);
        assert_eq!(
            rects(&out.text),
            [
                [3., 3., 6., 10.],
                [9., 3., 6., 10.],
                [15., 3., 6., 10.],
                [3., 13., 12., 10.]
            ]
        );
        assert_eq!(out.text[3].glyph.unwrap().width, 2);
        assert_eq!(out.back.last().unwrap().rect, [3., 13., 12., 10.]);
        assert_eq!(rects(&out.front), [[3., 22., 12., 1.]]);
    }

    #[test]
    fn alternating_text_and_solids_form_three_ordered_layers() {
        let term = screen(5, 2, "\x1b[41;4ma\x1b[2;1Hb\x1b[H");
        let out = frame(&term);
        assert_eq!(out.back.len(), 2);
        assert_eq!(out.text.len(), 2);
        // Two decorations (including a row below the cursor), then the cursor and its ink.
        assert_eq!(
            rects(&out.front),
            [
                [3., 12., 6., 1.],
                [3., 22., 6., 1.],
                [3., 3., 6., 10.],
                [3., 3., 6., 10.]
            ]
        );
        assert_eq!(out.front[2].tint, tint(term.default_colors().2));
        assert_eq!(out.front[3].glyph, out.text[0].glyph);
        for layer in [&out.back, &out.text, &out.front] {
            let solids = layer.iter().take_while(|q| q.glyph.is_none()).count();
            assert!(layer[solids..].iter().all(|q| q.glyph.is_some()));
        }
    }

    #[test]
    fn glyph_references_reuse_one_utf8_buffer_for_scalars_and_clusters() {
        let term = screen(9, 1, "\x1b[?25lAe\u{301}界\u{301}  \u{200b}Z");
        let out = frame(&term);
        // The maximum 16-codepoint terminal cluster fits in this one allocation.
        let mut scratch = String::with_capacity(4 * xiu_term::tables::CLUSTER_MAX);
        let original = scratch.as_ptr();
        assert_eq!(out.text.len(), 4);
        for (q, expected) in out.text.iter().zip(["A", "e\u{301}", "界\u{301}", "Z"]) {
            let s = q.glyph.unwrap().text(&term, &mut scratch);
            assert_eq!(s, expected);
            assert_eq!(s.as_ptr(), original);
        }
    }

    /// A program with its own theme gave each cell the colour of its ground, and with that the
    /// whole window became solid, whatever opacity was chosen.
    #[test]
    fn a_program_that_paints_every_cell_in_the_grounds_colour_is_see_through() {
        let backs = |bytes: &str, cells: bool| -> Vec<([f32; 3], u8)> {
            let term = screen(2, 1, bytes);
            let grid = Grid {
                glass: Glass::new(30, cells, false),
                ..Grid::flat(CELL, 1.)
            };
            let mut out = CellLayers::default();
            let source = Row::screen(&term, 0);
            prepare_row(&term, source, 0, grid, &mut String::new(), &mut out);
            let one = |q: &CellInstance| {
                let [r, g, b, a] = q.tint;
                ([r, g, b], (a * 255.).round() as u8)
            };
            out.back.iter().map(one).collect()
        };
        let base = Glass::new(30, false, false).unwrap().strength();
        let ground = "\x1b]11;#282a36\x1b\\";
        let all = |backs: &[([f32; 3], u8)]| backs.iter().map(|b| b.1).collect::<Vec<_>>();
        // The window's ground alone, and the same colour said again for each cell.
        assert_eq!(all(&backs(ground, false)), [base]);
        let painted = backs(&format!("{ground}\x1b[48;2;40;42;54mab"), false);
        assert_eq!(all(&painted), [base]);
        // Another colour is a mark on the ground, and so are turned cells: those stay solid.
        let marked = backs(&format!("{ground}\x1b[48;2;68;71;90mab"), false);
        assert_eq!(all(&marked), [255]);
        let turned = backs(&format!("{ground}\x1b[7mab"), false);
        assert_eq!(all(&turned), [255]);
        // Without a ground of the program's own, a colour that is not the window's stays, too.
        assert_eq!(all(&backs("\x1b[48;2;40;42;54mab", false)), [255]);
        assert_eq!(all(&backs("\x1b[48;2;40;42;54mab", true)), [base]);
        assert!(backs("ab", false).is_empty());
    }
}
