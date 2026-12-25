//! Keyboard requests travel in OSC 20463. Replies are ASCII lines so a foreground
//! shell function can read them in the tty's ordinary mode. See docs/CAPABILITIES.md.

use std::fmt::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{Term, layout::Layout, term::Core};

const WIRE: &str = "xiu-keyboard;1;";
const REPLY: &str = "#xiu-keyboard-v1";
pub const SCAN_MS: u64 = 30_000;
pub const TEST_MS: u64 = 10_000;
pub const APPROVAL_MS: u64 = 30_000;

/// Only these parsed operations can appear in trusted chrome. No raw OSC text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Scan,
    Test(Layout),
    Set(Layout),
    Confirm(Layout),
}

/// One outstanding question per Term. A replacement, even for an identical
/// operation, needs a fresh answer from that tab's host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Approval {
    serial: u64,
    pub request: Request,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanEvent {
    pub pressed: bool,
    pub repeat: bool,
    pub physical: String,
    pub scancode: Option<u32>,
    pub modifiers: String,
    pub result: String,
    pub bytes: Vec<u8>,
    pub binding: Option<String>,
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn escaped(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        match b {
            0..=31 => {
                out.push('^');
                out.push(char::from(b + 64));
            }
            127 => out.push_str("^?"),
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            32..=126 => out.push(char::from(b)),
            _ => {
                let _ = write!(out, "\\x{b:02x}");
            }
        }
    }
    out
}

impl fmt::Display for ScanEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let edge = if self.repeat {
            "repeat"
        } else if self.pressed {
            "press"
        } else {
            "release"
        };
        write!(
            f,
            "{edge} physical={} scancode=",
            self.physical.escape_debug()
        )?;
        match self.scancode {
            Some(n) => write!(f, "0x{n:x}")?,
            None => f.write_str("unavailable")?,
        }
        write!(
            f,
            " mods={} result={:?} bytes=\"{}\" hex={} binding={}",
            if self.modifiers.is_empty() {
                "none"
            } else {
                &self.modifiers
            },
            self.result,
            escaped(&self.bytes),
            hex(&self.bytes),
            self.binding
                .as_deref()
                .unwrap_or("unavailable")
                .escape_debug(),
        )
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Activity {
    #[default]
    Idle,
    Scan,
    Test,
}

#[derive(Debug)]
pub(crate) struct Session {
    pub(crate) owner: bool,
    pub(crate) modify_other_keys: u16,
    pub(crate) format_other_keys: bool,
    pub(crate) keys: crate::key_event::KeyState,
    saved: Layout,
    trial: Option<Layout>,
    scanning: bool,
    deadline: Option<u64>,
    first_q: bool,
    /// Foreground generation the host has marked, if it has marked one.
    foreground: Option<u64>,
    /// The marked generation when the current scan started. `keep` and `renew`
    /// extend the lease only while `foreground` is still this value.
    scan_generation: Option<u64>,
    pending: Option<Approval>,
    /// A host-approved OSC capture belongs to the current foreground job.
    approved_capture: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            owner: false,
            modify_other_keys: 0,
            format_other_keys: false,
            keys: Default::default(),
            saved: Layout::System,
            trial: None,
            scanning: false,
            deadline: None,
            first_q: false,
            foreground: None,
            scan_generation: None,
            pending: None,
            approved_capture: false,
        }
    }
}

impl Session {
    pub(crate) fn release(&mut self) {
        self.pending = None;
        self.approved_capture = false;
        self.keys = Default::default();
        self.trial = None;
        self.scanning = false;
        self.first_q = false;
        self.deadline = None;
        self.scan_generation = None;
    }

    fn ask(&mut self, request: Request, now: u64) {
        // Tickets are local to the UI process. An answer for the same request
        // in another Term must not match, even on its first request.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.release();
        self.pending = Some(Approval {
            serial: NEXT.fetch_add(1, Ordering::Relaxed),
            request,
        });
        self.deadline = Some(now.saturating_add(APPROVAL_MS));
    }

    fn apply(&mut self, request: Request, now: u64) -> (&'static str, String) {
        self.release();
        match request {
            Request::Scan => {
                self.scanning = true;
                self.scan_generation = self.foreground;
                self.deadline = Some(now.saturating_add(SCAN_MS));
                (
                    "scan",
                    "Scanning. Press q twice or Ctrl-C to finish.".into(),
                )
            }
            Request::Set(layout) | Request::Confirm(layout) => {
                self.saved = layout;
                let kind = if matches!(request, Request::Confirm(_)) {
                    "done"
                } else {
                    "ok"
                };
                (kind, layout.name().into())
            }
            Request::Test(layout) => {
                self.trial = Some(layout);
                self.deadline = Some(now.saturating_add(TEST_MS));
                (
                    "test",
                    format!(
                        "Trying {}. Enter saves it. Another key or 10 seconds restores {}.",
                        layout.name(),
                        self.saved.name()
                    ),
                )
            }
        }
    }

    fn expire(&mut self, now: u64) -> bool {
        if self.deadline.is_some_and(|end| now >= end) {
            self.release();
            true
        } else {
            false
        }
    }

    fn layout(&self) -> Layout {
        self.trial.unwrap_or(self.saved)
    }

    fn activity(&self) -> Activity {
        if self.scanning {
            Activity::Scan
        } else if self.trial.is_some() {
            Activity::Test
        } else {
            Activity::Idle
        }
    }
}

/// `keep` and `renew` belong to the foreground generation that started the scan.
/// An unmarked generation, or a later one, does not extend the lease.
fn same_foreground(kb: &Session) -> bool {
    matches!(
        (kb.scanning, kb.foreground, kb.scan_generation),
        (true, Some(now), Some(started)) if now == started
    )
}

fn layout_names() -> String {
    Layout::ALL
        .iter()
        .map(|l| l.name())
        .collect::<Vec<_>>()
        .join(" ")
}

// No terminal or shell metacharacters from an event enter the input stream. A
// CR submits a complete line even on a canonical tty. '-' denotes zero bytes.
fn record(kind: &str, bytes: &[u8], message: &str) -> String {
    let key = if bytes.is_empty() {
        "-".into()
    } else {
        hex(bytes)
    };
    format!("{REPLY} {kind} {key} {}\r", hex(message.as_bytes()))
}

fn message(reply: &[u8]) -> Option<String> {
    let line = std::str::from_utf8(reply).ok()?.strip_suffix('\r')?;
    let mut fields = line.split(' ');
    if fields.next()? != REPLY {
        return None;
    }
    let (_, _, payload) = (fields.next()?, fields.next()?, fields.next()?);
    if fields.next().is_some() || !payload.is_ascii() || payload.len() % 2 != 0 {
        return None;
    }
    let bytes: Option<Vec<_>> = (0..payload.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&payload[i..i + 2], 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

impl Core {
    fn keyboard_reply(&mut self, bytes: &[u8]) {
        let start = self.replies.len();
        self.reply(bytes);
        if self.replies.len() > start {
            self.keyboard_replies.push(start..self.replies.len());
        }
    }

    fn revoke_keyboard_replies(&mut self) {
        self.reply_owner = None;
        // Preserve interleaved terminal replies in order, in one pass.
        let mut read = 0;
        let mut write = 0;
        for range in self.keyboard_replies.drain(..) {
            self.replies.copy_within(read..range.start, write);
            write += range.start - read;
            read = range.end;
        }
        if read != 0 {
            self.replies.copy_within(read.., write);
            self.replies.truncate(write + self.replies.len() - read);
        }
    }

    pub(crate) fn keyboard_request(&mut self, rest: &[u8]) {
        if !self.keyboard.owner {
            return;
        }
        let Some(request) = std::str::from_utf8(rest)
            .ok()
            .and_then(|s| s.strip_prefix(WIRE))
        else {
            return;
        };
        let kb = &mut self.keyboard;
        kb.expire(self.now);
        let (kind, text) = match request {
            "list" => ("ok", layout_names()),
            "get" => ("ok", kb.layout().name().into()),
            "keep" => {
                if same_foreground(kb) {
                    kb.deadline = Some(self.now.saturating_add(SCAN_MS));
                }
                return;
            }
            "renew" if same_foreground(kb) => {
                kb.deadline = Some(self.now.saturating_add(SCAN_MS));
                ("alive", "Scanning.".into())
            }
            "renew" => ("done", "Scan ended.".into()),
            "scan" => return kb.ask(Request::Scan, self.now),
            "off" => {
                kb.release();
                // Cleanup is one-way: a departing script leaves no reply in its shell's stdin.
                return;
            }
            "confirm" if kb.trial.is_some() => {
                return kb.ask(Request::Confirm(kb.layout()), self.now);
            }
            _ => {
                let Some((verb @ ("set" | "test"), name)) = request.split_once(';') else {
                    return;
                };
                let Some(layout) = Layout::parse(name) else {
                    self.keyboard_reply(
                        record("error", &[], "Unknown layout. Run keymap list.").as_bytes(),
                    );
                    return;
                };
                let request = if verb == "set" {
                    Request::Set(layout)
                } else {
                    Request::Test(layout)
                };
                return kb.ask(request, self.now);
            }
        };
        self.keyboard_reply(record(kind, &[], &text).as_bytes());
    }
}

impl Term {
    /// Set xterm's modifyOtherKeys level (0, 1 or 2) and formatOtherKeys (CSI u).
    pub fn set_modify_other_keys(&mut self, level: u16, csi_u: bool) {
        self.core.keyboard.modify_other_keys = level;
        self.core.keyboard.format_other_keys = csi_u;
    }

    /// The host presents this exact question. Reading it grants no access.
    pub fn keyboard_pending(&mut self, now_ms: u64) -> Option<Approval> {
        if self.core.keyboard.pending.is_some() {
            self.core.keyboard.expire(now_ms);
        }
        self.core.keyboard.pending
    }

    /// Only for an answer from the tab's own trusted chrome. A stale answer
    /// cannot authorize a newer request that arrived on the reader thread.
    pub fn keyboard_answer(&mut self, now_ms: u64, question: Approval, allow: bool) {
        if !self.core.keyboard.owner || self.keyboard_pending(now_ms) != Some(question) {
            return;
        }
        let kb = &mut self.core.keyboard;
        let (kind, text) = if allow {
            let reply = kb.apply(question.request, now_ms);
            kb.approved_capture = kb.activity() != Activity::Idle;
            reply
        } else {
            kb.release();
            ("error", "Keyboard request declined.".into())
        };
        self.core
            .keyboard_reply(record(kind, &[], &text).as_bytes());
    }

    /// The host grants this to the single foreground input owner. Revocation
    /// cancels all temporary state. A newly attached owner starts without a lease.
    pub fn keyboard_owner(&mut self, enabled: bool) {
        if self.core.keyboard.owner != enabled {
            self.keyboard_release();
            self.core.keyboard.owner = enabled;
        }
    }

    pub fn keyboard_restore(&mut self, layout: Layout) {
        if self.core.keyboard.trial.is_none() && self.core.keyboard.saved != layout {
            self.core.keyboard.keys = Default::default();
        }
        self.core.keyboard.saved = layout;
    }

    pub fn keyboard_saved_layout(&self) -> Layout {
        self.core.keyboard.saved
    }

    /// Drops the trial, the scan and the composer. The saved layout stays.
    ///
    /// The native tab calls this on focus loss, output hangup, child exit and a
    /// change of foreground job observed on a PTY wake or before a captured key.
    pub fn keyboard_release(&mut self) {
        self.reader.keyboard_boundary();
        self.core.revoke_keyboard_replies();
        self.core.keyboard.release();
    }

    /// Marks the foreground generation. `keep` and `renew` extend a scan only while
    /// this is still the generation that was marked when that scan started.
    ///
    /// The native tab sets the first generation at startup. Its foreground probe
    /// advances the generation and calls [`Self::keyboard_release`] when the job changes.
    pub fn keyboard_foreground(&mut self, generation: u64) {
        if self.core.keyboard.foreground != Some(generation) {
            self.reader.keyboard_boundary();
            self.core.revoke_keyboard_replies();
            let kb = &mut self.core.keyboard;
            if kb.pending.is_some() || kb.approved_capture {
                kb.release();
            }
            kb.foreground = Some(generation);
        }
    }

    pub fn keyboard_deadline(&self) -> Option<u64> {
        self.core.keyboard.deadline
    }

    pub fn keyboard_tick(&mut self, now_ms: u64) -> Option<String> {
        self.core.keyboard.expire(now_ms).then(|| {
            format!(
                "Keyboard timeout. Layout: {}.",
                self.keyboard_saved_layout().name()
            )
        })
    }

    pub fn keyboard_activity(&mut self, now_ms: u64) -> Activity {
        self.core.keyboard.expire(now_ms);
        self.core.keyboard.activity()
    }

    pub fn keyboard_layout(&mut self, now_ms: u64) -> Layout {
        self.core.keyboard.expire(now_ms);
        self.core.keyboard.layout()
    }

    /// Trusted root editor commands come from the local UI. Apply their typed
    /// operation directly so they can never answer a pending OSC request.
    pub fn keyboard_command(&mut self, now_ms: u64, line: &str) -> Option<String> {
        let words: Vec<_> = line.split_whitespace().collect();
        let kb = &mut self.core.keyboard;
        kb.expire(now_ms);
        let request = match words.as_slice() {
            ["keyscan"] => Request::Scan,
            ["keymap"] | ["keymap", "list"] if !kb.owner => {
                return Some("Keyboard input is unavailable.".into());
            }
            ["keymap"] => return Some(kb.layout().name().into()),
            ["keymap", "list"] => return Some(layout_names()),
            ["keymap", verb @ ("set" | "test"), name] => {
                let Some(layout) = Layout::parse(name) else {
                    return Some("Unknown layout. Run keymap list.".into());
                };
                if *verb == "set" {
                    Request::Set(layout)
                } else {
                    Request::Test(layout)
                }
            }
            ["keymap", ..] => {
                return Some("Usage: keymap [list | set <name> | test <name>]".into());
            }
            ["keyscan", ..] => return Some("Usage: keyscan".into()),
            _ => return None,
        };
        if !kb.owner {
            return Some("Keyboard input is unavailable.".into());
        }
        Some(kb.apply(request, now_ms).1)
    }

    /// For a PTY, enqueue one framed record in place of the usual shell input.
    /// True includes release edges.
    pub fn keyboard_input(&mut self, now_ms: u64, event: &ScanEvent) -> bool {
        let action = match event.bytes.as_slice() {
            [byte] => Some(*byte),
            _ => None,
        };
        self.keyboard_input_for(now_ms, event, action)
    }

    pub(crate) fn keyboard_input_for(
        &mut self,
        now_ms: u64,
        event: &ScanEvent,
        action: Option<u8>,
    ) -> bool {
        let kb = &mut self.core.keyboard;
        if kb.expire(now_ms) || kb.activity() == Activity::Idle {
            return false;
        }
        let mut kind = "event";
        let mut line = event.to_string();
        match kb.activity() {
            Activity::Scan => {
                if event.pressed && !event.repeat {
                    let q = action == Some(b'q');
                    if action == Some(3) || (q && kb.first_q) {
                        kb.release();
                        kind = "done";
                        line.push_str(" | Scan ended.");
                    } else {
                        kb.first_q = q;
                    }
                }
            }
            Activity::Test if event.pressed && !event.repeat => {
                if event.physical == "Enter" || event.physical == "NumpadEnter" {
                    kb.saved = kb.layout();
                }
                kb.release();
                kind = "done";
                let _ = write!(line, " | Layout: {}.", kb.saved.name());
            }
            Activity::Test | Activity::Idle => {}
        }
        self.core
            .keyboard_reply(record(kind, &event.bytes, &line).as_bytes());
        true
    }

    /// The built-in scanner consumes its private response. Other queued replies
    /// still belong to their original clients.
    pub fn keyboard_event(&mut self, now_ms: u64, event: &ScanEvent) -> Option<String> {
        let mark = self.core.replies.len();
        self.keyboard_input(now_ms, event).then(|| {
            // The in-process client has consumed the record. An external client
            // must acknowledge its own liveness through keep or renew.
            if self.core.keyboard.scanning {
                self.core.keyboard.deadline = Some(now_ms.saturating_add(SCAN_MS));
            }
            if self.core.replies.len() > mark {
                self.core.keyboard_replies.pop();
            }
            message(&self.core.replies.split_off(mark))
                .unwrap_or_else(|| "Keyboard event exceeds the reply limit.".into())
        })
    }
}
