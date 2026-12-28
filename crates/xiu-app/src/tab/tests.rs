//! Channel endpoints stand in for a child. Every running tab here uses the real session threads.
use super::*;
use crate::window::{Front, tests::first_show};
use std::io::{self as stdio, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::time::Duration;
use xiu_pty::{Proc, Pty, Spawned};

fn local(starter: &dyn Starter) -> Program<'_> {
    Program::new(starter, HostKind::Local, &[])
}

const SIZE: Size = Size::cells(80, 24);
const PID: u32 = 71;

fn received<T>(rx: &Receiver<T>) -> T {
    rx.recv_timeout(Duration::from_secs(5))
        .expect("stand-in worker did not reach the expected step")
}

struct Reader {
    rx: Receiver<Vec<u8>>,
    ready: Sender<()>,
    tail: stdio::Cursor<Vec<u8>>,
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> stdio::Result<usize> {
        if self.tail.position() == self.tail.get_ref().len() as u64 {
            let _ = self.ready.send(());
            self.tail = stdio::Cursor::new(self.rx.recv().unwrap_or_default());
        }
        self.tail.read(buf)
    }
}

struct Writer(Sender<Vec<u8>>);
impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> stdio::Result<usize> {
        self.0
            .send(buf.to_vec())
            .map_err(|_| stdio::ErrorKind::BrokenPipe)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> stdio::Result<()> {
        Ok(())
    }
}

struct FakePty {
    sizes: Sender<Size>,
    exit: Mutex<Receiver<Ended>>,
    output: Sender<Vec<u8>>,
    running: Arc<Mutex<Option<Vec<Proc>>>>,
    closed: Sender<()>,
    forced: Arc<AtomicUsize>,
}

impl Pty for FakePty {
    fn pid(&self) -> u32 {
        PID
    }
    fn resize(&self, size: Size) -> stdio::Result<()> {
        let _ = self.sizes.send(size);
        Ok(())
    }
    fn wait(&self) -> Ended {
        self.exit.lock().unwrap().recv().unwrap_or(Ended::Unknown)
    }
    fn close(&self) {
        let _ = self.closed.send(());
        let _ = self.output.send(Vec::new());
    }
    fn running(&self) -> Option<Vec<Proc>> {
        self.running.lock().unwrap().clone()
    }
    fn end_forcibly(&self) -> stdio::Result<()> {
        self.forced.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn close_gated(&self) -> bool {
        false
    }
}

pub(crate) struct OnceStarter {
    started: Mutex<Option<Started>>,
    calls: AtomicUsize,
    tab: Mutex<Option<u64>>,
    folder: Mutex<String>,
    pub(crate) program: Mutex<Option<String>>,
    pub(crate) args: Mutex<Vec<String>>,
}

impl Starter for OnceStarter {
    fn start(
        &self,
        tab: Option<u64>,
        _: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        *self.tab.lock().unwrap() = tab;
        *self.args.lock().unwrap() = args.to_vec();
        folder.clone_into(&mut self.folder.lock().unwrap());
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.started.lock().unwrap().take().ok_or(StartError::NoPty)
    }

    fn start_program(
        &self,
        program: &str,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        *self.program.lock().unwrap() = Some(program.into());
        self.start(tab, size, folder, args)
            .map_err(|_| StartError::Program {
                program: program.into(),
                why: "it was not found",
            })
    }
}

/// Each start is the next one's. After the last there is nothing to start.
pub(crate) struct Turns(Vec<OnceStarter>, AtomicUsize);

impl Turns {
    pub(crate) fn new(all: impl IntoIterator<Item = OnceStarter>) -> Self {
        let mut all: Vec<_> = all.into_iter().collect();
        all.push(OnceStarter::unavailable());
        Self(all, AtomicUsize::new(0))
    }

    pub(crate) fn calls(&self) -> usize {
        self.1.load(Ordering::SeqCst)
    }
}

impl Starter for Turns {
    fn start(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        let at = self.1.fetch_add(1, Ordering::SeqCst);
        self.0[at.min(self.0.len() - 1)].start(tab, size, folder, args)
    }
}

pub(crate) struct Ports {
    output: Sender<Vec<u8>>,
    ready: Receiver<()>,
    exit: Sender<Ended>,
    sizes: Receiver<Size>,
    running: Arc<Mutex<Option<Vec<Proc>>>>,
    closed: Receiver<()>,
    forced: Arc<AtomicUsize>,
}

impl Ports {
    /// The tab's one process has this name.
    pub(crate) fn runs(&self, name: &str) {
        *self.running.lock().unwrap() = Some(vec![Proc {
            pid: PID,
            name: name.into(),
            idle_helper: false,
        }]);
    }

    /// The program writes this in its terminal, and it has been read when this returns.
    pub(crate) fn says(&self, bytes: &[u8]) {
        while self.ready.try_recv().is_ok() {}
        self.output.send(bytes.to_vec()).unwrap();
        received(&self.ready);
    }

    #[cfg(feature = "page")]
    pub(crate) fn closed(&self) -> bool {
        self.closed.recv_timeout(Duration::from_secs(5)).is_ok()
    }
}

impl OnceStarter {
    pub(crate) fn unavailable() -> Self {
        Self {
            started: Mutex::new(None),
            calls: AtomicUsize::new(0),
            tab: Mutex::default(),
            folder: Mutex::default(),
            program: Mutex::default(),
            args: Mutex::default(),
        }
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(crate) fn with_program(self, program: &str) -> Self {
        self.started.lock().unwrap().as_mut().unwrap().program = program.into();
        self
    }

    /// Its program has pipes for its data.
    #[cfg(feature = "page")]
    pub(crate) fn with_data(self, data: xiu_pty::Data) -> Self {
        let mut started = self.started.lock().unwrap().take().unwrap();
        started.spawned = started.spawned.with_data(Some(data));
        *self.started.lock().unwrap() = Some(started);
        self
    }

    pub(crate) fn with_identity(self, name: &str) -> Self {
        self.started.lock().unwrap().as_mut().unwrap().profile = name.into();
        self
    }
}

pub(crate) fn stand_in(kind: Kind, writer: impl Write + Send + 'static) -> (OnceStarter, Ports) {
    let (output, reader) = mpsc::channel();
    let (ready_tx, ready) = mpsc::channel();
    let (exit, wait) = mpsc::channel();
    let (resize, sizes) = mpsc::channel();
    let (close, closed) = mpsc::channel();
    let running = Arc::new(Mutex::new(Some(vec![Proc {
        pid: PID,
        name: "shell".into(),
        idle_helper: false,
    }])));
    let forced = Arc::new(AtomicUsize::new(0));
    let pty = FakePty {
        sizes: resize,
        exit: Mutex::new(wait),
        output: output.clone(),
        running: running.clone(),
        closed: close,
        forced: forced.clone(),
    };
    let spawned = Spawned::new(
        Box::new(Reader {
            rx: reader,
            ready: ready_tx,
            tail: stdio::Cursor::new(Vec::new()),
        }),
        Box::new(writer),
        Arc::new(pty),
    );
    (
        OnceStarter {
            started: Mutex::new(Some(Started {
                spawned,
                kind,
                profile: "test shell".into(),
                // The stand-in's process is named "shell". Close treats that name as the idle shell.
                program: "shell".into(),
                telnet: None,
            })),
            calls: AtomicUsize::new(0),
            tab: Mutex::default(),
            folder: Mutex::default(),
            program: Mutex::default(),
            args: Mutex::default(),
        },
        Ports {
            output,
            ready,
            exit,
            sizes,
            running,
            closed,
            forced,
        },
    )
}

pub(super) fn wake_channel() -> (WakeSender<SyncSender<UserEvent>>, Receiver<UserEvent>) {
    let (tx, rx) = mpsc::sync_channel(128);
    (WakeSender::new(tx, |p, e| p.try_send(e).is_ok()), rx)
}

pub(super) fn settings(profile: Option<&Profile>) -> TabSettings<'_> {
    TabSettings {
        profile,
        budget: xiu_term::scrollback::Budget::new(xiu_term::scrollback::TOTAL_MAX),
    }
}

pub(crate) struct Harness {
    pub tab: Tab,
    pub output: Sender<Vec<u8>>,
    pub exit: Sender<Ended>,
    pub wakes: Receiver<UserEvent>,
    pub writes: Receiver<Vec<u8>>,
    pub sizes: Receiver<Size>,
    pub running: Arc<Mutex<Option<Vec<Proc>>>>,
    pub forced: Arc<AtomicUsize>,
    pub closed: Receiver<()>,
    ready: Receiver<()>,
}

impl Harness {
    pub(crate) fn new(kind: Kind) -> Self {
        Self::numbered(1, kind)
    }

    pub(super) fn with_writer(kind: Kind, writer: impl Write + Send + 'static) -> Self {
        Self::make(1, kind, writer, mpsc::channel().1, false)
    }

    pub(crate) fn numbered(id: u64, kind: Kind) -> Self {
        let (tx, rx) = mpsc::channel();
        Self::make(id, kind, Writer(tx), rx, false)
    }

    pub(crate) fn ssh(kind: Kind) -> Self {
        let (tx, rx) = mpsc::channel();
        Self::make(1, kind, Writer(tx), rx, true)
    }

    fn make(
        id: u64,
        kind: Kind,
        writer: impl Write + Send + 'static,
        writes: Receiver<Vec<u8>>,
        ssh: bool,
    ) -> Self {
        let (starter, ports) = stand_in(kind, writer);
        let (waker, wakes) = wake_channel();
        let tab = Tab::start(
            id,
            SIZE,
            if ssh {
                Program::ssh(
                    &starter,
                    &[],
                    &["-p", "22", "--", "dev@example.test"].map(String::from),
                )
            } else {
                local(&starter)
            },
            waker,
            Instant::now(),
            &mut crate::keyboard::Keyboard::default(),
            settings(None),
        )
        .unwrap();
        received(&ports.ready);
        Self {
            tab,
            output: ports.output,
            exit: ports.exit,
            wakes,
            writes,
            sizes: ports.sizes,
            running: ports.running,
            closed: ports.closed,
            forced: ports.forced,
            ready: ports.ready,
        }
    }

    pub(crate) fn fed(&self, bytes: &[u8]) {
        self.output.send(bytes.to_vec()).unwrap();
        // The next read starts only after the previous parse, queue, and notify have completed.
        received(&self.ready);
    }

    fn wake(&mut self) -> Update {
        received(&self.wakes);
        self.tab.take_wake(0)
    }
}

pub(crate) const UNKNOWN_KEY: &[u8] =
    b"The authenticity of host 'example.test' can't be established.\r\n\
    ED25519 key fingerprint is SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA.\r\n\
    Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
const LOGGED_IN: &[u8] = b"Authenticated to example.test ([192.0.2.1]:22) using \"publickey\".\r\n";

#[test]
fn ssh_keys_paste_mouse_focus_and_terminal_replies_wait_for_authentication() {
    use xiu_core::menu::Action;
    use xiu_term::key_event::RawKey;
    for kind in [Kind::Linux, Kind::Conpty] {
        let mut h = Harness::ssh(kind);
        let check = |tab: &mut Tab| {
            assert!(!tab.accepts_input());
            tab.program_key(
                0,
                &RawKey {
                    code: "KeyA",
                    logical: "a",
                    pressed: true,
                    ..Default::default()
                },
            );
            tab.paste(0, "untrusted");
            tab.ime_commit("typing");
            tab.focus(true);
            tab.write_key(0, b"mouse");
            tab.interrupt(0);
        };
        check(&mut h.tab);
        h.fed(b"\x1b[?1004h\x1b[6n\x1b]20463;xiu-keyboard;1;scan\x07");
        h.wake();
        h.tab.poll_io(0, true);
        assert!(h.tab.widget.is_none());
        for chunk in UNKNOWN_KEY.chunks(3) {
            h.fed(chunk);
            h.wake();
        }
        check(&mut h.tab);
        assert_eq!(h.tab.ssh_status(), Some("check key"));
        // Output cannot answer the question or enable ordinary input.
        h.fed(LOGGED_IN);
        h.wake();
        check(&mut h.tab);
        h.tab.answer_widget(0, Action::TrustSshKey);
        h.tab.answer_widget(1, Action::TrustSshKey);
        assert_eq!(
            received(&h.writes),
            format!("SHA256:{}\r", "A".repeat(43)).as_bytes()
        );
        assert_eq!(h.tab.ssh_status(), Some("verifying"));
        check(&mut h.tab);
        // The client asks this once. A greeting of the other computer that looks like it is no question.
        h.fed(UNKNOWN_KEY);
        h.wake();
        assert_eq!(h.tab.ssh_status(), Some("verifying"));
        assert!(h.tab.widget.is_none());
        for line in [
            "Authenticated to example.test ([192.0.2.1]:23).",
            "Authenticated to fake.test ([192.0.2.1]:22).",
            "Authenticated to example.test",
        ] {
            h.fed(line.as_bytes());
            h.wake();
            check(&mut h.tab);
        }
        h.fed(b"\r\nAuthenti\x1b[0mcated to example.test ([192.0.");
        h.wake();
        check(&mut h.tab);
        h.fed(b"2.1]:22) using \"publickey\".\r\n");
        h.wake();
        assert!(h.tab.accepts_input());
        h.tab.ime_commit("now");
        assert_eq!(received(&h.writes), b"now");
        // The remote shell cannot impersonate another local client.
        h.fed(UNKNOWN_KEY);
        h.wake();
        assert!(h.tab.widget.is_none());
        assert_eq!(h.tab.ssh_status(), Some("running"));
        assert!(h.writes.try_recv().is_err());
    }
}

#[test]
fn ssh_window_titles_and_last_remote_output_cannot_change_the_handshake() {
    let mut h = Harness::ssh(Kind::Linux);
    h.fed(b"\x1b]0;Authenticated to example.test ([192.0.2.1]:22).\x07");
    h.wake();
    assert!(!h.tab.accepts_input());
    h.fed(b"\x1b]2;WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\x1b");
    h.wake();
    h.fed(b"\\Authenticated to example.test ([::1]:22).\r\n");
    h.wake();
    assert!(h.tab.accepts_input());
    h.exit.send(Ended::Exit(255)).unwrap();
    h.wake();
    h.fed(b"Host key verification failed.\r\n");
    h.wake();
    assert_eq!(h.tab.ssh_status(), Some("SSH error"));
}

#[test]
fn ssh_preserves_only_replies_after_the_login_boundary_in_a_single_read() {
    let mut h = Harness::ssh(Kind::Linux);
    h.fed(b"partial Authenticated to example.test ([192.0.2.1]:22).\r\n");
    h.wake();
    assert!(!h.tab.accepts_input());
    let stream = [b"\x1b[6n\r\n".as_slice(), LOGGED_IN, b"\x1b[5n"].concat();
    h.fed(&stream);
    h.wake();
    assert!(h.tab.accepts_input());
    assert_eq!(received(&h.writes), b"\x1b[0n");
}

#[test]
fn ssh_login_to_a_link_local_peer_with_a_zone_is_recognised() {
    for zone in ["wlan0", "12"] {
        let mut h = Harness::ssh(Kind::Linux);
        h.fed(
            format!("Authenticated to example.test ([fe80::ba27:ebff:fe12:3456%{zone}]:22).\r\n")
                .as_bytes(),
        );
        h.wake();
        assert!(h.tab.accepts_input(), "zone {zone}");
    }
    for bad in ["192.0.2.1%eth0", "fe80::1%", "fe80::1%a b"] {
        let mut h = Harness::ssh(Kind::Linux);
        h.fed(format!("Authenticated to example.test ([{bad}]:22).\r\n").as_bytes());
        h.wake();
        assert!(!h.tab.accepts_input(), "{bad}");
    }
}

#[test]
fn ssh_approval_requires_the_exact_fingerprint_diagnostic() {
    use xiu_core::menu::Action;
    let prompt = std::str::from_utf8(UNKNOWN_KEY).unwrap();
    for bad in [
        prompt.replace("AAA.", "AAAA."),
        prompt.replace("AAA.", "AA."),
        prompt.replace("key fingerprint is", "other field"),
    ] {
        let mut h = Harness::ssh(Kind::Conpty);
        h.fed(bad.as_bytes());
        h.wake();
        assert!(h.tab.widget.as_ref().unwrap().items[0].enabled.is_err());
        h.tab.answer_widget(0, Action::TrustSshKey);
        assert!(h.writes.try_recv().is_err());
        assert!(!h.tab.accepts_input());
    }
    let mut h = Harness::ssh(Kind::Linux);
    let alternate = prompt
        .replace("is SHA256:", "is: SHA256:")
        .replace("AAA.", "AAA")
        .replace("/[fingerprint]", "");
    h.fed(alternate.as_bytes());
    h.wake();
    h.tab.answer_widget(0, Action::TrustSshKey);
    assert_eq!(received(&h.writes), b"yes\r");
}

#[test]
fn ssh_changed_key_wins_over_the_prompt_and_survives_exit_255_until_retry() {
    use xiu_core::menu::Action;
    let mut h = Harness::ssh(Kind::Linux);
    h.fed(UNKNOWN_KEY);
    h.wake();
    h.fed(b"WARNING: REMOTE HOST IDENTI");
    h.wake();
    h.fed(b"FICATION HAS CHANGED!\r\nHost key verification failed.\r\n");
    // A queued click before the UI wake must still see the reader's refusal.
    h.tab.answer_widget(0, Action::TrustSshKey);
    h.wake();
    h.fed(LOGGED_IN);
    h.wake();
    assert_eq!(h.tab.ssh_status(), Some("key changed"));
    assert!(h.tab.widget.is_none() && !h.tab.accepts_input());
    h.exit.send(Ended::Exit(255)).unwrap();
    h.output.send(Vec::new()).unwrap();
    while !h.tab.ended() {
        h.wake();
    }
    assert_eq!(h.tab.ssh_status(), Some("key changed"));
    assert!(h.writes.try_recv().is_err());

    let (next, ports) = stand_in(Kind::Linux, stdio::sink());
    let (wakes, events) = wake_channel();
    let program = Program::ssh(
        &next,
        &[],
        &["-p", "22", "--", "dev@example.test"].map(String::from),
    );
    h.tab.restart(SIZE, program, wakes).unwrap();
    assert_eq!(h.tab.ssh_status(), Some("verifying"));
    assert!(!h.tab.accepts_input());
    ports.output.send(LOGGED_IN.to_vec()).unwrap();
    received(&events);
    h.tab.take_wake(1);
    assert!(h.tab.accepts_input());
    assert!(!h.tab.osc52());
    assert!(h.tab.link_action("file:///etc/passwd").is_none());
}

/// The client on the way to files has a terminal only for what it asks: a password can be typed at its question and
/// nowhere else, and nothing that it prints is answered by the terminal.
#[test]
fn the_way_to_files_takes_input_only_where_the_client_asks() {
    use xiu_core::menu::Action;
    let (starter, ports) = {
        let (tx, rx) = mpsc::channel();
        let (starter, ports) = stand_in(Kind::Linux, Writer(tx));
        (starter, (ports, rx))
    };
    let (ports, writes) = ports;
    let endpoint = ["-p", "22", "--", "dev@example.test"].map(String::from);
    let mut tab = Tab::start(
        1,
        SIZE,
        Program::sftp(&starter, &endpoint),
        wake_channel().0,
        Instant::now(),
        &mut crate::keyboard::Keyboard::default(),
        settings(None),
    )
    .unwrap();
    let args = starter.args.lock().unwrap().clone();
    assert_eq!(
        args[args.len() - 6..],
        ["-s", "-p", "22", "--", "dev@example.test", "sftp"]
    );
    for kept in ["-F", "none", "-oStrictHostKeyChecking=ask"] {
        assert!(args.iter().any(|arg| arg == kept), "{args:?}");
    }
    let says = |tab: &mut Tab, words: &[u8]| {
        ports.says(words);
        tab.take_wake(0);
        (tab.accepts_input(), tab.ssh_status().unwrap())
    };
    assert!(!tab.accepts_input());
    for chunk in UNKNOWN_KEY.chunks(7) {
        assert!(!says(&mut tab, chunk).0);
    }
    assert_eq!(tab.ssh_status(), Some("check key"));
    tab.answer_widget(0, Action::TrustSshKey);
    assert!(received(&writes).starts_with(b"SHA256:"));
    let warning = b"\r\nWarning: added it to the list of known hosts.\r\n";
    assert_eq!(says(&mut tab, warning), (false, "verifying"));
    let asks = says(&mut tab, b"dev@example.test's password: ");
    assert_eq!(asks, (true, "asks"));
    tab.ime_commit("word");
    assert_eq!(received(&writes), b"word");
    // The terminal answers no question of what is printed there.
    says(&mut tab, b"\x1b[6n");
    let wrong = b"\r\nPermission denied, please try again.\r\n";
    assert_eq!(says(&mut tab, wrong), (false, "verifying"));
    let line = b"Authenticated to example.test ([192.0.2.1]:22) using \"password\".\r\n";
    assert!(!says(&mut tab, line).0);
    // What the other computer writes there now is no question of the client.
    assert!(!says(&mut tab, UNKNOWN_KEY).0 && tab.widget.is_none());
    assert!(writes.try_recv().is_err());
    // In a shell's tab only a key logs in.
    let mut h = Harness::ssh(Kind::Linux);
    h.fed(b"dev@example.test's password: ");
    h.wake();
    assert!(!h.tab.accepts_input());
    h.fed(&[b"\r\n", &line[..]].concat());
    h.wake();
    assert!(!h.tab.accepts_input());
}

#[test]
fn ssh_decline_missing_fingerprint_and_non_key_errors_never_release_typeahead() {
    use xiu_core::menu::Action;
    for prompt in [
        UNKNOWN_KEY,
        b"Are you sure you want to continue connecting (yes/no)? ",
    ] {
        let mut h = Harness::ssh(Kind::Conpty);
        h.fed(prompt);
        h.wake();
        let menu = h.tab.widget.as_ref().unwrap();
        assert_eq!(menu.items[menu.focus].action, Action::Cancel);
        assert_eq!(menu.items[0].enabled.is_ok(), prompt == UNKNOWN_KEY);
        h.tab.answer_widget(0, Action::Cancel);
        assert_eq!(received(&h.writes), b"no\r");
        h.fed(LOGGED_IN);
        h.wake();
        assert_eq!(h.tab.ssh_status(), Some("key refused"));
        assert!(!h.tab.accepts_input());
    }
    let mut h = Harness::ssh(Kind::Linux);
    h.fed(b"Authenticated to example.test ([::1]:22).\r\n");
    h.wake();
    assert!(h.tab.accepts_input());
    h.exit.send(Ended::Exit(255)).unwrap();
    h.wake();
    assert!(!h.tab.accepts_input());
    assert_eq!(h.tab.ssh_status(), Some("SSH error"));
    let mut h = Harness::ssh(Kind::Linux);
    h.exit.send(Ended::Exit(255)).unwrap();
    h.wake();
    h.fed(b"Host key verification failed.\r\n");
    h.wake();
    assert_eq!(h.tab.ssh_status(), Some("key refused"));
}

#[test]
fn an_ssh_tab_opens_web_addresses_and_denies_folders_files_and_the_clipboard() {
    let mut h = Harness::ssh(Kind::Conpty);
    h.fed(LOGGED_IN);
    h.wake();
    h.fed(b"\x1b[H\x1b]8;;https://example.test/\x07click\x1b]8;;\x07\x1b]52;c;YQ==\x07\x1b]7;file:///tmp\x07");
    h.tab.state.with(|s| s.term.request_open_link(0, 0));
    // As in the console: what somebody clicks on, and nothing else.
    let web = xiu_term::ViewerAction::Open("https://example.test/".into());
    assert_eq!(h.wake().viewer, std::slice::from_ref(&web));
    assert_eq!(h.tab.viewer.discarded, 1);
    assert!(h.tab.viewer.desktop_folder.is_none());
    assert_eq!(h.tab.link_action("https://example.test/"), Some(web));
    for denied in [
        "file:///mnt/c/remote",
        "file:///C:/Windows",
        "mailto:a@example.test",
        "javascript:alert(1)",
        "ssh://a@example.test",
    ] {
        assert!(h.tab.link_action(denied).is_none(), "{denied}");
    }
    assert!(!h.tab.osc52());
    h.tab
        .write_osc52(1, "blocked".into(), |_| panic!("unexpected write"));
}

fn screen(tab: &Tab) -> String {
    tab.state.with(|s| {
        let mut screen = String::new();
        for row in 0..s.term.rows() {
            let mut line = String::new();
            for cell in s.term.row_cells(row) {
                s.term.cell_text(cell, &mut line);
            }
            screen.push_str(line.trim_end());
            screen.push('\n');
        }
        screen
    })
}

#[test]
fn first_tick_output_is_distinct_from_untouched_rows() {
    let h = Harness::new(Kind::Linux);
    h.tab.state.with(|s| {
        s.epoch = Instant::now() + Duration::from_secs(60);
        s.feed(b"A", &mut Vec::new());
        assert_eq!(s.term.row(0).time, 1);
        assert_eq!(s.term.row(1).time, 0);
    });
}

#[test]
fn a_reader_parses_replies_and_sends_only_one_pending_wake() {
    let mut h = Harness::new(Kind::Conpty);
    h.fed(b"first ");
    h.fed(b"second\x1b[c");
    assert_eq!(received(&h.wakes), UserEvent::PtyOutput { tab: 1 });
    assert!(h.wakes.try_recv().is_err());
    assert_eq!(received(&h.writes), xiu_term::DA1);
    // it names itself with the version that the window shows
    h.fed(b"\x1b[>q");
    let name = format!("\x1bP>|liminal-xiu({})\x1b\\", xiu_command::VERSION);
    assert!(received(&h.writes).ends_with(name.as_bytes()));
    assert!(screen(&h.tab).starts_with("first second"));
    h.tab.take_wake(0);
    h.fed(b" third");
    assert_eq!(received(&h.wakes), UserEvent::PtyOutput { tab: 1 });
}

#[test]
fn a_tab_answers_no_question_about_the_screen_the_title_or_the_clipboard() {
    for kind in [Kind::Linux, Kind::Conpty] {
        let h = Harness::new(kind);
        h.fed(b"secret\x1b]2;hidden\x07");
        h.fed(b"\x1b[1;1;1;1;1;1*y\x1b[20t\x1b[21t\x1b]52;c;?\x07\x1b]52;p;?\x07\x1b]50;?\x07\x05");
        h.fed(b"\x1b[c");
        assert_eq!(received(&h.writes), xiu_term::DA1, "{kind:?}");
    }
}

#[test]
fn exit_wakes_round_trip_native_statuses_and_keep_unknown_in_the_queue() {
    for (kind, how) in [
        (Kind::Linux, Ended::Exit(123)),
        (Kind::Linux, Ended::Signal(15)),
        (Kind::Conpty, Ended::Exit(3)),
        (Kind::Conpty, Ended::Status(0xc000013a)),
        (Kind::Linux, Ended::Unknown),
    ] {
        let h = Harness::new(kind);
        h.exit.send(how).unwrap();
        let UserEvent::ChildExited { tab, status } = received(&h.wakes) else {
            panic!("expected exit")
        };
        assert_eq!(tab, h.tab.id);
        assert_eq!(
            h.tab.events.lock().unwrap().front(),
            Some(&Event::Exited(how))
        );
        if how != Ended::Unknown {
            assert_eq!(
                if kind == Kind::Linux {
                    Ended::from_wait_status(status)
                } else {
                    Ended::from_windows(status as u32)
                },
                how
            );
        }
    }
}

#[test]
fn show_once_opens_the_first_child_and_ignores_other_ids() {
    let (starter, _ports) = stand_in(Kind::Linux, stdio::sink());
    let (wakes, _events) = wake_channel();
    let (mut surfaces, _) = first_show(
        wakes,
        &starter,
        &[
            (false, 0, Front::Root),
            (true, 1, Front::Tab),
            (false, 1, Front::Tab),
            (true, 1, Front::Tab),
        ],
        || starter.calls(),
    );
    // The console alone, and no tab.
    assert!(surfaces.get_mut(1).is_none());
    assert_eq!(surfaces.get_mut(CONSOLE).unwrap().id, CONSOLE);
}

struct FailSession(OnceStarter);

#[test]
fn removal_and_successful_restart_release_the_registry_session() {
    let (first, ports) = stand_in(Kind::Linux, stdio::sink());
    let (wakes, events) = wake_channel();
    let (mut surfaces, _) = first_show(wakes.clone(), &first, &[(true, 1, Front::Tab)], || {
        first.calls()
    });
    let session = surfaces.tabs.as_ref().unwrap().session.clone();
    assert_eq!(Arc::strong_count(&session), 3, "tab, registry and test");
    ports.output.send(Vec::new()).unwrap();
    ports.exit.send(Ended::Exit(0)).unwrap();
    while !surfaces.tabs.as_ref().unwrap().ended() {
        received(&events);
        surfaces.tabs.as_mut().unwrap().take_wake(0);
    }
    let (replacement, new_ports) = stand_in(Kind::Linux, stdio::sink());
    surfaces.restart(SIZE, local(&replacement), wakes).unwrap();
    assert_eq!(Arc::strong_count(&session), 1);
    drop(session);
    received(&ports.closed);
    let session = surfaces.tabs.as_ref().unwrap().session.clone();
    assert_eq!(Arc::strong_count(&session), 3);
    surfaces.remove_tab(CONSOLE);
    assert_eq!(Arc::strong_count(&session), 1);
    drop(session);
    received(&new_ports.closed);
}
impl Starter for FailSession {
    fn start(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        self.0.start(tab, size, folder, args)
    }
    fn connect(&self, _: Spawned, _: Arc<FairLock<TabState>>, _: Notify) -> stdio::Result<Session> {
        Err(stdio::ErrorKind::OutOfMemory.into())
    }
}
#[test]
fn start_or_worker_failure_keeps_root_and_does_not_retry() {
    let (starter, _ports) = stand_in(Kind::Linux, stdio::sink());
    let session_fails = FailSession(starter);
    let missing = OnceStarter::unavailable();
    let (wakes, _) = wake_channel();
    for (start, counter, name) in [
        (
            &session_fails as &dyn Starter,
            &session_fails.0,
            "test shell",
        ),
        (&missing, &missing, "login shell"),
    ] {
        let (surfaces, rows) = first_show(
            wakes.clone(),
            start,
            &[
                (false, 0, Front::Root),
                (true, 1, Front::Root),
                (false, 1, Front::Root),
                (true, 1, Front::Root),
            ],
            || counter.calls(),
        );
        assert_eq!(rows.iter().filter(|s| s.contains(name)).count(), 1);
        assert!(surfaces.tabs.as_ref().is_none());
        assert_eq!(surfaces.front, Front::Root);
    }
}

#[test]
fn keyboard_output_cannot_cross_owners_or_intercept_ordinary_input() {
    let mut h = Harness::new(Kind::Linux);
    h.fed(b"\x1b]20463;xiu-keyboard;1;sc");
    h.tab.state.with(|s| {
        s.term.keyboard_owner(false);
        s.term.keyboard_owner(true);
    });
    h.fed(b"an\x07");
    assert!(h.tab.state.with(|s| s.term.keyboard_pending(0).is_none()));

    h.fed(b"\x1b]20463;xiu-keyboard;1;scan\x07\x1b]20463;xiu-keyboard;1;set;german\x07\x1b]20463;xiu-keyboard;1;confirm\x07");
    h.tab.state.with(|s| {
        assert_eq!(s.term.keyboard_layout(0), xiu_term::layout::Layout::System);
        assert_eq!(
            s.term.keyboard_saved_layout(),
            xiu_term::layout::Layout::System
        );
        assert_eq!(
            s.term.keyboard_activity(0),
            xiu_term::keyboard::Activity::Idle
        );
    });
    // A key arriving before the UI processes the request goes to the program.
    h.tab.program_key(
        1,
        &xiu_term::key_event::RawKey {
            code: "KeyA",
            logical: "a",
            pressed: true,
            ..Default::default()
        },
    );
    assert_eq!(received(&h.writes), b"a");
    assert!(h.writes.try_recv().is_err());
}

#[test]
fn first_output_can_only_request_a_scan_after_a_hidden_minute() {
    let (starter, ports) = stand_in(Kind::Linux, stdio::sink());
    ports
        .output
        .send(b"\x1b]20463;xiu-keyboard;1;scan\x07".to_vec())
        .unwrap();
    let (wakes, events) = wake_channel();
    let window_started = Instant::now() - Duration::from_secs(60);
    let tab = Tab::start(
        1,
        SIZE,
        local(&starter),
        wakes,
        window_started,
        &mut crate::keyboard::Keyboard::default(),
        settings(None),
    )
    .unwrap();
    received(&events);
    assert_eq!(
        tab.state.with(|s| s.term.keyboard_activity(60_000)),
        xiu_term::keyboard::Activity::Idle
    );
    assert_eq!(
        tab.state
            .with(|s| s.term.keyboard_pending(60_000).map(|q| q.request)),
        Some(xiu_term::keyboard::Request::Scan)
    );
}

#[test]
fn title_bell_folder_and_clipboard_events_are_drained_only_by_the_ui() {
    let mut h = Harness::new(Kind::Linux);
    h.tab.viewer = viewer::Sink::new(false);
    h.fed(b"\x1b]2;day\x07\x07\x1b]7;file:///a/b\x07\x1b]52;c;WWVz\x07");
    assert!(h.tab.title.is_empty());
    assert!(h.wake().bell);
    assert_eq!(
        xiu_core::title::tab_window_title(Some(&h.tab.title), &h.tab.profile),
        "Liminal 修 · day"
    );
    assert_eq!(h.tab.viewer.desktop_folder.as_deref(), Some("file:///a/b"));
    assert_eq!(h.tab.viewer.discarded, 1);
    h.fed(b"\x1b]2;\x07");
    assert!(!h.wake().bell);
    assert_eq!(
        xiu_core::title::tab_window_title(Some(&h.tab.title), &h.tab.profile),
        "Liminal 修 · test shell"
    );
}

#[test]
fn output_cannot_bypass_the_tab_viewer() {
    let mut h = Harness::new(Kind::Linux);
    h.tab.viewer = viewer::Sink::new(false);
    h.fed(b"\x1b]52;c;WWVz\x07\x1b]8;;javascript:x\x07x\x1b]8;;\x07");
    h.tab.state.with(|s| s.term.request_open_link(0, 0));
    assert!(h.wake().viewer.is_empty());
    assert_eq!(h.tab.viewer.discarded, 1);
    h.tab.viewer = viewer::Sink::new(true);
    h.fed(b"\x1b]52;c;WWVz\x07\x1b]8;;https://example.test\x07x\x1b]8;;\x07");
    h.tab.state.with(|s| s.term.request_open_link(0, 1));
    assert_eq!(
        h.wake().viewer,
        [
            xiu_term::ViewerAction::Clipboard("Yes".into()),
            xiu_term::ViewerAction::Open("https://example.test".into()),
        ]
    );
}

#[test]
fn reset_restores_the_profile_title_even_after_an_osc_in_the_same_chunk() {
    for one_chunk in [false, true] {
        let mut h = Harness::new(Kind::Linux);
        if one_chunk {
            h.fed(b"\x1b]2;temporary\x07\x1bc");
        } else {
            h.fed(b"\x1b]2;temporary\x07");
            h.wake();
            assert_eq!(h.tab.title, "temporary");
            h.fed(b"\x1bc");
        }
        h.wake();
        assert_eq!(
            xiu_core::title::tab_window_title(Some(&h.tab.title), &h.tab.profile),
            "Liminal 修 · test shell"
        );
    }
}

#[test]
fn both_linux_exit_orders_append_exactly_one_ended_line_after_the_last_output() {
    for eof_first in [false, true] {
        let mut h = Harness::new(Kind::Linux);
        h.fed(b"first\r\nsecond\r\nlast output");
        h.wake();
        if eof_first {
            h.output.send(vec![]).unwrap();
        } else {
            h.exit.send(Ended::Signal(15)).unwrap();
        }
        h.wake();
        assert!(!h.tab.ended());
        assert!(!screen(&h.tab).contains("shell ended"));
        if eof_first {
            h.exit.send(Ended::Signal(15)).unwrap();
        } else {
            h.output.send(vec![]).unwrap();
        }
        h.wake();
        assert!(h.tab.ended());
        h.tab.take_wake(0);
        let text = screen(&h.tab);
        // Below all of it, and over nothing.
        let rows: Vec<_> = text.lines().map(str::trim_end).collect();
        assert_eq!(rows[..3], ["first", "second", "last output"]);
        assert!(rows[3].starts_with("the shell ended"));
        assert_eq!(
            text.matches("the shell ended (ended by signal 15, TERM) at ")
                .count(),
            1
        );
        assert!(text.replace('\n', "").contains(ENDED_HINT));
        assert!(!h.tab.accepts_input());
    }
}

#[test]
fn conpty_closes_to_finish_output_and_waits_for_left_behind_jobs() {
    for busy in [false, true] {
        let mut h = Harness::new(Kind::Conpty);
        if busy {
            h.running.lock().unwrap().as_mut().unwrap().push(Proc {
                pid: 72,
                name: "editor".into(),
                idle_helper: false,
            });
        }
        h.exit.send(Ended::Exit(0)).unwrap();
        let update = h.wake();
        assert!(!h.tab.ended());
        if busy {
            assert!(update.notices.is_empty());
            assert!(h.tab.widget.as_ref().unwrap().title_lines[0].contains("editor"));
            assert!(h.tab.awaiting_close());
            h.tab.answer_widget(1, xiu_core::menu::Action::KeepTab);
            assert!(h.tab.widget.is_none());
            assert_eq!(h.tab.left_behind_deadline(), Some(500));
            h.tab.poll_left_behind(500);
            assert!(h.closed.try_recv().is_err());
            assert!(!screen(&h.tab).contains("the shell ended"));
            *h.running.lock().unwrap() = Some(vec![]);
            assert!(h.tab.poll_left_behind(1000));
            assert!(h.tab.widget.is_none());
        } else {
            assert!(update.notices.is_empty());
        }
        received(&h.closed);
        while !h.tab.ended() {
            h.wake();
        }
        assert!(screen(&h.tab).contains("the shell ended (exit 0) at "));
        assert_eq!(h.forced.load(Ordering::SeqCst), 0);
    }
}

#[test]
fn hangup_or_exit_releases_the_tabs_keyboard_lease() {
    for output_ended in [false, true] {
        let mut h = Harness::new(Kind::Linux);
        h.fed(b"\x1b]20463;xiu-keyboard;1;scan\x07");
        h.wake();
        h.tab.poll_io(0, true);
        h.tab
            .answer_widget(0, xiu_core::menu::Action::AllowKeyboard);
        assert_eq!(
            h.tab.state.with(|s| s.term.keyboard_activity(0)),
            xiu_term::keyboard::Activity::Scan
        );
        if output_ended {
            h.output.send(vec![]).unwrap();
        } else {
            h.exit.send(Ended::Exit(0)).unwrap();
        }
        h.wake();
        assert_eq!(
            h.tab.state.with(|s| s.term.keyboard_activity(0)),
            xiu_term::keyboard::Activity::Idle
        );
    }
}

#[test]
fn failed_reader_or_writer_offers_root_once_and_blocks_further_input() {
    for event in [Event::FeedFailed, Event::WriteFailed] {
        let mut h = Harness::new(Kind::Linux);
        // The session tests cover worker panics and I/O errors. Inject their notifications
        // here at our boundary to exercise identical delivery and UI decisions.
        let (wakes, events) = wake_channel();
        let send = notify(1, Kind::Linux, h.tab.events.clone(), wakes);
        send(event);
        send(event);
        assert_eq!(received(&events), UserEvent::PtyOutput { tab: 1 });
        let update = h.tab.take_wake(0);
        assert!(update.failed);
        assert_eq!(update.notices.len(), 1);
        assert!(update.notices[0].contains("line shell"));
        assert!(h.tab.failed);
        assert!(!h.tab.accepts_input());
        assert!(
            !h.tab.ended(),
            "a failed pipe does not prove the programs have exited"
        );
    }
}

#[test]
fn profile_worker_failure_returns_owner_with_the_original_root_layout() {
    use xiu_term::layout::Layout;
    let prefs = Profile {
        layout: Layout::French,
        ..Default::default()
    };
    let (starter, _ports) = stand_in(Kind::Linux, stdio::sink());
    let (wakes, _events) = wake_channel();
    let mut keyboard = crate::keyboard::Keyboard::default();
    let attempt = Tab::start(
        1,
        SIZE,
        local(&FailSession(starter)),
        wakes,
        Instant::now(),
        &mut keyboard,
        settings(Some(&prefs)),
    );
    assert!(attempt.is_err());
    assert_eq!(keyboard.saved(), Layout::System);
    let mut other = Term::new(Config::default());
    assert!(keyboard.transfer_owner(&mut other, true));
}

#[test]
fn profile_options_survive_restart_and_never_replace_the_program_identity() {
    let prefs = Profile {
        name: "display".into(),
        folder: "a folder & more".into(),
        layout: xiu_term::layout::Layout::German,
        scrollback: 2,
        bell: false,
        ..Default::default()
    };
    let (first, ports) = stand_in(Kind::Linux, stdio::sink());
    let (wakes, events) = wake_channel();
    let grid = |height| io::GridSize {
        size: SIZE,
        cell: xiu_core::grid::CellSize { width: 13, height },
    };
    let mut tab = Tab::start(
        4,
        grid(25),
        local(&first),
        wakes.clone(),
        Instant::now(),
        &mut crate::keyboard::Keyboard::default(),
        settings(Some(&prefs)),
    )
    .unwrap();
    let check = |tab: &mut Tab, starter: &OnceStarter, height: u32| {
        assert_eq!(*starter.tab.lock().unwrap(), Some(4), "for `xiu`");
        assert_eq!(*starter.folder.lock().unwrap(), prefs.folder);
        assert_eq!(tab.profile, "test shell");
        tab.state.with(|s| {
            assert_eq!(s.term.keyboard_saved_layout(), prefs.layout);
            s.term.advance(b"\x1b[16t");
            assert_eq!(
                s.term.take_replies(),
                format!("\x1b[6;{height};13t").as_bytes()
            );
            s.term.advance(&b"scroll\r\n".repeat(30));
            assert_eq!(s.term.scrollback().len(), 2);
        });
        assert!(!tab.ring_bell(100, false));
        assert!(!tab.ring_bell(400, true));
        assert!(!tab.flashing(400));
    };
    check(&mut tab, &first, 25);
    tab.resize(1, grid(26));
    check(&mut tab, &first, 26);
    assert!(tab.io_deadline().is_none());
    ports.output.send(Vec::new()).unwrap();
    ports.exit.send(Ended::Exit(0)).unwrap();
    while !tab.ended() {
        received(&events);
        tab.take_wake(0);
    }
    let (next, _ports) = stand_in(Kind::Linux, stdio::sink());
    tab.restart(grid(27), local(&next), wakes).unwrap();
    check(&mut tab, &next, 27);
}

#[test]
fn win32_restart_rebinds_capability_even_when_session_labels_and_tab_id_match() {
    for (before, after) in [
        (Kind::Conpty, Kind::Conpty),
        (Kind::Conpty, Kind::Linux),
        (Kind::Linux, Kind::Conpty),
    ] {
        let mut h = Harness::new(before);
        h.fed(b"\x1b[?9001h");
        h.wake();
        assert_eq!(
            h.tab.state.with(|s| s.term.modes().win32_input),
            before == Kind::Conpty
        );
        h.tab.toggle_osc52();
        h.output.send(vec![]).unwrap();
        h.exit.send(Ended::Exit(0)).unwrap();
        while !h.tab.ended() {
            h.wake();
        }
        let (next, ports) = stand_in(after, stdio::sink());
        let (wakes, events) = wake_channel();
        h.tab.restart(SIZE, local(&next), wakes).unwrap();
        assert_eq!(h.tab.id, 1);
        assert_eq!(h.tab.profile, "test shell");
        assert!(!h.tab.osc52());
        assert!(!h.tab.state.with(|s| s.term.modes().win32_input));
        ports.output.send(b"\x1b[?9001h".to_vec()).unwrap();
        received(&events);
        assert_eq!(
            h.tab.state.with(|s| s.term.modes().win32_input),
            after == Kind::Conpty
        );
    }
}

#[test]
fn enter_archives_the_screen_and_runs_the_next_shell_with_the_same_id() {
    let mut h = Harness::new(Kind::Linux);
    h.tab.toggle_osc52();
    assert!(h.tab.osc52());
    h.tab.write_osc52(0, "one\ntwo".into(), |_| true);
    h.fed(b"first session");
    h.wake();
    let (starter, ports) = stand_in(Kind::Linux, stdio::sink());
    let (wakes, events) = wake_channel();
    h.tab.restart(SIZE, local(&starter), wakes.clone()).unwrap();
    assert_eq!(starter.calls.load(Ordering::SeqCst), 0);
    h.output.send(Vec::new()).unwrap();
    h.exit.send(Ended::Exit(0)).unwrap();
    while !h.tab.ended() {
        h.wake();
    }
    struct LateFailure {
        starter: OnceStarter,
        running_reader: Mutex<Option<Session>>,
    }
    impl Starter for LateFailure {
        fn start(
            &self,
            tab: Option<u64>,
            size: Size,
            folder: &str,
            args: &[String],
        ) -> Result<Started, StartError> {
            self.starter.start(tab, size, folder, args)
        }
        fn connect(
            &self,
            child: Spawned,
            state: Arc<FairLock<TabState>>,
            wake: Notify,
        ) -> stdio::Result<Session> {
            // A later worker fails after the reader is already independently consuming output.
            *self.running_reader.lock().unwrap() = Some(self.starter.connect(child, state, wake)?);
            Err(stdio::ErrorKind::OutOfMemory.into())
        }
    }
    let (broken, ends) = stand_in(Kind::Linux, stdio::sink());
    let failure = LateFailure {
        starter: broken,
        running_reader: Mutex::new(None),
    };
    let before = screen(&h.tab);
    let (failed_wakes, failed_events) = wake_channel();
    ends.output.send(b"abandoned reader".to_vec()).unwrap();
    assert!(h.tab.restart(SIZE, local(&failure), failed_wakes).is_err());
    assert_eq!(received(&failed_events), UserEvent::PtyOutput { tab: 1 });
    assert!(h.tab.ended());
    assert_eq!(screen(&h.tab), before);
    ports.output.send(b"next session".to_vec()).unwrap();
    h.tab.restart(SIZE, local(&starter), wakes).unwrap();
    assert!(!h.tab.osc52());
    assert!(h.tab.program_copy(1000, "one\ntwo"));
    assert_eq!(h.tab.state.with(|s| s.history_epoch), 1);
    assert_eq!(starter.calls.load(Ordering::SeqCst), 1);
    assert!(h.tab.accepts_input());
    assert!(h.tab.state.with(|s| s.term.scrollback().len() >= 2));
    assert_eq!(received(&events), UserEvent::PtyOutput { tab: 1 });
    let text = screen(&h.tab);
    assert!(text.starts_with("next session"));
    assert!(!text.contains("first session"));
}

#[test]
fn a_shell_started_after_a_failed_write_gets_none_of_the_old_input() {
    let mut h = Harness::with_writer(Kind::Linux, FailingWriter);
    h.tab.session.key(b"old");
    while !h.wake().failed {}
    h.tab.session.key(b"older");
    h.output.send(Vec::new()).unwrap();
    h.exit.send(Ended::Exit(0)).unwrap();
    while !h.tab.ended() {
        h.wake();
    }
    let (writes, got) = mpsc::channel();
    let (starter, _ports) = stand_in(Kind::Linux, Writer(writes));
    let (wakes, _events) = wake_channel();
    h.tab.restart(SIZE, local(&starter), wakes).unwrap();
    assert!(h.tab.accepts_input());
    h.tab.session.key(b"new");
    assert_eq!(received(&got), b"new");
}

/// The emulator fails half way through a chunk: the terminal left behind is not one the window can read.
#[test]
fn a_failed_reader_leaves_a_terminal_that_can_be_read_ended_and_started_again() {
    use xiu_pty::session::Feed;
    let mut h = Harness::new(Kind::Linux);
    h.fed(b"\x1b[?2004hkept text\r\n\x1b[");
    h.wake();
    let epoch = h.tab.state.with(|s| {
        s.scroll.anchor = Some(0);
        s.failed();
        s.history_epoch
    });
    assert_eq!(epoch, 1);
    h.tab.events.lock().unwrap().push_back(Event::FeedFailed);
    let update = h.tab.take_wake(0);
    assert!(update.failed);
    assert_eq!(
        h.tab.status(),
        Some("reader failed: this tab takes no more input")
    );
    let text = screen(&h.tab);
    assert!(text.starts_with("kept text\n"), "{text}");
    assert!(
        text.contains("Xiu failed on this terminal's output"),
        "{text}"
    );
    h.tab.state.with(|s| {
        assert!(s.scroll.anchor.is_none());
        assert!(
            !s.term.modes().bracketed_paste,
            "nothing of the failed one's state is kept"
        );
    });
    h.tab.paste(0, "not sent");
    h.tab.ime_commit("nor this");
    h.output.send(Vec::new()).unwrap();
    h.exit.send(Ended::Exit(0)).unwrap();
    while !h.tab.ended() {
        h.wake();
    }
    assert_eq!(h.tab.status(), None, "the ended line says it now");
    assert!(screen(&h.tab).contains("the shell ended (exit 0)"));
    let (writes, got) = mpsc::channel();
    let (starter, _ports) = stand_in(Kind::Linux, Writer(writes));
    let (wakes, _events) = wake_channel();
    h.tab.restart(SIZE, local(&starter), wakes).unwrap();
    assert!(h.tab.accepts_input() && h.tab.status().is_none());
    h.tab.ime_commit("new");
    assert_eq!(received(&got), b"new");
    assert!(h.writes.try_recv().is_err());
}

/// The console host or the pty goes away in the middle of a frame, its program still there.
#[test]
fn a_tab_whose_output_ended_says_so_unless_its_program_ends_with_it() {
    let gone = Some("the terminal under its program failed: this tab takes no more input");
    for exits in [false, true] {
        let mut h = Harness::new(Kind::Conpty);
        h.fed(b"\x1b[?2026hhalf a fra");
        h.wake();
        h.output.send(Vec::new()).unwrap();
        h.wake();
        assert!(!h.tab.failed && h.tab.status().is_none());
        // the half frame is not held back for ever
        h.tab.poll_io(0, true);
        assert_eq!(h.tab.io_deadline(), Some(150));
        h.tab.poll_io(150, false);
        assert!(!h.tab.held(150));
        assert_eq!(h.tab.io_deadline(), Some(SILENT_AFTER));
        if exits {
            h.exit.send(Ended::Exit(0)).unwrap();
            h.wake();
            assert!(h.tab.ended() && h.tab.io_deadline().is_none());
        }
        h.tab.poll_io(SILENT_AFTER - 1, false);
        assert_eq!(h.tab.status(), None);
        assert_eq!(h.tab.poll_io(SILENT_AFTER, false), !exits);
        assert_eq!(h.tab.failed, !exits);
        assert_eq!(h.tab.status(), gone.filter(|_| !exits));
        assert_eq!(h.tab.io_deadline(), None);
        assert!(!h.tab.accepts_input());
        if !exits {
            // its program's end is still told, and the tab can be started again
            h.exit.send(Ended::Exit(3)).unwrap();
            h.wake();
            assert!(h.tab.ended() && h.tab.status().is_none());
        }
        assert_eq!(h.forced.load(Ordering::SeqCst), 0);
    }
}

struct FailingWriter;
impl Write for FailingWriter {
    fn write(&mut self, _: &[u8]) -> stdio::Result<usize> {
        Err(stdio::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> stdio::Result<()> {
        Ok(())
    }
}

#[test]
fn stand_in_session_records_no_program_or_input_content() {
    struct Capture(Mutex<Vec<String>>);
    static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));
    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            self.0
                .lock()
                .unwrap()
                .push(format!("{} {}", record.target(), record.args()));
        }
        fn flush(&self) {}
    }
    log::set_logger(&CAPTURE).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    let mut h = Harness::new(Kind::Linux);
    h.fed(
        b"private-grid-marker\x1b]2;private-title-marker\x07\x1b]52;c;cHJpdmF0ZS1vc2MtbWFya2Vy\x07",
    );
    h.wake();
    assert_eq!(h.tab.title, "private-title-marker");
    h.tab = crate::window::tests::receive_preedit(h.tab, "private-compose-marker");
    h.fed(&b"scroll\r\n".repeat(50));
    h.tab.scroll(super::scroll::Motion::PageUp);
    assert!(h.tab.state.with(|s| s.scroll.anchor.is_some()));
    assert_eq!(h.tab.viewer.discarded, 1);
    h.tab.paste(0, "private-paste-marker\nsecond-line");
    h.tab.answer_widget(0, xiu_core::menu::Action::Paste);
    assert_eq!(received(&h.writes), b"private-paste-marker\rsecond-line");
    h.running.lock().unwrap().as_mut().unwrap().push(Proc {
        pid: 72,
        name: "private-program-marker".into(),
        idle_helper: false,
    });
    h.tab.request_close(0, super::io::CloseTarget::Tab);
    h.tab.answer_widget(1, xiu_core::menu::Action::Cancel);
    assert!(h.tab.widget.is_none());
    h.tab.program_key(
        0,
        &xiu_term::key_event::RawKey {
            code: "KeyA",
            pressed: true,
            text: Some("private-key-marker"),
            ..Default::default()
        },
    );
    assert_eq!(received(&h.writes), b"private-key-marker");
    h.output.send(Vec::new()).unwrap();
    h.exit.send(Ended::Exit(42)).unwrap();
    while !h.tab.ended() {
        h.wake();
    }
    let records = CAPTURE.0.lock().unwrap().join("\n");
    assert!(records.contains("term.open:") && records.contains("term.end:"));
    assert!(records.contains("ime Preedit(") && records.contains("term.close:"));
    for marker in [
        "private-grid-marker",
        "private-title-marker",
        "private-osc-marker",
        "cHJpdmF0ZS1vc2MtbWFya2Vy",
        "private-paste-marker",
        "private-key-marker",
        "private-program-marker",
        "private-compose-marker",
    ] {
        assert!(!records.contains(marker));
    }
}

// Clipboard paths through the real session threads with no system clipboard.
mod clipboard {
    use super::*;
    use crate::input::{KeyContext, Platform, TabKey, route_tab_key};
    use crate::keyboard::Stroke;
    use winit::keyboard::ModifiersState;
    use xiu_core::menu::Action;
    use xiu_term::select::{Point, SelKind};

    fn ctrl(code: &str, logical: &str, shift: bool) -> Stroke {
        let mut mods = ModifiersState::CONTROL;
        if shift {
            mods |= ModifiersState::SHIFT;
        }
        Stroke {
            unshifted: None,
            code: code.into(),
            logical: logical.into(),
            text: None,
            scan: None,
            pressed: true,
            repeat: false,
            mods,
            altgr: false,
            caps: false,
            numlock: None,
        }
    }

    fn ctx(platform: Platform) -> KeyContext {
        KeyContext {
            platform,
            shown: true,
            tab_front: true,
            page: false,
            exclusive: false,
            alternate: false,
        }
    }

    #[test]
    fn keyboard_copy_takes_plain_text_with_wide_chars_and_ctrl_c_follows_the_selection() {
        let mut h = Harness::new(Kind::Linux);
        h.fed("\x1b[1;4;31m語e\u{301}\x1b[0m \x1b[7mz\x1b[0m!\r\n".as_bytes());
        h.wake();
        let has = || h.tab.state.with(|s| s.term.selection().is_some());
        let copy = ctrl("KeyC", "c", false);
        assert_eq!(
            route_tab_key(&copy, ctx(Platform::Windows), has),
            TabKey::Program
        );
        let text = h.tab.state.with(|s| {
            let line = s.term.first_line();
            s.term.select_start(Point { line, col: 0 }, SelKind::Chars);
            s.term.select_extend(Point { line, col: 4 });
            s.term.selection_text()
        });
        assert_eq!(text.as_deref(), Some("語e\u{301} z"));
        let has = || h.tab.state.with(|s| s.term.selection().is_some());
        assert_eq!(
            route_tab_key(&copy, ctx(Platform::Windows), has),
            TabKey::Copy
        );
        assert_eq!(
            route_tab_key(&copy, ctx(Platform::Unix), has),
            TabKey::Program
        );
        for (code, logical, shift) in [("KeyC", "C", true), ("Insert", "Insert", false)] {
            let key = ctrl(code, logical, shift);
            assert_eq!(
                route_tab_key(&key, ctx(Platform::Unix), || false),
                TabKey::Copy
            );
        }
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn a_clipboard_read_request_is_denied_without_a_reply() {
        let mut h = Harness::new(Kind::Linux);
        h.fed(b"\x1b]52;c;?\x07\x1b]52;p;?\x07");
        h.wake();
        h.tab.poll_io(1, true);
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn stale_consent_sends_under_the_bracketed_mode_current_at_approval() {
        let mut h = Harness::new(Kind::Linux);
        h.tab.paste(1, "one\ntwo\x1b");
        assert!(h.tab.widget.is_some());
        h.fed(b"\x1b[?2004h");
        h.wake();
        assert!(h.writes.try_recv().is_err());
        h.tab.answer_widget(2, Action::Paste);
        assert_eq!(received(&h.writes), b"\x1b[200~one\ntwo\x1b[201~");
        // Bracketed and not copied by the program lately: no question.
        h.tab.paste(3, "three\nfour");
        assert!(h.tab.widget.is_none());
        assert_eq!(received(&h.writes), b"\x1b[200~three\nfour\x1b[201~");
    }

    #[test]
    fn an_interrupted_question_is_never_approved_later() {
        let mut h = Harness::new(Kind::Linux);
        h.tab.paste(1, "rm -rf x\ny");
        h.tab.interrupt(2);
        assert_eq!(received(&h.writes), [3]);
        h.tab.answer_widget(3, Action::Paste);
        assert!(h.writes.try_recv().is_err());
        assert_eq!(h.tab.status(), Some("paste stopped: 10 bytes not sent"));
    }
}

// The shells' own bytes through a tab's threads. xiu-term's `tests/shell_editing.rs` says where the recordings come
// from and holds each checkpoint's screen; here the tab must show that same screen.
mod shell_editing {
    use super::*;
    use xiu_term::input::Mods;
    use xiu_term::key_event::{RawKey, Win32State};
    use xiu_term::recording::{Frame, Screen, read_frame};
    use xiu_term::select::{Point, SelKind};

    const BASH: &str = include_str!("../../../xiu-term/tests/shell/bash.jsonl");
    const PSREADLINE: &str = include_str!("../../../xiu-term/tests/shell/psreadline.jsonl");
    const CTRL: Mods = Mods {
        ctrl: true,
        ..Mods::NONE
    };

    fn ctrl(
        code: &'static str,
        logical: &'static str,
        scan: u32,
        virtual_key: u16,
    ) -> RawKey<'static> {
        RawKey {
            code,
            logical,
            scan: Some(scan),
            mods: CTRL,
            pressed: true,
            win32: Some(Win32State {
                virtual_key,
                left_ctrl: true,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn copied(h: &Harness) -> String {
        h.tab.state.with(|s| {
            let (first, last) = (s.term.first_line(), s.term.last_line());
            let col = s.term.cols() - 1;
            s.term.select_start(
                Point {
                    line: first,
                    col: 0,
                },
                SelKind::Chars,
            );
            s.term.select_extend(Point { line: last, col });
            let text = s.term.selection_text().unwrap();
            s.term.clear_selection();
            text.trim_end().to_string()
        })
    }

    /// Replays every session through a tab of its own and calls `at` at each checkpoint, `session/name`.
    fn replay(recording: &str, kind: Kind, bytewise: bool, mut at: impl FnMut(&str, &mut Harness)) {
        let mut input = recording.as_bytes();
        let mut tab: Option<(Harness, Screen)> = None;
        let mut session = String::new();
        let mut checkpoints = 0;
        while let Some(Frame { kind: k, data }) = read_frame(&mut input).unwrap() {
            let size = |s: &str| {
                let (c, r) = s.split_once('x').unwrap();
                (c.parse().unwrap(), r.parse().unwrap())
            };
            let text = || str::from_utf8(&data).unwrap();
            match k.as_str() {
                "b" => {
                    let (c, r) = size(text().split_once(' ').unwrap().1);
                    let mut h = Harness::new(kind);
                    h.tab.resize(0, Size::cells(c, r));
                    tab = Some((h, Screen::new(kind == Kind::Conpty, c, r)));
                }
                "o" => {
                    let (h, screen) = tab.as_mut().unwrap();
                    if bytewise {
                        data.iter().for_each(|b| h.fed(&[*b]));
                    } else {
                        h.fed(&data);
                    }
                    screen.advance(&data);
                }
                "r" => {
                    let (c, r) = size(text());
                    let (h, screen) = tab.as_mut().unwrap();
                    h.tab.resize(0, Size::cells(c, r));
                    screen.resize(c, r);
                }
                "n" => {
                    if let Some(name) = text().strip_prefix("session ") {
                        session = name.into();
                        continue;
                    }
                    let (h, screen) = tab.as_mut().unwrap();
                    let name = format!("{session}/{}", text());
                    assert_eq!(h.tab.state.with(|s| s.term.dump()), screen.dump(), "{name}");
                    // the editors ask nothing, so nothing is typed into them
                    assert!(h.writes.try_recv().is_err(), "{name}");
                    checkpoints += 1;
                    at(&name, h);
                }
                _ => {}
            }
        }
        assert!(checkpoints > 50);
    }

    #[test]
    fn bash_in_a_tab_edits_copies_and_takes_keys_and_paste() {
        for bytewise in [false, true] {
            let mut seen = 0;
            replay(BASH, Kind::Linux, bytewise, |name, h| match name {
                "ran-edited/ran" => {
                    seen += 1;
                    assert_eq!(
                        copied(h),
                        "$ echo abcd ijkl mn\nabcd ijkl mn\n$",
                        "the command and its output are two lines"
                    );
                }
                "edit/end" => {
                    seen += 1;
                    h.tab
                        .program_key(1, &ctrl("ArrowLeft", "ArrowLeft", 0xe04b, 37));
                    assert_eq!(received(&h.writes), b"\x1b[1;5D");
                    h.tab.program_key(2, &ctrl("KeyC", "c", 46, 67));
                    assert_eq!(received(&h.writes), [3]);
                }
                "multiline/ctrl-c-quote" => {
                    seen += 1;
                    h.tab.paste(1, "one\ntwo\nthree");
                    assert!(h.tab.widget.is_none());
                    assert_eq!(received(&h.writes), b"\x1b[200~one\ntwo\nthree\x1b[201~");
                }
                _ => {}
            });
            assert_eq!(seen, 3);
        }
    }

    #[test]
    fn psreadline_in_a_tab_edits_copies_and_takes_key_records() {
        for bytewise in [false, true] {
            let mut seen = 0;
            replay(PSREADLINE, Kind::Conpty, bytewise, |name, h| match name {
                "complete/ran-after-menu" => {
                    seen += 1;
                    assert_eq!(
                        copied(h),
                        "K:ready\nPS> echo 1;echo 2;echo 3\n1\n2\n3\nPS>",
                        "the closed menu's rows are lines of their own"
                    );
                }
                "history/ran-recalled" => {
                    seen += 1;
                    assert!(copied(h).ends_with("\nPS> echo hi\nhi\nPS>"));
                }
                "edit/end" => {
                    seen += 1;
                    h.tab
                        .program_key(1, &ctrl("ArrowLeft", "ArrowLeft", 0xe04b, 37));
                    assert_eq!(received(&h.writes), b"\x1b[37;75;0;1;264;1_");
                    h.tab.program_key(2, &ctrl("KeyC", "c", 46, 67));
                    assert_eq!(received(&h.writes), b"\x1b[67;46;3;1;8;1_");
                }
                _ => {}
            });
            assert_eq!(seen, 3);
        }
    }
}
