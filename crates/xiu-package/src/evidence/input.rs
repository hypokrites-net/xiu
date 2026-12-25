//! Evidence I/O uses held directories to keep path validation true through each read or write.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use crate::{Refused, Result};

fn unreadable() -> Refused {
    Refused::one("evidence input is unreadable, linked, or the wrong file type")
}

fn options() -> Result<OpenOptions> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW rejects links. O_NONBLOCK lets us reject FIFOs without waiting for a writer.
        options.custom_flags(0o400000 | 0o4000);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        // Hold ancestors without write or delete sharing so they cannot become reparse points.
        options
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ);
    }
    if !cfg!(any(
        windows,
        all(target_os = "linux", target_arch = "x86_64")
    )) {
        return Err(Refused::one(
            "evidence files are supported on Windows and Linux x86_64",
        ));
    }
    Ok(options)
}

fn metadata(file: &File) -> Result<Metadata> {
    let data = file.metadata().map_err(|_| unreadable())?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if data.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(unreadable());
        }
    }
    Ok(data)
}

fn ordinary(name: &OsStr) -> bool {
    // Win32 can reinterpret streams and trailing dots or spaces.
    let name = name.to_string_lossy();
    !name.contains(':') && !name.ends_with(['.', ' '])
}

pub(super) struct Folder {
    path: PathBuf,
    guards: Vec<File>,
}

impl Folder {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let mut parts = path.components().peekable();
        let mut root = PathBuf::new();
        if let Some(Component::Prefix(prefix)) = parts.peek().copied() {
            if !matches!(
                prefix.kind(),
                std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
            ) {
                return Err(unreadable());
            }
            root.push(prefix.as_os_str());
            parts.next();
            if !matches!(parts.peek(), Some(Component::RootDir)) {
                return Err(unreadable());
            }
        }
        if matches!(parts.peek(), Some(Component::RootDir)) {
            // Push onto the prefix without dropping the drive.
            root.push(parts.next().unwrap().as_os_str());
        } else {
            root.push(".");
        }
        let mut folder = Self {
            path: root,
            guards: Vec::new(),
        };
        folder.hold()?;
        for part in parts {
            match part {
                Component::CurDir => (),
                Component::Normal(name) if ordinary(name) => {
                    folder.path = folder.location().join(name);
                    folder.hold()?;
                }
                _ => return Err(unreadable()),
            }
        }
        Ok(folder)
    }

    fn hold(&mut self) -> Result<()> {
        let mut options = options()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_LIST_DIRECTORY;
            options.access_mode(FILE_LIST_DIRECTORY);
        }
        #[cfg(not(windows))]
        let _ = &mut options;
        let file = options.open(&self.path).map_err(|_| unreadable())?;
        if !metadata(&file)?.is_dir() {
            return Err(unreadable());
        }
        self.guards.push(file);
        Ok(())
    }

    fn location(&self) -> PathBuf {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            use std::os::fd::AsRawFd;
            // The kernel resolves this alias to our own open directory, even after a rename.
            Path::new(std::path::MAIN_SEPARATOR_STR)
                .join("proc/self/fd")
                .join(self.guards.last().unwrap().as_raw_fd().to_string())
        }
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        self.path.clone()
    }

    pub(super) fn read(&self, name: &OsStr, limit: usize) -> Result<Vec<u8>> {
        if !ordinary(name) {
            return Err(unreadable());
        }
        let file = options()?
            .open(self.location().join(name))
            .map_err(|_| unreadable())?;
        let data = metadata(&file)?;
        if !data.is_file() {
            return Err(unreadable());
        }
        let too_large = || Refused::one("evidence input exceeds its size limit");
        if data.len() > limit as u64 {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        if bytes.len() > limit {
            return Err(too_large());
        }
        Ok(bytes)
    }

    pub(super) fn records(&self, limit: usize) -> Result<Vec<OsString>> {
        let mut names = Vec::new();
        for (i, entry) in fs::read_dir(self.location())
            .map_err(|_| unreadable())?
            .enumerate()
        {
            if i == limit {
                return Err(Refused::one("too many entries in the evidence folder"));
            }
            let name = entry.map_err(|_| unreadable())?.file_name();
            if Path::new(&name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("evidence"))
            {
                names.push(name);
            }
        }
        Ok(names)
    }

    pub(super) fn create(&self, name: &str, bytes: &[u8], limit: usize) -> Result<()> {
        if bytes.len() > limit {
            return Err(Refused::one("evidence record exceeds its size limit"));
        }
        let mut file = options()?
            .write(true)
            .create_new(true)
            .open(self.location().join(name))
            .map_err(|_| {
                Refused::one("cannot create evidence record (an existing record is kept)")
            })?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| Refused::one("could not finish writing the evidence record"))
    }
}

pub(super) fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let parent = path.parent().ok_or_else(unreadable)?;
    let name = path.file_name().ok_or_else(unreadable)?;
    Folder::open(parent)?.read(name, limit)
}
