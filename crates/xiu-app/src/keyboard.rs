//! The input owner for the root shell, its keyboard commands and the Menu page.

use std::collections::VecDeque;

use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::keyboard::{Key, ModifiersState, PhysicalKey};
use xiu_core::controls::Stop;
use xiu_core::grid::{CellSize, Margins};
use xiu_core::menu::MenuKey;
use xiu_core::shell::{Effect, Key as EditorKey, LineKind, Shell, View, ViewRow};
use xiu_term::input::Mods;
use xiu_term::key_event::RawKey;
use xiu_term::keyboard::Activity;
use xiu_term::layout::{Layout, LayoutResult};
use xiu_term::{Config, Term};

use crate::keyboard_page::KeyboardPage;

const KEYMAP: &str = "keymap";
const KEYSCAN: &str = "keyscan";

pub(crate) fn help_menu() -> xiu_core::menu::Menu {
    // The same lines, in the same order and format, as typed `help` (the registry's, keyboard included).
    let mut menu = xiu_core::menu::help(std::iter::empty());
    menu.title_lines.extend(xiu_core::shell::help_lines());
    menu
}

pub struct Stroke {
    pub code: String,
    pub scan: Option<u32>,
    pub logical: String,
    pub text: Option<String>,
    /// The layout's key without modifiers, where winit reports it (kitty flag 4).
    pub unshifted: Option<String>,
    pub pressed: bool,
    pub repeat: bool,
    pub mods: ModifiersState,
    pub altgr: bool,
    pub caps: bool,
    pub numlock: Option<bool>,
}

impl Stroke {
    /// Enter the controls explicitly so Tab in the terminal stays a program key. Tab leaves an
    /// open field, None in `ring`, whose other keys are its own. None when the key is not for the
    /// controls, else the stop that it pressed.
    pub fn control_key(
        &self,
        ring: &[Option<Stop>],
        focus: &mut xiu_core::controls::Focus,
    ) -> Option<Option<Stop>> {
        if !self.pressed {
            return None;
        }
        if self.code == "F6" && self.mods == (ModifiersState::CONTROL | ModifiersState::SHIFT) {
            if !self.repeat {
                focus.enter();
            }
            return Some(None);
        }
        // The key of a symbol presses it from the row too, on the way of the window's shortcuts.
        if self.symbol().is_some() {
            return None;
        }
        let key = self.menu_key(0);
        let leaves = matches!(key, Some(MenuKey::Tab | MenuKey::BackTab)) && ring.contains(&None);
        (focus.current().is_some() || leaves).then(|| key.and_then(|key| focus.key(ring, key)))
    }

    pub fn menu_key(&self, now: u64) -> Option<xiu_core::menu::MenuKey> {
        if !self.pressed || !(self.mods - ModifiersState::SHIFT).is_empty() {
            return None;
        }
        xiu_core::menu::MenuKey::from_logical(
            &self.logical,
            self.mods.shift_key(),
            self.repeat,
            now,
        )
    }

    fn editing_modifiers(&self) -> bool {
        !self.altgr && !self.mods.alt_key() && !self.mods.super_key()
    }

    pub fn edit(&self, editor: &mut xiu_core::line::LineEditor) -> bool {
        self.editing_modifiers()
            && editor.key(
                &self.logical,
                self.mods.control_key(),
                self.mods.shift_key(),
            )
    }

    pub fn winit(event: &KeyEvent, mods: ModifiersState, caps: bool, altgr: bool) -> Self {
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let scan = {
            use winit::platform::scancode::PhysicalKeyExtScancode;
            event.physical_key.to_scancode()
        };
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let scan = None;
        let code = match event.physical_key {
            PhysicalKey::Code(code) => format!("{code:?}"),
            PhysicalKey::Unidentified(_) => "Unidentified".into(),
        };
        let logical = match &event.logical_key {
            Key::Character(s) => s.to_string(),
            Key::Named(key) => format!("{key:?}"),
            Key::Dead(Some(c)) => format!("dead {c}"),
            Key::Dead(None) => "dead".into(),
            Key::Unidentified(_) => String::new(),
        };
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let unshifted = {
            use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
            match event.key_without_modifiers() {
                Key::Character(s) => Some(s.to_string()),
                _ => None,
            }
        };
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let unshifted = None;
        Self {
            code,
            scan,
            logical,
            unshifted,
            mods,
            caps,
            altgr,
            pressed: event.state == ElementState::Pressed,
            repeat: event.repeat,
            text: event.text.as_ref().map(ToString::to_string),
            numlock: native_numlock(),
        }
    }

    pub fn raw(&self) -> RawKey<'_> {
        RawKey {
            code: &self.code,
            scan: self.scan,
            logical: &self.logical,
            text: self.text.as_deref(),
            unshifted: self.unshifted.as_deref(),
            pressed: self.pressed,
            repeat: self.repeat,
            mods: Mods {
                shift: self.mods.shift_key(),
                alt: self.mods.alt_key(),
                ctrl: self.mods.control_key(),
            },
            super_key: self.mods.super_key(),
            caps: self.caps,
            altgr: self.altgr,
            numlock: self.numlock,
            win32: None,
        }
    }
}

#[cfg(windows)]
pub(crate) fn native_key_state(scan: u32) -> xiu_term::key_event::Win32State {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, MAPVK_VSC_TO_VK, MapVirtualKeyW, VK_LCONTROL, VK_LMENU, VK_RCONTROL, VK_RMENU,
        VK_SCROLL,
    };
    // SAFETY: translates a numeric scan using the window thread's layout and
    // reads its modifier and toggle state. No pointers or global hooks.
    unsafe {
        xiu_term::key_event::Win32State {
            virtual_key: MapVirtualKeyW(scan, MAPVK_VSC_TO_VK) as u16,
            right_ctrl: GetKeyState(i32::from(VK_RCONTROL)) < 0,
            left_ctrl: GetKeyState(i32::from(VK_LCONTROL)) < 0,
            right_alt: GetKeyState(i32::from(VK_RMENU)) < 0,
            left_alt: GetKeyState(i32::from(VK_LMENU)) < 0,
            scroll_lock: GetKeyState(i32::from(VK_SCROLL)) & 1 != 0,
        }
    }
}

#[cfg(windows)]
fn native_numlock() -> Option<bool> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_NUMLOCK};
    // SAFETY: reads the toggle bit for Num Lock on the calling thread.
    Some(unsafe { GetKeyState(i32::from(VK_NUMLOCK)) } & 1 != 0)
}

#[cfg(not(windows))]
fn native_numlock() -> Option<bool> {
    None
}

/// The caller retains winit's own handling for System and unnamed
/// positions. A remapped Ctrl+V uses the native clipboard just like System.
pub enum Route {
    Host,
    Paste,
    Taken(Effect),
}

/// After a key finishes a scan or a trial, the rest of that press belongs to
/// the capture. A fresh press also clears the mark if the host took its keyup.
pub(crate) fn consume_closing_edge(
    closing_key: &mut Option<String>,
    code: &str,
    pressed: bool,
    repeat: bool,
) -> bool {
    if closing_key.as_deref() != Some(code) {
        return false;
    }
    if repeat {
        return true;
    }
    *closing_key = None;
    !pressed
}

pub struct Keyboard {
    term: Term,
    pub page: KeyboardPage,
    output: VecDeque<String>,
    root_notices: VecDeque<String>,
    tab_owns_input: bool,
    caps: Option<bool>,
    right_alt: bool,
    os_altgr: bool,
    /// Count explicit commits (including reselecting System while a read of the kept layout is pending).
    revision: u64,
    /// The revision and the saved layout that the window's store last heard of.
    told: (u64, Layout),
    notice: Option<String>,
    /// Repeats of the key that closed a capture belong to that capture through keyup.
    closing_key: Option<String>,
}

impl Default for Keyboard {
    fn default() -> Self {
        let mut term = Term::new(Config {
            cols: 2,
            rows: 1,
            ..Config::default()
        });
        term.keyboard_owner(true);
        Self {
            term,
            page: KeyboardPage::default(),
            output: VecDeque::new(),
            root_notices: VecDeque::new(),
            tab_owns_input: false,
            caps: Some(false),
            right_alt: false,
            os_altgr: false,
            revision: 0,
            told: (0, Layout::System),
            notice: None,
            closing_key: None,
        }
    }
}

impl Keyboard {
    pub fn stroke_for_layout(
        &mut self,
        event: &KeyEvent,
        modifiers: ModifiersState,
        layout: Layout,
    ) -> Stroke {
        use winit::keyboard::KeyCode;
        let down = event.state == ElementState::Pressed;
        if event.physical_key == KeyCode::AltRight {
            self.right_alt = down;
            self.os_altgr = down
                && (matches!(
                    event.logical_key,
                    Key::Named(winit::keyboard::NamedKey::AltGraph)
                ) || (cfg!(windows) && modifiers.control_key()));
        }
        if event.physical_key == KeyCode::CapsLock && down && !event.repeat {
            self.caps = self.caps.map(|caps| !caps);
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL};
            // SAFETY: reads the calling thread's lock-key toggle bit.
            self.caps = Some(unsafe { GetKeyState(i32::from(VK_CAPITAL)) } & 1 != 0);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if down && !(modifiers.alt_key() || self.right_alt || modifiers.control_key()) {
            use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
            if let (Key::Character(base), Key::Character(typed)) =
                (event.key_without_modifiers(), &event.logical_key)
                && base.chars().count() == 1
                && base.chars().all(char::is_lowercase)
                && (typed == &base || typed.as_str() == base.to_uppercase())
            {
                self.caps = Some(typed.chars().all(char::is_uppercase) ^ modifiers.shift_key());
            }
        }
        let altgr = if layout == Layout::System {
            self.os_altgr
                || (cfg!(windows)
                    && modifiers.control_key()
                    && modifiers.alt_key()
                    && event.text.is_some())
        } else {
            self.right_alt
        };
        Stroke::winit(event, modifiers, self.caps.unwrap_or(false), altgr)
    }

    pub fn layout(&mut self, now: u64) -> Layout {
        self.tick(now);
        self.term.keyboard_layout(now)
    }

    pub fn saved(&self) -> Layout {
        self.term.keyboard_saved_layout()
    }

    pub fn restore(&mut self, layout: Layout) {
        self.term.keyboard_restore(layout);
        self.told = (self.revision, layout);
    }

    /// Root's layout when it was chosen anew, here or in a tab that shares it with Root.
    /// Choosing the same again counts: an earlier choice may not have been kept.
    pub fn take_layout_change(&mut self) -> Option<Layout> {
        let now = (self.revision, self.saved());
        (std::mem::replace(&mut self.told, now) != now).then_some(now.1)
    }

    pub fn exclusive(&mut self, now: u64) -> bool {
        self.tick(now);
        self.page.active() || self.term.keyboard_activity(now) != Activity::Idle
    }

    pub fn deadline(&self) -> Option<u64> {
        self.term.keyboard_deadline()
    }

    pub fn tick(&mut self, now: u64) -> bool {
        if let Some(line) = self.term.keyboard_tick(now) {
            self.print(&line);
            true
        } else {
            false
        }
    }

    pub fn release(&mut self) {
        self.term.keyboard_release();
        self.right_alt = false;
        self.os_altgr = false;
        self.closing_key = None;
    }

    /// A switch or a change in visibility transfers the saved layout. Revoke
    /// first so neither a trial nor a scan can follow the user to another surface.
    pub fn transfer_owner(&mut self, tab: &mut Term, to_tab: bool) -> bool {
        self.transfer_session(tab, to_tab, false)
    }

    /// A profile initializes its own layout once. Transfers still revoke
    /// trials and scans, but keep that session's layout out of Root.
    pub fn transfer_session(&mut self, tab: &mut Term, to_tab: bool, profiled: bool) -> bool {
        if self.tab_owns_input == to_tab {
            return false;
        }
        let (old, new) = if to_tab {
            (&mut self.term, tab)
        } else {
            (tab, &mut self.term)
        };
        old.keyboard_owner(false);
        if !profiled {
            new.keyboard_restore(old.keyboard_saved_layout());
        }
        new.keyboard_owner(true);
        self.closing_key = None;
        self.tab_owns_input = to_tab;
        true
    }

    pub fn focus_lost(&mut self, modifiers: &mut ModifiersState) {
        if self.page.active() {
            // The page is there on the way back, with what it tells.
            self.release();
            self.page.let_go();
        } else {
            self.dismiss();
        }
        *modifiers = ModifiersState::empty();
        // Windows rereads the toggle on every edge. On Unix, the next cased
        // letter supplies a fresh observation; unknown caps behaves as off.
        self.caps = None;
    }

    pub fn root_notice(&mut self, lines: &[String]) {
        for line in lines {
            if self.root_notices.len() == 64 {
                self.root_notices.pop_front();
            }
            self.root_notices.push_back(line.clone());
        }
    }

    pub fn dismiss(&mut self) {
        self.release();
        self.page.dismiss();
        self.output.clear();
        self.notice = None;
    }

    pub fn menu(&mut self) {
        self.release();
        self.output.clear();
        self.page.toggle_menu();
    }

    pub fn pointer(
        &mut self,
        now: u64,
        event: &WindowEvent,
        cell: CellSize,
        margins: Margins,
        shell: &mut Shell,
    ) {
        if let Some(layout) = self.page.pointer(event, cell, margins) {
            self.select(now, layout);
        }
        self.page.click(shell);
    }

    /// A choice of the Menu or the Keyboard page, as a click on it.
    pub fn choose(&mut self, now: u64, choice: crate::keyboard_page::Choice) {
        if let Some(layout) = self.page.choose(choice) {
            self.select(now, layout);
        }
    }

    fn select(&mut self, now: u64, layout: Layout) {
        self.term
            .keyboard_command(now, &format!("keymap set {}", layout.name()));
        self.revision += 1;
        self.notice = None;
    }

    fn print(&mut self, text: &str) {
        for line in text.lines() {
            if self.output.len() == 80 {
                self.output.pop_front();
            }
            self.output.push_back(line.to_owned());
        }
    }

    /// The open page that lies on the text, on what `present` draws under it. `under` is the
    /// menu it was opened from.
    pub fn render_floating(
        &mut self,
        shell: &Shell,
        renderer: &mut xiu_render::Renderer,
        under: Option<&xiu_core::menu::Menu>,
        now: u64,
        widgets: xiu_render::Widgets<'_>,
        present: impl FnOnce(
            &mut xiu_render::Renderer,
            xiu_render::Widgets<'_>,
        ) -> xiu_core::frame::FrameOutcome,
    ) -> xiu_core::frame::FrameOutcome {
        let keys = (self.layout(now), self.notice.as_deref());
        self.page
            .render_floating(shell, renderer, under, keys, widgets, present)
    }

    pub fn view(&mut self, shell: &Shell, now: u64) -> View {
        let grid = shell.grid();
        let layout = self.layout(now);
        // A page that lies on the text has no text of its own in its place.
        if !self.page.floats()
            && let Some(view) = self.page.view(grid, layout, self.notice.as_deref())
        {
            return view;
        }
        let mut view = shell.view();
        let lines = self.output.iter();
        let lines = lines.chain(&self.root_notices);
        let mut lines = lines.peekable();
        if !shell.overlay() || (lines.peek().is_none() && self.notice.is_none()) {
            return view;
        }
        let mut report: Vec<_> = lines
            .flat_map(|line| {
                xiu_core::text::wrap(line, grid.0)
                    .rows
                    .into_iter()
                    .map(|text| ViewRow {
                        text,
                        kind: LineKind::Output,
                    })
            })
            .collect();
        if let Some(text) = &self.notice {
            report.extend(
                xiu_core::text::wrap(text, grid.0)
                    .rows
                    .into_iter()
                    .map(|text| ViewRow {
                        text,
                        kind: LineKind::Error,
                    }),
            );
        }
        if self.exclusive(now) {
            let first = report.len().saturating_sub(grid.1);
            return View {
                rows: report.split_off(first),
                cursor: None,
                underlines: vec![],
            };
        }
        // Keep the result above the live prompt while the next command is typed.
        // Shell owns the cursor, wrapping, scrollback and composition underlines.
        if shell.scrolled() != 0 {
            return view;
        }
        let prompt = view.rows.iter().rposition(|r| {
            r.kind == LineKind::Input && r.text.starts_with(xiu_core::shell::PROMPT)
        });
        if let Some(newest) = self.root_notices.back()
            && prompt.is_none_or(|start| view.rows.len() - start >= grid.1)
        {
            return notice_above_draft(view, newest, grid);
        }
        let Some(prompt) = prompt else {
            return view;
        };
        let added = report.len();
        view.rows.splice(prompt..prompt, report);
        let clipped = view.rows.len().saturating_sub(grid.1);
        view.rows.drain(..clipped);
        if let Some(cursor) = &mut view.cursor {
            cursor.row = cursor.row + added - clipped;
        }
        for line in &mut view.underlines {
            line.row = line.row + added - clipped;
        }
        view
    }

    /// Intercept a completed command before the root editor dispatches it.
    pub fn editor(&mut self, shell: &mut Shell, key: EditorKey, now: u64) -> Effect {
        xiu_perf::since("input.to_shell", xiu_perf::input::current());
        let _editor = xiu_perf::span("shell.editor");
        if !shell.overlay() {
            return shell.key(key);
        }
        if key == EditorKey::Enter {
            self.root_notices.clear();
            let line = shell.input().0.trim();
            let menu = line == "xiu menu";
            let mut words = line.split_whitespace();
            let choosing = words.next() == Some(KEYMAP)
                && words.next() == Some("set")
                && words.next().and_then(Layout::parse).is_some()
                && words.next().is_none();
            let answer = self.term.keyboard_command(now, line);
            if menu || answer.is_some() {
                self.output.clear();
                self.notice = None;
                if choosing {
                    self.revision += 1;
                }
                self.print(&format!("{}{line}", xiu_core::shell::PROMPT));
                // The root shell exposes editor actions to host-owned commands.
                shell.key(EditorKey::Home);
                while shell.key(EditorKey::Delete) == Effect::Redraw {}
                if menu {
                    self.menu();
                } else if let Some(answer) = answer {
                    self.print(&answer);
                    if self.term.keyboard_activity(now) == Activity::Scan {
                        self.print(
                            "Bytes show PTY encoding. The Xiu root editor has no zle keymap.",
                        );
                    }
                }
                return Effect::Redraw;
            }
        }
        if key == EditorKey::Enter {
            self.output.clear();
            self.notice = None;
        }
        shell.key(key)
    }

    pub fn paste(&mut self, shell: &mut Shell, text: &str, now: u64) -> Effect {
        use xiu_core::shell::{MAX_PASTE_CHARS, cut_at_grapheme, split_lines};
        if self.exclusive(now) {
            return Effect::None;
        }
        if !text.contains(['\n', '\r']) {
            return shell.paste(text);
        }
        // Delegate ordinary pastes whole, including the root editor's size warning.
        let (input, cursor) = shell.input();
        let mut first = split_lines(text);
        let prefix = first.next().unwrap_or("");
        let first_line = format!("{}{}{}", &input[..cursor], prefix, &input[cursor..]);
        let host_command = |line: &str| {
            matches!(line.split_whitespace().next(), Some(KEYMAP | KEYSCAN))
                || line.trim() == "xiu menu"
        };
        if !host_command(&first_line) && !first.any(host_command) {
            self.output.clear();
            self.notice = None;
            return shell.paste(text);
        }
        let mut effect = Effect::None;
        let mut lines = split_lines(cut_at_grapheme(text, MAX_PASTE_CHARS)).peekable();
        while let Some(line) = lines.next() {
            if self.exclusive(now) {
                break;
            }
            if !line.is_empty() {
                self.output.clear();
                let typed = shell.paste(line);
                if typed != Effect::None {
                    effect = typed;
                }
            }
            if lines.peek().is_some() {
                effect = self.editor(shell, EditorKey::Enter, now);
                if effect == Effect::Exit {
                    break;
                }
            }
        }
        effect
    }

    pub fn route(&mut self, shell: &mut Shell, key: &Stroke, now: u64) -> Route {
        self.tick(now);
        if consume_closing_edge(&mut self.closing_key, &key.code, key.pressed, key.repeat) {
            return Route::Taken(Effect::None);
        }
        if !self.page.active() && (!shell.overlay()) {
            return Route::Host;
        }
        if self.page.in_preferences() {
            self.page.input(shell, key, now);
            if !self.page.active() {
                self.term.keyboard_release();
                self.closing_key = Some(key.code.clone());
            }
            return Route::Taken(Effect::Redraw);
        }
        let layout = self.layout(now);
        let exclusive = self.exclusive(now);
        if !exclusive
            && key.pressed
            && !key.mods.is_empty()
            && key.editing_modifiers()
            && shell.edit_key(&key.logical, key.mods.control_key(), key.mods.shift_key())
        {
            return Route::Taken(Effect::Redraw);
        }
        if !exclusive && key.pressed && key.logical == "Tab" && key.mods.is_empty() {
            self.output.clear();
            self.notice = None;
            return Route::Taken(shell.complete());
        }
        // System stays on the original path unless an input owner is inspecting it.
        if !exclusive && layout == Layout::System {
            return Route::Host;
        }
        let resolved = self.term.resolve_key(now, &key.raw());
        let mods = resolved.mods;
        if exclusive {
            let scan = resolved.scan;
            if self.page.active() {
                if self.page.scanning() {
                    self.page.observe(&scan, mods);
                }
                let code = if key.code == "Tab" && key.mods.shift_key() && self.page.scanning() {
                    "BackTab"
                } else {
                    &key.code
                };
                let activate = matches!(code, "Enter" | "NumpadEnter" | "Space" | "Escape");
                if !(key.repeat && activate)
                    && let Some(picked) = self.page.key(code, key.pressed, layout)
                {
                    self.select(now, picked);
                }
            } else {
                let confirming = self.term.keyboard_activity(now) == Activity::Test
                    && key.pressed
                    && !key.repeat
                    && matches!(key.code.as_str(), "Enter" | "NumpadEnter");
                if let Some(line) = self.term.keyboard_event(now, &scan) {
                    self.print(&line);
                }
                if confirming {
                    self.revision += 1;
                }
            }
            if !self.exclusive(now) {
                self.term.keyboard_release();
                self.closing_key = Some(key.code.clone());
            }
            return Route::Taken(Effect::Redraw);
        }
        if !key.pressed {
            return Route::Host;
        }
        match resolved.mapped {
            LayoutResult::System => Route::Host,
            LayoutResult::Dead(_) | LayoutResult::Empty => Route::Taken(Effect::None),
            LayoutResult::Text(s) => {
                if !mods.altgr && key.mods == ModifiersState::CONTROL && s.eq_ignore_ascii_case("v")
                {
                    return Route::Paste;
                }
                if !mods.altgr
                    && (key.mods.control_key() || key.mods.alt_key() || key.mods.super_key())
                {
                    return Route::Taken(Effect::None);
                }
                Route::Taken(self.editor(shell, EditorKey::Text(s), now))
            }
        }
    }
}

/// A draft filling the viewport leaves no room above its prompt. Keep the start
/// of the latest notice visible and show draft rows around the caret below it.
/// A one-row grid shows the notice alone; the editor retains its entire draft.
fn notice_above_draft(mut view: View, notice: &str, (cols, rows): (usize, usize)) -> View {
    let mut top: Vec<_> = xiu_core::text::wrap(notice, cols)
        .rows
        .into_iter()
        .take(rows.saturating_sub(1).max(1))
        .map(|text| ViewRow {
            text,
            kind: LineKind::Output,
        })
        .collect();
    let offset = top.len();
    let visible = (rows - offset).min(view.rows.len());
    let bottom = view.rows.len() - visible;
    let first = view.cursor.map_or(bottom, |c| c.row.min(bottom));
    let span = first..first + visible;
    let row = |r: usize| span.contains(&r).then(|| offset + (r - first));
    view.cursor = view.cursor.and_then(|c| {
        Some(xiu_core::shell::Cursor {
            row: row(c.row)?,
            ..c
        })
    });
    view.underlines.retain_mut(|u| {
        if let Some(at) = row(u.row) {
            u.row = at;
            true
        } else {
            false
        }
    });
    top.extend(view.rows.drain(span));
    view.rows = top;
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiu_core::shell::ShellInfo;

    #[test]
    fn window_controls_take_keys_only_while_they_have_the_focus() {
        use xiu_core::controls::{Focus, Layout, Symbol};
        let press = |name: &str, mods| Stroke {
            mods,
            ..stroke(name, name)
        };
        let ring: Vec<_> = Layout::stops().collect();
        let none = ModifiersState::empty();
        let chord = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let mut focus = Focus::default();
        // The terminal's own keys, plain F6 among them, pass by.
        for key in ["Tab", "Enter", "Escape", "a", "F6"] {
            assert_eq!(press(key, none).control_key(&ring, &mut focus), None);
        }
        let circle = Some(Stop::Control(Symbol::Circle));
        for (key, mods, pressed, left) in [
            ("F6", chord, Some(None), circle),
            ("Enter", none, Some(circle), circle),
            ("a", none, Some(None), circle),
            ("Escape", none, Some(None), None),
            ("Enter", none, None, None),
        ] {
            assert_eq!(press(key, mods).control_key(&ring, &mut focus), pressed);
            assert_eq!(focus.current(), left, "{key}");
        }
        // The key of a symbol is not the row's, which keeps the keys. Held with Shift it is one
        // of the others, which do nothing there.
        focus.enter();
        for key in ["F13", "F14", "F15", "F16"] {
            assert_eq!(press(key, none).control_key(&ring, &mut focus), None);
            let shifted = press(key, ModifiersState::SHIFT);
            assert_eq!(shifted.control_key(&ring, &mut focus), Some(None));
            assert_eq!(focus.current(), circle, "{key}");
        }
        assert_eq!(
            press("F12", none).control_key(&ring, &mut focus),
            Some(None)
        );
        focus = Focus::default();
        // An open field gives only Tab away.
        let ring = [circle, None];
        assert_eq!(press("a", none).control_key(&ring, &mut focus), None);
        assert_eq!(
            press("Tab", none).control_key(&ring, &mut focus),
            Some(None)
        );
        assert_eq!(focus.current(), circle);
    }

    #[test]
    fn menu_help_lists_every_builtin_and_both_keyboard_matchers_in_order() {
        use xiu_core::grid::CellSize;
        use xiu_core::menu::{self, MenuKey};
        let mut help = help_menu();
        let typed = xiu_core::shell::help_lines();
        assert_eq!(help.title_lines[1..], typed[..]);
        assert!(
            help.title_lines
                .iter()
                .any(|line| line == "scene       puts turned text flat again")
        );
        assert_eq!(
            help.title_lines.len(),
            xiu_core::shell::commands().len() + 3
        );
        let tail = help.title_lines.len() - 2;
        for (row, kw) in help.title_lines[tail..].iter().zip([KEYMAP, KEYSCAN]) {
            assert_eq!(row.split_whitespace().next(), Some(kw));
            assert!(Keyboard::default().term.keyboard_command(0, kw).is_some());
        }
        let layout = |m: &menu::Menu| {
            menu::layout(
                m,
                (320, 130),
                CellSize {
                    width: 8,
                    height: 16,
                },
                1.,
                menu::Anchor::Center,
                |_| 1,
            )
        };
        let first = |line: &str| line.split_whitespace().next().unwrap().to_owned();
        assert_eq!(first(&layout(&help).title_text[1]), first(&typed[0]));
        menu::key(&mut help, MenuKey::Down);
        assert_eq!(first(&layout(&help).title_text[1]), first(&typed[1]));
        menu::key(&mut help, MenuKey::End);
        assert!(layout(&help).title_text[1].starts_with(KEYSCAN));
    }

    fn root() -> Shell {
        let mut shell = Shell::new(ShellInfo {
            version: "test".into(),
            renderer: "test".into(),
            adapter: String::new(),
            account: "test".into(),
        });
        shell.set_overlay(true);
        shell
    }

    fn stroke(code: &str, text: &str) -> Stroke {
        Stroke {
            unshifted: None,
            code: code.into(),
            scan: Some(0x15),
            logical: text.into(),
            text: Some(text.into()),
            pressed: true,
            repeat: false,
            mods: ModifiersState::empty(),
            altgr: false,
            caps: false,
            numlock: None,
        }
    }

    fn screen(kb: &mut Keyboard, shell: &Shell, now: u64) -> String {
        kb.view(shell, now)
            .rows
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn tab_completes_a_command_only_at_the_prompt() {
        let mut kb = Keyboard::default();
        let mut shell = root();
        shell.key(EditorKey::Text("keymap set ger".into()));
        let tab = stroke("Tab", "Tab");
        assert!(matches!(
            kb.route(&mut shell, &tab, 0),
            Route::Taken(Effect::Redraw)
        ));
        assert_eq!(shell.input().0, "keymap set german ");
        kb.menu();
        kb.route(&mut shell, &tab, 1);
        assert_eq!(shell.input().0, "keymap set german ");
    }

    #[test]
    fn scanner_and_picker_share_the_prompt_layout_and_inspect_both_edges() {
        let mut kb = Keyboard::default();
        let mut shell = root();
        shell.resize(240, 24);
        kb.paste(&mut shell, "keymap set german\r\nkeyscan\r\n", 0);
        let mut key = stroke("KeyY", "y");
        kb.route(&mut shell, &key, 1);
        key.pressed = false;
        kb.route(&mut shell, &key, 2);
        let transcript = screen(&mut kb, &shell, 2);
        assert!(transcript.lines().any(|s| s.contains("press physical=KeyY")
            && s.contains("scancode=0x15")
            && s.contains("hex=7a")));
        assert!(
            transcript
                .lines()
                .any(|s| s.contains("release physical=KeyY")
                    && s.contains("result=\"z\"")
                    && s.contains("bytes=\"\""))
        );
        assert_eq!(shell.input().0, "");
        for now in 3..5 {
            kb.route(&mut shell, &stroke("KeyQ", "q"), now);
        }
        assert!(!kb.exclusive(5));
        let mut held_q = stroke("KeyQ", "q");
        held_q.repeat = true;
        assert!(matches!(
            kb.route(&mut shell, &held_q, 5),
            Route::Taken(Effect::None)
        ));
        assert_eq!(shell.input().0, "");
        key.pressed = true;
        kb.route(&mut shell, &key, 6);
        assert_eq!(shell.input().0, "z");
        assert!(screen(&mut kb, &shell, 6).contains("Scan ended."));
        kb.menu();
        kb.route(&mut shell, &stroke("Enter", "Enter"), 7);
        kb.route(&mut shell, &stroke("ArrowRight", "ArrowRight"), 8);
        assert_eq!(kb.saved(), Layout::French);
        kb.dismiss();
        assert_eq!(shell.input().0, "z");
    }

    #[test]
    fn system_resumes_the_original_editor_path_including_ime_text_and_shortcuts() {
        let mut kb = Keyboard::default();
        let mut actual = root();
        let mut reference = root();
        kb.paste(
            &mut actual,
            "keymap set us-international\nkeymap set system\n",
            0,
        );
        for (code, logical, typed, mods) in [
            ("KeyY", "z", "z", ModifiersState::empty()),
            ("KeyA", "a", "å", ModifiersState::empty()),
            ("KeyE", "e", "e\u{301}", ModifiersState::empty()),
            (
                "KeyQ",
                "@",
                "@",
                ModifiersState::CONTROL | ModifiersState::ALT,
            ),
            ("KeyC", "c", "c", ModifiersState::CONTROL),
        ] {
            let mut raw = stroke(code, typed);
            raw.logical = logical.into();
            raw.mods = mods;
            assert!(matches!(kb.route(&mut actual, &raw, 1), Route::Host));
            let old = crate::input::shell_key(&Key::Character(logical.into()), Some(typed), mods);
            if let Some(old) = old {
                kb.editor(&mut actual, old.clone(), 1);
                reference.key(old);
            }
        }
        assert_eq!(actual.input().0.as_bytes(), reference.input().0.as_bytes());
    }

    #[test]
    fn trial_timeout_and_focus_loss_restore_input_without_typing_into_the_draft() {
        let mut kb = Keyboard::default();
        let mut shell = root();
        kb.paste(&mut shell, "keymap test french\n", 1);
        assert_eq!(kb.layout(2), Layout::French);
        assert!(kb.tick(kb.deadline().unwrap()));
        assert_eq!(kb.saved(), Layout::System);
        assert!(screen(&mut kb, &shell, 20_000).contains("timeout"));
        kb.paste(&mut shell, "keymap test german\n", 20_001);
        kb.route(&mut shell, &stroke("Enter", "Enter"), 20_002);
        assert_eq!(kb.saved(), Layout::German);
        kb.paste(&mut shell, "keyscan\n", 20_003);
        kb.dismiss();
        assert!(!kb.exclusive(20_004));
        assert_eq!(shell.input().0, "");
    }

    #[test]
    fn switching_then_hiding_and_showing_moves_one_owner_and_its_saved_layout() {
        let mut kb = Keyboard::default();
        let mut tab = Term::new(Config::default());
        kb.term.keyboard_restore(Layout::German);
        let key = stroke("KeyY", "y");
        assert_eq!(kb.term.pty_key(0, &key.raw()), b"z");
        assert!(tab.pty_key(0, &key.raw()).is_empty());
        assert!(kb.transfer_owner(&mut tab, true));
        assert!(kb.term.pty_key(1, &key.raw()).is_empty());
        assert_eq!(tab.pty_key(1, &key.raw()), b"z");
        tab.keyboard_command(2, "keymap set french");
        tab.keyboard_command(2, "keyscan");
        assert!(!kb.transfer_owner(&mut tab, true));
        assert_eq!(tab.keyboard_activity(2), Activity::Scan);
        assert!(kb.transfer_owner(&mut tab, false));
        assert_eq!(tab.keyboard_activity(3), Activity::Idle);
        assert!(tab.pty_key(3, &key.raw()).is_empty());
        assert_eq!(kb.saved(), Layout::French);
        assert_eq!(kb.term.pty_key(3, &key.raw()), b"y");
        kb.transfer_owner(&mut tab, true);
        assert!(kb.term.pty_key(4, &key.raw()).is_empty());
        assert_eq!(tab.pty_key(4, &key.raw()), b"y");
    }

    #[test]
    fn win32_negotiation_stays_with_the_profiled_term_while_ownership_moves() {
        let mut kb = Keyboard::default();
        let mut first = Term::new(Config {
            kind: xiu_term::TabKind::ConptyInbox,
            ..Default::default()
        });
        let mut second = Term::new(Config {
            kind: xiu_term::TabKind::ConptyInbox,
            ..Default::default()
        });
        first.advance(b"\x1b[?9001h");
        first.keyboard_restore(Layout::German);
        let y = stroke("KeyY", "y");
        let release = RawKey {
            pressed: false,
            ..y.raw()
        };
        assert!(kb.transfer_session(&mut first, true, true));
        assert_eq!(first.pty_key(0, &y.raw()), b"\x1b[90;21;122;1;0;1_");
        assert!(kb.transfer_session(&mut first, false, true));
        for capture in ["keyscan", "keymap test french"] {
            assert!(kb.transfer_session(&mut first, true, true));
            assert!(first.pty_key(1, &release).is_empty());
            assert_eq!(first.pty_key(1, &y.raw()), b"\x1b[90;21;122;1;0;1_");
            first.keyboard_command(1, capture);
            assert_ne!(first.keyboard_activity(1), Activity::Idle);
            assert!(kb.transfer_session(&mut first, false, true));
            assert_eq!(first.keyboard_activity(2), Activity::Idle);
            assert!(first.pty_key(2, &y.raw()).is_empty());
            assert_eq!(kb.term.pty_key(2, &y.raw()), b"y");
            assert!(kb.transfer_session(&mut second, true, true));
            assert!(second.pty_key(3, &release).is_empty());
            assert_eq!(second.pty_key(3, &y.raw()), b"y");
            assert!(kb.term.pty_key(3, &y.raw()).is_empty());
            assert!(kb.transfer_session(&mut second, false, true));
        }
    }

    #[test]
    fn focus_loss_drops_shift_and_control_before_the_next_german_key() {
        for (mut mods, code, text) in [
            (ModifiersState::SHIFT, "Digit2", "2"),
            (ModifiersState::CONTROL, "KeyE", "e"),
        ] {
            let mut kb = Keyboard::default();
            let mut shell = root();
            kb.term.keyboard_restore(Layout::German);
            kb.right_alt = true;
            kb.os_altgr = true;
            kb.focus_lost(&mut mods);
            assert!(!kb.right_alt && !kb.os_altgr);
            let mut key = stroke(code, text);
            key.mods = mods; // No ModifiersChanged after regaining focus.
            kb.route(&mut shell, &key, 1);
            assert_eq!(shell.input().0, text);
        }
    }

    #[test]
    fn unknown_caps_after_focus_loss_leaves_digit2_unshifted() {
        let mut kb = Keyboard {
            caps: Some(true),
            ..Keyboard::default()
        };
        let mut mods = ModifiersState::empty();
        kb.focus_lost(&mut mods);
        assert_eq!(kb.caps, None);
        let mut key = stroke("Digit2", "2");
        key.caps = kb.caps.unwrap_or(false);
        kb.term.keyboard_restore(Layout::German);
        assert_eq!(kb.term.pty_key(0, &key.raw()), b"2");
    }

    #[test]
    fn focus_loss_keeps_the_keyboard_page_and_releases_its_capture() {
        let mut kb = Keyboard::default();
        kb.menu();
        kb.term.keyboard_command(0, "keyscan");
        assert!(kb.page.active());
        assert_eq!(kb.term.keyboard_activity(0), Activity::Scan);
        kb.focus_lost(&mut ModifiersState::empty());
        assert!(kb.page.active());
        assert_eq!(kb.term.keyboard_activity(1), Activity::Idle);
    }

    #[test]
    fn root_notices_survive_focus_loss_and_menu_until_root_enter() {
        let mut kb = Keyboard::default();
        let mut shell = root();
        shell.resize(120, 16);
        kb.root_notice(&["paste waiting for room".into()]);
        kb.focus_lost(&mut ModifiersState::empty());
        kb.menu();
        kb.menu();
        kb.editor(&mut shell, EditorKey::Text("help".into()), 2);
        assert!(screen(&mut kb, &shell, 2).contains("paste waiting for room"));
        kb.editor(&mut shell, EditorKey::Enter, 3);
        assert!(!screen(&mut kb, &shell, 3).contains("paste waiting for room"));
        let lines: Vec<_> = (0..65).map(|n| n.to_string()).collect();
        kb.root_notice(&lines);
        assert_eq!(kb.root_notices.len(), 64);
        assert_eq!(kb.root_notices.front(), Some(&"1".to_owned()));
    }

    #[test]
    fn a_notice_stays_visible_above_a_full_draft_and_in_a_one_row_window() {
        let mut kb = Keyboard::default();
        let mut shell = root();
        shell.resize(8, 3);
        let draft = "0123456789abcdefghijklmnopqrstuvwxyz";
        shell.key(EditorKey::Text(draft.into()));
        shell.key(EditorKey::Left);
        shell.set_preedit("x");
        let before = shell.view();
        let caret = before.cursor.unwrap();
        kb.root_notice(&["older".into(), "close".into()]);

        let view = kb.view(&shell, 0);
        assert_eq!(view.rows[0].text, "close");
        assert_eq!(view.rows.len(), 3);
        let after = view.cursor.unwrap();
        assert!(after.row > 0);
        assert_eq!(after.col, caret.col);
        assert_eq!(view.rows[after.row], before.rows[caret.row]);
        assert!(!view.underlines.is_empty());
        assert!(view.underlines.iter().all(|u| u.row > 0 && u.row < 3));

        shell.resize(8, 1);
        let view = kb.view(&shell, 0);
        assert_eq!(view.rows.len(), 1);
        assert_eq!(view.rows[0].text, "close");
        assert!(view.cursor.is_none());
        assert!(view.underlines.is_empty());
        assert_eq!(shell.input(), (draft, draft.len() - 1));
    }
}
