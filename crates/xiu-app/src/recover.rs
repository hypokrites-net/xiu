//! What follows a failure: a panic contained where the rest can go on, the renderer started again a bounded
//! number of times, a small file that says where it failed, and a limit on how long an exit may take.
//!
//! A panic's own words can quote what was on the screen, so they are neither logged from here nor kept: the panic
//! hook has already printed them to standard error. Only those of the graphics library are kept, which are about
//! pipelines and sizes.

use std::cell::Cell;
use std::io;
use std::panic::{AssertUnwindSafe, Location, PanicHookInfo, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::time::Duration;

use xiu_core::RenderBackend;
use xiu_render::{GraphicsError, GraphicsFault};

/// What kind of failure it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A panic.
    Internal,
    Graphics(GraphicsFault),
    DeviceLost,
    SurfaceLost,
    /// The surface took no first frame.
    NotPresented,
}

impl Kind {
    pub(crate) fn words(self) -> &'static str {
        match self {
            Kind::Internal => "an internal error",
            Kind::Graphics(GraphicsFault::OutOfMemory) => "the graphics memory ran out",
            Kind::Graphics(GraphicsFault::WrongCall) => "a wrong graphics call",
            Kind::Graphics(GraphicsFault::Internal) => "an error in the graphics library",
            Kind::DeviceLost => "the graphics device was lost",
            Kind::SurfaceLost => "the window's surface was lost",
            Kind::NotPresented => "the first frame could not be shown",
        }
    }
}

/// One failure, without anything that was on the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fault {
    pub(crate) kind: Kind,
    /// The file of the source and the line.
    pub(crate) place: String,
    /// What the graphics library said, if it was its error.
    pub(crate) words: Option<String>,
}

impl From<GraphicsError> for Fault {
    fn from(error: GraphicsError) -> Self {
        Fault {
            kind: Kind::Graphics(error.fault),
            place: place(error.place),
            words: Some(error.words),
        }
    }
}

impl Fault {
    /// A failure that the caller's line noticed.
    #[track_caller]
    pub(crate) fn here(kind: Kind) -> Self {
        Fault {
            kind,
            place: place(Location::caller()),
            words: None,
        }
    }

    fn of_panic(info: &PanicHookInfo<'_>) -> Self {
        let file = info.location().map(|at| source_file(at.file()));
        let library = file.as_deref().is_some_and(of_graphics_library);
        let payload = info.payload();
        let said = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied());
        Fault {
            place: info.location().map_or(UNKNOWN.into(), place),
            words: said.filter(|_| library).map(xiu_render::errors::cut),
            ..Self::unknown()
        }
    }

    fn unknown() -> Self {
        Fault {
            kind: Kind::Internal,
            place: UNKNOWN.into(),
            words: None,
        }
    }
}

const UNKNOWN: &str = "not known";

fn place(at: &Location<'_>) -> String {
    format!("{}:{}", source_file(at.file()), at.line())
}

/// The file of the source without the folders of the computer that Xiu was built on: `crates/xiu-app/src/notice.rs`,
/// `wgpu-1.2.3/src/lib.rs`, `library/core/src/cell.rs`.
fn source_file(file: &str) -> String {
    let file = file.replace('\\', "/");
    if let Some((_, rest)) = file.split_once("/registry/src/") {
        return rest.split_once('/').map_or(rest, |(_, rest)| rest).into();
    }
    // Of Rust itself, as it was built or as its source is installed: any other `library` is a folder of somebody's.
    let of_rust = file.starts_with("/rustc/") || file.contains("/src/rust/library/");
    let folder = if of_rust { "/library/" } else { "/crates/" };
    if let Some(at) = file.rfind(folder) {
        return file[at + 1..].into();
    }
    if file.starts_with('/') || file.contains(':') {
        return file.rsplit('/').next().unwrap_or_default().into();
    }
    file
}

/// Whether [`source_file`]'s `file` is the graphics library's own.
fn of_graphics_library(file: &str) -> bool {
    ["wgpu-", "naga-"].iter().any(|name| file.starts_with(name))
}

thread_local! {
    /// The latest panic of this thread.
    static LATEST: Cell<Option<Fault>> = const { Cell::new(None) };
}

/// From now on each panic leaves its place for [`guarded`], before the hook that was there runs.
fn note_panics() {
    static ONCE: Once = Once::new();
    if std::thread::panicking() {
        return; // the hook cannot be changed now
    }
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let fault = Fault::of_panic(info);
            let _ = LATEST.try_with(|latest| latest.set(Some(fault)));
            before(info);
        }));
    });
}

/// Runs `work`; where it panicked, if it did. The caller drops or replaces what the panic may have left half done.
pub(crate) fn guarded<T>(work: impl FnOnce() -> T) -> Result<T, Fault> {
    note_panics();
    LATEST.take();
    catch_unwind(AssertUnwindSafe(work)).map_err(|_| LATEST.take().unwrap_or_else(Fault::unknown))
}

/// The file about the latest failure, in the folder of the settings.
pub(crate) const TRACE_FILE: &str = "crash.txt";

/// What a user can send after a failure: one small file, which the next failure replaces.
#[derive(Default)]
pub(crate) struct Trace {
    /// None where the account has no folder for settings. Then nothing is written.
    pub(crate) folder: Option<PathBuf>,
    /// What the latest renderer draws with.
    pub(crate) backend: Option<RenderBackend>,
    last: Option<(Fault, Option<PathBuf>)>,
}

impl Trace {
    /// Writes `fault` down. Where that cannot be done everything else goes on.
    pub(crate) fn keep(&mut self, fault: Fault) {
        log::error!("{} at {}", fault.kind.words(), fault.place);
        let text = self.text(&fault, &xiu_core::stamp::now());
        let file = self.folder.as_deref().and_then(|folder| {
            replace(folder, &text)
                .inspect_err(|e| log::warn!("{TRACE_FILE} could not be written: {e}"))
                .ok()
        });
        self.last = Some((fault, file));
    }

    fn text(&self, fault: &Fault, time: &str) -> String {
        let backend = self.backend.map_or("none".into(), |b| b.to_string());
        let mut text = format!(
            "time: {time}\nversion: {}\nfailure: {}\nplace: {}\nbackend: {backend}\n",
            xiu_command::VERSION,
            fault.kind.words(),
            fault.place,
        );
        if let Some(words) = &fault.words {
            text.push_str(&format!("graphics library: {words}\n"));
        }
        text
    }

    /// The place of the latest failure, and its file if there is one: a line each, for the notice Xiu draws on Linux.
    #[cfg(any(test, target_os = "linux"))]
    pub(crate) fn lines(&self) -> Vec<String> {
        let Some((fault, file)) = &self.last else {
            return Vec::new();
        };
        let mut lines = vec![fault.place.clone()];
        lines.extend(file.as_ref().map(|file| file.display().to_string()));
        lines
    }

    /// The same in words, for a notice.
    pub(crate) fn words(&self) -> String {
        let Some((fault, file)) = &self.last else {
            return String::new();
        };
        let at = format!("It failed at {} ({}).", fault.place, fault.kind.words());
        match file {
            Some(file) => format!(
                "{at} The file {} says so too, and nothing of what was on the screen: you can send it.",
                file.display()
            ),
            None => at,
        }
    }
}

/// Puts `text` in the place of the file of the failure before. Only its owner reads it on Linux.
fn replace(folder: &Path, text: &str) -> io::Result<PathBuf> {
    use std::io::Write;
    let mut folders = std::fs::DirBuilder::new();
    folders.recursive(true);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        folders.mode(0o700);
        options.mode(0o600);
    }
    folders.create(folder)?;
    let file = folder.join(TRACE_FILE);
    // Another window may fail at the same moment.
    let fresh = folder.join(format!("crash-{}.new", std::process::id()));
    let written = options
        .open(&fresh)
        .and_then(|mut new| new.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&fresh, &file));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&fresh);
        return Err(e);
    }
    Ok(file)
}

/// When a failed renderer is started again, on the caller's clock.
#[derive(Default)]
pub(crate) struct Rebuild {
    tries: u32,
    failed_at: Duration,
    due: Option<Duration>,
}

impl Rebuild {
    /// How many times in a row the renderer is started again before the window gives up.
    /// The first try is made at once, the next after 1 s, and each later one after twice the wait before: 31 s
    /// in all, so a driver that resets or is replaced has time to come back.
    pub(crate) const TRIES: u32 = 6;
    /// After this long without a failure the tries start over.
    const STEADY: Duration = Duration::from_secs(60);

    /// Drawing failed: whether it is tried again ([`Rebuild::due`]), or given up.
    pub(crate) fn failed(&mut self, now: Duration) -> bool {
        if now.saturating_sub(self.failed_at) >= Self::STEADY {
            self.tries = 0;
        }
        self.failed_at = now;
        self.due = None;
        if self.tries == Self::TRIES {
            return false;
        }
        let pause = (1u64 << self.tries) >> 1;
        self.due = Some(now.saturating_add(Duration::from_secs(pause)));
        self.tries += 1;
        true
    }

    pub(crate) fn due(&self) -> Option<Duration> {
        self.due
    }

    /// Whether the renderer is to be started now; asked once for each try.
    pub(crate) fn take_due(&mut self, now: Duration) -> bool {
        self.due.take_if(|due| now >= *due).is_some()
    }
}

/// Ends an exit that hangs (a device that never answers, an output nobody reads). Dropped, it does nothing.
pub(crate) struct Watchdog {
    _armed: SyncSender<()>,
}

/// How long an exit may take before [`Watchdog`] ends it.
pub(crate) const EXIT_LIMIT: Duration = Duration::from_secs(5);

/// How often the watchdog asks whether the exit has begun.
const POLL: Duration = Duration::from_millis(100);

impl Watchdog {
    /// Watches from its own thread: once `leaving` says so, `force` runs unless this is dropped within `limit`.
    pub(crate) fn start(
        leaving: impl Fn() -> bool + Send + 'static,
        limit: Duration,
        force: impl FnOnce() + Send + 'static,
    ) -> Option<Self> {
        let (armed, dropped) = mpsc::sync_channel::<()>(0);
        let watch = move || {
            while !leaving() {
                if dropped.recv_timeout(POLL) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
            if dropped.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                force();
            }
        };
        std::thread::Builder::new()
            .name("xiu-watchdog".into())
            .spawn(watch)
            .inspect_err(|_| log::warn!("the exit's watchdog could not start"))
            .ok()?;
        Some(Self { _armed: armed })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    const S: Duration = Duration::from_secs(1);

    /// A folder of its own for one test, gone with it.
    pub(crate) struct Folder(pub(crate) PathBuf);

    impl Folder {
        pub(crate) fn new(name: &str) -> Self {
            let folder = format!("xiu-trace-{name}-{}", std::process::id());
            Self(std::env::temp_dir().join(folder))
        }

        pub(crate) fn trace(&self) -> Trace {
            Trace {
                folder: Some(self.0.clone()),
                ..Trace::default()
            }
        }

        pub(crate) fn text(&self) -> String {
            std::fs::read_to_string(self.0.join(TRACE_FILE)).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_panic_leaves_its_place_in_one_file_and_none_of_its_words() {
        let folder = Folder::new("panic");
        let mut trace = folder.trace();
        trace.backend = Some(RenderBackend::Vulkan);
        let typed = "my-password".to_string();
        let line = line!() + 1;
        let fault = guarded(|| panic!("cannot draw {typed}")).unwrap_err();
        let place = format!("crates/xiu-app/src/recover.rs:{line}");
        assert_eq!((fault.kind, &fault.place), (Kind::Internal, &place));
        trace.keep(fault);
        let text = folder.text();
        assert!(!text.contains("password"), "{text}");
        assert!(text.starts_with("time: 2"), "{text}");
        for part in [
            format!("version: {}\n", xiu_command::VERSION),
            format!("place: {place}\n"),
            "failure: an internal error\n".into(),
            "backend: Vulkan\n".into(),
        ] {
            assert!(text.contains(&part), "{part} is not in {text}");
        }
        let file = folder.0.join(TRACE_FILE).display().to_string();
        assert_eq!(trace.lines(), [place.clone(), file.clone()]);
        assert!(trace.words().contains(&place) && trace.words().contains(&file));
        // The next failure takes its place, and nothing else is left in the folder.
        trace.keep(Fault::here(Kind::DeviceLost));
        assert!(folder.text().contains("the graphics device was lost"));
        assert!(!folder.text().contains(&place));
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 1);
    }

    #[test]
    fn the_graphics_library_s_words_are_kept_and_cut() {
        let folder = Folder::new("graphics");
        let mut trace = folder.trace();
        let errors = xiu_render::Errors::default();
        for (fault, told) in [
            (GraphicsFault::OutOfMemory, "the graphics memory ran out"),
            (GraphicsFault::WrongCall, "a wrong graphics call"),
            (GraphicsFault::Internal, "an error in the graphics library"),
        ] {
            errors.report(fault, &format!("a pipeline\n{}", "x".repeat(900)));
            trace.keep(errors.take().unwrap().into());
            let text = folder.text();
            assert!(text.contains(&format!("failure: {told}\n")), "{text}");
            let (_, words) = text.split_once("graphics library: ").unwrap();
            assert!(words.starts_with("a pipeline xxx"));
            assert_eq!(words.trim_end().chars().count(), 500);
        }
    }

    #[test]
    fn a_folder_that_cannot_be_written_harms_nothing() {
        let folder = Folder::new("blocked");
        std::fs::create_dir_all(&folder.0).unwrap();
        let file = folder.0.join("a-file");
        std::fs::write(&file, "kept").unwrap();
        // Below a file there is no folder, and a folder stands where the trace would be.
        std::fs::create_dir_all(folder.0.join(TRACE_FILE).join("full")).unwrap();
        for at in [Some(file.join("below")), Some(folder.0.clone()), None] {
            let mut trace = Trace {
                folder: at,
                ..Trace::default()
            };
            trace.keep(Fault::here(Kind::SurfaceLost));
            assert_eq!(trace.lines().len(), 1, "no file is named");
            assert!(trace.words().contains("recover.rs:"));
            assert!(!trace.words().contains(TRACE_FILE));
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "kept");
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 2);
    }

    #[test]
    fn a_place_names_no_folder_of_the_computer_that_built_it() {
        for (file, kept) in [
            (
                r"crates\xiu-app\src\window.rs",
                "crates/xiu-app/src/window.rs",
            ),
            (
                r"C:\Users\someone\.cargo\registry\src\index.crates.io-1\wgpu-30.0.2\src\lib.rs",
                "wgpu-30.0.2/src/lib.rs",
            ),
            (
                "/rustc/0123abc/library/core/src/cell.rs",
                "library/core/src/cell.rs",
            ),
            (
                "/home/someone/xiu/crates/xiu-app/src/tab.rs",
                "crates/xiu-app/src/tab.rs",
            ),
            (r"D:\someone\build\generated.rs", "generated.rs"),
            ("/mnt/library/someone/generated.rs", "generated.rs"),
        ] {
            assert_eq!(source_file(file), kept);
            assert_eq!(of_graphics_library(kept), file.contains("wgpu"));
        }
    }

    #[test]
    fn a_failure_told_is_the_one_that_ended_the_work() {
        // One contained inside the work is not the work's own.
        let inner = guarded(|| {
            assert!(guarded(|| panic!("this panic is the test's")).is_err());
            7
        });
        assert_eq!(inner, Ok(7));
        let line = line!() + 3;
        let outer = guarded(|| {
            let _ = guarded(|| panic!("this panic is the test's"));
            panic!("this panic is the test's")
        });
        let outer: Result<(), Fault> = outer;
        assert!(outer.unwrap_err().place.ends_with(&format!(":{line}")));
    }

    #[test]
    fn a_renderer_is_started_again_at_once_then_after_growing_pauses_then_given_up() {
        let mut r = Rebuild::default();
        assert!(!r.take_due(S));
        assert!(r.failed(S));
        assert!(r.take_due(S));
        assert!(!r.take_due(S), "one start for each failure");
        let mut now = S;
        for pause in [1, 2, 4, 8, 16] {
            assert!(r.failed(now));
            assert!(!r.take_due(now));
            now += pause * S;
            assert_eq!(r.due(), Some(now));
            assert!(r.take_due(now));
        }
        assert!(!r.failed(now));
        assert_eq!((r.due(), now), (None, 32 * S));
    }

    #[test]
    fn a_minute_without_a_failure_starts_the_tries_over() {
        let mut r = Rebuild::default();
        for n in 0..10 {
            assert!(r.failed(S * 60 * (n + 1)));
            assert_eq!(r.due(), Some(S * 60 * (n + 1)));
        }
    }

    #[test]
    fn the_watchdog_forces_only_an_exit_that_has_begun_and_overruns() {
        let leaving = Arc::new(AtomicBool::new(false));
        let (forced, force) = mpsc::channel();
        let asked = leaving.clone();
        let _watch = Watchdog::start(
            move || asked.load(Ordering::SeqCst),
            Duration::ZERO,
            move || forced.send(()).unwrap(),
        )
        .unwrap();
        assert!(force.recv_timeout(3 * POLL).is_err());
        leaving.store(true, Ordering::SeqCst);
        force.recv_timeout(5 * S).unwrap();
    }

    #[test]
    fn an_exit_within_the_limit_is_never_forced() {
        for begun in [false, true] {
            let (forced, force) = mpsc::channel::<()>();
            let watch = Watchdog::start(
                move || begun,
                Duration::from_secs(3600),
                move || forced.send(()).unwrap(),
            );
            drop(watch.unwrap());
            // the thread ends, and its `force` is dropped unused
            assert_eq!(
                force.recv_timeout(5 * S),
                Err(RecvTimeoutError::Disconnected)
            );
        }
    }
}
