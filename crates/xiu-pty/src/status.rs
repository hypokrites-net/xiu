//! How a child's end is said: exit codes on both systems, signals by name on Linux ("ended by signal 15, TERM"), and
//! NTSTATUS values by name on Windows ("0xC000013A: ended by Ctrl+C or the console's close").

/// How a child ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// It exited with this code.
    Exit(i32),
    /// Windows ended it with this NTSTATUS (a code with its top bit set: an error or a warning).
    Status(u32),
    /// A signal ended it (Linux): its number.
    Signal(i32),
    /// Its end could not be read.
    Unknown,
}

impl Ended {
    /// A Windows exit code as Windows means it: the error and warning NTSTATUS values (top bit set) apart from the
    /// codes a program exits with.
    pub fn from_windows(code: u32) -> Ended {
        if code & 0x8000_0000 != 0 {
            Ended::Status(code)
        } else {
            Ended::Exit(code as i32)
        }
    }

    /// A raw wait status as `waitpid` gives it (Linux's encoding: the low 7 bits the signal, 0 for an exit whose
    /// code is the next 8 bits), read without libc so it is tested everywhere.
    pub fn from_wait_status(status: i32) -> Ended {
        let sig = status & 0x7f;
        if sig == 0 {
            Ended::Exit((status >> 8) & 0xff)
        } else if sig != 0x7f {
            Ended::Signal(sig)
        } else {
            Ended::Unknown // stopped, not ended
        }
    }

    /// The words for the tab's line: "exit 0", "ended by signal 15, TERM", "0xC000013A: ended by Ctrl+C or the
    /// console's close".
    pub fn words(self) -> String {
        match self {
            Ended::Exit(code) => format!("exit {code}"),
            Ended::Signal(n) => match signal_name(n) {
                Some(name) => format!("ended by signal {n}, {name}"),
                None => format!("ended by signal {n}"),
            },
            Ended::Status(code) => match status_name(code) {
                Some(name) => format!("0x{code:08X}: {name}"),
                None => format!("0x{code:08X}"),
            },
            Ended::Unknown => "its end could not be read".into(),
        }
    }

    /// The kind, for `term.exit`'s record: `exit` or `ntstatus`.
    pub fn kind(self) -> &'static str {
        match self {
            Ended::Exit(_) => "exit",
            Ended::Status(_) => "ntstatus",
            Ended::Signal(_) => "signal",
            Ended::Unknown => "unknown",
        }
    }
}

/// Linux's signals by name (x86-64 and arm64 share these numbers), as `kill -l` names them.
pub fn signal_name(n: i32) -> Option<&'static str> {
    const NAMES: [&str; 31] = [
        "HUP", "INT", "QUIT", "ILL", "TRAP", "ABRT", "BUS", "FPE", "KILL", "USR1", "SEGV", "USR2",
        "PIPE", "ALRM", "TERM", "STKFLT", "CHLD", "CONT", "STOP", "TSTP", "TTIN", "TTOU", "URG",
        "XCPU", "XFSZ", "VTALRM", "PROF", "WINCH", "IO", "PWR", "SYS",
    ];
    usize::try_from(n - 1)
        .ok()
        .and_then(|i| NAMES.get(i))
        .copied()
}

/// The NTSTATUS values a tab meets, in words.
pub fn status_name(code: u32) -> Option<&'static str> {
    Some(match code {
        0xC000_013A => "ended by Ctrl+C or the console's close",
        0xC000_0142 => {
            "it could not start: the console closed while it was starting (STATUS_DLL_INIT_FAILED)"
        }
        0xC000_0005 => "an access violation",
        0xC000_00FD => "a stack overflow",
        0xC000_0409 => "it ended itself at once (a fail-fast or a stack buffer overrun)",
        0xC000_001D => "an illegal instruction",
        0xC000_0135 => "a DLL it needs was not found",
        0xC000_0374 => "a heap corruption",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_and_ntstatus_values_are_told_apart_and_named() {
        assert_eq!(Ended::from_windows(0).words(), "exit 0");
        assert_eq!(Ended::from_windows(1).words(), "exit 1");
        assert_eq!(
            Ended::from_windows(0xC000_013A).words(),
            "0xC000013A: ended by Ctrl+C or the console's close"
        );
        assert!(
            Ended::from_windows(0xC000_0142)
                .words()
                .contains("closed while it was starting")
        );
        assert_eq!(Ended::from_windows(0xC0DE_0001).words(), "0xC0DE0001");
        assert_eq!(Ended::from_windows(0xC000_013A).kind(), "ntstatus");
        assert_eq!(Ended::from_windows(259).kind(), "exit");
    }

    #[test]
    fn linux_wait_statuses_say_exits_and_signals_by_name() {
        assert_eq!(Ended::from_wait_status(0), Ended::Exit(0));
        assert_eq!(Ended::from_wait_status(3 << 8), Ended::Exit(3));
        assert_eq!(Ended::from_wait_status(15), Ended::Signal(15));
        // a core dump's flag (0x80) beside the signal
        assert_eq!(Ended::from_wait_status(0x80 | 11), Ended::Signal(11));
        assert_eq!(Ended::from_wait_status(0x137f), Ended::Unknown);
        assert_eq!(Ended::Signal(15).words(), "ended by signal 15, TERM");
        assert_eq!(Ended::Signal(1).words(), "ended by signal 1, HUP");
        assert_eq!(Ended::Signal(9).words(), "ended by signal 9, KILL");
        assert_eq!(Ended::Signal(64).words(), "ended by signal 64");
        assert_eq!(Ended::Signal(15).kind(), "signal");
        assert_eq!(signal_name(0), None);
        assert_eq!(signal_name(31), Some("SYS"));
    }
}
