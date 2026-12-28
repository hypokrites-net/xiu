//! The Linux pty for real: `/bin/sh` in a pty of its own, driven through [`Session`] as a tab drives it. These tests
//! start processes, so they run only when asked: `cargo test -p xiu-pty --test real_pty -- --ignored`.
//!
//! After each case no process of the shell's session may be left (`/proc`).
#![cfg(target_os = "linux")]

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use xiu_pty::linux::{Start, spawn};
use xiu_pty::rules::{Admit, FairLock, Reply, SystemClock};
use xiu_pty::session::{Event, Feed, Session};
use xiu_pty::{Ended, Size};

const WAIT: Duration = Duration::from_secs(10);

/// The shell's output as it was read.
struct Output(Vec<u8>);

impl Feed for Output {
    fn feed(&mut self, chunk: &[u8], _replies: &mut Vec<Reply>) {
        self.0.extend_from_slice(chunk);
    }
}

struct Tab {
    session: Session,
    output: Arc<FairLock<Output>>,
    events: Receiver<Event>,
}

impl Tab {
    fn open() -> Tab {
        let spawned = spawn(&Start {
            program: "/bin/sh".into(),
            arg0: "sh".into(),
            args: Vec::new(),
            cwd: Some("/".into()),
            env: vec![
                (b"PATH".to_vec(), b"/usr/bin:/bin".to_vec()),
                (b"PS1".to_vec(), b"$ ".to_vec()),
            ],
            size: Size {
                cols: 100,
                rows: 30,
                px_width: 800,
                px_height: 600,
            },
            pipes: false,
        })
        .expect("/bin/sh did not start");
        let output = Arc::new(FairLock::new(Output(Vec::new())));
        let (tx, events) = mpsc::channel();
        let session = Session::start(
            spawned,
            output.clone(),
            Arc::new(move |event| {
                let _ = tx.send(event);
            }),
            Arc::new(SystemClock::new()),
        )
        .expect("the session's threads did not start");
        Tab {
            session,
            output,
            events,
        }
    }

    fn type_line(&self, line: &str) {
        assert_eq!(
            self.session.key(format!("{line}\n").as_bytes()),
            Admit::Queued
        );
    }

    fn text(&self) -> String {
        self.output
            .with(|o| String::from_utf8_lossy(&o.0).into_owned())
    }

    /// Waits for `needle` in the output. A line typed at the prompt is echoed, so `needle` must not stand in it.
    fn until(&self, needle: &str) {
        assert!(
            in_time(|| self.text().contains(needle)),
            "no {needle:?} in {:?}",
            self.text()
        );
    }

    fn runs(&self, name: &str) -> bool {
        self.session
            .running()
            .expect("the session's processes cannot be read")
            .iter()
            .any(|p| p.name == name)
    }

    fn ended(&self) -> Ended {
        let until = Instant::now() + WAIT;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(Event::Exited(ended)) => return ended,
                Ok(_) => {}
                Err(e) => panic!("the shell did not end: {e}"),
            }
        }
    }
}

/// Whether `done` holds within [`WAIT`].
fn in_time(done: impl Fn() -> bool) -> bool {
    let until = Instant::now() + WAIT;
    while !done() {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// The processes whose session is `sid`, read here and not through the code under test.
fn left_of(sid: u32) -> Vec<String> {
    let mut left = Vec::new();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        // pid (name) state ppid pgrp session …; a name may hold spaces and brackets
        let Some((name, rest)) = stat.rsplit_once(')') else {
            continue;
        };
        if rest.split_whitespace().nth(3) == Some(sid.to_string().as_str()) {
            left.push(name.to_string());
        }
    }
    left
}

fn nothing_left_of(sid: u32) {
    assert!(
        in_time(|| left_of(sid).is_empty()),
        "left: {:?}",
        left_of(sid)
    );
}

#[test]
#[ignore = "starts a shell; run it with --ignored"]
fn a_shell_has_its_size_and_utf8_input_and_its_exit_code_is_told() {
    let tab = Tab::open();
    let pid = tab.session.pid();
    assert!(!left_of(pid).is_empty(), "the shell leads its own session");
    tab.type_line(
        "stty size; stty -a | tr ' ;' '\\n\\n' | grep -x iutf8; echo all-$((40+2)); exit 7",
    );
    tab.until("all-42");
    let text = tab.text();
    assert!(text.lines().any(|l| l.trim() == "30 100"), "{text:?}");
    assert!(text.lines().any(|l| l.trim() == "iutf8"), "{text:?}");
    assert_eq!(tab.ended(), Ended::Exit(7));
    nothing_left_of(pid);
}

#[test]
#[ignore = "starts a shell; run it with --ignored"]
fn a_new_size_reaches_the_shell_as_sigwinch() {
    let tab = Tab::open();
    let pid = tab.session.pid();
    tab.type_line("trap 'echo WINCH-$(stty size)' WINCH; echo ready-$((40+2)); sleep 3 & wait");
    tab.until("ready-42");
    tab.session.resize(Size::cells(90, 20));
    tab.until("WINCH-20 90");
    tab.session.close().unwrap();
    tab.ended();
    nothing_left_of(pid);
}

#[test]
#[ignore = "starts a shell; run it with --ignored"]
fn a_close_hangs_up_the_shell_and_what_runs_in_it() {
    let tab = Tab::open();
    let pid = tab.session.pid();
    tab.type_line("sleep 100");
    assert!(in_time(|| tab.runs("sleep")), "sleep is not told");
    tab.session.close().unwrap();
    assert_eq!(tab.ended(), Ended::Signal(1));
    nothing_left_of(pid);
    tab.session.join();
    assert!(tab.session.is_closed());
}

#[test]
#[ignore = "starts a shell; run it with --ignored"]
fn ctrl_c_ends_the_job_and_leaves_the_shell() {
    let tab = Tab::open();
    let pid = tab.session.pid();
    tab.type_line("sleep 100");
    assert!(in_time(|| tab.runs("sleep")), "sleep is not told");
    tab.session.interrupt();
    assert!(in_time(|| !tab.runs("sleep")), "Ctrl+C did not end sleep");
    tab.type_line("echo still-$((40+2))");
    tab.until("still-42");
    tab.session.close().unwrap();
    tab.ended();
    nothing_left_of(pid);
}
