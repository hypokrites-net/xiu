//! Installing a verified package below a root, and upgrading, rolling back and removing it.
//!
//! Versions lie side by side, and one link says which is the current one:
//!
//! ```text
//! BASE/versions/1.0.0.7/…   the package, as it was verified, with its manifest
//! BASE/current              a link to versions/1.0.0.7
//! BASE/incoming             a package that is being written
//! bin/liminal-xiu           a link to BASE/current/bin/liminal-xiu (Linux; every other file outside alike)
//! ```
//!
//! A package is written whole into `incoming`, renamed to its version, and only then `current` is pointed to it, in
//! one step. So a stop anywhere leaves the version that was there or the new one, whole, and the next run clears
//! what the stopped one left. An uninstall takes `current` away first.

use std::collections::BTreeSet;

use crate::files::{Files, Kind, above, at, bad_name, half_switch, join, parent, walk};
use crate::linux::make_folders;
use crate::manifest::{Manifest, System};
use crate::verify::{find, verify};
use crate::version::Version;
use crate::{Refused, Result};

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Done {
    /// The version in use now.
    pub version: Option<String>,
    /// The one that was in use before.
    pub before: Option<String>,
    /// What was left alone, and why.
    pub kept: Vec<String>,
    /// Where the file of the running program is now, if it had to go aside.
    pub aside: Option<String>,
}

/// Why there is nothing to do.
pub const NOTHING: &str = "nothing is installed here";

/// One root with the places of one system.
pub struct Place<'a> {
    files: &'a mut dyn Files,
    system: System,
    base: &'static str,
    /// The file of the program that runs this, if it is below the root.
    own: Option<String>,
    aside: Option<String>,
}

/// The folder all versions are in. It is apart from the user's state on both systems (`docs/RELEASE.md`).
pub fn base(system: System) -> &'static str {
    match system {
        System::Linux => "lib/liminal-xiu",
        System::Windows => "liminal-xiu",
    }
}

impl<'a> Place<'a> {
    pub fn new(files: &'a mut dyn Files, system: System) -> Self {
        Self {
            files,
            system,
            base: base(system),
            own: None,
            aside: None,
        }
    }

    /// Names the running program's own file: it is not refused as in use, and goes aside where it cannot go.
    pub fn run_by(mut self, own: Option<String>) -> Self {
        self.own = own;
        self
    }

    /// The files below `folder` that somebody uses, without the running program's own.
    fn used(&self, folder: &str) -> Result<Vec<String>> {
        let mut used = Vec::new();
        for (name, kind) in walk(&*self.files, folder)? {
            let path = join(folder, &name);
            if matches!(kind, Kind::File { .. })
                && self.own.as_ref() != Some(&path)
                && at(&path, self.files.in_use(&path))?
            {
                used.push(format!("{path}: in use, close Xiu first"));
            }
        }
        Ok(used)
    }

    /// Whether any version is in use. Every command that takes one away asks first.
    pub fn check_unused(&self) -> Result<()> {
        let mut used = Vec::new();
        for version in self.versions()? {
            used.extend(self.used(&self.folder(&version))?);
        }
        Refused::unless_empty(used)
    }

    /// The manifest of the version in use now.
    pub fn manifest(&self) -> Result<Option<Manifest>> {
        let Some(now) = self.current()? else {
            return Ok(None);
        };
        Ok(Some(find(&*self.files, &self.folder(&now))?.0))
    }

    fn at_base(&self, name: &str) -> String {
        join(self.base, name)
    }
    fn folder(&self, version: &str) -> String {
        format!("{}/versions/{version}", self.base)
    }
    fn kind(&self, path: &str) -> Result<Option<Kind>> {
        at(path, self.files.kind(path))
    }

    /// The names that are found outside BASE: on Linux each file of the package at its place below the prefix. On
    /// Windows none, the Start menu and the registry name files below BASE/current.
    fn outside(&self, paths: impl Iterator<Item = String>) -> BTreeSet<String> {
        match self.system {
            System::Linux => paths.collect(),
            System::Windows => BTreeSet::new(),
        }
    }
    fn outside_of(&self, manifest: &Manifest) -> BTreeSet<String> {
        self.outside(manifest.files.iter().map(|f| f.path.clone()))
    }
    fn target(&self, path: &str) -> String {
        format!("{}/current/{path}", self.base)
    }

    /// The current version. What lies at BASE's names and is not ours is refused.
    pub fn current(&self) -> Result<Option<String>> {
        let versions = self.at_base("versions");
        for folder in above(&versions).chain([versions.as_str(), &self.at_base("incoming")]) {
            if !matches!(self.kind(folder)?, None | Some(Kind::Folder)) {
                return Err(Refused::one(format!(
                    "{folder}: in the way, it is not a folder"
                )));
            }
        }
        let path = self.at_base("current");
        let to = match self.kind(&path)? {
            None => return Ok(None),
            Some(Kind::Link(to)) => to,
            Some(_) => None,
        };
        let version = to
            .as_deref()
            .and_then(|t| t.strip_prefix(&versions)?.strip_prefix('/'));
        match version {
            Some(v) if Version::parse(v).is_ok() => Ok(Some(v.into())),
            _ => Err(Refused::one(format!(
                "{path}: in the way, it is not a link to a version"
            ))),
        }
    }

    /// Every folder named after a version, the newest first.
    fn versions(&self) -> Result<Vec<String>> {
        let folder = self.at_base("versions");
        if self.kind(&folder)?.is_none() {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for name in at(&folder, self.files.list(&folder))? {
            if let Ok(version) = Version::parse(&name)
                && self.kind(&join(&folder, &name))? == Some(Kind::Folder)
            {
                found.push((version, name));
            }
        }
        found.sort();
        Ok(found.into_iter().rev().map(|(_, name)| name).collect())
    }

    /// Installs where nothing is installed. The same version again does nothing; another one is an upgrade.
    pub fn install(&mut self, package: &dyn Files, folder: &str) -> Result<Done> {
        self.put(package, folder, false)
    }

    /// Replaces an older version, which stays for a rollback.
    pub fn upgrade(&mut self, package: &dyn Files, folder: &str) -> Result<Done> {
        self.put(package, folder, true)
    }

    fn put(&mut self, package: &dyn Files, folder: &str, upgrade: bool) -> Result<Done> {
        let (new, place) = verify(package, folder)?;
        if new.system != self.system {
            return Err(Refused::one(format!(
                "the package is for {}, not for {}",
                new.system.name(),
                self.system.name()
            )));
        }
        let version = new.version()?;
        let name = version.to_string();
        let now = self.current()?;
        match &now {
            None if upgrade => return Err(Refused::one("nothing is installed here: use install")),
            Some(now) if *now == name => {
                let here = verify(&*self.files, &self.folder(now)).map(|(m, _)| m);
                return if here.as_ref() == Ok(&new) {
                    Ok(Done {
                        version: Some(name),
                        before: Some(now.clone()),
                        ..Done::default()
                    })
                } else {
                    Err(Refused::one(format!(
                        "{name} is installed but differs from this package: uninstall it first"
                    )))
                };
            }
            Some(now) if !upgrade => {
                return Err(Refused::one(format!(
                    "{now} is installed here: use upgrade"
                )));
            }
            Some(now) if Version::parse(now)? > version => {
                return Err(Refused::one(format!(
                    "{now} is installed, {name} is older: use rollback"
                )));
            }
            _ => {}
        }
        let outside = self.outside_of(&new);
        self.check_outside(&outside)?;
        self.clear_incoming()?;
        let target = self.folder(&name);
        let mut there = self.kind(&target)?.is_some();
        if there && verify(&*self.files, &target).map(|(m, _)| m).as_ref() != Ok(&new) {
            // the rest of a stopped uninstall, or another build of the same number: nothing uses it
            let kept = self.sweep(&target, false)?;
            Refused::unless_empty(kept.iter().map(|k| format!("{k}: in the way")).collect())?;
            there = false;
        }
        if !there {
            self.write(package, folder, &new, place.manifest, &target)?;
        }
        self.switch_to(&name, &outside)?;

        // the new version is in use; from here nothing can undo that, so what fails is only told
        let mut done = Done {
            version: Some(name.clone()),
            before: now.clone(),
            ..Done::default()
        };
        let stay = [Some(name), now];
        for old in self.versions().unwrap_or_default() {
            let folder = self.folder(&old);
            let links = self
                .names_in(&folder)
                .and_then(|names| self.unlink(&names, &outside));
            done.note(links);
            if !stay.contains(&Some(old)) {
                let swept = self.sweep(&folder, false);
                done.note(swept);
            }
        }
        Ok(done)
    }

    /// Goes back to the newest whole version below the current one.
    pub fn rollback(&mut self) -> Result<Done> {
        let Some(now) = self.current()? else {
            return Err(Refused::one(NOTHING));
        };
        let mut why = vec![format!("no version before {now} is here")];
        for old in self.versions()? {
            if Version::parse(&old)? >= Version::parse(&now)? {
                continue;
            }
            let manifest = match verify(&*self.files, &self.folder(&old)) {
                Ok((manifest, _)) => manifest,
                Err(error) => {
                    why.extend(error.0.iter().map(|e| format!("{old}: {e}")));
                    continue;
                }
            };
            let outside = self.outside_of(&manifest);
            self.check_outside(&outside)?;
            self.switch_to(&old, &outside)?;
            let mut done = Done {
                version: Some(old),
                before: Some(now.clone()),
                ..Done::default()
            };
            let links = self
                .names_in(&self.folder(&now))
                .and_then(|names| self.unlink(&names, &outside));
            done.note(links);
            return Ok(done);
        }
        Err(Refused(why))
    }

    /// Takes everything away that a manifest here names and that is unchanged, and nothing else. A run that was
    /// stopped is finished by the next one.
    pub fn uninstall(&mut self) -> Result<Done> {
        let now = self.current()?;
        self.check_unused()?;
        let mut versions = self.versions()?;
        // the running program's own version last: without the program nobody could finish the others
        let own = self.own.clone().unwrap_or_default();
        versions.sort_by_key(|v| own.starts_with(&format!("{}/", self.folder(v))));
        let half = half_switch(&self.at_base("current"));
        let half_there = matches!(self.kind(&half)?, Some(Kind::Link(_)));
        let incoming = self.kind(&self.at_base("incoming"))?.is_some();
        if now.is_none() && versions.is_empty() && !half_there && !incoming {
            // a run that was stopped at the very end has left its empty folders
            return if self.remove_base()? {
                Ok(Done::default())
            } else {
                Err(Refused::one(NOTHING))
            };
        }
        let mut done = Done {
            version: None,
            before: now.clone(),
            ..Done::default()
        };
        for (path, there) in [(self.at_base("current"), now.is_some()), (half, half_there)] {
            if there {
                at(&path, self.files.remove_link(&path))?;
                at(self.base, self.files.sync_folder(self.base))?;
            }
        }
        // every link first: the names are in the folders that go next
        let mut names = BTreeSet::new();
        for version in &versions {
            names.extend(self.names_in(&self.folder(version))?);
        }
        done.kept.extend(self.unlink(&names, &BTreeSet::new())?);
        for version in &versions {
            done.kept.extend(self.sweep(&self.folder(version), false)?);
        }
        self.clear_incoming()?;
        self.remove_base()?;
        done.aside = self.aside.take();
        Ok(done)
    }

    fn remove_base(&mut self) -> Result<bool> {
        let versions = self.remove_if_empty(&self.at_base("versions"))?;
        Ok(self.remove_if_empty(self.base)? || versions)
    }

    /// Whether each outside name is free or already our link, below folders that are folders.
    fn check_outside(&self, outside: &BTreeSet<String>) -> Result<()> {
        let mut why = BTreeSet::new();
        for path in outside {
            for folder in above(path) {
                if !matches!(self.kind(folder)?, None | Some(Kind::Folder)) {
                    why.insert(format!("{folder}: in the way, it is not a folder"));
                }
            }
            match self.kind(path)? {
                None => {}
                Some(Kind::Link(Some(to))) if to == self.target(path) => {}
                Some(_) => {
                    why.insert(format!(
                        "{path}: in the way, it is not of this installation"
                    ));
                }
            }
        }
        Refused::unless_empty(why.into_iter().collect())
    }

    /// Writes the package beside everything else and gives it its version's name when it is whole on the disk.
    fn write(
        &mut self,
        package: &dyn Files,
        from: &str,
        new: &Manifest,
        manifest: &str,
        to: &str,
    ) -> Result<()> {
        let incoming = self.at_base("incoming");
        make_folders(self.files, parent(to))?;
        // the manifest first: with it the next run knows what a stopped one left
        let mut folders = BTreeSet::from([incoming.clone()]);
        let bytes = new.bytes();
        let first = join(&incoming, manifest);
        folders.extend(
            above(&first)
                .filter(|f| f.len() > incoming.len())
                .map(str::to_owned),
        );
        make_folders(self.files, parent(&first))?;
        at(&first, self.files.create(&first, &bytes, false))?;
        at(&first, self.files.sync_folder(parent(&first)))?;
        for entry in &new.files {
            let bytes = at(&entry.path, package.read(&join(from, &entry.path)))?;
            if !entry.fits(&bytes) {
                return Err(Refused::one(format!(
                    "{}: changed while it was read",
                    entry.path
                )));
            }
            let path = join(&incoming, &entry.path);
            folders.extend(
                above(&path)
                    .filter(|f| f.len() > incoming.len())
                    .map(str::to_owned),
            );
            make_folders(self.files, parent(&path))?;
            at(&path, self.files.create(&path, &bytes, entry.runs))?;
        }
        for folder in folders {
            at(&folder, self.files.sync_folder(&folder))?;
        }
        at(to, self.files.rename(&incoming, to))?;
        for folder in [parent(to), self.base] {
            at(folder, self.files.sync_folder(folder))?;
        }
        Ok(())
    }

    /// Makes the links that are missing, then the switch.
    fn switch_to(&mut self, version: &str, outside: &BTreeSet<String>) -> Result<()> {
        let mut folders = BTreeSet::new();
        for path in outside {
            if self.kind(path)?.is_none() {
                make_folders(self.files, parent(path))?;
                at(path, self.files.link(path, &self.target(path)))?;
            }
            // also for a link of a stopped run, which may not have come this far
            folders.insert(parent(path));
        }
        for folder in folders {
            at(folder, self.files.sync_folder(folder))?;
        }
        let current = self.at_base("current");
        at(&current, self.files.switch(&current, &self.folder(version)))?;
        at(&current, self.files.sync_folder(self.base))
    }

    /// What a version's folder has, for its links: the manifest's names, and what is there where it is damaged.
    fn names_in(&self, folder: &str) -> Result<BTreeSet<String>> {
        let mut names: BTreeSet<String> = walk(&*self.files, folder)?
            .into_keys()
            .filter(|n| bad_name(n).is_none())
            .collect();
        if let Ok((manifest, _)) = find(&*self.files, folder) {
            names.extend(manifest.files.into_iter().map(|f| f.path));
        }
        Ok(self.outside(names.into_iter()))
    }

    /// Removes our links at these names, except those that `stay`, and tells what else is there.
    fn unlink(&mut self, names: &BTreeSet<String>, stay: &BTreeSet<String>) -> Result<Vec<String>> {
        let mut kept = BTreeSet::new();
        'names: for path in names.difference(stay) {
            for folder in above(path) {
                match self.kind(folder)? {
                    None => continue 'names,
                    Some(Kind::Folder) => {}
                    // what is behind a link is not in this root
                    Some(_) => {
                        kept.insert(folder.to_owned());
                        continue 'names;
                    }
                }
            }
            match self.kind(path)? {
                None | Some(Kind::Folder) => {}
                Some(Kind::Link(Some(to))) if to == self.target(path) => {
                    at(path, self.files.remove_link(path))?;
                    at(path, self.files.sync_folder(parent(path)))?;
                }
                Some(_) => {
                    kept.insert(path.clone());
                }
            }
        }
        Ok(kept.into_iter().collect())
    }

    fn clear_incoming(&mut self) -> Result<()> {
        let incoming = self.at_base("incoming");
        if self.kind(&incoming)?.is_none() {
            return Ok(());
        }
        let kept = self.sweep(&incoming, true)?;
        Refused::unless_empty(kept.iter().map(|k| format!("{k}: in the way")).collect())
    }

    /// Removes the files of a package that nothing uses: those its manifest names and that are unchanged, then the
    /// manifest, then the folders they were in. `unfinished`: a file may have a part of its content. Returns what
    /// stays, by its full name.
    fn sweep(&mut self, folder: &str, unfinished: bool) -> Result<Vec<String>> {
        // a version in use stays whole
        Refused::unless_empty(self.used(folder)?)?;
        let mut found = walk(&*self.files, folder)?;
        let mut folders: BTreeSet<String> = BTreeSet::new();
        let mut leave = Vec::new();
        match find(&*self.files, folder) {
            Ok((manifest, place)) => {
                for entry in &manifest.files {
                    let path = join(folder, &entry.path);
                    folders.extend(above(&entry.path).map(str::to_owned));
                    if let Some(Kind::File { len, .. }) = found.get(&entry.path)
                        && (unfinished
                            || (*len == entry.size
                                && entry.fits(&at(&path, self.files.read(&path))?)))
                    {
                        found.remove(&entry.path);
                        leave.push(path);
                    }
                }
                folders.extend(above(place.manifest).map(str::to_owned));
                found.remove(place.manifest);
                let mut parents = BTreeSet::new();
                // the running program last: without it nobody could finish
                leave.sort_by_key(|p| self.own.as_ref() == Some(p));
                for path in &leave {
                    if self.own.as_ref() == Some(path) && at(path, self.files.in_use(path))? {
                        self.aside = Some(at(path, self.files.set_aside(path))?);
                    } else {
                        at(path, self.files.remove_file(path))?;
                    }
                    parents.insert(parent(path));
                }
                for parent in parents {
                    at(parent, self.files.sync_folder(parent))?;
                }
                // last: as long as it is there, a stopped run can be finished
                let path = join(folder, place.manifest);
                at(&path, self.files.remove_file(&path))?;
                at(&path, self.files.sync_folder(parent(&path)))?;
            }
            // stopped while the manifest itself was written: nothing came after it
            Err(_) if unfinished => {
                let files: Vec<String> = found
                    .iter()
                    .filter(|(_, k)| **k != Kind::Folder)
                    .map(|(p, _)| p.clone())
                    .collect();
                let ours = |p: &str| {
                    [
                        crate::manifest::FLAT.manifest,
                        crate::manifest::TREE.manifest,
                    ]
                    .contains(&p)
                };
                if let [path] = files.as_slice()
                    && ours(path)
                {
                    let full = join(folder, path);
                    at(&full, self.files.remove_file(&full))?;
                    found.remove(path);
                }
                folders.extend(above(crate::manifest::TREE.manifest).map(str::to_owned));
            }
            Err(_) => {
                // stopped after the manifest went: only its own folders are left
                if found.values().all(|k| *k == Kind::Folder) {
                    folders.extend(found.keys().cloned());
                }
            }
        }
        for inside in folders.iter().rev() {
            if found.get(inside) == Some(&Kind::Folder)
                && self.remove_if_empty(&join(folder, inside))?
            {
                found.remove(inside);
            }
        }
        self.remove_if_empty(folder)?;
        // a folder that stays for a file in it needs no line of its own
        let files: Vec<&String> = found.keys().collect();
        let inner = |p: &String| files.iter().any(|f| f.starts_with(&format!("{p}/")));
        Ok(found
            .keys()
            .filter(|p| !inner(p))
            .map(|p| join(folder, p))
            .collect())
    }

    fn remove_if_empty(&mut self, folder: &str) -> Result<bool> {
        if self.kind(folder)? != Some(Kind::Folder)
            || !at(folder, self.files.list(folder))?.is_empty()
        {
            return Ok(false);
        }
        at(folder, self.files.remove_folder(folder))?;
        at(folder, self.files.sync_folder(parent(folder)))?;
        Ok(true)
    }
}

impl Done {
    fn note(&mut self, kept: Result<Vec<String>>) {
        match kept {
            Ok(kept) => self.kept.extend(kept),
            Err(error) => self.kept.extend(error.0),
        }
    }
}

#[cfg(test)]
mod tests;
