//! A [`Frame`] as ANSI/VT bytes: a full repaint, or only what changed since the frame before.
//!
//! Every SGR starts from `0`, so a cell's look never depends on what the host had before. The host's cursor is
//! trusted only after a printable ASCII character: after anything wider, a cluster or a non-ASCII character the next
//! cell is placed with CUP, so a host whose width tables differ from `xiu_term::width`'s cannot shift a row.
//! A frame is wrapped in synchronized output (2026) with the cursor hidden while it is drawn.

use crate::caps::{Depth, push_sgr};
use crate::frame::{Cell, Frame};
use std::fmt::Write;
use xiu_term::CursorShape;
use xiu_term::cell::{Color, flags};

/// What the host is sent when Classic mode starts: its alternate screen, bracketed paste and focus reports (both
/// translated for the inner program by [`crate::input::HostInput`]).
pub const ENTER: &[u8] = b"\x1b[?1049h\x1b[?2004h\x1b[?1004h\x1b[H\x1b[2J";

/// What leaves the host as it was: the style, every input mode Classic mode may have set, the cursor's look, the
/// main screen.
pub const LEAVE: &[u8] =
    b"\x1b[?2026l\x1b[0m\x1b[?1l\x1b>\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\
\x1b[?1005l\x1b[?1015l\x1b[?2027l\x1b[<u\
\x1b[?1004l\x1b[?2004l\x1b[0 q\x1b[?25h\x1b[?1049l";

/// Draws frames for one host.
#[derive(Debug)]
pub struct Renderer {
    depth: Depth,
    /// The host's SGR state: the (fg, bg, style) last set, `None` when unknown.
    pen: Option<(Color, Color, u16)>,
    /// Where the host's cursor is, when known.
    at: Option<(usize, usize)>,
    shape: Option<(CursorShape, bool)>,
    shown: Option<bool>,
    prev: Option<Frame>,
}

impl Renderer {
    pub fn new(depth: Depth) -> Renderer {
        Renderer {
            depth,
            pen: None,
            at: None,
            shape: None,
            shown: None,
            prev: None,
        }
    }

    pub fn depth(&self) -> Depth {
        self.depth
    }

    /// The next [`Renderer::draw`] repaints everything (after a resize, or when the host may have been written to).
    pub fn invalidate(&mut self) {
        *self = Renderer::new(self.depth);
    }

    /// `frame`'s bytes: a repaint at first or after a size change, else only what differs from the last frame.
    pub fn draw(&mut self, frame: &Frame) -> Vec<u8> {
        let (out, next) = match self.prev.take() {
            Some(mut p) if p.cols() == frame.cols() && p.rows() == frame.rows() => {
                let out = self.diff_with(Prev::Mut(&mut p), frame);
                (out, p)
            }
            Some(mut p) => {
                let out = self.repaint(frame);
                // copied into the last frame's buffers: no allocation per cell once they have grown
                p.clone_from(frame);
                (out, p)
            }
            None => (self.repaint(frame), frame.clone()),
        };
        self.prev = Some(next);
        out
    }

    /// Clears the host's screen and draws every cell that is not blank.
    pub fn repaint(&mut self, frame: &Frame) -> Vec<u8> {
        let mut out = String::from("\x1b[?2026h\x1b[?25l\x1b[0m\x1b[H\x1b[2J");
        self.shown = Some(false);
        self.pen = Some((Color::DEFAULT, Color::DEFAULT, 0));
        self.at = Some((0, 0));
        for r in 0..frame.rows() {
            for c in 0..frame.cols() {
                let cell = frame.cell(r, c);
                if !cell.spacer && !cell.is_plain_blank() {
                    self.put(&mut out, frame, cell, r, c);
                }
            }
        }
        self.finish(&mut out, frame);
        out.push_str("\x1b[?2026l");
        out.into_bytes()
    }

    /// Only the cells of `frame` that differ from `prev` (the same size), and the cursor; nothing when both match.
    pub fn diff(&mut self, prev: &Frame, frame: &Frame) -> Vec<u8> {
        self.diff_with(Prev::Ref(prev), frame)
    }

    fn diff_with(&mut self, mut prev: Prev<'_>, frame: &Frame) -> Vec<u8> {
        debug_assert!(prev.frame().cols() == frame.cols() && prev.frame().rows() == frame.rows());
        let mut out = String::new();
        let mut any = false;
        for r in 0..frame.rows() {
            for c in 0..frame.cols() {
                let cell = frame.cell(r, c);
                if prev.frame().cell(r, c) == cell {
                    continue;
                }
                if !any {
                    any = true;
                    out.push_str("\x1b[?2026h\x1b[?25l");
                    self.shown = Some(false);
                }
                // a wide character and its spacer change together in a consistent frame (a cell cannot stop being
                // a spacer without its lead changing too): the lead draws both, a spacer is never drawn on its own
                if !(cell.spacer && c > 0 && frame.cell(r, c - 1).wide) {
                    self.put(&mut out, frame, cell, r, c);
                }
                if let Prev::Mut(p) = &mut prev {
                    p.cell_mut(r, c).clone_from(cell);
                }
            }
        }
        let cursor_same = prev.frame().cursor == frame.cursor
            && self.at == Some((frame.cursor.row, frame.cursor.col))
            && self.shown == Some(frame.cursor.visible);
        if let Prev::Mut(p) = &mut prev {
            if p.cursor != frame.cursor {
                p.cursor = frame.cursor;
            }
            if p.palette != frame.palette {
                p.palette.clone_from(&frame.palette);
            }
        }
        if !any && cursor_same {
            return Vec::new();
        }
        self.finish(&mut out, frame);
        if any {
            out.push_str("\x1b[?2026l");
        }
        out.into_bytes()
    }

    /// CUP to (`r`, `c`) unless the host's cursor is known to be there.
    fn goto(&mut self, out: &mut String, r: usize, c: usize) {
        if self.at != Some((r, c)) {
            let _ = write!(out, "\x1b[{};{}H", r + 1, c + 1);
            self.at = Some((r, c));
        }
    }

    fn put(&mut self, out: &mut String, frame: &Frame, cell: &Cell, r: usize, c: usize) {
        self.goto(out, r, c);
        let key = (cell.fg, cell.bg, cell.style);
        if self.pen != Some(key) {
            self.sgr(out, cell, frame);
            self.pen = Some(key);
        }
        let ascii = matches!(cell.text.as_bytes(), [b] if b.is_ascii_graphic() || *b == b' ');
        if cell.spacer || cell.text.is_empty() {
            out.push(' ');
        } else {
            out.push_str(&cell.text);
        }
        // a wide cell is never ascii: only a one-column printable ASCII cell leaves the host's cursor trusted
        self.at = (ascii && !cell.wide && c + 1 < frame.cols()).then_some((r, c + 1));
    }

    fn sgr(&self, out: &mut String, cell: &Cell, frame: &Frame) {
        out.push_str("\x1b[0");
        let s = cell.style;
        for (bit, code) in [
            (flags::BOLD, "1"),
            (flags::FAINT, "2"),
            (flags::ITALIC, "3"),
            (flags::BLINK, "5"),
            (flags::INVERSE, "7"),
            (flags::INVISIBLE, "8"),
            (flags::STRIKE, "9"),
        ] {
            if s & bit != 0 {
                out.push(';');
                out.push_str(code);
            }
        }
        if s & flags::UL_MASK != 0 {
            out.push_str(";4");
        }
        push_sgr(out, cell.fg, true, self.depth, &frame.palette);
        push_sgr(out, cell.bg, false, self.depth, &frame.palette);
        out.push('m');
    }

    fn finish(&mut self, out: &mut String, frame: &Frame) {
        let cur = frame.cursor;
        self.goto(out, cur.row, cur.col);
        if self.shape != Some((cur.shape, cur.blink)) {
            let n = match cur.shape {
                CursorShape::Block => 2,
                CursorShape::Underline => 4,
                CursorShape::Bar => 6,
            } - cur.blink as u8;
            let _ = write!(out, "\x1b[{n} q");
            self.shape = Some((cur.shape, cur.blink));
        }
        if self.shown != Some(cur.visible) {
            out.push_str(if cur.visible {
                "\x1b[?25h"
            } else {
                "\x1b[?25l"
            });
            self.shown = Some(cur.visible);
        }
    }
}

enum Prev<'a> {
    Ref(&'a Frame),
    Mut(&'a mut Frame),
}

impl Prev<'_> {
    fn frame(&self) -> &Frame {
        match self {
            Prev::Ref(f) => f,
            Prev::Mut(f) => f,
        }
    }
}
