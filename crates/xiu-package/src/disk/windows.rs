//! `current` is a junction: a folder with a mount point, which needs no rights and no developer mode, as a
//! symbolic link does. Its target is absolute, and setting it again on the same folder is one change of NTFS.
//! Links to files need those rights, and nothing on Windows asks for one.

use std::ffi::c_void;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, ERROR_SHARING_VIOLATION, GENERIC_WRITE,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

pub fn runs(_: &Metadata) -> Option<bool> {
    None
}
pub fn mark(_: &File, _: bool) -> io::Result<()> {
    Ok(())
}
pub fn open_folder(_: &Path) -> io::Result<()> {
    Ok(())
}
/// NTFS writes the changes of its folders to its journal in their order.
pub fn sync(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Asks for the rights to write and to remove, and uses neither: a running program refuses the first, a file that
/// somebody opened without sharing its removal the second.
pub fn in_use(path: &Path) -> io::Result<bool> {
    let asked = patient(|| {
        OpenOptions::new()
            .access_mode(GENERIC_WRITE | DELETE)
            .open(path)
    });
    match asked {
        Ok(_) => Ok(false),
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => Ok(true),
        Err(e) => Err(e),
    }
}

/// Tries again for half a second: a virus scanner or the search index opens a new file for a moment, and neither it
/// nor its folder can be moved or removed while it does.
pub fn patient<T>(mut run: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    const BUSY: [u32; 3] = [
        ERROR_SHARING_VIOLATION,
        ERROR_ACCESS_DENIED,
        ERROR_DIR_NOT_EMPTY,
    ];
    for _ in 0..10 {
        match run() {
            Err(e) if e.raw_os_error().is_some_and(|c| BUSY.contains(&(c as u32))) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            done => return done,
        }
    }
    run()
}

/// Without the `\\?\` that `canonicalize` puts before a drive.
pub fn plain(path: &Path) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(rest) if rest.starts_with(r"UNC\") => format!(r"\{}", &rest[3..]).into(),
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.into(),
        _ => path.into(),
    }
}

pub fn target(root: &Path, link: &Path) -> Option<String> {
    super::below(&plain(root), &plain(&fs::read_link(link).ok()?))
}

pub fn link(root: &Path, _: &str, full: &Path, to: &str) -> io::Result<()> {
    fs::create_dir(full)?;
    point(full, &plain(&root.join(to))).inspect_err(|_| {
        // still the empty folder made above
        let _ = fs::remove_dir(full);
    })
}

pub fn switch(root: &Path, path: &str, full: &Path, to: &str) -> io::Result<()> {
    match fs::symlink_metadata(full) {
        Ok(data) if data.is_symlink() => point(full, &plain(&root.join(to))),
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(_) => {
            // a folder that is not a junction yet must not be seen under the real name
            let mut half = full.as_os_str().to_owned();
            half.push(".new");
            let half = PathBuf::from(half);
            if fs::symlink_metadata(&half).is_ok() {
                fs::remove_dir(&half)?;
            }
            link(root, path, &half, to)?;
            patient(|| fs::rename(&half, full))
        }
    }
}

pub fn remove_link(full: &Path) -> io::Result<()> {
    patient(|| fs::remove_dir(full))
}

/// Makes the folder a junction to `to`, or changes the junction it is.
fn point(folder: &Path, to: &Path) -> io::Result<()> {
    let shown: Vec<u16> = to
        .as_os_str()
        .encode_wide()
        .map(|c| if c == u16::from(b'/') { 92 } else { c })
        .collect();
    let real: Vec<u16> = r"\??\"
        .encode_utf16()
        .chain(shown.iter().copied())
        .collect();
    // the mount point's data: where both names lie in the text, then the names, each ended by a zero
    let bytes = |n: usize| {
        u16::try_from(n * 2).map_err(|_| io::Error::from(io::ErrorKind::InvalidFilename))
    };
    let places = [
        0,
        bytes(real.len())?,
        bytes(real.len() + 1)?,
        bytes(shown.len())?,
    ];
    let text: Vec<u16> = real
        .iter()
        .chain(&[0])
        .chain(&shown)
        .chain(&[0])
        .copied()
        .collect();
    let mut data = Vec::new();
    data.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    data.extend(bytes(places.len() + text.len())?.to_le_bytes());
    data.extend([0; 2]);
    data.extend(places.iter().chain(&text).flat_map(|w| w.to_le_bytes()));
    let size =
        u32::try_from(data.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidFilename))?;

    let file = OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(folder)?;
    let mut used = 0;
    // SAFETY: an open handle; the buffer lives through the call and holds `size` bytes; no output and no overlap.
    let done = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast::<c_void>(),
            size,
            std::ptr::null_mut(),
            0,
            &mut used,
            std::ptr::null_mut(),
        )
    };
    if done == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
