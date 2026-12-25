//! The host terminal itself: its input and output, raw mode, its size and its resizes, and the restore on every exit
//! path. The only I/O of this crate; nothing here starts a process.
//!
//! [`RawMode::enter`] keeps what it changed in one place, so [`restore`] (its drop, and the panic hook of
//! [`install_panic_hook`]) puts the host back whichever way Classic mode ends.

use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// What puts the host's modes back as they were before raw mode: run once, by [`restore`].
pub type Restore = Box<dyn FnOnce() + Send>;

/// The restore of the host's settings before raw mode, taken by [`restore`].
static SAVED: Mutex<Option<Restore>> = Mutex::new(None);

/// Set when Classic mode must end: an exit signal (SIGTERM, SIGQUIT, SIGHUP, SIGINT), the console closing, or a panic on any
/// thread. The main loop reads it each tick and ends the session, so the normal drops restore the host.
static END: AtomicBool = AtomicBool::new(false);

/// The host in raw mode while this lives.
pub struct RawMode(());

impl RawMode {
    /// Raw mode on the host (no echo, no line editing, no signals from keys: Ctrl+C reaches the inner program).
    pub fn enter() -> io::Result<RawMode> {
        RawMode::enter_with(|| {
            let saved = imp::enter()?;
            Ok(Box::new(move || imp::restore(saved)) as Restore)
        })
    }

    /// Raw mode through `enter`, which changes the host and returns what puts it back: the seam the tests record
    /// through. A new raw mode also clears an earlier end request.
    pub fn enter_with(enter: impl FnOnce() -> io::Result<Restore>) -> io::Result<RawMode> {
        let undo = enter()?;
        *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = Some(undo);
        END.store(false, Ordering::SeqCst);
        Ok(RawMode(()))
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        restore();
    }
}

/// Puts the host's modes back as they were before [`RawMode::enter`]; once, whoever calls first.
pub fn restore() {
    let undo = SAVED.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(undo) = undo {
        undo();
    }
}

/// Asks the main loop to end the session (async-signal-safe: one atomic store).
pub fn request_end() {
    END.store(true, Ordering::SeqCst);
}

/// Whether Classic mode must end (see [`request_end`]).
pub fn end_requested() -> bool {
    END.load(Ordering::SeqCst)
}

/// The host put back at once, for a path that may not unwind (a panic, the console closing): the host's screen left
/// ([`crate::render::LEAVE`]) on `out`, its modes restored, and the main loop asked to end.
pub fn end_now(out: Option<&mut dyn Write>) {
    if let Some(out) = out {
        let _ = out.write_all(crate::render::LEAVE);
        let _ = out.flush();
    }
    restore();
    request_end();
}

/// On a panic on any thread: [`end_now`] before the message prints, so the main loop does not go on drawing on a
/// host in cooked mode.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut out = output().ok();
        end_now(out.as_mut().map(|o| o as &mut dyn Write));
        previous(info);
    }));
}

/// Starts watching for the signals and events that end Classic mode: SIGTERM, SIGQUIT, SIGHUP and SIGINT on Unix (each
/// only sets the end flag; raw mode makes Ctrl+C a key, so a SIGINT comes from outside); the console closing, a log-off or a shutdown on Windows (the host restored there and then,
/// since the process is ended when the handler returns).
pub fn watch_exit() {
    imp::watch_exit();
}

/// Whether a Windows console control event ends Classic mode: close, log-off and shutdown do; Ctrl+C and Ctrl+Break
/// do not (raw mode sends Ctrl+C to the inner program as a key; Windows makes a signal of Ctrl+Break in every mode).
pub fn closing_event(event: u32) -> bool {
    matches!(event, 2 | 5 | 6)
}

/// The host's size in cells (columns, rows), if it can be read.
pub fn size() -> Option<(u16, u16)> {
    imp::size().filter(|&(c, r)| c > 0 && r > 0)
}

/// Starts watching for resizes (SIGWINCH on Unix; Windows has no signal: the caller compares [`size`]).
pub fn watch_resize() {
    imp::watch_resize();
}

/// Whether a resize was signalled since the last call (always `false` where there is no signal).
pub fn resized() -> bool {
    imp::resized()
}

/// The host's output: standard output on Unix, the console (`CONOUT$`) on Windows, where a GUI build's standard
/// handles may be missing.
pub fn output() -> io::Result<std::fs::File> {
    imp::output()
}

/// The host's input: standard input on Unix, the console (`CONIN$`) on Windows, in VT input mode once raw.
pub fn input() -> io::Result<impl io::Read + Send + 'static> {
    imp::input()
}

#[cfg(unix)]
mod imp {
    use std::io;
    use std::os::fd::FromRawFd;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub struct Saved(libc::termios);

    static RESIZED: AtomicBool = AtomicBool::new(false);

    pub fn enter() -> io::Result<Saved> {
        // SAFETY: termios is plain data, filled in by tcgetattr before it is read
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: fd 0 and a valid termios pointer
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let saved = Saved(t);
        let mut raw = t;
        // SAFETY: a valid termios
        unsafe { libc::cfmakeraw(&mut raw) };
        // SAFETY: fd 0 and a valid termios
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(saved)
    }

    pub fn restore(saved: Saved) {
        // SAFETY: fd 0 and the termios read before
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &saved.0) };
    }

    pub fn size() -> Option<(u16, u16)> {
        // SAFETY: winsize is plain data, filled in by the ioctl
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        for fd in [libc::STDOUT_FILENO, libc::STDIN_FILENO] {
            // SAFETY: TIOCGWINSZ writes one winsize
            if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) } == 0 {
                return Some((ws.ws_col, ws.ws_row));
            }
        }
        None
    }

    extern "C" fn on_winch(_: libc::c_int) {
        RESIZED.store(true, Ordering::Relaxed);
    }

    pub fn watch_resize() {
        let handler: extern "C" fn(libc::c_int) = on_winch;
        // SAFETY: the handler only stores to an atomic (async-signal-safe)
        unsafe { libc::signal(libc::SIGWINCH, handler as libc::sighandler_t) };
    }

    pub fn resized() -> bool {
        RESIZED.swap(false, Ordering::Relaxed)
    }

    extern "C" fn on_exit(_: libc::c_int) {
        super::request_end();
    }

    pub fn watch_exit() {
        let handler: extern "C" fn(libc::c_int) = on_exit;
        for sig in [libc::SIGTERM, libc::SIGQUIT, libc::SIGHUP, libc::SIGINT] {
            // SAFETY: the handler only stores to an atomic (async-signal-safe)
            unsafe { libc::signal(sig, handler as libc::sighandler_t) };
        }
    }

    fn dup(fd: libc::c_int) -> io::Result<std::fs::File> {
        // SAFETY: dup of a standard descriptor; the new one is owned by the File
        let new = unsafe { libc::dup(fd) };
        if new < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `new` is a fresh descriptor nobody else owns
        Ok(unsafe { std::fs::File::from_raw_fd(new) })
    }

    pub fn output() -> io::Result<std::fs::File> {
        dup(libc::STDOUT_FILENO)
    }

    pub fn input() -> io::Result<std::fs::File> {
        dup(libc::STDIN_FILENO)
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{
        ERROR_OPERATION_ABORTED, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
        SetLastError,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, DISABLE_NEWLINE_AUTO_RETURN,
        ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        ENABLE_WINDOW_INPUT, GetConsoleCP, GetConsoleMode, GetConsoleOutputCP,
        GetConsoleScreenBufferInfo, SetConsoleCP, SetConsoleMode, SetConsoleOutputCP,
    };

    pub struct Saved {
        input: CONSOLE_MODE,
        output: CONSOLE_MODE,
        cp: u32,
        out_cp: u32,
    }

    fn open(name: &str) -> io::Result<HANDLE> {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name; the handle returned is ours
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(h)
        }
    }

    fn with<T>(name: &str, f: impl FnOnce(HANDLE) -> T) -> io::Result<T> {
        let h = open(name)?;
        let r = f(h);
        // SAFETY: the handle was opened above and is closed once
        unsafe { windows_sys::Win32::Foundation::CloseHandle(h) };
        Ok(r)
    }

    fn mode(h: HANDLE) -> io::Result<CONSOLE_MODE> {
        let mut m: CONSOLE_MODE = 0;
        // SAFETY: a console handle and a valid out pointer
        if unsafe { GetConsoleMode(h, &mut m) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(m)
    }

    fn set_mode(h: HANDLE, m: CONSOLE_MODE) -> io::Result<()> {
        // SAFETY: a console handle
        if unsafe { SetConsoleMode(h, m) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn enter() -> io::Result<Saved> {
        let input = with("CONIN$", mode)??;
        let output = with("CONOUT$", mode)??;
        // SAFETY: plain reads of this process's console code pages
        let (cp, out_cp) = unsafe { (GetConsoleCP(), GetConsoleOutputCP()) };
        let saved = Saved {
            input,
            output,
            cp,
            out_cp,
        };
        let raw_in = ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_WINDOW_INPUT;
        let raw_out = ENABLE_PROCESSED_OUTPUT
            | ENABLE_VIRTUAL_TERMINAL_PROCESSING
            | DISABLE_NEWLINE_AUTO_RETURN;
        let applied = with("CONIN$", |h| set_mode(h, raw_in))
            .and_then(|r| r)
            .and_then(|_| with("CONOUT$", |h| set_mode(h, raw_out)).and_then(|r| r));
        if let Err(e) = applied {
            restore(saved);
            return Err(e);
        }
        // SAFETY: UTF-8 code pages for the console's input and output
        unsafe {
            SetConsoleCP(65001);
            SetConsoleOutputCP(65001);
        }
        Ok(saved)
    }

    pub fn restore(saved: Saved) {
        let _ = with("CONIN$", |h| set_mode(h, saved.input));
        let _ = with("CONOUT$", |h| set_mode(h, saved.output));
        // SAFETY: the code pages read before
        unsafe {
            SetConsoleCP(saved.cp);
            SetConsoleOutputCP(saved.out_cp);
        }
    }

    /// One CONOUT$ handle for the session's size reads (a tick each), opened at the first and kept to the end.
    static CONOUT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

    pub fn size() -> Option<(u16, u16)> {
        let h = *CONOUT.get_or_init(|| open("CONOUT$").map_or(0, |h| h as usize));
        if h == 0 {
            return None;
        }
        // SAFETY: plain data, filled in by the call
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the console handle kept above and a valid out pointer
        if unsafe { GetConsoleScreenBufferInfo(h as HANDLE, &mut info) } == 0 {
            return None;
        }
        let w = info.srWindow;
        Some((
            (w.Right - w.Left + 1).max(0) as u16,
            (w.Bottom - w.Top + 1).max(0) as u16,
        ))
    }

    pub(super) unsafe extern "system" fn on_ctrl(event: u32) -> windows_sys::core::BOOL {
        if !super::closing_event(event) {
            // Taken, for Ctrl+C and Ctrl+Break: left to the system's own handler they end the process there and
            // then, the console still raw and on Classic mode's screen.
            return (event <= CTRL_BREAK_EVENT).into();
        }
        let mut out = output().ok();
        super::end_now(out.as_mut().map(|o| o as &mut dyn std::io::Write));
        1
    }

    pub fn watch_exit() {
        // SAFETY: a handler with the system's signature, kept for the life of the process
        unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(on_ctrl), 1) };
    }

    pub fn watch_resize() {}

    pub fn resized() -> bool {
        false
    }

    pub fn output() -> io::Result<std::fs::File> {
        // SAFETY: a handle just opened, owned by the File from here
        open("CONOUT$").map(|h| unsafe { std::fs::File::from_raw_handle(h) })
    }

    /// The console's input. Ctrl+Break breaks a read off, as an error or as a read of nothing: neither is the
    /// input's end.
    pub struct Input(std::fs::File);

    impl io::Read for Input {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            // SAFETY: only this thread's own last error is set
            unsafe { SetLastError(0) };
            let read = self.0.read(buf);
            let last = io::Error::last_os_error().raw_os_error();
            unless_broken_off(read, last)
        }
    }

    pub(super) fn unless_broken_off(
        read: io::Result<usize>,
        last: Option<i32>,
    ) -> io::Result<usize> {
        let code = match &read {
            Ok(0) => last,
            Ok(_) => None,
            Err(e) => e.raw_os_error(),
        };
        if code == Some(ERROR_OPERATION_ABORTED as i32) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        read
    }

    pub fn input() -> io::Result<Input> {
        // SAFETY: a handle just opened, owned by the File from here
        open("CONIN$").map(|h| Input(unsafe { std::fs::File::from_raw_handle(h) }))
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use std::io;

    pub struct Saved;

    fn none<T>() -> io::Result<T> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "no host terminal here",
        ))
    }

    pub fn enter() -> io::Result<Saved> {
        none()
    }
    pub fn restore(_: Saved) {}
    pub fn size() -> Option<(u16, u16)> {
        None
    }
    pub fn watch_resize() {}
    pub fn watch_exit() {}
    pub fn resized() -> bool {
        false
    }
    pub fn output() -> io::Result<std::fs::File> {
        none()
    }
    pub fn input() -> io::Result<std::fs::File> {
        none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{ENTER, LEAVE};
    use crate::{Depth, Session};
    use std::sync::Arc;

    /// The tests here share the restore and the end flag.
    static LOCK: Mutex<()> = Mutex::new(());

    type Log = Arc<Mutex<Vec<String>>>;

    fn recorded(log: &Log) -> io::Result<RawMode> {
        let log = log.clone();
        RawMode::enter_with(move || {
            log.lock().unwrap().push("enter".into());
            Ok(Box::new(move || log.lock().unwrap().push("restore".into())) as Restore)
        })
    }

    /// A host's output that logs what it is sent, in the same log as the restore.
    struct Out(Log);

    impl Write for Out {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            let what = if b == LEAVE {
                "LEAVE".to_string()
            } else if b == ENTER {
                "ENTER".to_string()
            } else {
                String::from_utf8_lossy(b).into_owned()
            };
            self.0.lock().unwrap().push(what);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn lock() -> std::sync::MutexGuard<'static, ()> {
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn raw_mode_restores_once_on_drop() {
        let _l = lock();
        let log = Log::default();
        drop(recorded(&log).unwrap());
        restore();
        assert_eq!(*log.lock().unwrap(), ["enter", "restore"]);
    }

    #[test]
    fn a_panic_with_a_session_leaves_the_screen_then_restores_the_modes() {
        let _l = lock();
        let log = Log::default();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _raw = recorded(&log).unwrap();
            let _session = Session::new(Out(log.clone()), Depth::Ansi16).unwrap();
            panic!("in the session");
        }));
        assert!(caught.is_err());
        assert_eq!(*log.lock().unwrap(), ["enter", "ENTER", "LEAVE", "restore"]);
    }

    #[test]
    fn the_panic_path_leaves_restores_and_ends_the_loop() {
        let _l = lock();
        let log = Log::default();
        let _raw = recorded(&log).unwrap();
        assert!(!end_requested());
        let mut out = Out(log.clone());
        end_now(Some(&mut out));
        assert_eq!(*log.lock().unwrap(), ["enter", "LEAVE", "restore"]);
        assert!(end_requested());
        // the raw mode's own drop finds nothing left to restore
        drop(_raw);
        assert_eq!(log.lock().unwrap().len(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn an_exit_signal_asks_the_loop_to_end() {
        let _l = lock();
        for sig in [libc::SIGTERM, libc::SIGQUIT, libc::SIGHUP, libc::SIGINT] {
            let _raw = recorded(&Log::default()).unwrap();
            assert!(!end_requested());
            watch_exit();
            // SAFETY: the handler just installed takes it, on this thread
            assert_eq!(unsafe { libc::raise(sig) }, 0);
            assert!(end_requested());
        }
    }

    /// Left to the system's handler, Ctrl+Break would end the process with the console still raw.
    #[cfg(windows)]
    #[test]
    fn ctrl_break_is_taken_and_breaks_off_a_read_without_ending_the_input() {
        let _l = lock();
        let _raw = recorded(&Log::default()).unwrap();
        for event in [0, 1] {
            // SAFETY: the handler takes any event; these two only answer
            assert_eq!(unsafe { imp::on_ctrl(event) }, 1);
        }
        assert!(!end_requested());
        let kind = |read, last| imp::unless_broken_off(read, last).map_err(|e| e.kind());
        let aborted = || io::Error::from_raw_os_error(995);
        assert_eq!(kind(Ok(0), Some(995)), Err(io::ErrorKind::Interrupted));
        assert_eq!(
            kind(Err(aborted()), Some(995)),
            Err(io::ErrorKind::Interrupted)
        );
        // the end of the input, a read that took something, another error
        assert_eq!(kind(Ok(0), Some(0)), Ok(0));
        assert_eq!(kind(Ok(3), Some(995)), Ok(3));
        let gone = kind(Err(io::Error::from_raw_os_error(6)), Some(6));
        assert!(gone.is_err_and(|k| k != io::ErrorKind::Interrupted));
    }

    #[test]
    fn a_screen_entered_only_half_way_is_left_again() {
        struct Half(Log, bool);
        impl Write for Half {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                if b == LEAVE {
                    self.0.lock().unwrap().push("LEAVE".into());
                    return Ok(b.len());
                }
                if std::mem::replace(&mut self.1, true) {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                self.0.lock().unwrap().push("half".into());
                Ok(b.len() / 2)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let log = Log::default();
        assert!(Session::new(Half(log.clone(), false), Depth::Ansi16).is_err());
        assert_eq!(*log.lock().unwrap(), ["half", "LEAVE"]);
    }

    #[test]
    fn only_close_logoff_and_shutdown_end_classic_mode() {
        // CTRL_C, CTRL_BREAK, CTRL_CLOSE, CTRL_LOGOFF, CTRL_SHUTDOWN
        assert!(!closing_event(0));
        assert!(!closing_event(1));
        assert!(closing_event(2));
        assert!(closing_event(5));
        assert!(closing_event(6));
    }
}
