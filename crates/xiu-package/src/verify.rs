//! A folder held against the manifest in it: every file there, unchanged, and none more.

use crate::files::{Files, Kind, above, at, join, walk};
use crate::manifest::{FLAT, Manifest, Place, TREE};
use crate::{Refused, Result, linux};

/// The manifest of the package in `folder`, and where it lies.
pub fn find(files: &dyn Files, folder: &str) -> Result<(Manifest, &'static Place)> {
    for place in [&FLAT, &TREE] {
        let path = join(folder, place.manifest);
        // each folder before it is a folder, not a link to one
        let mut before = above(&path).skip_while(|f| f.len() <= folder.len());
        if before.any(|f| !matches!(files.kind(f), Ok(Some(Kind::Folder)))) {
            continue;
        }
        if let Some(Kind::File { .. }) = at(&path, files.kind(&path))? {
            return Ok((
                Manifest::read(&at(&path, files.read(&path))?, place)?,
                place,
            ));
        }
    }
    Err(Refused::one(format!(
        "no {} and no {}",
        FLAT.manifest, TREE.manifest
    )))
}

/// Checks the package in `folder` ("" for the root) and returns its manifest.
pub fn verify(files: &dyn Files, folder: &str) -> Result<(Manifest, &'static Place)> {
    let mut found = walk(files, folder)?;
    let mut why = Vec::new();
    for (path, kind) in &found {
        match kind {
            Kind::Link(_) => why.push(format!("{path}: a link")),
            Kind::Other => why.push(format!("{path}: neither a file nor a folder")),
            _ => {}
        }
    }
    Refused::unless_empty(std::mem::take(&mut why))?;
    let (manifest, place) = find(files, folder)?;
    found.remove(place.manifest);
    for folder in above(place.manifest) {
        found.remove(folder);
    }
    for entry in &manifest.files {
        let path = &entry.path;
        for folder in above(path) {
            if found.get(folder) == Some(&Kind::Folder) {
                found.remove(folder);
            }
        }
        match found.remove(path) {
            Some(Kind::File { len, runs }) => {
                let full = join(folder, path);
                if len != entry.size || !entry.fits(&at(&full, files.read(&full))?) {
                    why.push(format!("{path}: changed"));
                } else if entry.runs && runs == Some(false) {
                    why.push(format!("{path}: not marked as a program (chmod +x)"));
                }
            }
            _ => {
                let other = found.keys().find(|k| k.eq_ignore_ascii_case(path));
                why.push(match other {
                    Some(other) => format!("{path}: written {other}"),
                    None => format!("{path}: missing"),
                });
            }
        }
    }
    why.extend(
        found
            .keys()
            .map(|path| format!("{path}: not in the manifest")),
    );
    if why.is_empty() && *place == TREE {
        why = linux::check_entry(files, folder, &manifest)?;
    }
    Refused::unless_empty(why)?;
    Ok((manifest, place))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::tests::made;

    fn why(folder: &crate::fake::Fake) -> String {
        verify(folder, "").unwrap_err().to_string()
    }

    #[test]
    fn a_folder_is_whole_unchanged_and_has_nothing_more() {
        let good = made("1.0.0.2");
        verify(&good, "").unwrap();

        let mut f = good.clone();
        f.remove_file("xiu").unwrap();
        assert_eq!(why(&f), "xiu: missing");
        f.create("XIU", &good.read("xiu").unwrap(), true).unwrap();
        assert_eq!(why(&f), "xiu: written XIU\nXIU: not in the manifest");

        // the same length, one byte
        let mut f = good.clone();
        let mut bytes = f.read("xiu").unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        f.remove_file("xiu").unwrap();
        f.create("xiu", &bytes, true).unwrap();
        assert_eq!(why(&f), "xiu: changed");

        let mut f = good.clone();
        let bytes = f.read("xiu").unwrap();
        f.remove_file("xiu").unwrap();
        f.create("xiu", &bytes, false).unwrap();
        assert_eq!(why(&f), "xiu: not marked as a program (chmod +x)");

        let mut f = good.clone();
        f.create("more", b"", false).unwrap();
        f.make_folder("empty").unwrap();
        assert_eq!(
            why(&f),
            "empty: not in the manifest\nmore: not in the manifest"
        );

        let mut f = good.clone();
        f.remove_file("xiu").unwrap();
        f.link("xiu", "liminal-xiu").unwrap();
        assert_eq!(why(&f), "xiu: a link");

        let mut f = good.clone();
        f.remove_file("manifest.json").unwrap();
        assert!(why(&f).starts_with("no manifest.json"));
    }
}
