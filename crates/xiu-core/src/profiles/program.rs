//! The program a `shell://` profile names: its full path, or a plain name that is looked up in
//! PATH when the tab starts. Nothing here looks at a disk. What a change would start is worked out
//! here too, so that a change that no one made by hand can be shown before it is made.

use super::{Profile, Profiles, clean};

const LIMIT: usize = 1024;
pub(super) const ONLY_SHELL: &str = "A program goes with the session URL shell:// only";

/// A name that PATH can hold. No folder, no drive, nothing that reads as a switch or as two words.
fn name(text: &str) -> bool {
    !text.contains(['/', '\\', ':', ' ', '"']) && !text.starts_with('-') && !text.ends_with('.')
}

fn absolute(text: &str, windows: bool) -> bool {
    if !windows {
        return text.starts_with('/');
    }
    let drive = matches!(text.as_bytes(), [d, b':', b'\\' | b'/', ..] if d.is_ascii_alphabetic());
    // Windows drops a dot at the end, so the file is not the one the name shows. `\\.\` and
    // `\\?\` name devices and unparsed paths.
    (drive || text.starts_with(r"\\") && !text.starts_with(r"\\.\") && !text.starts_with(r"\\?\"))
        && !text.contains('"')
        && !text.ends_with('.')
}

fn well_formed(text: &str) -> bool {
    !text.is_empty() && text.len() <= LIMIT && text.trim() == text && clean(text)
}

/// Whether a kept value can be a program, on this system or on the other.
pub(super) fn valid(text: &str) -> bool {
    well_formed(text) && (name(text) || absolute(text, false) || absolute(text, true))
}

/// The value of an edit. A path copied in the Explorer comes in double quotes.
pub(super) fn parse(value: &str, windows: bool) -> Result<String, &'static str> {
    let value = value.trim();
    let text = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    if !well_formed(text) || !(name(text) || absolute(text, windows)) {
        return Err("Use the program's full path, or a name found in PATH. Its words go into args");
    }
    Ok(text.into())
}

/// A program that is offered in the settings: what the session of a profile becomes with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub label: String,
    pub url: String,
    pub program: String,
    pub args: Vec<String>,
}

impl Offer {
    pub fn is_of(&self, p: &Profile) -> bool {
        p.url == self.url && p.program == self.program && p.args == self.args
    }

    pub(super) fn give(&self, p: &mut Profile) {
        p.url.clone_from(&self.url);
        p.program.clone_from(&self.program);
        p.args.clone_from(&self.args);
    }

    pub(super) fn of(p: &Profile) -> Self {
        Self {
            label: String::new(),
            url: p.url.clone(),
            program: p.program.clone(),
            args: p.args.clone(),
        }
    }
}

/// One profile whose program a change brings in, or starts at more occasions than before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewStart {
    pub name: String,
    pub command: String,
    pub folder: String,
    /// It is the profile of every new tab.
    pub default: bool,
    /// It opens with the window.
    pub startup: bool,
}

impl Profile {
    /// The program and its words as they are typed, or nothing without a program.
    pub fn command(&self) -> Option<String> {
        if self.program.is_empty() {
            return None;
        }
        let mut text = super::args::word(&self.program);
        if !self.args.is_empty() {
            text.push(' ');
            text.push_str(&self.args_text());
        }
        Some(text)
    }
}

impl Profiles {
    /// How often a program starts with the window: the default profile's in the console, and once for each
    /// time that the profile stands in the startup list.
    fn opens_with_window(&self, name: &str) -> usize {
        let listed = self.startup.iter().filter(|n| *n == name).count();
        usize::from(self.default == name) + listed
    }

    /// The programs that start by this collection and did not by `before`: under a name that had
    /// another command or none, in another folder, or at more occasions.
    pub fn new_starts(&self, before: &Self) -> Vec<NewStart> {
        self.entries
            .iter()
            .filter(|p| !p.program.is_empty())
            .filter_map(|p| {
                let default = self.default == p.name;
                let opened = self.opens_with_window(&p.name);
                let same = before.get(&p.name).is_some_and(|old| {
                    (&old.program, &old.args, &old.folder) == (&p.program, &p.args, &p.folder)
                });
                let more = (default && before.default != p.name)
                    || opened > before.opens_with_window(&p.name);
                (!same || more).then(|| NewStart {
                    name: p.name.clone(),
                    command: p.command().unwrap_or_default(),
                    folder: p.folder.clone(),
                    default,
                    startup: opened > 0,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
