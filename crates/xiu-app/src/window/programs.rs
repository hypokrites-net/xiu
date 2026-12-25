//! What a profile may start is the user's word alone. A change that another program or a paste asks for waits in the
//! shell; here the window shows it and takes the answer. Also the look for the programs that the settings offer.
use super::*;
use xiu_core::profiles::{NewStart, Offer};
use xiu_core::question;

/// A yes counts only after the question stood there whole for this long: whoever was typing or choosing something in a
/// tab when it came cannot have meant it.
const SHOWN_FOR: u64 = 1000;
/// How long other programs cannot ask again after a no.
const QUIET_FOR: u64 = 60_000;

#[derive(Default)]
pub(super) struct Programs {
    asked: Option<Asked>,
    quiet_until: Option<u64>,
    finder: Option<std::sync::mpsc::Receiver<Vec<Offer>>>,
}

struct Asked {
    starts: Vec<NewStart>,
    shown_at: Option<u64>,
}

impl Programs {
    /// The question stays while another program is in front, and has to be read anew after that.
    pub(super) fn out_of_sight(&mut self) {
        if let Some(asked) = &mut self.asked {
            asked.shown_at = None;
        }
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Whether the panel in front is this question.
    pub(super) fn asks_program(&self) -> bool {
        let identity = menu::Identity::Reserved(menu::Reserved::Program);
        self.surfaces
            .menu
            .as_ref()
            .is_some_and(|m| m.identity == identity)
    }

    /// Before a command of another program runs.
    pub(super) fn pause_questions(&mut self, now: u64) {
        let paused = self.programs.quiet_until.is_some_and(|until| now < until);
        if let Some(shell) = &mut self.shell {
            shell.pause_asking(paused);
        }
    }

    /// Shows what waits, once nothing else is in front of it. It waits on as long as nobody answers.
    pub(super) fn ask_program(&mut self) {
        let Some(shell) = &mut self.shell else { return };
        let starts = shell.asked_starts();
        let asking = self.asks_program();
        if starts.is_empty() {
            // Meanwhile a hand made the same change, or took back what this one needs.
            if let Some(shell) = &mut self.shell {
                shell.answer_asked(&[], true);
            }
            if asking {
                self.close_question();
            }
            return;
        }
        let same = self
            .programs
            .asked
            .as_ref()
            .is_some_and(|a| a.starts == starts);
        let free = self.focused
            && self.surfaces.owner().is_none()
            && self.surfaces.address.is_none()
            && !self.keyboard.page.active();
        if if asking { same } else { !free } {
            return;
        }
        self.cancel_pointer();
        self.cancel_composition();
        self.widget_pointer.layout = None;
        self.surfaces.menu = Some(question::program(&starts));
        self.programs.asked = Some(Asked {
            starts,
            shown_at: None,
        });
    }

    /// After each frame on the screen.
    pub(super) fn program_shown(&mut self, now: u64) {
        let whole = self.focused
            && self
                .widget_pointer
                .shows_question(&self.surfaces, menu::Reserved::Program);
        if let Some(asked) = &mut self.programs.asked {
            asked.shown_at = asked.shown_at.filter(|_| whole).or(whole.then_some(now));
        }
    }

    fn close_question(&mut self) {
        self.surfaces.menu = None;
        self.programs.asked = None;
        self.widget_pointer.layout = None;
    }

    /// Whether `outcome` was for this question.
    pub(super) fn program_answer(&mut self, now: u64, outcome: MenuOutcome) -> bool {
        if self.surfaces.owner() != Some(Owner::Menu) || !self.asks_program() {
            return false;
        }
        let (Some(shell), Some(asked)) = (&mut self.shell, &self.programs.asked) else {
            return false;
        };
        match outcome {
            MenuOutcome::Activate(menu::Action::AllowProgram) => {
                if !self.focused {
                    return true;
                }
                let Some(at) = asked.shown_at else {
                    self.surfaces.message =
                        Some("Make the window larger to see the whole command first".into());
                    return true;
                };
                if now < at.saturating_add(SHOWN_FOR) {
                    return true;
                }
                // Not made when something changed since: then it is asked anew.
                shell.answer_asked(&asked.starts, true);
            }
            MenuOutcome::Activate(menu::Action::Cancel) => {
                shell.answer_asked(&[], false);
                self.programs.quiet_until = Some(now.saturating_add(QUIET_FOR));
                self.surfaces.message = Some("The profiles stay as they are".into());
            }
            // A click beside it is no answer.
            _ => return true,
        }
        self.close_question();
        true
    }

    /// The settings show the programs of this computer: looks for them beside the window's own work.
    pub(super) fn look_for_programs(&mut self, look: fn() -> Vec<Offer>) {
        let Some(shell) = &mut self.shell else { return };
        if shell.take_offers_wanted() && self.programs.finder.is_none() {
            let (found, finder) = std::sync::mpsc::channel();
            let events = self.events.clone();
            let thread = std::thread::Builder::new().name("xiu-programs".into());
            let started = thread.spawn(move || {
                let _ = found.send(look());
                events.send(UserEvent::Wake);
            });
            if started.is_ok() {
                self.programs.finder = Some(finder);
            } else {
                shell.set_offers(Vec::new());
            }
        }
        let Some(finder) = &self.programs.finder else {
            return;
        };
        match finder.try_recv() {
            Ok(offers) => shell.set_offers(offers),
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => shell.set_offers(Vec::new()),
        }
        self.programs.finder = None;
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

/// What starts otherwise since another window or program changed the kept profiles, for Root.
pub(super) fn changed_outside(starts: &[NewStart]) -> Vec<String> {
    starts
        .iter()
        .map(|s| {
            format!(
                "Changed outside this window: {} starts {}",
                s.name, s.command
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "programs_tests.rs"]
mod tests;
