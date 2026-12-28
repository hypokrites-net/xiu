//! Window-owned session order. A number is a position at the time of the
//! command. Only the stable ID crosses a wake, frame or asynchronous close.
use super::*;
use crate::tab::telnet::{System, TelnetStarter};
use crate::tab::{ClipboardHistory, HostKind, Program, SshStarter, WslStarter};
use xiu_command::{TabInfo, TabRequest};
use xiu_core::grid::{Console, DEFAULT_SIZE, FontKey};
use xiu_core::profiles::{Profile, resolve_url};
use xiu_core::session_url::Launch;
use xiu_core::shell::{ConsoleId, LineKind, View, ViewRow};
use xiu_term::scrollback::{Budget, TOTAL_MAX};

pub(super) const LIMIT: usize = 64;

/// Xiu's own command line, where a surface is meant by its ID: no terminal ever has this one.
pub(super) const ROOT: u64 = u64::MAX;

/// What a tab is called until it has a name of its own, by what it was started as.
const SHELL: &str = "Shell";
const WSL: &str = "WSL";
const SSH: &str = "SSH";
const TELNET: &str = "Telnet";
pub(super) const SFTP: &str = "SFTP";
pub(super) const FTP: &str = "FTP";
pub(super) const SHARE: &str = "Share";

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
    /// It shows a page, and has no terminal.
    paged: Option<Paged>,
}

/// The page in a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Paged {
    /// Xiu's own, on which one picks the session that the tab turns into.
    Picker,
    /// A page from the file of this name.
    #[cfg_attr(not(feature = "page"), allow(dead_code))]
    File(String),
    /// A folder of this name, here or on another computer.
    #[cfg_attr(not(feature = "page"), allow(dead_code))]
    Folder(String),
    /// A page of a site that Xiu shows itself.
    #[cfg_attr(not(feature = "page"), allow(dead_code))]
    Site {
        title: String,
        /// The host and then the title, for the window's first line.
        front: String,
        /// What the hint says of the files that the page did not get.
        left_out: Option<String>,
    },
}

/// The picker's block in the row. No file is called so: the name of a page's file ends in what makes it one.
const NEW: &str = "New";

impl Slot {
    fn new(id: u64, url: &str, fallback: &'static str) -> Self {
        Self {
            id,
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
            paged: None,
        }
    }

    pub(super) fn picks(&self) -> bool {
        self.paged == Some(Paged::Picker)
    }

    /// It shows the folder of this name, at this address.
    #[cfg(feature = "page")]
    pub(super) fn show_folder(&mut self, name: String, url: String) {
        self.paged = Some(Paged::Folder(name));
        self.url = url;
    }

    /// What is opened by hand next takes this tab, as on the page of a new one.
    #[cfg(feature = "page")]
    pub(super) fn pick_again(&mut self) {
        self.paged = Some(Paged::Picker);
    }

    /// Its address asks for a folder that this computer can attach.
    #[cfg(feature = "page")]
    pub(super) fn attaches(&self) -> bool {
        self.url.starts_with("sshfs://")
    }

    /// Its terminal has gone, and what was searched in it too.
    #[cfg(feature = "page")]
    pub(super) fn forget_find(&mut self) {
        self.find = None;
    }

    /// Font and opacity follow the profile from here on.
    fn bind(&mut self, profile: &Profile, shell: Option<&mut Shell>) {
        self.binding = shell.and_then(|s| s.bind_console(&profile.name));
        self.refresh_console(profile.console());
        self.opacity = profile.opacity;
    }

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
            None => match &self.paged {
                Some(Paged::File(name) | Paged::Folder(name) | Paged::Site { title: name, .. }) => {
                    name
                }
                _ => self.profile.as_ref().map_or(self.fallback, |p| &p.name),
            },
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

    /// What the window's first line says of the tab: the title that its program or a command set, else its name.
    /// A page of a site is called by its host first, also while something covers it.
    pub(super) fn front_title(&self) -> &str {
        if let Some(Paged::Site { front, .. }) = &self.paged {
            return front;
        }
        let commanded = self.command_title.as_ref().map(|(_, title)| title.as_str());
        let set = self.pty.as_ref().map(|tab| tab.title.as_str());
        let set = commanded.or(set.filter(|title| !title.trim().is_empty()));
        set.unwrap_or_else(|| self.name())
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
            SSH | TELNET => row::remote_names(&self.url).map_or(self.fallback, |(whole, _)| whole),
            WSL => self.profile.as_ref().map_or("wsl", |p| p.name.as_str()),
            _ => self.running().unwrap_or(tab.shell_name()),
        }
    }

    /// Whether the tab is on another computer: an SSH or telnet tab, or any other while its program is one that goes
    /// there. WSL is this computer.
    pub(super) fn place(&self) -> xiu_render::Place {
        let far = match self.fallback {
            SSH | TELNET => true,
            // A folder there has a name that does not say whose it is.
            SFTP | FTP | SHARE => return xiu_render::Place::RemoteNamed,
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
        let far = matches!(self.fallback, SSH | TELNET | SFTP | FTP | SHARE);
        let (_, host) = row::remote_names(&self.url).filter(|_| far)?;
        Some(host)
    }

    /// The address of the files of the computer that this SSH tab is on.
    fn files_there(&self) -> Option<String> {
        let ssh = self.fallback == SSH && cfg!(feature = "page");
        let rest = self.url.strip_prefix("ssh://").filter(|_| ssh)?;
        Some(format!("sftp://{rest}"))
    }

    /// The row of the tab's menus that opens them.
    pub(super) fn files_menu(&self) -> Option<menu::MenuItem> {
        self.files_there()?;
        Some(menu::MenuItem::new(
            "xiu.files",
            "Files of this computer",
            menu::Scope::Tab,
            menu::Action::FilesThere,
        ))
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
        match self.paged {
            Some(Paged::Picker) => return "new",
            Some(Paged::File(_) | Paged::Site { .. }) => return "page",
            Some(Paged::Folder(_)) => return "folder",
            None => {}
        }
        match &self.pty {
            _ if self.failure.is_some() => "failed start",
            Some(t) if t.failed => "failed",
            Some(t) if t.undrawable() => "not drawn",
            Some(t) => t
                .ssh_status()
                .or(t.telnet_status())
                .unwrap_or(if t.ended() { "ended" } else { "running" }),
            // The window has not been seen yet.
            None if self.id == CONSOLE => "not started",
            None if !self.delivered => "failed start",
            _ => "ended",
        }
    }

    /// The state as the row shows it: a tab that waits for an answer says so, whichever tab is in front.
    pub(super) fn shown_state(&self) -> &'static str {
        let asks = self.pty.as_ref().is_some_and(|t| t.widget.is_some());
        match self.state() {
            "running" | "connected" if asks => "asks",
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
            let (what, next) = if self.id == CONSOLE {
                (
                    "Xiu failed twice while drawing the console, so it is not drawn. Its program still runs.",
                    "Go to a tab or press Ctrl+Shift+X, and come back to try again.",
                )
            } else {
                (
                    "Xiu failed twice while drawing this tab, so it is not drawn. Its program still runs.",
                    "Select another tab or λ and come back to try again, or close this tab.",
                )
            };
            vec![row(what, LineKind::Error), row(next, LineKind::Output)]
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
                    "Press Enter to retry. Ctrl+Shift+X opens the commands of Xiu.",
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
        let mut lines = vec![slot.shown_state().into(), slot.url.clone()];
        if slot.label().not_secret() {
            lines.push("Not secret: passwords too can be read on the way".into());
        }
        if let Some(Paged::Site { left_out, .. }) = &slot.paged {
            lines.extend(left_out.clone());
        }
        lines.retain(|line: &String| !line.is_empty());
        Some(lines)
    }

    /// The right side of the row for a frame.
    pub(super) fn row_blocks(&self) -> Vec<row::Block> {
        let front = self.tabs.current().filter(|_| self.front == Front::Tab);
        self.row.blocks(front.and_then(Slot::remote_host))
    }

    /// What the block at this place of the right side says in words, if it has any.
    pub(super) fn plugin_hint(&self, at: usize) -> Option<String> {
        let block = self.row_blocks().into_iter().nth(at)?;
        Some(block.hint).filter(|hint| !hint.is_empty())
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Starts the looks of the row beside the window. They wake it when the row has something else to show.
    pub(super) fn start_row(&mut self) {
        let (events, started) = (self.events.clone(), self.started);
        self.surfaces.row.start(
            Box::new(row::System::default()),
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
        if let Some(to) = shell.take_right_click_change()
            && let Err(e) = self.store.save_right_click(to)
        {
            log::warn!("cannot save whose a right click is: {e}");
            let notice = "Could not save the setting of the right click";
            self.keyboard.root_notice(&[notice.into()]);
        }
        if let Some(to) = shell.take_new_tabs_change()
            && let Err(e) = self.store.save_new_tabs(to)
        {
            log::warn!("cannot save what a new tab opens: {e}");
            let notice = "Could not save what a new tab opens";
            self.keyboard.root_notice(&[notice.into()]);
        }
        if let Some(on) = shell.take_asks_to_quit_change()
            && let Err(e) = self.store.save_ask_quit(on)
        {
            log::warn!("cannot save whether to ask before quitting: {e}");
            let notice = "Could not save whether to ask before quitting";
            self.keyboard.root_notice(&[notice.into()]);
        }
        if let Some(words) = shell.take_sites_change()
            && let Err(e) = self.store.save_sites(&words)
        {
            log::warn!("cannot save the sites that Xiu shows itself: {e}");
            let notice = "Could not save the sites in Xiu";
            self.keyboard.root_notice(&[notice.into()]);
        }
        if shell.follows_off()
            && let Ok(Some(kept)) = self.store.load_recent()
        {
            shell.follow_off(&kept);
        }
        if let Some(words) = shell.take_recents_change()
            && let Err(e) = self.store.save_recent(&words)
        {
            log::warn!("cannot save the last sessions: {e}");
            let notice = "Could not save the last sessions";
            self.keyboard.root_notice(&[notice.into()]);
        }
        // A shell that was not told what this Xiu has for the row has no setting of it.
        let (plugins, colours) = shell.row();
        if !colours.is_empty() {
            self.surfaces.row.set(plugins, colours);
        }
    }

    /// The row is looked after only while it is on the screen, with the text or without it.
    pub(super) fn sync_row(&mut self) {
        let seen = self.row_seen(self.window_seen());
        self.surfaces.sync_row(&self.widget_pointer.bars, seen);
    }

    fn row_seen(&self, window_seen: bool) -> bool {
        window_seen && !self.keyboard.page.active()
    }
}

pub(crate) struct Tabs {
    history: Arc<Budget>,
    pub(super) fonts: std::collections::HashSet<String>,
    /// The window's own terminal. It is as old as the window and never leaves it, so it is no tab.
    console: Slot,
    /// The sessions, as they stand on the row.
    pub(super) order: Vec<Slot>,
    selected: u64, // while root is in front, remember the last child or the console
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
            console: Slot::new(CONSOLE, "shell://", SHELL),
            order: Vec::new(),
            selected: CONSOLE,
            last_id: 0,
            clipboard: ClipboardHistory::default(),
        }
    }

    pub(super) fn push(&mut self, url: &str, fallback: &'static str) -> u64 {
        self.last_id = self.last_id.checked_add(1).expect("tab ID exhausted");
        self.selected = self.last_id;
        self.order.push(Slot::new(self.selected, url, fallback));
        self.selected
    }

    /// A new tab in front with the page on which one picks its session.
    pub(super) fn push_picker(&mut self) -> u64 {
        let id = self.push("", NEW);
        self.current_mut().unwrap().paged = Some(Paged::Picker);
        id
    }

    /// Tab `id` becomes something else, in its place and with the name that it was given.
    pub(super) fn turn(&mut self, id: u64, url: &str, fallback: &'static str) {
        if let Some(slot) = self.by_id_mut(id) {
            let rename = slot.rename.take();
            *slot = Slot::new(id, url, fallback);
            slot.rename = rename;
        }
    }

    /// Tab `id` shows the page of this file.
    #[cfg(feature = "page")]
    pub(super) fn turn_into_file(&mut self, id: u64, path: &str, name: String) {
        self.turn(id, path, "Page");
        if let Some(slot) = self.by_id_mut(id) {
            slot.paged = Some(Paged::File(name));
        }
    }

    /// Tab `id` shows the page at this address of a site.
    #[cfg(feature = "page")]
    pub(super) fn turn_into_site(
        &mut self,
        id: u64,
        address: &str,
        (title, front): (String, String),
        left_out: Option<String>,
    ) {
        self.turn(id, address, "Page");
        if let Some(slot) = self.by_id_mut(id) {
            slot.paged = Some(Paged::Site {
                title,
                front,
                left_out,
            });
        }
    }

    /// `id` stays selected, whatever tab was added.
    pub(super) fn stay_on(&mut self, id: u64) {
        self.selected = id;
    }

    /// Whether this is a tab, and not the console or one that has gone.
    pub(super) fn holds(&self, id: u64) -> bool {
        self.order.iter().any(|slot| slot.id == id)
    }

    /// The console, then the tabs.
    pub(super) fn slots(&self) -> impl Iterator<Item = &Slot> {
        std::iter::once(&self.console).chain(&self.order)
    }

    pub(super) fn slots_mut(&mut self) -> impl Iterator<Item = &mut Slot> {
        std::iter::once(&mut self.console).chain(&mut self.order)
    }

    /// A tab goes, and the console comes to the front after the last one. The console itself only gives up its
    /// ended session: Enter starts another.
    pub(super) fn remove(&mut self, id: u64) {
        if id == CONSOLE {
            if let Some(tab) = self.console.pty.take() {
                tab.state.with(|s| s.term.leave_history_budget());
            }
        } else if let Some(index) = self.order.iter().position(|s| s.id == id) {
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
                    .map_or(CONSOLE, |s| s.id);
            }
        }
    }

    /// The tab or the console that is in front, or was before Root.
    pub(super) fn selected(&self) -> u64 {
        self.selected
    }

    pub(super) fn current(&self) -> Option<&Slot> {
        self.slots().find(|s| s.id == self.selected)
    }

    pub(super) fn profiled(&self) -> bool {
        self.current().is_some_and(|s| s.profile.is_some())
    }

    pub(super) fn current_mut(&mut self) -> Option<&mut Slot> {
        self.by_id_mut(self.selected)
    }

    pub(super) fn by_id_mut(&mut self, id: u64) -> Option<&mut Slot> {
        self.slots_mut().find(|s| s.id == id)
    }

    pub(crate) fn as_ref(&self) -> Option<&Tab> {
        self.current()?.pty.as_ref()
    }

    pub(crate) fn as_mut(&mut self) -> Option<&mut Tab> {
        self.current_mut()?.pty.as_mut()
    }

    /// The tab that a command calls by this number. The console is 0, the sessions go on from 1.
    fn numbered(&self, number: usize) -> Option<u64> {
        let Some(at) = number.checked_sub(1) else {
            return Some(CONSOLE);
        };
        self.order.get(at).map(|s| s.id)
    }

    /// The place of the selected tab, from one. Zero for the console.
    fn number(&self) -> usize {
        self.order
            .iter()
            .position(|s| s.id == self.selected)
            .map_or(0, |i| i + 1)
    }

    pub(super) fn summaries(&self) -> Vec<TabInfo> {
        self.order.iter().map(Slot::summary).collect()
    }

    pub(super) fn console_info(&self) -> TabInfo {
        self.console.summary()
    }

    /// The commands work on what the window holds now.
    pub(super) fn tell(&self, shell: &mut Shell) {
        shell.set_tabs(self.summaries());
        shell.set_console_info(self.console_info());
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
        let slots: Vec<_> = self.tabs.slots().collect();
        let mut trimmed = vec![false; slots.len()];
        for (i, slot) in slots.iter().enumerate() {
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
            let tab = slots[i].pty.as_ref().unwrap();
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
        let selected = self.tabs.selected;
        for (slot, changed) in self.tabs.slots_mut().zip(trimmed) {
            if !changed {
                continue;
            }
            redraw |= Some(slot.id) == active;
            let find = slot.find.as_mut().or_else(|| {
                (slot.id == selected)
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
        (self.front == Front::Tab).then_some(&self.drawn_slot()?.console)
    }

    /// What is drawn while a tab or the console is in front: that, or the console that goes off over it.
    pub(super) fn drawn_slot(&self) -> Option<&Slot> {
        let leaving = |slot: &&Slot| Some(slot.id) == self.leaving;
        self.tabs
            .slots()
            .find(leaving)
            .or_else(|| self.tabs.current())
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
        for slot in self.tabs.slots_mut() {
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
        self.sessions.register(&tab);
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
            || self.tabs.slots().any(|s| s.id == id && s.find.is_some())
    }

    /// The tab in front, if it shows a page.
    pub(super) fn paged(&self) -> Option<(u64, &Paged)> {
        let slot = self
            .tabs
            .current()
            .filter(|_| self.front == Front::Tab && self.tabs.selected != CONSOLE)?;
        Some((slot.id, slot.paged.as_ref()?))
    }

    /// The tab in front, if one picks its session there.
    pub(super) fn picker(&self) -> Option<u64> {
        let (id, page) = self.paged()?;
        (*page == Paged::Picker).then_some(id)
    }

    /// What is in front: a tab, [`CONSOLE`] or [`ROOT`].
    pub(super) fn active_id(&self) -> u64 {
        if self.front == Front::Root {
            ROOT
        } else {
            self.tabs.selected
        }
    }

    /// The next tab, or the one before. With the console it stands before the first tab and behind the last one, and
    /// from Root one comes back to where one was. Without it only the tabs are gone through.
    fn adjacent(&self, backwards: bool, with_console: bool) -> u64 {
        let tabs = &self.tabs;
        let (n, pos) = (tabs.order.len(), tabs.number());
        if n == 0 || (with_console && self.front == Front::Root) {
            return tabs.selected;
        }
        let next = if backwards {
            if pos == 0 || (!with_console && pos == 1) {
                n
            } else {
                pos - 1
            }
        } else if pos == n {
            usize::from(!with_console)
        } else {
            pos + 1
        };
        tabs.numbered(next).unwrap_or(CONSOLE)
    }
}

/// Production supplies only the fixed local starters. Tests can exercise the full controller without any OS child.
pub(super) struct Launchers<'a> {
    pub(super) shell: &'a dyn Starter,
    pub(super) wsl: &'a dyn Starter,
    pub(super) ssh: &'a dyn Starter,
    pub(super) telnet: &'a dyn Starter,
}

impl Launchers<'_> {
    pub(super) fn native() -> Self {
        Self {
            shell: &SystemStarter,
            wsl: &WslStarter,
            ssh: &SshStarter,
            telnet: &TelnetStarter(System),
        }
    }
}

pub(super) fn plan(url: &str, local: bool) -> Result<Launch, &'static str> {
    let launch = resolve_url(url)?;
    match launch {
        Launch::Viewer(_)
        | Launch::DesktopFile(_)
        | Launch::Sftp { .. }
        | Launch::Ftp { .. }
        | Launch::Share { .. }
            if !local =>
        {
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
                    Some("What a profile starts was changed outside this window. See Root (Ctrl+Shift+X).".into());
            }
        }
        self.surfaces.update_consoles(shell);
        if let Some(notice) = self.profiles.take_notice() {
            self.keyboard.root_notice(&[notice]);
            self.surfaces.message =
                Some("Some profile changes were not kept. See Root (Ctrl+Shift+X).".into());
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
        if id == CONSOLE {
            self.surfaces.message = Some("The console stays as long as the window".into());
            return;
        }
        let tabs = &self.surfaces.tabs;
        if self.surfaces.picks && tabs.order.len() == 1 && tabs.order[0].picks() {
            self.surfaces.message = Some("The last tab stays. Pick its session on it.".into());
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
        let page = current && self.surfaces.paged().is_some();
        if current {
            self.leave_surface();
        }
        let selected = self.surfaces.tabs.selected;
        self.surfaces.remove_tab(id);
        self.forget_tab_page(id);
        if self.surfaces.menu.as_ref().and_then(|menu| menu.of_tab) == Some(id) {
            self.close_tab_menu();
        }
        // After the last session one picks the next.
        if let Some(picker) = self.keep_picker()
            && selected == id
        {
            self.surfaces.tabs.selected = picker;
        }
        if current {
            self.select_id(self.surfaces.tabs.selected);
            self.text_follows(page);
        }
    }

    // Where the setting asks before quitting (`Xiu::quits` is the way without it):
    // process the X one child at a time, the console last: it is there as long
    // as anything else is. A Cancel or a failed close naturally stops the
    // sequence. No sibling can consume an answer.
    pub(super) fn request_next_close(&mut self, target: CloseTarget) -> bool {
        // From the menu of a tab, that tab. λ does not close.
        let of_tab = self.surfaces.menu.take().and_then(|menu| menu.of_tab);
        self.surfaces.address = None;
        if target == CloseTarget::Tab {
            self.close_child(of_tab.unwrap_or(self.surfaces.tabs.selected));
            return false;
        }
        let now = self.started.elapsed().as_millis() as u64;
        loop {
            // A page has nothing to ask, and is still there when the answer is no.
            let tabs = &self.surfaces.tabs;
            let session = |slot: &&Slot| slot.paged.is_none();
            let paged = tabs.current().is_some_and(|slot| slot.paged.is_some());
            if tabs.selected == CONSOLE || paged {
                let next = tabs.order.iter().find(session).map_or(CONSOLE, |s| s.id);
                if next != tabs.selected {
                    self.select_id(next);
                }
            }
            // While the console was asked already, it keeps the question.
            let id = self.surfaces.tabs.selected;
            if let Some(tab) = self.surfaces.get_mut(id)
                && matches!(tab.request_close(now, target), CloseAction::Wait)
            {
                return false;
            }
            self.retire(id);
            if id == CONSOLE {
                return true;
            }
        }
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
            .slots_mut()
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

    pub(super) fn abandon_unseen_paste(&mut self, id: u64) {
        if let Some(tab) = self.surfaces.get_mut(id) {
            tab.abandon_paste_consent();
        }
    }

    pub(super) fn leave_surface(&mut self) {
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
        if id != ROOT && self.surfaces.tabs.by_id_mut(id).is_none() {
            self.surfaces.message = Some("Tab unknown".into());
            return;
        }
        // A window-wide question must keep its owner even over root.
        if id != ROOT && id != self.surfaces.tabs.selected && self.window_closing() {
            return;
        }
        let from = (self.surfaces.front == Front::Tab).then_some(self.surfaces.tabs.selected);
        let page = self.surfaces.paged().is_some();
        self.leave_surface();
        if let Some(from) = from.filter(|&from| id != from) {
            self.abandon_unseen_paste(from);
            self.surfaces.before = Some(from);
        }
        if id != ROOT {
            self.surfaces.tabs.selected = id;
            self.surfaces.front = Front::Tab;
        }
        self.text_follows(page);
        self.sync_console();
        if id != ROOT {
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

    /// What is chosen by hand or by a command comes to the front, and is shown where the text was hidden.
    pub(super) fn choose(&mut self, id: u64) {
        let page = self.surfaces.paged().is_some();
        self.select_id(id);
        if self.surfaces.active_id() == id {
            // Over a page the text comes with what is in front of it.
            if page && id == CONSOLE {
                self.end_tip();
            }
            // Before the console has started, its start would come in front.
            self.surfaces.root_first = id == ROOT && !self.surfaces.attempted;
            // A page is seen where the text is not.
            if self.surfaces.paged().is_none() {
                self.show_text();
            }
        }
    }

    pub(super) fn cycle(&mut self, backwards: bool, with_console: bool) {
        self.choose(self.surfaces.adjacent(backwards, with_console));
    }

    /// Only the first reveal starts the console and runs the startup list, whose
    /// sessions open in front of it. A stored viewer target has no local gesture.
    /// Continue past a refused or failed entry. Where a command opened a session
    /// before, the list is not run, and that session stays in front.
    pub(super) fn startup(&mut self, host: &Launchers<'_>) {
        if self.surfaces.attempted || !self.shown() {
            return;
        }
        self.surfaces.attempted = true;
        // The console starts behind what is in front: nobody was in it.
        let before = self.surfaces.before;
        let opened = (!self.surfaces.tabs.order.is_empty()).then(|| self.surfaces.active_id());
        let profiles = self.shell.as_ref().unwrap().profiles();
        let default = profiles.default_name().to_owned();
        let mut names = match opened {
            Some(_) => Vec::new(),
            None => profiles.startup().to_vec(),
        };
        let mut notices: Vec<_> = self
            .profiles
            .take_notice()
            .into_iter()
            .chain(profiles.load_notice())
            .collect();
        // A default profile that is no shell here, as an SSH one, is a session like any other.
        let own = self.open_console(&default, host);
        let now = self.started.elapsed().as_millis() as u64;
        self.surfaces.text_due = Some(now + visuals::FIRST_TEXT_MS);
        let wanted = self.surfaces.default_first || !own;
        if wanted && names.is_empty() && opened.is_none() {
            names.push(default);
        }
        let mut failed = self.started(&mut notices);
        let mut first = opened.or((!failed).then_some(CONSOLE));
        for name in &names {
            let old = self.surfaces.tabs.order.len();
            self.open_profile(name, false, host);
            if self.surfaces.tabs.order.len() > old {
                if self.started(&mut notices) {
                    failed = true;
                } else if first.is_none_or(|id| id == CONSOLE) {
                    first = Some(self.surfaces.tabs.selected);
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
                        "Not everything could start. See Root (Ctrl+Shift+X)."
                    } else {
                        "Some profile settings were ignored. See Root (Ctrl+Shift+X)."
                    }
                    .into(),
                );
            }
        } else {
            self.tell_in_root(&notices);
        }
        if opened.is_some() {
            self.surfaces.before = before;
        }
        if std::mem::take(&mut self.surfaces.root_first) && self.surfaces.active_id() != ROOT {
            let message = self.surfaces.message.take();
            self.select_id(ROOT);
            self.surfaces.message = message;
        }
    }

    /// Adds what is wrong with the terminal that was just started to `notices`. Whether it failed.
    fn started(&self, notices: &mut Vec<String>) -> bool {
        let slot = self.surfaces.tabs.current().unwrap();
        let fonts = &self.surfaces.tabs.fonts;
        let font = slot.console.font.as_ref();
        let warning = font
            .filter(|font| !fonts.contains(&font.to_ascii_lowercase()))
            .map(|_| format!("{}: font unavailable, using the system font", slot.title()));
        for text in warning.iter().chain(&slot.failure) {
            if !notices.contains(text) {
                notices.push(text.clone());
            }
        }
        slot.failure.is_some()
    }

    /// Starts the window's own terminal, with the shell of the profile `name`. The account's shell takes its place
    /// when that profile goes elsewhere, and only looks like it: false then.
    fn open_console(&mut self, name: &str, host: &Launchers<'_>) -> bool {
        let shell = self.shell.as_mut().unwrap();
        let mut profile = shell.profiles().get(name).cloned().unwrap_or_default();
        let (label, own) = match plan(&profile.url, false) {
            Ok(Launch::DesktopShell) => (SHELL, true),
            Ok(Launch::Wsl) => (WSL, true),
            _ => (SHELL, false),
        };
        if !own {
            // What it starts and where is meant for the other place.
            let usual = Profile::default();
            profile.url = usual.url;
            profile.program = usual.program;
            profile.args = usual.args;
            profile.folder = usual.folder;
        }
        let console = &mut self.surfaces.tabs.console;
        console.bind(&profile, Some(shell));
        if !own {
            // It is not that place, so it does not have its name.
            profile.name = SHELL.into();
        }
        console.url = profile.url.clone();
        console.fallback = label;
        console.profile = Some(profile);
        self.select_id(CONSOLE);
        self.start_console(host);
        own
    }

    /// Starts the console's shell, first or again. The console is there whatever comes of it, and says what failed.
    fn start_console(&mut self, host: &Launchers<'_>) {
        let url = self.surfaces.tabs.console.url.clone();
        self.open_address(&url, true, false, host);
        let console = &mut self.surfaces.tabs.console;
        if console.pty.is_none() && console.failure.is_none() {
            console.failure = self.surfaces.message.take();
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

    /// A session of a profile that is not kept.
    pub(super) fn open_unkept(&mut self, profile: &Profile, host: &Launchers<'_>) {
        self.open_session(&profile.url, Some(profile), false, true, host);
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
        self.open_with(url, profile, None, retry, local, host);
    }

    /// Opens the files of the computer that the SSH tab `id` is on.
    pub(super) fn open_files_there(&mut self, id: u64, host: &Launchers<'_>) {
        let slot = self.surfaces.tabs.by_id_mut(id);
        if let Some(url) = slot.and_then(|slot| slot.files_there()) {
            self.open_address(&url, false, true, host);
            self.remember_opened(xiu_core::recent::Recent::address(&url));
        }
    }

    /// A shell of another computer in one of its folders. `there` is the option of the SSH client that says which.
    #[cfg(feature = "page")]
    pub(super) fn open_shell_in(&mut self, url: &str, there: &str, host: &Launchers<'_>) {
        self.open_with(url, None, Some(there), false, true, host);
    }

    /// Opens a new tab, or starts the one in front again. What somebody opens by hand on the page of a new tab turns
    /// that same tab into the session.
    fn open_with(
        &mut self,
        url: &str,
        profile: Option<&Profile>,
        there: Option<&str>,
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
        let picker = self.surfaces.picker().filter(|_| local && !retry);
        if !retry && picker.is_none() && self.full() {
            return;
        }
        if !retry && self.open_folder(&launch, url, picker) {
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
            Launch::DesktopSsh { args } => {
                let mut options = options.to_vec();
                if let Some(there) = there {
                    options.extend(["-oRequestTTY=yes".into(), there.into()]);
                }
                (SSH, Some(Program::ssh(host.ssh, &options, args)))
            }
            Launch::Telnet { host: name, port } => (
                TELNET,
                Some(Program::telnet(host.telnet, options, name, *port)),
            ),
            Launch::DesktopFile(_) => ("File", None),
            // The client asks in the terminal, and then the folder takes its place. Without pages there is no folder.
            Launch::Sftp { args, .. } => (
                SFTP,
                cfg!(feature = "page").then(|| Program::sftp(host.ssh, args)),
            ),
            Launch::Ftp { .. } => (FTP, None),
            Launch::Share { .. } => (SHARE, None),
            Launch::Viewer(_) => ("HTTPS", None),
        };
        if !retry {
            let page = self.surfaces.paged().is_some();
            if let Some(id) = picker {
                self.leave_surface();
                self.surfaces.tabs.turn(id, url, label);
                self.forget_tab_page(id);
            } else {
                self.leave_for_new_tab();
                self.surfaces.tabs.push(url, label);
            }
            if let Some(p) = profile {
                let slot = self.surfaces.tabs.current_mut().unwrap();
                slot.profile = Some(p.clone());
                slot.bind(p, self.shell.as_mut());
            }
            self.surfaces.front = Front::Tab;
            self.text_follows(page);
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
            if result.is_ok() {
                self.await_folder(id, url);
            }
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
        if !retry {
            self.surfaces.root_first = false;
            self.show_text();
        }
    }

    pub(super) fn retry_start(&mut self, host: &Launchers<'_>) {
        if let Some(slot) = self.surfaces.tabs.current()
            && self.tab_visible()
            && (slot.pty.as_ref().is_some_and(Tab::ended)
                || (slot.pty.is_none() && !slot.delivered))
        {
            if slot.id == CONSOLE {
                self.start_console(host);
                return;
            }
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
                Some(id) => self.choose(id),
                None => self.surfaces.message = unknown(),
            },
            Open(url) if local => self.open_typed_address(&url, host),
            Open(url) => self.open_address(&url, false, false, host),
            Rename(n, title) => {
                let title = xiu_term::clean_title(&title);
                if title.trim().is_empty() {
                    self.surfaces.message = Some("Invalid tab title".into());
                } else if let Some(slot) = self
                    .surfaces
                    .tabs
                    .numbered(n)
                    .and_then(|id| self.surfaces.tabs.by_id_mut(id))
                {
                    slot.rename = Some(title);
                } else {
                    self.surfaces.message = unknown();
                }
            }
            Close(None) => self.close_child(self.surfaces.tabs.selected),
            Close(Some(number)) => match self.surfaces.tabs.numbered(number) {
                Some(id) => self.close_child(id),
                None => self.surfaces.message = unknown(),
            },
            Console => self.choose(CONSOLE),
            Root => self.choose(ROOT),
            New => self.new_tab(local, host),
        }
    }

    /// The name typed for tab `id`, wherever it stands now.
    pub(super) fn name_tab(&mut self, id: u64, name: String, host: &Launchers<'_>) {
        // A tab that went meanwhile has no number, and 0 is the console's.
        let at = self.surfaces.tabs.order.iter().position(|s| s.id == id);
        let Some(at) = at else {
            self.surfaces.message = Some("Tab unknown".into());
            return;
        };
        self.tab_request(TabRequest::Rename(at + 1, name), true, host);
    }

    pub(super) fn dispatch_editor_tabs(&mut self, key: &Stroke, host: &Launchers<'_>) {
        let old = self.surfaces.active_id();
        self.dispatch_tabs(true, host);
        if self.surfaces.active_id() != old {
            self.chrome_keys.insert(key.code.clone(), RepeatIn::Never);
        }
    }

    pub(super) fn dispatch_tabs(&mut self, local: bool, host: &Launchers<'_>) {
        // A program that shows the text has not told the person how to do it by hand.
        let tip = !local && std::mem::take(&mut self.surfaces.tip);
        while let Some(request) = self.shell.as_mut().and_then(Shell::take_tab) {
            self.tab_request(request, local, host);
        }
        self.surfaces.tip |= tip;
    }
}

#[cfg(test)]
#[path = "tabs_tests.rs"]
mod tests;
