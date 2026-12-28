//! The shares of other computers, as the system itself has them. Nothing here speaks to another computer by a way
//! of its own: on Windows the system's paths and its own list of connections are used, on Linux what is mounted
//! already, by the kernel or by the desktop's service for it. Nobody's name or password is read or handed on here.
//! Each call can take as long as the other computer lets it: call from a thread that may wait.

use crate::session_url::{is_computer, is_share_step};
use std::io;
use std::path::PathBuf;

/// So many are told. No account has more connections, and a computer that names more is not believed.
const MOST: usize = 1000;

/// A share that this computer has now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connected {
    pub computer: String,
    pub share: String,
    /// Where it is among the folders of this computer. Windows needs none: its paths name the share itself.
    pub folder: Option<PathBuf>,
}

impl Connected {
    /// As somebody would type it.
    pub fn address(&self) -> String {
        format!("smb://{}/{}", self.computer.to_lowercase(), self.share)
    }
}

/// The computer and the share of `\\computer\share`, or of `//computer/share`. None for what names more or less
/// than that, or something that no address can name.
pub fn named(remote: &str) -> Option<(String, String)> {
    let plain = remote.replace('\\', "/");
    let (computer, share) = plain.strip_prefix("//")?.split_once('/')?;
    let share = share.strip_suffix('/').unwrap_or(share);
    (is_computer(computer) && is_share_step(share)).then(|| (computer.to_owned(), share.to_owned()))
}

/// The path with which Windows itself reaches a share. Nothing in it is read as a pattern or shortened.
pub fn unc(computer: &str, share: &str) -> PathBuf {
    PathBuf::from(format!(r"\\?\UNC\{computer}\{share}"))
}

/// The shares in the text of `/proc/self/mounts` that the kernel has mounted.
pub fn mounted(text: &str) -> Vec<Connected> {
    let one = |line: &str| {
        let mut parts = line.split(' ');
        let (from, at, kind) = (parts.next()?, parts.next()?, parts.next()?);
        if !matches!(kind, "cifs" | "smb3") {
            return None;
        }
        let (computer, share) = named(&crate::found::unescaped(from))?;
        let folder = crate::found::unescaped(at);
        folder.starts_with('/').then(|| Connected {
            computer,
            share,
            folder: Some(PathBuf::from(folder)),
        })
    };
    text.lines().filter_map(one).take(MOST).collect()
}

/// The computer and the share in the name that the desktop's service gives the folder of a share:
/// `smb-share:domain=home,server=box,share=films,user=ada`.
pub fn of_service(name: &str) -> Option<(String, String)> {
    let parts = name.strip_prefix("smb-share:")?;
    let part = |key: &str| {
        let value = parts
            .split(',')
            .find_map(|part| part.strip_prefix(key)?.strip_prefix('='))?;
        let mut out = Vec::new();
        let mut rest = value.as_bytes();
        while let Some((byte, more)) = rest.split_first() {
            let number = (*byte == b'%')
                .then(|| std::str::from_utf8(more.get(..2)?).ok())
                .flatten()
                .and_then(|digits| u8::from_str_radix(digits, 16).ok());
            out.push(number.unwrap_or(*byte));
            rest = &more[if number.is_some() { 2 } else { 0 }..];
        }
        String::from_utf8(out).ok()
    };
    named(&format!("//{}/{}", part("server")?, part("share")?))
}

/// The shares that this computer has now, without asking any other computer.
pub fn connected() -> Vec<Connected> {
    system::connected()
}

/// The addresses of [`connected`], each once.
pub fn connected_addresses() -> Vec<String> {
    let mut all: Vec<String> = connected().iter().map(Connected::address).collect();
    all.sort();
    all.dedup();
    all
}

/// The names of the shares of a computer, where the system tells them. On Linux those that are connected.
pub fn of(computer: &str) -> io::Result<Vec<String>> {
    if !is_computer(computer) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut all = system::of(computer)?;
    all.retain(|share| is_share_step(share));
    all.sort_by_key(|share| share.to_lowercase());
    all.dedup_by_key(|share| share.to_lowercase());
    all.truncate(MOST);
    Ok(all)
}

/// The folder of this computer's own file system as which a share is reached. `NotConnected` where the system has
/// none for it and Xiu would have to connect by itself, which it does not.
pub fn folder(computer: &str, share: &str) -> io::Result<PathBuf> {
    if !is_computer(computer) || !is_share_step(share) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    system::folder(computer, share)
}

/// Lets the system connect to a share and, where it has to, ask in its own window who somebody is. It waits until
/// that window is answered. `Unsupported` where the system has no such window.
pub fn sign_in(computer: &str, share: &str) -> io::Result<()> {
    if !is_computer(computer) || !is_share_step(share) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    system::sign_in(computer, share)
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::NetworkManagement::WNet::{
        NETRESOURCEW, WNetAddConnection2W, WNetCloseEnum, WNetEnumResourceW, WNetOpenEnumW,
    };

    // The numbers of the system's own header: what is connected, the whole network, disks, a computer that holds
    // shares, and that the system may ask in a window of its own.
    const CONNECTED: u32 = 1;
    const WHOLE_NET: u32 = 2;
    const DISK: u32 = 1;
    const SERVER: u32 = 2;
    const CONTAINER: u32 = 2;
    const INTERACTIVE: u32 = 8;
    /// The list has ended.
    const NO_MORE: u32 = 259;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// The remote names of a list of the system: of what is connected, or of what `of` holds.
    fn listed(scope: u32, of: Option<&str>) -> io::Result<Vec<String>> {
        let mut name = wide(of.unwrap_or_default());
        // SAFETY: a structure of plain values; null is allowed in each of them.
        let mut holder: NETRESOURCEW = unsafe { std::mem::zeroed() };
        holder.dwScope = WHOLE_NET;
        holder.dwType = DISK;
        holder.dwDisplayType = SERVER;
        holder.dwUsage = CONTAINER;
        holder.lpRemoteName = name.as_mut_ptr();
        let which = if of.is_some() {
            &raw const holder
        } else {
            null()
        };
        let mut list = null_mut();
        // SAFETY: `which` is null or a structure whose name ends in a zero, and both outlive the call. `list` is
        // written by it.
        let code = unsafe { WNetOpenEnumW(scope, DISK, 0, which, &mut list) };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        let mut names = Vec::new();
        let mut failed = None;
        // Whole words, so that the structures in it lie as they must.
        let mut room = vec![0u64; 4096];
        while names.len() < MOST {
            let (mut count, mut size) = (u32::MAX, (room.len() * 8) as u32);
            // SAFETY: the list is open, and the room is as large as is said and outlives the call.
            let code =
                unsafe { WNetEnumResourceW(list, &mut count, room.as_mut_ptr().cast(), &mut size) };
            if code != 0 {
                // Whoever is not let in hears so, and not that there is nothing.
                failed = Some(code).filter(|code| *code != NO_MORE && names.is_empty());
                break;
            }
            // SAFETY: the call wrote `count` structures to the start of the room. Their texts lie in the room, too.
            let items = unsafe {
                std::slice::from_raw_parts(room.as_ptr().cast::<NETRESOURCEW>(), count as usize)
            };
            for item in items.iter().filter(|item| !item.lpRemoteName.is_null()) {
                // SAFETY: a text of the call that ends in a zero inside the room.
                let text = unsafe {
                    let start = item.lpRemoteName;
                    let len = (0..).take_while(|at| *start.add(*at) != 0).count();
                    std::slice::from_raw_parts(start, len)
                };
                names.push(String::from_utf16_lossy(text));
            }
        }
        // SAFETY: the list was opened above and is not used after this.
        unsafe { WNetCloseEnum(list) };
        match failed {
            Some(code) => Err(io::Error::from_raw_os_error(code as i32)),
            None => Ok(names),
        }
    }

    pub fn connected() -> Vec<Connected> {
        let names = listed(CONNECTED, None).unwrap_or_default();
        let one = |name: &String| {
            let (computer, share) = named(name)?;
            Some(Connected {
                computer,
                share,
                folder: None,
            })
        };
        names.iter().filter_map(one).collect()
    }

    pub fn of(computer: &str) -> io::Result<Vec<String>> {
        let names = listed(WHOLE_NET, Some(&format!(r"\\{computer}")))?;
        let share = |name: &String| named(name).map(|(_, share)| share);
        Ok(names.iter().filter_map(share).collect())
    }

    pub fn folder(computer: &str, share: &str) -> io::Result<PathBuf> {
        Ok(unc(computer, share))
    }

    pub fn sign_in(computer: &str, share: &str) -> io::Result<()> {
        let mut name = wide(&format!(r"\\{computer}\{share}"));
        // SAFETY: a structure of plain values; null is allowed in each of them.
        let mut to: NETRESOURCEW = unsafe { std::mem::zeroed() };
        // The share for the list of the others is no disk, and is asked for as any kind.
        to.dwType = match share.eq_ignore_ascii_case("IPC$") {
            true => 0,
            false => DISK,
        };
        to.lpRemoteName = name.as_mut_ptr();
        // SAFETY: the name ends in a zero and outlives the call. No name and no password is given: the system uses
        // what it has kept for that computer, or asks in its own window.
        let code = unsafe { WNetAddConnection2W(&to, null(), null(), INTERACTIVE) };
        match code {
            0 => Ok(()),
            code => Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
}

#[cfg(unix)]
mod system {
    use super::*;

    /// The folders that the desktop's service has for shares, below the folder that the system gives each account
    /// for what lives as long as its session.
    fn of_desktop() -> Vec<Connected> {
        let session = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let Some(folder) = session.filter(|path| path.is_absolute()) else {
            return Vec::new();
        };
        let folder = folder.join("gvfs");
        let Ok(inside) = std::fs::read_dir(&folder) else {
            return Vec::new();
        };
        let one = |item: io::Result<std::fs::DirEntry>| {
            let name = item.ok()?.file_name();
            let (computer, share) = of_service(name.to_str()?)?;
            Some(Connected {
                computer,
                share,
                folder: Some(folder.join(name)),
            })
        };
        inside.filter_map(one).take(MOST).collect()
    }

    pub fn connected() -> Vec<Connected> {
        let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let mut all = mounted(&mounts);
        all.extend(of_desktop());
        all
    }

    fn same(one: &str, other: &str) -> bool {
        one.to_lowercase() == other.to_lowercase()
    }

    pub fn of(computer: &str) -> io::Result<Vec<String>> {
        let own = connected()
            .into_iter()
            .filter(|c| same(&c.computer, computer));
        Ok(own.map(|c| c.share).collect())
    }

    pub fn folder(computer: &str, share: &str) -> io::Result<PathBuf> {
        let is = |c: &Connected| same(&c.computer, computer) && same(&c.share, share);
        let found = connected().into_iter().find(is).and_then(|c| c.folder);
        found.ok_or_else(|| io::ErrorKind::NotConnected.into())
    }

    pub fn sign_in(_: &str, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(not(any(windows, unix)))]
mod system {
    use super::*;

    pub fn connected() -> Vec<Connected> {
        Vec::new()
    }

    pub fn of(_: &str) -> io::Result<Vec<String>> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn folder(_: &str, _: &str) -> io::Result<PathBuf> {
        Err(io::ErrorKind::NotConnected.into())
    }

    pub fn sign_in(_: &str, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_is_named_by_a_computer_and_one_step_and_nothing_else() {
        let both = |c: &str, s: &str| Some((c.to_owned(), s.to_owned()));
        assert_eq!(named(r"\\BOX\Films"), both("BOX", "Films"));
        assert_eq!(named("//10.0.0.2/my films/"), both("10.0.0.2", "my films"));
        for odd in [
            r"\\box",
            r"\\box\",
            r"\\box\a\b",
            r"\\..\a",
            r"\\.\pipe",
            r"\\?\C:",
            r"\\box\..",
            r"\\box\a:b",
            r"\\ada@box\a",
            "box/a",
            "",
        ] {
            assert_eq!(named(odd), None, "{odd}");
        }
        assert_eq!(
            unc("box", "my films"),
            PathBuf::from(r"\\?\UNC\box\my films")
        );
    }

    #[test]
    fn the_mounted_shares_are_those_of_the_kernel_with_their_folders() {
        let text = "proc /proc proc rw 0 0\n\
                    //box/films /mnt/films cifs rw,relatime 0 0\n\
                    //Box.lan/my\\040docs /media/ada/my\\040docs smb3 rw 0 0\n\
                    //box/../etc /mnt/x cifs rw 0 0\n\
                    //box/rel rel cifs rw 0 0\n\
                    server:/export /far nfs4 rw 0 0\n\
                    //box/other /mnt/other ext4 rw 0 0\nbroken";
        let found: Vec<_> = mounted(text)
            .into_iter()
            .map(|c| (c.address(), c.folder.unwrap()))
            .collect();
        assert_eq!(
            found,
            [
                ("smb://box/films".to_owned(), PathBuf::from("/mnt/films")),
                (
                    "smb://box.lan/my docs".to_owned(),
                    PathBuf::from("/media/ada/my docs")
                ),
            ]
        );
    }

    #[test]
    fn the_folder_of_the_desktop_s_service_names_its_share() {
        let both = |c: &str, s: &str| Some((c.to_owned(), s.to_owned()));
        assert_eq!(
            of_service("smb-share:server=box,share=films"),
            both("box", "films")
        );
        assert_eq!(
            of_service("smb-share:domain=home,server=box.lan,share=my%20docs,user=ada"),
            both("box.lan", "my docs")
        );
        for odd in [
            "smb-share:server=box",
            "smb-share:server=..,share=a",
            "smb-share:server=box,share=a%2fb",
            "smb-share:server=box,share=%2e%2e",
            "sftp:host=box,user=ada",
            "",
        ] {
            assert_eq!(of_service(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_name_that_is_none_reaches_no_system() {
        for (computer, share) in [
            ("..", "a"),
            ("box", ".."),
            ("box/x", "a"),
            ("box", "a\\b"),
            ("", "a"),
        ] {
            assert!(folder(computer, share).is_err(), "{computer} {share}");
            assert!(sign_in(computer, share).is_err(), "{computer} {share}");
        }
        assert!(of("a/b").is_err() && of("").is_err());
    }
}
