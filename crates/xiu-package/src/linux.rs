//! The Linux tree below a prefix: programs, desktop entry, icon, notices and manifest, as plain files. A
//! distribution can take it as it is; `install` puts the same tree into a version's folder.

use crate::files::{Files, at, join, parent};
use crate::icon;
use crate::manifest::{Entry, FLAT, Manifest, System, TREE};
use crate::verify::verify;
use crate::{Refused, Result};

/// The entry's name is the window's application id, by which a desktop finds the entry of a window.
pub const ENTRY: &str = "share/applications/liminal-xiu.desktop";
const ENTRY_TEXT: &str = include_str!("../../../packaging/linux/liminal-xiu.desktop");

/// The prefixes a tree is made for.
pub const PREFIXES: [&str; 2] = ["usr/local", ".local"];

pub fn icon_path(size: u32, name: &str) -> String {
    format!("share/icons/hicolor/{size}x{size}/apps/{name}.png")
}

/// What a desktop needs to show Xiu, below a prefix: the entry and the icon, for the sizes without a picture as SVG.
pub fn desktop() -> Vec<(String, Vec<u8>)> {
    let entry = ENTRY_TEXT.replace("\r\n", "\n");
    let drawing = "share/icons/hicolor/scalable/apps/liminal-xiu.svg";
    let mut files = vec![
        (ENTRY.to_owned(), entry.into_bytes()),
        (drawing.to_owned(), icon::svg().into_bytes()),
    ];
    files.extend(icon::LINUX.map(|n| (icon_path(n, "liminal-xiu"), icon::png(n))));
    files
}

/// Makes the tree in `out`, an empty folder, below `prefix`, from the flat folder of a Linux build.
pub fn stage(folder: &dyn Files, out: &mut dyn Files, prefix: &str) -> Result<Manifest> {
    if !PREFIXES.contains(&prefix) {
        return Err(Refused::one(format!(
            "prefix {prefix:?}: use {}",
            PREFIXES.join(" or ")
        )));
    }
    let (flat, place) = verify(folder, "")?;
    if *place != FLAT || flat.system != System::Linux {
        return Err(Refused::one(
            "the folder is not the flat one of a Linux build",
        ));
    }
    if !at("", out.list(""))?.is_empty() {
        return Err(Refused::one("the folder for the tree is not empty"));
    }
    let mut files: Vec<_> = desktop()
        .into_iter()
        .map(|(path, bytes)| (path, bytes, false))
        .collect();
    for entry in &flat.files {
        let bytes = at(&entry.path, folder.read(&entry.path))?;
        if !entry.fits(&bytes) {
            return Err(Refused::one(format!(
                "{}: changed while it was read",
                entry.path
            )));
        }
        let path = if entry.runs {
            join(TREE.programs, &entry.path)
        } else {
            TREE.notices.into()
        };
        files.push((path, bytes, entry.runs));
    }
    let entries = files
        .iter()
        .map(|(path, bytes, runs)| Entry::of(path, bytes, *runs))
        .collect();
    let manifest = Manifest::new(flat.version()?, flat.system, flat.mode, flat.pins, entries);
    files.push((TREE.manifest.into(), manifest.bytes(), false));
    for (path, bytes, runs) in files {
        let path = join(prefix, &path);
        make_folders(out, parent(&path))?;
        at(&path, out.create(&path, &bytes, runs))?;
    }
    Ok(verify(out, prefix)?.0)
}

/// Makes the folders of a path that are not there, each one kept on the disk. A link among them is refused: what is
/// written below it would be somewhere else.
pub(crate) fn make_folders(files: &mut dyn Files, folder: &str) -> Result<()> {
    if folder.is_empty() {
        return Ok(());
    }
    for path in crate::files::above(folder).chain([folder]) {
        match at(path, files.kind(path))? {
            Some(crate::files::Kind::Folder) => {}
            Some(_) => {
                return Err(Refused::one(format!(
                    "{path}: in the way, it is not a folder"
                )));
            }
            None => {
                at(path, files.make_folder(path))?;
                at(path, files.sync_folder(parent(path)))?;
            }
        }
    }
    Ok(())
}

/// Whether the desktop entry agrees with the tree it is in: Exec and TryExec name a program of it, Icon an icon of
/// it, and the entry is named after the window's id.
pub(crate) fn check_entry(
    files: &dyn Files,
    folder: &str,
    manifest: &Manifest,
) -> Result<Vec<String>> {
    let full = join(folder, ENTRY);
    if !manifest.files.iter().any(|f| f.path == ENTRY) {
        return Ok(vec![format!("{ENTRY}: missing from the manifest")]);
    }
    let bytes = at(&full, files.read(&full))?;
    Ok(entry_faults(&String::from_utf8_lossy(&bytes), manifest))
}

fn entry_faults(text: &str, manifest: &Manifest) -> Vec<String> {
    let mut why = Vec::new();
    let mut lines = text.lines();
    if lines.next() != Some("[Desktop Entry]") {
        why.push(format!("{ENTRY}: it does not start with [Desktop Entry]"));
    }
    let keys: Vec<(&str, &str)> = lines
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| l.split_once('='))
        .collect();
    let mut key = |name: &str| {
        let mut found = keys.iter().filter(|(k, _)| *k == name);
        match (found.next(), found.next()) {
            (Some((_, value)), None) => Some(*value),
            _ => {
                why.push(format!("{ENTRY}: it needs one {name}"));
                None
            }
        }
    };
    let (exec, test, icon) = (key("Exec"), key("TryExec"), key("Icon"));
    let class = key("StartupWMClass");
    let has = |path: String, runs| {
        manifest
            .files
            .iter()
            .any(|f| f.path == path && f.runs == runs)
    };
    for (name, value) in [("Exec", exec), ("TryExec", test)] {
        // a bare name, found in PATH; Exec may have arguments after it
        let word = value.map(|v| {
            if name == "Exec" {
                v.split(' ').next().unwrap_or("")
            } else {
                v
            }
        });
        if let Some(word) = word
            && !has(join(TREE.programs, word), true)
        {
            why.push(format!(
                "{ENTRY}: {name}={word} is not a program of this tree"
            ));
        }
    }
    if let Some(icon) = icon
        && !icon::LINUX
            .iter()
            .any(|size| has(icon_path(*size, icon), false))
    {
        why.push(format!("{ENTRY}: Icon={icon} is not an icon of this tree"));
    }
    if let Some(class) = class
        && ENTRY != format!("share/applications/{class}.desktop")
    {
        why.push(format!(
            "{ENTRY}: StartupWMClass={class} is not the entry's name"
        ));
    }
    why
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::fake::Fake;
    use crate::files::walk;
    use crate::manifest::tests::made;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// A test may take the same tree many times, so its icon is drawn once.
    pub fn staged(version: &str) -> Fake {
        thread_local! {
            static TREES: RefCell<BTreeMap<String, Fake>> = RefCell::default();
        }
        TREES.with_borrow_mut(|trees| {
            let tree = trees.entry(version.into()).or_insert_with(|| {
                let mut out = Fake::default();
                stage(&made(version), &mut out, ".local").unwrap();
                out
            });
            tree.clone()
        })
    }

    #[test]
    fn the_tree_has_its_files_below_the_prefix() {
        for prefix in PREFIXES {
            let mut out = Fake::default();
            stage(&made("1.0.0.2"), &mut out, prefix).unwrap();
            let found = walk(&out, prefix).unwrap();
            let files: Vec<&str> = found
                .iter()
                .filter(|(_, k)| **k != crate::files::Kind::Folder)
                .map(|(p, _)| p.as_str())
                .collect();
            assert_eq!(
                files,
                [
                    "bin/liminal-xiu",
                    "bin/xiu",
                    "share/applications/liminal-xiu.desktop",
                    "share/doc/liminal-xiu/NOTICES.txt",
                    "share/icons/hicolor/128x128/apps/liminal-xiu.png",
                    "share/icons/hicolor/16x16/apps/liminal-xiu.png",
                    "share/icons/hicolor/22x22/apps/liminal-xiu.png",
                    "share/icons/hicolor/24x24/apps/liminal-xiu.png",
                    "share/icons/hicolor/256x256/apps/liminal-xiu.png",
                    "share/icons/hicolor/32x32/apps/liminal-xiu.png",
                    "share/icons/hicolor/36x36/apps/liminal-xiu.png",
                    "share/icons/hicolor/48x48/apps/liminal-xiu.png",
                    "share/icons/hicolor/64x64/apps/liminal-xiu.png",
                    "share/icons/hicolor/scalable/apps/liminal-xiu.svg",
                    "share/liminal-xiu/manifest.json",
                ]
            );
        }
        let error = stage(&made("1.0.0.2"), &mut Fake::default(), "usr")
            .unwrap_err()
            .to_string();
        assert!(error.contains("usr/local or .local"));
        let mut full = Fake::default();
        full.create("x", b"", false).unwrap();
        assert!(
            stage(&made("1.0.0.2"), &mut full, ".local")
                .unwrap_err()
                .to_string()
                .contains("not empty")
        );
        let mut changed = made("1.0.0.2");
        changed.create("x", b"", false).unwrap();
        assert!(stage(&changed, &mut Fake::default(), ".local").is_err());
    }

    #[test]
    fn the_desktop_entry_agrees_with_the_tree() {
        let tree = staged("1.0.0.2");
        let (manifest, _) = verify(&tree, ".local").unwrap();
        let text = String::from_utf8(tree.read(&join(".local", ENTRY)).unwrap()).unwrap();
        assert_eq!(entry_faults(&text, &manifest), Vec::<String>::new());
        for (from, to, why) in [
            (
                "\nExec=liminal-xiu",
                "\nExec=liminal-xiv",
                "Exec=liminal-xiv is not a program",
            ),
            (
                "\nExec=liminal-xiu",
                "\nExec=/opt/liminal-xiu",
                "Exec=/opt/liminal-xiu is not",
            ),
            (
                "TryExec=liminal-xiu",
                "TryExec=xiu2",
                "TryExec=xiu2 is not a program",
            ),
            ("TryExec=liminal-xiu\n", "", "needs one TryExec"),
            (
                "Icon=liminal-xiu",
                "Icon=terminal",
                "Icon=terminal is not an icon",
            ),
            (
                "Icon=liminal-xiu",
                "Icon=liminal-xiu\nIcon=x",
                "needs one Icon",
            ),
            (
                "StartupWMClass=liminal-xiu",
                "StartupWMClass=xiu",
                "not the entry's name",
            ),
            ("[Desktop Entry]", "[Other]", "does not start with"),
        ] {
            assert!(text.contains(from), "{from}");
            let found = entry_faults(&text.replacen(from, to, 1), &manifest).join("\n");
            assert!(found.contains(why), "{to:?}: {found}");
        }
    }

    #[test]
    fn a_tree_whose_entry_is_wrong_does_not_verify() {
        let mut tree = staged("1.0.0.2");
        let (mut manifest, _) = verify(&tree, ".local").unwrap();
        let entry = join(".local", ENTRY);
        let text = String::from_utf8(tree.read(&entry).unwrap())
            .unwrap()
            .replace("Icon=liminal-xiu", "Icon=x");
        let place = manifest.files.iter().position(|f| f.path == ENTRY).unwrap();
        manifest.files[place] = Entry::of(ENTRY, text.as_bytes(), false);
        for (path, bytes) in [
            (entry, text.into_bytes()),
            (join(".local", TREE.manifest), manifest.bytes()),
        ] {
            tree.remove_file(&path).unwrap();
            tree.create(&path, &bytes, false).unwrap();
        }
        assert!(
            verify(&tree, ".local")
                .unwrap_err()
                .to_string()
                .contains("Icon=x is not an icon")
        );
    }
}
