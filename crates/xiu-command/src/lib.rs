//! Xiu's compiled-in commands. The host authenticates the caller, schedules the command and
//! delivers its output.

mod builtin;
mod registry;
pub mod session;
pub mod wire;

pub use builtin::{
    CONSOLE, DEFAULT_MARK, LocalAction, LocalCommand, PROFILE_USAGE, TerminalAction, builtins,
    current_scheme, describe, format_help, local_commands, session_address, unsafe_char,
};
pub use registry::{
    Caller, CompletionValues, LocalRegistry, RegisterError, Registry, check, complete,
};

/// Xiu's version as people read it, MAJOR.MINOR.SUB.REVISION and a letter: Cargo's `1.0.1-alpha.8` is 1.0.1.8a, and
/// `1.0.0-alpha` is 1.0.0a. An odd SUB is development, an even one a release; REVISION counts the builds. Every place
/// that shows the version takes it from here.
pub const VERSION: &str = match std::str::from_utf8(SHOWN.0.split_at(SHOWN.1).0) {
    Ok(text) => text,
    Err(_) => panic!("a version is ASCII"),
};

const SHOWN: ([u8; 48], usize) = shown(env!("CARGO_PKG_VERSION"));

/// The three numbers, then REVISION behind a point, then the first letter of `alpha` or `beta`.
const fn shown(cargo: &str) -> ([u8; 48], usize) {
    let (from, mut to) = (cargo.as_bytes(), [0; 48]);
    let (mut at, mut len, mut letter) = (0, 0, 0);
    while at < from.len() {
        if from[at] == b'-' && at + 1 < from.len() {
            letter = from[at + 1];
            at += 1;
            while at < from.len() && from[at] != b'.' {
                at += 1;
            }
            continue;
        }
        to[len] = from[at];
        len += 1;
        at += 1;
    }
    if letter != 0 {
        to[len] = letter;
        len += 1;
    }
    (to, len)
}

/// The authorization a command requires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rating {
    Query,
    Act,
    Log,
}

/// The host calls window commands on its UI thread and long-running commands on a worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    UiThread,
    Worker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Done = 0,
    Failed = 1,
    Usage = 2,
    /// The CLI could not connect to a window.
    NoWindow = 3,
    Refused = 4,
}

impl Status {
    pub const fn code(self) -> u8 {
        self as u8
    }
}

impl TryFrom<u8> for Status {
    type Error = ();

    fn try_from(code: u8) -> Result<Self, Self::Error> {
        match code {
            0 => Ok(Self::Done),
            1 => Ok(Self::Failed),
            2 => Ok(Self::Usage),
            3 => Ok(Self::NoWindow),
            4 => Ok(Self::Refused),
            _ => Err(()),
        }
    }
}

/// A plug-in can keep its own state. Its metadata stays constant while registered.
pub trait Command: Send + Sync {
    /// The leading argument words that select this command, e.g. `&["scheme", "set"]`.
    fn name(&self) -> &'static [&'static str];
    /// One line for the registry listing.
    fn help(&self) -> &'static str;
    fn usage(&self) -> &'static str;
    fn rating(&self) -> Rating;
    fn runs_on(&self) -> Where;
    /// `args` begins after the matched name path.
    fn run(&self, ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Status;
}

/// An output sink accepts bytes on either channel. A closed sink ends a streaming command.
pub trait Output {
    fn stdout(&mut self, bytes: &[u8]) -> Result<(), OutputClosed>;
    fn stderr(&mut self, bytes: &[u8]) -> Result<(), OutputClosed>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputClosed;

/// Read-only command descriptions for `help` and `help COMMAND`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Help {
    pub name: &'static [&'static str],
    pub help: &'static str,
    pub usage: &'static str,
    pub rating: Rating,
}

/// Display data in tab order. A number in a command is a one-based position,
/// independent of the stable IDs used by the session and transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabInfo {
    pub title: String,
    pub url: String,
    pub state: &'static str,
}

/// A request for the owning window. Open carries untrusted text until the
/// host resolves it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabRequest {
    Select(usize),
    Next,
    Prev,
    Open(String),
    /// A new tab without an address.
    New,
    Close(Option<usize>),
    Rename(usize, String),
    /// The window's own terminal, which has no tab.
    Console,
    /// Xiu's own command line.
    Root,
}

/// The settings editor and commands share these actions. None opens a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileRequest<'a> {
    List,
    Show(&'a str),
    New(&'a str, Option<&'a str>),
    Set(&'a str, &'a str, &'a str),
    Delete(&'a str),
}

impl<'a> ProfileRequest<'a> {
    pub fn parse(verb: &str, args: &'a [String]) -> Option<Self> {
        Some(match (verb, args) {
            ("list", []) => Self::List,
            ("show", [name]) => Self::Show(name),
            ("new", [name]) => Self::New(name, None),
            ("new", [name, url]) => Self::New(name, Some(url)),
            ("set", [name, field, value]) => Self::Set(name, field, value),
            ("delete", [name]) => Self::Delete(name),
            _ => return None,
        })
    }
}

/// How much of the window's ground there is: the rest lets through what is behind the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opacity {
    /// In percent, from [`Opacity::LEAST`] to 100; 100 is a solid window.
    pub percent: u8,
    /// Cells to which a program gave a colour of its own are let through too.
    pub cells: bool,
    /// What is behind the window is blurred, where the system does that.
    pub blur: bool,
}

impl Default for Opacity {
    fn default() -> Self {
        Self::SOLID
    }
}

impl Opacity {
    /// The weakest ground there is, in percent.
    pub const LEAST: u8 = 30;
    /// What one press of a key changes, in percent.
    pub const STEP: u8 = 5;
    pub const SOLID: Self = Self {
        percent: 100,
        cells: false,
        blur: false,
    };

    /// Whether `percent` is one a ground can have.
    pub fn in_range(percent: u8) -> bool {
        (Self::LEAST..=100).contains(&percent)
    }

    /// One step more of the ground, or one less, on the steps from the least to solid.
    pub fn stepped(self, more: bool) -> Self {
        let step = Self::STEP;
        let percent = if more {
            (self.percent / step + 1) * step
        } else {
            self.percent.div_ceil(step).saturating_sub(1) * step
        };
        Self {
            percent: percent.clamp(Self::LEAST, 100),
            ..self
        }
    }

    /// As it is kept: the percent, then a word for each of the two that is on.
    pub fn words(self) -> String {
        let mut words = self.percent.to_string();
        for (on, word) in [(self.cells, " cells"), (self.blur, " blur")] {
            if on {
                words.push_str(word);
            }
        }
        words
    }

    /// From what [`Opacity::words`] gave; none for anything else.
    pub fn from_words(words: &str) -> Option<Self> {
        let mut words = words.split(' ');
        let percent = words.next()?;
        let plain = !percent.is_empty() && percent.bytes().all(|b| b.is_ascii_digit());
        let percent = percent
            .parse()
            .ok()
            .filter(|p| plain && Self::in_range(*p))?;
        let mut kept = Self {
            percent,
            ..Self::SOLID
        };
        for word in words {
            let on = match word {
                "cells" if !kept.cells && !kept.blur => &mut kept.cells,
                "blur" if !kept.blur => &mut kept.blur,
                _ => return None,
            };
            *on = true;
        }
        Some(kept)
    }
}

/// Presentation settings and window metadata available to a command.
/// It cannot write to a pty or read the screen, scrollback, selection or clipboard.
pub trait Context {
    fn command_help(&self) -> Vec<Help>;
    fn version(&self) -> &str;
    fn backend_text(&self) -> String;
    /// Scheme names and descriptions in display order. The first is the default.
    fn schemes(&self) -> &[(String, String)];
    fn active_scheme(&self) -> Option<&str>;
    /// Select a scheme by name (case-insensitive) or disable it with `none`. Reject unknown names.
    fn set_scheme(&mut self, name: &str) -> bool;
    /// The plug-ins at the right of the row of tabs, in their order.
    fn row(&self) -> &[String];
    /// Every plug-in there is for the row, by name.
    fn row_plugins(&self) -> &[String];
    /// Put these plug-ins at the right of the row, in this order; none is an empty right side. Reject the
    /// whole list when it has a name that no plug-in has.
    fn set_row(&mut self, plugins: &[String]) -> bool;
    /// The row's set of colours, and every set there is.
    fn row_colours(&self) -> &str;
    fn row_colour_sets(&self) -> &[String];
    /// Choose the row's set of colours by name. Reject unknown names.
    fn set_row_colours(&mut self, name: &str) -> bool;
    /// How see-through the window's ground is.
    fn opacity(&self) -> Opacity;
    /// Make it so. Refuse a percent no ground can have.
    fn set_opacity(&mut self, opacity: Opacity) -> bool;
    /// Why this window stays solid whatever is chosen, and why nothing behind it is blurred:
    /// each none where the system does it.
    fn opacity_limits(&self) -> (Option<&str>, Option<&str>);
    /// Whether a profile asks for a see-through window in its tabs.
    fn see_through_profile(&self) -> bool;
    /// Where in the window the row stands: `bottom` or `top`.
    fn row_at(&self) -> &str;
    /// Put the row at `bottom` or `top`. Reject every other word.
    fn set_row_at(&mut self, place: &str) -> bool;
    /// Whose a right click is while the program in front takes the mouse: `menu` or `program`.
    fn right_click(&self) -> &str;
    /// Give it to the `menu` or to the `program`. Reject every other word.
    fn set_right_click(&mut self, to: &str) -> bool;
    /// What a new tab is: `page`, on which one picks a session, or `default`, the default profile.
    fn new_tabs(&self) -> &str;
    /// Make it the `page` or the `default` profile. Reject every other word.
    fn set_new_tabs(&mut self, to: &str) -> bool;
    /// How many of the last sessions are kept. None while that is switched off. Which ones is not told: a
    /// program in a tab may ask.
    fn recent(&self) -> Option<usize>;
    /// Keep them, or forget them and keep no more.
    fn set_recent(&mut self, on: bool);
    fn clear_recent(&mut self);
    /// Whether the window shows its frames a second.
    fn frames(&self) -> bool;
    fn set_frames(&mut self, on: bool);
    fn mystify(&self) -> bool;
    fn set_mystify(&mut self, on: bool);
    fn overlay(&self) -> bool;
    fn set_overlay(&mut self, shown: bool);
    fn set_title(&mut self, title: &str);
    fn set_times(&mut self, shown: bool);
    /// The window's latest snapshot in display order.
    fn tabs(&self) -> &[TabInfo];
    /// The window's own terminal, which is not among the tabs. None where the host has not told it.
    fn console(&self) -> Option<&TabInfo>;
    /// Returns false when this host has no tab controller or its queue is full.
    fn request_tab(&mut self, request: TabRequest) -> bool;
    fn profile(&mut self, request: ProfileRequest<'_>) -> Result<String, &'static str>;
    /// Queue a return to flat, or report the scene model's static usage error.
    fn reset_scene(&mut self, args: &[String]) -> Result<(), &'static str>;
}

#[cfg(test)]
mod version_tests {
    #[test]
    fn a_build_shows_its_four_numbers_and_its_letter() {
        for (cargo, want) in [
            ("1.0.0-alpha", "1.0.0a"),
            ("1.0.1-alpha.8", "1.0.1.8a"),
            ("1.0.1-beta.12", "1.0.1.12b"),
            ("1.0.2", "1.0.2"),
        ] {
            let (text, len) = super::shown(cargo);
            assert_eq!(std::str::from_utf8(&text[..len]).unwrap(), want);
        }
    }
}
