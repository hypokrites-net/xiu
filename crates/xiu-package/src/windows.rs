//! Windows: the package with its icon, and an installation for one user. Around the steps of [`crate::install`] it
//! keeps three entries of that user: a shortcut in the Start menu, the program in the list of installed apps, and
//! its name for the Run box. All three name files below `current`, so a stop between the steps leaves them right.
//! A shortcut on the desktop and the folder in the user's PATH are there for those who want them ([`Wants`]).
//! No rights are asked for, and nothing outside the user's own folders and registry is touched.

use crate::files::{Files, Kind, at};
use crate::install::{Done, How, NOTHING, Place, base};
use crate::manifest::{Entry, FLAT, Manifest, System};
use crate::verify::verify;
use crate::{Refused, Result, icon, product};

pub mod registry;
pub mod shortcut;

pub use product::{APPS, ICON, LINK, PROGRAM, RUN_BOX, TOOL};
use registry::{Registry, Value};
use shortcut::Shortcut;

/// The value that says whose the entry in the list of apps is.
pub(crate) const MARK: &str = "InstallLocation";
/// Where the user's own part of PATH is.
const ENVIRONMENT: &str = "Environment";
/// Windows gives a program no longer variable.
const MAX_VARIABLE: usize = 32767;
/// Windows starts no program and opens no shortcut whose path is as long as this.
const MAX_PATH: usize = 260;

/// Makes the Windows package in `out`, an empty folder, from the flat folder of a Windows build: the same files and
/// the icon.
pub fn stage(folder: &dyn Files, out: &mut dyn Files) -> Result<Manifest> {
    let (flat, place) = verify(folder, "")?;
    if *place != FLAT || flat.system != System::Windows {
        return Err(Refused::one(
            "the folder is not the flat one of a Windows build",
        ));
    }
    if !at("", out.list(""))?.is_empty() {
        return Err(Refused::one("the folder for the package is not empty"));
    }
    let icon = icon::ico();
    let mut entries: Vec<Entry> = flat
        .files
        .iter()
        .filter(|e| e.path != ICON)
        .cloned()
        .collect();
    for entry in &entries {
        let bytes = at(&entry.path, folder.read(&entry.path))?;
        if !entry.fits(&bytes) {
            return Err(Refused::one(format!(
                "{}: changed while it was read",
                entry.path
            )));
        }
        at(&entry.path, out.create(&entry.path, &bytes, entry.runs))?;
    }
    at(ICON, out.create(ICON, &icon, false))?;
    entries.push(Entry::of(ICON, &icon, false));
    let manifest = Manifest::new(flat.version()?, flat.system, flat.mode, flat.pins, entries);
    at(
        FLAT.manifest,
        out.create(FLAT.manifest, &manifest.bytes(), false),
    )?;
    Ok(verify(out, "")?.0)
}

/// One argument as a program's command line has it, so that Microsoft's rules read it back unchanged: quotes
/// around it where it needs them, and before a quote twice the backslashes and one more.
pub fn quote(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\x0b', '"']) {
        return argument.into();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in argument.chars() {
        if c == '"' {
            out.extend(std::iter::repeat_n('\\', slashes + 1));
        }
        slashes = if c == '\\' { slashes + 1 } else { 0 };
        out.push(c);
    }
    out.extend(std::iter::repeat_n('\\', slashes));
    out.push('"');
    out
}

/// A command line. Its first part, the program, is always in quotes and has none in it: no file on Windows does.
pub fn command(program: &str, arguments: &[&str]) -> String {
    let mut out = format!("\"{program}\"");
    for argument in arguments {
        out.push(' ');
        out += &quote(argument);
    }
    out
}

/// Whether a package has what an installation for a user needs beside the programs.
pub(crate) fn check_whole(package: &Manifest) -> Result<()> {
    for file in [ICON, TOOL] {
        if !package.files.iter().any(|f| f.path == file) {
            return Err(Refused::one(format!(
                "{file}: not in the package; make it with stage-windows"
            )));
        }
    }
    Ok(())
}

/// The folders of a user, as absolute paths, and the names in them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folders {
    /// Programs of this user: `Programs` below LOCALAPPDATA.
    pub programs: String,
    /// `Programs` of the user's Start menu.
    pub menu: String,
    /// The user's desktop, or "" when it is not known.
    pub desktop: String,
}

/// What a user may have beside the three entries. `None`: as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wants {
    /// A shortcut on the desktop.
    pub desktop: Option<bool>,
    /// The programs' folder in the user's PATH.
    pub path: Option<bool>,
}

/// A folder with a shortcut of ours.
#[derive(Clone, Copy)]
enum Spot {
    Menu,
    Desktop,
}

impl Spot {
    fn name(self) -> &'static str {
        match self {
            Self::Menu => "Start menu",
            Self::Desktop => "Desktop",
        }
    }
}

impl Folders {
    /// The folder of all versions.
    pub fn base(&self) -> String {
        format!(
            "{}\\{}",
            self.programs.trim_end_matches('\\'),
            base(System::Windows)
        )
    }
    /// The folder of the version in use, as PATH has it.
    pub fn in_use(&self) -> String {
        format!("{}\\current", self.base())
    }
    pub fn current(&self, file: &str) -> String {
        format!("{}\\{file}", self.in_use())
    }

    /// What Windows cannot start is refused before anything is written.
    fn check(&self, package: &Manifest) -> Result<()> {
        let mut why = Vec::new();
        for path in [&self.programs, &self.menu] {
            if path.contains(['"', '/']) || path.chars().any(char::is_control) {
                why.push(format!("{path:?}: not a path of Windows"));
            }
        }
        // a junction points to a folder of this computer only
        let start = self.programs.as_bytes();
        if !(start.len() > 2 && start[0].is_ascii_alphabetic() && &start[1..3] == b":\\") {
            why.push(format!(
                "{}: not on a drive of this computer (is LOCALAPPDATA redirected to a network?); choose a folder with --programs",
                self.programs
            ));
        }
        let version = package.version()?;
        let long = |path: String| (path.encode_utf16().count() >= MAX_PATH).then_some(path);
        let files = package
            .files
            .iter()
            .map(|f| f.path.as_str())
            .chain([FLAT.manifest]);
        let inside = files.flat_map(|f| {
            [
                format!("versions\\{version}\\{f}"),
                format!("incoming\\{f}"),
            ]
            .map(|p| format!("{}\\{p}", self.base()))
        });
        let link = format!("{}\\{LINK}.new", self.menu);
        if let Some(path) = inside
            .chain([link])
            .filter_map(long)
            .max_by_key(String::len)
        {
            why.push(format!(
                "{path}: longer than the {} characters Windows starts a program with",
                MAX_PATH - 1
            ));
        }
        Refused::unless_empty(why)
    }

    fn shortcut(&self) -> Vec<u8> {
        let (target, icon) = (self.current(PROGRAM), self.current(ICON));
        // not in the program's folder: a running program keeps the folder it is in
        Shortcut {
            target: &target,
            about: product::ABOUT,
            folder: "%USERPROFILE%",
            icon: &icon,
        }
        .bytes()
    }

    /// The entry in the list of apps, the mark first.
    fn app(&self, version: &str, size: u64) -> Vec<(&'static str, Value)> {
        let text = |t: &str| Value::Text(t.into());
        let mut arguments = vec![
            "user",
            "uninstall",
            "--programs",
            &self.programs,
            "--menu",
            &self.menu,
        ];
        if !self.desktop.is_empty() {
            arguments.extend(["--desktop", &self.desktop]);
        }
        let quiet = command(&self.current(TOOL), &arguments);
        vec![
            (MARK, Value::Text(self.base())),
            ("DisplayName", text(product::NAME)),
            ("DisplayVersion", text(version)),
            ("Publisher", text(product::PUBLISHER)),
            ("DisplayIcon", Value::Text(self.current(ICON))),
            // Windows opens a console for it, which would close before anybody has read it
            ("UninstallString", Value::Text(format!("{quiet} --wait"))),
            ("QuietUninstallString", Value::Text(quiet)),
            (
                "EstimatedSize",
                Value::Number(u32::try_from(size.div_ceil(1024)).unwrap_or(u32::MAX)),
            ),
            ("NoModify", Value::Number(1)),
            ("NoRepair", Value::Number(1)),
        ]
    }
    fn run_box(&self) -> Vec<(&'static str, Value)> {
        vec![("", Value::Text(self.current(PROGRAM)))]
    }
}

/// Held by the one run that may change the installation in a folder. It ends with the program that holds it.
pub struct Alone {
    #[cfg(windows)]
    mutex: windows_sys::Win32::Foundation::HANDLE,
}

impl Alone {
    /// `None` when another run holds it.
    #[cfg(windows)]
    pub fn new(folders: &Folders) -> Option<Self> {
        use windows_sys::Win32::Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, SetLastError,
        };
        use windows_sys::Win32::System::Threading::CreateMutexW;
        // a name may not have the \ of a path; Global: also in another session of the same user
        let folder = crate::files::sha256(folders.base().to_lowercase().as_bytes());
        let name = format!("Global\\{}-setup-{folder}", product::ID);
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the name ends with a zero and lives through the call; the handle is closed once, here or in `drop`.
        unsafe {
            SetLastError(0);
            let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            // that it is there says it all: nobody waits for it
            let there = GetLastError() == ERROR_ALREADY_EXISTS;
            if !mutex.is_null() && there {
                CloseHandle(mutex);
            }
            (!mutex.is_null() && !there).then_some(Self { mutex })
        }
    }
    #[cfg(not(windows))]
    pub fn new(_: &Folders) -> Option<Self> {
        Some(Self {})
    }
}

#[cfg(windows)]
impl Drop for Alone {
    fn drop(&mut self) {
        // SAFETY: made in `new` and closed once.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.mutex) };
    }
}

/// Whose an entry is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Owner {
    Nobody,
    We,
    /// Somebody else, or an installation in another folder.
    Other(String),
}

/// An installation for one user.
pub struct User<'a> {
    pub folders: Folders,
    pub programs: &'a mut dyn Files,
    pub menu: &'a mut dyn Files,
    /// Not there when the folder is not: nothing else depends on it.
    pub desktop: Option<&'a mut dyn Files>,
    pub registry: &'a mut dyn Registry,
    /// The running program's own file, by its name in `programs`.
    pub own: Option<String>,
}

impl User<'_> {
    fn place(&mut self) -> Place<'_> {
        Place::new(&mut *self.programs, System::Windows).run_by(self.own.clone())
    }

    pub fn install(&mut self, package: &dyn Files) -> Result<Done> {
        self.put(package, How::Install, Wants::default())
    }

    pub fn upgrade(&mut self, package: &dyn Files) -> Result<Done> {
        self.put(package, How::Upgrade, Wants::default())
    }

    pub fn put(&mut self, package: &dyn Files, how: How, wants: Wants) -> Result<Done> {
        self.run(package, wants, |place| place.put(package, "", how))
    }

    /// Puts back what is missing or changed, in the files and in the entries.
    pub fn repair(&mut self, package: &dyn Files, wants: Wants) -> Result<Done> {
        self.run(package, wants, |place| place.repair(package, ""))
    }

    fn run(
        &mut self,
        package: &dyn Files,
        wants: Wants,
        step: impl FnOnce(&mut Place) -> Result<Done>,
    ) -> Result<Done> {
        let (new, _) = verify(package, "")?;
        check_whole(&new)?;
        self.folders.check(&new)?;
        self.check_entries()?;
        let mut done = step(&mut self.place())?;
        // before the entries: as long as those are not there, a stopped run is known as unfinished
        self.give(wants, &mut done.kept);
        self.enter()?;
        Ok(done)
    }

    /// The version in use.
    pub fn version(&mut self) -> Result<Option<String>> {
        self.place().current()
    }

    /// The files of the installation that are in use.
    pub fn running(&mut self) -> Result<Vec<String>> {
        self.place().running()
    }

    /// Whether an installation here has come to its end.
    pub fn is_entered(&self) -> Result<bool> {
        Ok(self.key_owner(APPS, MARK, &self.folders.app("", 0)[0].1)? == Owner::We)
    }

    /// Whether an uninstall has something to do here, though no version is in use: the entry in the list of apps goes
    /// last, and a stopped install has written files before it.
    pub fn remains(&self) -> Result<bool> {
        let owner = self.key_owner(APPS, MARK, &self.folders.app("", 0)[0].1)?;
        let entry = at(APPS, self.registry.key(APPS))?.is_some();
        let folder = base(System::Windows);
        Ok(entry && !matches!(owner, Owner::Other(_))
            || at(folder, self.programs.kind(folder))?.is_some())
    }

    /// Which of the [`Wants`] are there now.
    pub fn has(&self) -> Wants {
        Wants {
            desktop: Some(self.link_owner(Spot::Desktop) == Ok(Owner::We)),
            path: Some(matches!(self.path_without(), Ok(Some(_)))),
        }
    }

    pub fn rollback(&mut self) -> Result<Done> {
        self.check_entries()?;
        let done = self.place().rollback()?;
        self.enter()?;
        Ok(done)
    }

    /// Takes the version's files and the entries away. A running Xiu refuses it before the first change.
    pub fn uninstall(&mut self) -> Result<Done> {
        // also what a stopped run has left of the files, or only of the entries
        self.place().check_unused()?;
        let mut kept = Vec::new();
        let mut entries = false;
        if let Owner::Other(why) = self.link_owner(Spot::Menu)? {
            kept.push(why);
        }
        entries |= self.remove_link(Spot::Menu)?;
        let there = self.has();
        entries |= there.desktop == Some(true) || there.path == Some(true);
        for gone in [
            self.clear_half_link(Spot::Menu),
            self.remove_link(Spot::Desktop),
            self.clear_half_link(Spot::Desktop),
            self.set_path(false).map(|()| false),
        ] {
            match gone {
                Ok(gone) => entries |= gone,
                Err(why) => kept.extend(why.0),
            }
        }
        let run_box = self.folders.run_box();
        entries |= self.leave(RUN_BOX, "", &run_box, &mut kept)?;
        let app = self.folders.app("", 0);
        // also a key that is empty: a run was stopped just before it went
        let ours = !matches!(self.key_owner(APPS, MARK, &app[0].1)?, Owner::Other(_));
        entries |= ours && at(APPS, self.registry.key(APPS))?.is_some();
        let mut done = match self.place().uninstall() {
            Err(why) if why == Refused::one(NOTHING) && entries => Done::default(),
            other => other?,
        };
        // last: as long as it is there, Windows can start the uninstall again
        self.leave(APPS, MARK, &app, &mut kept)?;
        done.kept.extend(kept);
        Ok(done)
    }

    fn check_entries(&self) -> Result<()> {
        self.half_link(Spot::Menu)?;
        let owners = [
            self.link_owner(Spot::Menu)?,
            self.key_owner(APPS, MARK, &self.folders.app("", 0)[0].1)?,
            self.key_owner(RUN_BOX, "", &self.folders.run_box()[0].1)?,
        ];
        let others = owners.into_iter().filter_map(|o| {
            if let Owner::Other(why) = o {
                Some(why)
            } else {
                None
            }
        });
        Refused::unless_empty(others.collect())
    }

    /// Writes what is missing or old in the three entries, for the version in use now.
    fn enter(&mut self) -> Result<()> {
        let Some(now) = self.place().manifest()? else {
            return Err(Refused::one(NOTHING));
        };
        let size = now.files.iter().map(|f| f.size).sum();
        let app = self.folders.app(&now.version()?.to_string(), size);
        for (key, values) in [(APPS, app), (RUN_BOX, self.folders.run_box())] {
            let there = at(key, self.registry.key(key))?.unwrap_or_default();
            for (name, value) in values {
                if there.values.get(name) != Some(&value) {
                    at(key, self.registry.set(key, name, &value))?;
                }
            }
        }
        self.clear_half_link(Spot::Menu)?;
        self.write_link(Spot::Menu)
    }

    /// Does what the user wants beside the entries. What cannot be done is told and stops nothing.
    fn give(&mut self, wants: Wants, kept: &mut Vec<String>) {
        let desktop = match wants.desktop {
            None => Ok(()),
            Some(false) => self.remove_link(Spot::Desktop).map(|_| ()),
            Some(true) => self
                .link_owner(Spot::Desktop)
                .and_then(|owner| match owner {
                    Owner::Other(why) => Err(Refused::one(why)),
                    _ => self.clear_half_link(Spot::Desktop).map(|_| ()),
                })
                .and_then(|()| self.write_link(Spot::Desktop)),
        };
        let path = wants.path.map_or(Ok(()), |on| self.set_path(on));
        for done in [desktop, path] {
            if let Err(why) = done {
                kept.extend(why.0);
            }
        }
    }

    /// The user's own part of PATH, by the name it has.
    fn path_now(&self) -> Result<Option<(String, Value)>> {
        let key = at("PATH", self.registry.key(ENVIRONMENT))?.unwrap_or_default();
        let mut values = key.values.into_iter();
        Ok(values.find(|(name, _)| name.eq_ignore_ascii_case("Path")))
    }

    /// PATH without our folder, everything else as it was; `None` when our folder is not in it.
    fn path_without(&self) -> Result<Option<(String, Value)>> {
        let ours = self.folders.in_use().to_lowercase();
        let is_ours = |part: &&str| {
            let part = part.trim().trim_matches('"').trim_end_matches('\\');
            part.to_lowercase() == ours
        };
        let Some((name, value)) = self.path_now()? else {
            return Ok(None);
        };
        let (Value::Text(text) | Value::Expand(text)) = &value else {
            return Ok(None);
        };
        if !text.split(';').any(|part| is_ours(&part)) {
            return Ok(None);
        }
        let rest: Vec<&str> = text.split(';').filter(|part| !is_ours(part)).collect();
        let rest = rest.join(";");
        Ok(Some((
            name,
            if matches!(value, Value::Text(_)) {
                Value::Text(rest)
            } else {
                Value::Expand(rest)
            },
        )))
    }

    /// PATH with our folder at its end, everything else as it was.
    fn path_with(&self) -> Result<(String, Value)> {
        let ours = self.folders.in_use();
        let no = |why: &str| Err(Refused::one(format!("PATH: {why}")));
        if ours.contains([';', '%']) {
            return no(&format!("{ours} cannot stand in it, for the ; or %"));
        }
        let add = |text: &str| match text {
            "" => ours.clone(),
            text if text.ends_with(';') => format!("{text}{ours}"),
            text => format!("{text};{ours}"),
        };
        let (name, value) = match self.path_now()? {
            None => ("Path".into(), Value::Expand(ours)),
            Some((name, Value::Text(text))) => (name, Value::Text(add(&text))),
            Some((name, Value::Expand(text))) => (name, Value::Expand(add(&text))),
            Some(_) => return no("what the registry has there is not a text that can be kept"),
        };
        if let Value::Text(text) | Value::Expand(text) = &value
            && text.encode_utf16().count() >= MAX_VARIABLE
        {
            return no("it would be too long for Windows");
        }
        Ok((name, value))
    }

    /// Puts our folder into the user's PATH or takes it out.
    fn set_path(&mut self, on: bool) -> Result<()> {
        let without = self.path_without()?;
        if on == without.is_some() {
            return Ok(());
        }
        let (name, value) = match without {
            Some(rest) => rest,
            None => self.path_with()?,
        };
        let empty = matches!(&value, Value::Text(t) | Value::Expand(t) if t.is_empty());
        at(
            "PATH",
            if empty {
                self.registry.remove_value(ENVIRONMENT, &name)
            } else {
                self.registry.set(ENVIRONMENT, &name, &value)
            },
        )?;
        self.registry.environment_changed();
        Ok(())
    }

    fn spot(&self, spot: Spot) -> Option<&dyn Files> {
        match spot {
            Spot::Menu => Some(&*self.menu),
            Spot::Desktop => self.desktop.as_deref(),
        }
    }

    fn spot_mut(&mut self, spot: Spot) -> Result<&mut dyn Files> {
        match (spot, &mut self.desktop) {
            (Spot::Menu, _) => Ok(&mut *self.menu),
            (Spot::Desktop, Some(files)) => Ok(&mut **files),
            (Spot::Desktop, None) => Err(Refused::one(format!(
                "{}: the folder is not there",
                spot.name()
            ))),
        }
    }

    /// Writes our shortcut where none is.
    fn write_link(&mut self, spot: Spot) -> Result<()> {
        if self.link_owner(spot)? == Owner::Nobody {
            let half = install_half();
            let bytes = self.folders.shortcut();
            let files = self.spot_mut(spot)?;
            at(&half, files.create(&half, &bytes, false))?;
            at(LINK, files.rename(&half, LINK))?;
            at(LINK, files.sync_folder(""))?;
        }
        Ok(())
    }

    /// Removes our shortcut, and nobody else's. Says whether it was there.
    fn remove_link(&mut self, spot: Spot) -> Result<bool> {
        if self.link_owner(spot)? != Owner::We {
            return Ok(false);
        }
        let files = self.spot_mut(spot)?;
        at(LINK, files.remove_file(LINK))?;
        at(LINK, files.sync_folder(""))?;
        Ok(true)
    }

    fn link_owner(&self, spot: Spot) -> Result<Owner> {
        let other = |what: &str| Ok(Owner::Other(format!("{}, {LINK}: {what}", spot.name())));
        let Some(files) = self.spot(spot) else {
            return Ok(Owner::Nobody);
        };
        match at(LINK, files.kind(LINK))? {
            None => Ok(Owner::Nobody),
            Some(Kind::File { len, .. }) if len < 1 << 20 => {
                let found = shortcut::target(&at(LINK, files.read(LINK))?);
                match found {
                    Some(found) if found.eq_ignore_ascii_case(&self.folders.current(PROGRAM)) => {
                        Ok(Owner::We)
                    }
                    Some(found) => other(&format!("it belongs to {found}")),
                    None => other("not a shortcut of this installation"),
                }
            }
            Some(_) => other("not a shortcut of this installation"),
        }
    }

    /// Whether a stopped run has left a part of the shortcut. Another file of that name is refused.
    fn half_link(&self, spot: Spot) -> Result<bool> {
        let half = install_half();
        let Some(files) = self.spot(spot) else {
            return Ok(false);
        };
        match at(&half, files.kind(&half))? {
            None => Ok(false),
            Some(Kind::File { len, .. })
                if len < 1 << 20
                    && self
                        .folders
                        .shortcut()
                        .starts_with(&at(&half, files.read(&half))?) =>
            {
                Ok(true)
            }
            Some(_) => Err(Refused::one(format!("{}, {half}: in the way", spot.name()))),
        }
    }

    fn clear_half_link(&mut self, spot: Spot) -> Result<bool> {
        let there = self.half_link(spot)?;
        if there {
            let half = install_half();
            let files = self.spot_mut(spot)?;
            at(&half, files.remove_file(&half))?;
            at(&half, files.sync_folder(""))?;
        }
        Ok(there)
    }

    fn key_owner(&self, key: &str, mark: &str, ours: &Value) -> Result<Owner> {
        let Some(found) = at(key, self.registry.key(key))?.filter(|k| !k.is_empty()) else {
            return Ok(Owner::Nobody);
        };
        Ok(match (found.values.get(mark), ours) {
            (Some(Value::Text(theirs)), Value::Text(ours)) if theirs.eq_ignore_ascii_case(ours) => {
                Owner::We
            }
            (Some(Value::Text(theirs)), _) => {
                Owner::Other(format!("registry, {key}: it belongs to {theirs}"))
            }
            _ => Owner::Other(format!("registry, {key}: not of this installation")),
        })
    }

    /// Removes our values, the mark last, and the key when nothing else is in it.
    fn leave(
        &mut self,
        key: &str,
        mark: &str,
        ours: &[(&str, Value)],
        kept: &mut Vec<String>,
    ) -> Result<bool> {
        let owner = self.key_owner(key, mark, &ours[0].1)?;
        if let Owner::Other(why) = owner {
            kept.push(why);
            return Ok(false);
        }
        let Some(found) = at(key, self.registry.key(key))? else {
            return Ok(false);
        };
        for (name, _) in ours.iter().rev() {
            if found.values.contains_key(*name) {
                at(key, self.registry.remove_value(key, name))?;
            }
        }
        if at(key, self.registry.key(key))?.is_some_and(|k| k.is_empty()) {
            at(key, self.registry.remove_key(key))?;
        } else {
            kept.push(format!(
                "registry, {key}: it has more values than this installation wrote"
            ));
        }
        Ok(true)
    }
}

fn install_half() -> String {
    crate::files::half_switch(LINK)
}

/// The user's folders as Windows knows them, wherever they are redirected to.
#[cfg(windows)]
pub fn known_folders() -> std::io::Result<Folders> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, SHGetKnownFolderPath,
    };
    let known = |id| {
        let mut path = std::ptr::null_mut();
        // SAFETY: the id is a constant; `path` receives a text that is freed below, also after an error.
        unsafe {
            let code = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut path);
            let text = if code >= 0 && !path.is_null() {
                let len = (0..).take_while(|&i| *path.add(i) != 0).count();
                String::from_utf16(std::slice::from_raw_parts(path, len)).ok()
            } else {
                None
            };
            CoTaskMemFree(path.cast());
            text.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
    };
    Ok(Folders {
        programs: format!(
            "{}\\Programs",
            known(&FOLDERID_LocalAppData)?.trim_end_matches('\\')
        ),
        menu: known(&FOLDERID_Programs)?,
        desktop: known(&FOLDERID_Desktop).unwrap_or_default(),
    })
}

/// The account's environment as it is set now, built anew by Windows. Nothing of this process's own is in it.
#[cfg(windows)]
pub fn account_environment() -> std::io::Result<Vec<(std::ffi::OsString, std::ffi::OsString)>> {
    use std::io::Error;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY};
    use windows_sys::Win32::System::Environment::{
        CreateEnvironmentBlock, DestroyEnvironmentBlock,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let rights = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE;
    let (mut token, mut block) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: this process's own token, closed once. Windows makes the block, which ends with an empty text; it is
    // read up to there and given back once.
    let units = unsafe {
        if OpenProcessToken(GetCurrentProcess(), rights, &mut token) == 0 {
            return Err(Error::last_os_error());
        }
        let made = CreateEnvironmentBlock(&mut block, token, 0);
        let error = Error::last_os_error();
        CloseHandle(token);
        if made == 0 {
            return Err(error);
        }
        let start: *const u16 = block.cast_const().cast();
        let mut end = 0;
        while *start.add(end) != 0 || *start.add(end + 1) != 0 {
            end += 1;
        }
        let units = std::slice::from_raw_parts(start, end).to_vec();
        DestroyEnvironmentBlock(block);
        units
    };
    let text = std::ffi::OsString::from_wide;
    let pairs = units.split(|u| *u == 0).filter_map(|line| {
        // a hidden name such as =C: begins with the sign
        let at = line.iter().skip(1).position(|u| *u == u16::from(b'='))? + 1;
        Some((text(&line[..at]), text(&line[at + 1..])))
    });
    Ok(pairs.collect())
}

#[cfg(test)]
pub(crate) mod tests;
