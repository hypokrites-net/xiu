//! The folders of this computer: whatever is mounted, NTFS or not. The empty path is the list of its disks.
use super::source::*;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// So many are told at a time.
const BATCH: usize = 500;

/// Where the paths of a place lie that is no disk of this computer, but is reached as its folders are.
pub(crate) type Map = Box<dyn FnMut(&[u8]) -> Done<PathBuf> + Send>;

#[derive(Default)]
pub(crate) struct Local {
    /// The file that is read now, and the one that is written, by the path that the explorer has for each: a map
    /// need not give one path the same words twice.
    open: [Option<(Vec<u8>, File)>; 2],
    /// None for the disks of this computer.
    map: Option<Map>,
}

/// A path of this computer from the bytes of the explorer.
pub(crate) fn native(path: &[u8]) -> Done<PathBuf> {
    #[cfg(windows)]
    {
        let text = std::str::from_utf8(path)
            .map_err(|_| Fault::other("Windows cannot have this name."))?;
        let drive = matches!(text.as_bytes(), [c, b':', b'/', ..] if c.is_ascii_alphabetic());
        if !drive || text.contains('\\') {
            return Err(Fault::new(Why::NotFound, "This is no folder on a drive."));
        }
        // A step such as `a:b` or `a.` would name something else than it shows.
        let odd = |step: &str| step.contains(':') || matches!(step, "." | "..");
        if text[3..].split('/').any(odd) {
            return Err(Fault::new(Why::NotFound, "This is no folder on a drive."));
        }
        let whole = text.replace('/', "\\");
        // Long paths, and names that the usual way would change, are taken as they are.
        Ok(PathBuf::from(format!(r"\\?\{whole}")))
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        if !path.starts_with(b"/") {
            return Err(Fault::new(Why::NotFound, "This is no whole path."));
        }
        Ok(PathBuf::from(std::ffi::OsStr::from_bytes(path)))
    }
}

/// The bytes of the explorer for a path of this computer.
pub(crate) fn bytes(path: &Path) -> Vec<u8> {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy().replace('\\', "/");
        text.strip_prefix("//?/").unwrap_or(&text).into()
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
}

fn name_of(name: &std::ffi::OsStr) -> Vec<u8> {
    #[cfg(windows)]
    return name.to_string_lossy().into_owned().into_bytes();
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        name.as_bytes().to_vec()
    }
}

fn entry(name: Vec<u8>, meta: &Metadata) -> Entry {
    let kind = meta.file_type();
    #[cfg(windows)]
    let (link, hidden, rights) = {
        use std::os::windows::fs::MetadataExt;
        const HIDDEN: u32 = 2;
        const REPARSE_POINT: u32 = 0x400;
        const OFFLINE_KINDS: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;
        let bits = meta.file_attributes();
        // A mounted folder is no symbolic link for Rust, and leads somewhere else all the same. A file that a
        // cloud keeps is one of these points, too, and leads nowhere.
        let point = bits & REPARSE_POINT != 0 && bits & OFFLINE_KINDS == 0;
        let link = kind.is_symlink() || (point && kind.is_dir());
        (link, bits & HIDDEN != 0, None)
    };
    #[cfg(not(windows))]
    let (link, hidden, rights) = {
        use std::os::unix::fs::PermissionsExt;
        let rights = meta.permissions().mode() & 0o7777;
        (kind.is_symlink(), name.starts_with(b"."), Some(rights))
    };
    let kind = match () {
        _ if link => Kind::Link,
        _ if kind.is_dir() => Kind::Folder,
        _ if kind.is_file() => Kind::File,
        _ => Kind::Other,
    };
    let time = meta.modified().ok().map(|time| {
        time.duration_since(std::time::UNIX_EPOCH)
            .map_or_else(|e| -(e.duration().as_secs() as i64), |d| d.as_secs() as i64)
    });
    Entry {
        name,
        kind,
        size: (kind == Kind::File).then_some(meta.len()),
        time,
        rights,
        hidden,
    }
}

impl Local {
    /// The folders that `map` leads to, and nothing beside them.
    pub(crate) fn through(map: Map) -> Self {
        Self {
            map: Some(map),
            ..Self::default()
        }
    }

    pub(crate) fn native(&mut self, path: &[u8]) -> Done<PathBuf> {
        match &mut self.map {
            Some(map) => map(path),
            None => native(path),
        }
    }

    /// Never follows a link, and never opens what is no file: reading a device or a pipe could wait for ever.
    fn file(&mut self, path: &[u8], write: bool) -> Done<&mut File> {
        let there = matches!(&self.open[usize::from(write)], Some((at, _)) if at == path);
        if !there {
            self.open[usize::from(write)] = None;
            let (name, path) = (path.to_vec(), self.native(path)?);
            let open = &mut self.open[usize::from(write)];
            let meta = fs::symlink_metadata(&path)?;
            if entry(Vec::new(), &meta).kind != Kind::File {
                return Err(Fault::other("It is no file."));
            }
            let mut how = OpenOptions::new();
            how.read(!write).write(write);
            // It can have become one since.
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
                if write {
                    how.custom_flags(OPEN_REPARSE_POINT);
                }
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                how.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let file = how.open(&path)?;
            *open = Some((name, file));
        }
        Ok(&mut self.open[usize::from(write)].as_mut().unwrap().1)
    }
}

/// Whether both lie on one disk, so that something moves by its name alone.
pub(crate) fn same_disk(one: &[u8], other: &[u8]) -> bool {
    #[cfg(windows)]
    {
        let drive = |path: &[u8]| path.first().map(u8::to_ascii_lowercase);
        drive(one) == drive(other)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let disk = |path: &[u8]| {
            fs::symlink_metadata(native(path).ok()?)
                .ok()
                .map(|m| m.dev())
        };
        disk(one).is_some_and(|d| Some(d) == disk(other))
    }
}

impl Source for Local {
    fn first(&mut self) -> Done<Vec<u8>> {
        Ok(match cfg!(windows) {
            true => Vec::new(),
            false => b"/".to_vec(),
        })
    }

    fn list(&mut self, path: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        if path.is_empty() && self.map.is_none() {
            each(disks());
            return Ok(());
        }
        let mut batch = Vec::new();
        for (seen, item) in fs::read_dir(self.native(path)?)?.enumerate() {
            // On both systems of the thing itself.
            if let Ok(item) = item
                && let Ok(meta) = item.metadata()
            {
                batch.push(entry(name_of(&item.file_name()), &meta));
            }
            // Also where nothing of it can be told, so that a list without an end hears that it is not wanted.
            if (seen + 1) % BATCH == 0 && !each(std::mem::take(&mut batch)) {
                return Ok(());
            }
        }
        each(batch);
        Ok(())
    }

    fn facts(&mut self, path: &[u8]) -> Done<Entry> {
        let name = split(path).map_or(path, |(_, name)| name).to_vec();
        let mut facts = entry(name, &fs::symlink_metadata(self.native(path)?)?);
        if split(path).is_none() {
            facts.kind = Kind::Folder;
        }
        Ok(facts)
    }

    fn read(&mut self, path: &[u8], at: u64, most: usize) -> Done<Vec<u8>> {
        let file = self.file(path, false)?;
        file.seek(SeekFrom::Start(at))?;
        let mut bytes = Vec::new();
        file.take(most.min(PIECE) as u64).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    fn make_file(&mut self, path: &[u8]) -> Done<()> {
        let (name, path) = (path.to_vec(), self.native(path)?);
        self.open[1] = None;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        self.open[1] = Some((name, file));
        Ok(())
    }

    fn write(&mut self, path: &[u8], at: u64, bytes: &[u8]) -> Done<()> {
        let file = self.file(path, true)?;
        file.seek(SeekFrom::Start(at))?;
        file.write_all(bytes)?;
        Ok(())
    }

    fn close(&mut self) -> Done<()> {
        self.open[0] = None;
        if let Some((_, file)) = self.open[1].take() {
            file.sync_data()?;
        }
        Ok(())
    }

    fn make_folder(&mut self, path: &[u8]) -> Done<()> {
        Ok(fs::create_dir(self.native(path)?)?)
    }

    fn rename(&mut self, from: &[u8], to: &[u8]) -> Done<()> {
        self.open = Default::default();
        let (from, to) = (self.native(from)?, self.native(to)?);
        Ok(rename(&from, &to)?)
    }

    fn delete(&mut self, path: &[u8], folder: bool) -> Done<()> {
        self.open = Default::default();
        let path = self.native(path)?;
        let meta = fs::symlink_metadata(&path)?;
        // A link to a folder is one for the system on Windows. Neither call goes through it.
        let dir = meta.is_dir() || (cfg!(windows) && is_folder_link(&meta));
        if folder != (entry(Vec::new(), &meta).kind == Kind::Folder) {
            return Err(Fault::other("It has changed meanwhile."));
        }
        match dir {
            true => fs::remove_dir(path)?,
            false => fs::remove_file(path)?,
        }
        Ok(())
    }

    fn recycle(&mut self, path: &[u8]) -> Done<()> {
        self.open = Default::default();
        if self.map.is_some() {
            let words = "There is no recycle bin here.";
            return Err(Fault::new(Why::Unsupported, words));
        }
        if split(path).is_none() {
            return Err(Fault::new(Why::Denied, "A whole disk stays where it is."));
        }
        recycle(&native(path)?)
    }

    fn room(&mut self, path: &[u8]) -> Option<u64> {
        room(&self.native(path).ok()?)
    }

    #[cfg(windows)]
    fn mark_foreign(&mut self, path: &[u8]) {
        self.open = Default::default();
        if let Ok(path) = self.native(path) {
            let mut mark = path.into_os_string();
            mark.push(":Zone.Identifier");
            // Disks without this way to mark a file have none.
            let _ = fs::write(mark, "[ZoneTransfer]\r\nZoneId=3\r\n");
        }
    }

    #[cfg(windows)]
    fn is_foreign(&mut self, path: &[u8]) -> bool {
        self.native(path).is_ok_and(|path| {
            let mut mark = path.into_os_string();
            mark.push(":Zone.Identifier");
            fs::metadata(mark).is_ok()
        })
    }
}

#[cfg(windows)]
fn is_folder_link(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x10 != 0
}

#[cfg(not(windows))]
fn is_folder_link(_: &Metadata) -> bool {
    false
}

#[cfg(windows)]
fn wide(path: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.encode_wide().chain([0]).collect()
}

/// The drives as folders, by their roots.
#[cfg(windows)]
fn disks() -> Vec<Entry> {
    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
    // SAFETY: takes nothing.
    let drives = unsafe { GetLogicalDrives() };
    let root = |at: u8| Entry {
        name: format!("{}:", char::from(b'A' + at)).into_bytes(),
        kind: Kind::Folder,
        size: None,
        time: None,
        rights: None,
        hidden: false,
    };
    (0..26)
        .filter(|at| drives & (1 << at) != 0)
        .map(root)
        .collect()
}

#[cfg(not(windows))]
fn disks() -> Vec<Entry> {
    Vec::new()
}

/// The roots of the drives, for the places at the side.
pub(crate) fn roots() -> Vec<Vec<u8>> {
    if cfg!(windows) {
        disks()
            .into_iter()
            .map(|d| [&d.name[..], b"/"].concat())
            .collect()
    } else {
        vec![b"/".to_vec()]
    }
}

#[cfg(windows)]
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let (from, to) = (wide(from.as_os_str()), wide(to.as_os_str()));
    // SAFETY: both names end in a zero. Without a flag it replaces nothing and copies nothing to another disk.
    match unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(target_os = "linux")]
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use rustix::io::Errno;
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // This file system cannot promise it, so it is asked before.
        Err(Errno::INVAL | Errno::NOSYS) => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(from, to)
        }
        done => Ok(done?),
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

#[cfg(windows)]
fn room(path: &Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    // The system asks for the last `\` where the folder is a share's.
    let mut folder = path.as_os_str().to_owned();
    if !path.to_string_lossy().ends_with('\\') {
        folder.push("\\");
    }
    let path = wide(&folder);
    let mut free = 0;
    // SAFETY: the name ends in a zero, and `free` is written by the call.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(target_os = "linux")]
fn room(path: &Path) -> Option<u64> {
    let facts = rustix::fs::statvfs(path).ok()?;
    facts.f_bavail.checked_mul(facts.f_frsize)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn room(_: &Path) -> Option<u64> {
    None
}

/// To the recycle bin. Where there is none, as on some drives, nothing is deleted.
#[cfg(all(windows, not(test)))]
fn recycle(path: &Path) -> Done<()> {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    let text = path.to_string_lossy();
    // The shell does not know the other way to write a path.
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned();
    let none = || {
        let words = "This has no place in the recycle bin, so nothing was deleted.";
        Err(Fault::new(Why::Unsupported, words))
    };
    // The shell reads `*` and `?` as patterns, cuts a dot or a space at the end, and deletes for good what is too long
    // for the bin or on a drive without one.
    let steps = |step: &str| step.ends_with(['.', ' ']);
    let root: Vec<u16> = text
        .chars()
        .take(3)
        .collect::<String>()
        .encode_utf16()
        .chain([0])
        .collect();
    // SAFETY: the root ends in a zero.
    let fixed = unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_FIXED;
    if !fixed || text.len() > 240 || text.contains(['*', '?']) || text.split('\\').any(steps) {
        return none();
    }
    let from: Vec<u16> = text.encode_utf16().chain([0, 0]).collect();
    // SAFETY: a structure of plain values; null is allowed in each of them.
    let mut order: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    order.wFunc = FO_DELETE;
    order.pFrom = from.as_ptr();
    // Windows itself asks before it deletes for good what does not fit into its bin.
    let quiet = FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT;
    order.fFlags = (FOF_ALLOWUNDO | FOF_WANTNUKEWARNING | quiet) as u16;
    // SAFETY: `from` ends in two zeros and lives through the call.
    let result = unsafe { SHFileOperationW(&mut order) };
    if result != 0 || order.fAnyOperationsAborted != 0 {
        return none();
    }
    Ok(())
}

/// The bin of the person's own folder, as desktops on Linux have it. A file on another disk is not copied there.
#[cfg(not(any(windows, test)))]
fn recycle(path: &Path) -> Done<()> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let home = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"));
    let bin = data
        .or(home)
        .ok_or_else(|| Fault::other("There is no recycle bin."))?;
    into_bin(path, &bin.join("Trash"))
}

/// No test touches the bin of who runs it.
#[cfg(test)]
fn recycle(path: &Path) -> Done<()> {
    let bin = path.parent().unwrap().join("Trash");
    into_bin(path, &bin)
}

/// As the rules for this folder say: what is known of the file first, then the file.
#[cfg(any(test, not(windows)))]
fn into_bin(path: &Path, bin: &Path) -> Done<()> {
    let (files, infos) = (bin.join("files"), bin.join("info"));
    fs::create_dir_all(&files)?;
    fs::create_dir_all(&infos)?;
    let name = name_of(path.file_name().unwrap_or_default());
    let mut encoded = String::new();
    for byte in bytes(path) {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded += &format!("%{byte:02X}");
        }
    }
    let now = xiu_core::stamp::now();
    let date = now.get(..19).unwrap_or("1970-01-01T00:00:00");
    for number in 1..1000 {
        let name = match number {
            1 => name.clone(),
            n => super::names::numbered(&name, n),
        };
        let info = infos.join(as_name(&[&name[..], b".trashinfo"].concat()));
        let made = OpenOptions::new().write(true).create_new(true).open(&info);
        let mut file = match made {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            made => made?,
        };
        let done = write!(file, "[Trash Info]\nPath={encoded}\nDeletionDate={date}\n")
            .and_then(|()| rename(path, &files.join(as_name(&name))));
        match done {
            Ok(()) => return Ok(()),
            Err(e) => {
                let _ = fs::remove_file(&info);
                match e.kind() {
                    std::io::ErrorKind::AlreadyExists => continue,
                    std::io::ErrorKind::CrossesDevices => {
                        let words =
                            "It is on another disk than the recycle bin, so nothing was deleted.";
                        return Err(Fault::new(Why::Unsupported, words));
                    }
                    _ => return Err(e.into()),
                }
            }
        }
    }
    Err(Fault::other("The recycle bin is full of this name."))
}

#[cfg(any(test, not(windows)))]
fn as_name(name: &[u8]) -> std::ffi::OsString {
    #[cfg(windows)]
    return String::from_utf8_lossy(name).into_owned().into();
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(name).to_owned()
    }
}

/// The home of who runs Xiu, and the desktop in it if it is there.
pub(crate) fn home() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    Some(PathBuf::from(home)).filter(|home| home.is_absolute())
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
