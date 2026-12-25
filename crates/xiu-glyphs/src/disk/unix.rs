use std::{
    fs::{DirBuilder, File},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(super) fn create_cache_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(path)
}

pub(super) fn open_directory(path: &Path, leaf: bool) -> io::Result<File> {
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(path)?;
    let m = dir.metadata()?;
    let forbidden_mode = if leaf { 0o077 } else { 0o022 };
    if m.uid() != unsafe { libc::geteuid() } || m.mode() & forbidden_mode != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(dir)
}
pub(super) fn create_cache_file(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}
pub(super) fn open_file(path: &Path, writable: bool) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .write(writable)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o022 != 0
        || m.nlink() != 1
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}
