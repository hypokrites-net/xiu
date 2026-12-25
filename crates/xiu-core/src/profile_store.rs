//! Where the native window keeps its session profiles and Root's keyboard layout, per OS
//! account: `profiles.txt`, a plain local file that holds no secret.
//! It lies in `LIMINAL_XIU_STATE` when that is set, else below the local application data on
//! Windows and in the XDG state folder on Linux.
//!
//! ```text
//! liminal-xiu profiles 1
//! layout = german
//! [profiles]
//! <the lines of Profiles::encode>
//! [end]
//! ```
//!
//! Header lines this version does not know survive a save. The last line shows that nothing was
//! cut off. A file that cannot be read whole is told once, stays as it is and blocks saving.
//!
//! A save holds a lock, reads the file again, writes a new one beside it, flushes that and puts
//! it in the old one's place. When another window changed the file since it was read, this
//! window's own edits are made again on what is there now ([`Profiles::replay`]).

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use crate::profiles::{Edits, Profiles};
use crate::state::{STATE_ENV, xdg_state_folder};
use xiu_term::layout::Layout;

/// The file, inside its folder.
pub const PROFILES_FILE: &str = "profiles.txt";

const MAX_BYTES: usize = 64 * 1024;
const TITLE: &str = "liminal-xiu profiles ";
const VERSION: &str = "1";
const ROWS: &str = "\n[profiles]\n";
const END: &str = "\n[end]";

/// What the store needs from a folder. The steps of a save come in the order given here.
pub trait ProfileFolder {
    /// The file as the user finds it.
    fn place(&self) -> String;
    /// Keeps other windows from saving until the guard goes.
    fn lock(&self) -> io::Result<Box<dyn Any>>;
    /// The whole file, or a little more than [`MAX_BYTES`] of a longer one; `None` without one.
    fn read(&self) -> io::Result<Option<Vec<u8>>>;
    /// An empty file beside the kept one, gone again unless it replaces that.
    fn create(&self) -> io::Result<Box<dyn NewFile>>;
}

pub trait NewFile {
    fn write(&mut self, text: &[u8]) -> io::Result<()>;
    fn flush(&mut self) -> io::Result<()>;
    fn replace(self: Box<Self>) -> io::Result<()>;
}

/// Why a file cannot be used, nor written over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    Incomplete,
    Damaged,
    TooLarge,
    Newer,
}

impl Fault {
    fn notice(self, place: &str) -> String {
        let what = match self {
            Fault::Incomplete => "is incomplete",
            Fault::Damaged => "cannot be read as profiles",
            Fault::TooLarge => "is too large",
            Fault::Newer => "was written by a newer Xiu",
        };
        format!(
            "{place} {what}. It stays as it is, and profile and keyboard layout changes last \
             until this window closes. Repair or remove it to keep them again."
        )
    }
}

/// A file read whole.
struct Kept {
    profiles: Profiles,
    layout: Layout,
    /// The lines before the profiles as they stand, without the first.
    header: Vec<String>,
    /// The layout has a name this version does not know.
    strange_layout: bool,
}

fn layout_line(line: &str) -> Option<&str> {
    let (key, value) = line.split_once('=')?;
    (key.trim() == "layout").then(|| value.trim())
}

impl Kept {
    fn parse(bytes: &[u8]) -> Result<Self, Fault> {
        if bytes.len() > MAX_BYTES {
            return Err(Fault::TooLarge);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| Fault::Damaged)?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        // An editor may have changed the line ends. No value contains one.
        let text = text.replace("\r\n", "\n");
        if TITLE.starts_with(&text) {
            return Err(Fault::Incomplete);
        }
        let (first, _) = text.split_once('\n').unwrap_or((&text, ""));
        match first.strip_prefix(TITLE).map(str::trim_end) {
            Some(VERSION) => {}
            Some("") => return Err(Fault::Incomplete),
            Some(v) if v.bytes().all(|b| b.is_ascii_digit() || b == b'.') => {
                return Err(Fault::Newer);
            }
            _ => return Err(Fault::Damaged),
        }
        let body = text
            .trim_end_matches('\n')
            .strip_suffix(END)
            .ok_or(Fault::Incomplete)?;
        let (header, rows) = body.split_once(ROWS).ok_or(Fault::Damaged)?;
        let mut kept = Kept {
            profiles: Profiles::default(),
            layout: Layout::System,
            header: header.split('\n').skip(1).map(str::to_owned).collect(),
            strange_layout: false,
        };
        let mut layouts = 0;
        for line in &kept.header {
            let text = line.trim();
            if text.is_empty() || text.starts_with('#') {
                continue;
            }
            if !text.contains('=') || text.contains('\0') {
                return Err(Fault::Damaged);
            }
            if let Some(name) = layout_line(line) {
                layouts += 1;
                kept.layout = Layout::parse(name).unwrap_or_else(|| {
                    kept.strange_layout = true;
                    Layout::System
                });
            }
        }
        if layouts > 1 {
            return Err(Fault::Damaged);
        }
        if Profiles::newer(rows) {
            return Err(Fault::Newer);
        }
        kept.profiles = Profiles::decode(rows).ok_or(Fault::Damaged)?;
        Ok(kept)
    }
}

/// The file's text. `layout` is `None` where the header's own line stays.
fn text_of(header: &[String], layout: Option<Layout>, profiles: &Profiles) -> String {
    let mut text = format!("{TITLE}{VERSION}");
    let mut layout = layout.map(|l| format!("\nlayout = {}", l.name()));
    for line in header {
        if layout_line(line).is_some()
            && let Some(new) = layout.take()
        {
            text.push_str(&new);
        } else {
            text.push('\n');
            text.push_str(line);
        }
    }
    text.push_str(&layout.unwrap_or_default());
    text.push_str(ROWS);
    text.push_str(&profiles.encode());
    text.push_str(END);
    text.push('\n');
    text
}

enum Stop {
    Fault(Fault),
    Io(io::Error),
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Stop::Io(e)
    }
}

impl From<Fault> for Stop {
    fn from(fault: Fault) -> Self {
        Stop::Fault(fault)
    }
}

/// One window's view of the kept file.
pub struct ProfileStore {
    folder: Box<dyn ProfileFolder>,
    /// What the file held when it was last read or written here.
    base: (Profiles, Layout),
    /// What this window changed since and has not kept yet.
    edits: Edits,
    layout: Option<Layout>,
    told: Option<Fault>,
    notice: Option<String>,
}

impl Default for ProfileStore {
    /// In memory: nothing outlives the window.
    fn default() -> Self {
        Self::new(MemoryFolder::default())
    }
}

impl ProfileStore {
    pub fn new(folder: impl ProfileFolder + 'static) -> Self {
        Self {
            folder: Box::new(folder),
            base: Default::default(),
            edits: Edits::default(),
            layout: None,
            told: None,
            notice: None,
        }
    }

    /// The store of this OS account (`env` looks an environment variable up).
    pub fn of_account(env: impl Fn(&str) -> Option<OsString>) -> Self {
        match profiles_folder(env) {
            Some(folder) => Self::new(DiskFolder { folder }),
            None => Self::new(Nowhere),
        }
    }

    /// What there is to tell the user, once.
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    fn read(&self) -> Result<Option<Kept>, Stop> {
        Ok(match self.folder.read()? {
            Some(bytes) => Some(Kept::parse(&bytes)?),
            None => None,
        })
    }

    /// The profiles and Root's layout as kept; `None` where the built-in ones stand.
    pub fn load(&mut self) -> Option<(Profiles, Layout)> {
        let place = self.folder.place();
        match self.read() {
            Ok(None) => None,
            Ok(Some(kept)) => {
                if kept.strange_layout {
                    self.notice = Some(format!("Ignored the keyboard layout in {place}"));
                }
                self.base = (kept.profiles, kept.layout);
                Some(self.base.clone())
            }
            Err(Stop::Fault(fault)) => {
                self.told = Some(fault);
                self.notice = Some(fault.notice(&place));
                None
            }
            Err(Stop::Io(e)) => {
                self.notice = Some(format!(
                    "{place} could not be read ({e}). Using the built-in profiles."
                ));
                None
            }
        }
    }

    /// Keeps the window's profiles `now`, of which `change` is the latest edit, and a layout
    /// newly chosen. Returns the collection to go on with when another window's edits are in it.
    pub fn keep(
        &mut self,
        now: &Profiles,
        change: Option<Profiles>,
        layout: Option<Layout>,
    ) -> Option<Profiles> {
        if let Some(mut change) = change {
            self.edits.append(change.take_edits());
        }
        self.layout = layout.or(self.layout);
        match self.save(now) {
            Ok((merged, unfit)) => {
                self.edits = Edits::default();
                self.layout = None;
                self.told = None;
                if !unfit.is_empty() {
                    let more = match unfit.len().saturating_sub(8) {
                        0 => String::new(),
                        n => format!(" and {n} more"),
                    };
                    self.notice = Some(format!(
                        "The kept profiles were changed outside this window first. \
                         Not applied from here: {}{more}.",
                        unfit[..unfit.len().min(8)].join(", ")
                    ));
                }
                merged
            }
            Err(Stop::Fault(fault)) => {
                if self.told.replace(fault) != Some(fault) {
                    self.notice = Some(fault.notice(&self.folder.place()));
                }
                None
            }
            Err(Stop::Io(e)) => {
                log::warn!("the profiles could not be kept: {e}");
                self.notice = Some(format!(
                    "Could not save the profiles and the keyboard layout ({e}). \
                     The next change tries again."
                ));
                None
            }
        }
    }

    /// Nothing of this window's state changes unless the whole save is done.
    fn save(&mut self, now: &Profiles) -> Result<(Option<Profiles>, Vec<String>), Stop> {
        let _lock = self.folder.lock()?;
        let kept = self.read()?;
        let mut unfit = Vec::new();
        let mut merged = None;
        let mut layout = self.layout;
        let text = match &kept {
            None => text_of(&[], Some(layout.unwrap_or(self.base.1)), now),
            Some(kept) => {
                if kept.profiles != self.base.0 {
                    let mut theirs = kept.profiles.clone();
                    unfit = theirs.replay(&self.edits);
                    merged = Some(theirs);
                }
                if let Some(wanted) = layout
                    && kept.layout != self.base.1
                    && kept.layout != wanted
                {
                    unfit.push(format!("keyboard layout {}", wanted.name()));
                    layout = None;
                }
                text_of(&kept.header, layout, merged.as_ref().unwrap_or(now))
            }
        };
        let base = (
            merged.as_ref().unwrap_or(now).clone(),
            layout.unwrap_or(kept.as_ref().map_or(self.base.1, |k| k.layout)),
        );
        let same = kept.is_some_and(|k| {
            k.profiles == base.0 && k.layout == base.1 && !(k.strange_layout && layout.is_some())
        });
        if !same {
            if text.len() > MAX_BYTES {
                return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
            }
            let mut new = self.folder.create()?;
            new.write(text.as_bytes())?;
            new.flush()?;
            new.replace()?;
        }
        self.base = base;
        Ok((merged, unfit))
    }
}

/// The folder of [`PROFILES_FILE`], or `None` when the environment names none.
pub fn profiles_folder(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(folder) = env(STATE_ENV).filter(|v| !v.is_empty()) {
        return Some(folder.into());
    }
    if cfg!(windows) {
        return env("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .map(|p| p.join("Liminal").join("Xiu"));
    }
    xdg_state_folder(&env)
}

struct DiskFolder {
    folder: PathBuf,
}

/// Only its owner reads it on Linux. On Windows it inherits the rights of the user's folder.
fn private(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

impl ProfileFolder for DiskFolder {
    fn place(&self) -> String {
        self.folder.join(PROFILES_FILE).display().to_string()
    }

    fn lock(&self) -> io::Result<Box<dyn Any>> {
        let mut folders = fs::DirBuilder::new();
        folders.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            folders.mode(0o700);
        }
        folders.create(&self.folder)?;
        let file = private(OpenOptions::new().write(true).create(true).truncate(false))
            .open(self.folder.join("profiles.lock"))?;
        // Another window holds it for one small write.
        for _ in 0..40 {
            match file.try_lock() {
                Ok(()) => return Ok(Box::new(file)),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
                Err(TryLockError::Error(e)) => {
                    log::warn!("no locks in the profiles' folder: {e}");
                    return Ok(Box::new(file));
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "another window is saving",
        ))
    }

    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let path = self.folder.join(PROFILES_FILE);
        match fs::metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            // Opening a pipe would wait for its other end.
            Ok(found) if !found.is_file() => {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
            }
            other => other?,
        };
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn create(&self) -> io::Result<Box<dyn NewFile>> {
        let kept = self.folder.join(PROFILES_FILE);
        let path = self.folder.join("profiles.txt.new");
        // What a run that ended half way left there. The lock is ours.
        match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let file = private(OpenOptions::new().write(true).create_new(true)).open(&path)?;
        Ok(Box::new(DiskFile {
            file: Some(file),
            path,
            kept,
        }))
    }
}

struct DiskFile {
    /// `None` once it is in its place.
    file: Option<File>,
    path: PathBuf,
    kept: PathBuf,
}

impl NewFile for DiskFile {
    fn write(&mut self, text: &[u8]) -> io::Result<()> {
        self.file.as_mut().unwrap().write_all(text)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().unwrap().sync_all()
    }

    fn replace(mut self: Box<Self>) -> io::Result<()> {
        fs::rename(&self.path, &self.kept)?;
        self.file = None;
        Ok(())
    }
}

impl Drop for DiskFile {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// The environment names no folder. The window still works; the first change says so.
struct Nowhere;

impl ProfileFolder for Nowhere {
    fn place(&self) -> String {
        PROFILES_FILE.into()
    }
    fn lock(&self) -> io::Result<Box<dyn Any>> {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "this account has no state folder",
        ))
    }
    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        Ok(None)
    }
    fn create(&self) -> io::Result<Box<dyn NewFile>> {
        Err(io::ErrorKind::NotFound.into())
    }
}

/// A step that can fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Lock,
    Read,
    Create,
    Write,
    Flush,
    Replace,
}

#[derive(Default)]
struct Memory {
    file: RefCell<Option<Vec<u8>>>,
    fails: Cell<Option<(Step, io::ErrorKind)>>,
    saves: Cell<usize>,
}

/// A folder in memory, shared by its clones as two windows share one on disk. Tests use it and
/// let one of its steps fail.
#[derive(Clone, Default)]
pub struct MemoryFolder(Rc<Memory>);

impl MemoryFolder {
    pub fn file(&self) -> Option<Vec<u8>> {
        self.0.file.borrow().clone()
    }

    pub fn set_file(&self, bytes: Option<&[u8]>) {
        *self.0.file.borrow_mut() = bytes.map(<[u8]>::to_vec);
    }

    pub fn fail(&self, step: Option<(Step, io::ErrorKind)>) {
        self.0.fails.set(step);
    }

    /// How often the file was replaced.
    pub fn saves(&self) -> usize {
        self.0.saves.get()
    }

    fn step(&self, step: Step) -> io::Result<()> {
        match self.0.fails.get() {
            Some((at, kind)) if at == step => Err(kind.into()),
            _ => Ok(()),
        }
    }
}

impl ProfileFolder for MemoryFolder {
    fn place(&self) -> String {
        PROFILES_FILE.into()
    }

    fn lock(&self) -> io::Result<Box<dyn Any>> {
        self.step(Step::Lock)?;
        Ok(Box::new(()))
    }

    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        self.step(Step::Read)?;
        Ok(self.file())
    }

    fn create(&self) -> io::Result<Box<dyn NewFile>> {
        self.step(Step::Create)?;
        Ok(Box::new(MemoryFile {
            folder: self.clone(),
            text: Vec::new(),
            flushed: false,
        }))
    }
}

struct MemoryFile {
    folder: MemoryFolder,
    text: Vec<u8>,
    flushed: bool,
}

impl NewFile for MemoryFile {
    fn write(&mut self, text: &[u8]) -> io::Result<()> {
        self.folder.step(Step::Write)?;
        self.text.extend_from_slice(text);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.folder.step(Step::Flush)?;
        self.flushed = true;
        Ok(())
    }

    fn replace(self: Box<Self>) -> io::Result<()> {
        self.folder.step(Step::Replace)?;
        // What was not flushed may be lost with the power.
        let len = if self.flushed { self.text.len() } else { 0 };
        self.folder.set_file(Some(&self.text[..len]));
        self.folder.0.saves.set(self.folder.saves() + 1);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
