//! The file system as this crate sees it. Every path is a name below one root, its parts joined by `/`; the root
//! itself is "". The rules of a release live above this trait, so they are the same on every system and the tests
//! can stop them between any two steps.

use std::collections::BTreeMap;
use std::io;

use sha2::{Digest, Sha256};

use crate::{Refused, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    File {
        len: u64,
        /// Whether it may be started; `None` where the system has no such mark (Windows).
        runs: Option<bool>,
    },
    Folder,
    /// A link, never followed: the name it points to below the root, or `None` for anything else.
    Link(Option<String>),
    /// A device, a socket, a pipe.
    Other,
}

/// One root folder. Nothing here follows a link in the last part of a path; the callers check the parts before it.
pub trait Files {
    /// What `path` is, or `None` when there is nothing.
    fn kind(&self, path: &str) -> io::Result<Option<Kind>>;
    /// The names in a folder, in any order.
    fn list(&self, folder: &str) -> io::Result<Vec<String>>;
    fn read(&self, path: &str) -> io::Result<Vec<u8>>;

    /// Makes a new file, never over another, and returns when its content is on the disk. A stop may leave a part
    /// of the content.
    fn create(&mut self, path: &str, bytes: &[u8], runs: bool) -> io::Result<()>;
    /// Makes one folder; its parent is there.
    fn make_folder(&mut self, path: &str) -> io::Result<()>;
    /// Moves a file or a whole folder to a name that is free, in one step.
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()>;
    /// Makes a new link at `path` to the name `to` below the root.
    fn link(&mut self, path: &str, to: &str) -> io::Result<()>;
    /// Makes `path` a link to the folder `to`, or points the link that is there to it, in one step: after a stop it
    /// has the old target or the new one. A stop may leave [`half_switch`]'s name behind.
    fn switch(&mut self, path: &str, to: &str) -> io::Result<()>;
    fn remove_file(&mut self, path: &str) -> io::Result<()>;
    /// Whether a program or anything else holds this file, so that it cannot be removed. Always no where a file
    /// that is in use can go all the same (Linux).
    fn in_use(&self, path: &str) -> io::Result<bool>;
    /// Moves the file of the program that asks for it out of the root, for a system that does not remove a running
    /// one, and returns where it is now.
    fn set_aside(&mut self, path: &str) -> io::Result<String>;
    /// Removes a link and nothing behind it.
    fn remove_link(&mut self, path: &str) -> io::Result<()>;
    /// Removes a folder that is empty.
    fn remove_folder(&mut self, path: &str) -> io::Result<()>;
    /// Returns when the names in this folder are on the disk. Nothing to do where the file system keeps the order
    /// of such changes itself (NTFS).
    fn sync_folder(&mut self, path: &str) -> io::Result<()>;
}

/// What a stopped [`Files::switch`] may leave.
pub fn half_switch(path: &str) -> String {
    format!("{path}.new")
}

/// An error with the path it is about.
pub(crate) fn at<T>(path: &str, result: io::Result<T>) -> Result<T> {
    let name = if path.is_empty() { "the folder" } else { path };
    result.map_err(|e| Refused::one(format!("{name}: {e}")))
}

pub(crate) fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.into()
    } else {
        format!("{folder}/{name}")
    }
}

/// The folder a name is in: "" for a name in the root.
pub(crate) fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The folders above a path, the outermost first, without the root.
pub(crate) fn above(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(i, _)| &path[..i])
}

/// Everything below `folder`, by its name there. Links are named, not followed.
pub(crate) fn walk(files: &dyn Files, folder: &str) -> Result<BTreeMap<String, Kind>> {
    let mut found = BTreeMap::new();
    let mut open = vec![String::new()];
    while let Some(inside) = open.pop() {
        let here = join_both(folder, &inside);
        for name in at(&here, files.list(&here))? {
            let short = join(&inside, &name);
            let full = join_both(folder, &short);
            let Some(kind) = at(&full, files.kind(&full))? else {
                return Err(Refused::one(format!("{full}: gone while it was read")));
            };
            if kind == Kind::Folder {
                open.push(short.clone());
            }
            found.insert(short, kind);
        }
    }
    Ok(found)
}

fn join_both(folder: &str, inside: &str) -> String {
    if inside.is_empty() {
        folder.into()
    } else {
        join(folder, inside)
    }
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Why a manifest may not name a file so. A name is relative, plain ASCII, and means the same file on Windows and
/// on Linux.
pub fn bad_name(path: &str) -> Option<&'static str> {
    if path.is_empty() || path.len() > 200 {
        return Some("empty or longer than 200 characters");
    }
    if path.starts_with('/') || path.contains(':') {
        return Some("an absolute name");
    }
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"/._-+".contains(&b);
    if !path.bytes().all(plain) {
        return Some("a character other than letters, digits and . _ - + /");
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Some("an empty part, . or ..");
        }
        if part.ends_with('.') {
            return Some("a part that ends with a dot");
        }
        let stem = part.split('.').next().unwrap_or("").to_ascii_lowercase();
        let port = stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit();
        if port || ["con", "prn", "aux", "nul"].contains(&stem.as_str()) {
            return Some("a device name of Windows");
        }
    }
    None
}

/// Names that are one file, or a file and a folder at once, on a system that ignores case.
pub(crate) fn clashes<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut why = Vec::new();
    // each name and each folder above it, as first written
    let mut seen: BTreeMap<String, (&str, bool)> = BTreeMap::new();
    for path in paths {
        for (name, file) in above(path).map(|f| (f, false)).chain([(path, true)]) {
            match seen.get(&name.to_ascii_lowercase()) {
                None => {
                    seen.insert(name.to_ascii_lowercase(), (name, file));
                }
                Some(&(first, was_file)) if first != name || file || was_file => {
                    why.push(format!("{name}: the same name as {first}"));
                }
                Some(_) => {}
            }
        }
    }
    why
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_are_refused() {
        for good in [
            "xiu",
            "bin/liminal-xiu",
            "share/a.b/c_d+1.png",
            "console",
            "com/x",
        ] {
            assert_eq!(bad_name(good), None, "{good}");
        }
        let long = "a".repeat(201);
        for bad in [
            "",
            "/etc/passwd",
            "..",
            "../x",
            "bin/../../x",
            "bin/./x",
            "bin//x",
            "bin/",
            "C:/x",
            "C:x",
            "bin\\x",
            "\\\\host\\x",
            "x\0",
            "x\ny",
            "bin/x.",
            "bin/x ",
            "nul",
            "bin/NUL.txt",
            "com1",
            "é",
            long.as_str(),
        ] {
            assert!(bad_name(bad).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn names_that_differ_only_by_case_clash() {
        let clash = |names: &[&str]| clashes(names.iter().copied()).len();
        assert_eq!(clash(&["bin/a", "bin/b", "share/a"]), 0);
        assert_eq!(clash(&["bin/a", "bin/A"]), 1);
        assert_eq!(clash(&["bin/a", "bin/a"]), 1);
        assert_eq!(clash(&["Bin/a", "bin/b"]), 1);
        assert_eq!(clash(&["bin", "bin/b"]), 1);
        assert_eq!(clash(&["bin/b", "bin"]), 1);
    }
}
