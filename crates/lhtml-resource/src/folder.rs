//! The walk below the provider's folder. Every component is opened relative to its parent's
//! handle, which the provider holds from the folder down, and never by a path from the top:
//! a folder renamed, replaced or turned into a link after it was opened cannot send a later
//! open elsewhere, because no later open walks through it by name again. A link met on the
//! way is not followed by the system: its target is read from its own handle, resolved as
//! text against the folder ([`resolve_link`]), and the walk starts again from the folder's
//! handle. On Unix the opens are `openat` with `O_NOFOLLOW`; on Windows they are
//! `NtCreateFile` with a `RootDirectory` and `FILE_OPEN_REPARSE_POINT` (the `nt` module, this
//! crate's only unsafe code).

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::{Component, Path};

use super::LocalFileProvider;

/// The most links one fetch follows.
pub(super) const MAX_LINKS: usize = 32;

pub(super) fn denied() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "a link out of the folder, or too many links",
    )
}

#[cfg(unix)]
fn not_found() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "not a file")
}

/// What opening one component found.
pub(super) enum Opened {
    /// A folder or a file, held open.
    Plain(File),
    /// A link (a symbolic link or, on Windows, a junction): its target as written.
    Link(std::path::PathBuf),
}

fn checked(_walked: &[OsString]) {}

impl LocalFileProvider {
    /// Opens a path that [`LocalFileProvider::path_for`] accepted (it starts with the folder's
    /// own spelling, every name checked) by walking its names below the folder's handle.
    pub(super) fn open_file(
        &self,
        path: &Path,
        mut open: impl FnMut(&File, &OsStr, bool) -> io::Result<Opened>,
    ) -> io::Result<File> {
        let mut names: Vec<_> = path
            .components()
            .skip(self.root_text.components().count())
            .map(|c| c.as_os_str().to_owned())
            .collect();
        let mut links = 0;
        'walk: loop {
            let mut current = self.directory.try_clone()?;
            for i in 0..names.len() {
                let last = i + 1 == names.len();
                match open(&current, &names[i], last)? {
                    Opened::Plain(file) => {
                        current = file;
                        checked(&names[..=i]);
                    }
                    Opened::Link(target) => {
                        links += 1;
                        if links > MAX_LINKS {
                            return Err(denied());
                        }
                        let mut resolved = resolve_link(&self.root_text, &names[..i], &target)?;
                        resolved.extend(names.drain(i + 1..));
                        names = resolved;
                        continue 'walk;
                    }
                }
            }
            return Ok(current);
        }
    }
}

/// A link's target as names below the folder, from its text alone. An absolute target must
/// start with the folder's own spelling; a relative one is taken from the link's folder
/// (`folder`, the names walked to it), where `..` steps up a name and may not step above the
/// folder (in-root `..` is followed on every system). Every name must be plain
/// ([`super::check_local_path`]'s rules). Nothing outside the folder is touched, so a link
/// out is refused whether or not its target exists.
pub(super) fn resolve_link(root_text: &Path, folder: &[OsString], target: &Path) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    let mut components = target.components();
    if target.is_absolute() {
        super::local_paths::check_plain(target).map_err(|_| denied())?;
        if !super::local_paths::starts_with_text(target, root_text) {
            return Err(denied());
        }
        for _ in root_text.components() {
            components.next();
        }
    } else {
        names.extend(folder.iter().cloned());
    }
    for component in components {
        match component {
            Component::Normal(name) => {
                super::local_paths::plain_name(name).map_err(|_| denied())?;
                names.push(name.to_owned());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                names.pop().ok_or_else(denied)?;
            }
            // `\x` (the drive's root) or `C:x` (a drive's current folder) in a relative target
            Component::RootDir | Component::Prefix(_) => return Err(denied()),
        }
    }
    Ok(names)
}

#[cfg(unix)]
pub(super) fn open_component(parent: &File, name: &OsStr, last: bool) -> io::Result<Opened> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, readlinkat, statat};
    use rustix::io::Errno;
    match readlinkat(parent, name, Vec::new()) {
        Ok(target) => {
            use std::os::unix::ffi::OsStringExt;
            return Ok(Opened::Link(OsString::from_vec(target.into_bytes()).into()));
        }
        // not a link
        Err(Errno::INVAL) => {}
        Err(e) => return Err(e.into()),
    }
    if last {
        // a FIFO or a device is not opened at all; one put in its place after this is opened
        // without blocking and refused by its type
        let stat = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(not_found());
        }
    }
    let mut flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    if !last {
        flags |= OFlags::DIRECTORY;
    }
    match openat(parent, name, flags, Mode::empty()) {
        Ok(fd) => Ok(Opened::Plain(fd.into())),
        // made a link since it was read
        Err(Errno::LOOP) => Err(denied()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(windows)]
pub(super) fn open_component(parent: &File, name: &OsStr, last: bool) -> io::Result<Opened> {
    use std::os::windows::fs::MetadataExt;
    let file = nt::open_below(parent, name, !last)?;
    if file.metadata()?.file_attributes() & nt::FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(Opened::Link(nt::link_target(&file)?));
    }
    Ok(Opened::Plain(file))
}

/// The folder itself, held for the provider's life: every walk starts at it.
pub(super) fn open_root(root: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_TRAVERSE | FILE_READ_ATTRIBUTES, every sharing (it refuses nobody), and
        // BACKUP_SEMANTICS, which CreateFile needs to open a folder
        File::options()
            .access_mode(0x20 | 0x80)
            .share_mode(7)
            .custom_flags(0x0200_0000)
            .open(root)
    }
    #[cfg(not(windows))]
    File::open(root)
}

/// Windows: `NtCreateFile` relative to a handle, and a link's target read from its handle.
/// Hand-written bindings to ntdll and kernel32 (no crate), each call's buffers owned here.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) mod nt {
    use std::ffi::{OsStr, OsString, c_void};
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::PathBuf;

    pub(super) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;
    const SYMLINK_FLAG_RELATIVE: u32 = 1;
    const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
    const MAXIMUM_REPARSE_DATA_BUFFER_SIZE: usize = 16 * 1024;

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *mut u16,
    }

    #[repr(C)]
    struct ObjectAttributes {
        length: u32,
        root_directory: *mut c_void,
        object_name: *mut UnicodeString,
        attributes: u32,
        security_descriptor: *mut c_void,
        security_quality_of_service: *mut c_void,
    }

    #[repr(C)]
    struct IoStatusBlock {
        status: usize,
        information: usize,
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtCreateFile(
            handle: *mut *mut c_void,
            desired_access: u32,
            object_attributes: *mut ObjectAttributes,
            io_status_block: *mut IoStatusBlock,
            allocation_size: *mut i64,
            file_attributes: u32,
            share_access: u32,
            create_disposition: u32,
            create_options: u32,
            ea_buffer: *mut c_void,
            ea_length: u32,
        ) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn DeviceIoControl(
            device: *mut c_void,
            io_control_code: u32,
            in_buffer: *const c_void,
            in_buffer_size: u32,
            out_buffer: *mut c_void,
            out_buffer_size: u32,
            bytes_returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }

    /// The access a component is opened with: a folder FILE_TRAVERSE, the file FILE_READ_DATA,
    /// both FILE_READ_ATTRIBUTES and SYNCHRONIZE.
    pub(crate) fn access(folder: bool) -> u32 {
        0x80 | 0x0010_0000 | if folder { 0x20 } else { 0x01 }
    }

    /// FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT | FILE_DIRECTORY_FILE or
    /// FILE_NON_DIRECTORY_FILE. No FILE_OPEN_FOR_BACKUP_INTENT: in a host holding the backup
    /// privilege it would read past a file's ACL.
    pub(crate) fn options(folder: bool) -> u32 {
        0x0020_0000 | 0x20 | if folder { 0x01 } else { 0x40 }
    }

    /// Opens `name`, one plain name, below `parent`'s handle: the name itself if it is a link,
    /// as a folder or as a file that is not one. Every sharing is allowed, so an editor saving
    /// by rename is never refused.
    pub(super) fn open_below(parent: &File, name: &OsStr, folder: bool) -> io::Result<File> {
        let mut wide: Vec<u16> = name.encode_wide().collect();
        let bytes =
            u16::try_from(wide.len() * 2).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name too long"))?;
        let mut object_name = UnicodeString {
            length: bytes,
            maximum_length: bytes,
            buffer: wide.as_mut_ptr(),
        };
        let mut attributes = ObjectAttributes {
            length: std::mem::size_of::<ObjectAttributes>() as u32,
            root_directory: parent.as_raw_handle(),
            object_name: &mut object_name,
            // OBJ_CASE_INSENSITIVE: names are found as CreateFile finds them
            attributes: 0x40,
            security_descriptor: std::ptr::null_mut(),
            security_quality_of_service: std::ptr::null_mut(),
        };
        let mut status_block = IoStatusBlock {
            status: 0,
            information: 0,
        };
        let mut handle: *mut c_void = std::ptr::null_mut();
        // SAFETY: every pointer is to a local that outlives the call; the name's buffer holds
        // `bytes` bytes; FILE_OPEN (1) creates nothing
        let status = unsafe {
            NtCreateFile(
                &mut handle,
                access(folder),
                &mut attributes,
                &mut status_block,
                std::ptr::null_mut(),
                0,
                7,
                1,
                options(folder),
                std::ptr::null_mut(),
                0,
            )
        };
        if status < 0 {
            return Err(match status as u32 {
                // STATUS_FILE_IS_A_DIRECTORY, STATUS_NOT_A_DIRECTORY: not what this walk opens
                0xC000_00BA | 0xC000_0103 => io::Error::new(io::ErrorKind::NotFound, "not a file"),
                // SAFETY: a plain conversion of a status code
                _ => match unsafe { RtlNtStatusToDosError(status) } {
                    // ERROR_CANT_RESOLVE_FILENAME: the parent became a link after it was
                    // opened, and the system would not follow it below the handle
                    1921 => super::denied(),
                    code => io::Error::from_raw_os_error(code as i32),
                },
            });
        }
        // SAFETY: NtCreateFile succeeded, so `handle` is a handle this process owns and nothing
        // else closes
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    /// A link's target as its reparse point writes it, read from the link's own handle: a
    /// junction's absolute folder, a symbolic link's absolute or relative path. Any other
    /// reparse point, and a target on another machine or a device, is refused.
    pub(super) fn link_target(link: &File) -> io::Result<PathBuf> {
        let mut buffer = vec![0u8; MAXIMUM_REPARSE_DATA_BUFFER_SIZE];
        let mut returned = 0u32;
        // SAFETY: the buffer is ours and its size is the size given; no overlapped I/O
        let ok = unsafe {
            DeviceIoControl(
                link.as_raw_handle(),
                FSCTL_GET_REPARSE_POINT,
                std::ptr::null(),
                0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(super::denied());
        }
        parse_link(&buffer[..(returned as usize).min(buffer.len())]).ok_or_else(super::denied)
    }

    /// REPARSE_DATA_BUFFER's two link forms: the substitute name, `\??\C:\...` when absolute.
    pub(super) fn parse_link(data: &[u8]) -> Option<PathBuf> {
        let u16_at = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
        let u32_at = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
        let (names, relative) = match u32_at(0)? {
            IO_REPARSE_TAG_MOUNT_POINT => (16, false),
            IO_REPARSE_TAG_SYMLINK => (20, u32_at(16)? & SYMLINK_FLAG_RELATIVE != 0),
            _ => return None,
        };
        let start = names + usize::from(u16_at(8)?);
        let raw = data.get(start..start + usize::from(u16_at(10)?))?;
        let wide: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        if relative {
            return Some(OsString::from_wide(&wide).into());
        }
        // `\??\` and a drive letter's root; anything else (`\??\UNC\`, a volume, a device) is
        // another machine or no drive at all
        let rest = wide.strip_prefix(&[0x5C, 0x3F, 0x3F, 0x5C][..])?;
        match rest {
            [letter, 0x3A, 0x5C, ..] if u8::try_from(*letter).is_ok_and(|l| l.is_ascii_alphabetic()) => {
                Some(OsString::from_wide(rest).into())
            }
            _ => None,
        }
    }
}
