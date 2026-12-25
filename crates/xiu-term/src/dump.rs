//! The screen as readable text: golden streams compare it, and it can be read beside a recording.

use std::fmt::Write;

use crate::cell::{Cell, ColorKind, flags};
use crate::select::NoSubst;
use crate::term::Term;

fn color(c: crate::cell::Color) -> String {
    match c.kind() {
        ColorKind::Default => String::new(),
        ColorKind::Indexed(i) => format!("{i}"),
        ColorKind::Rgb([r, g, b]) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

fn style(c: &Cell) -> String {
    let mut s = String::new();
    let f = c.flags;
    for (bit, name) in [
        (flags::BOLD, "bold"),
        (flags::FAINT, "faint"),
        (flags::ITALIC, "italic"),
        (flags::BLINK, "blink"),
        (flags::INVERSE, "inverse"),
        (flags::INVISIBLE, "invisible"),
        (flags::STRIKE, "strike"),
        (flags::OVERLINE, "overline"),
    ] {
        if f & bit != 0 {
            s.push(' ');
            s.push_str(name);
        }
    }
    let ul = (f & flags::UL_MASK) >> flags::UL_SHIFT;
    if ul != 0 {
        let _ = write!(s, " ul{ul}");
    }
    if c.fg != crate::cell::Color::DEFAULT {
        let _ = write!(s, " fg={}", color(c.fg));
    }
    if c.bg != crate::cell::Color::DEFAULT {
        let _ = write!(s, " bg={}", color(c.bg));
    }
    s
}

impl Term {
    /// The visible screen's rows as text, trailing blanks trimmed.
    pub fn screen_lines(&self) -> Vec<String> {
        let first = self.line_of(0, 0);
        (0..self.rows() as u64)
            .map(|r| {
                let mut s = String::new();
                self.row_text(first + r, 0..self.cols(), &NoSubst, &mut s);
                s
            })
            .collect()
    }

    /// The scrollback's rows as text.
    pub fn scrollback_lines(&self) -> Vec<String> {
        let first = self.scrollback().first_abs();
        (0..self.scrollback().len() as u64)
            .map(|i| {
                let mut s = String::new();
                self.row_text(first + i, 0..usize::MAX, &NoSubst, &mut s);
                s
            })
            .collect()
    }

    /// The screen, its cursor, its modes and its styles as readable text: `r03 |text|+` (`+` when the row wraps),
    /// then `a03 4-9 bold fg=1` for each run with a style.
    pub fn dump(&self) -> String {
        let c = self.cursor();
        let m = self.modes();
        let mut out = format!(
            "{}x{} cursor {},{}{} {} scrollback {}\n",
            self.cols(),
            self.rows(),
            c.row,
            c.col,
            if c.pending { " pending" } else { "" },
            if self.alt_screen() { "alt" } else { "primary" },
            self.scrollback().len()
        );
        let mut modes = Vec::new();
        for (on, name) in [
            (!m.cursor_visible, "hidden"),
            (m.app_cursor, "decckm"),
            (m.app_keypad, "deckpam"),
            (m.origin, "decom"),
            (!m.autowrap, "nowrap"),
            (m.insert, "irm"),
            (m.bracketed_paste, "2004"),
            (m.grapheme, "2027"),
            (m.reverse, "decscnm"),
        ] {
            if on {
                modes.push(name);
            }
        }
        if !modes.is_empty() {
            let _ = writeln!(out, "modes {}", modes.join(" "));
        }
        for (r, text) in self.screen_lines().iter().enumerate() {
            let wrapped = self.row(r).wrapped();
            let _ = writeln!(out, "r{r:02} |{text}|{}", if wrapped { "+" } else { "" });
        }
        for r in 0..self.rows() {
            let cells = self.row_cells(r);
            let mut i = 0;
            while i < cells.len() {
                let s = style(&cells[i]);
                let mut j = i + 1;
                while j < cells.len() && style(&cells[j]) == s {
                    j += 1;
                }
                if !s.is_empty() {
                    let _ = writeln!(out, "a{r:02} {}-{}{s}", i, j - 1);
                }
                i = j;
            }
        }
        out
    }
}
