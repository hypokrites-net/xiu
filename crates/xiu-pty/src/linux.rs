//! The Unix pty on Linux, WSL Ubuntu included, on rustix 1.1 and libc:
//!
//! 1. `posix_openpt(O_RDWR | O_NOCTTY | O_CLOEXEC)`, `grantpt`, `unlockpt`, `ptsname`; the follower opened `O_RDWR |
//!    O_NOCTTY | O_CLOEXEC`;
//! 2. its termios with `IUTF8` on, so the line discipline erases whole UTF-8 characters; the start size by
//!    `TIOCSWINSZ`, pixels included, clamped as on Windows;
//! 3. `std::process::Command`: the shell's path, its argv\[0], the follower as its standard handles, the
//!    environment, the start folder, and [`crate::preexec`]'s plan between fork and exec;
//! 4. Xiu's copy of the follower is closed once the child runs, so EIO on the leader (Linux's hang-up) means every
//!    holder is gone;
//! 5. a resize is `TIOCSWINSZ` on the leader (the kernel sends SIGWINCH to the foreground group);
//! 6. what still runs: the session's processes from `/proc` ([`crate::procs`]).
//!
//! **Rule 1**: the reader waits in `poll` on the leader and on a wake descriptor (an `eventfd`); closing the
//! tab signals the wake, and the reader closes the leader itself and returns. The writer waits the same way when the
//! pty's buffer is full, so a close never hangs behind a program that stops reading. No thread closes a descriptor
//! another may be reading: each holds its own (the reader the leader, the writer and the pty a duplicate each), and
//! the shell gets its hang-up once all three are closed.

use crate::{Data, Ended, Proc, Pty, Size, Spawned};
use parking_lot::Mutex;
use std::io::{self, ErrorKind, Read, Write};
use std::sync::Arc;

#[cfg(not(test))]
mod real {
    use std::ffi::OsStr;
    use std::io;
    use std::os::fd::OwnedFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    use rustix::event::{EventfdFlags, PollFd, PollFlags, eventfd, poll};
    use rustix::fs::{Mode, OFlags};
    use rustix::pty::OpenptFlags;
    use rustix::termios::{InputModes, OptionalActions, Winsize};

    use super::{Sys, start_session};
    use crate::env::Bytes;
    use crate::{Data, Proc, Size, Spawned, preexec};

    /// What to start in a new pty.
    #[derive(Clone)]
    pub struct Start {
        /// The program's absolute path (resolved).
        pub program: String,
        /// Its argv\[0] (`-bash` for a login shell).
        pub arg0: String,
        pub args: Vec<String>,
        /// The start folder.
        pub cwd: Option<PathBuf>,
        /// The whole environment ([`crate::env::unix_vars`]).
        pub env: Vec<(Bytes, Bytes)>,
        pub size: Size,
        /// Its input and output are pipes ([`Spawned::take_data`]). The pty is still its controlling terminal, where
        /// it asks, and has its errors.
        pub pipes: bool,
    }

    /// The environment holds the user's secrets, and arguments can: only their counts are ever shown.
    impl std::fmt::Debug for Start {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Start")
                .field("program", &self.program)
                .field("args", &self.args.len())
                .field("env", &self.env.len())
                .field("size", &self.size)
                .finish_non_exhaustive()
        }
    }

    fn winsize(s: Size) -> Winsize {
        Winsize {
            ws_row: s.rows,
            ws_col: s.cols,
            ws_xpixel: s.px_width,
            ws_ypixel: s.px_height,
        }
    }

    pub struct Linux;

    /// Starts `start` in a new pty. A missing or non-executable program is an error whose words say "not found"
    /// ([`preexec::start_failed_words`]); no child then runs.
    pub fn spawn(start: &Start) -> io::Result<Spawned> {
        start_session(Linux, start, start.size)
    }

    impl Sys for Linux {
        type Fd = OwnedFd;
        type Start = Start;
        fn leader(&self) -> io::Result<OwnedFd> {
            let leader = rustix::pty::openpt(
                OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC,
            )?;
            Ok(leader)
        }
        fn grant(&self, fd: &OwnedFd) -> io::Result<()> {
            Ok(rustix::pty::grantpt(fd)?)
        }
        fn unlock(&self, fd: &OwnedFd) -> io::Result<()> {
            Ok(rustix::pty::unlockpt(fd)?)
        }
        fn follower(&self, leader: &OwnedFd) -> io::Result<OwnedFd> {
            let name = rustix::pty::ptsname(leader, Vec::new())?;
            let follower = rustix::fs::open(
                name.as_c_str(),
                OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            Ok(follower)
        }
        fn utf8(&self, follower: &OwnedFd) -> io::Result<()> {
            let mut t = rustix::termios::tcgetattr(follower)?;
            t.input_modes |= InputModes::IUTF8;
            rustix::termios::tcsetattr(follower, OptionalActions::Now, &t)?;
            Ok(())
        }
        fn resize(&self, fd: &OwnedFd, size: Size) -> io::Result<()> {
            Ok(rustix::termios::tcsetwinsize(fd, winsize(size))?)
        }
        fn nonblocking(&self, leader: &OwnedFd) -> io::Result<()> {
            let flags = rustix::fs::fcntl_getfl(leader)?;
            rustix::fs::fcntl_setfl(leader, flags | OFlags::NONBLOCK)?;
            Ok(())
        }
        fn event(&self) -> io::Result<OwnedFd> {
            Ok(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?)
        }
        fn dup(&self, fd: &OwnedFd) -> io::Result<OwnedFd> {
            fd.try_clone()
        }
        fn launch(
            &self,
            start: &Start,
            [input, output, error]: [OwnedFd; 3],
        ) -> io::Result<(u32, Option<Data>)> {
            // Both ends are close-on-exec: the child has only what becomes its standard handles.
            let (input, output, data) = if start.pipes {
                let (its_input, to) = io::pipe()?;
                let (from, its_output) = io::pipe()?;
                let data: Data = (Box::new(from), Box::new(to));
                (its_input.into(), its_output.into(), Some(data))
            } else {
                (input, output, None)
            };
            // SAFETY: sysconf reads a limit.
            let fd_limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) } as i64;
            let steps = preexec::plan(fd_limit, if start.pipes { 2 } else { 0 });
            let mut cmd = Command::new(&start.program);
            cmd.arg0(&start.arg0)
                .args(&start.args)
                .env_clear()
                .envs(
                    start
                        .env
                        .iter()
                        .map(|(k, v)| (OsStr::from_bytes(k), OsStr::from_bytes(v))),
                )
                .stdin(Stdio::from(input))
                .stdout(Stdio::from(output))
                .stderr(Stdio::from(error));
            if let Some(cwd) = &start.cwd {
                cmd.current_dir(cwd);
            }
            // SAFETY: the plan runs only async-signal-safe calls and allocates nothing (its steps were built above).
            unsafe {
                cmd.pre_exec(move || {
                    preexec::run(&steps, &mut preexec::Libc).map_err(io::Error::from_raw_os_error)
                });
            }
            let child = cmd.spawn().map_err(|e| {
                io::Error::new(
                    e.kind(),
                    preexec::start_failed_words(e.kind(), &start.program),
                )
            })?;

            // Session::wait reaps by PID. Drop the parent's stdio copies before returning.
            let pid = child.id();
            drop(cmd);
            drop(child);
            Ok((pid, data))
        }
        fn poll(&self, fd: &OwnedFd, writing: bool, wake: &OwnedFd) -> io::Result<(bool, bool)> {
            let events = if writing {
                PollFlags::OUT
            } else {
                PollFlags::IN
            };
            let mut fds = [PollFd::new(fd, events), PollFd::new(wake, PollFlags::IN)];
            poll(&mut fds, None)?;
            Ok((!fds[0].revents().is_empty(), !fds[1].revents().is_empty()))
        }
        fn read(&self, fd: &OwnedFd, buf: &mut [u8]) -> io::Result<usize> {
            Ok(rustix::io::read(fd, buf)?)
        }
        fn write(&self, fd: &OwnedFd, buf: &[u8]) -> io::Result<usize> {
            Ok(rustix::io::write(fd, buf)?)
        }
        fn foreground(&self, fd: &OwnedFd) -> Option<i32> {
            rustix::termios::tcgetpgrp(fd)
                .ok()
                .map(|p| p.as_raw_nonzero().get())
        }
        fn processes(&self, pid: u32) -> Option<Vec<Proc>> {
            crate::procs::read_session(pid)
        }
        fn kill(&self, pid: u32) {
            if let Some(pid) = rustix::process::Pid::from_raw(pid as i32) {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
            }
        }
        fn observe(&self, pid: u32) -> io::Result<()> {
            // SAFETY: `info` is written by the call.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };

            if r == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        fn reap(&self, pid: u32) -> io::Result<i32> {
            let pid = pid as libc::pid_t;
            let mut status = 0;
            // SAFETY: the child has ended (waitid said so): this reaps it at once.
            let r = unsafe { libc::waitpid(pid, &mut status, 0) };

            if r == pid {
                Ok(status)
            } else {
                Err(io::Error::last_os_error())
            }
        }
    }
}
#[cfg(not(test))]
pub use real::{Start, spawn};

#[cfg(test)]
mod tests;

/// Owned descriptors close on drop. Poll returns (ready, wake).
pub trait Sys: Send + Sync + 'static {
    type Fd: Send + Sync;
    type Start;
    fn leader(&self) -> io::Result<Self::Fd>;
    fn grant(&self, fd: &Self::Fd) -> io::Result<()>;
    fn unlock(&self, fd: &Self::Fd) -> io::Result<()>;
    fn follower(&self, leader: &Self::Fd) -> io::Result<Self::Fd>;
    fn utf8(&self, follower: &Self::Fd) -> io::Result<()>;
    fn resize(&self, fd: &Self::Fd, size: Size) -> io::Result<()>;
    fn nonblocking(&self, leader: &Self::Fd) -> io::Result<()>;
    fn event(&self) -> io::Result<Self::Fd>;
    fn dup(&self, fd: &Self::Fd) -> io::Result<Self::Fd>;
    /// The child's process id, and the ends of its data where that has pipes of its own.
    fn launch(&self, start: &Self::Start, stdio: [Self::Fd; 3]) -> io::Result<(u32, Option<Data>)>;
    fn poll(&self, fd: &Self::Fd, writing: bool, wake: &Self::Fd) -> io::Result<(bool, bool)>;
    fn read(&self, fd: &Self::Fd, buf: &mut [u8]) -> io::Result<usize>;
    fn write(&self, fd: &Self::Fd, buf: &[u8]) -> io::Result<usize>;
    fn foreground(&self, fd: &Self::Fd) -> Option<i32>;
    fn processes(&self, pid: u32) -> Option<Vec<Proc>>;
    fn kill(&self, pid: u32);
    fn observe(&self, pid: u32) -> io::Result<()>;
    fn reap(&self, pid: u32) -> io::Result<i32>;
}

fn pair<S: Sys>(sys: &S, size: Size) -> io::Result<(S::Fd, S::Fd)> {
    let leader = sys.leader()?;
    sys.grant(&leader)?;
    sys.unlock(&leader)?;
    let follower = sys.follower(&leader)?;
    sys.utf8(&follower)?;
    sys.resize(&leader, size.clamped())?;
    Ok((leader, follower))
}

fn start_session<S: Sys>(sys: S, start: &S::Start, size: Size) -> io::Result<Spawned> {
    let sys = Arc::new(sys);
    let (leader, follower) = pair(&*sys, size)?;
    // Complete fallible setup before spawning so no failure can strand an unwaited child.
    sys.nonblocking(&leader)?;
    let wake = Arc::new(sys.event()?);
    let writer = LeaderWriter {
        sys: sys.clone(),
        fd: sys.dup(&leader)?,
        wake: wake.clone(),
    };
    let own = sys.dup(&leader)?;
    let (pid, data) = sys.launch(start, [sys.dup(&follower)?, sys.dup(&follower)?, follower])?;
    let reader = LeaderReader {
        sys: sys.clone(),
        fd: Some(leader),
        wake: wake.clone(),
    };
    Ok(Spawned::new(
        Box::new(reader),
        Box::new(writer),
        Arc::new(Session {
            sys,
            pid,
            leader: Mutex::new(Some(own)),
            wake,
            reaped: Mutex::new(false),
        }),
    )
    .with_data(data))
}

fn retry<T>(mut call: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match call() {
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

fn wait_ready<S: Sys>(sys: &S, fd: &S::Fd, writing: bool, wake: &S::Fd) -> io::Result<bool> {
    loop {
        match retry(|| sys.poll(fd, writing, wake))? {
            (_, true) => return Ok(false),
            (true, false) => return Ok(true),
            _ => continue,
        }
    }
}

// Linux EIO, independent of the test host's error numbers.
const EIO: i32 = 5;

/// The reader's end: the leader itself, closed by the reader when the wake comes or the pty hangs up.
struct LeaderReader<S: Sys> {
    sys: Arc<S>,
    fd: Option<S::Fd>,
    wake: Arc<S::Fd>,
}

impl<S: Sys> Read for LeaderReader<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let Some(fd) = &self.fd else { return Ok(0) };
            if !wait_ready(&*self.sys, fd, false, &self.wake)? {
                self.fd = None; // the close: the reader closes the leader itself (rule 1)
                return Ok(0);
            }
            match self.sys.read(fd, buf) {
                Ok(0) => {
                    self.fd = None;
                    return Ok(0);
                }
                Ok(n) => return Ok(n),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    continue;
                }
                // Linux's hang-up: every holder of the follower is gone
                Err(e) if e.raw_os_error() == Some(EIO) => {
                    self.fd = None;
                    return Ok(0);
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// The writer's end: a duplicate of the leader; a full buffer waits in `poll` beside the wake.
struct LeaderWriter<S: Sys> {
    sys: Arc<S>,
    fd: S::Fd,
    wake: Arc<S::Fd>,
}

impl<S: Sys> Write for LeaderWriter<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            match self.sys.write(&self.fd, buf) {
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if !wait_ready(&*self.sys, &self.fd, true, &self.wake)? {
                        return Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "the tab is closing",
                        ));
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A child in a Unix pty.
pub struct Session<S: Sys> {
    sys: Arc<S>,
    pid: u32,
    /// The pty's own duplicate of the leader, for sizes and the foreground group; let go at the close.
    leader: Mutex<Option<S::Fd>>,
    wake: Arc<S::Fd>,
    /// The child was reaped: its pid may be another process's now, so nothing is sent to it any more.
    reaped: Mutex<bool>,
}

impl<S: Sys> Session<S> {
    /// The pty's foreground process group (`tcgetpgrp`), while the tab is open.
    pub fn foreground(&self) -> Option<i32> {
        let leader = self.leader.lock();
        let fd = leader.as_ref()?;
        self.sys.foreground(fd)
    }
}

impl<S: Sys> Pty for Session<S> {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn resize(&self, size: Size) -> io::Result<()> {
        let leader = self.leader.lock();
        match leader.as_ref() {
            Some(fd) => self.sys.resize(fd, size.clamped()),
            None => Ok(()), // closed: nothing to size
        }
    }

    fn wait(&self) -> Ended {
        // WNOWAIT keeps the PID reserved until we exclude concurrent signals.
        let observed = retry(|| self.sys.observe(self.pid));
        let mut reaped = self.reaped.lock();
        if *reaped {
            return Ended::Unknown;
        }
        // Even a failed wait (e.g. ECHILD) cannot establish continued PID ownership.
        *reaped = true;
        observed
            .and_then(|()| retry(|| self.sys.reap(self.pid)))
            .map(Ended::from_wait_status)
            .unwrap_or(Ended::Unknown)
    }
    fn close(&self) {
        // the pty's own duplicate goes, then the wake: the reader closes the leader, the writer stops
        if let Some(fd) = self.leader.lock().take() {
            drop(fd);
            let _ = retry(|| self.sys.write(&self.wake, &1u64.to_ne_bytes()));
        }
    }

    fn close_gated(&self) -> bool {
        false // a Unix pty has no console host to meet while it starts (rule 6's gate is ConPTY's)
    }

    fn running(&self) -> Option<Vec<Proc>> {
        // the session's processes, and a foreground job they do not show
        crate::procs::with_foreground(self.sys.processes(self.pid), self.foreground(), self.pid)
    }

    fn end_forcibly(&self) -> io::Result<()> {
        let reaped = self.reaped.lock();
        if *reaped {
            return Ok(()); // the shell is gone; its pid is no longer its own
        }
        let procs = self.sys.processes(self.pid).unwrap_or_default();
        for p in procs {
            self.sys.kill(p.pid);
        }
        drop(reaped);
        Ok(())
    }
}

impl<S: Sys> Drop for Session<S> {
    fn drop(&mut self) {
        self.close();
    }
}
