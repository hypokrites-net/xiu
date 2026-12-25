//! The host's input made the inner program's. The host already encodes keys and the mouse as VT bytes; Classic mode
//! keeps the host's input modes in step with the inner program's ([`mode_sync`]), so those bytes pass through as they
//! are. Paste and focus are the host's to Xiu ([`crate::render::ENTER`] turns both on) and are encoded again by
//! `xiu_term::input` for what the inner program asked: its own bracketed paste (cleaned) and its own focus reports.

use xiu_term::MouseMode;
use xiu_term::input::{InputModes, encode_focus, encode_paste};

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const FOCUS_IN: &[u8] = b"\x1b[I";
const FOCUS_OUT: &[u8] = b"\x1b[O";
const MARKERS: [&[u8]; 3] = [PASTE_START, FOCUS_IN, FOCUS_OUT];
/// A paste larger than this is ended where it stands (the encoder refuses what is too large).
const PASTE_HELD_MAX: usize = 1 << 24;

/// The host's input stream, read in pieces as they come.
#[derive(Debug, Default)]
pub struct HostInput {
    buf: Vec<u8>,
    in_paste: bool,
}

impl HostInput {
    pub fn new() -> HostInput {
        HostInput::default()
    }

    /// The bytes for the inner program from what the host sent. A piece that may be the start of a paste or focus
    /// report is held until the next read or [`HostInput::flush`].
    pub fn feed(&mut self, bytes: &[u8], modes: &InputModes) -> Vec<u8> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            if self.in_paste {
                match find(&self.buf, PASTE_END) {
                    Some(i) => {
                        paste(&mut out, &self.buf[..i], modes);
                        self.buf.drain(..i + PASTE_END.len());
                        self.in_paste = false;
                    }
                    None if self.buf.len() > PASTE_HELD_MAX => {
                        paste(&mut out, &std::mem::take(&mut self.buf), modes);
                        self.in_paste = false;
                        return out;
                    }
                    None => return out,
                }
                continue;
            }
            let Some(p) = self.buf.iter().position(|&b| b == 0x1b) else {
                out.append(&mut self.buf);
                return out;
            };
            out.extend_from_slice(&self.buf[..p]);
            self.buf.drain(..p);
            let rest = &self.buf[..];
            if rest.starts_with(PASTE_START) {
                self.buf.drain(..PASTE_START.len());
                self.in_paste = true;
            } else if rest.starts_with(FOCUS_IN) || rest.starts_with(FOCUS_OUT) {
                if let Some(seq) = encode_focus(rest.starts_with(FOCUS_IN), modes) {
                    out.extend_from_slice(seq);
                }
                self.buf.drain(..FOCUS_IN.len());
            } else if MARKERS
                .iter()
                .any(|m| rest.len() < m.len() && m.starts_with(rest))
            {
                return out;
            } else {
                out.push(0x1b);
                self.buf.drain(..1);
            }
        }
    }

    /// What is held, sent as it is: called when the host has been quiet (a lone Escape key, Alt+[).
    pub fn flush(&mut self, modes: &InputModes) -> Vec<u8> {
        let mut out = Vec::new();
        if self.in_paste {
            paste(&mut out, &std::mem::take(&mut self.buf), modes);
            self.in_paste = false;
        } else {
            out.append(&mut self.buf);
        }
        out
    }

    /// Whether anything waits for more input or a flush.
    pub fn holding(&self) -> bool {
        !self.buf.is_empty()
    }
}

fn paste(out: &mut Vec<u8>, text: &[u8], modes: &InputModes) {
    if let Ok(bytes) = encode_paste(&String::from_utf8_lossy(text), modes) {
        out.extend_from_slice(&bytes);
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn mouse_code(m: MouseMode) -> Option<u16> {
    match m {
        MouseMode::Off => None,
        MouseMode::X10 => Some(9),
        MouseMode::Press => Some(1000),
        MouseMode::Button => Some(1002),
        MouseMode::Any => Some(1003),
    }
}

/// The host's input modes changed to the inner program's `new` ones, from `old` (`None`: the host's defaults, as
/// [`crate::render::ENTER`] leaves them). Cursor keys, the keypad and the mouse; paste and focus stay Xiu's.
pub fn mode_sync(old: Option<&InputModes>, new: &InputModes) -> Vec<u8> {
    let old = old.copied().unwrap_or_default();
    let mut out = Vec::new();
    if old.app_cursor != new.app_cursor {
        out.extend_from_slice(if new.app_cursor {
            b"\x1b[?1h"
        } else {
            b"\x1b[?1l"
        });
    }
    if old.app_keypad != new.app_keypad {
        out.extend_from_slice(if new.app_keypad { b"\x1b=" } else { b"\x1b>" });
    }
    if old.mouse != new.mouse {
        if let Some(code) = mouse_code(old.mouse) {
            out.extend_from_slice(format!("\x1b[?{code}l").as_bytes());
        }
        if let Some(code) = mouse_code(new.mouse) {
            out.extend_from_slice(format!("\x1b[?{code}h").as_bytes());
        }
    }
    if old.sgr_mouse != new.sgr_mouse {
        out.extend_from_slice(if new.sgr_mouse {
            b"\x1b[?1006h"
        } else {
            b"\x1b[?1006l"
        });
    }
    out
}
