//! Window-owned session order. A number is a position at the time of the
//! command. Only the stable ID crosses a wake, frame or asynchronous close.
use super::*;
use crate::tab::{ClipboardHistory, HostKind, Program, SshStarter, WslStarter};
use xiu_command::{TabInfo, TabRequest};
use xiu_core::grid::{Console, DEFAULT_SIZE, FontKey};
use xiu_core::profiles::{Profile, resolve_url};
use xiu_core::session_url::Launch;
use xiu_core::shell::{ConsoleId, LineKind, View, ViewRow};
use xiu_term::scrollback::{Budget, TOTAL_MAX};

pub(super) const LIMIT: usize = 64;

/// What a tab is called until it has a name of its own, by what it was started as.
const SHELL: &str = "Shell";
const WSL: &str = "WSL";
const SSH: &str = "SSH";

pub(super) struct Slot {
    pub(super) id: u64,
    url: String,
    // Immutable launch preferences. Neither the tab title nor a subsequent
    // edit to the collection can retarget Enter on a failed or ended tab.
    profile: Option<Profile>,
    // Only the appearance is live. Each tab has its own zoom, even when
    // two tabs were opened from the same profile.
    binding: Option<ConsoleId>,
    console: Console,
    /// The profile's own opacity, as live as its font.
    pub(super) opacity: Option<u8>,
    base_size: u16,
    fallback: &'static str,
    rename: Option<String>,
    command_title: Option<(String, String)>,
    /// The program that runs in the tab now, as the row's look found it last.
    program: Option<String>,
    pub(super) pty: Option<Tab>,
    // A one-shot viewer has completed when the local handoff succeeds.
    delivered: bool,
    failure: Option<String>,
    find: Option<find::Find>,
}

impl Slot {
    fn refresh_console(&mut self, mut console: Console) {
        if self.base_size == console.size {
            console.size = self.console.size;
        } else {
            self.base_size = console.size;
        }
        self.console = console;
    }

    fn program_title(&self) -> &str {
        match &self.pty {
            Some(t) if t.title.is_empty() => self.profile.as_ref().map_or(&t.profile, |p| &p.name),
            Some(t) => &t.title,
            None => self.profile.as_ref().map_or(self.fallback, |p| &p.name),
        }
    }

    pub(super) fn set_title(&mut self, title: String) {
        self.command_title = Some((self.program_title().into(), title));
    }

    pub(super) fn expire_title(&mut self) {
        if self
            .command_title
            .as_ref()
            .is_some_and(|(old, _)| old != self.program_title())
        {
            self.command_title = None;
        }
    }

    pub(super) fn title(&self) -> &str {
        if let Some(name) = self.rename.as_deref() {
            return name;
        }
        if let Some((_, title)) = &self.command_title {
            return title;
        }
        self.program_title()
    }

    /// A name that the person gave the tab, by hand or with a command.
    fn given(&self) -> Option<&str> {
        let commanded = self.command_title.as_ref().map(|(_, title)| title.as_str());
        self.rename.as_deref().or(commanded)
    }

    /// The program that the look found, while the tab's own program still runs.
    fn running(&self) -> Option<&str> {
        let tab = self.pty.as_ref().filter(|tab| !tab.ended())?;
        self.program.as_deref().filter(|_| tab.accepts_input())
    }

    /// What the look found in this tab.
    pub(super) fn set_program(&mut self, program: Option<&str>) {
        if self.program.as_deref() != program {
            self.program = program.map(str::to_owned);
        }
    }

    /// The tab's name in the row. A given name wins. A page, a file or a start that failed keeps its own. A tab
    /// on another computer is named by its address, and WSL by its profile: Xiu cannot see what runs there. Any
    /// other tab is the program that runs in it now, and the shell that it started when nothing else does.
    pub(super) fn name(&self) -> &str {
        if let Some(given) = self.given() {
            return given;
        }
        let Some(tab) = &self.pty else {
            return self.program_title();
        };
        match self.fallback {
            SSH => row::remote_names(&self.url).map_or(self.fallback, |(whole, _)| whole),
            WSL => self.profile.as_ref().map_or("wsl", |p| p.name.as_str()),
            _ => self.running().unwrap_or(tab.shell_name()),
        }
    }

    /// Whether the tab is on another computer: an SSH tab, or any other while its program is one that goes there.
    /// WSL is this computer.
    pub(super) fn place(&self) -> xiu_render::Place {
        let far = match self.fallback {
            SSH => true,
            WSL => false,
            _ => self.running().is_some_and(row::goes_elsewhere),
        };
        match (far, self.given()) {
            (false, _) => xiu_render::Place::Here,
            (true, None) => xiu_render::Place::Remote,
            // The given name does not say it, so the word does.
            (true, Some(_)) => xiu_render::Place::RemoteNamed,
        }
    }

    /// The other computer's name, where the tab's address gives it.
    pub(super) fn remote_host(&self) -> Option<&str> {
        let (_, host) = row::remote_names(&self.url).filter(|_| self.fallback == SSH)?;
        Some(host)
    }

    /// What the row's look needs to find this tab's program: only for a tab on this computer whose program runs.
    pub(super) fn watch(&self) -> Option<row::Watch> {
        let tab = self.pty.as_ref().filter(|tab| !tab.ended())?;
        (self.fallback == SHELL).then(|| row::Watch {
            id: self.id,
            pid: tab.session.pid(),
            session: Arc::downgrade(&tab.session),
        })
    }

    fn state(&self) -> &'static str {
        match &self.pty {
            _ if self.failure.is_some() => "failed start",
            Some(t) if t.failed => "failed",
            Some(t) if t.undrawable() => "not drawn",
            Some(t) => t
                .ssh_status()
                .unwrap_or(if t.ended() { "ended" } else { "running" }),
            None if !self.delivered => "failed start",
            _ => "ended",
        }
    }

    /// The state as the row shows it: a tab that waits for an answer says so, whichever tab is in front.
    pub(super) fn shown_state(&self) -> &'static str {
        let asks = self.pty.as_ref().is_some_and(|t| t.widget.is_some());
        match self.state() {
            "running" if asks => "asks",
            state => state,
        }
    }

    pub(super) fn label(&self) -> xiu_render::TabLabel<'_> {
        xiu_render::TabLabel {
            id: self.id,
            title: self.name(),
            url: &self.url,
            state: self.shown_state(),
            place: self.place(),
        }
    }

    fn summary(&self) -> TabInfo {
        TabInfo {
            title: self.title().into(),
            url: self.url.clone(),
            state: self.state(),
        }
    }

    // A failed first launch has no Term. Never show or edit the root draft
    // behind that tab. Only trusted UI text enters this view.
    pub(super) fn notice(&self) -> View {
        let row = |text: &str, kind| ViewRow {
            text: text.into(),
            kind,
        };
        let rows = if self.pty.as_ref().is_some_and(Tab::undrawable) {
            vec![
                row(
                    "Xiu failed twice while drawing this tab, so it is not drawn. Its program still runs.",
                    LineKind::Error,
                ),
                row(
                    "Select another tab or λ and come back to try again, or close this tab.",
                    LineKind::Output,
                ),
            ]
        } else if self.delivered {
            vec![row("Sent to the local viewer.", LineKind::Output)]
        } else {
            vec![
                row(
                    self.failure
                        .as_deref()
                        .unwrap_or("Session could not start."),
                    LineKind::Error,
                ),
                row(
                    "Press Enter to retry or select λ to return to Root.",
                    LineKind::Output,
                ),
            ]
        };
        View {
            rows,
            cursor: None,
            underlines: Vec::new(),
        }
    }
}

impl Surfaces {
    /// Takes what the row's looks found, and tells them which tabs stand in the row as it was drawn last and how
    /// much room they leave at its right. A tab that is not looked at keeps the program that was found last.
    pub(super) fn sync_row(&mut self, bars: &xiu_render::TabHits, seen: bool) {
        let shown = |slot: &Slot| bars.holds(slot.id);
        let tabs = self.tabs.order.iter().filter(|slot| shown(slot));
        let tabs = tabs.filter_map(Slot::watch).collect();
        let front = self.tabs.current().filter(|_| self.front == Front::Tab);
        let remote = front.and_then(Slot::remote_host);
        let facts = self.row.sync(tabs, bars.spare(), remote, seen);
        for slot in &mut self.tabs.order {
            // Only a look at the tab says what runs in it, or that nothing could be told.
            if let Some((_, program)) = facts.programs.iter().find(|(id, _)| *id == slot.id) {
                slot.set_program(program.as_deref());
            }
        }
    }

    /// A tab's state and its full address, for the hint of its block and for its menu. The state is first: a long
    /// address does not push it out.
    pub(super) fn tab_lines(&self, id: u64) -> Option<Vec<String>> {
        let slot = self.tabs.order.iter().find(|slot| slot.id == id)?;
        Some(vec![slot.shown_state().into(), slot.url.clone()])
    }

    /// The right side of the row for a frame.
    pub(super) fn row_blocks(&self) -> Vec<row::Block> {
        let front = self.tabs.current().filter(|_| self.front == Front::Tab);
        self.row.blocks(front.and_then(Slot::remote_host))
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Starts the looks of the row beside the window. They wake it when the row has something else to show.
    pub(super) fn start_row(&mut self) {
        let (events, started) = (self.events.clone(), self.started);
        self.surfaces.row.start(
            Box::new(row::System),
            move || started.elapsed().as_millis() as u64,
            move || events.send(UserEvent::Wake),
        );
    }

    /// The row follows its setting, and a change of it by a command is kept where the window's own settings are.
    pub(super) fn keep_row(&mut self) {
        let Some(shell) = &mut self.shell else { return };
        if let Some(row) = shell.take_row_change()
            && let Err(e) = self.store.save_row(&row)
        {
            log::warn!("cannot save the setting of the row of tabs: {e}");
            let notice = "Could not save the setting of the row of tabs";
            self.keyboard.root_notice(&[notice.into()]);
        }
        if let Some(at) = shell.take_row_at_change()
            && let Err(e) = self.store.save_tabs(at)
        {
            log::warn!("cannot save the place of the row of tabs: {e}");
            let notice = "Could not save the place of the row of tabs";
            self.keyboard.root_notice(&[notice.into()]);
        }
        // A shell that was not told what this Xiu has for the row has no setting of it.
        let (plugins, colours) = shell.row();
        if !colours.is_empty() {
            self.surfaces.row.set(plugins, colours);
        }
    }

    /// The row is looked after only while it is on the screen.
    pub(super) fn sync_row(&mut self) {
        let seen = self.shown() && !self.keyboard.page.active() && self.window_seen();
        self.surfaces.sync_row(&self.widget_pointer.bars, seen);
    }
}

pub(crate) struct Tabs {
    history: Arc<Budget>,
    pub(super) fonts: std::collections::HashSet<String>,
    pub(super) order: Vec<Slot>,
    selected: u64, // while root is in front, remember the last child
    last_id: u64,
    clipboard: ClipboardHistory,
}

impl Default for Tabs {
    fn default() -> Self {
        Self::with_history_limit(TOTAL_MAX)
    }
}

impl Tabs {
    fn with_history_limit(bytes: usize) -> Self {
        Self {
            history: Budget::for_tabs(bytes),
            fonts: Default::default(),
            order: Vec::new(),
            selected: 0,
            last_id: 0,
            clipboard: ClipboardHistory::default(),
        }
    }

    pub(super) fn push(&mut self, url: &str, fallback: &'static str) -> u64 {
        self.last_id = self.last_id.checked_add(1).expect("tab ID exhausted");
        self.selected = self.last_id;
        self.order.push(Slot {
            id: self.selected,
            url: url.into(),
            profile: None,
            binding: None,
            console: Console::default(),
            opacity: None,
            base_size: DEFAULT_SIZE,
            fallback,
            rename: None,
            command_title: None,
            program: None,
            pty: None,
            delivered: false,
            failure: None,
            find: None,
        });
        self.selected
    }

    pub(super) fn remove(&mut self, id: u64) {
        if let Some(index) = self.order.iter().position(|s| s.id == id) {
            if let Some(tab) = self.order.remove(index).pty {
                tab.state.with(|s| s.term.leave_history_budget());
            }
            for (i, slot) in self.order.iter_mut().enumerate().skip(index) {
                if let Some(tab) = &mut slot.pty {
                    tab.set_number(i + 1);
                }
            }
            if self.selected == id {
                self.selected = self
                    .order
                    .get(index)
                    .or(self.order.last())
                    .map_or(0, |s| s.id);
            }
        }
    }

    pub(super) fn current(&self) -> Option<&Slot> {
        self.order.iter().find(|s| s.id == self.selected)
    }

    pub(super) fn profiled(&self) -> bool {
        self.current().is_some_and(|s| s.profile.is_some())
    }

    pub(super) fn current_mut(&mut self) -> Option<&mut Slot> {
        self.by_id_mut(self.selected)
    }

    pub(super) fn by_id_mut(&mut self, id: u64) -> Option<&mut Slot> {
        self.order.iter_mut().find(|s| s.id == id)
    }

    pub(crate) fn as_ref(&self) -> Option<&Tab> {
        self.current()?.pty.as_ref()
    }

    pub(crate) fn as_mut(&mut self) -> Option<&mut Tab> {
        self.current_mut()?.pty.as_mut()
    }

    fn numbered(&self, number: usize) -> Option<u64> {
        self.order.get(number.checked_sub(1)?).map(|s| s.id)
    }

    fn number(&self) -> usize {
        self.order
            .iter()
            .position(|s| s.id == self.selected)
            .map_or(0, |i| i + 1)
    }

    pub(super) fn summaries(&self) -> Vec<TabInfo> {
        self.order.iter().map(Slot::summary).collect()
    }
}

impl Surfaces {
    /// Merge the fronts of the history queues by the window clock. Only
    /// hold one terminal lock at a time. Bound each pass by the rows we saw
    /// so continuous output cannot keep the window in this loop forever.
    fn trim_history(&mut self, active: Option<u64>) -> bool {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        if self.tabs.history.excess() == 0 {
            return false;
        }
        let mut queue = BinaryHeap::new();
        let mut trimmed = vec![false; self.tabs.order.len()];
        for (i, slot) in self.tabs.order.iter().enumerate() {
            if let Some(tab) = &slot.pty {
                tab.state.with(|s| {
                    if let Some(time) = s.term.oldest_history_time() {
                        queue.push(Reverse((
                            Some(slot.id) == active,
                            time,
                            slot.id,
                            i,
                            s.term.scrollback().len(),
                        )));
                    }
                });
            }
        }
        while self.tabs.history.excess() > 0 {
            let Some(Reverse((front, time, id, i, remaining))) = queue.pop() else {
                break;
            };
            let tab = self.tabs.order[i].pty.as_ref().unwrap();
            tab.state.with(|s| {
                trimmed[i] |= s.term.evict_history_row(time);
                if remaining > 1
                    && let Some(next) = s.term.oldest_history_time()
                {
                    queue.push(Reverse((front, next, id, i, remaining - 1)));
                }
            });
        }
        let mut redraw = false;
        for (slot, changed) in self.tabs.order.iter_mut().zip(trimmed) {
            if !changed {
                continue;
            }
            redraw |= Some(slot.id) == active;
            let find = slot.find.as_mut().or_else(|| {
                (slot.id == self.tabs.selected)
                    .then_some(&mut self.find)
                    .and_then(Option::as_mut)
            });
            slot.pty.as_ref().unwrap().state.with(|s| {
                s.scroll.clamp(&s.term);
                if let Some(find) = find {
                    find.refresh(s);
                }
            });
        }
        redraw
    }

    pub(super) fn console(&self) -> Option<&Console> {
        (self.front == Front::Tab).then_some(&self.tabs.current()?.console)
    }

    pub(super) fn zoom(&mut self, key: FontKey) {
        if self.front == Front::Tab
            && let Some(slot) = self.tabs.current_mut()
        {
            slot.console.zoom(key, slot.base_size);
        }
    }

    /// After a change of the profiles.
    fn update_consoles(&mut self, shell: &Shell) {
        for slot in &mut self.tabs.order {
            if let Some(id) = slot.binding {
                if let Some(console) = shell.console(id) {
                    slot.refresh_console(console);
                    slot.opacity = shell.profile_opacity(id);
                } else {
                    // Deleting and recreating a profile cannot retarget an open tab.
                    slot.binding = None;
                }
            }
        }
    }

    pub(super) fn scheme<'a>(&'a self, shell: &'a Shell) -> Option<&'a str> {
        use xiu_command::Context;
        if self.front == Front::Tab
            && shell.overlay()
            && let Some(profile) = self.tabs.current().and_then(|s| s.profile.as_ref())
            && shell
                .schemes()
                .iter()
                .any(|(name, _)| name == &profile.scheme)
        {
            return Some(&profile.scheme);
        }
        shell.scheme()
    }

    pub(super) fn attach(&mut self, mut tab: Tab) {
        self.sessions.register(tab.id, &tab.session);
        tab.last_copy = self.tabs.clipboard.clone();
        assert_eq!(self.tabs.selected, tab.id);
        tab.set_number(self.tabs.number());
        let slot = self.tabs.current_mut().unwrap();
        slot.pty = Some(tab);
        slot.failure = None;
    }

    /// Whether the tab has its search field open, also while it is not in front.
    pub(super) fn has_find(&self, id: u64) -> bool {
        id == self.tabs.selected && self.find.is_some()
            || self
                .tabs
                .order
                .iter()
                .any(|s| s.id == id && s.find.is_some())
    }

    pub(super) fn active_id(&self) -> u64 {
        if self.front == Front::Root {
            0
        } else {
            self.tabs.selected
        }
    }

    fn adjacent(&self, backwards: bool, include_root: bool) -> u64 {
        let tabs = &self.tabs;
        let n = tabs.order.len();
        if n == 0 {
            return 0;
        }
        let pos = if include_root && self.front == Front::Root {
            0
        } else {
            tabs.number()
        };
        let next = if backwards {
            if pos == 0 || (!include_root && pos == 1) {
                n
            } else {
                pos - 1
            }
        } else if pos == n {
            usize::from(!include_root)
        } else {
            pos + 1
        };
        tabs.numbered(next).unwrap_or(0)
    }
}

/// Production supplies only the fixed local starters. Tests can exercise the full controller without any OS child.
pub(super) struct Launchers<'a> {
    pub(super) shell: &'a dyn Starter,
    pub(super) wsl: &'a dyn Starter,
    pub(super) ssh: &'a dyn Starter,
}

impl Launchers<'_> {
    pub(super) fn native() -> Self {
        Self {
            shell: &SystemStarter,
            wsl: &WslStarter,
            ssh: &SshStarter,
        }
    }
}

pub(super) fn plan(url: &str, local: bool) -> Result<Launch, &'static str> {
    let launch = resolve_url(url)?;
    match launch {
        Launch::Viewer(_) | Launch::DesktopFile(_) if !local => {
            Err("A local viewer gesture is required")
        }
        _ => Ok(launch),
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Before the first tab opens: the profiles and Root's layout as this account left them.
    pub(super) fn restore_profiles(&mut self) {
        if let Some(shell) = &mut self.shell
            && let Some((profiles, layout)) = self.profiles.load()
        {
            shell.restore_profiles(profiles);
            self.keyboard.restore(layout);
        }
    }

    /// Everything that was changed since the last call goes into one save, and open tabs follow.
    pub(super) fn keep_profiles(&mut self) {
        let Some(shell) = &mut self.shell else {
            return;
        };
        let change = shell.take_profile_change();
        let layout = self.keyboard.take_layout_change();
        if change.is_none() && layout.is_none() {
            return;
        }
        if let Some(merged) = self.profiles.keep(shell.profiles(), change, layout) {
            let news = merged.new_starts(shell.profiles());
            shell.merge_profiles(merged);
            if !news.is_empty() {
                self.keyboard.root_notice(&programs::changed_outside(&news));
                self.surfaces.message =
                    Some("What a profile starts was changed outside this window. See Root.".into());
            }
        }
        self.surfaces.update_consoles(shell);
        if let Some(notice) = self.profiles.take_notice() {
            self.keyboard.root_notice(&[notice]);
            self.surfaces.message = Some("Some profile changes were not kept. See Root.".into());
        }
    }

    pub(super) fn window_closing(&self) -> bool {
        self.surfaces
            .tabs
            .as_ref()
            .is_some_and(|t| t.close_target() == Some(CloseTarget::Window))
    }

    pub(super) fn close_child(&mut self, id: u64) {
        if self.window_closing() || self.surfaces.tabs.by_id_mut(id).is_none() {
            return;
        }
        if self.surfaces.active_id() == id {
            self.cancel_pointer();
        }
        let now = self.started.elapsed().as_millis() as u64;
        match self
            .surfaces
            .get_mut(id)
            .map(|t| t.request_close(now, CloseTarget::Tab))
        {
            Some(CloseAction::Wait) => {
                if self
                    .surfaces
                    .get_mut(id)
                    .is_some_and(|t| t.widget.is_some())
                {
                    self.select_id(id);
                }
            }
            _ => self.retire(id),
        }
    }

    pub(super) fn retire(&mut self, id: u64) {
        let current = id == self.surfaces.active_id();
        if current {
            self.leave_surface();
        }
        self.surfaces.remove_tab(id);
        if self.surfaces.menu.as_ref().and_then(|menu| menu.of_tab) == Some(id) {
            self.close_tab_menu();
        }
        if current {
            self.select_id(self.surfaces.tabs.selected);
        }
    }

    // Process the X one child at a time. A Cancel or a failed close
    // naturally stops the sequence. No sibling can consume an answer.
    pub(super) fn request_next_close(&mut self, target: CloseTarget) -> bool {
        // From the menu of a tab, that tab. λ does not close.
        let of_tab = self.surfaces.menu.take().and_then(|menu| menu.of_tab);
        self.surfaces.address = None;
        if target == CloseTarget::Tab {
            self.close_child(of_tab.unwrap_or(self.surfaces.tabs.selected));
            return false;
        }
        let now = self.started.elapsed().as_millis() as u64;
        while let Some(slot) = self.surfaces.tabs.current_mut() {
            let id = slot.id;
            if let Some(tab) = &mut slot.pty
                && matches!(tab.request_close(now, target), CloseAction::Wait)
            {
                return false;
            }
            self.retire(id);
        }
        true
    }

    pub(super) fn poll_tabs(
        &mut self,
        now: u64,
        redraw: &mut bool,
        deadline: &mut Option<u64>,
    ) -> Option<(u64, CloseTarget)> {
        let active = self.shown().then(|| self.surfaces.active_id());
        let motion_allowed = self.motion_allowed(self.visuals.visual_preferences());
        for tab in self
            .surfaces
            .tabs
            .order
            .iter_mut()
            .filter_map(|s| s.pty.as_mut())
        {
            if let Some(target) = tab.finish_close(now, false) {
                return Some((tab.id, target));
            }
            if !motion_allowed {
                tab.clear_flash();
            }
            let changed = tab.poll_io(now, false);
            let (tick, keyboard_at) = tab.state.with(|s| {
                s.term.apply_budget();
                (
                    s.term.keyboard_tick(now).is_some(),
                    s.term.keyboard_deadline(),
                )
            });
            *redraw |= Some(tab.id) == active && (changed || tick);
            *redraw |= tab.poll_left_behind(now);
            *redraw |= tab.take_chrome_dirty();
            *deadline = [
                *deadline,
                keyboard_at,
                tab.io_deadline(),
                tab.left_behind_deadline(),
            ]
            .into_iter()
            .flatten()
            .min();
        }
        *redraw |= self.surfaces.trim_history(active);
        None
    }

    fn abandon_unseen_paste(&mut self, id: u64) {
        if let Some(tab) = self.surfaces.get_mut(id) {
            tab.abandon_paste_consent();
        }
    }

    fn leave_surface(&mut self) {
        if self.keyboard.page.active() {
            self.keyboard.dismiss();
        }
        self.cancel_pointer();
        self.clear_drop_hover();
        self.cancel_composition();
        self.menu_link = None;
        self.surfaces.menu = None;
        self.surfaces.address = None;
        self.surfaces.message = None;
        self.presented_tab = None;
        self.pointer.focus = controls::Focus::default();
        self.widget_pointer.forget();
        self.bar_press = None;
        for ticket in self.chrome_keys.values_mut() {
            *ticket = RepeatIn::Never;
        }
        if self.surfaces.front == Front::Tab
            && let Some(slot) = self.surfaces.tabs.current_mut()
        {
            slot.find = self.surfaces.find.take();
            let profiled = slot.profile.is_some();
            if let Some(tab) = &mut slot.pty {
                if self.focused {
                    tab.focus(false);
                }
                tab.state.with(|s| {
                    self.keyboard.transfer_session(&mut s.term, false, profiled);
                    s.term.discard_pending_clipboard();
                });
            }
        }
        self.surfaces.front = Front::Root;
    }

    pub(super) fn select_id(&mut self, id: u64) {
        if id != 0 && !self.surfaces.tabs.order.iter().any(|s| s.id == id) {
            self.surfaces.message = Some("Tab unknown".into());
            return;
        }
        // A window-wide question must keep its owner even over root.
        if id != 0 && id != self.surfaces.tabs.selected && self.window_closing() {
            return;
        }
        let from = (self.surfaces.front == Front::Tab).then_some(self.surfaces.tabs.selected);
        self.leave_surface();
        if let Some(from) = from.filter(|&from| id != from) {
            self.abandon_unseen_paste(from);
        }
        if id != 0 {
            self.surfaces.tabs.selected = id;
            self.surfaces.front = Front::Tab;
        }
        self.sync_console();
        if id != 0 {
            let slot = self.surfaces.tabs.current_mut().unwrap();
            self.surfaces.find = slot.find.take();
            if let Some(tab) = &mut slot.pty {
                tab.try_drawing();
                if self.focused {
                    tab.focus(true);
                }
            }
        }
        self.transfer_owner();
    }

    pub(super) fn cycle(&mut self, backwards: bool, include_root: bool) {
        self.select_id(self.surfaces.adjacent(backwards, include_root));
    }

    /// Only the first reveal runs the startup list. A stored viewer target
    /// has no local gesture. Continue past a refused or failed entry.
    pub(super) fn startup(&mut self, host: &Launchers<'_>) {
        if self.surfaces.attempted || !self.shown() {
            return;
        }
        self.surfaces.attempted = true;
        let profiles = self.shell.as_ref().unwrap().profiles();
        let names = if profiles.startup().is_empty() {
            vec![profiles.default_name().to_owned()]
        } else {
            profiles.startup().to_vec()
        };
        let mut notices: Vec<_> = self
            .profiles
            .take_notice()
            .into_iter()
            .chain(profiles.load_notice())
            .collect();
        let mut failed = false;
        let mut first = None;
        for name in &names {
            let old = self.surfaces.tabs.order.len();
            self.open_profile(name, false, host);
            if self.surfaces.tabs.order.len() > old {
                let slot = self.surfaces.tabs.current().unwrap();
                if let Some(font) = &slot.console.font
                    && !self
                        .surfaces
                        .tabs
                        .fonts
                        .contains(&font.to_ascii_lowercase())
                {
                    let warning =
                        format!("{}: font unavailable, using the system font", slot.title());
                    if !notices.contains(&warning) {
                        notices.push(warning);
                    }
                }
                if let Some(error) = &slot.failure {
                    failed = true;
                    if !notices.contains(error) {
                        notices.push(error.clone());
                    }
                } else {
                    first.get_or_insert(slot.id);
                }
            } else if let Some(error) = self.surfaces.message.take() {
                failed = true;
                if !notices.contains(&error) {
                    notices.push(error);
                }
            }
        }
        if let Some(id) = first {
            if self.surfaces.active_id() != id {
                self.select_id(id);
            }
            if !notices.is_empty() {
                self.keyboard.root_notice(&notices);
                self.surfaces.message = Some(
                    if failed {
                        "Some startup tabs failed. See Root."
                    } else {
                        "Some profile settings were ignored. See Root."
                    }
                    .into(),
                );
            }
        } else {
            self.tell_in_root(&notices);
        }
    }

    pub(super) fn open_profile(&mut self, name: &str, local: bool, host: &Launchers<'_>) {
        let Some(profile) = self
            .shell
            .as_ref()
            .and_then(|s| s.profiles().get(name))
            .cloned()
        else {
            self.surfaces.message = Some("Unknown profile".into());
            return;
        };
        self.open_session(&profile.url, Some(&profile), false, local, host);
    }

    pub(super) fn open_address(
        &mut self,
        url: &str,
        retry: bool,
        local: bool,
        host: &Launchers<'_>,
    ) {
        let profile = self
            .surfaces
            .tabs
            .current()
            .filter(|_| retry)
            .and_then(|s| s.profile.clone());
        self.open_session(url, profile.as_ref(), retry, local, host);
    }

    fn open_session(
        &mut self,
        url: &str,
        profile: Option<&Profile>,
        retry: bool,
        local: bool,
        host: &Launchers<'_>,
    ) {
        let launch = match plan(url, local) {
            Ok(launch) => launch,
            Err(reason) => {
                self.surfaces.message = Some(reason.into());
                return;
            }
        };
        if self.window_closing() {
            return;
        }
        if !retry && self.surfaces.tabs.order.len() >= LIMIT {
            self.surfaces.message = Some("Window already has 64 tabs".into());
            return;
        }
        let options = if let Some(p) = profile {
            if let Err(reason) = p.validate_args() {
                self.surfaces.message = Some(reason.into());
                return;
            }
            p.args.as_slice()
        } else {
            &[]
        };
        let named = profile.map_or("", |p| p.program.as_str());
        let (label, program) = match &launch {
            Launch::DesktopShell => (
                SHELL,
                Some(Program::new(host.shell, HostKind::Local, options).named(named)),
            ),
            Launch::Wsl => (WSL, Some(Program::new(host.wsl, HostKind::Wsl, options))),
            Launch::DesktopSsh { args } => (SSH, Some(Program::ssh(host.ssh, options, args))),
            Launch::DesktopFile(_) => ("File", None),
            Launch::Viewer(_) => ("HTTPS", None),
        };
        if !retry {
            let from = (self.surfaces.front == Front::Tab).then_some(self.surfaces.tabs.selected);
            self.leave_surface();
            if let Some(from) = from {
                self.abandon_unseen_paste(from);
            }
            self.surfaces.attempted = true;
            self.surfaces.tabs.push(url, label);
            if let Some(p) = profile {
                let slot = self.surfaces.tabs.current_mut().unwrap();
                slot.profile = Some(p.clone());
                slot.binding = self.shell.as_mut().and_then(|s| s.bind_console(&p.name));
                slot.refresh_console(p.console());
                slot.opacity = p.opacity;
            }
            self.surfaces.front = Front::Tab;
        }
        // Start at the new profile's real size, before any child output.
        self.sync_console();
        self.surfaces.message = None;
        self.surfaces.find = None;
        self.presented_tab = None;
        self.cancel_pointer();
        let id = self.surfaces.active_id();
        let failure = if let Some(program) = program {
            let size = self.size().unwrap_or_else(|| Size::cells(80, 24).into());
            let result = if self.surfaces.tabs.as_ref().is_some() {
                self.surfaces.restart(size, program, self.events.clone())
            } else {
                Tab::start(
                    id,
                    size,
                    program,
                    self.events.clone(),
                    self.started,
                    &mut self.keyboard,
                    crate::tab::TabSettings {
                        profile,
                        budget: self.surfaces.tabs.history.clone(),
                    },
                )
                .map(|tab| self.surfaces.attach(tab))
            };
            result.err().map(|e| e.notice())
        } else {
            let delivered = self.view_session(&launch);
            self.surfaces.tabs.current_mut().unwrap().delivered = delivered;
            (!delivered).then(|| "Could not show the viewer target.".to_owned())
        };
        let slot = self.surfaces.tabs.current_mut().unwrap();
        slot.failure = failure;
        slot.command_title = None;
        if slot.pty.is_some()
            && let Some(text) = &slot.failure
        {
            self.surfaces.message = Some(format!("{text} Enter to retry"));
        }
        self.transfer_owner();
    }

    pub(super) fn retry_start(&mut self, host: &Launchers<'_>) {
        if let Some(slot) = self.surfaces.tabs.current()
            && self.tab_visible()
            && (slot.pty.as_ref().is_some_and(Tab::ended)
                || (slot.pty.is_none() && !slot.delivered))
        {
            let url = slot.url.clone();
            self.open_address(&url, true, true, host);
        }
    }

    pub(super) fn tab_request(&mut self, request: TabRequest, local: bool, host: &Launchers<'_>) {
        use TabRequest::*;
        self.surfaces.message = None;
        let unknown = || Some("Tab unknown".to_string());
        match request {
            Next | Prev => self.cycle(request == Prev, false),
            Select(n) => match self.surfaces.tabs.numbered(n) {
                Some(id) => self.select_id(id),
                None => self.surfaces.message = unknown(),
            },
            Open(url) => self.open_address(&url, false, local, host),
            Rename(n, title) => {
                let title = xiu_term::clean_title(&title);
                if title.trim().is_empty() {
                    self.surfaces.message = Some("Invalid tab title".into());
                } else if let Some(slot) = n
                    .checked_sub(1)
                    .and_then(|i| self.surfaces.tabs.order.get_mut(i))
                {
                    slot.rename = Some(title);
                } else {
                    self.surfaces.message = unknown();
                }
            }
            Close(number) => {
                let tabs = &self.surfaces.tabs;
                if let Some(id) = tabs.numbered(number.unwrap_or_else(|| tabs.number())) {
                    self.close_child(id);
                } else {
                    self.surfaces.message = unknown();
                }
            }
        }
    }

    /// The name typed for tab `id`, wherever it stands now.
    pub(super) fn name_tab(&mut self, id: u64, name: String, host: &Launchers<'_>) {
        let at = self.surfaces.tabs.order.iter().position(|s| s.id == id);
        self.tab_request(
            TabRequest::Rename(at.map_or(0, |i| i + 1), name),
            true,
            host,
        );
    }

    pub(super) fn dispatch_editor_tabs(&mut self, key: &Stroke, host: &Launchers<'_>) {
        let old = self.surfaces.active_id();
        self.dispatch_tabs(true, host);
        if self.surfaces.active_id() != old {
            self.chrome_keys.insert(key.code.clone(), RepeatIn::Never);
        }
    }

    pub(super) fn dispatch_tabs(&mut self, local: bool, host: &Launchers<'_>) {
        while let Some(request) = self.shell.as_mut().and_then(Shell::take_tab) {
            self.tab_request(request, local, host);
        }
    }
}

#[cfg(test)]
#[path = "tabs_tests.rs"]
mod tests;
