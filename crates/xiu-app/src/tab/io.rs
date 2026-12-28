//! UI-side admission and deadlines for one native tab. Times are milliseconds on the window's clock.

use xiu_core::grid::{CellSize, Margins};
use xiu_core::menu::{Identity, Reserved};
use xiu_core::question;
use xiu_pty::Size;
use xiu_pty::lifecycle::{Kind, Phase};
use xiu_pty::rules::Admit;
use xiu_term::input::{InputModes, PASTE_MAX, clean_paste, encode_focus, encode_paste, paste_asks};
use xiu_term::key_event::RawKey;
use xiu_term::keyboard::{Activity, Approval, Request};

use super::Tab;
use crate::os::{ForegroundProbe, SystemForeground};

/// The PTY gets the full text area. XTWINOPS queries need the exact cell
/// dimensions, which cannot be recovered by dividing a partially filled area.
#[derive(Clone, Copy)]
pub(crate) struct GridSize {
    pub size: Size,
    pub cell: CellSize,
}

impl From<Size> for GridSize {
    fn from(size: Size) -> Self {
        // Before a surface exists, use the emulator's initial metrics.
        Self {
            size,
            cell: CellSize {
                width: 10,
                height: 20,
            },
        }
    }
}

pub(crate) fn grid_size(surface: (u32, u32), cell: CellSize, margins: Margins) -> Size {
    let (cols, rows) = xiu_core::grid::grid_size(surface, cell, margins);
    let pixels = |full: u32, a: u32, b: u32| {
        full.saturating_sub(a.saturating_add(b))
            .min(u16::MAX.into()) as u16
    };
    Size {
        cols: cols.clamp(xiu_term::MIN_COLS, xiu_term::MAX_COLS) as u16,
        rows: rows.clamp(xiu_term::MIN_ROWS, xiu_term::MAX_ROWS) as u16,
        px_width: pixels(surface.0, margins.left, margins.right),
        px_height: pixels(surface.1, margins.top, margins.bottom),
    }
}

struct Debounce {
    size: Size,
    due: Option<u64>,
}

enum SizeChange {
    Cells,
    Pixels,
}

impl Debounce {
    fn change(&mut self, now: u64, size: Size, kind: Kind) -> Option<SizeChange> {
        if self.size == size {
            return None;
        }
        let cells = (self.size.cols, self.size.rows) != (size.cols, size.rows);
        if cells || kind != Kind::Conpty {
            self.due = Some(now.saturating_add(50));
        }
        self.size = size;
        Some(if cells {
            SizeChange::Cells
        } else {
            SizeChange::Pixels
        })
    }
}

/// A completed hold stays released until the program begins another update.
#[derive(Default)]
pub(super) struct SyncHold {
    update: Option<u64>,
    due: Option<u64>,
}

impl SyncHold {
    pub(super) fn observe(&mut self, update: Option<u64>, now: u64) -> bool {
        if update != self.update {
            self.due = update.map(|_| now.saturating_add(150));
            self.update = update;
        } else if self.due.is_some_and(|due| now >= due) {
            self.due = None;
        }
        self.due.is_some()
    }

    fn resized(&mut self, update: Option<u64>) {
        self.update = update;
        self.due = None;
    }
}

#[derive(Default)]
struct Bell {
    next: u64,
    until: Option<u64>,
}

impl Bell {
    fn ring(&mut self, now: u64, focused: bool) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now.saturating_add(200);
        self.until = focused.then_some(now.saturating_add(100));
        !focused
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseTarget {
    Window,
    Tab,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CloseAction {
    Wait,
    Finish(CloseTarget),
}

// Retain the source while waiting: mode 2004 can change before admission.
// Keep the encoded body across retries if the mode stays the same.
struct WaitingPaste {
    text: String,
    bytes: Vec<u8>,
    bracketed: bool,
    approved: bool,
    retry_at: u64,
}

pub(crate) struct TabIo {
    resize: Debounce,
    cell: CellSize,
    hold: SyncHold,
    bell: Bell,
    pending_paste: Option<WaitingPaste>,
    held_paste: Option<String>,
    viewer_notice: Option<(String, u64)>,
    /// What the notice says did not open, for the copy key.
    unopened: Option<String>,
    stopped: Option<(String, u64)>,
    dropped_paste_bytes: u64,
    dropped_keys: u64,
    foreground: Option<Option<Vec<u32>>>,
    generation: u64,
    sample_after: u64,
    closing_key: Option<String>,
    keyboard_question: Option<Approval>,
}

impl TabIo {
    pub(crate) fn held(&mut self, now: u64, update: Option<u64>) -> bool {
        self.hold.observe(update, now)
    }

    pub(super) fn new(GridSize { size, cell }: GridSize) -> Self {
        Self {
            resize: Debounce { size, due: None },
            cell,
            hold: SyncHold::default(),
            bell: Bell::default(),
            pending_paste: None,
            held_paste: None,
            viewer_notice: None,
            unopened: None,
            stopped: None,
            dropped_paste_bytes: 0,
            dropped_keys: 0,
            foreground: None,
            generation: 1,
            sample_after: 0,
            closing_key: None,
            keyboard_question: None,
        }
    }
}

impl Tab {
    pub(crate) fn resize(&mut self, now: u64, grid: impl Into<GridSize>) {
        let GridSize { size, cell } = grid.into();
        let change = self.io.resize.change(now, size, self.kind);
        if change.is_some() || self.io.cell != cell {
            self.io.cell = cell;
            let sync = self.state.with(|s| {
                s.term.set_cell_pixels(cell.width, cell.height);
                if matches!(change, Some(SizeChange::Cells)) {
                    s.term.resize(size.cols.into(), size.rows.into());
                    s.history_epoch = s.history_epoch.wrapping_add(1);
                    s.scroll.clamp(&s.term);
                }
                s.term.synchronized_update()
            });
            self.io.hold.resized(sync);
        }
    }

    pub(super) fn flush_resize(&mut self) {
        if self.io.resize.due.take().is_some() {
            self.session.resize(self.io.resize.size);
        }
    }

    pub(crate) fn held(&mut self, now: u64) -> bool {
        self.io
            .held(now, self.state.with(|s| s.term.synchronized_update()))
    }

    pub(crate) fn ring_bell(&mut self, now: u64, focused: bool) -> bool {
        if !self.bell_enabled {
            return false;
        }
        let attention = self.io.bell.ring(now, focused);
        self.chrome_dirty |= self.flashing(now);
        attention
    }

    pub(crate) fn observe_foreground(&mut self, now: u64, before_key: bool) {
        self.probe_foreground(now, before_key, &SystemForeground);
    }

    fn probe_foreground(&mut self, now: u64, before_key: bool, probe: &impl ForegroundProbe) {
        let conpty = self.kind == Kind::Conpty;
        // An approval may arrive inside the normal ConPTY sampling interval.
        // Never authorize a waiting question from a cached foreground sample.
        if conpty
            && now < self.io.sample_after
            && !(before_key && self.io.keyboard_question.is_some())
        {
            return;
        }
        if (conpty || before_key)
            && self.state.with(|s| {
                s.term.keyboard_activity(now) == Activity::Idle
                    && s.term.keyboard_pending(now).is_none()
            })
        {
            return;
        }
        if conpty {
            self.io.sample_after = now.saturating_add(500);
        }
        let ids = probe.sample(&self.session);
        if self
            .io
            .foreground
            .as_ref()
            .is_some_and(|previous| *previous != ids)
        {
            self.io.generation += 1;
            self.state.with(|s| {
                s.term.keyboard_foreground(self.io.generation);
                s.term.keyboard_release();
            });
        }
        self.io.foreground = Some(ids);
    }

    /// Synchronize the window's question with the reader's one pending request.
    /// A fresh request gets a fresh widget generation, even for the same layout.
    fn poll_keyboard(&mut self, now: u64) -> bool {
        let pending = self.state.with(|s| s.term.keyboard_pending(now));
        if pending == self.io.keyboard_question {
            return false;
        }
        if self.io.keyboard_question.take().is_some() && self.asking_keyboard() {
            self.clear_widget();
        }
        if let Some(ticket) = pending {
            if self.widget.is_some()
                || !self.accepts_input()
                || self.life.phase() != Phase::Running
                || self.close.is_some()
                || self.io.pending_paste.is_some()
            {
                // Don't queue a surprise prompt behind a paste or close.
                self.resolve_keyboard(now, ticket, false);
                return false;
            }
            let words = match ticket.request {
                Request::Scan => "Allow key capture for this tab?".into(),
                Request::Test(layout) => format!(
                    "Test {} and report the next key? Enter saves the layout.",
                    layout.name()
                ),
                Request::Set(layout) | Request::Confirm(layout) => {
                    format!("Set layout to {}?", layout.name())
                }
            };
            self.io.keyboard_question = Some(ticket);
            self.show_widget(question::keyboard(&words));
        }
        true
    }

    pub(super) fn asking_keyboard(&self) -> bool {
        self.widget
            .as_ref()
            .is_some_and(|w| w.identity == Identity::Reserved(Reserved::Keyboard))
    }

    pub(super) fn answer_keyboard(&mut self, now: u64, allow: bool) {
        let Some(ticket) = self.io.keyboard_question.take() else {
            return;
        };
        self.clear_widget();
        let allow =
            allow && self.life.phase() == Phase::Running && !self.failed && self.close.is_none();
        self.resolve_keyboard(now, ticket, allow);
    }

    fn resolve_keyboard(&self, now: u64, ticket: Approval, allow: bool) {
        let mut replies = Vec::new();
        self.state.with(|s| {
            s.term.keyboard_answer(now, ticket, allow);
            s.drain_replies(&mut replies);
        });
        if self.accepts_input() {
            for reply in replies {
                self.session.reply(reply);
            }
        }
    }

    /// A key record during a keyboard scan is a reply, even when the key has no program bytes.
    pub(crate) fn program_key(&mut self, now: u64, key: &RawKey<'_>) {
        if self.stops_connecting(key)
            || !self.accepts_input()
            || crate::keyboard::consume_closing_edge(
                &mut self.io.closing_key,
                key.code,
                key.pressed,
                key.repeat,
            )
        {
            return;
        }
        let mut replies = Vec::new();
        let ((bytes, interrupt), closed_capture) = self.state.with(|s| {
            let captured = s.term.keyboard_activity(now) != Activity::Idle;
            #[cfg(windows)]
            let key = &{
                let mut key = *key;
                if s.term.modes().win32_input && key.win32.is_none() {
                    key.win32 = key.scan.map(crate::keyboard::native_key_state);
                }
                key
            };
            let event = s.term.pty_key_with_interrupt(now, key);
            let closed_capture = captured && s.term.keyboard_activity(now) == Activity::Idle;
            s.drain_replies(&mut replies);
            (event, closed_capture)
        });
        if closed_capture {
            self.io.closing_key = Some(key.code.to_owned());
        }
        self.flush_resize();
        if interrupt {
            self.interrupt_key(now, &bytes);
        } else {
            self.write_key(now, &bytes);
        }
        for reply in replies {
            self.session.reply(reply);
        }
    }

    pub(super) fn write_key(&mut self, now: u64, bytes: &[u8]) {
        if bytes.is_empty() || !self.accepts_input() {
            return;
        }
        self.chrome_dirty |= self.io.stopped.take().is_some();
        let admission = self.session.key(bytes);
        if admission == Admit::Queued {
            self.bottom_on_input();
            self.echo(bytes);
        } else if admission == Admit::Dropped {
            self.io.dropped_keys += 1;
            self.ring_bell(now, true);
        }
    }

    /// What was typed is shown here where the other side does not show it, which only telnet knows.
    fn echo(&self, typed: &[u8]) {
        if let Some(link) = &self.telnet {
            link.echo(typed);
        }
    }

    pub(crate) fn ime_commit(&mut self, text: &str) {
        if self.accepts_input() {
            self.flush_resize();
            let now = self.state.with(|s| s.epoch.elapsed().as_millis() as u64);
            self.write_key(now, text.as_bytes());
        }
    }

    /// Another tab comes to the front, or this one does.
    pub(crate) fn focus(&mut self, focused: bool) {
        if !focused && self.io.keyboard_question.take().is_some() && self.asking_keyboard() {
            self.clear_widget();
        }
        self.window_focus(focused);
    }

    /// The window lost the focus or has it again. A question about the keys waits meanwhile: nothing is captured
    /// before its answer.
    pub(crate) fn window_focus(&mut self, focused: bool) {
        let release = !focused && self.io.keyboard_question.is_none();
        let modes = self.state.with(|s| {
            s.term.discard_pending_clipboard();
            if release {
                s.term.keyboard_release();
            }
            s.term.input_modes()
        });
        if !focused {
            self.io.closing_key = None;
        }
        if self.accepts_input() {
            self.flush_resize();
            if let Some(bytes) = encode_focus(focused, &modes) {
                self.session.reply(bytes.to_vec());
            }
        }
    }

    pub(super) fn discard_paste(&mut self) -> usize {
        let mut count = 0;
        if let Some(text) = self.io.held_paste.take() {
            self.set_tab_question(None);
            count += text.len();
        }
        if let Some(waiting) = self.io.pending_paste.take() {
            count += waiting.bytes.len();
            self.chrome_dirty = true;
        }
        self.io.dropped_paste_bytes += count as u64;
        count
    }

    /// Consent is only for the tab that was seen. An unanswered paste does not
    /// follow a switch, overlay, or replace.
    pub(crate) fn abandon_paste_consent(&mut self) {
        if self.io.held_paste.take().is_some() {
            self.set_tab_question(None);
        }
    }

    pub(crate) fn interrupt(&mut self, now: u64) {
        if self.stop_connecting() {
            return;
        }
        self.interrupt_key(now, &[xiu_pty::rules::INTERRUPT]);
    }

    fn interrupt_key(&mut self, now: u64, bytes: &[u8]) {
        if !self.accepts_input() {
            return;
        }
        self.bottom_on_input();
        self.flush_resize();
        let held = self.discard_paste();
        let queued = self.session.interrupt_key(bytes);
        self.echo(bytes);
        self.io.dropped_paste_bytes += queued as u64;
        let count = held + queued;
        self.io.stopped = (count != 0).then(|| {
            (
                format!("paste stopped: {count} bytes not sent"),
                now.saturating_add(5000),
            )
        });
        self.chrome_dirty = true;
    }

    pub(crate) fn viewer_notice(&mut self, now: u64, text: String) {
        self.io.viewer_notice = Some((text, now.saturating_add(5000)));
        self.io.unopened = None;
        self.chrome_dirty = true;
    }

    /// A link or file that did not open, long enough to read it and to copy its address.
    pub(crate) fn unopened_notice(&mut self, now: u64, what: &str, address: String) {
        // With a selection the key copies that.
        let key = if self.state.with(|s| s.term.selection().is_some()) {
            ""
        } else {
            "Ctrl+Shift+C copies "
        };
        let shown = xiu_term::clean_title(&address);
        self.io.viewer_notice = Some((format!("{what}. {key}{shown}"), now.saturating_add(15_000)));
        self.io.unopened = Some(address);
        self.chrome_dirty = true;
    }

    /// The address of a notice that is still shown.
    pub(crate) fn unopened(&self) -> Option<&str> {
        self.io.viewer_notice.as_ref()?;
        self.io.unopened.as_deref()
    }

    pub(crate) fn status(&self) -> Option<&str> {
        if self.close.as_ref().is_some_and(|c| c.in_progress()) {
            Some("closing")
        } else if let Some((text, _)) = &self.io.viewer_notice {
            Some(text)
        } else if self.io.pending_paste.is_some() {
            Some("paste waiting for room · Ctrl+C cancels")
        } else if let Some((text, _)) = &self.io.stopped {
            Some(text)
        } else {
            self.fault.as_deref().filter(|_| !self.ended())
        }
    }

    pub(crate) fn flashing(&self, now: u64) -> bool {
        self.io.bell.until.is_some_and(|due| now < due)
    }

    pub(crate) fn clear_flash(&mut self) {
        self.io.bell.until = None;
    }

    pub(crate) fn paste(&mut self, now: u64, text: &str) {
        if self.close.is_some()
            || self.poll_left_at.is_some()
            || !self.accepts_input()
            || self.asking_keyboard()
        {
            return;
        }
        if self.check_paste_size(text.len()) {
            self.start_paste(now, text.to_string(), false);
        }
    }

    pub(crate) fn check_paste_size(&mut self, bytes: usize) -> bool {
        self.discard_paste();
        self.io.stopped = None;
        if bytes <= PASTE_MAX {
            return true;
        }
        let cap = PASTE_MAX;
        log::info!(
            "term.cap: tab {} kind=oversize bytes={bytes} cap={cap}",
            self.id
        );
        self.show_widget(question::oversize(bytes));
        false
    }

    pub(super) fn answer_paste(&mut self, now: u64) {
        if let Some(text) = self.io.held_paste.take() {
            self.clear_widget();
            if self.accepts_input() {
                self.start_paste(now, text, true);
            }
        }
    }

    fn start_paste(&mut self, now: u64, text: String, approved: bool) {
        let modes = self.state.with(|s| s.term.input_modes());
        if !approved && paste_asks(&text, &modes, self.program_copy(now, &text)) {
            self.ask_paste(text);
            return;
        }
        // Over telnet a line break becomes the one that the server wants, so it has to be one.
        let text = if self.telnet.is_some() {
            text.replace("\r\n", "\r").replace('\n', "\r")
        } else {
            text
        };
        let bytes = paste_body(&text, &modes);
        let waiting = WaitingPaste {
            text,
            bytes,
            approved,
            bracketed: modes.bracketed_paste,
            retry_at: now,
        };
        self.admit_paste(now, waiting);
    }

    fn ask_paste(&mut self, text: String) {
        // CR, LF and CRLF each represent one line break.
        let breaks = text.bytes().filter(|&b| b == b'\r' || b == b'\n').count();
        let lines = 1 + breaks - text.matches("\r\n").count();
        let first = text.split(['\r', '\n']).next().unwrap_or("");
        self.show_widget(question::paste(first, lines));
        self.io.held_paste = Some(text);
    }

    fn admit_paste(&mut self, now: u64, mut waiting: WaitingPaste) {
        self.flush_resize();
        match self.session.paste(&waiting.bytes, waiting.bracketed) {
            Admit::Queued => {
                self.bottom_on_input();
                self.echo(&waiting.bytes);
            }
            Admit::Wait => {
                waiting.retry_at = now.saturating_add(50);
                self.io.pending_paste = Some(waiting);
            }
            Admit::Dropped | Admit::Refused => {
                self.show_widget(question::notice(
                    "Paste refused: the tab cannot take input.",
                ));
            }
        }
    }

    /// Try again on output, or at the deadline if the program drains silently.
    pub(crate) fn poll_io(&mut self, now: u64, output_wake: bool) -> bool {
        if self.io.resize.due.is_some_and(|due| now >= due) {
            self.flush_resize();
        }
        let was_held = self.io.hold.due.is_some();
        let held = self.held(now);
        let mut changed = was_held && !held;
        changed |= self.io.bell.until.take_if(|due| now >= *due).is_some();
        changed |= self.io.stopped.take_if(|(_, due)| now >= *due).is_some();
        changed |= self
            .io
            .viewer_notice
            .take_if(|(_, due)| now >= *due)
            .is_some();
        if self.silent_at.is_some_and(|due| now >= due) {
            self.silent_at = None;
            if !self.failed && self.life.phase() == Phase::Running {
                self.fail("the terminal under its program");
                changed = true;
            }
        }
        if !self.accepts_input() {
            changed |= self.discard_paste() != 0;
        } else if !self.window_question()
            && let Some(mut waiting) = self
                .io
                .pending_paste
                .take_if(|p| output_wake || now >= p.retry_at)
        {
            let modes = self.state.with(|s| s.term.input_modes());
            if !waiting.approved
                && paste_asks(&waiting.text, &modes, self.program_copy(now, &waiting.text))
            {
                self.ask_paste(waiting.text);
            } else {
                if waiting.bracketed != modes.bracketed_paste {
                    waiting.bytes = paste_body(&waiting.text, &modes);
                    waiting.bracketed = modes.bracketed_paste;
                }
                self.admit_paste(now, waiting);
            }
            changed |= self.io.pending_paste.is_none();
        }
        if output_wake || self.io.keyboard_question.is_some() {
            changed |= self.poll_keyboard(now);
        }
        self.chrome_dirty |= changed;
        changed
    }

    pub(crate) fn io_deadline(&self) -> Option<u64> {
        [
            self.io.resize.due,
            self.io.hold.due,
            self.silent_at,
            self.io
                .pending_paste
                .as_ref()
                .filter(|_| !self.window_question())
                .map(|p| p.retry_at),
            self.io.bell.until,
            self.io.stopped.as_ref().map(|(_, due)| *due),
            self.io.viewer_notice.as_ref().map(|(_, due)| *due),
            self.close.as_ref().map(|c| c.deadline()),
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

fn paste_body(text: &str, modes: &InputModes) -> Vec<u8> {
    if modes.bracketed_paste {
        clean_paste(text).into_bytes()
    } else {
        encode_paste(text, modes).expect("size checked before holding paste")
    }
}

#[cfg(test)]
#[path = "io_tests.rs"]
mod tests;
