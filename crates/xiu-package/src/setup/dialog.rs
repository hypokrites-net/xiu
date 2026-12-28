//! The pages of the setup's window, without the window: what each shows, and where a button leads.

use super::{End, Found, Look, Report, Step};
use crate::product::{NAME, SETTINGS, SHORT};
use crate::windows::Wants;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Install,
    Upgrade,
    Repair,
    Uninstall,
    /// Leads to the second question.
    Replace,
    /// The answer to it.
    ReplaceNewer,
    Start,
    Cancel,
    Close,
}

impl Button {
    /// With `&` before the letter that presses it together with Alt.
    pub fn label(self) -> &'static str {
        match self {
            Self::Install => "&Install",
            Self::Upgrade => "&Upgrade",
            Self::Repair => "&Repair",
            Self::Uninstall => "U&ninstall",
            Self::Replace => "Install &older…",
            Self::ReplaceNewer => "&Replace",
            Self::Start => "&Start",
            Self::Cancel => "Cancel",
            Self::Close => "&Close",
        }
    }
}

/// The two boxes: a shortcut on the desktop, the folder in PATH.
pub const BOXES: [&str; 2] = [
    "Shortcut on the &desktop",
    "Add it to the &PATH of your account",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    pub heading: String,
    pub text: String,
    /// Whether each of [`BOXES`] is ticked, when the page has them.
    pub boxes: Option<[bool; 2]>,
    pub buttons: Vec<Button>,
    /// The one that Enter presses.
    pub first: usize,
}

/// What the window has to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Nothing,
    Act(Step, Wants),
    /// Start the program, then close.
    Start,
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    First,
    /// Shall a newer version go?
    Newer(String),
    Uninstall,
    Working(Step),
    /// A program of the installation runs.
    Waiting(Step, Vec<String>),
    Finished(Step, Report),
}

/// As many lines as a window has room for.
fn short(lines: &[String]) -> String {
    const MOST: usize = 8;
    let mut out = lines[..lines.len().min(MOST)].join("\n");
    if lines.len() > MOST {
        out += &format!("\nand {} more (/log FILE has all)", lines.len() - MOST);
    }
    out
}

pub struct Dialog {
    version: String,
    look: Look,
    page: Page,
    /// A step is on its way. While the window waits it only finds out whether something still runs.
    acting: bool,
    /// Cancel was pressed meanwhile.
    leaving: bool,
    end: End,
}

impl Dialog {
    pub fn new(version: String, look: Look, uninstall: bool) -> Self {
        let page = match (uninstall, &look.found) {
            (false, _) => Page::First,
            (true, Found::Nothing) if !look.remains => Page::Finished(
                Step::Uninstall,
                Report {
                    end: End::Nothing,
                    lines: vec![format!("{NAME} is not installed for your account.")],
                },
            ),
            (true, _) => Page::Uninstall,
        };
        let end = match &page {
            Page::Finished(_, report) => report.end,
            _ => End::Cancelled,
        };
        Self {
            version,
            look,
            page,
            acting: false,
            leaving: false,
            end,
        }
    }

    /// The exit code, once the window is closed.
    pub fn end(&self) -> End {
        self.end
    }

    /// Whether [`Self::tick`] has something to do.
    pub fn waits(&self) -> bool {
        matches!(self.page, Page::Waiting(..))
    }

    fn installed(&self) -> &str {
        match &self.look.found {
            Found::Older(version) | Found::Newer(version) => version,
            _ => &self.version,
        }
    }

    pub fn view(&self) -> View {
        let (version, folder) = (&self.version, &self.look.folder);
        let boxes = [self.look.wants.desktop, self.look.wants.path].map(|b| b == Some(true));
        let title = format!("{NAME} {version}");
        let mut view = View {
            heading: title.clone(),
            text: String::new(),
            boxes: None,
            buttons: vec![Button::Cancel],
            first: 0,
        };
        match &self.page {
            Page::First => {
                let button;
                (view.text, button) = match &self.look.found {
                    Found::Nothing if self.look.remains => (
                        format!(
                            "An earlier run was stopped before its end, in\n{folder}\n\n\
                             Install puts everything there. Uninstall removes what is left."
                        ),
                        Button::Install,
                    ),
                    Found::Nothing => (
                        format!("It is installed for your account alone, in\n{folder}"),
                        Button::Install,
                    ),
                    Found::Older(now) => (
                        format!(
                            "{now} is installed and will be upgraded, in\n{folder}\n\nYour settings stay."
                        ),
                        Button::Upgrade,
                    ),
                    Found::Same => (
                        format!(
                            "This version is installed already, in\n{folder}\n\n\
                             Repair puts back what is missing or was changed. Your settings stay."
                        ),
                        Button::Repair,
                    ),
                    Found::Newer(now) => (
                        format!("{now} is installed, which is newer, in\n{folder}"),
                        Button::Replace,
                    ),
                };
                view.buttons = match button {
                    _ if button == Button::Repair || self.look.remains => {
                        vec![button, Button::Uninstall, Button::Cancel]
                    }
                    _ => vec![button, Button::Cancel],
                };
                if button == Button::Replace {
                    view.first = 1;
                } else {
                    view.boxes = Some(boxes);
                }
            }
            Page::Newer(now) => {
                view.heading = format!("Replace {now} by the older {version}?");
                view.text = format!(
                    "What {now} wrote into your settings may not be understood by {version}."
                );
                view.buttons = vec![Button::ReplaceNewer, Button::Cancel];
                view.first = 1;
            }
            Page::Uninstall => {
                view.heading = if self.look.remains {
                    format!("Uninstall what is left of {NAME}?")
                } else {
                    format!("Uninstall {NAME} {}?", self.installed())
                };
                view.text = format!(
                    "It is removed from\n{folder}\n\nYour settings are kept, in {} and in the registry in {}.",
                    SETTINGS[0], SETTINGS[1]
                );
                view.buttons = vec![Button::Uninstall, Button::Cancel];
            }
            Page::Working(step) => {
                view.text = match step {
                    Step::Uninstall => "Uninstalling…".into(),
                    _ => "Installing…".into(),
                };
                view.buttons.clear();
            }
            Page::Waiting(_, files) => {
                view.heading = format!("{SHORT} is running");
                view.text = format!(
                    "Close its windows. The setup waits, and goes on by itself.\n\n{}",
                    short(files)
                );
            }
            Page::Finished(step, report) => {
                let done = report.end == End::Done;
                if !done && report.end != End::Nothing {
                    view.heading = "That did not work".into();
                }
                view.text = short(&report.lines);
                view.buttons = if done && *step != Step::Uninstall {
                    vec![Button::Start, Button::Close]
                } else {
                    vec![Button::Close]
                };
            }
        }
        view
    }

    /// A box was ticked or cleared.
    pub fn tick_box(&mut self, which: usize, on: bool) {
        let place = if which == 0 {
            &mut self.look.wants.desktop
        } else {
            &mut self.look.wants.path
        };
        *place = Some(on);
    }

    fn act(&mut self, step: Step) -> Task {
        self.page = Page::Working(step);
        self.acting = true;
        Task::Act(step, self.look.wants)
    }

    /// A button was pressed. One that the page does not have does nothing.
    pub fn press(&mut self, button: Button) -> Task {
        if !self.view().buttons.contains(&button) {
            return Task::Nothing;
        }
        match button {
            Button::Install | Button::Upgrade | Button::Repair => self.act(Step::Install),
            Button::ReplaceNewer => self.act(Step::Replace),
            Button::Replace => {
                self.page = Page::Newer(self.installed().into());
                Task::Nothing
            }
            Button::Uninstall if self.page == Page::Uninstall => self.act(Step::Uninstall),
            Button::Uninstall => {
                self.page = Page::Uninstall;
                Task::Nothing
            }
            Button::Start => Task::Start,
            // the step may have found the way free just now: its answer is waited for
            Button::Cancel if self.acting => {
                self.leaving = true;
                Task::Nothing
            }
            Button::Cancel | Button::Close => Task::Close,
        }
    }

    /// The cross of the window, or Esc.
    pub fn close(&mut self) -> Task {
        match self.view().buttons.last() {
            Some(last) => self.press(*last),
            None => Task::Nothing,
        }
    }

    /// Called again and again while the window waits.
    pub fn tick(&mut self) -> Task {
        match self.page {
            Page::Waiting(step, _) if !self.acting => {
                self.acting = true;
                Task::Act(step, self.look.wants)
            }
            _ => Task::Nothing,
        }
    }

    /// The step that [`Task::Act`] asked for has ended.
    pub fn report(&mut self, report: Report) -> Task {
        self.acting = false;
        let (Page::Working(step) | Page::Waiting(step, _)) = self.page else {
            return Task::Nothing;
        };
        if report.end == End::Running {
            self.page = Page::Waiting(step, report.lines);
            return if self.leaving {
                Task::Close
            } else {
                Task::Nothing
            };
        }
        self.end = report.end;
        self.page = Page::Finished(step, report);
        Task::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(found: Found, uninstall: bool) -> Dialog {
        let look = Look {
            found,
            folder: r"C:\P\liminal-xiu".into(),
            wants: Wants {
                desktop: Some(false),
                path: Some(true),
            },
            remains: false,
        };
        Dialog::new("1.2.0".into(), look, uninstall)
    }

    #[test]
    fn what_a_stopped_run_left_can_be_finished_or_uninstalled() {
        let look = Look {
            remains: true,
            ..dialog(Found::Nothing, false).look
        };
        let mut d = Dialog::new("1.2.0".into(), look.clone(), false);
        let buttons = [Button::Install, Button::Uninstall, Button::Cancel];
        assert_eq!(d.view().buttons, buttons);
        assert!(d.view().text.contains("stopped before its end"));
        assert_eq!(d.press(Button::Uninstall), Task::Nothing);
        assert!(matches!(
            d.press(Button::Uninstall),
            Task::Act(Step::Uninstall, _)
        ));
        let mut d = Dialog::new("1.2.0".into(), look, true);
        assert!(d.view().heading.contains("what is left"));
        assert!(matches!(
            d.press(Button::Uninstall),
            Task::Act(Step::Uninstall, _)
        ));
    }

    fn report(end: End) -> Report {
        Report {
            end,
            lines: vec!["what was done".into()],
        }
    }

    #[test]
    fn a_first_install_has_the_boxes_and_ends_with_start() {
        let mut d = dialog(Found::Nothing, false);
        let view = d.view();
        assert_eq!(view.heading, "Liminal Xiu 1.2.0");
        assert!(view.text.contains(r"C:\P\liminal-xiu"), "{}", view.text);
        assert_eq!(view.boxes, Some([false, true]));
        assert_eq!(view.buttons, [Button::Install, Button::Cancel]);
        assert_eq!(view.first, 0);
        d.tick_box(0, true);
        d.tick_box(1, false);
        assert_eq!(d.view().boxes, Some([true, false]));
        let wants = Wants {
            desktop: Some(true),
            path: Some(false),
        };
        assert_eq!(d.press(Button::Install), Task::Act(Step::Install, wants));
        // nothing can be pressed or closed while it works
        assert!(d.view().buttons.is_empty());
        assert_eq!(d.press(Button::Install), Task::Nothing);
        assert_eq!(d.close(), Task::Nothing);
        assert_eq!(d.tick(), Task::Nothing);
        assert_eq!(d.report(report(End::Done)), Task::Nothing);
        assert_eq!(d.view().text, "what was done");
        assert_eq!(d.view().buttons, [Button::Start, Button::Close]);
        assert_eq!(d.end(), End::Done);
        assert_eq!(d.press(Button::Start), Task::Start);
        assert_eq!(d.close(), Task::Close);
    }

    #[test]
    fn an_older_version_is_named_and_upgraded() {
        let mut d = dialog(Found::Older("1.1.0b".into()), false);
        let view = d.view();
        assert!(
            view.text
                .starts_with("1.1.0b is installed and will be upgraded")
        );
        assert_eq!(view.buttons, [Button::Upgrade, Button::Cancel]);
        assert!(matches!(
            d.press(Button::Upgrade),
            Task::Act(Step::Install, _)
        ));
    }

    #[test]
    fn the_same_version_offers_repair_or_uninstall() {
        let mut d = dialog(Found::Same, false);
        let buttons = [Button::Repair, Button::Uninstall, Button::Cancel];
        assert_eq!(d.view().buttons, buttons);
        assert_eq!(d.press(Button::Uninstall), Task::Nothing);
        let view = d.view();
        assert_eq!(view.heading, "Uninstall Liminal Xiu 1.2.0?");
        assert!(view.text.contains(SETTINGS[0]) && view.text.contains(SETTINGS[1]));
        assert!(matches!(
            d.press(Button::Uninstall),
            Task::Act(Step::Uninstall, _)
        ));
        d.report(report(End::Done));
        assert_eq!(d.view().buttons, [Button::Close]);
        let mut d = dialog(Found::Same, false);
        assert!(matches!(
            d.press(Button::Repair),
            Task::Act(Step::Install, _)
        ));
    }

    #[test]
    fn a_newer_version_goes_only_after_a_second_question() {
        let mut d = dialog(Found::Newer("1.4.0".into()), false);
        let view = d.view();
        assert_eq!((view.boxes, view.first), (None, 1));
        assert_eq!(view.buttons, [Button::Replace, Button::Cancel]);
        assert_eq!(d.press(Button::Install), Task::Nothing);
        assert_eq!(d.press(Button::ReplaceNewer), Task::Nothing);
        assert_eq!(d.press(Button::Replace), Task::Nothing);
        let view = d.view();
        assert_eq!(view.heading, "Replace 1.4.0 by the older 1.2.0?");
        // Enter keeps the newer one
        assert_eq!(view.buttons[view.first], Button::Cancel);
        assert!(matches!(
            d.press(Button::ReplaceNewer),
            Task::Act(Step::Replace, _)
        ));
        let mut d = dialog(Found::Newer("1.4.0".into()), false);
        d.press(Button::Replace);
        assert_eq!(d.close(), Task::Close);
        assert_eq!(d.end(), End::Cancelled);
    }

    #[test]
    fn a_running_program_is_named_and_waited_for() {
        let mut d = dialog(Found::Older("1.1.0b".into()), false);
        d.press(Button::Upgrade);
        d.report(report(End::Running));
        assert!(d.waits());
        assert_eq!(d.view().heading, "Xiu is running");
        assert!(d.view().text.contains("what was done"));
        assert_eq!(d.view().buttons, [Button::Cancel]);
        // one question at a time, for the same step
        assert!(matches!(d.tick(), Task::Act(Step::Install, _)));
        assert_eq!(d.tick(), Task::Nothing);
        d.report(report(End::Running));
        assert!(matches!(d.tick(), Task::Act(Step::Install, _)));
        d.report(report(End::Done));
        assert!(!d.waits());
        assert_eq!(d.end(), End::Done);

        // Cancel between two questions, and during one: it closes unless the step went through
        for (during, end) in [
            (false, End::Running),
            (true, End::Running),
            (true, End::Done),
        ] {
            let mut d = dialog(Found::Same, true);
            d.press(Button::Uninstall);
            d.report(report(End::Running));
            if !during {
                assert_eq!(d.press(Button::Cancel), Task::Close);
                assert_eq!(d.end(), End::Cancelled);
                continue;
            }
            d.tick();
            assert_eq!(d.press(Button::Cancel), Task::Nothing);
            let after = d.report(report(end));
            if end == End::Done {
                assert_eq!((after, d.end()), (Task::Nothing, End::Done));
                assert_eq!(d.view().buttons, [Button::Close]);
            } else {
                assert_eq!((after, d.end()), (Task::Close, End::Cancelled));
            }
        }
    }

    #[test]
    fn a_failure_is_told_and_offers_no_start() {
        let mut d = dialog(Found::Nothing, false);
        d.press(Button::Install);
        d.report(report(End::Failed));
        assert_eq!(d.view().heading, "That did not work");
        assert_eq!(d.view().buttons, [Button::Close]);
        assert_eq!(d.end(), End::Failed);
        let many: Vec<String> = (0..20).map(|n| n.to_string()).collect();
        assert!(short(&many).ends_with("6\n7\nand 12 more (/log FILE has all)"));
        let d = dialog(Found::Nothing, true);
        assert!(d.view().text.contains("is not installed"));
        assert_eq!(
            (d.end(), d.view().buttons),
            (End::Nothing, vec![Button::Close])
        );
    }
}
