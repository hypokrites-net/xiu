use crate::discovery::{
    BAD_SOCKET, Error, Peer, address_id, environment, reachable, select, socket_prefix,
};
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use xiu_command::session::{private_dir, private_socket, proc_file, same_session};

fn private(path: &Path, uid: u32) -> Result<File, Error> {
    let shared = || {
        Error::because(
            "XDG_RUNTIME_DIR and the folder liminal-xiu in it must be yours and closed to others \
             (mode 700). Run xiu as the user who opened the window, without su or sudo",
        )
    };
    let before = fs::symlink_metadata(path)?;
    if !private_dir(uid, before.uid(), before.mode(), before.is_dir()) {
        return Err(shared());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if (meta.dev(), meta.ino()) != (before.dev(), before.ino())
        || !private_dir(uid, meta.uid(), meta.mode(), meta.is_dir())
    {
        return Err(shared());
    }
    Ok(file)
}

fn under(dir: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}

/// A Windows window's address.
pub fn foreign(address: &str) -> bool {
    address.starts_with(r"\\.\pipe\")
}

pub fn connect(
    window: Option<u32>,
    rating: xiu_command::Rating,
) -> Result<(UnixStream, Option<u64>), Error> {
    let runtime = environment("XDG_RUNTIME_DIR")?;
    let (runtime, prefix) = socket_prefix(runtime.as_deref())?;
    let root = Path::new(runtime);
    let parse = |name: &str| address_id(name, &prefix, ".sock");
    let (inherited, tab) = reachable(environment("XIU_SOCKET")?, environment("XIU_TAB")?, foreign);
    if window.is_none() && inherited.as_deref().is_some_and(|s| parse(s).is_none()) {
        return Err(Error::because(BAD_SOCKET));
    }
    // SAFETY: geteuid takes no arguments.
    let uid = unsafe { libc::geteuid() };
    // Pin both directories, including for long XDG paths exceeding sun_path.
    let base = private(root, uid)?;
    let dir = private(&under(&base).join("liminal-xiu"), uid)?;
    let pinned = under(&dir);
    select(
        window,
        rating,
        inherited.as_deref(),
        tab.as_deref(),
        parse,
        || {
            fs::read_dir(&pinned)?
                .map(|entry| Ok(format!("{prefix}{}", entry?.file_name().to_string_lossy())))
                .collect()
        },
        |name| open(&pinned.join(&name[prefix.len()..]), uid),
    )
}

fn open(path: &Path, uid: u32) -> Result<(UnixStream, Peer), Error> {
    let meta = fs::symlink_metadata(path)?;
    if !private_socket(uid, meta.uid(), meta.mode(), meta.file_type().is_socket()) {
        return Err(Error::because(
            "others can use this Xiu window's socket. Close the window and open it again",
        ));
    }
    let stream = UnixStream::connect(path)?;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: live descriptor and an aligned ucred with its exact byte count.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    if rc != 0 || len as usize != size_of::<libc::ucred>() || cred.pid <= 0 {
        return Err(Error::refused());
    }
    let process = cred.pid as u32;
    Ok((
        stream,
        Peer {
            process,
            same_user: cred.uid == uid,
            same_session: same_session(uid, process, std::process::id(), proc_file),
            expected_image: true,
        },
    ))
}

pub fn size() -> Option<(u16, u16)> {
    let mut size = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    for fd in [libc::STDOUT_FILENO, libc::STDIN_FILENO] {
        // SAFETY: TIOCGWINSZ writes one winsize on success.
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut size) } == 0 {
            return Some((size.ws_col, size.ws_row));
        }
    }
    None
}
