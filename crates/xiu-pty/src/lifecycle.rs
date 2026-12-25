//! A session's life, as states and decisions without I/O, so each is tested by its order:
//!
//! ```text
//! Starting --spawned--> Running --child exits--> Draining --output ended--> Ended
//! Running  --close asked--> Closing --child gone, output ended--> Ended
//! Ended    --Enter--> Starting (the screen moved into the scrollback and the cursor homed first)
//! ```
//!
//! - **Ended** needs both the child's end and the output's end, on every kind of tab: on Linux the exit (`waitpid`)
//!   and EIO on the leader; on ConPTY the exit and the end of its console output. When the tab's job holds nothing else, the session closes the console on the child's
//!   exit and reports the exit after draining.
//! - **ConPTY with programs left behind:** the exit comes first; they are named and you are asked; an
//!   unreadable job is asked about too, never taken for an empty one.
//! - **The line** written into the grid at the end, and the chrome's hint ("Enter: start again · Ctrl+Shift+W:
//!   close").

use crate::Ended;

/// How a tab holds its pty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A local Unix pty (Linux).
    Linux,
    /// A local ConPTY (Windows).
    Conpty,
}

/// Where a session is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Running,
    /// The child ended; its output has not.
    Draining,
    /// A close was asked; waiting for the child and the output to end.
    Closing,
    Ended,
}

/// What the tab does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Do {
    Nothing,
    /// Close the pty (ConPTY: the pseudoconsole, on the closer thread).
    ClosePty,
    /// The shell exited and left these programs running: name them and ask.
    AskLeftBehind(Vec<String>),
    /// The session ended: write the ended line, show the hint.
    Ended(Ended),
    /// Start again: move the screen into the scrollback and home the cursor first, then start the shell.
    StartAgain,
}

/// A session's state.
#[derive(Clone, Debug)]
pub struct Life {
    kind: Kind,
    phase: Phase,
    exit: Option<Ended>,
    output_ended: bool,
}

impl Life {
    pub fn new(kind: Kind) -> Life {
        Life {
            kind,
            phase: Phase::Starting,
            exit: None,
            output_ended: false,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// The shell started.
    pub fn spawned(&mut self) {
        if self.phase == Phase::Starting {
            self.phase = Phase::Running;
        }
    }

    /// The child ended. `left_behind` is what still runs in the tab besides it (ConPTY: the job's other
    /// processes; `None` when the job could not be read).
    pub fn exited(&mut self, how: Ended, left_behind: Option<Vec<String>>) -> Do {
        if self.exit.is_some() || self.phase == Phase::Ended {
            return Do::Nothing;
        }
        self.exit = Some(how);
        if self.output_ended {
            return self.end();
        }
        if self.phase != Phase::Closing {
            self.phase = Phase::Draining;
        }
        match (self.kind, left_behind) {
            (Kind::Conpty, Some(names)) if names.is_empty() => Do::ClosePty,
            (Kind::Conpty, Some(names)) => Do::AskLeftBehind(names),
            (Kind::Conpty, None) => {
                Do::AskLeftBehind(vec!["(the tab's programs could not be read)".into()])
            }
            // Linux: the output ends by itself once every holder of the pty is gone
            _ => Do::Nothing,
        }
    }

    /// The output ended (EIO, the pseudoconsole's close).
    pub fn output_ended(&mut self) -> Do {
        if self.output_ended || self.phase == Phase::Ended {
            return Do::Nothing;
        }
        self.output_ended = true;
        if self.exit.is_some() {
            self.end()
        } else {
            Do::Nothing
        }
    }

    /// A close was asked and answered.
    pub fn close_asked(&mut self) {
        if matches!(
            self.phase,
            Phase::Starting | Phase::Running | Phase::Draining
        ) {
            self.phase = Phase::Closing;
        }
    }

    /// Enter in an ended tab: start again, the old screen kept above.
    pub fn enter(&mut self) -> Do {
        if self.phase != Phase::Ended {
            return Do::Nothing;
        }
        self.phase = Phase::Starting;
        self.exit = None;
        self.output_ended = false;
        Do::StartAgain
    }

    fn end(&mut self) -> Do {
        self.phase = Phase::Ended;
        Do::Ended(self.exit.unwrap_or(Ended::Unknown))
    }
}

/// The dim line Xiu writes into the grid at the end, marked in the gutter as Xiu's: "the shell ended (exit 0) at
/// 22:41:07". `at` is the local time as `HH:MM:SS`.
pub fn ended_line(how: Ended, at: &str) -> String {
    format!("the shell ended ({}) at {at}", how.words())
}

/// What the tab's chrome offers once its shell ended.
pub const ENDED_HINT: &str = "Enter: start again · Ctrl+Shift+W: close";
/// The same where nothing closes it: in the window's own console.
pub const RESTART_HINT: &str = "Enter: start again";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_ends_only_with_both_the_exit_and_the_hang_up_in_either_order() {
        let mut l = Life::new(Kind::Linux);
        l.spawned();
        assert_eq!(l.phase(), Phase::Running);
        assert_eq!(l.exited(Ended::Exit(0), None), Do::Nothing);
        assert_eq!(l.phase(), Phase::Draining);
        assert_eq!(l.output_ended(), Do::Ended(Ended::Exit(0)));
        assert_eq!(l.phase(), Phase::Ended);
        let mut l = Life::new(Kind::Linux);
        l.spawned();
        assert_eq!(l.output_ended(), Do::Nothing);
        assert_eq!(l.phase(), Phase::Running, "EIO alone is not the end");
        assert_eq!(
            l.exited(Ended::Signal(1), None),
            Do::Ended(Ended::Signal(1))
        );
    }

    #[test]
    fn conpty_closes_its_console_once_the_job_holds_nothing_else_and_asks_otherwise() {
        let mut l = Life::new(Kind::Conpty);
        l.spawned();
        assert_eq!(l.exited(Ended::Exit(0), Some(vec![])), Do::ClosePty);
        assert_eq!(l.output_ended(), Do::Ended(Ended::Exit(0)));
        let mut l = Life::new(Kind::Conpty);
        l.spawned();
        assert_eq!(
            l.exited(Ended::Exit(0), Some(vec!["server.exe".into()])),
            Do::AskLeftBehind(vec!["server.exe".into()])
        );
        // an unreadable job is asked about, never closed as empty
        let mut l = Life::new(Kind::Conpty);
        l.spawned();
        assert!(matches!(
            l.exited(Ended::Exit(0), None),
            Do::AskLeftBehind(_)
        ));
    }

    #[test]
    fn exit_while_output_is_still_coming_drains_first() {
        let mut l = Life::new(Kind::Linux);
        l.spawned();
        assert_eq!(l.exited(Ended::Exit(2), None), Do::Nothing);
        assert_eq!(l.phase(), Phase::Draining);
        assert_eq!(l.enter(), Do::Nothing, "Enter does nothing until the end");
        assert_eq!(l.output_ended(), Do::Ended(Ended::Exit(2)));
    }

    #[test]
    fn a_close_asked_while_a_job_runs_ends_through_closing() {
        let mut l = Life::new(Kind::Linux);
        l.spawned();
        l.close_asked();
        assert_eq!(l.phase(), Phase::Closing);
        assert_eq!(l.exited(Ended::Signal(1), None), Do::Nothing);
        assert_eq!(l.phase(), Phase::Closing);
        assert_eq!(l.output_ended(), Do::Ended(Ended::Signal(1)));
    }

    #[test]
    fn enter_starts_again_with_the_screen_moved_first_and_only_once_ended() {
        let mut l = Life::new(Kind::Linux);
        l.spawned();
        l.exited(Ended::Exit(0), None);
        l.output_ended();
        assert_eq!(l.enter(), Do::StartAgain);
        assert_eq!(l.phase(), Phase::Starting);
        assert_eq!(l.enter(), Do::Nothing);
        // the new session's ends are its own
        l.spawned();
        assert_eq!(l.output_ended(), Do::Nothing);
        assert_eq!(l.exited(Ended::Exit(5), None), Do::Ended(Ended::Exit(5)));
        // events after the end change nothing
        assert_eq!(l.exited(Ended::Exit(9), None), Do::Nothing);
        assert_eq!(l.output_ended(), Do::Nothing);
    }

    #[test]
    fn the_ended_line_and_hint_say_how_and_what_you_can_do() {
        assert_eq!(
            ended_line(Ended::Exit(0), "22:41:07"),
            "the shell ended (exit 0) at 22:41:07"
        );
        assert_eq!(
            ended_line(Ended::Signal(15), "01:02:03"),
            "the shell ended (ended by signal 15, TERM) at 01:02:03"
        );
        assert!(
            ended_line(Ended::Status(0xC000_013A), "x").contains("Ctrl+C or the console's close")
        );
    }
}
