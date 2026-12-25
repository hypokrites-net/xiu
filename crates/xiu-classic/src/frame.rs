//! A snapshot of a terminal's visible screen: what the renderer draws and what the next frame is compared with.

use xiu_term::cell::{Color, ColorKind, flags};
use xiu_term::{CursorShape, Term};

/// One cell as the host shows it.
#[derive(Debug, PartialEq, Eq)]
pub struct Cell {
    /// The character, or a cluster in full (a base and its combining marks, a ZWJ sequence); empty on a spacer.
    pub text: String,
    pub fg: Color,
    pub bg: Color,
    /// Only [`flags::STYLE`] bits.
    pub style: u16,
    /// The first cell of a two-column character (its width as `xiu_term::width` measured it).
    pub wide: bool,
    /// The second cell of a two-column character: drawn by the first.
    pub spacer: bool,
}

impl Clone for Cell {
    fn clone(&self) -> Cell {
        Cell {
            text: self.text.clone(),
            ..*self
        }
    }

    /// Keeps `self.text`'s buffer: the renderer's copy of the last frame allocates nothing once it has grown.
    fn clone_from(&mut self, src: &Cell) {
        self.text.clone_from(&src.text);
        self.fg = src.fg;
        self.bg = src.bg;
        self.style = src.style;
        self.wide = src.wide;
        self.spacer = src.spacer;
    }
}

impl Cell {
    pub fn blank() -> Cell {
        Cell::styled(" ", Color::DEFAULT, Color::DEFAULT, 0)
    }

    pub fn styled(text: &str, fg: Color, bg: Color, style: u16) -> Cell {
        Cell {
            text: text.into(),
            fg,
            bg,
            style: style & flags::STYLE,
            wide: false,
            spacer: false,
        }
    }

    /// A two-column cell; the frame's next cell must be [`Cell::spacer`].
    pub fn wide(text: &str, fg: Color, bg: Color, style: u16) -> Cell {
        Cell {
            wide: true,
            ..Cell::styled(text, fg, bg, style)
        }
    }

    pub fn spacer(fg: Color, bg: Color) -> Cell {
        Cell {
            text: String::new(),
            spacer: true,
            ..Cell::styled(" ", fg, bg, 0)
        }
    }

    /// What a cleared screen already shows.
    pub fn is_plain_blank(&self) -> bool {
        self.text == " "
            && self.fg == Color::DEFAULT
            && self.bg == Color::DEFAULT
            && self.style == 0
            && !self.wide
            && !self.spacer
    }
}

/// The cursor as the host shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorState {
    pub row: usize,
    pub col: usize,
    pub visible: bool,
    pub shape: CursorShape,
    pub blink: bool,
}

/// A whole screen.
#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    pub cursor: CursorState,
    /// The assumed host palette used for ANSI colour downgrade.
    pub palette: Box<[[u8; 3]; 256]>,
}

/// A cell's text made safe for the host: a control (C0, DEL, C1 such as U+009B CSI) never reaches it as text, it is
/// shown as U+FFFD instead.
pub fn host_text(text: &mut String) {
    if text.chars().any(char::is_control) {
        *text = text
            .chars()
            .map(|ch| if ch.is_control() { '\u{FFFD}' } else { ch })
            .collect();
    }
}

impl Clone for Frame {
    fn clone(&self) -> Frame {
        Frame {
            cells: self.cells.clone(),
            palette: self.palette.clone(),
            ..*self
        }
    }

    /// Reuses the cell vector, each cell's text and the palette's box (see `Cell`'s `clone_from`).
    fn clone_from(&mut self, src: &Frame) {
        self.cols = src.cols;
        self.rows = src.rows;
        self.cells.clone_from(&src.cells);
        self.cursor = src.cursor;
        self.palette.clone_from(&src.palette);
    }
}

impl Frame {
    /// A blank screen, the cursor visible at the top left, xterm's palette.
    pub fn new(cols: usize, rows: usize) -> Frame {
        Frame {
            cols,
            rows,
            cells: vec![Cell::blank(); cols * rows],
            cursor: CursorState {
                row: 0,
                col: 0,
                visible: true,
                shape: CursorShape::Block,
                blink: true,
            },
            palette: Box::new(xiu_term::palette(&xiu_term::Theme::default())),
        }
    }

    /// The visible screen of `term`, the alternate one when a program switched to it.
    pub fn from_term(term: &Term) -> Frame {
        let (cols, rows) = (term.cols(), term.rows());
        let reverse = term.modes().reverse;
        let host = xiu_term::Theme::default();
        let palette = Box::new(xiu_term::palette(&host));
        let color = |color: Color, fg: bool| match color.kind() {
            ColorKind::Default => {
                let rgb = term.color_of(color, fg);
                if rgb == if fg { host.fg } else { host.bg } {
                    color
                } else {
                    Color::rgb(rgb[0], rgb[1], rgb[2])
                }
            }
            ColorKind::Indexed(i) if term.palette(i) != palette[i as usize] => {
                let [r, g, b] = term.palette(i);
                Color::rgb(r, g, b)
            }
            _ => color,
        };
        let mut cells = Vec::with_capacity(cols * rows);
        let mut text = String::new();
        for r in 0..rows {
            for c in term.row_cells(r) {
                text.clear();
                if !c.is_spacer() {
                    term.cell_text(c, &mut text);
                    if text.is_empty() {
                        text.push(' ');
                    }
                    host_text(&mut text);
                }
                let mut style = c.flags & flags::STYLE;
                // A reversed screen swaps the two defaults. Said as inverse, the host's own do it, on mono too.
                let (mut fg, mut bg) = (c.fg, c.bg);
                if reverse && (fg == Color::DEFAULT || bg == Color::DEFAULT) {
                    (fg, bg) = (bg, fg);
                    style ^= flags::INVERSE;
                    if style & flags::INVERSE != 0 {
                        // many hosts would make the ground faint, not the ink
                        style &= !flags::FAINT;
                    }
                }
                cells.push(Cell {
                    text: text.clone(),
                    fg: color(fg, true),
                    bg: color(bg, false),
                    style,
                    wide: c.is_wide(),
                    spacer: c.is_spacer(),
                });
            }
        }
        let cur = term.cursor();
        let (shape, blink) = term.cursor_style();
        Frame {
            cols,
            rows,
            cells,
            cursor: CursorState {
                row: cur.row.min(rows.saturating_sub(1)),
                col: cur.col.min(cols.saturating_sub(1)),
                visible: term.modes().cursor_visible,
                shape,
                blink,
            },
            palette,
        }
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn cell(&self, row: usize, col: usize) -> &Cell {
        &self.cells[row * self.cols + col]
    }

    pub(crate) fn cell_mut(&mut self, row: usize, col: usize) -> &mut Cell {
        &mut self.cells[row * self.cols + col]
    }

    pub fn set(&mut self, row: usize, col: usize, cell: Cell) {
        self.cells[row * self.cols + col] = cell;
    }

    /// Writes `text` from (`row`, `col`), one cell per character, in the default colours: for tests and notes.
    pub fn put_str(&mut self, row: usize, col: usize, text: &str) {
        for (i, ch) in text.chars().enumerate() {
            if col + i < self.cols {
                self.set(
                    row,
                    col + i,
                    Cell::styled(&ch.to_string(), Color::DEFAULT, Color::DEFAULT, 0),
                );
            }
        }
    }
}
