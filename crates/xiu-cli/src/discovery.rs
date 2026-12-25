use std::io;
use xiu_command::session::OTHER_SESSION;
use xiu_command::{Rating, Status};

#[derive(Debug)]
pub struct Error {
    pub status: Status,
    pub reason: String,
    busy: bool,
}

impl Error {
    pub fn new(status: Status, reason: impl Into<String>) -> Self {
        Self {
            status,
            reason: reason.into(),
            busy: false,
        }
    }
    pub fn refused() -> Self {
        Self::because(
            "could not verify the Xiu window. Run xiu as the user who opened it, with the same rights",
        )
    }
    pub fn because(reason: impl Into<String>) -> Self {
        Self::new(Status::Refused, reason)
    }
    pub fn absent() -> Self {
        Self::new(Status::NoWindow, "no Xiu window answered")
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        #[cfg(windows)]
        if e.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32) {
            return Self {
                busy: true,
                ..Self::new(Status::NoWindow, "Xiu window is busy")
            };
        }
        match e.kind() {
            io::ErrorKind::PermissionDenied => Self::refused(),
            _ => Self::absent(),
        }
    }
}

pub fn pid(s: &str) -> Option<u32> {
    if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

pub fn address_id(address: &str, prefix: &str, suffix: &str) -> Option<u32> {
    let (number, nonce) = address
        .strip_prefix(prefix)?
        .strip_suffix(suffix)?
        .split_once('-')?;
    if nonce.len() != 16 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    pid(number)
}

/// What XIU_SOCKET holds when it is not a window's address here.
pub const BAD_SOCKET: &str =
    "XIU_SOCKET names no Xiu window of this login. Unset it, or choose a window with --window PID";

pub struct Peer {
    pub process: u32,
    pub same_user: bool,
    pub same_session: bool,
    pub expected_image: bool,
}

// Keep the checked stream open. A second open could reach a different server.
pub fn select<S>(
    window: Option<u32>,
    rating: Rating,
    inherited: Option<&str>,
    tab: Option<&str>,
    parse: impl Fn(&str) -> Option<u32>,
    list: impl FnOnce() -> io::Result<Vec<String>>,
    mut open: impl FnMut(&str) -> Result<(S, Peer), Error>,
) -> Result<(S, Option<u64>), Error> {
    let direct = inherited.filter(|_| window.is_none());
    let (addresses, tab) = if let Some(address) = direct {
        parse(address).ok_or_else(|| Error::because(BAD_SOCKET))?;
        let tab = tab
            .map(str::parse)
            .transpose()
            .map_err(|_| Error::new(Status::Usage, "invalid XIU_TAB"))?;
        (vec![address.to_owned()], tab)
    } else {
        (list()?, None)
    };

    let mut found = None;
    let mut ids = Vec::new();
    let mut busy = Vec::new();
    let mut failure = Error::absent();
    for address in addresses {
        let Some(id) = parse(&address) else { continue };
        if window.is_some_and(|w| id != w) {
            continue;
        }
        match open(&address) {
            Ok((stream, peer)) if peer.process == id && peer.same_user && peer.expected_image => {
                if rating != Rating::Query && !peer.same_session {
                    failure = Error::because(OTHER_SESSION);
                    continue;
                }
                ids.push(id);
                if found.is_none() {
                    found = Some(stream);
                }
            }
            // A busy pipe has no verified owner.
            Err(e) if e.busy => busy.push(id),
            Err(e) if e.status == Status::NoWindow => continue,
            Err(e) => failure = e,
            Ok(_) => failure = Error::refused(),
        }
    }
    if ids.len() > 1 {
        ids.sort_unstable();
        return Err(Error::new(
            Status::Usage,
            format!("choose --window PID from {ids:?}"),
        ));
    }
    if found.is_none() && !busy.is_empty() {
        busy.sort_unstable();
        return Err(Error::new(
            Status::NoWindow,
            format!("Xiu windows {busy:?} busy, try again"),
        ));
    }
    Ok((found.ok_or(failure)?, tab))
}

/// The address and the tab that this program inherited, unless they are the other system's: a WSL tab of a Windows
/// window has that window's pipe, and a Windows program started in WSL can have a Linux window's socket. Neither can
/// be reached from here, so a window is looked for as from any other terminal.
pub fn reachable(
    address: Option<String>,
    tab: Option<String>,
    foreign: impl Fn(&str) -> bool,
) -> (Option<String>, Option<String>) {
    if address.as_deref().is_some_and(foreign) {
        (None, None)
    } else {
        (address, tab)
    }
}

pub fn environment(name: &str) -> Result<Option<String>, Error> {
    std::env::var_os(name)
        .map(|s| {
            s.into_string()
                .map_err(|_| Error::because(format!("{name} is not valid text")))
        })
        .transpose()
}

/// $XDG_RUNTIME_DIR and what the address of every window in it begins with.
#[cfg(any(target_os = "linux", test))]
pub fn socket_prefix(runtime: Option<&str>) -> Result<(&str, String), Error> {
    let root = runtime.ok_or_else(|| {
        Error::new(
            Status::NoWindow,
            "XDG_RUNTIME_DIR is not set, so no Xiu window can be found. Run xiu in a login of \
             your own, not through su or sudo",
        )
    })?;
    if !root.starts_with('/') {
        return Err(Error::because("XDG_RUNTIME_DIR must begin with /"));
    }
    Ok((root, format!("{}/liminal-xiu/", root.trim_end_matches('/'))))
}
