//! What the child does between `fork` and `exec` on Linux, as a plan of steps run by an executor over a small system
//! interface, so the order and the fallback are tested in this process with a fake, starting nothing. In the child only
//! async-signal-safe calls run: the plan is built before the fork, and running it allocates nothing.
//!
//! 1. `setsid()`, then `TIOCSCTTY` on fd 0 (fd 2 where pipes carry the program's data), so the pty is the shell's controlling terminal;
//! 2. SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGCHLD and SIGALRM back to their defaults (std already resets SIGPIPE and the
//!    signal mask);
//! 3. every descriptor above 2 **marked close-on-exec, never closed**: `close_range(3, ~0U, CLOSE_RANGE_CLOEXEC)`
//!    on Linux 5.11 and later, else `fcntl(FD_CLOEXEC)` on each open one up to the descriptor limit. std reports a
//!    failed `exec` through a close-on-exec pipe of its own, which must stay open until the `exec`, so a missing
//!    shell is told as "not found", never as a start followed by an abort.

/// The signals reset to their defaults, by their Linux numbers: HUP, INT, QUIT, TERM, CHLD, ALRM.
pub const RESET_SIGNALS: [i32; 6] = [1, 2, 3, 15, 17, 14];

/// `close_range`'s flag: mark close-on-exec rather than close.
pub const CLOSE_RANGE_CLOEXEC: u32 = 1 << 2;

/// The descriptors the fallback goes over at most (a limit past it is cut, so a huge limit cannot stall a start).
pub const FD_SCAN_MAX: i32 = 1 << 16;

/// One step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Setsid,
    /// `TIOCSCTTY` on this descriptor.
    ControllingTerminal(i32),
    ResetSignal(i32),
    /// Descriptors from 3 on marked close-on-exec: `close_range`, else `fcntl` up to `limit`.
    CloexecFrom3 {
        limit: i32,
    },
}

/// The plan, built before the fork. `fd_limit` is the descriptor limit (`sysconf(_SC_OPEN_MAX)`); one it could not
/// tell (-1, or nothing sensible) scans up to [`FD_SCAN_MAX`] rather than marking nothing. `terminal` is the standard
/// descriptor that is the pty: 0, or 2 where the other two are pipes.
pub fn plan(fd_limit: i64, terminal: i32) -> Vec<Step> {
    let mut steps = vec![Step::Setsid, Step::ControllingTerminal(terminal)];
    steps.extend(RESET_SIGNALS.iter().map(|&s| Step::ResetSignal(s)));
    let limit = if fd_limit <= 3 {
        FD_SCAN_MAX
    } else {
        fd_limit.min(FD_SCAN_MAX as i64) as i32
    };
    steps.push(Step::CloexecFrom3 { limit });
    steps
}

/// The calls the plan makes, each answering an errno on failure.
pub trait Sys {
    fn setsid(&mut self) -> Result<(), i32>;
    fn set_controlling_terminal(&mut self, fd: i32) -> Result<(), i32>;
    fn default_signal(&mut self, sig: i32) -> Result<(), i32>;
    /// `close_range(first, u32::MAX, flags)`.
    fn close_range(&mut self, first: u32, flags: u32) -> Result<(), i32>;
    /// `fcntl(fd, F_GETFD)`: the descriptor's flags, or an errno (EBADF when it is not open).
    fn get_fd_flags(&mut self, fd: i32) -> Result<i32, i32>;
    /// `fcntl(fd, F_SETFD, flags)`.
    fn set_fd_flags(&mut self, fd: i32, flags: i32) -> Result<(), i32>;
}

/// `FD_CLOEXEC`.
pub const FD_CLOEXEC: i32 = 1;

/// Runs the plan; the first failure stops it with its errno (std then reports the start as failed). A failed
/// `close_range` (an older kernel: ENOSYS, or EINVAL for the flag) falls back to `fcntl`; a descriptor that is not
/// open is passed over.
pub fn run(steps: &[Step], sys: &mut dyn Sys) -> Result<(), i32> {
    for step in steps {
        match *step {
            Step::Setsid => sys.setsid()?,
            Step::ControllingTerminal(fd) => sys.set_controlling_terminal(fd)?,
            Step::ResetSignal(s) => sys.default_signal(s)?,
            Step::CloexecFrom3 { limit } => {
                if sys.close_range(3, CLOSE_RANGE_CLOEXEC).is_err() {
                    for fd in 3..limit {
                        if let Ok(flags) = sys.get_fd_flags(fd)
                            && flags & FD_CLOEXEC == 0
                        {
                            sys.set_fd_flags(fd, flags | FD_CLOEXEC)?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// The real calls, for the child after the fork: libc's, each async-signal-safe.
#[cfg(all(target_os = "linux", not(test)))]
pub struct Libc;

#[cfg(all(target_os = "linux", not(test)))]
fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

#[cfg(all(target_os = "linux", not(test)))]
impl Sys for Libc {
    fn setsid(&mut self) -> Result<(), i32> {
        // SAFETY: async-signal-safe.
        if unsafe { libc::setsid() } == -1 {
            Err(errno())
        } else {
            Ok(())
        }
    }
    fn set_controlling_terminal(&mut self, fd: i32) -> Result<(), i32> {
        // SAFETY: fd is the pty's follower (std set it before running the plan); async-signal-safe.
        if unsafe { libc::ioctl(fd, libc::TIOCSCTTY, 0) } == -1 {
            Err(errno())
        } else {
            Ok(())
        }
    }
    fn default_signal(&mut self, sig: i32) -> Result<(), i32> {
        // SAFETY: async-signal-safe; SIG_DFL needs no handler.
        if unsafe { libc::signal(sig, libc::SIG_DFL) } == libc::SIG_ERR {
            Err(errno())
        } else {
            Ok(())
        }
    }
    fn close_range(&mut self, first: u32, flags: u32) -> Result<(), i32> {
        // SAFETY: a raw system call with plain integers; it marks descriptors and closes none.
        if unsafe { libc::syscall(libc::SYS_close_range, first, u32::MAX, flags) } == -1 {
            Err(errno())
        } else {
            Ok(())
        }
    }
    fn get_fd_flags(&mut self, fd: i32) -> Result<i32, i32> {
        // SAFETY: async-signal-safe; a closed descriptor answers EBADF.
        let r = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if r == -1 { Err(errno()) } else { Ok(r) }
    }
    fn set_fd_flags(&mut self, fd: i32, flags: i32) -> Result<(), i32> {
        // SAFETY: as above.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, flags) } == -1 {
            Err(errno())
        } else {
            Ok(())
        }
    }
}

/// How a start that failed is said in the tab: a missing or non-executable shell as "not found", never as a start.
pub fn start_failed_words(kind: std::io::ErrorKind, program: &str) -> String {
    match kind {
        std::io::ErrorKind::NotFound => format!("{program}: not found"),
        std::io::ErrorKind::PermissionDenied => format!("{program}: not found (not executable)"),
        _ => format!("{program} could not start"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records each call; `close_range` fails with ENOSYS when told; descriptors 3, 4 and 9 are open, 4 already
    /// close-on-exec.
    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        no_close_range: bool,
        fail_setsid: bool,
    }

    impl Sys for Fake {
        fn setsid(&mut self) -> Result<(), i32> {
            self.calls.push("setsid".into());
            if self.fail_setsid { Err(1) } else { Ok(()) }
        }
        fn set_controlling_terminal(&mut self, fd: i32) -> Result<(), i32> {
            self.calls.push(format!("tiocsctty {fd}"));
            Ok(())
        }
        fn default_signal(&mut self, sig: i32) -> Result<(), i32> {
            self.calls.push(format!("default {sig}"));
            Ok(())
        }
        fn close_range(&mut self, first: u32, flags: u32) -> Result<(), i32> {
            self.calls.push(format!("close_range {first} {flags}"));
            if self.no_close_range { Err(38) } else { Ok(()) }
        }
        fn get_fd_flags(&mut self, fd: i32) -> Result<i32, i32> {
            match fd {
                3 | 9 => Ok(0),
                4 => Ok(FD_CLOEXEC),
                _ => Err(9),
            }
        }
        fn set_fd_flags(&mut self, fd: i32, flags: i32) -> Result<(), i32> {
            self.calls.push(format!("setfd {fd} {flags}"));
            Ok(())
        }
    }

    #[test]
    fn the_session_first_then_the_terminal_then_the_signals_then_the_descriptors() {
        let mut f = Fake::default();
        // Where the data has pipes, the terminal is the third.
        run(&plan(1024, 2)[..2], &mut f).unwrap();
        assert_eq!(std::mem::take(&mut f.calls), ["setsid", "tiocsctty 2"]);
        run(&plan(1024, 0), &mut f).unwrap();
        assert_eq!(
            f.calls,
            [
                "setsid",
                "tiocsctty 0",
                "default 1",
                "default 2",
                "default 3",
                "default 15",
                "default 17",
                "default 14",
                "close_range 3 4",
            ]
        );
    }

    /// The fallback marks every open descriptor above 2 close-on-exec and closes none (std's own pipe must stay open
    /// until the exec); a descriptor not open is passed over.
    #[test]
    fn without_close_range_each_open_descriptor_is_marked_never_closed() {
        let mut f = Fake {
            no_close_range: true,
            ..Default::default()
        };
        run(&plan(16, 0), &mut f).unwrap();
        let marked: Vec<&String> = f.calls.iter().filter(|c| c.starts_with("setfd")).collect();
        assert_eq!(marked, ["setfd 3 1", "setfd 9 1"]);
        assert!(f.calls.iter().all(|c| !c.starts_with("close ")));
    }

    #[test]
    fn a_failed_step_stops_the_plan_with_its_errno() {
        let mut f = Fake {
            fail_setsid: true,
            ..Default::default()
        };
        assert_eq!(run(&plan(16, 0), &mut f), Err(1));
        assert_eq!(f.calls, ["setsid"]);
    }

    #[test]
    fn the_scan_is_bounded_and_six_signals_are_reset() {
        assert_eq!(
            plan(1 << 30, 0).last(),
            Some(&Step::CloexecFrom3 { limit: FD_SCAN_MAX })
        );
        // a limit sysconf could not tell scans to the cap, never marks nothing
        assert_eq!(
            plan(-1, 0).last(),
            Some(&Step::CloexecFrom3 { limit: FD_SCAN_MAX })
        );
        // HUP, INT, QUIT, TERM, CHLD, ALRM: SIGPIPE and the mask are std's
        assert_eq!(RESET_SIGNALS, [1, 2, 3, 15, 17, 14]);
        assert!(!RESET_SIGNALS.contains(&13));
    }

    #[test]
    fn a_missing_shell_is_said_as_not_found() {
        use std::io::ErrorKind;
        assert_eq!(
            start_failed_words(ErrorKind::NotFound, "/bin/zsh"),
            "/bin/zsh: not found"
        );
        assert!(start_failed_words(ErrorKind::PermissionDenied, "/x").contains("not found"));
        assert_eq!(
            start_failed_words(ErrorKind::OutOfMemory, "/x"),
            "/x could not start"
        );
    }
}
