//! ConPTY private mode 9001 (Microsoft Terminal spec 4999).
//! Only the session's physical-key path uses records. Paste, IME commits,
//! mouse and replies are already text or VT and keep their own framing.

use super::{Keypad, LayoutMods, LayoutResult, Named, RawKey, keypad, term_named};
use std::io::Write;

/// The layout-specific VK and side-specific KEY_EVENT_RECORD flags that
/// winit's portable modifier bits cannot represent.
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32State {
    pub virtual_key: u16,
    pub right_ctrl: bool,
    pub left_ctrl: bool,
    pub right_alt: bool,
    pub left_alt: bool,
    pub scroll_lock: bool,
}

fn flags(key: &RawKey<'_>) -> u16 {
    let native = key.win32.unwrap_or_default();
    let mut flags = 0;
    if key.mods.alt || key.altgr || native.right_alt || native.left_alt {
        // Some Windows layouts report a typed Ctrl+Alt chord as AltGr. Use
        // the observed side when available, even when software maps AltGr.
        let right = native.right_alt || (!native.left_alt && (key.altgr || key.code == "AltRight"));
        flags |= u16::from(right) | (u16::from(native.left_alt || !right) << 1);
    }
    if key.mods.ctrl || key.altgr || native.left_ctrl || native.right_ctrl {
        let right = native.right_ctrl || key.code == "ControlRight";
        flags |= (u16::from(right) << 2) | (u16::from(native.left_ctrl || !right) << 3);
    }
    flags |= u16::from(key.mods.shift) << 4;
    flags |= u16::from(key.numlock == Some(true)) << 5;
    flags |= u16::from(native.scroll_lock) << 6;
    flags |= u16::from(key.caps) << 7;
    // winit exposes scan set 1, including the E0 prefix for enhanced keys.
    flags |= u16::from(key.scan.is_some_and(|s| s >> 8 == 0xe0)) << 8;
    flags
}

/// A release repeats the translated press, even if modifiers have changed
/// or the chart consumed a dead accent. Each edge carries its own flags.
#[derive(Debug)]
pub(super) struct Press {
    vk: u16,
    text: String,
}

impl Press {
    pub(super) fn new(
        key: &RawKey<'_>,
        mapped: &LayoutResult,
        mods: LayoutMods,
        vt: &[u8],
    ) -> Option<Self> {
        let ctrl = key.mods.ctrl && !mods.altgr;
        let host_vk = key.win32.unwrap_or_default().virtual_key;
        let text = match mapped {
            LayoutResult::Dead(_) | LayoutResult::Empty => return None,
            LayoutResult::Text(s) => s.as_str(),
            LayoutResult::System => key.host_text().unwrap_or(""),
        };
        // Four keys that PSReadLine tells apart: CR, LF, DEL and a real Space. The control state
        // distinguishes Shift+Enter and Ctrl+Space.
        let (vk, text) = match key.logical {
            "Enter" => (13, if ctrl { "\n" } else { "\r" }),
            "Backspace" => (8, if ctrl { "\x7f" } else { "\x08" }),
            _ if key.code == "Space" && (ctrl || text == " ") => (32, " "),
            "Tab" => (9, "\t"),
            "Escape" => (27, "\x1b"),
            "Shift" => (16, ""),
            "Control" => (17, ""),
            "Alt" | "AltGraph" => (18, ""),
            "Clear" => (12, ""),
            "PageUp" => (33, ""),
            "PageDown" => (34, ""),
            "End" => (35, ""),
            "Home" => (36, ""),
            "ArrowLeft" => (37, ""),
            "ArrowUp" => (38, ""),
            "ArrowRight" => (39, ""),
            "ArrowDown" => (40, ""),
            "Insert" => (45, ""),
            "Delete" => (46, ""),
            _ => {
                // Chart letters are virtual keys in the selected layout. OS
                // scan translation covers OEM punctuation and other keys.
                let vk = if let Some(Keypad::Digit(d)) = keypad(key.code) {
                    96 + u16::from(d)
                } else if let Some(Named::F(n)) = term_named(key.logical) {
                    111 + u16::from(n)
                } else if let [c] = text.as_bytes()
                    && c.is_ascii_alphanumeric()
                    && !mods.altgr
                {
                    u16::from(c.to_ascii_uppercase())
                } else {
                    host_vk
                };
                if ctrl && let [.., c @ (0..=31 | 127)] = vt {
                    return Some(Self {
                        vk,
                        text: char::from(*c).to_string(),
                    });
                }
                (vk, text)
            }
        };
        (vk != 0 || !text.is_empty()).then(|| Self {
            vk,
            text: text.into(),
        })
    }

    pub(super) fn encode(&self, key: &RawKey<'_>) -> Vec<u8> {
        let vk = self.vk;
        let scan = key.scan.unwrap_or(0) & 0xff;
        let down = u8::from(key.pressed);
        let state = flags(key);
        let mut bytes = Vec::new();
        // winit delivers repeats individually. A console WCHAR is one UTF-16
        // unit, including both halves of a supplementary character in order.
        for unit in self
            .text
            .encode_utf16()
            .chain(self.text.is_empty().then_some(0))
        {
            write!(bytes, "\x1b[{vk};{scan};{unit};{down};{state};1_").unwrap();
        }
        bytes
    }
}
