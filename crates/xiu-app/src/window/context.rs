//! Actions owned by the viewer, after program mouse reporting has declined a press.
use super::*;
use std::time::SystemTime;
use xiu_core::menu::{Action, Capability, Identity, MenuItem, Scope};
use xiu_term::ViewerAction;
use xiu_term::select::{Point, SelKind};

fn terminal_menu(
    selected: bool,
    accepts_input: bool,
    link: Option<ViewerAction>,
    times: bool,
    clipboard: bool,
    window: Menu,
) -> Menu {
    let item = |id, label: &'static str, action| MenuItem::new(id, label, Scope::Tab, action);
    let mut copy = item("xiu.copy", "Copy", Action::Copy);
    if !selected {
        copy.enabled = Err("no selection");
    }
    let mut paste = item("xiu.paste", "Paste", Action::Paste);
    paste.capability = Some(Capability::SendInput);
    if !accepts_input {
        paste.enabled = Err("session ended");
    }
    let mut find = item("xiu.find", "Find    Ctrl+Shift+F", Action::Find);
    find.spoken.name = Some("Find".into());
    find.spoken.shortcut = Some("Ctrl+Shift+F");
    let mut items = vec![
        copy,
        paste,
        item("xiu.select.all", "Select all", Action::SelectAll),
        find,
    ];
    match link {
        Some(ViewerAction::Open(_)) => items.push(item("xiu.open", "Open link", Action::OpenLink)),
        Some(ViewerAction::Reveal(_)) => {
            items.push(item("xiu.reveal", "Reveal in folder", Action::RevealLink))
        }
        _ => {}
    }
    items.push(
        item(
            "xiu.times",
            if times {
                "Hide row times"
            } else {
                "Show row times"
            },
            Action::ToggleTimes,
        )
        .switches("Row times", times),
    );
    if accepts_input {
        items.push(
            item(
                "xiu.osc52",
                if clipboard {
                    "Block OSC 52 clipboard writes"
                } else {
                    "Allow OSC 52 clipboard writes"
                },
                Action::ToggleClipboard,
            )
            .switches("OSC 52 clipboard writes", clipboard),
        );
    }
    items.push(item("xiu.clear", "Clear", Action::Clear));
    let mut leads = MenuItem::new("xiu.menu", "Menu", Scope::Window, Action::Submenu);
    leads.children = window.items;
    items.push(leads);
    // Enter without navigation must never paste or grant permission.
    Menu::new(
        Identity::Menu,
        Vec::new(),
        items,
        if selected { 0 } else { 2 },
    )
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// The menu without the mouse, with the link under the mark when there is one.
    pub(super) fn key_menu(&mut self, now: u64) {
        let scale = self.pointer.layout().scale;
        self.terminal_menu(now, (48. * scale, 72. * scale), self.marked_link());
    }

    /// The menu of a block in the row, at the row's edge: it opens away from the row.
    pub(super) fn open_tab_menu(&mut self, id: u64) {
        let lines = match id {
            CONSOLE => {
                let console = self.surfaces.tabs.console_info();
                vec!["Console".into(), console.state.into(), console.url]
            }
            _ => match self.surfaces.tab_lines(id) {
                Some(lines) => lines,
                None => return,
            },
        };
        let Some(block) = self.widget_pointer.bars.button(id) else {
            return;
        };
        let mut menu = menu::tab_menu(id, lines);
        let telnet = self.surfaces.get_mut(id).and_then(|tab| tab.telnet_menu());
        // Before the row for a new tab, which is not about this one.
        let at = menu.items.len().min(2);
        let slot = self.surfaces.tabs.by_id_mut(id);
        let files = slot.and_then(|slot| slot.files_menu());
        menu.items.splice(at..at, telnet.into_iter().chain(files));
        menu.above = self
            .shell
            .as_ref()
            .is_none_or(|shell| shell.row_at() == controls::RowAt::Bottom);
        let edge = if menu.above { 0 } else { block.height };
        menu.at = Some((block.x, block.y + edge));
        self.cancel_pointer();
        self.cancel_composition();
        self.surfaces.menu = Some(menu);
        self.widget_pointer.layout = None;
        self.follow_overlay();
    }

    /// The row has moved from under the menu of one of its blocks.
    pub(super) fn close_tab_menu(&mut self) {
        let of_tab = |menu: &mut Menu| menu.of_tab.is_some();
        if self.surfaces.menu.take_if(of_tab).is_some() {
            self.widget_pointer.layout = None;
        }
    }

    pub(super) fn tab_choice(&mut self, id: u64, choice: Action) {
        self.pointer.focus = controls::Focus::default();
        match choice {
            Action::Root => self.choose(ROOT),
            Action::NewTab => self.new_tab(true, &tabs::Launchers::native()),
            Action::RenameTab => self.ask_name(id),
            Action::CloseTab => self.close_child(id),
            Action::Telnet(ask) => {
                let now = self.started.elapsed().as_millis() as u64;
                if let Some(tab) = self.surfaces.get_mut(id) {
                    tab.telnet_ask(now, ask);
                }
            }
            Action::FilesThere => self.open_files_there(id, &tabs::Launchers::native()),
            _ => {}
        }
    }

    pub(super) fn terminal_menu(&mut self, now: u64, at: (f64, f64), link: Option<viewer::Target>) {
        let Some(tab) = self.surfaces.tabs.as_ref() else {
            return;
        };
        let (selected, exclusive) = tab.state.with(|s| {
            (
                s.term.selection().is_some(),
                s.term.keyboard_activity(now) != Activity::Idle,
            )
        });
        let action = link.as_ref().and_then(|link| tab.link_action(&link.uri));
        let mut menu = terminal_menu(
            selected,
            tab.accepts_input(),
            action,
            self.surfaces.times.is_some(),
            tab.osc52(),
            self.window_menu(),
        );
        // Before the row that leads to the window's menu.
        let last = menu.items.len() - 1;
        let files = self.surfaces.tabs.current().and_then(|s| s.files_menu());
        let own = tab.telnet_menu().into_iter().chain(files);
        menu.items.splice(last..last, own);
        menu::mark_frames(&mut menu.items, self.surfaces.frames.is_some());
        menu.at = Some((at.0 as u32, at.1 as u32));
        if exclusive && let Some(row) = menu.items.iter_mut().find(|i| i.action == Action::Find) {
            row.enabled = Err("keyboard in use");
        }
        self.menu_link = link;
        self.surfaces.menu = Some(menu);
        self.widget_pointer.layout = None;
        self.follow_overlay();
    }

    pub(super) fn local_action(&mut self, now: u64, action: xiu_command::LocalAction) {
        use xiu_command::LocalAction::*;
        if !self.focused || self.surfaces.owner().is_some() {
            return;
        }
        match action {
            Preferences => self.open_preferences(),
            Keyboard => {
                self.keyboard.page.open_keyboard();
                self.transfer_owner();
            }
            NewTab => self.new_tab(true, &tabs::Launchers::native()),
            Terminal(n, action) => {
                if let Err(reason) = self.terminal_command(now, n, action) {
                    self.surfaces.message = Some(reason.into());
                }
            }
        }
    }

    fn terminal_command(
        &mut self,
        now: u64,
        n: usize,
        action: xiu_command::TerminalAction,
    ) -> Result<(), &'static str> {
        use crate::tab::scroll::Motion;
        use xiu_command::TerminalAction::*;
        use xiu_core::grid::FontKey;
        // The console is the first of them, as it is for the command.
        const { assert!(xiu_command::CONSOLE == 0) };
        let slot = self.surfaces.tabs.slots().nth(n);
        let slot = slot.ok_or("Expected an open tab number (tab lists them)")?;
        let id = slot.id;
        let tab = slot.pty.as_ref().ok_or("Expected a terminal tab")?;
        if tab.widget.is_some()
            || tab
                .state
                .with(|s| s.term.keyboard_activity(now) != Activity::Idle)
        {
            return Err("Expected a terminal without a prompt or keyboard capture");
        }
        enum Operation {
            Menu(Action),
            Scroll(Motion),
            Zoom(FontKey),
            Mark,
        }
        use Operation::{Menu, Scroll, Zoom};
        let operation = match action {
            Copy if !tab.state.with(|s| s.term.selection().is_some()) => {
                return Err("Expected a selection to copy");
            }
            Copy => Menu(Action::Copy),
            Paste if !tab.accepts_input() => return Err("Expected a running tab for paste"),
            Paste => Menu(Action::Paste),
            SelectAll => Menu(Action::SelectAll),
            Clear => Menu(Action::Clear),
            Find => Menu(Action::Find),
            Clipboard(on) => {
                if !tab.accepts_input() {
                    return Err("Expected a running desktop terminal");
                }
                if tab.osc52() == on {
                    return Ok(());
                }
                Menu(Action::ToggleClipboard)
            }
            OpenLink(ref uri) if matches!(tab.link_action(uri), Some(ViewerAction::Open(_))) => {
                Menu(Action::OpenLink)
            }
            RevealLink(ref uri)
                if matches!(tab.link_action(uri), Some(ViewerAction::Reveal(_))) =>
            {
                Menu(Action::RevealLink)
            }
            OpenLink(_) => return Err("Expected an allowed HTTP or HTTPS link"),
            RevealLink(_) => return Err("Expected an allowed file link"),
            Top => Scroll(Motion::Top),
            Bottom => Scroll(Motion::Bottom),
            PageUp => Scroll(Motion::PageUp),
            PageDown => Scroll(Motion::PageDown),
            Up => Scroll(Motion::Lines(1)),
            Down => Scroll(Motion::Lines(-1)),
            Larger => Zoom(FontKey::Larger),
            Smaller => Zoom(FontKey::Smaller),
            Reset => Zoom(FontKey::Reset),
            Mark => Operation::Mark,
        };
        if matches!(operation, Scroll(_)) && tab.state.with(|s| s.term.alt_screen()) {
            return Err("Expected the primary screen for scrolling");
        }
        self.choose(id);
        if self.surfaces.active_id() != id {
            return Err("Could not select the requested tab");
        }
        match operation {
            Menu(choice) => {
                if let OpenLink(uri) | RevealLink(uri) = action {
                    self.menu_link = Some(uri.as_str().into());
                }
                self.terminal_choice(now, choice);
            }
            Zoom(key) => self.surfaces.zoom(key),
            Operation::Mark => self.start_mark(),
            Scroll(motion) => self
                .surfaces
                .tabs
                .as_mut()
                .ok_or("Expected a terminal tab")?
                .scroll(motion),
        }
        Ok(())
    }

    pub(super) fn terminal_choice(&mut self, now: u64, choice: Action) {
        let link = self.menu_link.take();
        if !self.focused || !self.tab_visible() || self.surfaces.owner().is_some() {
            return;
        }
        self.leave_mark();
        let Some(tab) = self.surfaces.tabs.as_mut() else {
            return;
        };
        match choice {
            Action::Copy => self.copy_selection(),
            Action::Paste if tab.accepts_input() => self.paste_clipboard(now),
            Action::SelectAll => {
                tab.state.with(|s| {
                    let term = &mut s.term;
                    term.select_start(
                        Point {
                            line: term.first_line(),
                            col: 0,
                        },
                        SelKind::Chars,
                    );
                    term.select_extend(Point {
                        line: term.last_line(),
                        col: term.cols() - 1,
                    });
                });
                self.publish_selection();
            }
            Action::Find
                if tab
                    .state
                    .with(|s| s.term.keyboard_activity(now) == Activity::Idle) =>
            {
                self.open_find()
            }
            Action::OpenLink | Action::RevealLink => {
                // The menu names the target captured at right press, even if the
                // program has since replaced the cell. Recheck policy on use.
                if let Some(link) = link {
                    self.follow_link(now, link);
                }
            }
            Action::Clear => {
                tab.state.with(|s| {
                    s.term.clear_display();
                    s.history_epoch = s.history_epoch.wrapping_add(1);
                    s.scroll = Default::default();
                });
                self.surfaces.find = None;
            }
            Action::ToggleTimes => self.set_times(self.surfaces.times.is_none()),
            Action::ToggleClipboard if tab.accepts_input() => tab.toggle_osc52(),
            Action::Telnet(ask) => tab.telnet_ask(now, ask),
            Action::FilesThere => {
                let id = tab.id;
                self.open_files_there(id, &tabs::Launchers::native());
            }
            _ => {}
        }
    }

    pub(super) fn set_times(&mut self, on: bool) {
        if on == self.surfaces.times.is_some() {
            return;
        }
        self.surfaces.times = on.then(|| {
            // Row.time uses the monotonic window clock, shared with keyboard
            // leases. Map its origin to local time once when enabling the gutter.
            let now = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default();
            let offset = xiu_core::stamp::local_offset(now.as_secs() as i64);
            local_origin(
                now.as_millis() as i64,
                offset,
                self.started.elapsed().as_millis() as i64,
            )
        });
        self.reflow(self.size());
    }
}

fn local_origin(now_ms: i64, offset_secs: i32, elapsed_ms: i64) -> u64 {
    (now_ms + i64::from(offset_secs) * 1_000 - elapsed_ms).rem_euclid(86_400_000) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Harness;
    use crate::window::tests::ui;
    use xiu_pty::lifecycle::Kind;

    #[test]
    fn terminal_menu_commands_are_registered() {
        let names = xiu_core::shell::commands();
        let mut missing = std::collections::BTreeSet::new();
        for link in [
            ViewerAction::Open(String::new()),
            ViewerAction::Reveal(String::new()),
        ] {
            let menu = terminal_menu(true, true, Some(link), false, false, menu::window_menu());
            let (last, items) = menu.items.split_last().unwrap();
            assert_eq!((last.id, last.action), ("xiu.menu", Action::Submenu));
            assert_eq!(last.children, menu::window_menu().items);
            for item in items {
                let command = match item.id {
                    "xiu.copy" => "copy",
                    "xiu.paste" => "paste",
                    "xiu.select.all" => "select-all",
                    "xiu.find" => "find",
                    "xiu.open" => "open-link",
                    "xiu.reveal" => "reveal-link",
                    "xiu.times" => "times",
                    "xiu.osc52" => "osc52",
                    "xiu.clear" => "clear-tab",
                    _ => "",
                };
                if !names.iter().any(|(name, _)| *name == command) {
                    missing.insert(item.id);
                }
            }
        }
        assert!(missing.is_empty(), "missing terminal commands: {missing:?}");
    }

    #[test]
    fn typed_viewer_actions_reuse_the_tabs_selection_and_policy() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.clipboard.writes = Some(Vec::new());
        x.clipboard.primary = Some(String::new());
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        state.with(|s| {
            s.term.resize(8, 2);
            s.term.advance(b"past\r\nline\r\nlive");
        });
        let submit = |x: &mut Xiu<()>, line: &str| {
            x.select_id(ROOT);
            let shell = x.shell.as_mut().unwrap();
            shell.key(xiu_core::shell::Key::Text(line.into()));
            let action = shell.submit_local().unwrap();
            x.local_action(1, action);
        };
        submit(&mut x, "select-all 1");
        submit(&mut x, "copy 1");
        assert_eq!(
            x.clipboard.text().unwrap().replace("\r\n", "\n"),
            "past\nline\nlive"
        );
        submit(&mut x, "scroll 1 top");
        state.with(|s| assert!(s.scroll.anchor.is_some()));
        submit(&mut x, "find 1");
        assert!(x.surfaces.find.is_some());
        submit(&mut x, "clear-tab 1");
        state.with(|s| assert_eq!(s.history_epoch, 1));
        submit(&mut x, "open-link 1 javascript:bad");
        assert!(x.viewer_actions.is_empty());
        assert_eq!(x.surfaces.front, Front::Root);
        submit(&mut x, "paste 2");
        assert!(x.surfaces.message.as_ref().unwrap().contains("tab number"));
        assert!(h.writes.try_recv().is_err());
        // The console has a name in place of a number.
        x.select_id(CONSOLE);
        let console = Harness::numbered(CONSOLE, Kind::Linux);
        x.surfaces.attach(console.tab);
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        state.with(|s| s.term.advance(b"of the window"));
        submit(&mut x, "select-all console");
        assert_eq!(x.surfaces.active_id(), CONSOLE);
        submit(&mut x, "copy console");
        assert_eq!(x.clipboard.text().unwrap().trim_end(), "of the window");
        submit(&mut x, "keyboard");
        assert!(x.keyboard.page.scanning());
        submit(&mut x, "preferences");
        assert!(x.keyboard.page.in_preferences());
        submit(&mut x, "new-tab");
        assert!(x.surfaces.address.is_some());
    }

    #[test]
    fn terminal_actions_default_to_selection_and_hide_unavailable_capabilities() {
        let window = menu::window_menu;
        let mut menu = terminal_menu(false, false, None, false, false, window());
        for i in 0..2 {
            assert_eq!(menu::activate(&mut menu, i), MenuOutcome::Stay);
        }
        assert_eq!(menu.items[menu.focus].action, Action::SelectAll);
        let own = &menu.items[..menu.items.len() - 1];
        assert!(own.iter().all(|i| i.scope == Scope::Tab));
        assert!(!menu.items.iter().any(|i| matches!(
            i.action,
            Action::OpenLink | Action::RevealLink | Action::ToggleClipboard
        )));
        let menu = terminal_menu(true, true, None, true, true, window());
        assert_eq!(menu.items[menu.focus].action, Action::Copy);
        assert!(
            menu.items
                .iter()
                .any(|i| i.label == "Block OSC 52 clipboard writes")
        );
        assert!(menu.items.iter().any(|i| i.label == "Hide row times"));
    }

    #[test]
    fn local_times_and_find_share_the_locked_frame_even_after_a_late_read() {
        assert_eq!(local_origin(86_400_025, -3600, 35), 82_799_990);
        let mut x = ui(Harness::new(Kind::Linux).tab);
        x.set_times(true);
        x.open_find();
        x.ime_event(Ime::Commit("cat".into()));
        let origin = x.surfaces.times.unwrap();
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        state.with(|s| s.term.advance_at(71, b"CAT"));
        let frame = x.surfaces.frame(
            true,
            true,
            75,
            &mut (),
            |_, term, _, extras| {
                assert_eq!(extras.times, Some(origin));
                assert_eq!(term.row(0).time, 71);
                assert_eq!(extras.matches.len(), 1);
                assert_eq!(extras.current_match, Some(extras.matches[0]));
            },
            |_, _, surfaces| surfaces.find.as_ref().unwrap().bar(),
        );
        assert!(matches!(frame, FrameInput::Tab(bar) if bar.contains("cat|  1/1")));
        x.switch_root();
        assert!(x.surfaces.find.is_none());
    }
}

#[cfg(test)]
#[path = "popups_tests.rs"]
mod popups_tests;
