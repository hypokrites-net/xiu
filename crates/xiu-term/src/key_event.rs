//! Physical keyboard input from the current session owner, independent of the
//! window toolkit. The PTY, picker and built-in scanner share the same encoder.

use std::collections::HashMap;

#[cfg(test)]
mod tests;
mod win32;
pub use win32::Win32State;

use crate::{
    Term,
    input::{InputModes, Key, KeyEventKind, KeyInput, Keypad, Mods, Named, encode_key},
    keyboard::ScanEvent,
    layout::{Composer, Layout, LayoutMods, LayoutResult},
};

/// W3C physical code and the host's logical key and text for this edge.
/// Leave unavailable scan codes, OS text and lock states as None.
#[derive(Clone, Copy, Default, Debug)]
pub struct RawKey<'a> {
    pub code: &'a str,
    pub scan: Option<u32>,
    pub logical: &'a str,
    pub text: Option<&'a str>,
    /// The layout's key without modifiers (winit's key_without_modifiers), where the host has it: kitty flag 4.
    pub unshifted: Option<&'a str>,
    pub pressed: bool,
    pub repeat: bool,
    pub mods: Mods,
    pub super_key: bool,
    pub caps: bool,
    pub altgr: bool,
    pub numlock: Option<bool>,
    /// Present when a Windows window can supply the OS virtual key and
    /// modifier sides. Ignored outside negotiated win32-input-mode.
    pub win32: Option<Win32State>,
}

#[derive(Debug)]
pub struct ResolvedKey {
    pub mapped: LayoutResult,
    pub mods: LayoutMods,
    pub scan: ScanEvent,
    /// Single-byte action before transport encoding (Ctrl+C, scanner q).
    action: Option<u8>,
}

#[derive(Debug)]
struct Held {
    result: String,
    win32: Option<win32::Press>,
}

#[derive(Default, Debug)]
pub(crate) struct KeyState {
    composer: Composer,
    held: HashMap<String, Held>,
}

impl KeyState {
    pub(crate) fn clear_held(&mut self) {
        self.held.clear();
    }
}

fn term_named(key: &str) -> Option<Named> {
    Some(match key {
        "Enter" => Named::Enter,
        "Escape" => Named::Escape,
        "Tab" => Named::Tab,
        "Backspace" => Named::Backspace,
        "Delete" => Named::Delete,
        "Insert" => Named::Insert,
        "ArrowUp" => Named::Up,
        "ArrowDown" => Named::Down,
        "ArrowLeft" => Named::Left,
        "ArrowRight" => Named::Right,
        "Home" => Named::Home,
        "End" => Named::End,
        "PageUp" => Named::PageUp,
        "PageDown" => Named::PageDown,
        s => Named::F(
            s.strip_prefix('F')?
                .parse::<u8>()
                .ok()
                .filter(|n| (1..=12).contains(n))?,
        ),
    })
}

/// The PC-101 (US) layout's unshifted key at a W3C physical code: kitty flag 4's base-layout key.
fn us_key(code: &str) -> Option<char> {
    if let Some(l) = code.strip_prefix("Key").filter(|s| s.len() == 1) {
        return l.chars().next().map(|c| c.to_ascii_lowercase());
    }
    if let Some(d) = code.strip_prefix("Digit").filter(|s| s.len() == 1) {
        return d.chars().next();
    }
    Some(match code {
        "Minus" => '-',
        "Equal" => '=',
        "BracketLeft" => '[',
        "BracketRight" => ']',
        "Backslash" => '\\',
        "Semicolon" => ';',
        "Quote" => '\'',
        "Backquote" => '`',
        "Comma" => ',',
        "Period" => '.',
        "Slash" => '/',
        _ => return None,
    })
}

fn keypad(code: &str) -> Option<Keypad> {
    Some(match code.strip_prefix("Numpad")? {
        "Decimal" => Keypad::Decimal,
        "Add" => Keypad::Plus,
        "Subtract" => Keypad::Minus,
        "Multiply" => Keypad::Multiply,
        "Divide" => Keypad::Divide,
        "Enter" => Keypad::Enter,
        "Equal" => Keypad::Equal,
        digit if digit.len() == 1 => Keypad::Digit(digit.parse().ok()?),
        _ => return None,
    })
}

/// xterm's ordinary-key codes use the layout character *after* Shift.
/// A missing result keeps the existing text or dedicated key sequence.
fn modify_other_key(
    key: Key,
    raw: &RawKey<'_>,
    layout: Layout,
    level: u16,
    csi_u: bool,
) -> Option<Vec<u8>> {
    let mods = raw.mods;
    if !matches!(level, 1 | 2) || mods == Mods::NONE {
        return None;
    }
    let code = match key {
        Key::Named(Named::Enter) => 13,
        // Level 1 retains backtab, and Backspace keeps its Ctrl toggle.
        Key::Named(Named::Tab) if level == 2 || mods.ctrl || mods.alt => 9,
        Key::Named(Named::Backspace) if level == 2 && (mods.shift || mods.alt) => 8,
        Key::Named(Named::Escape) if level == 2 || mods.alt => 27,
        Key::Char(c) if !c.is_control() => {
            // xterm's PC105 table classifies the unshifted key but reports
            // the shifted symbol. Shift+2 types @, Alt+Shift+2 reports 64.
            let base = if mods.shift {
                layout
                    .legend(raw.code, LayoutMods::default())
                    .or_else(|| raw.unshifted.and_then(|s| s.parse::<char>().ok()))
                    .or_else(|| us_key(raw.code).filter(|_| c.is_ascii()))
                    .unwrap_or(c)
            } else {
                c
            };
            let control_key = matches!(base, '@'..='~');
            let report_shift = level == 2 && (control_key || base == ' ');
            if !(mods.alt || mods.ctrl || report_shift) {
                return None;
            }
            if level == 1 && mods.ctrl && !mods.alt {
                // Keep X11's conventional control aliases, including Ctrl+3
                // (Escape) and Ctrl+Shift+6 (RS), but not Ctrl+Shift+3 (#).
                if matches!(c, ' ' | '2'..='8' | '/' | '@' | '^') {
                    return None;
                }
                if control_key && ('@'..='~').contains(&c) {
                    return Some(vec![c as u8 & 0x1f]);
                }
            }
            c as u32
        }
        _ => return None,
    };
    let param = mods.param();
    Some(if csi_u {
        format!("\x1b[{code};{param}u").into_bytes()
    } else {
        format!("\x1b[27;{param};{code}~").into_bytes()
    })
}

impl RawKey<'_> {
    fn host_text(&self) -> Option<&str> {
        self.text
            .filter(|s| !s.is_empty())
            .or_else(|| match self.logical {
                "Space" => Some(" "),
                s if s.chars().count() == 1 => Some(s),
                _ => None,
            })
    }

    /// Keep the resolved key alongside its bytes for modifyOtherKeys. Composed
    /// strings and verbatim host controls do not represent a single keysym.
    fn bytes(
        &self,
        mapped: &LayoutResult,
        mods: LayoutMods,
        modes: InputModes,
    ) -> (Vec<u8>, Option<Key>) {
        let events = modes.kitty & crate::input::KITTY_EVENT_TYPES != 0 && !modes.vt52;
        if (!self.pressed && !events)
            || matches!(mapped, LayoutResult::Dead(_) | LayoutResult::Empty)
        {
            return (vec![], None);
        }
        let named = term_named(self.logical);
        let physical = self
            .code
            .strip_prefix("Key")
            .filter(|s| s.len() == 1)
            .and_then(|s| s.chars().next())
            .filter(|_| matches!(mapped, LayoutResult::System) && !self.logical.is_ascii());
        let encode = |key| {
            encode_key(
                &KeyInput {
                    key,
                    mods: self.mods,
                    altgr: mods.altgr,
                    physical,
                    unshifted: self
                        .unshifted
                        .filter(|s| s.chars().count() == 1)
                        .and_then(|s| s.chars().next())
                        .filter(|_| matches!(mapped, LayoutResult::System)),
                    base: us_key(self.code),
                    numlock: self.numlock.unwrap_or(
                        (named.is_none() && self.logical != "Clear") || self.logical == "Enter",
                    ),
                    event: match (self.pressed, self.repeat) {
                        (false, _) => KeyEventKind::Release,
                        (true, true) => KeyEventKind::Repeat,
                        (true, false) => KeyEventKind::Press,
                    },
                },
                &modes,
            )
            .unwrap_or_default()
        };
        let single = |key| (encode(key), Some(key));
        let text = match mapped {
            LayoutResult::Text(s) => s.as_str(),
            LayoutResult::System => {
                if let Some(pad) = keypad(self.code) {
                    return single(Key::Keypad(pad));
                }
                if let Some(named) = named {
                    return single(Key::Named(named));
                }
                let Some(s) = self.host_text() else {
                    return (vec![], None);
                };
                if self.mods.ctrl && !mods.altgr && s.chars().all(char::is_control) {
                    // Some backends supply ETX as text for Ctrl+C, while the
                    // existing terminal encoder wants the logical letter.
                    match self.logical {
                        "Space" => " ",
                        logical if logical.chars().count() == 1 => logical,
                        _ if !self.pressed => return (vec![], None),
                        _ => return (s.as_bytes().to_owned(), None),
                    }
                } else {
                    s
                }
            }
            LayoutResult::Dead(_) | LayoutResult::Empty => unreachable!(),
        };
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            return single(Key::Char(c));
        }
        (
            text.chars().flat_map(|c| encode(Key::Char(c))).collect(),
            None,
        )
    }

    fn modifiers(&self, mods: LayoutMods) -> String {
        [
            ("Shift", mods.shift),
            ("Ctrl", self.mods.ctrl),
            ("Alt", self.mods.alt),
            ("Super", self.super_key),
            ("AltGr", mods.altgr),
            ("CapsLock", mods.caps),
            ("NumLock", self.numlock == Some(true)),
        ]
        .into_iter()
        .filter_map(|(name, held)| held.then_some(name))
        .collect::<Vec<_>>()
        .join("+")
    }
}

impl Term {
    /// Resolve exactly once per edge. Host-owned pages inspect the result; a
    /// PTY owner normally uses pty_key to also route it.
    pub fn resolve_key(&mut self, now_ms: u64, key: &RawKey<'_>) -> ResolvedKey {
        let layout = self.keyboard_layout(now_ms);
        let modes = self.input_modes();
        let win32 = self.core.modes.win32_input;
        let level = self.core.keyboard.modify_other_keys;
        let csi_u = self.core.keyboard.format_other_keys;
        let state = &mut self.core.keyboard.keys;
        let mods = LayoutMods {
            shift: key.mods.shift,
            caps: key.caps,
            altgr: key.altgr && (layout == Layout::System || layout.supports_altgr()),
        };
        // winit's name for VK_PROCESSKEY: the input method has this key. It
        // answers with a preedit or a commit, so the program must not see the
        // physical key too, whatever its code (a keypad digit picks a candidate).
        let composed = key.pressed && key.logical == "Process";
        let mapped = if composed {
            LayoutResult::Empty
        } else if key.pressed {
            state.composer.press(layout, key.code, mods)
        } else {
            LayoutResult::System
        };
        let mut result = match &mapped {
            LayoutResult::Text(s) => s.clone(),
            LayoutResult::Dead(c) => format!("dead {c}"),
            LayoutResult::Empty => "none".into(),
            LayoutResult::System => key.host_text().unwrap_or(key.logical).to_owned(),
        };
        let (mut bytes, resolved) = key.bytes(&mapped, mods, modes);
        let action = match bytes.as_slice() {
            [byte] => Some(*byte),
            _ => None,
        };
        if composed {
            state.held.remove(key.code);
        } else if key.pressed {
            let record = if win32 {
                let press = win32::Press::new(key, &mapped, mods, &bytes);
                bytes = press.as_ref().map_or_else(Vec::new, |p| p.encode(key));
                press
            } else {
                if modes.kitty == 0
                    && !modes.vt52
                    && !mods.altgr
                    && let Some(k) = resolved
                    && let Some(encoded) = modify_other_key(k, key, layout, level, csi_u)
                {
                    bytes = encoded;
                }
                None
            };
            // Store at most a keyboard's worth even if an input driver misses up edges.
            if state.held.len() < 256 || state.held.contains_key(key.code) {
                state.held.insert(
                    key.code.to_owned(),
                    Held {
                        result: result.clone(),
                        win32: record,
                    },
                );
            }
        } else if let Some(previous) = state.held.remove(key.code) {
            result = previous.result;
            if let Some(press) = previous.win32 {
                bytes = press.encode(key);
            }
        } else {
            // The input method took the press; an X11 one filters it before
            // the window and lets the release by. A release without its press
            // says nothing to the program.
            bytes.clear();
        }
        let scan = ScanEvent {
            pressed: key.pressed,
            repeat: key.repeat,
            physical: key.code.into(),
            scancode: key.scan,
            result,
            bytes,
            modifiers: key.modifiers(mods),
            binding: None,
        };
        ResolvedKey {
            mapped,
            mods,
            scan,
            action,
        }
    }

    /// Normal bytes for the PTY writer. During scan/test the record is in
    /// take_replies, and the regular input stream receives zero bytes.
    pub fn pty_key(&mut self, now_ms: u64, key: &RawKey<'_>) -> Vec<u8> {
        self.pty_key_with_interrupt(now_ms, key).0
    }

    /// The writer needs to cancel queued paste on Ctrl+C even when the wire
    /// representation is a full key record. Captured keys never interrupt it.
    pub fn pty_key_with_interrupt(&mut self, now_ms: u64, key: &RawKey<'_>) -> (Vec<u8>, bool) {
        if !self.core.keyboard.owner {
            return (vec![], false);
        }
        let ResolvedKey { scan, action, .. } = self.resolve_key(now_ms, key);
        if self.keyboard_input_for(now_ms, &scan, action) {
            (vec![], false)
        } else {
            (scan.bytes, action == Some(3))
        }
    }
}
