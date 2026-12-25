//! Windows: the package with its icon, and an installation for one user. Around the steps of [`crate::install`] it
//! keeps three entries of that user: a shortcut in the Start menu, the program in the list of installed apps, and
//! its name for the Run box. All three name files below `current`, so a stop between the steps leaves them right.
//! No rights are asked for, and nothing outside the user's own folders and registry is touched.

use crate::files::{Files, Kind, at};
use crate::install::{Done, NOTHING, Place, base};
use crate::manifest::{Entry, FLAT, Manifest, System};
use crate::verify::verify;
use crate::{Refused, Result, icon};

pub mod registry;
pub mod shortcut;

use registry::{Registry, Value};
use shortcut::Shortcut;

pub const ICON: &str = "liminal-xiu.ico";
pub const PROGRAM: &str = "liminal-xiu.exe";
/// This tool, installed with Xiu to take it away again.
pub const TOOL: &str = "xiu-package.exe";
pub const LINK: &str = "Liminal Xiu.lnk";
pub const APPS: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LiminalXiu";
pub const RUN_BOX: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths\liminal-xiu.exe";
/// The value that says whose the entry in the list of apps is.
const MARK: &str = "InstallLocation";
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

/// The two folders of a user, as absolute paths, and the names in them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folders {
    /// Programs of this user: `Programs` below LOCALAPPDATA.
    pub programs: String,
    /// `Programs` of the user's Start menu.
    pub menu: String,
}

impl Folders {
    fn base(&self) -> String {
        format!(
            "{}\\{}",
            self.programs.trim_end_matches('\\'),
            base(System::Windows)
        )
    }
    fn current(&self, file: &str) -> String {
        format!("{}\\current\\{file}", self.base())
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
            about: "A terminal with tabs",
            folder: "%USERPROFILE%",
            icon: &icon,
        }
        .bytes()
    }

    /// The entry in the list of apps, the mark first.
    fn app(&self, version: &str, size: u64) -> Vec<(&'static str, Value)> {
        let text = |t: &str| Value::Text(t.into());
        let arguments = [
            "user",
            "uninstall",
            "--programs",
            &self.programs,
            "--menu",
            &self.menu,
        ];
        let quiet = command(&self.current(TOOL), &arguments);
        vec![
            (MARK, Value::Text(self.base())),
            ("DisplayName", text("Liminal Xiu")),
            ("DisplayVersion", text(version)),
            ("Publisher", text("The Liminal authors")),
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
    pub registry: &'a mut dyn Registry,
    /// The running program's own file, by its name in `programs`.
    pub own: Option<String>,
}

impl User<'_> {
    fn place(&mut self) -> Place<'_> {
        Place::new(&mut *self.programs, System::Windows).run_by(self.own.clone())
    }

    pub fn install(&mut self, package: &dyn Files) -> Result<Done> {
        self.put(package, false)
    }

    pub fn upgrade(&mut self, package: &dyn Files) -> Result<Done> {
        self.put(package, true)
    }

    fn put(&mut self, package: &dyn Files, upgrade: bool) -> Result<Done> {
        let (new, _) = verify(package, "")?;
        for file in [ICON, TOOL] {
            if !new.files.iter().any(|f| f.path == file) {
                return Err(Refused::one(format!(
                    "{file}: not in the package; make it with stage-windows"
                )));
            }
        }
        self.folders.check(&new)?;
        self.check_entries()?;
        let mut place = self.place();
        let done = if upgrade {
            place.upgrade(package, "")
        } else {
            place.install(package, "")
        }?;
        self.enter()?;
        Ok(done)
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
        match self.link_owner()? {
            Owner::Nobody => {}
            Owner::We => {
                at(LINK, self.menu.remove_file(LINK))?;
                at(LINK, self.menu.sync_folder(""))?;
                entries = true;
            }
            Owner::Other(why) => kept.push(why),
        }
        entries |= self.clear_half_link()?;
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
        self.half_link()?;
        let owners = [
            self.link_owner()?,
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
        self.clear_half_link()?;
        if self.link_owner()? == Owner::Nobody {
            let half = install_half();
            at(
                &half,
                self.menu.create(&half, &self.folders.shortcut(), false),
            )?;
            at(LINK, self.menu.rename(&half, LINK))?;
            at(LINK, self.menu.sync_folder(""))?;
        }
        Ok(())
    }

    fn link_owner(&self) -> Result<Owner> {
        let other = |what: &str| Ok(Owner::Other(format!("Start menu, {LINK}: {what}")));
        match at(LINK, self.menu.kind(LINK))? {
            None => Ok(Owner::Nobody),
            Some(Kind::File { len, .. }) if len < 1 << 20 => {
                let found = shortcut::target(&at(LINK, self.menu.read(LINK))?);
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
    fn half_link(&self) -> Result<bool> {
        let half = install_half();
        match at(&half, self.menu.kind(&half))? {
            None => Ok(false),
            Some(Kind::File { len, .. })
                if len < 1 << 20
                    && self
                        .folders
                        .shortcut()
                        .starts_with(&at(&half, self.menu.read(&half))?) =>
            {
                Ok(true)
            }
            Some(_) => Err(Refused::one(format!("Start menu, {half}: in the way"))),
        }
    }

    fn clear_half_link(&mut self) -> Result<bool> {
        let there = self.half_link()?;
        if there {
            let half = install_half();
            at(&half, self.menu.remove_file(&half))?;
            at(&half, self.menu.sync_folder(""))?;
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
        FOLDERID_LocalAppData, FOLDERID_Programs, SHGetKnownFolderPath,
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
    })
}

#[cfg(test)]
mod tests;
