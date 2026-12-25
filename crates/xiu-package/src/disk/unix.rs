//! Links are symbolic and relative, so an installation keeps working when its root is moved or mounted elsewhere.

use std::fs::{self, File, Metadata, Permissions};
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};

pub fn runs(data: &Metadata) -> Option<bool> {
    Some(data.permissions().mode() & 0o100 != 0)
}

pub fn mark(file: &File, runs: bool) -> io::Result<()> {
    file.set_permissions(Permissions::from_mode(if runs { 0o755 } else { 0o644 }))
}

pub fn open_folder(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(0o755))
}

pub fn plain(path: &Path) -> PathBuf {
    path.into()
}

/// Nothing stands in the way for a moment only.
pub fn patient<T>(mut run: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    run()
}

pub fn in_use(_: &Path) -> io::Result<bool> {
    Ok(false)
}

/// The target below the root, worked out from the text alone.
pub fn target(root: &Path, link: &Path) -> Option<String> {
    let text = fs::read_link(link).ok()?;
    // an absolute text starts anew: its first part is the root
    let mut full = link.parent()?.to_path_buf();
    for part in text.components() {
        match part {
            Component::ParentDir => {
                full.pop();
            }
            Component::CurDir => {}
            part => full.push(part),
        }
    }
    super::below(root, &full)
}

fn text(path: &str, to: &str) -> String {
    format!("{}{to}", "../".repeat(path.matches('/').count()))
}

pub fn link(_: &Path, path: &str, full: &Path, to: &str) -> io::Result<()> {
    symlink(text(path, to), full)
}

/// A new link beside the old one, then the rename that takes its place.
pub fn switch(_: &Path, path: &str, full: &Path, to: &str) -> io::Result<()> {
    let half = PathBuf::from(crate::files::half_switch(
        full.to_str().ok_or(io::ErrorKind::InvalidInput)?,
    ));
    if fs::symlink_metadata(&half).is_ok_and(|d| d.is_symlink()) {
        fs::remove_file(&half)?;
    }
    symlink(text(path, to), &half)?;
    fs::rename(half, full)
}

pub fn remove_link(full: &Path) -> io::Result<()> {
    fs::remove_file(full)
}

pub fn sync(folder: &Path) -> io::Result<()> {
    File::open(folder)?.sync_all()
}
