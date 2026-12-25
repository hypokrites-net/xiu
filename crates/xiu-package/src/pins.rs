//! What `Cargo.toml` and `Cargo.lock` say about a build: its Cargo version, the git revisions it is pinned to
//! and every locked crate. Both files are read by line, in the form this workspace and Cargo write them; anything
//! else about a git source is refused, not skipped.

use serde::{Deserialize, Serialize};

use crate::{Refused, Result};

/// A crate that is fetched by git, at the commit it is pinned to. Xiu has none now.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub name: String,
    pub git: String,
    pub rev: String,
}

/// One package of the lock file; a crate of the workspace has no source.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Locked {
    pub name: String,
    pub version: String,
    pub source: Option<String>,
}

/// `key = "value"` in a line, also inside `{ … }`.
fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let start = line.match_indices(key).find_map(|(i, _)| {
        let word = line[..i].ends_with([' ', '{', ',']) || i == 0;
        let rest = line[i + key.len()..].trim_start().strip_prefix('=')?;
        word.then(|| rest.trim_start())
    })?;
    start.strip_prefix('"')?.split('"').next()
}

fn is_commit(rev: &str) -> bool {
    rev.len() == 40 && rev.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The version of `[workspace.package]`, which every crate of Xiu shares.
pub fn workspace_version(cargo_toml: &str) -> Result<String> {
    cargo_toml
        .lines()
        .skip_while(|l| l.trim() != "[workspace.package]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| value(l, "version"))
        .map(str::to_owned)
        .ok_or_else(|| Refused::one("Cargo.toml: no version in [workspace.package]"))
}

pub fn lock(cargo_lock: &str) -> Result<Vec<Locked>> {
    let mut locked = Vec::new();
    for block in cargo_lock.split("[[package]]").skip(1) {
        let field = |key| {
            block
                .lines()
                .take_while(|l| !l.starts_with("dependencies"))
                .filter(|l| l.starts_with(key))
                .find_map(|l| value(l, key))
                .map(str::to_owned)
        };
        let (Some(name), Some(version)) = (field("name"), field("version")) else {
            return Err(Refused::one(
                "Cargo.lock: a package without a name or a version",
            ));
        };
        let source = field("source");
        locked.push(Locked {
            name,
            version,
            source,
        });
    }
    if locked.is_empty() {
        return Err(Refused::one("Cargo.lock: no packages"));
    }
    locked.sort();
    Ok(locked)
}

/// The git dependencies of the workspace, each at a full commit and locked at that commit; and no git source in the
/// lock file that the workspace does not pin.
pub fn pins(cargo_toml: &str, locked: &[Locked]) -> Result<Vec<Pin>> {
    let mut pins = Vec::new();
    let mut why = Vec::new();
    for line in cargo_toml
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
    {
        let Some(git) = value(line, "git") else {
            continue;
        };
        let name = line.split('=').next().unwrap_or("").trim().to_owned();
        match value(line, "rev") {
            Some(rev) if is_commit(rev) => pins.push(Pin {
                name,
                git: git.into(),
                rev: rev.into(),
            }),
            _ => why.push(format!(
                "Cargo.toml: {name} from {git} is not pinned to a full commit"
            )),
        }
    }
    let source = |pin: &Pin| format!("git+{}?rev={}#{}", pin.git, pin.rev, pin.rev);
    for pin in &pins {
        let same = |l: &&Locked| l.name == pin.name && l.source.as_deref() == Some(&source(pin));
        if locked.iter().find(same).is_none() {
            why.push(format!(
                "Cargo.lock: {} is not locked at {}",
                pin.name, pin.rev
            ));
        }
    }
    for l in locked {
        let Some(from) = &l.source else { continue };
        if from.starts_with("git+") && !pins.iter().any(|p| source(p) == *from) {
            why.push(format!(
                "Cargo.lock: {} comes from {from}, which Cargo.toml does not pin",
                l.name
            ));
        }
    }
    Refused::unless_empty(why)?;
    pins.sort();
    Ok(pins)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REV: &str = "1a9fe0420d6bfccf96a412ffecd2942bc643366a";

    fn toml(rev: &str) -> String {
        format!(
            "[workspace.package]\nversion = \"1.0.0\"\nrust-version = \"1.89\"\n\n[workspace.dependencies]\n\
             # old = {{ git = \"https://example.org/old\" }}\npage = {{ git = \"https://example.org/page\"{rev} }}\n"
        )
    }

    fn locked(source: &str) -> Vec<Locked> {
        lock(&format!(
            "version = 4\n\n[[package]]\nname = \"page\"\nversion = \"0.3.0\"\nsource = \"{source}\"\n\
             dependencies = [\n \"log\",\n]\n\n[[package]]\nname = \"xiu\"\nversion = \"1.0.0\"\n"
        ))
        .unwrap()
    }

    #[test]
    fn a_pin_is_a_full_commit_that_both_files_name() {
        let git = format!("git+https://example.org/page?rev={REV}#{REV}");
        let good = pins(&toml(&format!(", rev = \"{REV}\"")), &locked(&git)).unwrap();
        assert_eq!((good.len(), good[0].rev.as_str()), (1, REV));

        let refused =
            |rev: &str, source: &str| pins(&toml(rev), &locked(source)).unwrap_err().to_string();
        assert!(refused(", branch = \"main\"", &git).contains("not pinned"));
        assert!(refused(", rev = \"1a9fe04\"", &git).contains("not pinned"));
        let other = git.replace("#1a", "#2b");
        let error = refused(&format!(", rev = \"{REV}\""), &other);
        assert!(
            error.contains("not locked at") && error.contains("does not pin"),
            "{error}"
        );
    }

    #[test]
    fn this_workspace_reads_whole() {
        let cargo = include_str!("../../../Cargo.toml");
        let locked = lock(include_str!("../../../Cargo.lock")).unwrap();
        assert_eq!(workspace_version(cargo).unwrap(), env!("CARGO_PKG_VERSION"));
        let pins = pins(cargo, &locked).unwrap();
        // one clone builds everything: nothing comes from another repository
        assert_eq!(pins, []);
        let git = |l: &&Locked| l.source.as_deref().is_some_and(|s| s.starts_with("git+"));
        assert_eq!(locked.iter().find(git), None);
        assert!(
            locked
                .iter()
                .any(|l| l.name == "winit" && l.source.is_some())
        );
    }
}
