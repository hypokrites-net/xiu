//! Closing a tab, as decisions without I/O and a closer that runs on the caller's clock, so each rule is tested by its
//! order. The rules: nothing stays running unused, a program is asked to end before it is made to, and Xiu asks before
//! it forces anything.
//!
//! - **A tab whose only program is the shell, idle at its prompt,** closes at once: Linux and WSL tabs with no
//!   foreground or background job, ConPTY tabs with nothing but the shell in the job. The helpers that zeta keeps
//!   ready at its prompt are the shell's own; what one of them starts is a program like any other.
//! - **Programs running, or an opaque tab:** closing the tab asks, naming them, each name once with its number (or
//!   the opaque tab's root program): **Interrupt
//!   and close** (the default: Ctrl+C, up to 10 s for the job to end, then the close; still running then, asked
//!   again), **Close now** (the hang-up, or the console's close event), **Cancel**. **End forcibly** is offered only
//!   as a second question, after "Close now" did not work. Xiu never forces on its own.
//! - **An opaque tab always asks**; OSC 133's marks change the question's words only, never skip it (any output can
//!   write them). What cannot be read is asked about like an opaque tab.
//! - **Quitting (the whole window), signing out or shutting down:** no question; every tab gets Ctrl+C, a short time
//!   for its programs to end, then the close, never blocking the exit. Only with the setting that asks before
//!   quitting does the window ask for one tab after the other, as if each were closed.

use std::time::Duration;

use crate::running::counted;

/// How long "Interrupt and close" waits for the job after Ctrl+C.
pub const INTERRUPT_WAIT: Duration = Duration::from_secs(10);
/// How long after "Close now" a program may still run before the second question (the console's own rule gives a
/// program about 5 s after the close event).
pub const CLOSE_NOW_GRACE: Duration = Duration::from_secs(5);

/// What runs in a tab, as its close sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Runs {
    /// The shell alone, idle.
    Idle,
    /// These programs besides the shell (names only).
    Programs(Vec<String>),
    /// What runs could not be read.
    Unknown,
    /// The tab carries a session elsewhere (ssh, wsl.exe through the console host, docker exec...): its root
    /// program.
    Opaque(String),
}

impl Runs {
    /// From "what runs besides the shell" ([`crate::running::besides_shell`] or
    /// [`crate::running::besides_started_shell`]) and the tab's opaque root, if any.
    pub fn from(besides: Option<Vec<String>>, opaque_root: Option<&str>) -> Runs {
        if let Some(root) = opaque_root {
            return Runs::Opaque(root.to_string());
        }
        match besides {
            None => Runs::Unknown,
            Some(v) if v.is_empty() => Runs::Idle,
            Some(v) => Runs::Programs(v),
        }
    }
}

/// An answer to a close's question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    InterruptAndClose,
    CloseNow,
    Cancel,
    /// Only in the second question, after "Close now" did not work.
    EndForcibly,
}

/// A question shown in the tab's chrome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub words: String,
    pub choices: Vec<Choice>,
    pub default: Choice,
}

/// What the closer asks the tab to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// Close at once: the hang-up (Linux), the console's close (Windows), the stream's close (WSL).
    Hangup,
    /// Send Ctrl+C (0x03) to the pty.
    Interrupt,
    Ask(Question),
    /// End every process of the tab: only ever after your answer to the second question.
    EndForcibly,
    /// Nothing was closed: the tab stays.
    Cancelled,
}

/// The first question's words: names the programs, or the opaque tab's root, or says what could not be read.
/// `prompt_shown` (OSC 133: a prompt shown since the last command ended) changes the words only.
pub fn question(runs: &Runs, prompt_shown: bool) -> Option<Question> {
    let words = match runs {
        Runs::Idle => return None,
        Runs::Programs(names) => format!("this tab runs {}", counted(names).join(", ")),
        Runs::Unknown => "what runs in this tab could not be read".to_string(),
        Runs::Opaque(root) => {
            let tail = if prompt_shown {
                "; its prompt is showing, but programs there may still be running"
            } else {
                "; programs there may still be running"
            };
            format!("this tab runs {root}{tail}")
        }
    };
    Some(Question {
        words,
        choices: vec![Choice::InterruptAndClose, Choice::CloseNow, Choice::Cancel],
        default: Choice::InterruptAndClose,
    })
}

/// Where a close is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Asked,
    /// Ctrl+C sent at this time; waiting for the job.
    Interrupted(Duration),
    /// The hang-up sent at this time.
    HungUp(Duration),
    /// The second question is up.
    AskedAgain,
    Done,
}

/// One tab's close, on the caller's clock.
#[derive(Clone, Debug)]
pub struct Closer {
    state: State,
    prompt_shown: bool,
    /// A shutdown's close: it never asks.
    shutdown: bool,
}

impl Closer {
    /// The close is asked for (Ctrl+Shift+W; the window's close where the setting asks): what to do first. An idle tab
    /// hangs up at once.
    pub fn ask(runs: &Runs, prompt_shown: bool) -> (Closer, Act) {
        match question(runs, prompt_shown) {
            None => (
                Closer {
                    state: State::Done,
                    prompt_shown,
                    shutdown: false,
                },
                Act::Hangup,
            ),
            Some(q) => (
                Closer {
                    state: State::Asked,
                    prompt_shown,
                    shutdown: false,
                },
                Act::Ask(q),
            ),
        }
    }

    /// Quitting, signing out or shutting down: no question; Ctrl+C first, then the close when the time is up or the job ends
    /// ([`Closer::tick`]). Never blocks the shutdown.
    pub fn shutdown(now: Duration) -> (Closer, Act) {
        (
            Closer {
                state: State::Interrupted(now),
                prompt_shown: false,
                shutdown: true,
            },
            Act::Interrupt,
        )
    }

    /// Your answer; `None` when it does not answer the question shown (nothing changes, the question stays).
    pub fn answer(&mut self, choice: Choice, now: Duration) -> Option<Act> {
        let act = match (self.state, choice) {
            (State::Asked | State::AskedAgain, Choice::Cancel) => {
                self.state = State::Done;
                Act::Cancelled
            }
            (State::Asked, Choice::InterruptAndClose) => {
                self.state = State::Interrupted(now);
                Act::Interrupt
            }
            (State::Asked, Choice::CloseNow) => {
                self.state = State::HungUp(now);
                Act::Hangup
            }
            // forcing is answered only in the second question, after "Close now" did not work
            (State::AskedAgain, Choice::EndForcibly) => {
                self.state = State::Done;
                Act::EndForcibly
            }
            _ => return None,
        };
        Some(act)
    }

    /// The time passes, and what runs is read again: the next act, if any.
    pub fn tick(&mut self, now: Duration, runs: &Runs) -> Option<Act> {
        match self.state {
            State::Interrupted(at) => {
                if *runs == Runs::Idle {
                    self.state = State::HungUp(now);
                    return Some(Act::Hangup);
                }
                if now.saturating_sub(at) >= INTERRUPT_WAIT && self.shutdown {
                    // a shutdown cannot wait on a question: the close goes on, as far as the system allows
                    self.state = State::Done;
                    return Some(Act::Hangup);
                }
                if now.saturating_sub(at) >= INTERRUPT_WAIT {
                    // still running after 10 s: asked again
                    self.state = State::Asked;
                    return Some(Act::Ask(question(runs, self.prompt_shown).unwrap_or(
                        Question {
                            words: "still running after Ctrl+C".into(),
                            choices: vec![
                                Choice::InterruptAndClose,
                                Choice::CloseNow,
                                Choice::Cancel,
                            ],
                            default: Choice::InterruptAndClose,
                        },
                    )));
                }
                None
            }
            State::HungUp(_) if self.shutdown => None,
            State::HungUp(at) => {
                let gone = matches!(runs, Runs::Idle);
                if gone {
                    self.state = State::Done;
                    return None;
                }
                if now.saturating_sub(at) >= CLOSE_NOW_GRACE && !matches!(runs, Runs::Opaque(_)) {
                    self.state = State::AskedAgain;
                    let what = match runs {
                        Runs::Programs(n) => counted(n).join(", "),
                        _ => "programs".into(),
                    };
                    return Some(Act::Ask(Question {
                        words: format!("{what} still running after the close"),
                        choices: vec![Choice::EndForcibly, Choice::Cancel],
                        default: Choice::Cancel,
                    }));
                }
                None
            }
            _ => None,
        }
    }

    /// Whether the close is over (closed, forced at your order, or cancelled).
    pub fn done(&self) -> bool {
        self.state == State::Done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    fn busy() -> Runs {
        Runs::Programs(vec!["vim".into()])
    }

    #[test]
    fn an_idle_tab_closes_at_once_and_a_busy_one_asks_naming_its_programs() {
        let (c, act) = Closer::ask(&Runs::Idle, false);
        assert_eq!(act, Act::Hangup);
        assert!(c.done());
        let (_, act) = Closer::ask(&busy(), false);
        let Act::Ask(q) = act else { panic!() };
        assert!(q.words.contains("vim"));
        assert_eq!(q.default, Choice::InterruptAndClose);
        assert_eq!(
            q.choices,
            [Choice::InterruptAndClose, Choice::CloseNow, Choice::Cancel]
        );
        assert!(
            !q.choices.contains(&Choice::EndForcibly),
            "never offered first"
        );
    }

    /// Both questions that name programs say each name once: a tab with many of one kind stays readable.
    #[test]
    fn the_questions_say_a_name_once_with_its_number() {
        let names = ["cargo.exe", "cargo.exe", "vim.exe", "cargo.exe"];
        let runs = Runs::Programs(names.map(String::from).into());
        let (mut c, act) = Closer::ask(&runs, false);
        let Act::Ask(q) = act else { panic!() };
        assert_eq!(q.words, "this tab runs cargo.exe (3), vim.exe");
        c.answer(Choice::CloseNow, Duration::ZERO);
        let Some(Act::Ask(q)) = c.tick(CLOSE_NOW_GRACE, &runs) else {
            panic!("no second question")
        };
        let words = "cargo.exe (3), vim.exe still running after the close";
        assert_eq!(q.words, words);
    }

    #[test]
    fn an_opaque_tab_always_asks_and_osc_133_changes_only_the_words() {
        for shown in [false, true] {
            let (_, act) = Closer::ask(&Runs::Opaque("ssh".into()), shown);
            let Act::Ask(q) = act else {
                panic!("an opaque tab closed without a question")
            };
            assert!(q.words.contains("ssh") && q.words.contains("may still be running"));
        }
        assert!(matches!(Closer::ask(&Runs::Unknown, false).1, Act::Ask(_)));
        assert_eq!(
            Runs::from(Some(vec![]), Some("ssh")),
            Runs::Opaque("ssh".into())
        );
        assert_eq!(Runs::from(None, None), Runs::Unknown);
        assert_eq!(Runs::from(Some(vec![]), None), Runs::Idle);
    }

    #[test]
    fn interrupt_and_close_sends_ctrl_c_then_closes_once_the_job_ends() {
        let (mut c, _) = Closer::ask(&busy(), false);
        assert_eq!(
            c.answer(Choice::InterruptAndClose, Duration::ZERO),
            Some(Act::Interrupt)
        );
        assert_eq!(c.tick(3 * S, &busy()), None);
        assert_eq!(c.tick(4 * S, &Runs::Idle), Some(Act::Hangup));
        assert_eq!(c.tick(5 * S, &Runs::Idle), None);
        assert!(c.done());
    }

    #[test]
    fn still_running_ten_seconds_after_ctrl_c_is_asked_again_never_forced() {
        let (mut c, _) = Closer::ask(&busy(), false);
        c.answer(Choice::InterruptAndClose, Duration::ZERO);
        assert_eq!(
            c.tick(INTERRUPT_WAIT - Duration::from_millis(1), &busy()),
            None
        );
        let Some(Act::Ask(q)) = c.tick(INTERRUPT_WAIT, &busy()) else {
            panic!("not asked again")
        };
        assert!(!q.choices.contains(&Choice::EndForcibly));
        assert_eq!(c.answer(Choice::Cancel, 11 * S), Some(Act::Cancelled));
    }

    #[test]
    fn end_forcibly_is_offered_only_after_close_now_did_not_work() {
        let (mut c, _) = Closer::ask(&busy(), false);
        // not an answer to the first question: nothing changes
        assert_eq!(c.answer(Choice::EndForcibly, Duration::ZERO), None);
        assert!(!c.done());
        assert_eq!(
            c.answer(Choice::CloseNow, Duration::ZERO),
            Some(Act::Hangup)
        );
        // the second question takes only its own answers
        assert_eq!(c.answer(Choice::EndForcibly, S), None);
        assert_eq!(
            c.tick(CLOSE_NOW_GRACE - Duration::from_millis(1), &busy()),
            None
        );
        let Some(Act::Ask(q)) = c.tick(CLOSE_NOW_GRACE, &busy()) else {
            panic!("no second question")
        };
        assert_eq!(q.choices, [Choice::EndForcibly, Choice::Cancel]);
        assert_eq!(q.default, Choice::Cancel, "forcing is never the default");
        assert_eq!(c.answer(Choice::CloseNow, 6 * S), None);
        assert_eq!(c.answer(Choice::EndForcibly, 6 * S), Some(Act::EndForcibly));
        assert!(c.done());
    }

    #[test]
    fn a_close_now_that_worked_ends_without_a_second_question() {
        let (mut c, _) = Closer::ask(&busy(), false);
        c.answer(Choice::CloseNow, Duration::ZERO);
        assert_eq!(c.tick(S, &Runs::Idle), None);
        assert!(c.done());
    }

    #[test]
    fn a_shutdown_asks_nothing_interrupts_first_and_closes_when_the_job_ends() {
        let (mut c, act) = Closer::shutdown(Duration::ZERO);
        assert_eq!(act, Act::Interrupt);
        assert_eq!(c.tick(S, &Runs::Idle), Some(Act::Hangup));
        // still running after 10 s: closed anyway, never asked (a shutdown cannot wait on you)
        let (mut c, _) = Closer::shutdown(Duration::ZERO);
        assert_eq!(c.tick(INTERRUPT_WAIT, &busy()), Some(Act::Hangup));
        assert!(c.done());
    }
}
