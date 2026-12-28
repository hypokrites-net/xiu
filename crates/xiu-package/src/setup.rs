//! The one file that installs on Windows with a double click: the program `xiu-setup` with a verified package behind
//! it. This is everything of it but the window: how the file is made and read, the words of its command line, and
//! what it does with an installation. What the program is called is in [`crate::product`].
//!
//! ```text
//! the program, as the linker made it
//! MARK, the length of the rest, the length it unpacks to (8 bytes each, the lowest first)
//! deflated: for each file, by name: the length of its name (2 bytes), the name, its length (8 bytes), its content
//! ```
//!
//! The package is found by the end of the program's last section, so a signature could be put behind it.

use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::path::Path;

use crate::disk::Disk;
use crate::files::{Files, Kind, at, sha256};
use crate::install::{How, NOTHING};
use crate::manifest::{FLAT, Manifest, System, is_program, rust_commit};
use crate::texts::{RUST_COMMIT, RUST_VERSION};
use crate::verify::verify;
use crate::version::Version;
use crate::windows::registry::{Registry, Value};
use crate::windows::{APPS, Alone, Folders, MARK as PLACE, User, Wants, check_whole};
use crate::{Refused, Result, pe, product};

pub mod dialog;

const MARK: &[u8; 16] = b"liminal-setup 1\n";
const HEADER: usize = MARK.len() + 16;
/// More than any package has. A damaged file cannot ask for more memory.
const MOST: u64 = 1 << 30;

/// A package in memory. It can only be read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents(BTreeMap<String, Vec<u8>>);

fn never<T>() -> io::Result<T> {
    Err(ErrorKind::ReadOnlyFilesystem.into())
}

impl Files for Contents {
    fn kind(&self, path: &str) -> io::Result<Option<Kind>> {
        if path.is_empty() {
            return Ok(Some(Kind::Folder));
        }
        Ok(self.0.get(path).map(|bytes| Kind::File {
            len: bytes.len() as u64,
            runs: None,
        }))
    }
    /// All files lie side by side: a name with a folder in it is not a plain one and does not verify.
    fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        if folder.is_empty() {
            Ok(self.0.keys().cloned().collect())
        } else {
            Err(ErrorKind::NotFound.into())
        }
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0
            .get(path)
            .cloned()
            .ok_or_else(|| ErrorKind::NotFound.into())
    }
    fn in_use(&self, _: &str) -> io::Result<bool> {
        Ok(false)
    }
    fn create(&mut self, _: &str, _: &[u8], _: bool) -> io::Result<()> {
        never()
    }
    fn make_folder(&mut self, _: &str) -> io::Result<()> {
        never()
    }
    fn rename(&mut self, _: &str, _: &str) -> io::Result<()> {
        never()
    }
    fn link(&mut self, _: &str, _: &str) -> io::Result<()> {
        never()
    }
    fn switch(&mut self, _: &str, _: &str) -> io::Result<()> {
        never()
    }
    fn remove_file(&mut self, _: &str) -> io::Result<()> {
        never()
    }
    fn set_aside(&mut self, _: &str) -> io::Result<String> {
        never()
    }
    fn remove_link(&mut self, _: &str) -> io::Result<()> {
        never()
    }
    fn remove_folder(&mut self, _: &str) -> io::Result<()> {
        never()
    }
    fn sync_folder(&mut self, _: &str) -> io::Result<()> {
        never()
    }
}

impl Contents {
    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, bytes) in &self.0 {
            out.extend((name.len() as u16).to_le_bytes());
            out.extend(name.as_bytes());
            out.extend((bytes.len() as u64).to_le_bytes());
            out.extend(bytes);
        }
        out
    }

    fn read_all(mut rest: &[u8]) -> Option<Self> {
        fn take<'a>(rest: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
            let (taken, after) = rest.split_at_checked(length)?;
            *rest = after;
            Some(taken)
        }
        let mut files = BTreeMap::new();
        while !rest.is_empty() {
            let length = u16::from_le_bytes(take(&mut rest, 2)?.try_into().ok()?);
            let name = std::str::from_utf8(take(&mut rest, length.into())?).ok()?;
            let length = u64::from_le_bytes(take(&mut rest, 8)?.try_into().ok()?);
            let bytes = take(&mut rest, usize::try_from(length).ok()?)?;
            if files.insert(name.to_owned(), bytes.to_vec()).is_some() {
                return None;
            }
        }
        Some(Self(files))
    }
}

/// Checks a package as an installation wants it: whole, for Windows, with the icon and the tool.
fn check(package: &dyn Files) -> Result<Manifest> {
    let (manifest, place) = verify(package, "")?;
    if *place != FLAT || manifest.system != System::Windows {
        return Err(Refused::one(
            "not a package for Windows: make it with stage-windows",
        ));
    }
    check_whole(&manifest)?;
    Ok(manifest)
}

/// The setup file of a package. The same program and the same package give the same bytes.
pub fn make(program: &[u8], package: &dyn Files) -> Result<(Version, Vec<u8>)> {
    let manifest = check(package)?;
    let mut why = Vec::new();
    if !is_program(program, System::Windows) || !pe::is_windowed(program) {
        why.push("the setup program is not one with a window for 64-bit Windows".to_owned());
    }
    if pe::end(program) != Some(program.len()) {
        why.push("the setup program is cut, or something is behind it already".into());
    }
    if let Some(commit) = rust_commit(program).filter(|c| *c != RUST_COMMIT) {
        why.push(format!(
            "the setup program is built with another Rust ({commit}) than {RUST_VERSION}, whose notices are in the package"
        ));
    }
    match pe::imports(program) {
        None => why.push("the setup program's import table cannot be read".into()),
        Some(found) => why.extend(found.iter().filter(|n| pe::redistributable(n)).map(|n| {
            format!("the setup program needs {n}; build with -C target-feature=+crt-static")
        })),
    }
    Refused::unless_empty(why)?;

    let mut contents = Contents::default();
    let names = manifest.files.iter().map(|f| f.path.as_str());
    for name in names.chain([FLAT.manifest]) {
        let bytes = at(name, package.read(name))?;
        contents.0.insert(name.into(), bytes);
    }
    let plain = contents.bytes();
    if plain.len() as u64 > MOST {
        return Err(Refused::one("the package is too large for a setup file"));
    }
    let packed = miniz_oxide::deflate::compress_to_vec(&plain, 9);
    let mut out = program.to_vec();
    out.extend(MARK);
    out.extend((packed.len() as u64).to_le_bytes());
    out.extend((plain.len() as u64).to_le_bytes());
    out.extend(packed);
    // as the user's computer will read it: also what changed in the folder meanwhile is found here
    if open(&out)?.1 != manifest {
        return Err(Refused::one("the package changed while it was read"));
    }
    Ok((manifest.version()?, out))
}

/// Writes the setup file into a folder, never over another file, and returns its name and its SHA-256.
pub fn write(program: &[u8], package: &dyn Files, out: &mut dyn Files) -> Result<(String, String)> {
    let (version, bytes) = make(program, package)?;
    let name = format!("{}-{version}-setup.exe", product::ID);
    at(&name, out.create(&name, &bytes, true))?;
    Ok((name, sha256(&bytes)))
}

/// The package in a setup file, held against its own manifest.
pub fn open(file: &[u8]) -> Result<(Contents, Manifest)> {
    let damaged = || Refused::one("this setup file is damaged: download it again");
    let unpack = || {
        let rest = file.get(pe::end(file)?..)?;
        let header = rest.get(..HEADER)?;
        let number = |at: usize| Some(u64::from_le_bytes(header.get(at..at + 8)?.try_into().ok()?));
        let (packed, plain) = (number(MARK.len())?, number(MARK.len() + 8)?);
        if !header.starts_with(MARK) || plain > MOST {
            return None;
        }
        let packed = rest[HEADER..].get(..usize::try_from(packed).ok()?)?;
        let limit = plain as usize;
        let all = miniz_oxide::inflate::decompress_to_vec_with_limit(packed, limit).ok()?;
        Contents::read_all(&all).filter(|_| all.len() == limit)
    };
    let contents = unpack().ok_or_else(damaged)?;
    let manifest = check(&contents).map_err(|why| {
        let mut lines = damaged().0;
        lines.extend(why.0);
        Refused(lines)
    })?;
    Ok((contents, manifest))
}

/// How a run ended. The number is the exit code of the setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Done = 0,
    Failed = 1,
    /// The command line cannot be read, or the log cannot be written.
    Words = 2,
    /// The window was closed before anything was done.
    Cancelled = 3,
    /// Nothing was changed: a program of the installation runs.
    Running = 4,
    /// Nothing was changed: a newer version is installed.
    Newer = 5,
    /// There was nothing to uninstall.
    Nothing = 6,
    /// The setup file does not fit its own manifest.
    Damaged = 7,
}

pub const USAGE: &str = "\
Without a word it opens a window.
/quiet  no window: installs, upgrades or repairs
/uninstall  uninstalls
/dir FOLDER  the folder to install below, in place of your own for programs
/log FILE  adds what was done to a file";

/// The command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words {
    pub quiet: bool,
    pub uninstall: bool,
    pub dir: Option<String>,
    pub log: Option<String>,
}

impl Words {
    /// Each word once, large or small letters alike.
    pub fn read(words: &[String]) -> Result<Self> {
        let mut found = Self::default();
        let mut rest = words.iter();
        while let Some(word) = rest.next() {
            let twice = match word.to_ascii_lowercase().as_str() {
                "/quiet" => std::mem::replace(&mut found.quiet, true),
                "/uninstall" => std::mem::replace(&mut found.uninstall, true),
                name @ ("/dir" | "/log") => {
                    let value = rest
                        .next()
                        .filter(|v| !v.is_empty())
                        .ok_or_else(|| Refused::one(format!("{word}: a name has to follow")))?;
                    let place = if name == "/dir" {
                        &mut found.dir
                    } else {
                        &mut found.log
                    };
                    place.replace(value.clone()).is_some()
                }
                _ => return Err(Refused::one(format!("{word}: not a word of this setup"))),
            };
            if twice {
                return Err(Refused::one(format!("{word}: given twice")));
            }
        }
        Ok(found)
    }
}

/// The folder for programs to work in: the one that was named, else that of the installation Windows lists, else
/// the user's own.
pub fn programs(registry: &dyn Registry, known: &str, named: Option<&str>) -> Result<String> {
    if let Some(named) = named {
        return Ok(named.into());
    }
    let listed = at(APPS, registry.key(APPS))?.and_then(|key| match key.values.get(PLACE) {
        Some(Value::Text(place)) => {
            let (folder, name) = place.rsplit_once('\\')?;
            let ours = name.eq_ignore_ascii_case(product::ID);
            // a drive is a folder only with its backslash
            let end = if folder.ends_with(':') { "\\" } else { "" };
            ours.then(|| format!("{folder}{end}"))
        }
        _ => None,
    });
    Ok(listed.unwrap_or_else(|| known.into()))
}

/// What is installed, seen from this package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Nothing,
    Older(String),
    Same,
    Newer(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub found: Found,
    /// Where the files are, or will be.
    pub folder: String,
    /// What the user has beside the entries, or gets when nothing else is said.
    pub wants: Wants,
    /// No version is in use, but a run that was stopped has left something to finish or to uninstall.
    pub remains: bool,
}

pub fn look(user: &mut User, package: &Manifest) -> Result<Look> {
    let version = package.version()?;
    let found = match user.version()? {
        None => Found::Nothing,
        Some(now) => match Version::parse(&now)?.cmp(&version) {
            std::cmp::Ordering::Less => Found::Older(now),
            std::cmp::Ordering::Equal => Found::Same,
            std::cmp::Ordering::Greater => Found::Newer(now),
        },
    };
    let mut wants = user.has();
    let nothing = found == Found::Nothing;
    if nothing || !user.is_entered()? {
        // the first time, or a first time that was stopped
        wants.path = Some(true);
    }
    Ok(Look {
        remains: nothing && user.remains()?,
        found,
        folder: user.folders.base(),
        wants,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Installs, upgrades an older version, repairs the same one.
    Install,
    /// The same, and takes the place of a newer version too: the user said yes to that.
    Replace,
    Uninstall,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub end: End,
    /// What was done, or why not.
    pub lines: Vec<String>,
}

impl Report {
    pub fn of(end: End, why: Refused) -> Self {
        Self { end, lines: why.0 }
    }
}

/// One step, whole or not at all. A program of the installation that runs stops it before its first change.
pub fn act(user: &mut User, package: &Contents, step: Step, wants: Wants) -> Report {
    match try_act(user, package, step, wants) {
        Ok(report) => report,
        Err(mut why) => {
            if let Ok(Some(version)) = user.version() {
                why.0.push(format!("{version} is installed."));
            }
            Report::of(End::Failed, why)
        }
    }
}

fn try_act(user: &mut User, package: &Contents, step: Step, wants: Wants) -> Result<Report> {
    let running = user.running()?;
    if !running.is_empty() {
        return Ok(Report {
            end: End::Running,
            lines: running,
        });
    }
    if step == Step::Uninstall {
        let done = match user.uninstall() {
            Err(why) if why == Refused::one(NOTHING) => {
                return Ok(Report::of(End::Nothing, why));
            }
            done => done?,
        };
        let mut lines = vec![
            format!("{} is uninstalled.", product::NAME),
            format!(
                "Your settings are kept, in {} and in the registry in {}.",
                product::SETTINGS[0],
                product::SETTINGS[1]
            ),
        ];
        if done.before.is_none() {
            // also when the drive it was on is not there now
            lines.push(format!("No version was in use in {}.", user.folders.base()));
        }
        lines.extend(done.kept.iter().map(|kept| format!("left alone: {kept}")));
        return Ok(Report {
            end: End::Done,
            lines,
        });
    }
    let manifest = check(package)?;
    let version = manifest.version()?;
    let found = look(user, &manifest)?.found;
    let (done, first) = match (found, step) {
        (Found::Newer(now), Step::Install) => {
            return Ok(Report {
                end: End::Newer,
                lines: vec![format!("{now} is installed, {version} is older.")],
            });
        }
        (Found::Newer(now), _) => (
            user.put(package, How::Replace, wants)?,
            format!("{version} is in use now, in place of {now}."),
        ),
        (Found::Older(now), _) => (
            user.put(package, How::Upgrade, wants)?,
            format!("{now} is upgraded to {version}."),
        ),
        (Found::Same, _) => (
            user.repair(package, wants)?,
            format!("{version} is whole, and so are its entries."),
        ),
        (Found::Nothing, _) => (
            user.put(package, How::Install, wants)?,
            format!("{version} is installed in {}.", user.folders.base()),
        ),
    };
    let mut lines = vec![first];
    if user.has().path == Some(true) {
        lines.push("Programs that you start from now on find it in the PATH.".into());
    }
    lines.extend(done.kept.iter().map(|kept| format!("left alone: {kept}")));
    Ok(Report {
        end: End::Done,
        lines,
    })
}

/// The run without a window. Nobody can be asked, so a newer version stays.
pub fn quiet(user: &mut User, package: &Contents, uninstall: bool) -> Report {
    let step = if uninstall {
        Step::Uninstall
    } else {
        Step::Install
    };
    match check(package).and_then(|manifest| look(user, &manifest)) {
        Ok(look) => act(user, package, step, look.wants),
        Err(why) => Report::of(End::Failed, why),
    }
}

/// [`act`] in the user's folders.
pub fn act_in(
    folders: &Folders,
    registry: &mut dyn Registry,
    package: &Contents,
    step: Step,
    wants: Wants,
) -> Report {
    let make = step != Step::Uninstall;
    alone_in(folders, registry, make, |user| {
        act(user, package, step, wants)
    })
}

/// [`quiet`] in the user's folders.
pub fn quiet_in(
    folders: &Folders,
    registry: &mut dyn Registry,
    package: &Contents,
    uninstall: bool,
) -> Report {
    alone_in(folders, registry, !uninstall, |user| {
        quiet(user, package, uninstall)
    })
}

/// Two runs at once would take each other's half-written files for leftovers: the second one waits or ends.
fn alone_in(
    folders: &Folders,
    registry: &mut dyn Registry,
    make: bool,
    run: impl FnOnce(&mut User) -> Report,
) -> Report {
    with_user(folders, registry, make, |user| {
        match Alone::new(&user.folders) {
            Some(_alone) => run(user),
            None => Report {
                end: End::Running,
                lines: vec![format!(
                    "another setup is at work in {}: it has to end first",
                    user.folders.base()
                )],
            },
        }
    })
    .unwrap_or_else(|why| Report::of(End::Failed, why))
}

/// Opens the user's folders and does something with the installation in them. `make`: the folder for programs is
/// made when it is not there; else a missing one counts as empty, so that what is left of the entries can be seen and
/// removed. The registry is the caller's.
pub fn with_user<T>(
    folders: &Folders,
    registry: &mut dyn Registry,
    make: bool,
    run: impl FnOnce(&mut User) -> T,
) -> Result<T> {
    let open = |folder: &str| at(folder, Disk::open(Path::new(folder)));
    let mut there = Path::new(&folders.programs).exists();
    if make && !there {
        at(&folders.programs, std::fs::create_dir(&folders.programs))?;
        there = true;
    }
    let mut disk = if there {
        Some(open(&folders.programs)?.with_aside(std::env::temp_dir()))
    } else {
        None
    };
    let mut empty = Contents::default();
    let mut menu = open(&folders.menu)?;
    let mut desktop = open(&folders.desktop).ok();
    let shown = |disk: &Disk| at("a folder's name", disk.shown());
    let mut user = User {
        folders: Folders {
            programs: match &disk {
                Some(disk) => shown(disk)?,
                None => folders.programs.clone(),
            },
            menu: shown(&menu)?,
            desktop: desktop.as_ref().map(shown).transpose()?.unwrap_or_default(),
        },
        programs: match &mut disk {
            Some(disk) => disk,
            None => &mut empty,
        },
        menu: &mut menu,
        desktop: desktop.as_mut().map(|d| d as &mut dyn Files),
        registry,
        own: None,
    };
    Ok(run(&mut user))
}

#[cfg(test)]
mod tests;
