//! The window owns the tab's lifecycle; its session workers only parse, queue, and wake.
pub(crate) mod access;
mod closing;
pub(crate) mod io;
pub(crate) mod scroll;
pub(crate) mod shutdown;
mod ssh;
mod start;
pub(crate) mod telnet;
#[cfg(test)]
pub(super) mod tests;
mod viewer;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use xiu_core::menu::{Action, Menu, MenuItem};
use xiu_core::profiles::Profile;
use xiu_core::question;
use xiu_core::wake::{UserEvent, WakeSender};
#[cfg(test)]
use xiu_pty::Size;
use xiu_pty::lifecycle::{Do, ENDED_HINT, Kind, Life, Phase, RESTART_HINT, ended_line};
use xiu_pty::rules::FairLock;
use xiu_pty::session::{Event, Feed, Notify, Session};
use xiu_pty::{Ended, running};
use xiu_term::{Config, TabKind, Term};

use start::Started;
pub(crate) use start::{
    SshStarter, StartError, Starter, SystemStarter, WslStarter, window_starts, window_stops,
};
pub(crate) use viewer::{ClipboardHistory, session_action};

/// The destination is independent of the local PTY transport. In particular,
/// a ConPTY can run either a local program, WSL, or the OpenSSH client.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum HostKind {
    Local,
    Wsl,
    Ssh,
    /// The SSH client on the way to another computer's files. Its terminal is only for its questions.
    Sftp,
    Telnet,
}

impl HostKind {
    /// Another computer: what it names, as a file or a folder, is not here.
    pub(crate) fn elsewhere(self) -> bool {
        matches!(self, Self::Ssh | Self::Sftp | Self::Telnet)
    }

    fn asks_with_ssh(self) -> bool {
        matches!(self, Self::Ssh | Self::Sftp)
    }
}

pub(crate) struct Program<'a> {
    starter: &'a dyn Starter,
    host: HostKind,
    /// What the profile names in place of the starter's own program.
    named: Option<String>,
    args: Vec<String>,
}

impl<'a> Program<'a> {
    pub(crate) fn new(starter: &'a dyn Starter, host: HostKind, args: &[String]) -> Self {
        Self {
            starter,
            host,
            named: None,
            args: args.to_vec(),
        }
    }

    /// `program` instead of the shell, when a profile names one.
    pub(crate) fn named(mut self, program: &str) -> Self {
        self.named = (!program.is_empty()).then(|| program.to_owned());
        self
    }

    fn start(&self, tab: u64, size: xiu_pty::Size, folder: &str) -> Result<Started, StartError> {
        match &self.named {
            Some(program) => {
                self.starter
                    .start_program(program, Some(tab), size, folder, &self.args)
            }
            None if self.host == HostKind::Sftp => {
                self.starter.start_data(Some(tab), size, folder, &self.args)
            }
            None => self.starter.start(Some(tab), size, folder, &self.args),
        }
    }
}

pub(crate) struct TabState {
    ssh: Option<ssh::Handshake>,
    pub term: Term,
    pub(crate) scroll: scroll::Scroll,
    pub(crate) history_epoch: u64,
    /// The program printed something since the window last asked.
    pub(crate) printed: bool,
    epoch: Instant,
}

impl TabState {
    fn drain_replies(&mut self, replies: &mut Vec<xiu_pty::rules::Reply>) {
        self.term.drain_replies(|bytes, owner| {
            replies.push(xiu_pty::rules::Reply { bytes, owner });
        });
    }
}

impl Feed for TabState {
    fn feed(&mut self, chunk: &[u8], replies: &mut Vec<xiu_pty::rules::Reply>) {
        // Zero marks a row with no arrival time, even during the first tick.
        let now = (self.epoch.elapsed().as_millis() as u64).max(1);
        let gated = self.ssh.as_mut().map_or(0, |ssh| ssh.feed(chunk));
        if gated != 0 {
            self.term.advance_at(now, &chunk[..gated]);
            self.term.take_replies();
            self.term.keyboard_release();
        }
        if gated < chunk.len() {
            self.term.advance_at(now, &chunk[gated..]);
        }
        self.scroll.clamp(&self.term);
        self.printed |= !chunk.is_empty();
        if !chunk.is_empty() && !self.term.alt_screen() && self.scroll.anchor.is_some() {
            self.scroll.new_output = true;
        }
        self.drain_replies(replies);
    }

    /// The window goes on reading this terminal, and a second panic there would take every tab with it.
    fn failed(&mut self) {
        let blank = Term::new(Config {
            cols: 2,
            rows: 1,
            ..Default::default()
        });
        self.term = std::mem::replace(&mut self.term, blank).rebuilt();
        self.scroll = scroll::Scroll::default();
        self.history_epoch = self.history_epoch.wrapping_add(1);
        self.term.advance(
            "\r\n\x1b[2;3mXiu failed on this terminal's output: no more of it is shown\x1b[0m"
                .as_bytes(),
        );
    }
}

type Events = Arc<Mutex<VecDeque<Event>>>;

/// The starter identifies the transport, independent of the tab's labels.
pub(crate) fn emulator_kind(kind: Kind) -> TabKind {
    match kind {
        Kind::Conpty => TabKind::ConptyInbox,
        Kind::Linux => TabKind::Program,
    }
}

// Only once-per-worker events enter this queue. The unbounded stream of Output events uses
// Session's wake flag and never occupies a slot. Allocate before any worker can call notify.
const EVENT_CAP: usize = 64;

/// How long a program may outlive its tab's output (an ordinary exit tells both within moments, in either order)
/// before the tab says that its pty is gone.
const SILENT_AFTER: u64 = 2000;

fn status_hint(kind: Kind, how: Ended) -> i32 {
    match (kind, how) {
        (Kind::Conpty, Ended::Exit(code)) => code,
        (Kind::Conpty, Ended::Status(status)) => status as i32,
        (_, Ended::Exit(code)) => code << 8,
        (_, Ended::Signal(signal)) => signal,
        _ => 0, // Unknown is carried intact in the queue.
    }
}

fn notify<P: Send + Sync + 'static>(
    tab: u64,
    kind: Kind,
    events: Events,
    wakes: WakeSender<P>,
) -> Notify {
    Arc::new(move |event| {
        if event != Event::Output {
            let mut queue = events.lock().unwrap();
            if queue.len() < EVENT_CAP {
                queue.push_back(event);
            }
        }
        wakes.send(match event {
            Event::Exited(how) => UserEvent::ChildExited {
                tab,
                status: status_hint(kind, how),
            },
            _ => UserEvent::PtyOutput { tab },
        });
    })
}

#[derive(Default)]
pub(crate) struct Update {
    /// Accepted viewer data. A wake never authorizes following a link.
    pub viewer: Vec<xiu_term::ViewerAction>,
    pub notices: Vec<String>,
    pub bell: bool,
    pub close_ack: bool,
    pub failed: bool,
}

/// The window's own terminal. It has no place among the tabs, and so no number. The tabs count on from one.
pub(crate) const CONSOLE: u64 = 0;

pub(crate) struct Tab {
    pub id: u64,
    number: usize,
    // The starter's program identity determines opaque close. A saved profile's
    // display name must never replace it, even on restart.
    pub profile: String,
    // The executable this tab started. Close matches it against the process at
    // the shell's pid, so a program left there by `exec` still counts as running.
    program: String,
    /// It is the program that the profile names, not the account's shell.
    named: bool,
    folder: String,
    bell_enabled: bool,
    pub title: String,
    pub state: Arc<FairLock<TabState>>,
    pub session: Arc<Session>,
    pub widget: Option<Menu>,
    pub(crate) preedit: Option<(String, Option<(usize, usize)>)>,
    pub(crate) widget_generation: u64,
    close: Option<closing::Close>,
    chrome_dirty: bool,
    close_notice: bool,
    kind: Kind,
    life: Life,
    pub(crate) io: io::TabIo,
    events: Events,
    pub failed: bool,
    /// What failed, for the tab's own status line; it stays until the tab is started again.
    fault: Option<String>,
    /// When a tab whose output ended is told to have failed, if its program has not ended by then.
    silent_at: Option<u64>,
    /// How often in a row a frame of this tab panicked.
    draw_faults: u8,
    viewer: viewer::Sink,
    // Read by input and chrome, sometimes with the terminal already locked.
    ssh: Option<ssh::Status>,
    /// What the client brings from the other computer's files, until somebody takes it.
    data: Option<xiu_pty::Data>,
    telnet: Option<Arc<telnet::Link>>,
    /// How far its connection was when the row was told last.
    telnet_seen: Option<telnet::Phase>,
    // Session restart revokes consent but doesn't replace the native clipboard.
    pub(crate) last_copy: ClipboardHistory,
    poll_left_at: Option<u64>,
}

pub(crate) struct TabSettings<'a> {
    pub profile: Option<&'a Profile>,
    pub budget: Arc<xiu_term::scrollback::Budget>,
}

impl Tab {
    pub(crate) fn start<P: Send + Sync + 'static>(
        id: u64,
        grid: impl Into<io::GridSize>,
        program: Program<'_>,
        wakes: WakeSender<P>,
        epoch: Instant,
        keyboard: &mut crate::keyboard::Keyboard,
        settings: TabSettings<'_>,
    ) -> Result<Self, StartError> {
        let preference = settings.profile;
        let grid = grid.into();
        let size = grid.size;
        let folder = preference.map_or("", |p| p.folder.as_str());
        let mut started = program.start(id, size, folder)?;
        let data = started.spawned.take_data();
        let Program {
            starter,
            host,
            named,
            args,
        } = program;
        let kind = started.kind;
        let mut term = Term::new(Config {
            cols: size.cols.into(),
            rows: size.rows.into(),
            scrollback_rows: preference.map_or(xiu_term::scrollback::ROWS_MAX, |p| p.scrollback),
            budget: Some(settings.budget),
            theme: preference.map(Profile::theme).unwrap_or_default(),
            kind: emulator_kind(kind),
            version: xiu_command::VERSION.into(),
            ..Default::default()
        });
        term.set_cell_pixels(grid.cell.width, grid.cell.height);
        term.keyboard_foreground(1);
        keyboard.transfer_owner(&mut term, true);
        if let Some(p) = preference {
            term.keyboard_restore(p.layout);
        }
        let state = Arc::new(FairLock::new(TabState {
            ssh: ssh::Handshake::of(host, &args),
            term,
            epoch,
            scroll: scroll::Scroll::default(),
            history_epoch: 0,
            printed: false,
        }));
        let events = Arc::new(Mutex::new(VecDeque::with_capacity(EVENT_CAP)));
        let session = starter
            .connect(
                started.spawned,
                state.clone(),
                notify(id, kind, events.clone(), wakes),
            )
            .map_err(|e| {
                state.with(|s| keyboard.transfer_session(&mut s.term, false, preference.is_some()));
                StartError::io(&started.profile, e)
            })?;
        let mut life = Life::new(kind);
        life.spawned();
        log::info!("term.open: tab {id} pid {}", session.pid());
        Ok(Self {
            id,
            number: 1,
            profile: started.profile,
            program: started.program,
            named: named.is_some(),
            folder: folder.into(),
            bell_enabled: preference.is_none_or(|p| p.bell),
            title: String::new(),
            state,
            session: Arc::new(session),
            widget: None,
            preedit: None,
            widget_generation: 0,
            close: None,
            chrome_dirty: false,
            close_notice: false,
            kind,
            life,
            io: io::TabIo::new(grid),
            events,
            failed: false,
            fault: None,
            silent_at: None,
            draw_faults: 0,
            viewer: viewer::Sink::local(host),
            ssh: host.asks_with_ssh().then_some(ssh::Status::Verifying),
            data,
            telnet: started.telnet,
            telnet_seen: None,
            last_copy: ClipboardHistory::default(),
            poll_left_at: None,
        })
    }

    pub(crate) fn ended(&self) -> bool {
        self.life.phase() == Phase::Ended
    }

    /// The name of the program that this tab started, as the row of tabs shows it while nothing else runs.
    pub(crate) fn shell_name(&self) -> &str {
        xiu_pty::running::program_name(&self.program)
    }

    pub(crate) fn accepts_input(&self) -> bool {
        !self.failed
            // Nothing that is typed waits for a server that is not there.
            && self
                .telnet
                .as_ref()
                .is_none_or(|link| link.phase() == telnet::Phase::Connected)
            && match self.ssh {
                // The client that brings files has a terminal only for what it asks.
                Some(status) => {
                    let takes = match self.for_files() {
                        true => ssh::Status::Prompt,
                        false => ssh::Status::Ready,
                    };
                    status == takes && self.life.phase() == Phase::Running
                }
                None => matches!(self.life.phase(), Phase::Running | Phase::Draining),
            }
    }

    /// Its client is on the way to another computer's files.
    fn for_files(&self) -> bool {
        self.viewer.host == HostKind::Sftp
    }

    /// The two pipes to another computer's files, once.
    #[cfg(feature = "page")]
    pub(crate) fn take_data(&mut self) -> Option<xiu_pty::Data> {
        self.data.take()
    }

    pub(crate) fn launch_identity(&self) -> (Kind, &str, bool) {
        (self.kind, &self.program, self.ssh.is_some())
    }

    pub(crate) fn accepts_drop(&self) -> bool {
        self.close.is_none()
            && self.poll_left_at.is_none()
            && self.widget.is_none()
            && !self.asking_keyboard()
            && self.accepts_input()
    }

    pub(crate) fn take_wake(&mut self, now: u64) -> Update {
        let mut update = Update::default();
        let mut requests = Vec::new();
        let session_events = self.state.with(|s| {
            for event in s.term.take_events() {
                match event {
                    xiu_term::Event::Title(value) => self.title = value,
                    xiu_term::Event::Bell => update.bell = true,
                    xiu_term::Event::Viewer(action) => requests.push(action),
                }
            }
            // RIS can clear the title after the last OSC title event, even in the same read.
            if self.title != s.term.title() {
                s.term.title().clone_into(&mut self.title);
            }
            let queued: Vec<_> = self.events.lock().unwrap().drain(..).collect();
            // Lower the flag before releasing the Term: a subsequent read can't go unwoken.
            self.session.frame_taken();
            queued
        });
        // Never perform a filesystem check while holding the reader's lock.
        update.viewer = requests
            .into_iter()
            .filter_map(|a| self.viewer.route(a))
            .collect();
        for event in session_events {
            match event {
                Event::Exited(how) => {
                    self.silent_at = None;
                    self.stop_ssh(Some(how));
                    self.preedit = None;
                    self.release_keyboard();
                    self.discard_paste();
                    let action = self.life.exited(
                        how,
                        running::besides_shell(
                            self.session.running().as_deref(),
                            self.session.pid(),
                        ),
                    );
                    update.close_ack = !matches!(action, Do::AskLeftBehind(_));
                    self.act(action, now);
                }
                Event::OutputEnded => {
                    self.stop_ssh(None);
                    self.release_keyboard();
                    let action = self.life.output_ended();
                    self.act(action, now);
                    if self.life.phase() == Phase::Running {
                        self.silent_at = Some(now.saturating_add(SILENT_AFTER));
                    }
                }
                Event::Closed => update.close_ack = true,
                Event::CloseIgnored => {} // Closer owns the second question and its deadline.
                Event::FeedFailed | Event::WriteFailed if !self.failed => {
                    let failure = if event == Event::FeedFailed {
                        "reader"
                    } else {
                        "writer"
                    };
                    self.fail(failure);
                    update.failed = true;
                    let tab = if self.id == CONSOLE { "" } else { " tab" };
                    update.notices.push(format!(
                        "{}: the {}{tab}'s {failure} failed. The line shell is available here.",
                        self.called(),
                        self.profile
                    ));
                }
                Event::Output | Event::FeedFailed | Event::WriteFailed => {}
            }
        }
        self.sync_ssh();
        self.sync_telnet();
        update
    }

    /// A frame of this tab panicked. Once can be the renderer's doing, and it is started again; in front of a new one
    /// too it is this tab's: whether the tab is no longer drawn.
    pub(crate) fn draw_failed(&mut self) -> bool {
        self.draw_faults = self.draw_faults.saturating_add(1);
        self.undrawable()
    }

    pub(crate) fn undrawable(&self) -> bool {
        self.draw_faults >= 2
    }

    pub(crate) fn drawn(&mut self) {
        self.draw_faults = 0;
    }

    /// The user looks at the tab again: what it could not draw may have gone. It has one try.
    pub(crate) fn try_drawing(&mut self) {
        self.draw_faults = self.draw_faults.min(1);
    }

    /// The tab takes no more input, and says so itself for as long as it is open. Its program may still run.
    fn fail(&mut self, failure: &str) {
        self.preedit = None;
        self.failed = true;
        self.silent_at = None;
        self.discard_paste();
        self.release_keyboard();
        let this = if self.id == CONSOLE {
            "the console"
        } else {
            "this tab"
        };
        self.fault = Some(format!("{failure} failed: {this} takes no more input"));
        self.chrome_dirty = true;
        log::warn!("term.end: tab {} {failure}", self.id);
    }

    fn release_keyboard(&self) {
        self.state.with(|s| s.term.keyboard_release());
    }

    fn act(&mut self, action: Do, now: u64) {
        match action {
            Do::ClosePty => self.hangup_result(closing::Hangup::AfterExit, self.session.close()),
            Do::AskLeftBehind(names) => {
                self.poll_left_at = Some(now.saturating_add(500));
                if self.close.is_none() || self.window_question() {
                    let mut menu = question::left_behind(&running::counted(&names));
                    let keep = |item: &&mut MenuItem| item.action == Action::KeepTab;
                    if self.id == CONSOLE
                        && let Some(keep) = menu.items.iter_mut().find(keep)
                    {
                        keep.label = "Keep them running".into();
                    }
                    self.set_tab_question(Some(menu));
                }
            }
            Do::Ended(how) => {
                self.discard_paste();
                self.clear_widget();
                let time = xiu_core::stamp::now();
                let at = time
                    .split_once('T')
                    .and_then(|(_, clock)| clock.split('.').next())
                    .unwrap_or("??:??:??");
                let (line, hint) = match self.telnet_line() {
                    Some(line) => (
                        format!("{line} at {at}"),
                        "Enter: connect again · Ctrl+Shift+W: close",
                    ),
                    None if self.id == CONSOLE => (ended_line(how, at), RESTART_HINT),
                    None => (ended_line(how, at), ENDED_HINT),
                };
                self.state.with(|s| {
                    // Leave an unfinished escape string and the alternate screen. Restore text
                    // attributes, margins and ordinary wrapping before writing Xiu's last line.
                    s.term.advance(b"\x18\x1b\\");
                    // On the main screen it would move the cursor up into the text.
                    if s.term.alt_screen() {
                        s.term.advance(b"\x1b[?1049l");
                    }
                    s.term.advance(b"\x1b[!p\x1b[?2026l\r\n");
                    s.term
                        .advance(format!("\x1b[2;3m{line} · {hint}\x1b[0m").as_bytes());
                    s.term.keyboard_release();
                });
                self.poll_left_at = None;
                log::info!("term.end: tab {} {}", self.id, how.kind());
            }
            Do::Nothing | Do::StartAgain => {}
        }
    }

    pub(crate) fn left_behind_deadline(&self) -> Option<u64> {
        self.poll_left_at
    }

    pub(crate) fn poll_left_behind(&mut self, now: u64) -> bool {
        if !self.poll_left_at.is_some_and(|due| now >= due) {
            return false;
        }
        let left = running::besides_shell(self.session.running().as_deref(), self.session.pid());
        if left.is_some_and(|names| names.is_empty()) {
            self.poll_left_at = None;
            self.set_tab_question(None);
            self.act(Do::ClosePty, now);
            return true;
        }
        self.poll_left_at = Some(now.saturating_add(500));
        false
    }

    fn show_widget(&mut self, menu: Menu) {
        self.close_notice = false;
        self.widget_generation = self.widget_generation.wrapping_add(1);
        self.widget = Some(menu);
        self.chrome_dirty = true;
    }

    fn clear_widget(&mut self) {
        self.close_notice = false;
        if self.widget.take().is_some() {
            self.widget_generation = self.widget_generation.wrapping_add(1);
            self.chrome_dirty = true;
        }
    }

    pub(crate) fn take_chrome_dirty(&mut self) -> bool {
        std::mem::take(&mut self.chrome_dirty)
    }

    pub(crate) fn take_close_notice(&mut self) -> bool {
        std::mem::take(&mut self.close_notice)
    }

    pub(crate) fn restart<P: Send + Sync + 'static>(
        &mut self,
        grid: impl Into<io::GridSize>,
        program: Program<'_>,
        wakes: WakeSender<P>,
    ) -> Result<(), StartError> {
        // Tentatively stage the next lifecycle. If the new shell cannot start the old tab is
        // still ended and root can explain the error.
        let mut life = self.life.clone();
        if life.enter() != Do::StartAgain {
            return Ok(());
        }
        let grid = grid.into();
        let size = grid.size;
        let started = program.start(self.id, size, &self.folder)?;
        let Program {
            starter,
            host,
            named,
            args,
        } = program;
        let Started {
            mut spawned,
            kind,
            profile,
            program,
            telnet,
        } = started;
        let data = spawned.take_data();
        // Before the terminal asks for its output, with which the connection begins.
        if let (Some(link), Some(before)) = (&telnet, &self.telnet) {
            link.follows(before);
        }
        let events = Arc::new(Mutex::new(VecDeque::with_capacity(EVENT_CAP)));
        // Registration can fail after the new reader has already started. Give it separate
        // state so such a reader can never touch the ended screen. On success transfer the
        // old screen, archive it (ED 2), and home (RIS), before the reader's first chunk.
        let state = Arc::new(FairLock::new(TabState {
            ssh: ssh::Handshake::of(host, &args),
            term: Term::new(Config {
                cols: 2,
                rows: 1,
                ..Default::default()
            }),
            epoch: self.state.with(|s| s.epoch),
            scroll: scroll::Scroll::default(),
            history_epoch: 0,
            printed: false,
        }));
        let session = state.with(|s| {
            let session = starter
                .connect(
                    spawned,
                    state.clone(),
                    notify(self.id, kind, events.clone(), wakes),
                )
                .map_err(|e| StartError::io(&profile, e))?;
            self.state.with(|old| {
                std::mem::swap(&mut s.term, &mut old.term);
                s.history_epoch = old.history_epoch.wrapping_add(1);
            });
            s.term.restart_session(emulator_kind(kind));
            s.term.set_cell_pixels(grid.cell.width, grid.cell.height);
            s.term.keyboard_foreground(1);
            s.term.resize(size.cols.into(), size.rows.into());
            Ok(session)
        })?;
        self.state = state;
        self.session = Arc::new(session);
        self.preedit = None;
        self.widget = None;
        self.close_notice = false;
        self.close = None;
        self.poll_left_at = None;
        self.chrome_dirty = true;
        self.events = events;
        self.kind = kind;
        self.profile = profile;
        self.program = program;
        self.named = named.is_some();
        self.viewer = viewer::Sink::local(host);
        self.ssh = host.asks_with_ssh().then_some(ssh::Status::Verifying);
        self.data = data;
        self.telnet = telnet;
        self.telnet_seen = None;
        self.title.clear();
        self.io = io::TabIo::new(grid);
        self.failed = false;
        self.fault = None;
        self.silent_at = None;
        self.draw_faults = 0;
        life.spawned();
        self.life = life;
        log::info!("term.open: tab {} pid {}", self.id, self.session.pid());
        Ok(())
    }
}
