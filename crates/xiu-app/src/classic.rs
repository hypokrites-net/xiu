//! Classic mode: Xiu's terminal drawn as ANSI text inside the terminal it was started from, chosen by `--classic` or on
//! its own when no GPU adapter is found and standard output is a terminal.
//!
//! One shell in a pty, sized as the host; the host's input goes to it through `xiu_classic::input`, its output through
//! the emulator to `xiu_classic`'s renderer. The shell runs on a tab's own threads (`xiu_pty::session`), so neither a
//! shell that takes no input nor a pty that is slow to close holds up the main loop. The host is restored on every exit
//! path (the session's and raw mode's drops, and the panic hook), always before the pty's close is waited for.
//!
//! A failure ends Classic mode and is told ([`Seen::verdict`]). The shell is never started again on its own: a write
//! that fails is mostly a shell that just ended.

use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use xiu_classic::host;
use xiu_classic::input::HostInput;
use xiu_classic::{Depth, Frame, Session};
use xiu_pty::lifecycle::Kind;
use xiu_pty::rules::{Admit, Clock, FairLock, Reply, SystemClock};
use xiu_pty::session::{self, Feed};
use xiu_pty::{Size, Spawned};
use xiu_term::{Config, Event, Term};

use crate::recover::{EXIT_LIMIT, Watchdog};

/// Why Classic mode runs: the line printed before it starts.
#[derive(Debug, PartialEq, Eq)]
pub enum Why {
    Asked,
    NoAdapter(String),
}

impl Why {
    pub fn line(&self) -> String {
        match self {
            Why::Asked => {
                "liminal-xiu: Classic mode (--classic): drawing as text in this terminal".into()
            }
            Why::NoAdapter(why) => format!(
                "liminal-xiu: Classic mode: no GPU adapter ({why}), drawing as text in this terminal"
            ),
        }
    }
}

/// The window already searched for a surface-compatible adapter. Only probe again
/// after startup fails, to distinguish missing adapters from other window errors.
pub fn fallback<E>(
    window: Result<i32, E>,
    attach: impl FnOnce(),
    stdout_is_terminal: impl FnOnce() -> bool,
    adapter: impl FnOnce() -> Result<(), String>,
    run: impl FnOnce(Why) -> i32,
) -> Result<i32, E> {
    if window.is_ok() {
        return window;
    }
    attach();
    if stdout_is_terminal()
        && let Err(why) = adapter()
    {
        return Ok(run(Why::NoAdapter(why)));
    }
    window
}

/// `--classic` alone on the command line.
pub fn asked<S: AsRef<str>>(args: &[S]) -> bool {
    args.len() == 1 && args[0].as_ref() == "--classic"
}

/// How long a held input piece (a lone Escape) waits before it is sent as it is, and how often the size is read
/// where no signal says it changed.
const TICK: Duration = Duration::from_millis(30);

/// How long a failed write waits for the news that the shell ended, which makes it no failure.
const WRITE_GRACE: Duration = Duration::from_secs(1);

/// How long the closed shell is waited for, the host already restored.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// How many reads of the host's input wait for the main loop at most; the thread that reads it blocks then.
const QUEUE: usize = 64;

enum Msg {
    Input(Vec<u8>),
    /// There is something in the [`Mail`], or new output on the screen.
    Wake,
}

/// What the main loop is told once. Never queued behind input: a full queue wakes the loop as well as a message would.
enum Note {
    Pty(session::Event),
    /// The thread that reads the host's input panicked.
    InputFailed,
    /// The host's input cannot be read any more: its terminal is gone.
    InputLost(io::Error),
}

#[derive(Clone)]
struct Mail {
    notes: Arc<Mutex<Vec<Note>>>,
    wake: SyncSender<Msg>,
}

impl Mail {
    fn new() -> (Mail, Receiver<Msg>) {
        let (wake, rx) = mpsc::sync_channel(QUEUE);
        let notes = Arc::default();
        (Mail { notes, wake }, rx)
    }

    fn post(&self, note: Note) {
        if !matches!(note, Note::Pty(session::Event::Output)) {
            self.lock().push(note);
        }
        let _ = self.wake.try_send(Msg::Wake);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Note>> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Reads the host's input on its own thread. Its end does not end the shell; an error or a panic there does: a shell
/// that writes nothing would otherwise go on for ever behind a terminal that is gone.
fn read_input(mut input: Box<dyn Read + Send>, mail: Mail) {
    struct Told(Mail);
    impl Drop for Told {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.0.post(Note::InputFailed);
            }
        }
    }
    std::thread::spawn(move || {
        let mail = Told(mail);
        let mut buf = vec![0u8; 4096];
        loop {
            let n = match input.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return mail.0.post(Note::InputLost(e)),
            };
            if mail.0.wake.send(Msg::Input(buf[..n].to_vec())).is_err() {
                return;
            }
        }
    });
}

/// What was learned of the shell and of Xiu's own threads.
#[derive(Default)]
struct Seen {
    exited: bool,
    output_ended: bool,
    closed: bool,
    write_failed: bool,
    fault: Option<String>,
}

impl Seen {
    fn read(&mut self, mail: &Mail) {
        use session::Event::*;
        for note in mail.lock().drain(..) {
            match note {
                Note::Pty(Exited(_)) => self.exited = true,
                Note::Pty(OutputEnded) => self.output_ended = true,
                Note::Pty(Closed) => self.closed = true,
                Note::Pty(WriteFailed) => self.write_failed = true,
                Note::Pty(FeedFailed) => {
                    self.failed("an internal error while reading the shell's output")
                }
                Note::InputFailed => {
                    self.failed("an internal error while reading this terminal's input")
                }
                Note::InputLost(e) => self.failed(format!("this terminal's input was lost: {e}")),
                Note::Pty(Output | CloseIgnored) => {}
            }
        }
    }

    /// The first failure is the one told.
    fn failed(&mut self, why: impl Into<String>) {
        self.fault.get_or_insert_with(|| why.into());
    }

    fn verdict(self, pid: u32) -> Result<(), String> {
        let left = (!self.exited).then(|| {
            format!(
                "the shell (process {pid}) had not ended {} s after its close and may still run",
                CLOSE_GRACE.as_secs()
            )
        });
        match (self.fault, left) {
            (None, None) => Ok(()),
            (Some(why), None) | (None, Some(why)) => Err(why),
            (Some(why), Some(left)) => Err(format!("{why}; {left}")),
        }
    }
}

/// Runs Classic mode until the shell ends; the exit code.
pub fn run(why: Why) -> i32 {
    crate::console::say(&why.line());
    // the log writes to standard error, the very terminal being drawn on: off while Classic mode runs
    log::set_max_level(log::LevelFilter::Off);
    match session() {
        Ok(()) => 0,
        Err(e) => {
            crate::console::complain(&format!("liminal-xiu: Classic mode ended: {e}"));
            1
        }
    }
}

fn session() -> Result<(), String> {
    use crate::tab::Starter;
    // First, so it outlives all the rest.
    let _limit = Watchdog::start(host::end_requested, EXIT_LIMIT, force_exit);
    let told = |e: io::Error| e.to_string();
    let host = Host {
        out: host::output().map_err(told)?,
        input: Box::new(host::input().map_err(told)?),
        raw: host::RawMode::enter().map_err(told)?,
        size: host::size,
        resized: host::resized,
    };
    host::install_panic_hook();
    host::watch_resize();
    host::watch_exit();
    let cells = host::size().unwrap_or((80, 24));
    let started = crate::tab::SystemStarter
        .start(None, Size::cells(cells.0, cells.1), "", &[])
        .map_err(|e| e.notice())?;
    let clock = Arc::new(SystemClock::new());
    run_shell(host, cells, started.spawned, started.kind, clock)
}

/// The exit hangs, most likely on a terminal that takes no more output: the modes are put back without waiting for
/// it, and the process ends.
fn force_exit() {
    let attempt = |work: fn(), limit| {
        let (done, wait) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            work();
            drop(done);
        });
        let _ = wait.recv_timeout(Duration::from_millis(limit));
    };
    attempt(
        || {
            let mut out = host::output().ok();
            host::end_now(out.as_mut().map(|o| o as &mut dyn Write));
        },
        500,
    );
    attempt(host::restore, 200);
    attempt(
        || {
            crate::console::complain(
                "liminal-xiu: Classic mode took too long to close and was ended",
            )
        },
        200,
    );
    std::process::exit(1);
}

/// The host terminal's ends; the tests' are in memory.
struct Host<W, S, R> {
    out: W,
    input: Box<dyn Read + Send>,
    raw: host::RawMode,
    size: S,
    resized: R,
}

/// The emulator the session's reader feeds, under the lock the main loop draws from.
struct Screen(Term);

impl Feed for Screen {
    fn feed(&mut self, chunk: &[u8], replies: &mut Vec<Reply>) {
        self.0.advance(chunk);
        let bytes = self.0.take_replies();
        if !bytes.is_empty() {
            replies.push(bytes.into());
        }
    }
}

/// Runs the started shell on the host until it ends, the host asks for the end, or something fails.
fn run_shell<W: Write>(
    host: Host<W, impl FnMut() -> Option<(u16, u16)>, impl FnMut() -> bool>,
    cells: (u16, u16),
    spawned: Spawned,
    kind: Kind,
    clock: Arc<dyn Clock>,
) -> Result<(), String> {
    // Locals drop in reverse, on a panic too: the host's screen is left first, then the shell's close starts (it is
    // not waited for), then the modes go back.
    let raw = host.raw;
    let screen = Arc::new(FairLock::new(Screen(Term::new(Config {
        cols: cells.0.into(),
        rows: cells.1.into(),
        kind: crate::tab::emulator_kind(kind),
        version: xiu_command::VERSION.into(),
        ..Default::default()
    }))));
    let (mail, rx) = Mail::new();
    let told = mail.clone();
    let notify: session::Notify = Arc::new(move |event| told.post(Note::Pty(event)));
    let shell = session::Session::start(spawned, screen.clone(), notify, clock.clone())
        .map_err(|e| format!("the shell's threads could not start: {e}"))?;
    let mut seen = Seen::default();
    match Session::new(host.out, Depth::detect()) {
        Ok(surface) => {
            read_input(host.input, mail.clone());
            Loop {
                shell: &shell,
                screen: &screen,
                mail: &mail,
                rx: &rx,
                clock: &*clock,
                surface,
                size: host.size,
                resized: host.resized,
                cells,
            }
            .run(&mut seen); // the surface goes with it
        }
        Err(e) => seen.failed(format!("this terminal could not be drawn on: {e}")),
    }
    // From here on the exit is under way, and the watchdog's time runs.
    host::request_end();
    drop(raw);
    if shell.close().is_err() {
        seen.failed("the shell's close could not start");
    }
    let until = clock.now().saturating_add(CLOSE_GRACE);
    loop {
        seen.read(&mail);
        if (seen.exited && seen.closed) || clock.now() >= until {
            return seen.verdict(shell.pid());
        }
        let _ = rx.recv_timeout(TICK);
    }
}

struct Loop<'a, W: Write, S, R> {
    shell: &'a session::Session,
    screen: &'a FairLock<Screen>,
    mail: &'a Mail,
    rx: &'a Receiver<Msg>,
    clock: &'a dyn Clock,
    surface: Session<W>,
    size: S,
    resized: R,
    cells: (u16, u16),
}

impl<W, S, R> Loop<'_, W, S, R>
where
    W: Write,
    S: FnMut() -> Option<(u16, u16)>,
    R: FnMut() -> bool,
{
    fn run(mut self, seen: &mut Seen) {
        let mut keys = HostInput::new();
        // Input the shell has no room for. No more is read from the host until it is taken.
        let mut unsent = Vec::new();
        let mut write_failed_at = None;
        loop {
            let first = if unsent.is_empty() {
                self.rx.recv_timeout(TICK).ok()
            } else {
                std::thread::sleep(TICK);
                None
            };
            let quiet = first.is_none();
            let modes = self.screen.with(|s| s.0.input_modes());
            let mut next = first;
            while let Some(msg) = next.take() {
                if let Msg::Input(bytes) = msg {
                    unsent = keys.feed(&bytes, &modes);
                }
                self.offer(&mut unsent);
                if unsent.is_empty() {
                    next = self.rx.try_recv().ok();
                }
            }
            if quiet && unsent.is_empty() && keys.holding() {
                unsent = keys.flush(&modes);
            }
            self.offer(&mut unsent);

            seen.read(self.mail);
            // Asked to end from outside: the host may be back in its own modes already, so nothing more is drawn.
            if seen.fault.is_some() || host::end_requested() {
                return;
            }
            if let Err(e) = self.draw() {
                return seen.failed(format!("this terminal could not be drawn on: {e}"));
            }
            if seen.exited || seen.output_ended {
                return;
            }
            if seen.write_failed {
                let now = self.clock.now();
                if now.saturating_sub(*write_failed_at.get_or_insert(now)) >= WRITE_GRACE {
                    return seen.failed("the shell took no more input");
                }
            }
        }
    }

    fn offer(&self, unsent: &mut Vec<u8>) {
        if !unsent.is_empty() && self.shell.input(unsent) != Admit::Wait {
            unsent.clear();
        }
    }

    fn draw(&mut self) -> io::Result<()> {
        // a signal (Unix) or a size that changed (Windows polls): a host that reflowed is repainted in full
        let signalled = (self.resized)();
        if let Some(cells) = (self.size)()
            && (signalled || cells != self.cells)
        {
            self.cells = cells;
            self.screen
                .with(|s| s.0.resize(cells.0.into(), cells.1.into()));
            self.shell.resize(Size::cells(cells.0, cells.1));
            self.surface.invalidate();
        }
        let (events, frame, modes) = self.screen.with(|s| {
            // under the lock: output parsed after this frame wakes the loop again
            self.shell.frame_taken();
            let events = s.0.take_events();
            (events, Frame::from_term(&s.0), s.0.input_modes())
        });
        for event in events {
            match event {
                Event::Title(title) => self.surface.title(&title)?,
                Event::Bell => self.surface.bell()?,
                Event::Viewer(_) => {}
            }
        }
        self.surface.draw(&frame, &modes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::MutexGuard;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::Sender;
    use xiu_classic::render::{ENTER, LEAVE};
    use xiu_pty::{Ended, Proc, Pty};

    const S: Duration = Duration::from_secs(1);
    const REAL: Duration = Duration::from_secs(10);

    /// Raw mode's restore and the end request are the process's: one test at a time.
    fn host_state() -> MutexGuard<'static, ()> {
        static HOST: Mutex<()> = Mutex::new(());
        HOST.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stands still, so nothing times out under load; once `runs`, each read is a second later.
    #[derive(Default)]
    struct Steps {
        now: AtomicU64,
        runs: AtomicBool,
    }
    impl Clock for Steps {
        fn now(&self) -> Duration {
            let step = self.runs.load(Ordering::SeqCst).into();
            Duration::from_secs(self.now.fetch_add(step, Ordering::SeqCst))
        }
    }

    /// What happened to the host and the pty, in order.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);
    impl Log {
        fn push(&self, what: impl Into<String>) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(what.into());
        }
        fn all(&self) -> Vec<String> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    /// The host's output: enters and leaves are logged; `lost` fails every draw.
    struct Out {
        log: Log,
        lost: bool,
    }
    impl Write for Out {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            match buf {
                ENTER => self.log.push("enter"),
                LEAVE => self.log.push("leave"),
                _ if self.lost => return Err(io::ErrorKind::BrokenPipe.into()),
                _ => {}
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Reads what the test sends; an empty piece is the end, and a dropped sender leaves it open.
    struct Pieces(Receiver<Vec<u8>>);
    impl Read for Pieces {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Ok(piece) = self.0.recv() else {
                loop {
                    std::thread::park();
                }
            };
            assert_ne!(piece, b"panic", "the input's thread");
            match &piece[..] {
                b"broken off" => return Err(io::ErrorKind::Interrupted.into()),
                b"gone" => return Err(io::ErrorKind::BrokenPipe.into()),
                _ => {}
            }
            buf[..piece.len()].copy_from_slice(&piece);
            Ok(piece.len())
        }
    }

    /// The shell's input: what it takes; `Err` fails the write, and a dropped gate lets a stuck one go.
    struct Takes {
        got: Sender<Vec<u8>>,
        result: fn() -> io::Result<()>,
        stuck: Option<Receiver<()>>,
    }
    impl Write for Takes {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let _ = self.got.send(buf.to_vec());
            if let Some(gate) = &self.stuck {
                let _ = gate.recv();
            }
            (self.result)().map(|()| buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A shell that ends when told, or at its close unless it `ignores` that.
    struct Child {
        log: Log,
        exit: Sender<Ended>,
        ended: Mutex<Receiver<Ended>>,
        ignores: bool,
    }
    impl Pty for Child {
        fn pid(&self) -> u32 {
            71
        }
        fn resize(&self, _: Size) -> io::Result<()> {
            Ok(())
        }
        fn wait(&self) -> Ended {
            self.ended.lock().unwrap().recv().unwrap()
        }
        fn close(&self) {
            self.log.push("close");
            if !self.ignores {
                let _ = self.exit.send(Ended::Exit(0));
            }
        }
        fn running(&self) -> Option<Vec<Proc>> {
            None
        }
        fn end_forcibly(&self) -> io::Result<()> {
            panic!("a shell is never forced")
        }
        fn close_gated(&self) -> bool {
            false
        }
    }

    struct Rig {
        log: Log,
        clock: Arc<Steps>,
        keys: Sender<Vec<u8>>,
        output: Sender<Vec<u8>>,
        exit: Sender<Ended>,
        got: Receiver<Vec<u8>>,
        done: Receiver<std::thread::Result<Result<(), String>>>,
        _state: MutexGuard<'static, ()>,
    }

    #[derive(Default)]
    struct Fails {
        surface: bool,
        size: bool,
        write: Option<fn() -> io::Result<()>>,
        stuck: Option<Receiver<()>>,
        ignores_close: bool,
    }

    /// Classic mode on a host and a shell in memory, on its own thread.
    fn rig(fails: Fails) -> Rig {
        let state = host_state();
        let log = Log::default();
        let clock = Arc::new(Steps::default());
        let told = clock.clone();
        let (keys, input) = mpsc::channel();
        let (output, reader) = mpsc::channel();
        let (got_tx, got) = mpsc::channel();
        let (exit, ended) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        let spawned = Spawned::new(
            Box::new(Pieces(reader)),
            Box::new(Takes {
                got: got_tx,
                result: fails.write.unwrap_or(|| Ok(())),
                stuck: fails.stuck,
            }),
            Arc::new(Child {
                log: log.clone(),
                exit: exit.clone(),
                ended: Mutex::new(ended),
                ignores: fails.ignores_close,
            }),
        );
        let restored = log.clone();
        let host = Host {
            out: Out {
                log: log.clone(),
                lost: fails.surface,
            },
            input: Box::new(Pieces(input)),
            raw: host::RawMode::enter_with(|| Ok(Box::new(move || restored.push("restore"))))
                .unwrap(),
            size: move || {
                assert!(!fails.size, "while drawing");
                Some((80, 24))
            },
            resized: || false,
        };
        std::thread::spawn(move || {
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_shell(host, (80, 24), spawned, Kind::Linux, told)
            }));
            let _ = done_tx.send(ran);
        });
        Rig {
            log,
            clock,
            keys,
            output,
            exit,
            got,
            done,
            _state: state,
        }
    }

    impl Rig {
        fn end(&self) -> Result<(), String> {
            self.done
                .recv_timeout(REAL)
                .expect("Classic mode did not end")
                .expect("it panicked")
        }

        fn wait_for(&self, what: &str) {
            let started = std::time::Instant::now();
            while !self.log.all().contains(&what.into()) {
                assert!(started.elapsed() < REAL, "{:?}", self.log.all());
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn a_shell_that_ends_leaves_the_host_restored_and_no_complaint() {
        let r = rig(Fails::default());
        r.keys.send(b"exit\r".to_vec()).unwrap();
        assert_eq!(r.got.recv_timeout(REAL).unwrap(), b"exit\r");
        r.exit.send(Ended::Exit(0)).unwrap();
        assert_eq!(r.end(), Ok(()));
        assert_eq!(r.log.all(), ["enter", "leave", "restore", "close"]);
    }

    #[test]
    fn a_lost_terminal_is_told_and_its_shell_closed() {
        let r = rig(Fails {
            surface: true,
            ..Default::default()
        });
        let why = r.end().unwrap_err();
        assert!(
            why.starts_with("this terminal could not be drawn on: "),
            "{why}"
        );
        assert!(!why.contains("still run"), "{why}");
        assert_eq!(r.log.all(), ["enter", "leave", "restore", "close"]);
    }

    #[test]
    fn a_panic_while_drawing_leaves_the_screen_restores_the_modes_and_closes_the_shell() {
        let r = rig(Fails {
            size: true,
            ..Default::default()
        });
        assert!(r.done.recv_timeout(REAL).unwrap().is_err());
        r.wait_for("close");
        // the closer runs on its own thread, so only the host's own order is fixed
        let host: Vec<_> = r.log.all().into_iter().filter(|e| e != "close").collect();
        assert_eq!(host, ["enter", "leave", "restore"]);
    }

    #[test]
    fn a_shell_that_takes_no_input_and_ignores_its_close_holds_nothing_up() {
        let (_gate, stuck) = mpsc::channel();
        let r = rig(Fails {
            stuck: Some(stuck),
            ignores_close: true,
            ..Default::default()
        });
        r.keys.send(b"a".to_vec()).unwrap();
        r.got.recv_timeout(REAL).unwrap();
        // more than the shell's queue holds, twice: the second waits in the loop
        for _ in 0..600 {
            r.keys.send(vec![b'x'; 4096]).unwrap();
        }
        host::request_end();
        r.wait_for("close");
        r.clock.runs.store(true, Ordering::SeqCst);
        assert_eq!(
            r.end().unwrap_err(),
            "the shell (process 71) had not ended 2 s after its close and may still run"
        );
        assert_eq!(r.log.all(), ["enter", "leave", "restore", "close"]);
    }

    #[test]
    fn a_failed_write_is_told_unless_the_shell_had_just_ended() {
        let fails = || Fails {
            write: Some(|| Err(io::ErrorKind::BrokenPipe.into())),
            ..Default::default()
        };
        let r = rig(fails());
        r.keys.send(b"a".to_vec()).unwrap();
        // the shell's end may still be on its way
        assert!(r.done.recv_timeout(Duration::from_millis(300)).is_err());
        r.exit.send(Ended::Exit(0)).unwrap();
        assert_eq!(r.end(), Ok(()));
        drop(r);
        let r = rig(fails());
        r.keys.send(b"a".to_vec()).unwrap();
        r.got.recv_timeout(REAL).unwrap();
        // time runs only until the failure is told: the close is not to time out as well
        r.clock.runs.store(true, Ordering::SeqCst);
        r.wait_for("leave");
        r.clock.runs.store(false, Ordering::SeqCst);
        let why = r.end().unwrap_err();
        assert!(why.starts_with("the shell took no more input"), "{why}");
    }

    #[test]
    fn a_panic_on_the_inputs_thread_ends_classic_mode_and_is_told() {
        let r = rig(Fails::default());
        r.keys.send(b"panic".to_vec()).unwrap();
        assert_eq!(
            r.end().unwrap_err(),
            "an internal error while reading this terminal's input"
        );
        // the input's plain end is no failure: the shell goes on
        drop(r);
        let r = rig(Fails::default());
        r.keys.send(Vec::new()).unwrap();
        r.output.send(b"still here".to_vec()).unwrap();
        assert!(r.done.recv_timeout(Duration::from_millis(200)).is_err());
        r.exit.send(Ended::Exit(0)).unwrap();
        assert_eq!(r.end(), Ok(()));
    }

    #[test]
    fn a_terminal_whose_input_is_gone_ends_classic_mode_even_if_the_shell_is_silent() {
        let r = rig(Fails::default());
        r.keys.send(b"broken off".to_vec()).unwrap();
        r.keys.send(b"a".to_vec()).unwrap();
        assert_eq!(r.got.recv_timeout(REAL).unwrap(), b"a");
        r.keys.send(b"gone".to_vec()).unwrap();
        let why = r.end().unwrap_err();
        assert!(why.starts_with("this terminal's input was lost: "), "{why}");
        assert_eq!(r.log.all(), ["enter", "leave", "restore", "close"]);
    }

    #[test]
    fn news_reach_the_loop_however_full_its_queue_is() {
        let (mail, rx) = Mail::new();
        for _ in 0..QUEUE {
            mail.wake.try_send(Msg::Input(vec![0; 16])).unwrap();
        }
        // the bound: the thread that reads the host's input blocks here
        assert!(matches!(
            mail.wake.try_send(Msg::Wake),
            Err(mpsc::TrySendError::Full(_))
        ));
        mail.post(Note::Pty(session::Event::Exited(Ended::Exit(0))));
        let mut seen = Seen::default();
        seen.read(&mail);
        assert!(seen.exited && rx.recv_timeout(S).is_ok());
    }

    #[test]
    fn the_first_failure_is_told_and_a_shell_left_running_with_it() {
        let (mail, _rx) = Mail::new();
        mail.post(Note::Pty(session::Event::FeedFailed));
        mail.post(Note::InputFailed);
        let mut seen = Seen::default();
        seen.read(&mail);
        assert_eq!(
            seen.verdict(9).unwrap_err(),
            "an internal error while reading the shell's output; the shell (process 9) had not \
             ended 2 s after its close and may still run"
        );
    }

    #[test]
    fn classic_is_asked_by_its_switch_alone() {
        assert!(asked(&["--classic"]));
        assert!(!asked(&["--classic", "--no-animation"]));
        assert!(!asked::<&str>(&[]));
        assert!(!asked(&["--version"]));
    }

    #[test]
    fn fallback_attaches_before_testing_stdout() {
        let attached = std::cell::Cell::new(false);
        let result = fallback(
            Err("startup"),
            || attached.set(true),
            || attached.get(),
            || Err("Vulkan: none; OpenGL: none".into()),
            |why| {
                assert_eq!(why, Why::NoAdapter("Vulkan: none; OpenGL: none".into()));
                7
            },
        );
        assert_eq!(result, Ok(7));
    }

    #[test]
    fn successful_window_skips_the_fallback_probe() {
        let result = fallback(
            Ok::<_, ()>(0),
            || {},
            || true,
            || panic!("second search"),
            |_| panic!(),
        );
        assert_eq!(result, Ok(0));
    }

    #[test]
    fn fallback_preserves_other_startup_errors() {
        let error = Err("startup");
        assert_eq!(
            fallback(error, || {}, || true, || Ok(()), |_| panic!()),
            error
        );
        assert_eq!(
            fallback(
                error,
                || {},
                || false,
                || panic!("redirected"),
                |_| panic!()
            ),
            error
        );
    }

    #[test]
    fn the_line_says_why() {
        assert!(Why::Asked.line().contains("--classic"));
        assert!(
            Why::NoAdapter("Vulkan: x".into())
                .line()
                .contains("no GPU adapter (Vulkan: x)")
        );
    }
}
