//! A second emulator to compare against: `vt100` 0.18 (MIT), a dev-dependency only, never shipped. Generated streams of
//! what both emulators do the same way are fed to both, one operation at a time, and after each one every row's text
//! and the cursor must agree; the same stream fed again in random reads must end on the same screen. Where vt100
//! differs from xterm on purpose, the stream steers clear and [`Gen::op`] says why. It starts nothing.

use std::num::NonZeroU16;

use xiu_term::testing::Rng;
use xiu_term::{Config, TabKind, Term};

const COLS: usize = 20;
const ROWS: usize = 6;

fn xiu() -> Term {
    Term::new(Config {
        cols: COLS,
        rows: ROWS,
        kind: TabKind::Program,
        ..Default::default()
    })
}

fn vt() -> vt100::Parser {
    vt100::Parser::new(
        NonZeroU16::new(ROWS as u16).unwrap(),
        NonZeroU16::new(COLS as u16).unwrap(),
        0,
    )
}

/// vt100's rows as Xiu's `screen_lines` gives them: a wide character once, an empty cell a space, the row's trailing
/// spaces cut.
fn vt_lines(p: &vt100::Parser) -> Vec<String> {
    let s = p.screen();
    (0..ROWS as u16)
        .map(|r| {
            let mut line = String::new();
            for c in 0..COLS as u16 {
                let cell = s.cell(r, c).unwrap();
                if cell.is_wide_continuation() {
                    continue;
                }
                match cell.contents() {
                    "" => line.push(' '),
                    t => line.push_str(t),
                }
            }
            line.trim_end_matches(' ').to_string()
        })
        .collect()
}

fn xiu_lines(t: &Term) -> Vec<String> {
    t.screen_lines()
        .into_iter()
        .map(|l| l.trim_end_matches(' ').to_string())
        .collect()
}

/// The cursor as both say it: vt100 keeps a pending wrap as the column past the last, xterm (and Xiu) as the last
/// column with a flag.
fn vt_cursor(p: &vt100::Parser) -> (usize, usize) {
    let (r, c) = p.screen().cursor_position();
    (r as usize, (c as usize).min(COLS - 1))
}

fn xiu_cursor(t: &Term) -> (usize, usize) {
    (t.cursor().row, t.cursor().col)
}

struct Gen {
    rng: Rng,
    /// The scroll region's top and bottom rows, as the stream set them.
    top: usize,
    bottom: usize,
    /// A DECSC on this screen since the last switch.
    saved: bool,
}

impl Gen {
    fn n(&mut self, max: u64) -> u64 {
        1 + self.rng.below(max)
    }

    /// One operation, from where the cursors are. Where vt100 differs from xterm on purpose, the operation is steered:
    /// - a pending wrap: vt100's cursor is past the last column, so BS and CUB land one column further right, EL,
    ///   ICH, DCH and ECH reach no cell, and after ED the next character still wraps (xterm's erases end the pending
    ///   wrap); a CR goes first;
    /// - vt100's cursor still past the last column after a move up or down, where xterm's move ended the pending
    ///   wrap (`vt_past` without Xiu's pending): a CR goes first, whatever comes;
    /// - ICH, DCH, ECH, EL and ED with the cursor on a wide character's right half: Xiu clears the pair the edit
    ///   splits, vt100 keeps the character; a BS goes first, onto its left half;
    /// - a wide character with one column left: Xiu leaves a blank there (as Alacritty), vt100 the cell as it was; a
    ///   CR LF goes first;
    /// - RI on the page's top row above a region: xterm does nothing, vt100 scrolls the region down; a LF goes first;
    /// - DECSTBM: xterm homes the cursor to the page's top-left corner, vt100 to the region's top row; a CUP follows;
    /// - IL and DL: xterm (as the VT510) puts the cursor in the first column, vt100 leaves it; a CR follows;
    /// - CUU and CUD from outside a region: xterm stops at the margin it meets, vt100 only inside the region; the
    ///   cursor moves across instead there;
    /// - 1049: xterm keeps the cursor where it was on entering, vt100 starts the alternate screen at its top-left
    ///   corner (a CUP follows); xterm's margins are one for both screens, vt100's one per screen (the margins are
    ///   reset before each switch); xterm keeps each screen's DECSC across switches, vt100 starts the alternate
    ///   screen's afresh (DECRC only after a DECSC since the last switch).
    fn op(&mut self, t: &Term, p: &vt100::Parser) -> String {
        let (pending, col, row) = (t.cursor().pending, t.cursor().col, t.cursor().row);
        let (vt_row, vt_col) = p.screen().cursor_position();
        let vt_past = vt_col as usize >= COLS;
        let on_spacer = !vt_past
            && p.screen()
                .cell(vt_row, vt_col)
                .is_some_and(|c| c.is_wide_continuation());
        let s = match self.rng.below(24) {
            0..=3 => {
                let len = self.n(12);
                (0..len)
                    .map(|_| *self.rng.pick(&['a', 'b', 'c', 'X', 'Y', '0', '1', ' ']))
                    .collect()
            }
            4 | 5 => {
                let wide = *self.rng.pick(&['修', '字']);
                if col + 1 == COLS && !pending {
                    format!("\r\n{wide}")
                } else {
                    wide.to_string()
                }
            }
            6 => "\r".into(),
            7 => "\n".into(),
            8 => "\r\n".into(),
            9 => "\x08".into(),
            10 => format!("\x1b[{};{}H", self.n(ROWS as u64), self.n(COLS as u64)),
            11 if row < self.top || row > self.bottom => {
                format!("\x1b[{}{}", self.n(4), self.rng.pick(&['C', 'D']))
            }
            11 => format!("\x1b[{}{}", self.n(4), self.rng.pick(&['A', 'B', 'C', 'D'])),
            12 => format!("\x1b[{}{}", self.n(COLS as u64), self.rng.pick(&['G', 'd'])),
            13 => format!("\x1b[{}K", self.rng.below(3)),
            14 => format!("\x1b[{}J", self.rng.below(3)),
            15 => format!("\x1b[{}{}", self.n(4), self.rng.pick(&['@', 'P', 'X'])),
            16 => format!("\x1b[{}{}\r", self.n(3), self.rng.pick(&['L', 'M'])),
            17 => format!("\x1b[{}{}", self.n(3), self.rng.pick(&['S', 'T'])),
            18 => {
                if self.rng.below(3) == 0 {
                    (self.top, self.bottom) = (0, ROWS - 1);
                    "\x1b[r\x1b[H".into()
                } else {
                    let top = self.n(ROWS as u64 - 1);
                    let bottom = top + self.n(ROWS as u64 - top);
                    (self.top, self.bottom) = (top as usize - 1, bottom as usize - 1);
                    format!("\x1b[{top};{bottom}r\x1b[H")
                }
            }
            19 if row == 0 && self.top > 0 => "\n\x1bM".into(),
            19 => "\x1bM".into(),
            20 if self.saved && self.rng.below(2) == 0 => "\x1b8".into(),
            20 => {
                self.saved = true;
                "\x1b7".into()
            }
            21 => {
                (self.top, self.bottom, self.saved) = (0, ROWS - 1, false);
                self.rng
                    .pick(&["\x1b[r\x1b[?1049h\x1b[H", "\x1b[r\x1b[?1049l"])
                    .to_string()
            }
            22 => self
                .rng
                .pick(&["\x1b[1m", "\x1b[0m", "\x1b[31m", "\x1b[44m"])
                .to_string(),
            _ => "\t".into(),
        };
        let edits =
            s == "\x08" || s.starts_with("\x1b[") && s.ends_with(['D', 'J', 'K', '@', 'P', 'X']);
        if pending && edits || vt_past && !pending {
            format!("\r{s}")
        } else if on_spacer && edits {
            format!("\x08{s}")
        } else {
            s
        }
    }
}

fn show(lines: &[String]) -> String {
    lines.iter().map(|l| format!("|{l}|\n")).collect()
}

/// 300 streams of 120 operations each; `XIU_VT100_SEEDS` asks for more.
#[test]
fn xiu_and_vt100_agree_on_what_both_do_alike() {
    let seeds: u64 = std::env::var("XIU_VT100_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);
    let mut ops_run = 0;
    for seed in 1..=seeds {
        let mut g = Gen {
            rng: Rng(seed),
            top: 0,
            bottom: ROWS - 1,
            saved: false,
        };
        let (mut t, mut p) = (xiu(), vt());
        let mut stream = String::new();
        for i in 0..120 {
            let op = g.op(&t, &p);
            t.advance(op.as_bytes());
            p.process(op.as_bytes());
            stream.push_str(&op);
            ops_run += 1;
            let (a, b) = (xiu_lines(&t), vt_lines(&p));
            assert!(
                a == b && xiu_cursor(&t) == vt_cursor(&p),
                "seed {seed}, op {i} {op:?}\nxiu {:?}:\n{}vt100 {:?}:\n{}stream {stream:?}",
                xiu_cursor(&t),
                show(&a),
                vt_cursor(&p),
                show(&b)
            );
        }
        // the same stream in random reads ends on the same screen (both parsers carry what a read cuts)
        let mut rng = Rng(seed ^ 0x5eed);
        let (mut t2, mut p2) = (xiu(), vt());
        let bytes = stream.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            let n = (1 + rng.below(9) as usize).min(bytes.len() - at);
            t2.advance(&bytes[at..at + n]);
            p2.process(&bytes[at..at + n]);
            at += n;
        }
        assert_eq!(xiu_lines(&t2), xiu_lines(&t), "seed {seed}: Xiu in reads");
        assert_eq!(vt_lines(&p2), vt_lines(&p), "seed {seed}: vt100 in reads");
    }
    assert_eq!(ops_run, seeds * 120);
}
