//! The real file system below one folder that the caller names. Writing is `create_new` only; every new file and
//! folder gets its mode here, whatever the umask is.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::files::{Files, Kind};

#[cfg(unix)]
#[path = "disk/unix.rs"]
mod os;
#[cfg(windows)]
#[path = "disk/windows.rs"]
mod os;

pub struct Disk {
    root: PathBuf,
    /// Where [`Files::set_aside`] puts a running program: a folder on the same drive.
    aside: Option<PathBuf>,
}

impl Disk {
    /// The folder has to be there: a root is chosen, never made.
    pub fn open(root: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Self { root, aside: None })
    }

    pub fn with_aside(mut self, folder: PathBuf) -> Self {
        self.aside = Some(folder);
        self
    }

    /// The root as it is written for people and in entries: on Windows without the verbatim prefix.
    pub fn shown(&self) -> io::Result<String> {
        let shown = os::plain(&self.root);
        let shown = shown.to_str().ok_or(io::ErrorKind::InvalidFilename)?;
        Ok(shown.to_owned())
    }

    /// The name of a file below the root, however it is written.
    pub fn name_of(&self, file: &Path) -> Option<String> {
        below(&self.root, &file.canonicalize().ok()?)
    }

    fn full(&self, path: &str) -> io::Result<PathBuf> {
        let mut full = self.root.clone();
        for part in path.split('/').filter(|_| !path.is_empty()) {
            let odd = part.is_empty() || part == "." || part == "..";
            if odd || (cfg!(windows) && part.contains(['\\', ':'])) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "not a name below the folder",
                ));
            }
            full.push(part);
        }
        Ok(full)
    }
}

/// `path` below `root`, its parts joined by `/`.
fn below(root: &Path, path: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> = path
        .strip_prefix(root)
        .ok()?
        .components()
        .map(|c| c.as_os_str().to_str())
        .collect();
    parts.map(|p| p.join("/"))
}

impl Files for Disk {
    fn kind(&self, path: &str) -> io::Result<Option<Kind>> {
        let full = self.full(path)?;
        let data = match fs::symlink_metadata(&full) {
            Ok(data) => data,
            Err(e)
                if [io::ErrorKind::NotFound, io::ErrorKind::NotADirectory].contains(&e.kind()) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        let kind = data.file_type();
        Ok(Some(if kind.is_symlink() {
            Kind::Link(os::target(&self.root, &full))
        } else if kind.is_dir() {
            Kind::Folder
        } else if kind.is_file() {
            Kind::File {
                len: data.len(),
                runs: os::runs(&data),
            }
        } else {
            Kind::Other
        }))
    }

    fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        let odd = |name| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{name:?} is not a plain name"),
            )
        };
        fs::read_dir(self.full(folder)?)?
            .map(|entry| entry?.file_name().into_string().map_err(odd))
            .collect()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let full = self.full(path)?;
        if !fs::symlink_metadata(&full)?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
        }
        fs::read(full)
    }

    fn create(&mut self, path: &str, bytes: &[u8], runs: bool) -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.full(path)?)?;
        file.write_all(bytes)?;
        os::mark(&file, runs)?;
        file.sync_all()
    }

    fn make_folder(&mut self, path: &str) -> io::Result<()> {
        let full = self.full(path)?;
        fs::create_dir(&full)?;
        os::open_folder(&full)
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        let to = self.full(to)?;
        if fs::symlink_metadata(&to).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let from = self.full(from)?;
        os::patient(|| fs::rename(&from, &to))
    }

    fn link(&mut self, path: &str, to: &str) -> io::Result<()> {
        self.full(to)?;
        os::link(&self.root, path, &self.full(path)?, to)
    }

    fn switch(&mut self, path: &str, to: &str) -> io::Result<()> {
        self.full(to)?;
        os::switch(&self.root, path, &self.full(path)?, to)
    }

    fn remove_file(&mut self, path: &str) -> io::Result<()> {
        let full = self.full(path)?;
        if !fs::symlink_metadata(&full)?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
        }
        os::patient(|| fs::remove_file(&full))
    }

    fn in_use(&self, path: &str) -> io::Result<bool> {
        os::in_use(&self.full(path)?)
    }

    fn set_aside(&mut self, path: &str) -> io::Result<String> {
        let folder = self.aside.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        let to = folder.join(format!(
            "{}-uninstalled-{}.exe",
            crate::product::ID,
            std::process::id()
        ));
        if fs::symlink_metadata(&to).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let from = self.full(path)?;
        os::patient(|| fs::rename(&from, &to))?;
        Ok(os::plain(&to).display().to_string())
    }

    fn remove_link(&mut self, path: &str) -> io::Result<()> {
        let full = self.full(path)?;
        if !fs::symlink_metadata(&full)?.is_symlink() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a link"));
        }
        os::remove_link(&full)
    }

    fn remove_folder(&mut self, path: &str) -> io::Result<()> {
        let full = self.full(path)?;
        if !fs::symlink_metadata(&full)?.is_dir() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a folder"));
        }
        os::patient(|| fs::remove_dir(&full))
    }

    fn sync_folder(&mut self, path: &str) -> io::Result<()> {
        os::sync(&self.full(path)?)
    }
}

#[cfg(test)]
pub(crate) mod tests;
