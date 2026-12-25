//! Plain-text transfers initiated by the native window. On X11 the owner
//! must stay alive after setting the text to serve other applications.
use super::{KeyContext, Stroke, TabKey, Xiu, viewer};
use crate::tab::TabState;
use xiu_term::select::{MarkMove, Point, SelKind};

/// Keyboard mark mode: a mark walks the terminal's cells and history, Shift extends a selection
/// from it, Alt toggles a block.
#[derive(Clone, Copy, Debug)]
pub(super) struct Mark {
    at: Point,
    block: bool,
}

impl Mark {
    fn kind(&self) -> SelKind {
        if self.block {
            SelKind::Block
        } else {
            SelKind::Chars
        }
    }

    /// Shows the mark as a one-cell selection, or extends the selection to it.
    fn show(&self, s: &mut TabState, extend: bool) {
        let anchor = s.term.selection().filter(|_| extend).map(|sel| sel.anchor);
        s.term.select_start(anchor.unwrap_or(self.at), self.kind());
        s.term.select_extend(self.at);
        // Keep the mark in view; output does not move a held view.
        if !s.term.alt_screen() {
            let rows = s.term.rows() as u64;
            let live = s.term.line_of(0, 0);
            let mut top = s.scroll.hold.or(s.scroll.anchor).unwrap_or(live);
            if self.at.line < top {
                top = self.at.line;
            } else if self.at.line >= top + rows {
                top = self.at.line + 1 - rows;
            }
            s.scroll.hold = Some(top);
            s.scroll.clamp(&s.term);
        }
    }
}

#[derive(Default)]
pub(super) struct Clipboard {
    native: Option<arboard::Clipboard>,
    #[cfg(test)]
    pub(super) writes: Option<Vec<String>>,
    #[cfg(test)]
    pub(super) primary: Option<String>,
    /// Test failure switch: the next this-many writes fail as if the
    /// clipboard could not be opened or written.
    #[cfg(test)]
    pub(super) failures: usize,
    #[cfg(test)]
    pub(super) attempts: usize,
    /// Test failure switch: the next this-many clipboard reads fail.
    #[cfg(test)]
    pub(super) read_failures: usize,
    #[cfg(test)]
    pub(super) read_attempts: usize,
}

/// Line endings for copied text: CRLF on Windows, LF elsewhere. The target
/// is a parameter so both forms are tested on any host.
pub(super) fn line_endings(text: &str, windows: bool) -> String {
    if windows {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

/// A clipboard that is empty or holds a picture has no text; that is no
/// refusal, so nobody is told to try again.
fn text_or_none(read: Result<String, arboard::Error>) -> Result<Option<String>, ()> {
    match read {
        Ok(text) => Ok(Some(text)),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(_) => Err(()),
    }
}

impl Clipboard {
    fn native(&mut self) -> Result<&mut arboard::Clipboard, arboard::Error> {
        if self.native.is_none() {
            self.native = Some(arboard::Clipboard::new()?);
        }
        Ok(self.native.as_mut().unwrap())
    }

    pub(super) fn text(&mut self) -> Option<String> {
        self.take_text().ok().flatten()
    }

    fn take_text(&mut self) -> Result<Option<String>, ()> {
        #[cfg(test)]
        if let Some(writes) = &self.writes {
            self.read_attempts += 1;
            if self.read_failures > 0 {
                self.read_failures -= 1;
                return Err(());
            }
            return Ok(writes.last().cloned());
        }
        let read = text_or_none(self.native().and_then(arboard::Clipboard::get_text));
        if read.is_err() {
            log::info!("term.cap: nothing pasted");
            self.native = None;
        }
        read
    }

    /// One retry after a refused read (busy or lost clipboard).
    pub(super) fn take_text_retrying(&mut self) -> Result<Option<String>, ()> {
        self.take_text().or_else(|_| self.take_text())
    }

    pub(super) fn set(&mut self, text: String) -> bool {
        #[cfg(test)]
        if let Some(writes) = &mut self.writes {
            self.attempts += 1;
            if self.failures > 0 {
                self.failures -= 1;
                return false;
            }
            writes.push(text);
            return true;
        }
        if self.native().and_then(|c| c.set_text(text)).is_err() {
            log::info!("term.cap: nothing copied");
            // A busy or lost clipboard is reopened on the next attempt.
            self.native = None;
            return false;
        }
        true
    }

    /// One retry after a failed write (busy Windows clipboard, no display).
    pub(super) fn set_retrying(&mut self, text: String) -> bool {
        self.set(text.clone()) || self.set(text)
    }

    /// Text that was selected, where the system has a clipboard of its own for that.
    #[cfg(feature = "page")]
    pub(super) fn publish(&mut self, text: String) {
        if self.has_primary() {
            self.publish_primary(text);
        }
    }

    fn has_primary(&self) -> bool {
        #[cfg(test)]
        return self.primary.is_some();
        #[cfg(not(test))]
        cfg!(target_os = "linux")
    }

    fn publish_primary(&mut self, text: String) {
        #[cfg(test)]
        {
            self.primary = Some(text);
        }
        #[cfg(all(target_os = "linux", not(test)))]
        {
            use arboard::{LinuxClipboardKind, SetExtLinux};
            let result = self.native().and_then(|clipboard| {
                clipboard
                    .set()
                    .clipboard(LinuxClipboardKind::Primary)
                    .text(text)
            });
            if result.is_err() {
                log::info!("term.cap: primary selection not set");
            }
        }
        #[cfg(not(any(test, target_os = "linux")))]
        let _ = text;
    }

    pub(super) fn read_primary(&mut self) -> Option<String> {
        #[cfg(test)]
        return self.primary.clone();
        #[cfg(all(target_os = "linux", not(test)))]
        {
            use arboard::{GetExtLinux, LinuxClipboardKind};
            self.native()
                .ok()?
                .get()
                .clipboard(LinuxClipboardKind::Primary)
                .text()
                .ok()
        }
        #[cfg(not(any(test, target_os = "linux")))]
        None
    }
}

impl<P> Xiu<P> {
    /// Publish a completed selection only. A plain click must not overwrite
    /// the owner's previous PRIMARY, and dragging must not recopy on every move.
    pub(super) fn publish_selection(&mut self) {
        if self.clipboard.has_primary()
            && let Some(tab) = self.surfaces.tabs.as_ref()
            && let Some(text) = tab.state.with(|s| s.term.selection_text())
            && !text.is_empty()
        {
            self.clipboard.publish_primary(text);
        }
    }

    pub(super) fn copy_selection(&mut self) {
        let Some(tab) = self.surfaces.tabs.as_ref() else {
            return;
        };
        // Take an owned snapshot before doing any OS work. Output may have
        // invalidated the selection since Ctrl+C was classified.
        let selected = tab.state.with(|s| s.term.selection_text());
        let unopened = || tab.unopened().map(str::to_owned);
        // The selection is left in place so a failed copy can be repeated.
        if let Some(text) = selected.filter(|s| !s.is_empty()).or_else(unopened) {
            let text = line_endings(&text, cfg!(windows));
            self.leave_mark();
            if !self.clipboard.set_retrying(text) {
                let now = self.started.elapsed().as_millis() as u64;
                if let Some(tab) = self.surfaces.tabs.as_mut() {
                    tab.viewer_notice(now, "Copy failed: clipboard unavailable, try again".into());
                }
            }
        }
    }
}

impl<P> Xiu<P> {
    /// While the mark is up, keys go to it, except the tab and window chords.
    pub(super) fn mark_route(&self, route: TabKey, ctx: KeyContext) -> TabKey {
        if self.surfaces.mark.is_some()
            && self.surfaces.owner().is_none()
            && ctx.shown
            && ctx.tab_front
            && !ctx.page
            && !ctx.exclusive
            && !matches!(
                route,
                TabKey::Switch
                    | TabKey::Select(_)
                    | TabKey::Console
                    | TabKey::Commands
                    | TabKey::NewTab
                    | TabKey::Toggle
                    | TabKey::Close
                    | TabKey::ResetScene
                    | TabKey::Copy
                    | TabKey::Menu
                    | TabKey::Control(_)
            )
        {
            TabKey::Mark
        } else {
            route
        }
    }

    /// The address under the mark, as under the mouse.
    pub(super) fn marked_link(&self) -> Option<viewer::Target> {
        let mark = self.surfaces.mark?;
        let tab = self.surfaces.tabs.as_ref()?;
        tab.state.with(|s| viewer::Target::at(&s.term, mark.at))
    }

    pub(super) fn leave_mark(&mut self) {
        if self.surfaces.mark.take().is_some()
            && let Some(tab) = self.surfaces.tabs.as_ref()
        {
            tab.state.with(|s| s.scroll.hold = None);
        }
    }

    pub(super) fn start_mark(&mut self) {
        let Some(tab) = self.surfaces.tabs.as_ref() else {
            return;
        };
        let at = tab.state.with(|s| {
            s.scroll.hold = Some(s.scroll.anchor.unwrap_or(s.term.line_of(0, 0)));
            let mark = Mark {
                at: s.term.mark_start(),
                block: false,
            };
            mark.show(s, false);
            mark
        });
        self.surfaces.mark = Some(at);
    }

    pub(super) fn mark_key(&mut self, key: &Stroke) {
        if !key.pressed {
            return;
        }
        let Some(tab) = self.surfaces.tabs.as_ref() else {
            return;
        };
        let Some(mut mark) = self.surfaces.mark else {
            if !key.repeat {
                self.start_mark();
            }
            return;
        };
        let word = key.mods.control_key();
        let shift = key.mods.shift_key();
        let step = match key.logical.as_str() {
            "Escape" => {
                tab.state.with(|s| s.term.clear_selection());
                self.leave_mark();
                return;
            }
            "Enter" => {
                self.copy_selection();
                self.leave_mark();
                return;
            }
            "Alt" if !key.repeat => {
                mark.block = !mark.block;
                tab.state.with(|s| mark.show(s, true));
                self.surfaces.mark = Some(mark);
                return;
            }
            "ArrowLeft" if word => MarkMove::WordLeft,
            "ArrowRight" if word => MarkMove::WordRight,
            "ArrowLeft" => MarkMove::Left,
            "ArrowRight" => MarkMove::Right,
            "ArrowUp" => MarkMove::Up,
            "ArrowDown" => MarkMove::Down,
            "Home" => MarkMove::Home,
            "End" => MarkMove::End,
            "PageUp" => MarkMove::PageUp,
            "PageDown" => MarkMove::PageDown,
            // Every other key stays out of the program.
            _ => return,
        };
        tab.state.with(|s| {
            mark.at = s.term.mark_move(mark.at, step);
            mark.show(s, shift);
        });
        self.surfaces.mark = Some(mark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::TabKey;
    use crate::tab::Tab;
    use crate::tab::tests::Harness;
    use crate::window::tests::{recv, stroke, ui};
    use winit::keyboard::ModifiersState;
    use xiu_pty::lifecycle::Kind;
    use xiu_term::select::{Point, SelKind};

    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const BOTH: ModifiersState = CTRL.union(ModifiersState::SHIFT);

    #[test]
    fn a_clipboard_without_text_is_no_refusal() {
        use arboard::Error;
        assert_eq!(text_or_none(Ok("a".into())), Ok(Some("a".into())));
        assert_eq!(text_or_none(Err(Error::ContentNotAvailable)), Ok(None));
        assert_eq!(text_or_none(Err(Error::ClipboardOccupied)), Err(()));
    }

    /// The copied text in this host's line endings.
    const COPIED: &str = if cfg!(windows) {
        "e\u{301}語\r\nxy"
    } else {
        "e\u{301}語\nxy"
    };

    fn selected(tab: Tab) -> Xiu<()> {
        let mut x = ui(tab);
        x.clipboard.writes = Some(Vec::new());
        x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
            s.term.advance("!e\u{301}語\r\nxy!".as_bytes());
            s.term.advance("\r\n".repeat(s.term.rows() - 1).as_bytes());
            assert!(!s.term.scrollback().is_empty());
            let line = s.term.first_line();
            s.term.select_start(Point { line, col: 1 }, SelKind::Chars);
            s.term.select_extend(Point {
                line: line + 1,
                col: 1,
            });
        });
        x
    }

    #[test]
    fn copy_chords_write_plain_history_once_and_retain_their_release() {
        // The OS supplies ActiveEventLoop and KeyEvent. Pin that final arm
        // here, then drive its input classifier and action without a window.
        assert!(include_str!("../window.rs").contains("TabKey::Copy => self.copy_selection()"));
        for (code, logical, mods) in [("KeyC", "C", BOTH), ("Insert", "Insert", CTRL)] {
            let h = Harness::new(Kind::Linux);
            let mut x = selected(h.tab);
            let mut key = stroke(code, logical);
            key.mods = mods;
            assert_eq!(x.route_stroke(&key, false, false), TabKey::Copy);
            x.copy_selection();
            assert_eq!(x.clipboard.text().as_deref(), Some(COPIED));
            x.surfaces
                .tabs
                .as_ref()
                .unwrap()
                .state
                .with(|s| s.term.clear_selection());
            key.mods = ModifiersState::empty();
            key.repeat = true;
            assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
            key.repeat = false;
            key.pressed = false;
            assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
            key.mods = mods;
            key.pressed = true;
            assert_eq!(x.route_stroke(&key, false, false), TabKey::Copy);
            x.copy_selection();
            x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
                let line = s.term.last_line();
                s.term.select_start(Point { line, col: 0 }, SelKind::Chars);
            });
            x.copy_selection();
            assert_eq!(x.clipboard.writes.unwrap().len(), 1);
        }
    }

    #[test]
    fn ctrl_c_without_selection_reaches_the_program_on_every_platform() {
        let h = Harness::new(Kind::Linux);
        let mut x = selected(h.tab);
        let mut key = stroke("KeyC", "c");
        key.mods = CTRL;
        let selected = x.route_stroke(&key, false, false);
        if cfg!(windows) {
            assert_eq!(selected, TabKey::Copy);
            x.copy_selection();
            assert_eq!(x.clipboard.text().as_deref(), Some(COPIED));
        } else {
            assert_eq!(selected, TabKey::Program);
        }
        x.surfaces
            .tabs
            .as_ref()
            .unwrap()
            .state
            .with(|s| s.term.clear_selection());
        key.pressed = false;
        x.route_stroke(&key, false, false);
        key.pressed = true;
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Program);
        x.program_stroke(0, &key);
        assert_eq!(recv(&h.writes), [3]);
    }

    #[test]
    fn a_widget_exclusive_keys_and_root_have_priority_over_copy() {
        let h = Harness::new(Kind::Linux);
        let mut x = selected(h.tab);
        let mut key = stroke("KeyC", "C");
        key.mods = BOTH;
        assert_eq!(x.route_stroke(&key, true, false), TabKey::Program);
        x.open_menu();
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Widget);
        x.switch_root();
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Root);
        assert!(x.clipboard.writes.unwrap().is_empty());
    }

    #[test]
    fn copied_line_endings_follow_the_target() {
        assert_eq!(line_endings("a\nb\r\nc", true), "a\r\nb\r\nc");
        assert_eq!(line_endings("a\nb", false), "a\nb");
    }

    fn selection_of(x: &Xiu<()>) -> Option<String> {
        x.surfaces
            .tabs
            .as_ref()
            .unwrap()
            .state
            .with(|s| s.term.selection_text())
    }

    #[test]
    fn a_failed_write_is_retried_once_then_succeeds_quietly() {
        let h = Harness::new(Kind::Linux);
        let mut x = selected(h.tab);
        x.clipboard.failures = 1;
        x.copy_selection();
        assert_eq!(x.clipboard.attempts, 2);
        assert_eq!(x.clipboard.text().as_deref(), Some(COPIED));
        assert!(x.surfaces.tabs.as_ref().unwrap().status().is_none());
    }

    #[test]
    fn a_clipboard_that_keeps_failing_shows_a_notice_and_keeps_the_selection() {
        let h = Harness::new(Kind::Linux);
        let mut x = selected(h.tab);
        x.clipboard.failures = 2;
        x.copy_selection();
        assert_eq!(x.clipboard.attempts, 2);
        assert!(x.clipboard.writes.as_ref().unwrap().is_empty());
        let status = x
            .surfaces
            .tabs
            .as_ref()
            .unwrap()
            .status()
            .map(str::to_owned);
        assert!(status.is_some_and(|s| s.contains("Copy failed")));
        assert!(selection_of(&x).is_some_and(|s| !s.is_empty()));
        x.copy_selection();
        assert_eq!(x.clipboard.text().as_deref(), Some(COPIED));
    }

    fn key(x: &mut Xiu<()>, code: &str, logical: &str, mods: ModifiersState) -> TabKey {
        let mut k = stroke(code, logical);
        k.mods = mods;
        let route = x.route_stroke(&k, false, false);
        if route == TabKey::Mark {
            x.mark_key(&k);
        }
        route
    }

    fn marked(text: &str) -> (Harness, Xiu<()>) {
        let mut h = Harness::new(Kind::Linux);
        let tab = std::mem::replace(&mut h.tab, Harness::new(Kind::Linux).tab);
        let mut x = ui(tab);
        x.clipboard.writes = Some(Vec::new());
        x.surfaces
            .tabs
            .as_ref()
            .unwrap()
            .state
            .with(|s| s.term.advance(text.as_bytes()));
        assert_eq!(key(&mut x, "KeyM", "M", BOTH), TabKey::Mark);
        assert!(x.surfaces.mark.is_some());
        (h, x)
    }

    const SHIFT: ModifiersState = ModifiersState::SHIFT;
    const NONE: ModifiersState = ModifiersState::empty();

    #[test]
    fn the_mark_starts_at_the_cursor_shift_extends_and_enter_copies_and_leaves() {
        assert!(include_str!("../window.rs").contains("self.mark_key(&stroke)"));
        let (h, mut x) = marked("ab cd\r\nef");
        assert_eq!(selection_of(&x).as_deref(), Some(""));
        // Keys stay out of the program while the mark is up.
        for (code, logical, mods) in [
            ("KeyX", "x", NONE),
            ("KeyD", "d", CTRL),
            ("Tab", "Tab", NONE),
        ] {
            assert_eq!(key(&mut x, code, logical, mods), TabKey::Mark);
        }
        assert!(h.writes.try_recv().is_err());
        key(&mut x, "ArrowLeft", "ArrowLeft", NONE);
        key(&mut x, "ArrowUp", "ArrowUp", SHIFT);
        key(&mut x, "ArrowLeft", "ArrowLeft", CTRL.union(SHIFT));
        assert_eq!(selection_of(&x).as_deref(), Some("ab cd\nef"));
        assert_eq!(key(&mut x, "Enter", "Enter", NONE), TabKey::Mark);
        let copied = if cfg!(windows) {
            "ab cd\r\nef"
        } else {
            "ab cd\nef"
        };
        assert_eq!(x.clipboard.text().as_deref(), Some(copied));
        assert!(x.surfaces.mark.is_none());
        let mut enter = stroke("Enter", "Enter");
        enter.pressed = false;
        assert_eq!(x.route_stroke(&enter, false, false), TabKey::Consumed);
        assert_eq!(key(&mut x, "KeyX", "x", NONE), TabKey::Program);
    }

    #[test]
    fn escape_leaves_without_copying_and_the_copy_chord_copies_and_leaves() {
        let (_h, mut x) = marked("ab\r\ncd");
        key(&mut x, "ArrowUp", "ArrowUp", SHIFT);
        assert_eq!(key(&mut x, "Escape", "Escape", NONE), TabKey::Mark);
        assert!(x.surfaces.mark.is_none());
        assert!(selection_of(&x).is_none());
        assert!(x.clipboard.writes.as_ref().unwrap().is_empty());
        assert_eq!(key(&mut x, "KeyM", "M", BOTH), TabKey::Mark);
        key(&mut x, "Home", "Home", SHIFT);
        assert_eq!(key(&mut x, "KeyC", "C", BOTH), TabKey::Copy);
        x.copy_selection();
        assert_eq!(x.clipboard.text().as_deref(), Some("cd"));
        assert!(x.surfaces.mark.is_none());
    }

    #[test]
    fn alt_toggles_a_block_selection() {
        let (_h, mut x) = marked("abc\r\ndef\r\nghi");
        key(&mut x, "ArrowLeft", "ArrowLeft", NONE);
        key(&mut x, "ArrowLeft", "ArrowLeft", NONE);
        key(&mut x, "ArrowUp", "ArrowUp", SHIFT);
        key(&mut x, "ArrowUp", "ArrowUp", SHIFT);
        key(&mut x, "ArrowRight", "ArrowRight", SHIFT);
        assert_eq!(selection_of(&x).as_deref(), Some("c\ndef\ngh"));
        key(&mut x, "AltLeft", "Alt", ModifiersState::ALT);
        assert_eq!(selection_of(&x).as_deref(), Some("bc\nef\nhi"));
        key(&mut x, "AltLeft", "Alt", ModifiersState::ALT);
        assert_eq!(selection_of(&x).as_deref(), Some("c\ndef\ngh"));
    }

    #[test]
    fn output_does_not_move_the_view_while_marking() {
        use xiu_pty::session::Feed;
        let (_h, mut x) = marked(&"line\r\n".repeat(40));
        let state = &x.surfaces.tabs.as_ref().unwrap().state;
        let top = state.with(|s| s.term.line_of(0, 0));
        state.with(|s| s.feed(&b"more\r\n".repeat(5), &mut Vec::new()));
        assert_eq!(state.with(|s| s.scroll.anchor), Some(top));
        for _ in 0..3 {
            key(&mut x, "PageUp", "PageUp", NONE);
        }
        let state = &x.surfaces.tabs.as_ref().unwrap().state;
        let held = state.with(|s| s.scroll.anchor.unwrap());
        assert!(held < top);
        state.with(|s| s.feed(&b"more\r\n".repeat(5), &mut Vec::new()));
        assert_eq!(state.with(|s| s.scroll.anchor), Some(held));
        key(&mut x, "Escape", "Escape", NONE);
        let state = &x.surfaces.tabs.as_ref().unwrap().state;
        assert_eq!(state.with(|s| s.scroll.hold), None);
    }
}
