//! "What still runs" in a Linux tab: the processes of the shell's session, read from `/proc/*/stat` (background jobs),
//! and the pty's foreground process group (`tcgetpgrp`, a foreground job when it is not the shell's). Names (`comm`)
//! only; of zeta's own arguments the one yes or no of [`Proc::idle_helper`]. Reading `/proc` starts nothing.
//!
//! The parsing is pure, so it is tested with stand-in `stat` lines.

use crate::Proc;
use crate::running::{idle_helper_words, is_idle_helper};

/// What a `/proc/<pid>/stat` line says that a tab needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat {
    pub pid: u32,
    /// `comm`: the executable's name, at most 15 bytes, as the kernel keeps it.
    pub comm: String,
    pub ppid: u32,
    pub pgrp: i32,
    pub session: i32,
    /// The terminal's foreground process group, as this process sees it.
    pub tpgid: i32,
}

/// Reads one `stat` line. `comm` sits in parentheses and may itself hold spaces and parentheses, so the fields after
/// it are read from the last `)`.
pub fn parse_stat(line: &str) -> Option<Stat> {
    let open = line.find('(')?;
    let close = line.rfind(')')?;
    if close < open {
        return None;
    }
    let pid = line[..open].trim().parse().ok()?;
    let comm = line[open + 1..close].to_string();
    let mut rest = line[close + 1..].split_whitespace();
    let _state = rest.next()?;
    let ppid = rest.next()?.parse().ok()?;
    let pgrp = rest.next()?.parse().ok()?;
    let session = rest.next()?.parse().ok()?;
    let _tty = rest.next()?;
    let tpgid = rest.next()?.parse().ok()?;
    Some(Stat {
        pid,
        comm,
        ppid,
        pgrp,
        session,
        tpgid,
    })
}

/// The processes of the session `sid` (the shell's pid, since it called `setsid`), the shell first, then by pid.
pub fn session_procs(stats: &[Stat], sid: u32) -> Vec<Proc> {
    let mut out: Vec<&Stat> = stats.iter().filter(|s| s.session == sid as i32).collect();
    out.sort_by_key(|s| (s.pid != sid, s.pid));
    out.into_iter()
        .map(|s| Proc {
            pid: s.pid,
            name: s.comm.clone(),
            idle_helper: false,
        })
        .collect()
}

/// Whether a foreground job runs: the pty's foreground group is not the shell's.
pub fn foreground_job(tcpgrp: Option<i32>, shell_pid: u32) -> bool {
    tcpgrp.is_some_and(|g| g > 0 && g != shell_pid as i32)
}

/// What a tab shows of its processes once the pty's foreground group is known: the session's list, plus the foreground
/// group as a process of its own (named `?`) when a foreground job runs that the list does not show (its leader read as
/// gone, or left the session). An unreadable list stays unknown.
pub fn with_foreground(
    procs: Option<Vec<Proc>>,
    tcpgrp: Option<i32>,
    shell_pid: u32,
) -> Option<Vec<Proc>> {
    let mut procs = procs?;
    if foreground_job(tcpgrp, shell_pid)
        && let Some(g) = tcpgrp
        && !procs.iter().any(|p| p.pid == g as u32)
    {
        procs.push(Proc {
            pid: g as u32,
            name: String::new(),
            idle_helper: false,
        });
    }
    Some(procs)
}

/// One `/proc/<pid>/stat` file's bytes as a [`Stat`]. `comm` is any bytes (cut at 15 in the middle of a character,
/// or set by the program itself): read lossily, never refused, so no process drops out of "what still runs".
pub fn stat_of(bytes: &[u8]) -> Option<Stat> {
    parse_stat(&String::from_utf8_lossy(bytes))
}

/// What reading a process's `stat` said.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    /// Its line, read.
    Stat(Stat),
    /// It ended since the listing (`ENOENT`, `ESRCH`).
    Gone,
    /// Anything else: the tab's processes cannot be told.
    Unknown,
}

/// Reads one process's `stat` with `read` (the file's bytes); only "not found" and ESRCH mean it is gone.
pub fn read_stat(read: impl FnOnce() -> std::io::Result<Vec<u8>>) -> Read {
    match read() {
        Ok(bytes) => stat_of(&bytes).map_or(Read::Unknown, Read::Stat),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(3) => {
            Read::Gone
        }
        Err(_) => Read::Unknown,
    }
}

/// The processes of the session `sid` from a `/proc` at `root` (`/proc` itself, or a stand-in in the tests); `None`
/// when it cannot be read, or one of its processes cannot (unknown is never idle: the tab is then asked about before
/// it closes).
pub fn read_session_in(root: &std::path::Path, sid: u32) -> Option<Vec<Proc>> {
    let mut stats = Vec::new();
    for entry in std::fs::read_dir(root).ok()? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        match read_stat(|| std::fs::read(root.join(pid).join("stat"))) {
            Read::Stat(s) => stats.push(s),
            Read::Gone => {} // a process that ended since the listing is simply gone
            Read::Unknown => return None,
        }
    }
    if stats.is_empty() {
        return None;
    }
    let mut procs = session_procs(&stats, sid);
    for p in &mut procs {
        let cmdline = root.join(p.pid.to_string()).join("cmdline");
        let started_so = || Some(idle_helper_words(&std::fs::read(cmdline).ok()?));
        p.idle_helper = is_idle_helper(&p.name, started_so);
    }
    Some(procs)
}

/// The processes of the session `sid`, read from `/proc`; `None` when `/proc` cannot be read (unknown is never
/// idle: the tab is then asked about before it closes).
#[cfg(target_os = "linux")]
pub fn read_session(sid: u32) -> Option<Vec<Proc>> {
    read_session_in(std::path::Path::new("/proc"), sid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stat_line_is_read_from_its_last_parenthesis() {
        let s = parse_stat("4242 (bash) S 4200 4242 4242 34816 4300 4194304 0 0").unwrap();
        assert_eq!(
            s,
            Stat {
                pid: 4242,
                comm: "bash".into(),
                ppid: 4200,
                pgrp: 4242,
                session: 4242,
                tpgid: 4300,
            }
        );
        // a name with spaces and parentheses of its own
        let s = parse_stat("7 (my (odd) prog) R 1 7 7 0 -1 0").unwrap();
        assert_eq!((s.comm.as_str(), s.tpgid), ("my (odd) prog", -1));
        assert_eq!(parse_stat("garbage"), None);
        assert_eq!(parse_stat("1 (x) S"), None);
        assert_eq!(parse_stat("x (y) S 1 2 3 4 5"), None);
    }

    fn st(pid: u32, comm: &str, pgrp: i32, session: i32) -> Stat {
        Stat {
            pid,
            comm: comm.into(),
            ppid: 1,
            pgrp,
            session,
            tpgid: -1,
        }
    }

    #[test]
    fn the_sessions_processes_are_the_shell_and_its_jobs_by_name() {
        let stats = [
            st(30, "sleep", 30, 10),
            st(10, "bash", 10, 10),
            st(20, "vim", 20, 10),
            st(99, "other", 99, 99),
        ];
        let procs = session_procs(&stats, 10);
        let names: Vec<&str> = procs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["bash", "vim", "sleep"]);
        // what runs besides the idle shell, as the Windows half says it
        assert_eq!(
            crate::running::besides_shell(Some(&procs), 10),
            Some(vec!["vim".to_string(), "sleep".to_string()])
        );
        assert_eq!(
            crate::running::besides_shell(Some(&session_procs(&stats[1..2], 10)), 10),
            Some(vec![])
        );
    }

    #[test]
    fn a_foreground_job_is_a_group_other_than_the_shells() {
        assert!(!foreground_job(Some(10), 10));
        assert!(foreground_job(Some(20), 10));
        assert!(!foreground_job(None, 10));
        assert!(!foreground_job(Some(-1), 10));
    }

    /// A process whose `comm` is not UTF-8 (a cut in the middle of a character, or `prctl`) is still listed; only a
    /// process that is gone drops out, and any other error makes the list unknown.
    #[test]
    fn a_process_whose_name_is_not_utf8_is_still_listed() {
        let s = stat_of(b"77 (test_\xe3\x83\x87\xe3\x83\xbc\xe3\x82\xbf\xe5) S 1 77 10 0 -1 0")
            .unwrap();
        assert_eq!((s.pid, s.session), (77, 10));
        assert!(
            s.comm.starts_with("test_") && s.comm.ends_with('\u{FFFD}'),
            "{}",
            s.comm
        );
        let root = std::env::temp_dir().join(format!("xiu-procs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (pid, stat) in [
            ("10", &b"10 (bash) S 1 10 10 0 -1 0"[..]),
            ("77", &b"77 (rev\xffiew) S 10 77 10 0 -1 0"[..]),
            ("88", &b"88 (other) S 1 88 88 0 -1 0"[..]),
        ] {
            std::fs::create_dir_all(root.join(pid)).unwrap();
            std::fs::write(root.join(pid).join("stat"), stat).unwrap();
        }
        // a process listed, then gone before its stat was read
        std::fs::create_dir_all(root.join("99")).unwrap();
        std::fs::create_dir_all(root.join("self")).unwrap();
        let procs = read_session_in(&root, 10).unwrap();
        let names: Vec<&str> = procs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["bash", "rev\u{FFFD}iew"]);
        assert_eq!(
            crate::running::besides_shell(Some(&procs), 10),
            Some(vec!["rev\u{FFFD}iew".to_string()])
        );
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            read_session_in(&root, 10),
            None,
            "an unreadable /proc is unknown"
        );
        let denied = || Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert_eq!(read_stat(denied), Read::Unknown);
        assert_eq!(
            read_stat(|| Err(std::io::Error::from_raw_os_error(3))),
            Read::Gone
        );
    }

    /// A process whose `stat` cannot be read (garbage, or an error other than "gone") makes the
    /// whole list unknown, never a process skipped: the tab then asks before it closes ("unknown is never idle").
    #[test]
    fn a_process_whose_stat_cannot_be_read_makes_the_list_unknown() {
        for (case, garbage) in [("garbage", true), ("unreadable", false)] {
            let root = std::env::temp_dir()
                .join(format!("xiu-procs-unknown-{case}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("10")).unwrap();
            std::fs::write(root.join("10").join("stat"), b"10 (bash) S 1 10 10 0 -1 0").unwrap();
            std::fs::create_dir_all(root.join("20")).unwrap();
            if garbage {
                std::fs::write(root.join("20").join("stat"), b"garbage").unwrap();
            } else {
                // a `stat` that is a folder: reading it fails, and not as "not found"
                std::fs::create_dir_all(root.join("20").join("stat")).unwrap();
            }
            let got = read_session_in(&root, 10);
            std::fs::remove_dir_all(&root).unwrap();
            assert_eq!(
                got, None,
                "{case}: a process that cannot be read was skipped"
            );
        }
    }

    /// From the files to the answer: only the helper that waits is a part of the shell. The one with work, the
    /// program under a helper, the namesake's words and the one whose words cannot be read all count.
    #[test]
    fn an_idle_helper_of_zeta_is_told_by_its_command_line() {
        let root = std::env::temp_dir().join(format!("xiu-procs-helper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let helper = &b"zeta\0--zeta-worker\x0011\0"[..];
        for (pid, comm, parent, cmdline) in [
            (10, "zeta", 1, Some(&b"-zeta\0"[..])),
            (11, "zeta", 10, Some(helper)),
            (12, "zeta", 10, Some(helper)),
            (13, "zeta", 10, Some(b"zeta\0--zeta-worker\x0011\x0013\0")),
            (14, "make", 11, Some(b"make\0")),
            (15, "other", 10, Some(helper)),
            (16, "zeta", 10, None),
        ] {
            let folder = root.join(pid.to_string());
            std::fs::create_dir_all(&folder).unwrap();
            let stat = format!("{pid} ({comm}) S {parent} 10 10 0 -1 0");
            std::fs::write(folder.join("stat"), stat).unwrap();
            if let Some(cmdline) = cmdline {
                std::fs::write(folder.join("cmdline"), cmdline).unwrap();
            }
        }
        let procs = read_session_in(&root, 10).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let idle = procs.iter().filter(|p| p.idle_helper).map(|p| p.pid);
        assert_eq!(idle.collect::<Vec<_>>(), [11, 12]);
        assert_eq!(
            crate::running::besides_started_shell(Some(&procs), 10, "/usr/bin/zeta").unwrap(),
            ["zeta", "make", "other", "zeta"]
        );
    }

    /// A foreground job the session's list does not show still counts.
    #[test]
    fn a_foreground_job_the_list_misses_is_still_running() {
        let shell = vec![Proc {
            pid: 10,
            name: "bash".into(),
            idle_helper: false,
        }];
        let with = with_foreground(Some(shell.clone()), Some(20), 10).unwrap();
        assert_eq!(
            crate::running::besides_shell(Some(&with), 10),
            Some(vec!["?".to_string()])
        );
        assert_eq!(
            with_foreground(Some(shell.clone()), Some(10), 10),
            Some(shell.clone())
        );
        assert_eq!(with_foreground(Some(shell.clone()), None, 10), Some(shell));
        assert_eq!(with_foreground(None, Some(20), 10), None);
        let both = vec![
            Proc {
                pid: 10,
                name: "bash".into(),
                idle_helper: false,
            },
            Proc {
                pid: 20,
                name: "vim".into(),
                idle_helper: false,
            },
        ];
        assert_eq!(
            with_foreground(Some(both.clone()), Some(20), 10),
            Some(both)
        );
    }
}
