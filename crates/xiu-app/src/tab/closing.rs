//! One close per tab. The PTY closer owns the questions, choices and timeouts.
use super::io::{CloseAction, CloseTarget};
use super::{CONSOLE, Tab};
use std::sync::Arc;
use std::time::Duration;
use xiu_core::menu::{Action, Menu, Scope};
use xiu_core::question;
use xiu_pty::Proc;
use xiu_pty::close::{Act, Choice, Closer, Runs};
use xiu_pty::running::{besides_own_program, besides_started_shell, is_opaque};
use xiu_pty::session::Session;

pub(super) struct Close {
    target: CloseTarget,
    closer: Closer,
    next: u64,
    idle_until: Option<u64>,
    keep_ended_tab: bool,
    in_progress: bool,
    question: &'static str,
    answer: &'static str,
    how: &'static str,
    suspended_tab: Option<Box<SuspendedTab>>,
}

/// A window question covers the tab's menu and any previously authorized close.
/// The tab's paste bytes stay on the tab so end/failure can still discard them.
struct SuspendedTab {
    close: Option<Close>,
    menu: Option<Menu>,
}

impl Close {
    pub(super) fn deadline(&self) -> u64 {
        self.idle_until.unwrap_or(self.next)
    }

    pub(super) fn in_progress(&self) -> bool {
        self.in_progress
            || self
                .suspended_tab
                .as_ref()
                .is_some_and(|s| s.close.is_some())
    }
}

fn action(choice: Choice) -> Action {
    match choice {
        Choice::InterruptAndClose => Action::InterruptAndClose,
        Choice::CloseNow => Action::CloseNow,
        Choice::Cancel => Action::Cancel,
        Choice::EndForcibly => Action::EndForcibly,
    }
}

/// What a tab was started as, by which it is told what runs in it: the same for the close of the tab and for the end
/// of the window.
#[derive(Clone)]
pub(super) struct StartedAs {
    telnet: Option<Arc<super::telnet::Link>>,
    for_files: bool,
    ssh: bool,
    named: bool,
    program: String,
    profile: String,
}

impl StartedAs {
    /// Of a session with processes. Telnet has none.
    fn runs(&self, session: &Session) -> Runs {
        self.runs_among(session.running().as_deref(), session.pid())
    }

    fn runs_among(&self, procs: Option<&[Proc]>, pid: u32) -> Runs {
        if self.for_files {
            // Nothing is on the way before the folder is there, and then this tab is no terminal any more.
            return Runs::Idle;
        }
        let besides = if self.named {
            besides_own_program(procs, pid, &self.program, &self.profile)
        } else {
            besides_started_shell(procs, pid, &self.program)
        };
        let opaque = if self.ssh {
            Some(super::start::SSH)
        } else {
            is_opaque(&self.profile).then_some(self.profile.as_str())
        };
        Runs::from(besides, opaque)
    }

    /// The same after Ctrl+C, from the session alone: a client that has ended carries nothing any more.
    pub(super) fn still_runs(&self, session: &Session) -> Runs {
        if let Some(link) = &self.telnet {
            return match link.phase() {
                super::telnet::Phase::Connected => Runs::Opaque(super::telnet::TELNET.into()),
                _ => Runs::Idle,
            };
        }
        let procs = session.running();
        if session.is_closed() || procs.as_ref().is_some_and(Vec::is_empty) {
            return Runs::Idle;
        }
        self.runs_among(procs.as_deref(), session.pid())
    }
}

pub(super) enum Hangup {
    Requested,
    AfterExit,
}

impl Tab {
    /// The question uses the printed position. Wakes and decisions still
    /// belong to the stable ID, including while an earlier close completes.
    pub(crate) fn set_number(&mut self, number: usize) {
        if self.number != number
            && self.close_target() == Some(CloseTarget::Window)
            && let Some(menu) = &mut self.widget
            && let Some(heading) = menu.title_lines.first_mut()
        {
            *heading = format!("Tab {number}");
            self.widget_generation = self.widget_generation.wrapping_add(1);
        }
        self.number = number;
    }

    /// What the window calls it to the person: a tab by its number, the console by its name.
    pub(super) fn called(&self) -> String {
        if self.id == CONSOLE {
            "Console".into()
        } else {
            format!("Tab {}", self.number)
        }
    }

    /// At the beginning of what it says of itself.
    fn what(&self) -> &'static str {
        if self.id == CONSOLE {
            "The console"
        } else {
            "The tab"
        }
    }

    pub(super) fn window_question(&self) -> bool {
        self.close
            .as_ref()
            .is_some_and(|c| c.suspended_tab.is_some())
    }

    /// The lifecycle and the clipboard can change while the window asks.
    /// Update the covered tab menu without disturbing the window's question.
    pub(super) fn set_tab_question(&mut self, menu: Option<Menu>) {
        if let Some(s) = self.close.as_mut().and_then(|c| c.suspended_tab.as_mut()) {
            if s.close.is_none() {
                s.menu = menu;
            }
        } else if let Some(menu) = menu {
            self.show_widget(menu);
        } else {
            self.clear_widget();
        }
    }

    /// A failed close becomes a tab notice even if the window question was
    /// answered over root. Request focus once, leaving normal switching intact.
    pub(crate) fn show_close_error(&mut self, text: String) {
        self.close = None;
        self.show_widget(question::notice(text));
        self.close_notice = true;
    }

    /// Session::close may fail to schedule its closer. Leave the tab in place
    /// and discard the failed request so a subsequent close can retry.
    pub(super) fn hangup_result(&mut self, from: Hangup, result: std::io::Result<()>) {
        match result {
            Err(e) => {
                let what = self.what();
                self.show_close_error(match from {
                    Hangup::Requested => {
                        format!("{what} could not begin its close. Close again to retry.")
                    }
                    Hangup::AfterExit => format!("{what} could not close ({}).", e.kind()),
                });
            }
            Ok(()) if matches!(from, Hangup::Requested) => {
                self.life.close_asked();
                self.poll_left_at = None;
            }
            Ok(()) => {}
        }
    }

    fn runs(&self) -> Runs {
        if self.telnet.is_some() {
            // Before the connection and after it there is nothing that could be lost.
            return if self.accepts_input() {
                Runs::Opaque(super::telnet::TELNET.into())
            } else {
                Runs::Idle
            };
        }
        self.started().runs(&self.session)
    }

    /// What the end of the window needs to know of this tab, which may be stuck then.
    pub(super) fn started(&self) -> StartedAs {
        StartedAs {
            telnet: self.telnet.clone(),
            for_files: self.for_files(),
            ssh: self.ssh.is_some(),
            named: self.named,
            program: self.program.clone(),
            profile: self.profile.clone(),
        }
    }

    pub(crate) fn close_target(&self) -> Option<CloseTarget> {
        self.close.as_ref().map(|c| c.target)
    }

    #[cfg(test)]
    pub(crate) fn awaiting_close(&self) -> bool {
        self.close.is_some() || self.poll_left_at.is_some()
    }

    pub(crate) fn request_close(&mut self, now: u64, target: CloseTarget) -> CloseAction {
        if self.ended() {
            return CloseAction::Finish(target);
        }
        if let Some(c) = &self.close {
            // A window request supersedes the tab's question (including for an
            // opaque tab that ignored Close now). Repeated requests just focus it.
            if c.target == CloseTarget::Window || target == CloseTarget::Tab {
                return CloseAction::Wait;
            }
        }
        let runs = self.runs();
        self.begin_close(now, target, &runs, false);
        CloseAction::Wait
    }

    fn begin_close(&mut self, now: u64, target: CloseTarget, runs: &Runs, keep_ended_tab: bool) {
        if self.asking_keyboard() {
            self.answer_keyboard(now, false);
        }
        let prompt = self
            .state
            .with(|s| matches!(s.term.prompt_mark(), Some('A' | 'B')));
        let (closer, act) = Closer::ask(runs, prompt);
        let suspended_tab = if target == CloseTarget::Window && matches!(act, Act::Ask(_)) {
            let previous = self.close.take();
            let menu = if previous.as_ref().is_none_or(|c| c.in_progress) {
                self.widget.take()
            } else {
                // The window question replaces an unanswered tab-close request.
                None
            };
            Some(Box::new(SuspendedTab {
                close: previous.filter(|c| c.in_progress),
                menu,
            }))
        } else {
            self.discard_paste();
            None
        };
        self.clear_widget();
        let idle_until = (act == Act::Hangup).then_some(now.saturating_add(5000));
        let kind = match runs {
            Runs::Idle => "idle",
            Runs::Programs(_) if keep_ended_tab => "left-behind",
            Runs::Programs(_) => "programs",
            Runs::Unknown => "unknown",
            Runs::Opaque(_) => "opaque",
        };
        self.close = Some(Close {
            target,
            closer,
            next: now.saturating_add(500),
            idle_until,
            keep_ended_tab,
            in_progress: false,
            question: kind,
            answer: "none",
            how: "graceful",
            suspended_tab,
        });
        self.apply_close(act);
    }

    pub(crate) fn answer_widget(&mut self, now: u64, answer: Action) {
        // An answer from a stale hit rectangle cannot apply to a new question.
        if !self.widget.as_ref().is_some_and(|m| {
            m.items
                .iter()
                .any(|i| i.action == answer && i.enabled.is_ok())
        }) {
            return;
        }
        match answer {
            Action::Paste => self.answer_paste(now),
            Action::TrustSshKey | Action::Cancel if self.asking_ssh() => {
                self.answer_ssh(answer == Action::TrustSshKey);
            }
            Action::AllowKeyboard | Action::Cancel if self.asking_keyboard() => {
                self.answer_keyboard(now, answer == Action::AllowKeyboard);
            }
            Action::CloseThem => {
                let runs = self.runs();
                self.begin_close(now, CloseTarget::Tab, &runs, true);
                if !matches!(runs, Runs::Idle) {
                    self.answer_close(now, Choice::CloseNow);
                }
            }
            Action::KeepTab | Action::Ok => self.clear_widget(),
            Action::Cancel if self.close.is_none() => {
                self.discard_paste();
                self.clear_widget();
            }
            Action::Cancel => self.answer_close(now, Choice::Cancel),
            Action::InterruptAndClose => self.answer_close(now, Choice::InterruptAndClose),
            Action::CloseNow => self.answer_close(now, Choice::CloseNow),
            Action::EndForcibly => self.answer_close(now, Choice::EndForcibly),
            _ => {}
        }
    }

    fn answer_close(&mut self, now: u64, choice: Choice) {
        let Some(c) = &mut self.close else { return };
        let Some(act) = c.closer.answer(choice, Duration::from_millis(now)) else {
            return;
        };
        c.next = now.saturating_add(500);
        c.answer = match choice {
            Choice::Cancel => "cancel",
            Choice::InterruptAndClose => "interrupt",
            Choice::CloseNow => "close-now",
            Choice::EndForcibly => "end-forcibly",
        };
        self.clear_widget();
        self.apply_close(act);
    }

    fn apply_close(&mut self, act: Act) {
        if matches!(act, Act::Interrupt | Act::Hangup) {
            self.discard_paste();
            self.close.as_mut().unwrap().suspended_tab = None;
        }
        let c = self.close.as_mut().expect("act belongs to this close");
        self.chrome_dirty = true;
        match act {
            Act::Ask(q) => {
                let choices: Vec<_> = q.choices.iter().copied().map(action).collect();
                if q.choices.contains(&Choice::EndForcibly) {
                    c.question = "still-running";
                }
                let window = c.target == CloseTarget::Window;
                let mut menu = question::close(q.words, &choices, action(q.default));
                if window {
                    menu.title_lines.insert(0, self.called());
                    for item in &mut menu.items {
                        item.scope = Scope::Window;
                    }
                }
                self.show_widget(menu);
            }
            Act::Interrupt => {
                c.in_progress = true;
                c.how = "after-ctrl-c";
                self.session.interrupt();
            }
            Act::Hangup => {
                c.in_progress = true;
                if c.answer == "close-now" {
                    c.how = "close-event";
                }
                self.hangup_result(Hangup::Requested, self.session.close());
            }
            Act::EndForcibly => {
                c.how = "forced-at-your-order";
                if let Err(e) = self.session.end_forcibly() {
                    let what = self.what();
                    self.show_close_error(format!("{what} could not close ({}).", e.kind()));
                }
            }
            Act::Cancelled => {
                log::info!(
                    "term.close: tab={} question={} answer={} how=cancelled",
                    self.id,
                    c.question,
                    c.answer
                );
                let resume = c.suspended_tab.take();
                self.close = resume.and_then(|previous| {
                    if let Some(menu) = previous.menu {
                        self.show_widget(menu);
                    }
                    previous.close
                });
                self.sync_ssh();
            }
        }
    }

    pub(crate) fn finish_close(&mut self, now: u64, acknowledged: bool) -> Option<CloseTarget> {
        let c = self.close.as_ref()?;
        let ended = acknowledged || self.ended() || self.session.is_closed();
        if let Some(until) = c.idle_until {
            if !ended && now < until {
                return None;
            }
        } else {
            if !ended && now < c.next {
                return None;
            }
            let runs = if ended { Runs::Idle } else { self.runs() };
            let c = self.close.as_mut().unwrap();
            c.next = now.saturating_add(500);
            let clock = Duration::from_millis(now);
            if let Some(act) = c.closer.tick(clock, &runs) {
                self.apply_close(act);
            }
            let c = self.close.as_mut()?;
            if ended && !c.closer.done() {
                // Interrupted may have just become HungUp on the end notification.
                c.closer.tick(clock, &Runs::Idle);
            }
            if runs == Runs::Idle && (ended || self.widget.is_some()) && !c.closer.done() {
                // Asked/AskedAgain do not transition on tick. The premise is gone.
                // Re-assess with Closer; an idle tab receives its graceful hang-up.
                let (idle, act) = Closer::ask(&runs, false);
                c.closer = idle;
                self.clear_widget();
                self.apply_close(act);
            }
            if !ended || !self.close.as_ref()?.closer.done() {
                return None;
            }
        }
        let c = self.close.take().unwrap();
        self.clear_widget();
        self.chrome_dirty = true;
        log::info!(
            "term.close: tab={} question={} answer={} how={}",
            self.id,
            c.question,
            c.answer,
            c.how
        );
        (!c.keep_ended_tab).then_some(c.target)
    }
}
