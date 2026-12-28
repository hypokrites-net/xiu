//! What a release of Liminal Xiu is made of, and the steps that put it on a computer. It works on finished
//! binaries: it builds nothing, downloads nothing and starts nothing. `docs/RELEASE.md` describes the
//! folders and the steps.
//!
//! - `version`: which builds are packaged, and the Cargo version a build belongs to.
//! - `pins`, `licence`, `notices`, `texts`: the pinned revisions, the licence rule and the notices, with the
//!   `texts` that no package brings along.
//! - `manifest`, `verify`: the list of the shipped files, and a folder held against it.
//! - `evidence`: saved release observations, and whether they are enough for a release.
//! - `icon`: the drawing, and the files of it for each system.
//! - `linux`: the tree below a prefix, with its desktop entry and icon.
//! - `windows`: the flat Windows package, and what one user's Windows knows of an installation.
//! - `files`, `disk`, `install`: the file system as the steps see it, the real one, and the steps.
//! - `product`: every name the program has on Windows.
//! - `setup`: the one file that installs on Windows with a double click. Its program is `src/bin/xiu-setup`.

pub mod disk;
pub mod evidence;
#[cfg(test)]
mod fake;
pub mod files;
pub mod icon;
#[cfg(test)]
mod icon_tests;
pub mod install;
pub mod licence;
pub mod linux;
pub mod manifest;
pub mod notices;
mod pe;
pub mod pins;
pub mod product;
pub mod setup;
pub mod texts;
pub mod verify;
pub mod version;
pub mod windows;

/// Why something was not done: every reason found, one line each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub Vec<String>);

impl Refused {
    pub fn one(why: impl Into<String>) -> Self {
        Self(vec![why.into()])
    }
    /// `Ok` without a reason.
    pub fn unless_empty(why: Vec<String>) -> Result<()> {
        if why.is_empty() {
            Ok(())
        } else {
            Err(Self(why))
        }
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.join("\n"))
    }
}

impl std::error::Error for Refused {}

pub type Result<T> = std::result::Result<T, Refused>;
