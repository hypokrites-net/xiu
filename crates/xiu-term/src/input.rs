//! The encoders: keys, the numeric keypad under NumLock, the mouse, the wheel in the alternate screen, paste and focus,
//! by the modes the program set. The terminal's own keys are the window's, taken before anything reaches these.

use crate::term::MouseMode;

/// The modes the encoders read, from [`crate::Term::input_modes`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputModes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub backspace_bs: bool,
    pub newline: bool,
    pub bracketed_paste: bool,
    pub mouse: MouseMode,
    pub sgr_mouse: bool,
    pub pixel_mouse: bool,
    pub focus: bool,
    pub alt_scroll: bool,
    pub alt_screen: bool,
    /// VT52 mode: the cursor keys send `ESC A`..`ESC D`.
    pub vt52: bool,
    /// kitty's keyboard flags: [`KITTY_DISAMBIGUATE`], [`KITTY_EVENT_TYPES`] and [`KITTY_ALL_AS_ESCAPES`]; 0 is legacy.
    pub kitty: u8,
}

/// kitty flag 1: Esc and Alt/Ctrl combinations as `CSI code ; mods u`.
pub const KITTY_DISAMBIGUATE: u8 = 1;
/// kitty flag 8: every key as an escape code, text included.
pub const KITTY_ALL_AS_ESCAPES: u8 = 8;
/// kitty flag 2: repeat and release reported as `CSI code ; mods : event u` (2 repeat, 3 release).
pub const KITTY_EVENT_TYPES: u8 = 2;
/// kitty flag 4: text keys as `CSI code:shifted:base ; mods u` (the shifted key and the PC-101 layout's key).
pub const KITTY_ALTERNATE_KEYS: u8 = 4;
/// kitty flag 16: with flag 8, a text key's text as a third field, `CSI code ; mods ; text u`.
pub const KITTY_ASSOCIATED_TEXT: u8 = 16;
/// The flags implemented: all five of kitty's.
const KITTY_SUPPORTED: u8 = KITTY_DISAMBIGUATE
    | KITTY_EVENT_TYPES
    | KITTY_ALTERNATE_KEYS
    | KITTY_ALL_AS_ESCAPES
    | KITTY_ASSOCIATED_TEXT;
/// kitty's stack bound: the oldest entry goes when a push would pass it.
const KITTY_DEPTH: usize = 16;

/// One screen's kitty keyboard state: the current flags and the pushed ones beneath them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct KittyKeys {
    pub(crate) flags: u8,
    stack: Vec<u8>,
}

impl KittyKeys {
    /// `CSI > flags u`
    pub(crate) fn push(&mut self, flags: u16) {
        if self.stack.len() == KITTY_DEPTH {
            self.stack.remove(0);
        }
        self.stack.push(self.flags);
        self.flags = flags as u8 & KITTY_SUPPORTED;
    }

    /// `CSI < n u`: popping past the bottom empties the stack and leaves flags 0.
    pub(crate) fn pop(&mut self, n: u16) {
        for _ in 0..n.max(1) {
            match self.stack.pop() {
                Some(f) => self.flags = f,
                None => {
                    self.flags = 0;
                    return;
                }
            }
        }
    }

    /// `CSI = flags ; mode u`: 1 sets, 2 adds, 3 removes; other modes are ignored.
    pub(crate) fn set(&mut self, flags: u16, mode: u16) {
        let f = flags as u8 & KITTY_SUPPORTED;
        match mode {
            1 => self.flags = f,
            2 => self.flags |= f,
            3 => self.flags &= !f,
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Mods {
    pub const NONE: Mods = Mods {
        shift: false,
        alt: false,
        ctrl: false,
    };

    /// xterm's modifier parameter: 1 + Shift (1) + Alt (2) + Ctrl (4).
    pub fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }

    fn any(self) -> bool {
        self.shift || self.alt || self.ctrl
    }
}

/// The keys that are not text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    /// F1 to F12
    F(u8),
}

/// The numeric keypad's keys, whatever NumLock says (winit's `KeyLocation::Numpad`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keypad {
    Digit(u8),
    Decimal,
    Plus,
    Minus,
    Multiply,
    Divide,
    Enter,
    Equal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A character the layout typed (winit's text), Shift already applied.
    Char(char),
    Named(Named),
    Keypad(Keypad),
}

/// Which edge of a key: kitty's event types (flag 2) report repeat and release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyEventKind {
    #[default]
    Press,
    Repeat,
    Release,
}

/// One key press as the window saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyInput {
    pub key: Key,
    pub mods: Mods,
    /// AltGr held (Ctrl and Alt on Windows, with text): the text is sent as it is.
    pub altgr: bool,
    /// The physical letter key, A to Z, for Ctrl with a letter on non-Latin layouts.
    pub physical: Option<char>,
    /// The layout's key without Shift, where the host knows it (kitty flag 4's key code).
    pub unshifted: Option<char>,
    /// The PC-101 (US) layout's key at this physical position (kitty flag 4's base-layout key).
    pub base: Option<char>,
    /// NumLock on: the keypad sends its text.
    pub numlock: bool,
    /// Press, repeat or release; without kitty flag 2 a release sends nothing and a repeat is a press.
    pub event: KeyEventKind,
}

impl KeyInput {
    pub fn plain(key: Key) -> KeyInput {
        KeyInput {
            key,
            mods: Mods::NONE,
            altgr: false,
            physical: None,
            unshifted: None,
            base: None,
            numlock: true,
            event: KeyEventKind::Press,
        }
    }

    pub fn with(key: Key, mods: Mods) -> KeyInput {
        KeyInput {
            key,
            mods,
            altgr: false,
            physical: None,
            unshifted: None,
            base: None,
            numlock: true,
            event: KeyEventKind::Press,
        }
    }
}

fn ss3(out: &mut Vec<u8>, c: u8) {
    out.extend_from_slice(&[0x1b, b'O', c]);
}

/// A cursor-like key: `CSI c`, `SS3 c` under DECCKM, `CSI 1 ; m c` with modifiers.
fn cursor_key(out: &mut Vec<u8>, c: u8, mods: Mods, app: bool) {
    if mods.any() {
        out.extend_from_slice(format!("\x1b[1;{}", mods.param()).as_bytes());
        out.push(c);
    } else if app {
        ss3(out, c);
    } else {
        out.extend_from_slice(&[0x1b, b'[', c]);
    }
}

/// A tilde key: `CSI n ~`, `CSI n ; m ~` with modifiers.
fn tilde(out: &mut Vec<u8>, n: u8, mods: Mods) {
    if mods.any() {
        out.extend_from_slice(format!("\x1b[{n};{}~", mods.param()).as_bytes());
    } else {
        out.extend_from_slice(format!("\x1b[{n}~").as_bytes());
    }
}

fn named(out: &mut Vec<u8>, k: Named, mods: Mods, m: &InputModes) {
    match k {
        Named::Enter => {
            if mods.alt {
                out.push(0x1b);
            }
            out.extend_from_slice(if m.newline { b"\r\n" } else { b"\r" });
        }
        Named::Tab => {
            if mods.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                if mods.alt {
                    out.push(0x1b);
                }
                out.push(b'\t');
            }
        }
        Named::Backspace => {
            if mods.ctrl {
                // Ctrl+Alt+Backspace keeps its Alt: ESC first, as xterm sends it
                if mods.alt {
                    out.push(0x1b);
                }
                out.push(0x08);
            } else {
                if mods.alt {
                    out.push(0x1b);
                }
                out.push(if m.backspace_bs { 0x08 } else { 0x7f });
            }
        }
        Named::Escape => {
            if mods.alt {
                out.push(0x1b);
            }
            out.push(0x1b);
        }
        Named::Up if m.vt52 => out.extend_from_slice(b"\x1bA"),
        Named::Up => cursor_key(out, b'A', mods, m.app_cursor),
        Named::Down if m.vt52 => out.extend_from_slice(b"\x1bB"),
        Named::Down => cursor_key(out, b'B', mods, m.app_cursor),
        Named::Right if m.vt52 => out.extend_from_slice(b"\x1bC"),
        Named::Right => cursor_key(out, b'C', mods, m.app_cursor),
        Named::Left if m.vt52 => out.extend_from_slice(b"\x1bD"),
        Named::Left => cursor_key(out, b'D', mods, m.app_cursor),
        Named::Home => cursor_key(out, b'H', mods, m.app_cursor),
        Named::End => cursor_key(out, b'F', mods, m.app_cursor),
        Named::Insert => tilde(out, 2, mods),
        Named::Delete => tilde(out, 3, mods),
        Named::PageUp => tilde(out, 5, mods),
        Named::PageDown => tilde(out, 6, mods),
        // VT52: PF1-PF4 are `ESC P`..`ESC S` (xterm)
        Named::F(n @ 1..=4) if m.vt52 => out.extend_from_slice(&[0x1b, b'P' + (n - 1)]),
        Named::F(n @ 1..=4) => {
            let c = b'P' + (n - 1);
            if mods.any() {
                out.extend_from_slice(format!("\x1b[1;{}", mods.param()).as_bytes());
                out.push(c);
            } else {
                ss3(out, c);
            }
        }
        Named::F(n @ 5..=12) => {
            let code = [15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize];
            tilde(out, code, mods);
        }
        Named::F(_) => {}
    }
}

/// Ctrl with a character: the C0 code xterm sends, None when it has none.
fn ctrl_code(c: char) -> Option<u8> {
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        'A'..='Z' => c as u8 - b'A' + 1,
        ' ' | '@' | '2' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '7' | '/' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

/// A key's bytes for the program, or None when the key sends nothing.
pub fn encode_key(k: &KeyInput, m: &InputModes) -> Option<Vec<u8>> {
    let events = m.kitty & KITTY_EVENT_TYPES != 0 && !m.vt52;
    if k.event != KeyEventKind::Press && events {
        if let Some(out) = kitty_event(k, m.kitty) {
            return Some(out);
        }
        if k.event == KeyEventKind::Release {
            return None;
        }
    } else if k.event == KeyEventKind::Release {
        return None;
    }
    if m.kitty != 0
        && !m.vt52
        && let Some(out) = kitty_key(k, m.kitty)
    {
        return Some(out);
    }
    let mut out = Vec::new();
    match k.key {
        Key::Char(c) => {
            if k.altgr {
                let mut b = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
                return Some(out);
            }
            if k.mods.alt {
                out.push(0x1b);
            }
            if k.mods.ctrl {
                // the physical key decides on non-Latin layouts
                let letter = k.physical.filter(|p| p.is_ascii_alphabetic()).unwrap_or(c);
                out.push(ctrl_code(letter)?);
            } else {
                let mut b = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            }
        }
        Key::Named(n) => named(&mut out, n, k.mods, m),
        Key::Keypad(p) => keypad(&mut out, p, k, m),
    }
    Some(out)
}

/// The numeric keypad follows NumLock: on, its keys send their text whatever DECKPAM says; off, they are the navigation
/// keys, keypad 5 is `CSI E`, and under DECKPAM the operators and Enter send their `SS3` forms.
fn csi_u(code: u32, mods: Mods) -> Vec<u8> {
    if mods.any() {
        format!("\x1b[{code};{}u", mods.param()).into_bytes()
    } else {
        format!("\x1b[{code}u").into_bytes()
    }
}

/// A key under kitty's flags, or None where the legacy bytes stand (the kitty spec's legacy cases).
fn kitty_key(k: &KeyInput, flags: u8) -> Option<Vec<u8>> {
    let all = flags & KITTY_ALL_AS_ESCAPES != 0;
    let mods = k.mods;
    let alt_ctrl = mods.alt || mods.ctrl;
    match k.key {
        Key::Char(c) => {
            if k.altgr && !all {
                return None;
            }
            if !all && !alt_ctrl {
                return None;
            }
            Some(kitty_char(k, flags, c, None))
        }
        Key::Named(n) => {
            let code = match n {
                Named::Escape => 27,
                // Enter, Tab and Backspace stay legacy under flag 1 unless modified, so `reset` can be typed
                Named::Enter if all || mods.any() => 13,
                Named::Tab if all || mods.any() => 9,
                Named::Backspace if all || mods.any() => 127,
                Named::Enter | Named::Tab | Named::Backspace => return None,
                _ if !all => return None,
                Named::Up => return Some(kitty_letter(b'A', mods)),
                Named::Down => return Some(kitty_letter(b'B', mods)),
                Named::Right => return Some(kitty_letter(b'C', mods)),
                Named::Left => return Some(kitty_letter(b'D', mods)),
                Named::Home => return Some(kitty_letter(b'H', mods)),
                Named::End => return Some(kitty_letter(b'F', mods)),
                Named::F(1) => return Some(kitty_letter(b'P', mods)),
                Named::F(2) => return Some(kitty_letter(b'Q', mods)),
                Named::F(4) => return Some(kitty_letter(b'S', mods)),
                // F3, the tilde keys and F5..F12: as legacy, which already never uses SS3 for them
                _ => return None,
            };
            Some(csi_u(code, mods))
        }
        Key::Keypad(p) if all => {
            let code = match p {
                Keypad::Digit(d) => 57399 + d.min(9) as u32,
                Keypad::Decimal => 57409,
                Keypad::Divide => 57410,
                Keypad::Multiply => 57411,
                Keypad::Minus => 57412,
                Keypad::Plus => 57413,
                Keypad::Enter => 57414,
                Keypad::Equal => 57415,
            };
            Some(csi_u(code, mods))
        }
        Key::Keypad(_) => None,
    }
}

/// A repeat or release under kitty flag 2, or None: a release then sends nothing, a repeat its press bytes.
/// Enter, Tab and Backspace report neither unless flag 8 is set too (the spec's exception), unless modified.
fn kitty_event(k: &KeyInput, flags: u8) -> Option<Vec<u8>> {
    let all = flags & KITTY_ALL_AS_ESCAPES != 0;
    let event = match k.event {
        KeyEventKind::Press => return None,
        KeyEventKind::Repeat => 2,
        KeyEventKind::Release => 3,
    };
    let mods = if k.altgr { Mods::NONE } else { k.mods };
    let m = format!("{}:{event}", mods.param());
    let csi = |code: u32, fin: char| Some(format!("\x1b[{code};{m}{fin}").into_bytes());
    match k.key {
        Key::Char(c) => Some(kitty_char(k, flags, c, Some(event))),
        Key::Named(n) => match n {
            Named::Escape => csi(27, 'u'),
            Named::Enter | Named::Tab | Named::Backspace if !all && !mods.any() => None,
            Named::Enter => csi(13, 'u'),
            Named::Tab => csi(9, 'u'),
            Named::Backspace => csi(127, 'u'),
            Named::Up => csi(1, 'A'),
            Named::Down => csi(1, 'B'),
            Named::Right => csi(1, 'C'),
            Named::Left => csi(1, 'D'),
            Named::Home => csi(1, 'H'),
            Named::End => csi(1, 'F'),
            Named::F(1) => csi(1, 'P'),
            Named::F(2) => csi(1, 'Q'),
            Named::F(4) => csi(1, 'S'),
            Named::Insert => csi(2, '~'),
            Named::Delete => csi(3, '~'),
            Named::PageUp => csi(5, '~'),
            Named::PageDown => csi(6, '~'),
            Named::F(n) => {
                let code = match n {
                    3 => 13,
                    5 => 15,
                    6..=10 => 11 + n as u32,
                    11 | 12 => 12 + n as u32,
                    _ => return None,
                };
                csi(code, '~')
            }
        },
        Key::Keypad(p) => {
            let code = match p {
                Keypad::Digit(d) => 57399 + d.min(9) as u32,
                Keypad::Decimal => 57409,
                Keypad::Divide => 57410,
                Keypad::Multiply => 57411,
                Keypad::Minus => 57412,
                Keypad::Plus => 57413,
                Keypad::Enter => 57414,
                Keypad::Equal => 57415,
            };
            csi(code, 'u')
        }
    }
}

/// A text key under kitty's flags: `CSI key ; mods[:event] [; text] u`. The key is the unshifted key; flag 4 adds
/// `:shifted` while Shift is held and `:base` where the PC-101 key differs; flag 16 (only with 8) adds the text.
fn kitty_char(k: &KeyInput, flags: u8, c: char, event: Option<u8>) -> Vec<u8> {
    let mods = if k.altgr { Mods::NONE } else { k.mods };
    let mut key = String::new();
    if flags & KITTY_ALTERNATE_KEYS != 0 {
        // the layout's own key; the physical letter becomes the base-layout key
        let mut lower = c.to_lowercase();
        let code = k
            .unshifted
            .or_else(|| lower.next().filter(|_| lower.next().is_none()))
            .unwrap_or(c);
        let shifted = (mods.shift && c != code).then_some(c);
        let base = k
            .base
            .or(k.physical.map(|p| p.to_ascii_lowercase()))
            .filter(|&b| b != code);
        key.push_str(&(code as u32).to_string());
        if shifted.is_some() || base.is_some() {
            key.push(':');
            if let Some(s) = shifted {
                key.push_str(&(s as u32).to_string());
            }
            if let Some(b) = base {
                key.push(':');
                key.push_str(&(b as u32).to_string());
            }
        }
    } else {
        // the unshifted key: the physical letter where there is one, else the character
        let code = k
            .physical
            .filter(|p| p.is_ascii_alphabetic())
            .unwrap_or(c)
            .to_ascii_lowercase();
        key.push_str(&(code as u32).to_string());
    }
    let mut field = String::new();
    if mods.any() || event.is_some() {
        field.push_str(&mods.param().to_string());
    }
    if let Some(e) = event {
        field.push_str(&format!(":{e}"));
    }
    let text = flags & KITTY_ALL_AS_ESCAPES != 0
        && flags & KITTY_ASSOCIATED_TEXT != 0
        && event != Some(3)
        && (k.altgr || !(mods.ctrl || mods.alt))
        && !c.is_control();
    let mut out = format!("\x1b[{key}");
    if !field.is_empty() || text {
        out.push(';');
        out.push_str(&field);
    }
    if text {
        out.push_str(&format!(";{}", c as u32));
    }
    out.push('u');
    out.into_bytes()
}

/// kitty's letter-final keys: `CSI 1 ; mods X`, or `CSI X` (never SS3) without modifiers.
fn kitty_letter(c: u8, mods: Mods) -> Vec<u8> {
    let mut out = Vec::new();
    if mods.any() {
        out.extend_from_slice(format!("\x1b[1;{}", mods.param()).as_bytes());
    } else {
        out.extend_from_slice(b"\x1b[");
    }
    out.push(c);
    out
}

fn keypad(out: &mut Vec<u8>, p: Keypad, k: &KeyInput, m: &InputModes) {
    // VT52 alternate keypad (ESC =): xterm sends `ESC ?` and the key's SS3 final; digits only under NumLock,
    // where they are digits rather than navigation keys
    if m.vt52 && m.app_keypad && (k.numlock || !matches!(p, Keypad::Digit(_) | Keypad::Decimal)) {
        out.extend_from_slice(&[0x1b, b'?', keypad_final(p)]);
        return;
    }
    if k.numlock {
        let text: &[u8] = match p {
            Keypad::Digit(d) => {
                out.push(b'0' + d.min(9));
                return;
            }
            Keypad::Decimal => b".",
            Keypad::Plus => b"+",
            Keypad::Minus => b"-",
            Keypad::Multiply => b"*",
            Keypad::Divide => b"/",
            Keypad::Equal => b"=",
            Keypad::Enter => {
                if m.newline {
                    b"\r\n"
                } else {
                    b"\r"
                }
            }
        };
        out.extend_from_slice(text);
        return;
    }
    let nav = |out: &mut Vec<u8>, n: Named| named(out, n, k.mods, m);
    match p {
        Keypad::Digit(0) => nav(out, Named::Insert),
        Keypad::Digit(1) => nav(out, Named::End),
        Keypad::Digit(2) => nav(out, Named::Down),
        Keypad::Digit(3) => nav(out, Named::PageDown),
        Keypad::Digit(4) => nav(out, Named::Left),
        Keypad::Digit(5) => cursor_key(out, b'E', k.mods, m.app_cursor),
        Keypad::Digit(6) => nav(out, Named::Right),
        Keypad::Digit(7) => nav(out, Named::Home),
        Keypad::Digit(8) => nav(out, Named::Up),
        Keypad::Digit(_) => nav(out, Named::PageUp),
        Keypad::Decimal => nav(out, Named::Delete),
        op if m.app_keypad => ss3(out, keypad_final(op)),
        Keypad::Plus => out.push(b'+'),
        Keypad::Minus => out.push(b'-'),
        Keypad::Multiply => out.push(b'*'),
        Keypad::Divide => out.push(b'/'),
        Keypad::Equal => out.push(b'='),
        _ => out.extend_from_slice(if m.newline { b"\r\n" } else { b"\r" }),
    }
}

/// The final byte xterm gives a keypad key in application mode (`SS3 x`, or `ESC ? x` in VT52).
fn keypad_final(p: Keypad) -> u8 {
    match p {
        Keypad::Digit(d) => b'p' + d.min(9),
        Keypad::Decimal => b'n',
        Keypad::Plus => b'k',
        Keypad::Minus => b'm',
        Keypad::Multiply => b'j',
        Keypad::Divide => b'o',
        Keypad::Equal => b'X',
        Keypad::Enter => b'M',
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
    /// Motion with no button held.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

/// Zero-based coordinates, in text-area pixels for mode 1016 and cells otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MouseInput {
    pub button: MouseButton,
    pub action: MouseAction,
    pub col: usize,
    pub row: usize,
    pub mods: Mods,
}

/// A mouse report for the program, or None when its modes ask for none (or X10's positions cannot
/// carry the place: 223 at most).
pub fn encode_mouse(e: &MouseInput, m: &InputModes) -> Option<Vec<u8>> {
    let mode = m.mouse;
    if mode == MouseMode::Off {
        return None;
    }
    let wheel = matches!(
        e.button,
        MouseButton::WheelUp
            | MouseButton::WheelDown
            | MouseButton::WheelLeft
            | MouseButton::WheelRight
    );
    let mut code: u32 = match e.button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::None => 3,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
        MouseButton::WheelLeft => 66,
        MouseButton::WheelRight => 67,
    };
    match (mode, e.action) {
        (MouseMode::X10, MouseAction::Press) if !wheel && e.button != MouseButton::None => {}
        (MouseMode::X10, _) => return None,
        (_, MouseAction::Release) if wheel => return None,
        (_, MouseAction::Motion) => match mode {
            MouseMode::Any => {}
            MouseMode::Button if e.button != MouseButton::None => {}
            _ => return None,
        },
        _ => {}
    }
    if e.action == MouseAction::Motion {
        code += 32;
    }
    if mode != MouseMode::X10 {
        code += 4 * e.mods.shift as u32 + 8 * e.mods.alt as u32 + 16 * e.mods.ctrl as u32;
    }
    let (x, y) = (e.col + 1, e.row + 1);
    if m.sgr_mouse || m.pixel_mouse {
        let fin = if e.action == MouseAction::Release {
            'm'
        } else {
            'M'
        };
        return Some(format!("\x1b[<{code};{x};{y}{fin}").into_bytes());
    }
    if e.action == MouseAction::Release {
        // the X10 form cannot say which button went up
        code = (code & !3) | 3;
    }
    if x > 223 || y > 223 {
        return None;
    }
    Some(vec![
        0x1b,
        b'[',
        b'M',
        32 + code as u8,
        32 + x as u8,
        32 + y as u8,
    ])
}

/// The wheel in the alternate screen with mouse reporting off and alternate scroll on: arrow keys,
/// following DECCKM. None when the wheel is not the program's this way.
pub fn encode_wheel_as_keys(up: bool, rows: usize, m: &InputModes) -> Option<Vec<u8>> {
    if !m.alt_screen || !m.alt_scroll || m.mouse != MouseMode::Off {
        return None;
    }
    let mut out = Vec::new();
    for _ in 0..rows {
        cursor_key(
            &mut out,
            if up { b'A' } else { b'B' },
            Mods::NONE,
            m.app_cursor,
        );
    }
    Some(out)
}

/// A paste's cap: larger is refused in words, never cut.
pub const PASTE_MAX: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteError {
    /// Its size in bytes.
    TooLarge(usize),
}

/// A paste cleaned: C0 controls other than HT, LF and CR, then DEL, then the C1 controls removed, so a paste can never
/// close its own brackets or carry keystrokes.
pub fn clean_paste(text: &str) -> String {
    text.chars()
        .filter(|&c| {
            let cp = c as u32;
            !(cp < 0x20 && !matches!(c, '\t' | '\n' | '\r')
                || cp == 0x7f
                || (0x80..=0x9f).contains(&cp))
        })
        .collect()
}

/// A paste's bytes: bracketed under mode 2004; without it, LF and CR LF become CR, as typing would send them.
pub fn encode_paste(text: &str, m: &InputModes) -> Result<Vec<u8>, PasteError> {
    if text.len() > PASTE_MAX {
        return Err(PasteError::TooLarge(text.len()));
    }
    let clean = clean_paste(text);
    let mut out = Vec::with_capacity(clean.len() + 12);
    if m.bracketed_paste {
        out.extend_from_slice(b"\x1b[200~");
        out.extend_from_slice(clean.as_bytes());
        out.extend_from_slice(b"\x1b[201~");
    } else {
        out.extend_from_slice(clean.replace("\r\n", "\r").replace('\n', "\r").as_bytes());
    }
    Ok(out)
}

/// Whether Xiu asks before this paste: a line break into a program without mode 2004, or a line break in text a program
/// wrote to the clipboard in the last 10 minutes, even under 2004.
pub fn paste_asks(text: &str, m: &InputModes, written_by_a_program_lately: bool) -> bool {
    let breaks = text.contains(['\n', '\r']);
    breaks && (!m.bracketed_paste || written_by_a_program_lately)
}

/// Focus in and out under mode 1004.
pub fn encode_focus(focused: bool, m: &InputModes) -> Option<&'static [u8]> {
    m.focus
        .then_some(if focused { b"\x1b[I" } else { b"\x1b[O" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes() -> InputModes {
        InputModes::default()
    }

    fn key(k: Key, mods: Mods) -> Vec<u8> {
        encode_key(&KeyInput::with(k, mods), &modes()).unwrap()
    }

    const SHIFT: Mods = Mods {
        shift: true,
        alt: false,
        ctrl: false,
    };
    const ALT: Mods = Mods {
        shift: false,
        alt: true,
        ctrl: false,
    };
    const CTRL: Mods = Mods {
        shift: false,
        alt: false,
        ctrl: true,
    };

    /// The table of keys, written from xterm's documentation (ctlseqs: PC-Style Function Keys).
    #[test]
    fn keys_as_xterm_sends_them() {
        let m = modes();
        let n = |k| key(Key::Named(k), Mods::NONE);
        assert_eq!(key(Key::Char('a'), Mods::NONE), b"a");
        assert_eq!(key(Key::Char('修'), Mods::NONE), "修".as_bytes());
        assert_eq!(key(Key::Char('c'), CTRL), b"\x03");
        assert_eq!(key(Key::Char('z'), CTRL), b"\x1a");
        for (c, b) in [
            (' ', 0),
            ('@', 0),
            ('2', 0),
            ('[', 0x1b),
            ('3', 0x1b),
            ('\\', 0x1c),
            ('4', 0x1c),
        ] {
            assert_eq!(key(Key::Char(c), CTRL), [b], "Ctrl+{c}");
        }
        for (c, b) in [
            (']', 0x1d),
            ('5', 0x1d),
            ('^', 0x1e),
            ('6', 0x1e),
            ('_', 0x1f),
            ('7', 0x1f),
            ('/', 0x1f),
        ] {
            assert_eq!(key(Key::Char(c), CTRL), [b], "Ctrl+{c}");
        }
        assert_eq!(key(Key::Char('8'), CTRL), [0x7f]);
        assert_eq!(key(Key::Char('?'), CTRL), [0x7f]);
        assert_eq!(key(Key::Char('x'), ALT), b"\x1bx");
        assert_eq!(n(Named::Enter), b"\r");
        assert_eq!(n(Named::Tab), b"\t");
        assert_eq!(key(Key::Named(Named::Tab), SHIFT), b"\x1b[Z");
        assert_eq!(n(Named::Backspace), [0x7f]);
        assert_eq!(key(Key::Named(Named::Backspace), CTRL), [0x08]);
        assert_eq!(key(Key::Named(Named::Backspace), ALT), b"\x1b\x7f");
        assert_eq!(n(Named::Escape), b"\x1b");
        assert_eq!(n(Named::Up), b"\x1b[A");
        assert_eq!(n(Named::Left), b"\x1b[D");
        assert_eq!(n(Named::Home), b"\x1b[H");
        assert_eq!(n(Named::End), b"\x1b[F");
        assert_eq!(n(Named::Insert), b"\x1b[2~");
        assert_eq!(n(Named::Delete), b"\x1b[3~");
        assert_eq!(n(Named::PageUp), b"\x1b[5~");
        assert_eq!(n(Named::PageDown), b"\x1b[6~");
        assert_eq!(n(Named::F(1)), b"\x1bOP");
        assert_eq!(n(Named::F(4)), b"\x1bOS");
        let f: Vec<Vec<u8>> = (5..=12).map(|i| n(Named::F(i))).collect();
        let want: Vec<Vec<u8>> = [15, 17, 18, 19, 20, 21, 23, 24]
            .iter()
            .map(|c| format!("\x1b[{c}~").into_bytes())
            .collect();
        assert_eq!(f, want);
        // modifiers: 1 + Shift 1 + Alt 2 + Ctrl 4
        let all = Mods {
            shift: true,
            alt: true,
            ctrl: true,
        };
        assert_eq!(key(Key::Named(Named::Up), SHIFT), b"\x1b[1;2A");
        assert_eq!(key(Key::Named(Named::Right), CTRL), b"\x1b[1;5C");
        assert_eq!(key(Key::Named(Named::PageUp), all), b"\x1b[5;8~");
        assert_eq!(key(Key::Named(Named::F(5)), ALT), b"\x1b[15;3~");
        assert_eq!(key(Key::Named(Named::F(2)), CTRL), b"\x1b[1;5Q");
        // DECCKM, DECBKM, LNM
        let app = InputModes {
            app_cursor: true,
            backspace_bs: true,
            newline: true,
            ..m
        };
        let e = |k| encode_key(&KeyInput::plain(Key::Named(k)), &app).unwrap();
        assert_eq!(e(Named::Up), b"\x1bOA");
        assert_eq!(e(Named::Home), b"\x1bOH");
        assert_eq!(e(Named::Backspace), [0x08]);
        assert_eq!(e(Named::Enter), b"\r\n");
    }

    #[test]
    fn ctrl_uses_the_physical_key_and_altgr_is_text() {
        let m = modes();
        let k = KeyInput {
            key: Key::Char('с'),
            mods: CTRL,
            altgr: false,
            physical: Some('c'),
            unshifted: None,
            base: None,
            numlock: true,
            event: KeyEventKind::Press,
        };
        assert_eq!(encode_key(&k, &m).unwrap(), b"\x03");
        let k = KeyInput {
            key: Key::Char('@'),
            mods: Mods {
                shift: false,
                alt: true,
                ctrl: true,
            },
            altgr: true,
            physical: Some('q'),
            unshifted: None,
            base: None,
            numlock: true,
            event: KeyEventKind::Press,
        };
        assert_eq!(encode_key(&k, &m).unwrap(), b"@");
    }

    /// The NumLock rule, both ways: less and nano get digits after `smkx`.
    #[test]
    fn keypad_follows_numlock() {
        let kpam = InputModes {
            app_keypad: true,
            app_cursor: true,
            ..modes()
        };
        let on = |p| encode_key(&KeyInput::plain(Key::Keypad(p)), &kpam).unwrap();
        assert_eq!(on(Keypad::Digit(7)), b"7");
        assert_eq!(on(Keypad::Plus), b"+");
        assert_eq!(on(Keypad::Enter), b"\r");
        let off = |p, m: &InputModes| {
            encode_key(
                &KeyInput {
                    numlock: false,
                    ..KeyInput::plain(Key::Keypad(p))
                },
                m,
            )
            .unwrap()
        };
        assert_eq!(off(Keypad::Digit(8), &kpam), b"\x1bOA");
        assert_eq!(off(Keypad::Digit(5), &kpam), b"\x1bOE");
        assert_eq!(off(Keypad::Digit(5), &modes()), b"\x1b[E");
        assert_eq!(off(Keypad::Digit(9), &kpam), b"\x1b[5~");
        assert_eq!(off(Keypad::Decimal, &kpam), b"\x1b[3~");
        assert_eq!(off(Keypad::Plus, &kpam), b"\x1bOk");
        assert_eq!(off(Keypad::Minus, &kpam), b"\x1bOm");
        assert_eq!(off(Keypad::Multiply, &kpam), b"\x1bOj");
        assert_eq!(off(Keypad::Divide, &kpam), b"\x1bOo");
        assert_eq!(off(Keypad::Enter, &kpam), b"\x1bOM");
        assert_eq!(off(Keypad::Plus, &modes()), b"+");
        assert_eq!(off(Keypad::Enter, &modes()), b"\r");
    }

    #[test]
    fn pixel_mouse_uses_sgr_without_requiring_1006_or_enabling_tracking() {
        let mut t = crate::Term::new(crate::Config::default());
        t.core.modes.pixel_mouse = true;
        let event = MouseInput {
            col: 640,
            row: 432,
            button: MouseButton::Right,
            action: MouseAction::Release,
            mods: ALT,
        };
        assert!(encode_mouse(&event, &t.input_modes()).is_none());
        t.advance(b"\x1b[?1000h");
        assert_eq!(
            encode_mouse(&event, &t.input_modes()).unwrap(),
            b"\x1b[<10;641;433m"
        );
        t.advance(b"\x1bc");
        assert!(!t.input_modes().pixel_mouse);
    }

    #[test]
    fn mouse_reports_as_xterm_encodes_them() {
        let ev = |button, action, col, row, mods| MouseInput {
            button,
            action,
            col,
            row,
            mods,
        };
        let press = ev(MouseButton::Left, MouseAction::Press, 0, 0, Mods::NONE);
        assert_eq!(encode_mouse(&press, &modes()), None);
        let x10 = InputModes {
            mouse: MouseMode::X10,
            ..modes()
        };
        assert_eq!(encode_mouse(&press, &x10).unwrap(), b"\x1b[M !!");
        assert_eq!(
            encode_mouse(
                &ev(MouseButton::Left, MouseAction::Release, 0, 0, Mods::NONE),
                &x10
            ),
            None
        );
        let normal = InputModes {
            mouse: MouseMode::Press,
            ..modes()
        };
        let shift_right = ev(MouseButton::Right, MouseAction::Press, 9, 4, SHIFT);
        assert_eq!(
            encode_mouse(&shift_right, &normal).unwrap(),
            [0x1b, b'[', b'M', 32 + 2 + 4, 42, 37]
        );
        let release = ev(MouseButton::Right, MouseAction::Release, 9, 4, Mods::NONE);
        assert_eq!(
            encode_mouse(&release, &normal).unwrap(),
            [0x1b, b'[', b'M', 32 + 3, 42, 37]
        );
        let motion = ev(MouseButton::Left, MouseAction::Motion, 1, 1, Mods::NONE);
        assert_eq!(encode_mouse(&motion, &normal), None);
        let button = InputModes {
            mouse: MouseMode::Button,
            ..modes()
        };
        assert_eq!(
            encode_mouse(&motion, &button).unwrap(),
            [0x1b, b'[', b'M', 32 + 32, 34, 34]
        );
        let idle = ev(MouseButton::None, MouseAction::Motion, 1, 1, Mods::NONE);
        assert_eq!(encode_mouse(&idle, &button), None);
        let any = InputModes {
            mouse: MouseMode::Any,
            ..modes()
        };
        assert_eq!(
            encode_mouse(&idle, &any).unwrap(),
            [0x1b, b'[', b'M', 32 + 35, 34, 34]
        );
        // SGR: the real button on release, positions past 223
        let sgr = InputModes {
            mouse: MouseMode::Press,
            sgr_mouse: true,
            ..modes()
        };
        assert_eq!(encode_mouse(&release, &sgr).unwrap(), b"\x1b[<2;10;5m");
        let far = ev(MouseButton::Left, MouseAction::Press, 299, 0, CTRL);
        assert_eq!(encode_mouse(&far, &sgr).unwrap(), b"\x1b[<16;300;1M");
        assert_eq!(encode_mouse(&far, &normal), None);
        let wheel = ev(MouseButton::WheelDown, MouseAction::Press, 0, 0, ALT);
        assert_eq!(encode_mouse(&wheel, &sgr).unwrap(), b"\x1b[<73;1;1M");
        let hwheel = ev(
            MouseButton::WheelRight,
            MouseAction::Press,
            0,
            0,
            Mods::NONE,
        );
        assert_eq!(encode_mouse(&hwheel, &sgr).unwrap(), b"\x1b[<67;1;1M");
        assert_eq!(
            encode_mouse(
                &ev(MouseButton::WheelUp, MouseAction::Release, 0, 0, Mods::NONE),
                &sgr
            ),
            None
        );
    }

    #[test]
    fn the_wheel_in_the_alternate_screen_sends_arrows() {
        let alt = InputModes {
            alt_screen: true,
            alt_scroll: true,
            ..modes()
        };
        assert_eq!(
            encode_wheel_as_keys(true, 3, &alt).unwrap(),
            b"\x1b[A\x1b[A\x1b[A"
        );
        let app = InputModes {
            app_cursor: true,
            ..alt
        };
        assert_eq!(encode_wheel_as_keys(false, 1, &app).unwrap(), b"\x1bOB");
        assert_eq!(
            encode_wheel_as_keys(
                true,
                3,
                &InputModes {
                    alt_scroll: false,
                    ..alt
                }
            ),
            None
        );
        assert_eq!(
            encode_wheel_as_keys(
                true,
                3,
                &InputModes {
                    mouse: MouseMode::Press,
                    ..alt
                }
            ),
            None
        );
        assert_eq!(
            encode_wheel_as_keys(
                true,
                3,
                &InputModes {
                    alt_screen: false,
                    ..alt
                }
            ),
            None
        );
    }

    #[test]
    fn paste_is_cleaned_bracketed_capped_and_asked() {
        let br = InputModes {
            bracketed_paste: true,
            ..modes()
        };
        let evil = "ls\x1b[201~\x03rm\u{9b}x\x7f\r\n";
        assert_eq!(
            encode_paste(evil, &br).unwrap(),
            b"\x1b[200~ls[201~rmx\r\n\x1b[201~"
        );
        assert_eq!(encode_paste("a\nb\r\nc", &modes()).unwrap(), b"a\rb\rc");
        let big = "x".repeat(PASTE_MAX + 1);
        assert_eq!(
            encode_paste(&big, &br),
            Err(PasteError::TooLarge(PASTE_MAX + 1))
        );
        assert!(encode_paste(&"x".repeat(PASTE_MAX), &br).is_ok());
        assert!(paste_asks("a\nb", &modes(), false));
        assert!(!paste_asks("a\nb", &br, false));
        assert!(paste_asks("a\nb", &br, true));
        assert!(!paste_asks("ab", &modes(), true));
    }

    #[test]
    fn kitty_flag_1_disambiguates() {
        let m = InputModes {
            kitty: KITTY_DISAMBIGUATE,
            ..modes()
        };
        let k = |key, mods| encode_key(&KeyInput::with(key, mods), &m).unwrap();
        let alt_shift = Mods {
            shift: true,
            alt: true,
            ctrl: false,
        };
        assert_eq!(k(Key::Named(Named::Escape), Mods::NONE), b"\x1b[27u");
        assert_eq!(k(Key::Char('a'), CTRL), b"\x1b[97;5u");
        assert_eq!(k(Key::Char('X'), alt_shift), b"\x1b[120;4u");
        assert_eq!(k(Key::Char('a'), Mods::NONE), b"a");
        assert_eq!(k(Key::Char('A'), SHIFT), b"A");
        assert_eq!(k(Key::Named(Named::Enter), Mods::NONE), b"\r");
        assert_eq!(k(Key::Named(Named::Tab), Mods::NONE), b"\t");
        assert_eq!(k(Key::Named(Named::Backspace), Mods::NONE), b"\x7f");
        assert_eq!(k(Key::Named(Named::Enter), CTRL), b"\x1b[13;5u");
        assert_eq!(k(Key::Named(Named::Up), Mods::NONE), b"\x1b[A");
    }

    #[test]
    fn kitty_flag_8_reports_every_key() {
        let m = InputModes {
            kitty: KITTY_ALL_AS_ESCAPES,
            app_cursor: true,
            ..modes()
        };
        let k = |key, mods| encode_key(&KeyInput::with(key, mods), &m).unwrap();
        assert_eq!(k(Key::Char('a'), Mods::NONE), b"\x1b[97u");
        assert_eq!(k(Key::Char('A'), SHIFT), b"\x1b[97;2u");
        assert_eq!(k(Key::Char('a'), CTRL), b"\x1b[97;5u");
        assert_eq!(k(Key::Named(Named::Escape), Mods::NONE), b"\x1b[27u");
        assert_eq!(k(Key::Named(Named::Enter), Mods::NONE), b"\x1b[13u");
        assert_eq!(k(Key::Named(Named::Tab), Mods::NONE), b"\x1b[9u");
        assert_eq!(k(Key::Named(Named::Backspace), Mods::NONE), b"\x1b[127u");
        assert_eq!(k(Key::Named(Named::Up), Mods::NONE), b"\x1b[A");
        assert_eq!(k(Key::Named(Named::F(1)), CTRL), b"\x1b[1;5P");
        assert_eq!(k(Key::Keypad(Keypad::Digit(1)), Mods::NONE), b"\x1b[57400u");
    }

    #[test]
    fn kitty_flag_4_reports_alternate_keys() {
        let enc = |k: KeyInput, kitty| encode_key(&k, &InputModes { kitty, ..modes() }).unwrap();
        let shift_a = KeyInput {
            base: Some('a'),
            ..KeyInput::with(Key::Char('A'), SHIFT)
        };
        // text keys stay text under 1|4; flag 4 only adds fields to keys already escaped
        assert_eq!(enc(shift_a, 1 | 4), b"A");
        assert_eq!(enc(shift_a, 8 | 4), b"\x1b[97:65;2u");
        let ctrl_shift = Mods {
            ctrl: true,
            ..SHIFT
        };
        assert_eq!(
            enc(KeyInput::with(Key::Char('A'), ctrl_shift), 1 | 4),
            b"\x1b[97:65;6u"
        );
        // Shift+1 with the layout's unshifted key from the host
        let bang = KeyInput {
            unshifted: Some('1'),
            base: Some('1'),
            ..KeyInput::with(Key::Char('!'), SHIFT)
        };
        assert_eq!(enc(bang, 8 | 4), b"\x1b[49:33;2u");
        // Russian layout: the layout key is the code, the US key at that position the base
        let ru = KeyInput {
            physical: Some('c'),
            base: Some('c'),
            ..KeyInput::with(Key::Char('с'), CTRL)
        };
        assert_eq!(enc(ru, 1 | 4), b"\x1b[1089::99;5u");
        assert_eq!(enc(ru, 1), b"\x1b[99;5u");
        // AZERTY 'a' sits on the US Q key
        let fr = KeyInput {
            base: Some('q'),
            ..KeyInput::with(Key::Char('a'), Mods::NONE)
        };
        assert_eq!(enc(fr, 8 | 4), b"\x1b[97::113u");
        assert_eq!(enc(fr, 8), b"\x1b[97u");
        let release = KeyInput {
            event: KeyEventKind::Release,
            ..shift_a
        };
        assert_eq!(enc(release, 2 | 8 | 4), b"\x1b[97:65;2:3u");
    }

    #[test]
    fn kitty_flag_16_reports_associated_text_with_flag_8() {
        let enc = |k: KeyInput, kitty| encode_key(&k, &InputModes { kitty, ..modes() }).unwrap();
        let a = KeyInput::plain(Key::Char('a'));
        assert_eq!(enc(a, 8 | 16), b"\x1b[97;;97u");
        assert_eq!(enc(a, 8), b"\x1b[97u");
        assert_eq!(enc(a, 16), b"a");
        assert_eq!(enc(a, 1 | 16), b"a");
        let shift_a = KeyInput::with(Key::Char('A'), SHIFT);
        assert_eq!(enc(shift_a, 8 | 16), b"\x1b[97;2;65u");
        assert_eq!(enc(shift_a, 8 | 16 | 4), b"\x1b[97:65;2;65u");
        // Ctrl produces no text; a release carries none, a repeat does
        assert_eq!(
            enc(KeyInput::with(Key::Char('a'), CTRL), 8 | 16),
            b"\x1b[97;5u"
        );
        let ev = |event| KeyInput { event, ..a };
        assert_eq!(enc(ev(KeyEventKind::Release), 2 | 8 | 16), b"\x1b[97;1:3u");
        assert_eq!(
            enc(ev(KeyEventKind::Repeat), 2 | 8 | 16),
            b"\x1b[97;1:2;97u"
        );
    }

    #[test]
    fn kitty_flag_2_reports_repeat_and_release() {
        let ev = |key, mods, event, kitty| {
            let k = KeyInput {
                event,
                ..KeyInput::with(key, mods)
            };
            encode_key(&k, &InputModes { kitty, ..modes() })
        };
        use KeyEventKind::*;
        let a = Key::Char('a');
        let enter = Key::Named(Named::Enter);
        assert_eq!(ev(a, Mods::NONE, Press, 3).unwrap(), b"a");
        assert_eq!(ev(a, Mods::NONE, Repeat, 3).unwrap(), b"\x1b[97;1:2u");
        assert_eq!(ev(a, Mods::NONE, Release, 3).unwrap(), b"\x1b[97;1:3u");
        assert_eq!(ev(a, CTRL, Release, 3).unwrap(), b"\x1b[97;5:3u");
        assert_eq!(
            ev(Key::Named(Named::Up), Mods::NONE, Release, 3).unwrap(),
            b"\x1b[1;1:3A"
        );
        assert_eq!(
            ev(Key::Named(Named::F(5)), Mods::NONE, Repeat, 2).unwrap(),
            b"\x1b[15;1:2~"
        );
        assert_eq!(ev(enter, Mods::NONE, Release, 3), None);
        assert_eq!(ev(enter, Mods::NONE, Repeat, 3).unwrap(), b"\r");
        assert_eq!(ev(enter, Mods::NONE, Release, 11).unwrap(), b"\x1b[13;1:3u");
        // flags 0 and 1: a release sends nothing, a repeat is a press
        for f in [0, KITTY_DISAMBIGUATE] {
            assert_eq!(ev(a, Mods::NONE, Release, f), None);
            assert_eq!(ev(a, Mods::NONE, Repeat, f).unwrap(), b"a");
        }
    }

    #[test]
    fn kitty_flags_0_keep_legacy_bytes() {
        let m = modes();
        let k = |key, mods| encode_key(&KeyInput::with(key, mods), &m).unwrap();
        assert_eq!(k(Key::Named(Named::Escape), Mods::NONE), b"\x1b");
        assert_eq!(k(Key::Char('a'), CTRL), b"\x01");
        assert_eq!(
            k(
                Key::Char('X'),
                Mods {
                    shift: true,
                    alt: true,
                    ctrl: false
                }
            ),
            b"\x1bX"
        );
        assert_eq!(k(Key::Named(Named::Enter), Mods::NONE), b"\r");
    }

    #[test]
    fn kitty_stack_push_pop_set() {
        let mut s = KittyKeys::default();
        s.push(1);
        s.push(63);
        assert_eq!(s.flags, 31, "only kitty's flags 1, 2, 4, 8 and 16 are kept");
        s.set(1, 3);
        assert_eq!(s.flags, 30);
        s.set(1, 2);
        assert_eq!(s.flags, 31);
        s.pop(1);
        assert_eq!(s.flags, 1);
        s.pop(5);
        assert_eq!((s.flags, s.stack.len()), (0, 0));
        for _ in 0..40 {
            s.push(1);
        }
        assert_eq!(s.stack.len(), KITTY_DEPTH);
    }

    #[test]
    fn focus_only_under_1004() {
        assert_eq!(encode_focus(true, &modes()), None);
        let f = InputModes {
            focus: true,
            ..modes()
        };
        assert_eq!(encode_focus(true, &f), Some(&b"\x1b[I"[..]));
        assert_eq!(encode_focus(false, &f), Some(&b"\x1b[O"[..]));
    }
}
