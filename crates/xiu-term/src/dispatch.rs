//! `vte`'s callbacks and the OSC reader's, decoded by Xiu's own code: C0 controls, ESC, CSI (with the modes and the
//! replies), DCS (DECRQSS, XTGETTCAP) and OSC (OSC 20462 is reserved for Xiu and does nothing).
//!
//! **Every reply is built from parsed numbers and enumerations,** never from bytes copied out of the stream.

use vte::{Params, Perform};

use crate::cell::{Color, flags};
use crate::osc::OscSink;
use crate::term::{Charset, Core, CursorShape, DCS_MAX, Dcs, Event, MouseMode, Shape, TITLE_MAX};
use crate::{TabKind, ViewerAction};

/// DA1: a VT220-class terminal with ANSI colour; no sixel claimed.
pub const DA1: &[u8] = b"\x1b[?62;22c";
/// DA2: a fixed protocol constant, never Xiu's build version.
pub const DA2: &[u8] = b"\x1b[>1;277;0c";

/// The first value of each parameter (at most 32, as `vte` keeps).
struct Args {
    v: [u16; 32],
    n: usize,
}

impl Args {
    fn new(params: &Params) -> Args {
        let mut v = [0u16; 32];
        let mut n = 0;
        for p in params.iter() {
            if n < 32 {
                v[n] = p.first().copied().unwrap_or(0);
                n += 1;
            }
        }
        Args { v, n }
    }

    /// The `i`th parameter, `def` when missing or 0 (counts and positions).
    fn get(&self, i: usize, def: u16) -> u16 {
        if i < self.n && self.v[i] != 0 {
            self.v[i]
        } else {
            def
        }
    }

    /// The `i`th parameter as written, 0 when missing (selectors).
    fn raw(&self, i: usize) -> u16 {
        if i < self.n { self.v[i] } else { 0 }
    }

    fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        self.v[..self.n].iter().copied()
    }

    fn rectangle(&self, start: usize) -> [u16; 4] {
        std::array::from_fn(|i| self.raw(start + i))
    }
}

/// A count, clamped to what the screen can show.
fn count(a: &Args, i: usize, max: usize) -> usize {
    (a.get(i, 1) as usize).min(max.max(1))
}

impl Perform for Core {
    #[inline]
    fn print(&mut self, c: char) {
        self.print_char(c);
    }

    #[inline]
    fn execute(&mut self, byte: u8) {
        self.end_grapheme();
        match byte {
            0x07 => self.event(Event::Bell),
            0x08 => {
                if self.cur.col > 0 {
                    self.cur.col -= 1;
                }
                self.cur.pending = false;
            }
            0x09 => self.tab_forward(1),
            0x0A..=0x0C => {
                self.end_wrap_before_linefeed();
                self.linefeed();
                if self.modes.newline {
                    self.carriage_return();
                }
            }
            0x0D => self.carriage_return(),
            0x0E => self.cur.gl = 1,
            0x0F => self.cur.gl = 0,
            // ENQ: no answerback; CAN and SUB (also the OSC reader's), NUL, and 8-bit C1 bytes: nothing (UTF-8 only)
            _ => {}
        }
    }

    fn hook(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
        self.end_grapheme();
        self.dcs = Some(match (inter, action, ignore) {
            ([b'$'], 'q', false) => Dcs::Rqss(Vec::new()),
            ([b'+'], 'q', false) => Dcs::Getcap(Vec::new()),
            _ => {
                self.unsupported(shape(b'P', inter, action, params.len()));
                Dcs::Ignored
            }
        });
    }

    fn put(&mut self, byte: u8) {
        let over = match &mut self.dcs {
            Some(Dcs::Rqss(b)) | Some(Dcs::Getcap(b)) => {
                if b.len() < DCS_MAX {
                    b.push(byte);
                    false
                } else {
                    true
                }
            }
            _ => false,
        };
        if over {
            self.counts.dcs_capped += 1;
            self.dcs = Some(Dcs::Ignored);
        }
    }

    fn unhook(&mut self) {
        match self.dcs.take() {
            Some(Dcs::Rqss(b)) => self.decrqss(&b),
            Some(Dcs::Getcap(b)) => self.xtgettcap(&b),
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, _params: &[&[u8]], _bel: bool) {
        // never reached: the OSC reader takes every OSC string out of the stream
    }

    fn csi_dispatch(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
        self.end_grapheme();
        if ignore {
            self.unsupported(shape(b'[', inter, action, params.len()));
            return;
        }
        let a = Args::new(params);
        let (rows, cols) = (self.rows, self.cols);
        match (inter, action) {
            // ICH outside the left and right margins does nothing, as xterm's
            ([], '@') if self.in_hmargins() => {
                let (r, c) = (self.cur.row, self.cur.col);
                self.insert_blanks(r, c, count(&a, 0, cols));
                self.cur.pending = false;
            }
            ([], '@') => self.cur.pending = false,
            ([], 'A') => self.up(count(&a, 0, rows)),
            ([], 'B') | ([], 'e') => self.down(count(&a, 0, rows)),
            ([], 'C') | ([], 'a') => {
                let c = self.cur.col + count(&a, 0, cols);
                self.goto(self.cur.row, c);
            }
            ([], 'D') => {
                let c = self.cur.col.saturating_sub(count(&a, 0, cols));
                self.goto(self.cur.row, c);
            }
            ([], 'E') => {
                self.down(count(&a, 0, rows));
                self.cur.col = 0;
            }
            ([], 'F') => {
                self.up(count(&a, 0, rows));
                self.cur.col = 0;
            }
            ([], 'G') | ([], '`') => self.goto(self.cur.row, a.get(0, 1) as usize - 1),
            ([], 'H') | ([], 'f') => self.goto_origin(a.get(0, 1) as usize, a.get(1, 1) as usize),
            ([], 'I') => self.tab_forward(count(&a, 0, cols)),
            ([], 'Z') => self.tab_back(count(&a, 0, cols)),
            ([], 'J') => self.erase_display(a.raw(0)),
            ([], 'K') => self.erase_line(a.raw(0)),
            // DECSED and DECSEL: the same, except that protected cells stay
            ([b'?'], 'J') => self.selective_erase_display(a.raw(0)),
            ([b'?'], 'K') => self.selective_erase_line(a.raw(0)),
            // DEC rectangle commands accept ordinary parameters only.
            ([b'$'], 'v' | 'x' | 'z' | '{') if params.iter().all(|p| p.len() == 1) => {
                match action {
                    // Like xterm, use the active screen for both pages.
                    'v' => self.copy_rectangle(a.rectangle(0), a.raw(5), a.raw(6)),
                    'x' => self.fill_rectangle(a.rectangle(1), a.get(0, u16::from(b' '))),
                    'z' => self.edit_rectangle(a.rectangle(0), Some(' ')),
                    _ => self.edit_rectangle(a.rectangle(0), None),
                }
            }
            ([b'*'], 'x') if params.iter().all(|p| p.len() == 1) => {
                self.attr_extent = a.raw(0);
            }
            // Counted as unsupported and not answered unless the embedder asks for it (Config::screen_checksums).
            ([b'*'], 'y') if self.cfg.screen_checksums && params.iter().all(|p| p.len() == 1) => {
                // xterm treats one or two supplied parameters as the top and left as well.
                let bounds = a.rectangle(if a.n > 2 { 2 } else { 0 });
                if let Some(checksum) = self.rectangle_checksum(bounds) {
                    let id = a.raw(0);
                    self.reply(format!("\x1bP{id}!~{checksum:04X}\x1b\\").as_bytes());
                }
            }
            ([b'$'], 'r' | 't') if params.iter().all(|p| p.len() == 1) => {
                let (clear, flip) = rectangle_attr_masks(a.iter().skip(4), action == 't');
                self.mark_rectangle(a.rectangle(0), clear, flip);
            }
            // DECSCA: 1 protects what is printed next, 0 and 2 do not
            ([b'"'], 'q') => match a.raw(0) {
                1 => self.cur.pen.flags |= flags::PROTECTED,
                0 | 2 => self.cur.pen.flags &= !flags::PROTECTED,
                _ => {}
            },
            ([], 'L') => self.insert_lines(count(&a, 0, rows)),
            ([], 'M') => self.delete_lines(count(&a, 0, rows)),
            ([], 'P') => self.delete_chars(count(&a, 0, cols)),
            ([], 'X') => {
                let (r, c) = (self.cur.row, self.cur.col);
                let n = count(&a, 0, cols);
                self.erase_cells(r, c, c + n);
                self.cur.pending = false;
            }
            ([], 'S') => self.scroll_up_by(count(&a, 0, rows), true),
            ([], 'T') if a.n <= 1 => self.scroll_down_by(count(&a, 0, rows), true),
            ([], 'b') => self.repeat(a.get(0, 1) as usize),
            ([], 'c') if a.raw(0) == 0 => self.reply(DA1),
            ([b'>'], 'c') if a.raw(0) == 0 => self.reply(DA2),
            ([], 'd') => {
                if self.modes.origin {
                    let r = (self.top + a.get(0, 1) as usize - 1).min(self.bottom);
                    self.goto(r, self.cur.col);
                } else {
                    self.goto(a.get(0, 1) as usize - 1, self.cur.col);
                }
            }
            ([], 'g') => match a.raw(0) {
                0 => {
                    let c = self.cur.col;
                    self.tabs[c] = false;
                }
                3 => self.tabs.iter_mut().for_each(|t| *t = false),
                _ => {}
            },
            ([], 'h') | ([], 'l') => {
                for m in a.iter() {
                    self.set_ansi_mode(m, action == 'h');
                }
            }
            ([b'?'], 'h') | ([b'?'], 'l') => {
                for m in a.iter() {
                    self.set_dec_mode(m, action == 'h');
                }
            }
            ([], 'm') => self.sgr(params),
            // XTMODKEYS, resource 4 only: modifyOtherKeys set, reset and queried
            ([b'>'], 'm') => {
                if a.raw(0) == 4 && a.raw(1) <= 2 {
                    self.keyboard.modify_other_keys = a.raw(1);
                }
            }
            ([b'>'], 'n') if a.raw(0) == 4 => self.keyboard.modify_other_keys = 0,
            ([b'?'], 'm') if a.raw(0) == 4 => {
                let level = self.keyboard.modify_other_keys;
                self.reply(format!("\x1b[>4;{level}m").as_bytes());
            }
            ([], 'n') => match a.raw(0) {
                5 => self.reply(b"\x1b[0n"),
                6 => {
                    let (r, c) = self.report_pos();
                    self.reply(format!("\x1b[{r};{c}R").as_bytes());
                }
                _ => {}
            },
            ([b'?'], 'n') if a.raw(0) == 6 => {
                let (r, c) = self.report_pos();
                self.reply(format!("\x1b[?{r};{c};1R").as_bytes());
            }
            ([], 'r') => {
                let top = a.get(0, 1) as usize;
                let bottom = (a.get(1, rows as u16) as usize).min(rows);
                if top < bottom {
                    self.top = top - 1;
                    self.bottom = bottom - 1;
                    self.goto_origin(1, 1);
                }
            }
            // DECSLRM while DECLRMM is set (bare CSI s too, the whole width), as xterm's: ignored unless left < right
            ([], 's') if self.modes.lrmm && a.n <= 2 => {
                let left = a.get(0, 1) as usize;
                let right = (a.get(1, cols as u16) as usize).min(cols);
                if left < right {
                    self.left = left - 1;
                    self.right = right - 1;
                    self.goto_origin(1, 1);
                }
            }
            ([], 's') if a.n == 0 || (a.n == 1 && a.raw(0) == 0) => self.save_cursor(),
            ([], 'u') => self.restore_cursor(),
            // kitty's progressive keyboard enhancement: query, push, pop and set, per screen
            ([b'?'], 'u') => {
                let f = self.kitty[self.alt_on as usize].flags;
                self.reply(format!("\x1b[?{f}u").as_bytes());
            }
            ([b'>'], 'u') => self.kitty[self.alt_on as usize].push(a.raw(0)),
            ([b'<'], 'u') => self.kitty[self.alt_on as usize].pop(a.get(0, 1)),
            ([b'='], 'u') => self.kitty[self.alt_on as usize].set(a.raw(0), a.get(1, 1)),
            ([], 't') => self.window_op(&a),
            ([b' '], 'q') => {
                let n = a.raw(0);
                if n <= 6 {
                    self.cursor_shape = match n {
                        0 => None,
                        1 | 2 => Some(CursorShape::Block),
                        3 | 4 => Some(CursorShape::Underline),
                        _ => Some(CursorShape::Bar),
                    };
                    self.cursor_blink_set = if n == 0 { None } else { Some(n % 2 == 1) };
                    self.blink_last = self.cursor_blink_set;
                    self.decscusr = n;
                }
            }
            ([b'>'], 'q') if a.raw(0) == 0 => {
                let v = sanitize_version(&self.cfg.version);
                self.reply(format!("\x1bP>|liminal-xiu({v})\x1b\\").as_bytes());
            }
            ([b'!'], 'p') => self.soft_reset(),
            ([b'$'], 'p') => {
                let m = a.raw(0);
                let v = self.ansi_mode_report(m);
                self.reply(format!("\x1b[{m};{v}$y").as_bytes());
            }
            ([b'?', b'$'], 'p') => {
                let m = a.raw(0);
                let v = self.dec_mode_report(m);
                self.reply(format!("\x1b[?{m};{v}$y").as_bytes());
            }
            ([b'?'], 'W') if a.raw(0) == 5 => self.tabs = crate::term::default_tabs(cols),
            _ => self.unsupported(shape(b'[', inter, action, params.len())),
        }
    }

    fn esc_dispatch(&mut self, inter: &[u8], ignore: bool, byte: u8) {
        self.end_grapheme();
        if ignore {
            self.unsupported(shape(0x1B, inter, byte as char, 0));
            return;
        }
        match (inter, byte) {
            ([], b'7') => self.save_cursor(),
            // SPA and EPA: the guarded area's start and end, kept as DECSCA's protection
            ([], b'V') => self.cur.pen.flags |= flags::PROTECTED,
            ([], b'W') => self.cur.pen.flags &= !flags::PROTECTED,
            ([], b'8') => self.restore_cursor(),
            ([], b'D') => self.linefeed(),
            ([], b'E') => {
                self.linefeed();
                self.carriage_return();
            }
            ([], b'H') => {
                let c = self.cur.col;
                self.tabs[c] = true;
            }
            ([], b'M') => self.reverse_index(),
            ([], b'c') => self.full_reset(),
            ([], b'=') => self.modes.app_keypad = true,
            ([], b'>') => self.modes.app_keypad = false,
            // ST ending a string the OSC reader or vte already handled
            ([], b'\\') => {}
            ([], b'N') => self.single_shift = Some(2),
            ([], b'O') => self.single_shift = Some(3),
            ([], b'n') => self.cur.gl = 2,
            ([], b'o') => self.cur.gl = 3,
            ([slot @ (b'(' | b')' | b'*' | b'+')], _) => {
                if let Some(charset) = scs_designator(byte) {
                    self.cur
                        .designate_charset(usize::from(*slot - b'('), charset);
                } else {
                    self.unsupported(shape(0x1B, inter, byte as char, 0));
                }
            }
            // UTF-8 stays: ESC % G accepted, ESC % @ refused (counted)
            ([b'%'], b'G') => {}
            ([b'#'], b'3') => self.set_line_size(crate::grid::LineSize::DoubleTop),
            ([b'#'], b'4') => self.set_line_size(crate::grid::LineSize::DoubleBottom),
            ([b'#'], b'5') => self.set_line_size(crate::grid::LineSize::Single),
            ([b'#'], b'6') => self.set_line_size(crate::grid::LineSize::DoubleWidth),
            ([b'#'], b'8') => self.alignment(),
            _ => self.unsupported(shape(0x1B, inter, byte as char, 0)),
        }
    }
}

fn scs_designator(byte: u8) -> Option<Charset> {
    Some(match byte {
        b'0' => Charset::Graphics,
        b'B' => Charset::Ascii,
        b'A' => Charset::British,
        b'4' => Charset::Dutch,
        b'C' | b'5' => Charset::Finnish,
        b'R' | b'f' => Charset::French,
        b'Q' | b'9' => Charset::FrenchCanadian,
        b'K' => Charset::German,
        b'Y' => Charset::Italian,
        b'E' | b'6' | b'`' => Charset::NorwegianDanish,
        b'Z' => Charset::Spanish,
        b'H' | b'7' => Charset::Swedish,
        b'=' => Charset::Swiss,
        _ => return None,
    })
}

/// An unsupported sequence's shape: its private marker apart from its first intermediate.
fn shape(intro: u8, inter: &[u8], fin: char, params: usize) -> Shape {
    let (private, rest) = match inter.first() {
        Some(&p @ 0x3C..=0x3F) => (p, &inter[1..]),
        _ => (0, inter),
    };
    Shape {
        intro,
        private,
        inter: rest.first().copied().unwrap_or(0),
        fin: if fin.is_ascii() { fin as u8 } else { b'?' },
        params: params.min(255) as u8,
        num: 0,
    }
}

/// The version as XTVERSION may carry it: printable ASCII only.
fn sanitize_version(v: &str) -> String {
    v.chars()
        .filter(|c| c.is_ascii_graphic())
        .take(32)
        .collect()
}

impl Core {
    /// The byte after ESC in VT52 mode (xterm's list); true when it was `ESC <`, back to ANSI.
    pub(crate) fn vt52_escape(&mut self, b: u8) -> bool {
        let (row, col) = (self.cur.row, self.cur.col);
        match b {
            // the cursor moves stop at the screen's edges, never scroll
            b'A' => self.goto(row.saturating_sub(1), col),
            b'B' => self.goto(row + 1, col),
            b'C' => self.goto(row, col + 1),
            b'D' => self.goto(row, col.saturating_sub(1)),
            b'F' => self.cur.designate_charset(self.cur.gl, Charset::Graphics),
            b'G' => self.cur.designate_charset(self.cur.gl, Charset::Ascii),
            b'H' => self.goto(0, 0),
            b'I' => self.reverse_index(),
            b'J' => self.erase_display(0),
            b'K' => self.erase_line(0),
            b'Y' => self.vt52_esc = 2,
            b'Z' => self.reply(b"\x1b/Z"),
            b'=' => self.modes.app_keypad = true,
            b'>' => self.modes.app_keypad = false,
            b'<' => {
                self.modes.vt52 = false;
                return true;
            }
            _ => self.unsupported(shape(0x1B, &[], b as char, 0)),
        }
        false
    }

    /// The cursor for CPR, 1-based, relative to the region under origin mode.
    pub(crate) fn report_pos(&self) -> (usize, usize) {
        let row = if self.modes.origin {
            self.cur.row.saturating_sub(self.top)
        } else {
            self.cur.row
        };
        let col = if self.modes.origin {
            self.cur.col.saturating_sub(self.left)
        } else {
            self.cur.col
        };
        (row + 1, col + 1)
    }

    fn set_ansi_mode(&mut self, m: u16, on: bool) {
        match m {
            4 => self.modes.insert = on,
            20 => self.modes.newline = on,
            _ => self.unsupported(Shape {
                intro: b'[',
                private: 0,
                inter: 0,
                fin: b'h',
                params: 1,
                num: m as u32,
            }),
        }
    }

    fn set_dec_mode(&mut self, m: u16, on: bool) {
        let md = &mut self.modes;
        match m {
            1 => md.app_cursor = on,
            // DECCOLM ignored (xterm without allowColumns); DECSCLM ignored silently; DECARM: keys always repeat
            3 | 4 | 8 => {}
            5 => {
                md.reverse = on;
                self.palette_dirty = true;
                // every row drawn again, no cell changed: a selection stays
                self.screen_damage = self.damage;
            }
            6 => {
                md.origin = on;
                self.goto_origin(1, 1);
            }
            // DECLRMM: resetting it puts the margins back to the whole width
            69 => {
                md.lrmm = on;
                if !on {
                    self.reset_hmargins();
                }
            }
            7 => {
                md.autowrap = on;
                if !on {
                    self.cur.pending = false;
                }
            }
            9 => md.set_mouse(MouseMode::X10, on),
            12 => {
                md.blink = on;
                self.blink_last = Some(on);
            }
            // DECANM: reset enters VT52; set is ANSI, already in force while sequences are parsed this way
            2 => {
                if !on {
                    md.vt52 = true;
                    self.vt52_esc = 0;
                    self.single_shift = None;
                }
            }
            25 => md.cursor_visible = on,
            42 => md.nrcs = on,
            47 => self.set_alt(on, false),
            66 => md.app_keypad = on,
            67 => md.backspace_bs = on,
            1000 => md.set_mouse(MouseMode::Press, on),
            1002 => md.set_mouse(MouseMode::Button, on),
            1003 => md.set_mouse(MouseMode::Any, on),
            1004 => md.focus = on,
            1006 => md.sgr_mouse = on,
            1007 => md.alt_scroll = on,
            1016 => md.pixel_mouse = on,
            1047 => {
                if on {
                    self.set_alt(true, false);
                } else {
                    self.set_alt(false, true);
                }
            }
            1048 => {
                if on {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            1049 => {
                if on {
                    self.save_cursor();
                    self.set_alt(true, true);
                } else {
                    self.set_alt(false, true);
                    self.restore_cursor();
                }
            }
            2004 => md.bracketed_paste = on,
            2026 => {
                if on && !md.sync {
                    self.sync_epoch = self.sync_epoch.wrapping_add(1);
                }
                md.sync = on;
            }
            2027 => {
                if !self.cfg.grapheme_always_on && md.grapheme != on {
                    md.grapheme = on;
                    self.last_cluster = None;
                }
            }
            9001 => {
                if self.cfg.kind == TabKind::ConptyInbox && md.win32_input != on {
                    md.win32_input = on;
                    // A release must belong to a press in this same protocol.
                    self.keyboard.keys.clear_held();
                }
            }
            // Alt always uses ESC. The other mouse encodings are unavailable.
            1034 | 1036 | 1039 | 1005 | 1015 => {}
            _ => self.unsupported(Shape {
                intro: b'[',
                private: b'?',
                inter: 0,
                fin: b'h',
                params: 1,
                num: m as u32,
            }),
        }
    }

    /// DECRQM for ANSI modes: 1 set, 2 reset, 0 not recognised.
    fn ansi_mode_report(&self, m: u16) -> u8 {
        let on = match m {
            4 => self.modes.insert,
            20 => self.modes.newline,
            _ => return 0,
        };
        if on { 1 } else { 2 }
    }

    /// DECRQM for DEC modes: 1 set, 2 reset, 3 permanently set, 4 permanently reset, 0 not recognised.
    pub(crate) fn dec_mode_report(&self, m: u16) -> u8 {
        let md = &self.modes;
        let on = match m {
            1 => md.app_cursor,
            2 => !md.vt52,
            5 => md.reverse,
            6 => md.origin,
            69 => md.lrmm,
            7 => md.autowrap,
            9 => md.mouse_mode == MouseMode::X10,
            12 => md.blink,
            25 => md.cursor_visible,
            42 => md.nrcs,
            47 | 1047 => self.alt_on,
            1049 => self.alt_on,
            1048 => false,
            66 => md.app_keypad,
            67 => md.backspace_bs,
            1000 => md.mouse_mode == MouseMode::Press,
            1002 => md.mouse_mode == MouseMode::Button,
            1003 => md.mouse_mode == MouseMode::Any,
            1004 => md.focus,
            1006 => md.sgr_mouse,
            1007 => md.alt_scroll,
            1016 => md.pixel_mouse,
            2004 => md.bracketed_paste,
            2026 => md.sync,
            2027 if self.cfg.grapheme_always_on => return 3,
            2027 => md.grapheme,
            9001 if self.cfg.kind == TabKind::ConptyInbox => md.win32_input,
            3 | 4 | 1005 | 1015 | 1034 | 9001 => return 4,
            8 | 1036 | 1039 => return 3,
            _ => return 0,
        };
        if on { 1 } else { 2 }
    }

    /// XTWINOPS: 14, 16 and 18 answered; 22 and 23 push and pop the title; nothing else (no title report, no moves).
    fn window_op(&mut self, a: &Args) {
        match a.raw(0) {
            14 => {
                let (w, h) = self.cell_px;
                let (pw, ph) = (w as usize * self.cols, h as usize * self.rows);
                self.reply(format!("\x1b[4;{ph};{pw}t").as_bytes());
            }
            16 => {
                let (w, h) = self.cell_px;
                self.reply(format!("\x1b[6;{h};{w}t").as_bytes());
            }
            18 => {
                let (r, c) = (self.rows, self.cols);
                self.reply(format!("\x1b[8;{r};{c}t").as_bytes());
            }
            22 => self.save_title(a.raw(1)),
            23 => self.restore_title(a.raw(1)),
            // 20 and 21 (title reports) never: a program could make the terminal type text it chose; window
            // moves, resizes and ConPTY's own `CSI 8;rows;cols t` ignored
            _ => {}
        }
    }

    // ---- SGR ----

    fn sgr(&mut self, params: &Params) {
        let ps: Vec<&[u16]> = params.iter().collect();
        if ps.is_empty() {
            self.reset_pen();
            return;
        }
        let mut i = 0;
        let mut ul = self.cur.pen.ul;
        while i < ps.len() {
            let p = ps[i];
            let code = p[0];
            let pen = &mut self.cur.pen;
            match code {
                0 => {
                    let (link, guard) = (pen.link, pen.flags & flags::PROTECTED);
                    *pen = Default::default();
                    pen.link = link;
                    pen.flags = guard;
                    ul = Color::DEFAULT;
                }
                1 => pen.flags |= flags::BOLD,
                2 => pen.flags |= flags::FAINT,
                3 => pen.flags |= flags::ITALIC,
                4 => {
                    let style = if p.len() > 1 { p[1].min(5) } else { 1 };
                    pen.flags = (pen.flags & !flags::UL_MASK) | (style << flags::UL_SHIFT);
                }
                5 | 6 => pen.flags |= flags::BLINK,
                7 => pen.flags |= flags::INVERSE,
                8 => pen.flags |= flags::INVISIBLE,
                9 => pen.flags |= flags::STRIKE,
                21 => pen.flags = (pen.flags & !flags::UL_MASK) | (2 << flags::UL_SHIFT),
                22 => pen.flags &= !(flags::BOLD | flags::FAINT),
                23 => pen.flags &= !flags::ITALIC,
                24 => pen.flags &= !flags::UL_MASK,
                25 => pen.flags &= !flags::BLINK,
                27 => pen.flags &= !flags::INVERSE,
                28 => pen.flags &= !flags::INVISIBLE,
                29 => pen.flags &= !flags::STRIKE,
                30..=37 => pen.fg = Color::indexed((code - 30) as u8),
                39 => pen.fg = Color::DEFAULT,
                40..=47 => pen.bg = Color::indexed((code - 40) as u8),
                49 => pen.bg = Color::DEFAULT,
                53 => pen.flags |= flags::OVERLINE,
                55 => pen.flags &= !flags::OVERLINE,
                59 => ul = Color::DEFAULT,
                90..=97 => pen.fg = Color::indexed((code - 90 + 8) as u8),
                100..=107 => pen.bg = Color::indexed((code - 100 + 8) as u8),
                38 | 48 | 58 => {
                    let (color, used) = extended_color(&ps, i);
                    i += used;
                    if let Some(c) = color {
                        match code {
                            38 => pen.fg = c,
                            48 => pen.bg = c,
                            _ => ul = c,
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
        // SGR 0 kept the link: the extras' index is set again for (ul, link) either way
        let link = self.cur.pen.link;
        self.set_pen_extra(ul, link);
    }

    fn reset_pen(&mut self) {
        let (link, guard) = (self.cur.pen.link, self.cur.pen.flags & flags::PROTECTED);
        self.cur.pen = Default::default();
        self.cur.pen.flags = guard;
        self.set_pen_extra(Color::DEFAULT, link);
    }

    /// DECRQSS's answer for SGR: the pen as a program would set it.
    fn pen_sgr(&self) -> String {
        let pen = &self.cur.pen;
        let mut s = String::from("0");
        let f = pen.flags;
        for (bit, code) in [
            (flags::BOLD, "1"),
            (flags::FAINT, "2"),
            (flags::ITALIC, "3"),
            (flags::BLINK, "5"),
            (flags::INVERSE, "7"),
            (flags::INVISIBLE, "8"),
            (flags::STRIKE, "9"),
            (flags::OVERLINE, "53"),
        ] {
            if f & bit != 0 {
                s.push(';');
                s.push_str(code);
            }
        }
        let ul = (f & flags::UL_MASK) >> flags::UL_SHIFT;
        if ul == 1 {
            s.push_str(";4");
        } else if ul > 1 {
            s.push_str(&format!(";4:{ul}"));
        }
        let color = |s: &mut String, base: u16, c: Color| match c.kind() {
            crate::cell::ColorKind::Default => {}
            crate::cell::ColorKind::Indexed(i) => s.push_str(&format!(";{};5;{i}", base)),
            crate::cell::ColorKind::Rgb([r, g, b]) => {
                s.push_str(&format!(";{};2;{r};{g};{b}", base))
            }
        };
        color(&mut s, 38, pen.fg);
        color(&mut s, 48, pen.bg);
        color(&mut s, 58, pen.ul);
        s
    }

    // ---- DCS answers ----

    fn decrqss(&mut self, b: &[u8]) {
        let answer = match b {
            b"m" => Some(format!("{}m", self.pen_sgr())),
            b"r" => Some(format!("{};{}r", self.top + 1, self.bottom + 1)),
            b"s" => Some(format!("{};{}s", self.left + 1, self.right + 1)),
            b"*x" => Some(format!("{}*x", self.attr_extent)),
            b" q" => Some(format!("{} q", self.decscusr)),
            b"\"q" => Some(format!(
                "{}\"q",
                u8::from(self.cur.pen.flags & flags::PROTECTED != 0)
            )),
            _ => None,
        };
        match answer {
            Some(a) => self.reply(format!("\x1bP1$r{a}\x1b\\").as_bytes()),
            None => self.reply(b"\x1bP0$r\x1b\\"),
        }
    }

    /// XTGETTCAP: the terminal's name, the colours, and what a program may miss in its own terminfo: the cursor's
    /// shape (DECSCUSR) and, if the user allows it, the clipboard (OSC 52). `DCS 0 + r ST` for every other name.
    fn xtgettcap(&mut self, b: &[u8]) {
        for name in b.split(|&c| c == b';') {
            let name = unhex(name).unwrap_or_default();
            let value = match name.as_slice() {
                b"TN" | b"name" => "xterm-256color",
                b"Co" | b"colors" => "256",
                b"RGB" => "8",
                b"Ms" if self.cfg.clipboard_writes => "\x1b]52;%p1%s;%p2%s\x07",
                b"Ss" => "\x1b[%p1%d q",
                b"Se" => "\x1b[2 q",
                _ => {
                    self.reply(b"\x1bP0+r\x1b\\");
                    continue;
                }
            };
            // a name that comes back is one of these
            let r = format!("\x1bP1+r{}={}\x1b\\", hex(&name), hex(value.as_bytes()));
            self.reply(r.as_bytes());
        }
    }

    // ---- titles ----

    pub(crate) fn set_title(&mut self, t: String) {
        if t != self.title {
            self.title = t.clone();
            self.event(Event::Title(t));
        }
    }
}

/// Compose the ordered DEC attributes into `(old & !clear) ^ flip`.
/// The underline mask stands for one logical attribute, regardless of its stored style.
fn rectangle_attr_masks(attrs: impl Iterator<Item = u16>, reverse: bool) -> (u16, u16) {
    let mut clear = 0;
    let mut flip = 0;
    for attr in attrs {
        let mask = match attr {
            0 => flags::BOLD | flags::UL_MASK | flags::BLINK | flags::INVERSE,
            1 | 22 => flags::BOLD,
            4 | 24 => flags::UL_MASK,
            5 | 25 => flags::BLINK,
            7 | 27 => flags::INVERSE,
            8 | 28 => flags::INVISIBLE,
            _ => continue,
        };
        if reverse {
            if attr < 22 {
                flip ^= mask;
            }
        } else {
            clear |= mask;
            if attr == 0 || attr >= 22 {
                flip &= !mask;
            } else {
                flip |= mask;
            }
        }
    }
    (clear, flip)
}

/// 38, 48 and 58's colours, in both separators (`38;5;n`, `38;2;r;g;b`, `38:5:n`, `38:2::r:g:b`, `38:2:r:g:b`).
/// Answers the colour and how many further parameters it took.
fn extended_color(ps: &[&[u16]], i: usize) -> (Option<Color>, usize) {
    let p = ps[i];
    if p.len() > 1 {
        // colon form: everything in this parameter
        return match p[1] {
            5 if p.len() >= 3 => (Some(Color::indexed(p[2].min(255) as u8)), 0),
            2 if p.len() >= 6 => (Some(rgb(p[3], p[4], p[5])), 0),
            2 if p.len() == 5 => (Some(rgb(p[2], p[3], p[4])), 0),
            _ => (None, 0),
        };
    }
    let next = |k: usize| ps.get(i + k).map(|q| q[0]);
    match next(1) {
        Some(5) => match next(2) {
            Some(n) => (Some(Color::indexed(n.min(255) as u8)), 2),
            None => (None, 1),
        },
        Some(2) => match (next(2), next(3), next(4)) {
            (Some(r), Some(g), Some(b)) => (Some(rgb(r, g, b)), 4),
            _ => (None, ps.len() - i - 1),
        },
        Some(_) => (None, 1),
        None => (None, 0),
    }
}

fn rgb(r: u16, g: u16, b: u16) -> Color {
    Color::rgb(r.min(255) as u8, g.min(255) as u8, b.min(255) as u8)
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

fn unhex(s: &[u8]) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || s.is_empty() {
        return None;
    }
    let d = |c: u8| (c as char).to_digit(16);
    s.chunks(2)
        .map(|p| Some((d(p[0])? * 16 + d(p[1])?) as u8))
        .collect()
}

impl OscSink for Core {
    fn escape(&mut self) {
        self.end_grapheme();
    }

    #[inline]
    fn print_ascii(&mut self, bytes: &[u8]) -> bool {
        self.print_ascii_span(bytes);
        true
    }

    fn osc(&mut self, data: &[u8], bel: bool) {
        self.handle_osc(data, bel, true);
    }

    fn osc_across_owners(&mut self, data: &[u8], bel: bool) {
        self.handle_osc(data, bel, false);
    }

    fn osc_capped(&mut self, num: Option<u32>, _len: usize) {
        self.counts.osc_capped += 1;
        let _ = num;
    }

    fn osc_cancelled(&mut self) {
        self.counts.osc_cancelled += 1;
    }
}

/// Unicode's `Default_Ignorable_Code_Point` set (DerivedCoreProperties.txt, Unicode 15.1 and 16.0): invisible by
/// definition. It holds the bidi controls, the zero-width characters, the Hangul fillers, the variation selectors and
/// the tags (which spell ASCII nobody sees).
pub fn default_ignorable(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD
            | 0x034F
            | 0x061C
            | 0x115F..=0x1160
            | 0x17B4..=0x17B5
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0x3164
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xFFA0
            | 0xFFF0..=0xFFF8
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0000..=0xE0FFF
    )
}

/// A title without what could reorder or hide the window's own prefix: control characters, every
/// default-ignorable code point and the line and paragraph separators; at most [`TITLE_MAX`] bytes.
pub fn clean_title(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        let drop = c.is_control() || default_ignorable(c) || matches!(c, '\u{2028}' | '\u{2029}');
        if drop {
            continue;
        }
        if out.len() + c.len_utf8() > TITLE_MAX {
            break;
        }
        out.push(c);
    }
    out
}

/// A program's clipboard text without C0 and C1 controls but TAB and LF (a CR before LF goes, a lone CR becomes LF), so
/// a paste elsewhere cannot run what it hid. Answers the text and how many controls went.
pub fn clipboard_clean(raw: &str) -> (String, usize) {
    let mut out = String::with_capacity(raw.len());
    let mut removed = 0;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\t' | '\n' => out.push(c),
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            c if c.is_control() => removed += 1,
            c => out.push(c),
        }
    }
    (out, removed)
}

/// A colour spec as xterm reads it: `rgb:r/g/b` (1 to 4 hex digits each) or `#rgb`, `#rrggbb`, `#rrrgggbbb`,
/// `#rrrrggggbbbb`. Names are not read.
pub fn parse_color(s: &[u8]) -> Option<[u8; 3]> {
    let s = std::str::from_utf8(s).ok()?;
    let scale = |h: &str| -> Option<u8> {
        if h.is_empty() || h.len() > 4 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        let max = (1u32 << (4 * h.len())) - 1;
        Some(((v * 255 + max / 2) / max) as u8)
    };
    if let Some(rest) = s.strip_prefix("rgb:") {
        let mut it = rest.split('/');
        let (r, g, b) = (it.next()?, it.next()?, it.next()?);
        if it.next().is_some() {
            return None;
        }
        return Some([scale(r)?, scale(g)?, scale(b)?]);
    }
    if let Some(h) = s.strip_prefix('#') {
        if !matches!(h.len(), 3 | 6 | 9 | 12) || !h.is_ascii() {
            return None;
        }
        let k = h.len() / 3;
        return Some([scale(&h[..k])?, scale(&h[k..2 * k])?, scale(&h[2 * k..])?]);
    }
    None
}

/// xterm's answer form for a colour: 16 bits a channel.
pub fn format_color(c: [u8; 3]) -> String {
    format!(
        "rgb:{:04x}/{:04x}/{:04x}",
        c[0] as u16 * 257,
        c[1] as u16 * 257,
        c[2] as u16 * 257
    )
}

/// Base64 as OSC 52 carries it; None when it is not.
pub fn base64_decode(s: &[u8]) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let s: Vec<u8> = s.iter().copied().filter(|&c| c != b'=').collect();
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.chunks(4) {
        let mut n = 0u32;
        for (k, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * k);
        }
        match chunk.len() {
            4 => out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8, n as u8]),
            3 => out.extend_from_slice(&[(n >> 16) as u8, (n >> 8) as u8]),
            2 => out.push((n >> 16) as u8),
            _ => return None,
        }
    }
    Some(out)
}

impl Core {
    /// OSC 52: a write becomes an event for the window's rules; a read (`?`) is never answered.
    pub(crate) fn osc_clipboard(&mut self, rest: &[u8]) {
        let Some(i) = rest.iter().position(|&b| b == b';') else {
            return;
        };
        let data = &rest[i + 1..];
        if data == b"?" {
            self.counts.clipboard_reads_refused += 1;
            return;
        }
        if let Some(bytes) = base64_decode(data) {
            let text = String::from_utf8_lossy(&bytes);
            let (text, removed) = clipboard_clean(&text);
            self.counts.clipboard_controls_removed += removed as u64;
            self.event(Event::Viewer(ViewerAction::Clipboard(text)));
        }
    }
}
