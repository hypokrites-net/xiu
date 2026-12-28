//! The places at the side: the folders that somebody keeps there, and what the computer has.
use super::local::{bytes, home, roots};
use super::names::plain;
use super::source::split;
use std::path::PathBuf;

/// So many are kept.
const MOST: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub name: String,
    /// As [`super::source::At`] has it.
    pub address: String,
    pub path: Vec<u8>,
    /// Its sign, by the name in the table of them.
    pub icon: &'static str,
}

impl Place {
    /// A server of a profile. One with a terminal has files, too.
    pub(crate) fn server(name: &str, url: &str) -> Option<Self> {
        use xiu_core::session_url::{Launch, resolve};
        let url = match url.strip_prefix("ssh://").or(url.strip_prefix("sshfs://")) {
            Some(rest) => format!("sftp://{rest}"),
            None => url.to_owned(),
        };
        let (Ok(Launch::Sftp { path, .. }) | Ok(Launch::Ftp { path, .. })) = resolve(&url) else {
            return None;
        };
        Some(Self {
            name: plain(name.as_bytes()),
            address: url[..url.len() - path.len()].to_owned(),
            path: path.into_bytes(),
            icon: "server",
        })
    }
}

/// The folders that every account has, with their signs.
const USUAL: [(&str, &str); 7] = [
    ("Desktop", "desktop"),
    ("Documents", "documents"),
    ("Downloads", "downloads"),
    ("Pictures", "pictures"),
    ("Music", "music"),
    ("Videos", "films"),
    ("Home", "home"),
];

/// Where one of [`USUAL`] is: the person may have moved it.
#[cfg(windows)]
fn usual(name: &str) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
        FOLDERID_Pictures, FOLDERID_Videos, SHGetKnownFolderPath,
    };
    let id = match name {
        "Desktop" => FOLDERID_Desktop,
        "Documents" => FOLDERID_Documents,
        "Downloads" => FOLDERID_Downloads,
        "Pictures" => FOLDERID_Pictures,
        "Music" => FOLDERID_Music,
        "Videos" => FOLDERID_Videos,
        _ => return home(),
    };
    let mut text = std::ptr::null_mut();
    // SAFETY: no token is this account. The text is freed below, also after a failure, as the call asks.
    let done = unsafe { SHGetKnownFolderPath(&id, 0, std::ptr::null_mut(), &mut text) };
    let path = (done == 0 && !text.is_null()).then(|| {
        // SAFETY: the call gave a text that ends in a zero.
        let wide = unsafe {
            let len = (0..).take_while(|at| *text.add(*at) != 0).count();
            std::slice::from_raw_parts(text, len)
        };
        PathBuf::from(std::ffi::OsString::from_wide(wide))
    });
    // SAFETY: null is allowed.
    unsafe { CoTaskMemFree(text.cast()) };
    path
}

#[cfg(not(windows))]
fn usual(name: &str) -> Option<PathBuf> {
    let home = home()?;
    if name == "Home" {
        return Some(home);
    }
    let settings = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    let kept = std::fs::read_to_string(settings.join("user-dirs.dirs")).unwrap_or_default();
    Some(named_there(&kept, name, &home).unwrap_or_else(|| home.join(name)))
}

/// What the desktop's own file says of a folder: `XDG_MUSIC_DIR="$HOME/Musik"`.
#[cfg(any(test, not(windows)))]
fn named_there(kept: &str, name: &str, home: &std::path::Path) -> Option<PathBuf> {
    let key = match name {
        "Downloads" => "DOWNLOAD".into(),
        other => other.to_uppercase(),
    };
    let start = format!("XDG_{key}_DIR=\"");
    let line = kept
        .lines()
        .find_map(|line| line.trim().strip_prefix(&start))?;
    let path = line.strip_suffix('"')?;
    match path.strip_prefix("$HOME/") {
        Some(inner) => Some(home.join(inner)),
        None => path.starts_with('/').then(|| PathBuf::from(path)),
    }
}

/// Where what comes from a server goes when nobody says more.
pub(crate) fn downloads() -> Option<PathBuf> {
    usual("Downloads").filter(|path| path.is_dir())
}

fn drive(path: Vec<u8>) -> Place {
    Place {
        name: plain(&path).trim_end_matches('/').to_owned(),
        address: String::new(),
        path,
        icon: "disk",
    }
}

impl Place {
    pub(crate) fn folder(address: &str, path: Vec<u8>) -> Self {
        let Some((_, name)) = split(&path) else {
            let mut place = drive(path);
            if !address.is_empty() {
                place.name = address.into();
                place.icon = "server";
            } else if place.name.is_empty() {
                place.name = "This computer".into();
            }
            place.address = address.into();
            return place;
        };
        Self {
            name: plain(name),
            address: address.into(),
            icon: "place",
            path,
        }
    }

    /// Those that stand there before somebody has changed any.
    pub(crate) fn favourites() -> Vec<Self> {
        let mut all: Vec<Self> = Vec::new();
        let there = USUAL.iter().filter_map(|(name, icon)| {
            let path = usual(name).filter(|path| path.is_dir())?;
            Some(Self {
                name: (*name).into(),
                address: String::new(),
                path: bytes(&path),
                icon,
            })
        });
        for place in there {
            if all.iter().all(|other| other.path != place.path) {
                all.push(place);
            }
        }
        // Home stands first.
        let home_last = all.last().is_some_and(|p| p.name == "Home");
        all.rotate_right(usize::from(home_last));
        all
    }

    /// The drives, and what is mounted where people mount things.
    pub(crate) fn devices() -> Vec<Self> {
        let mut all: Vec<Self> = roots().into_iter().map(drive).collect();
        if cfg!(target_os = "linux") {
            let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
            all.extend(mounted(&mounts).into_iter().map(|path| Self {
                icon: "disk",
                ..Self::folder("", path)
            }));
            all[0].name = "This computer".into();
        }
        all
    }
}

/// The places of a list of mounts that a person would look for.
fn mounted(list: &str) -> Vec<Vec<u8>> {
    let place = |line: &str| {
        let mut path = Vec::new();
        let mut rest = line.split(' ').nth(1)?.as_bytes();
        // A space and the like stand there as a number.
        while let Some((byte, more)) = rest.split_first() {
            let number = (*byte == b'\\')
                .then(|| std::str::from_utf8(more.get(..3)?).ok())
                .flatten()
                .and_then(|n| u8::from_str_radix(n, 8).ok());
            path.push(number.unwrap_or(*byte));
            rest = &more[if number.is_some() { 3 } else { 0 }..];
        }
        let for_people = ["/media/", "/mnt/", "/run/media/"];
        let there = for_people
            .iter()
            .any(|top| path.starts_with(top.as_bytes()));
        there.then_some(path)
    };
    list.lines().filter_map(place).take(MOST).collect()
}

/// Every byte that is no letter, digit or mark of a path by its number.
fn encoded(bytes: &[u8]) -> String {
    let mut out = String::new();
    for byte in bytes {
        if byte.is_ascii_alphanumeric() || b"-._~/@".contains(byte) {
            out.push(char::from(*byte));
        } else {
            out += &format!("%{byte:02x}");
        }
    }
    out
}

fn decoded(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((byte, more)) = rest.split_first() {
        if *byte == b'%' {
            let number = std::str::from_utf8(more.get(..2)?).ok()?;
            out.push(u8::from_str_radix(number, 16).ok()?);
            rest = &more[2..];
        } else {
            out.push(*byte);
            rest = more;
        }
    }
    Some(out)
}

/// The favourites as the settings keep them: `address:path` for each, in their order.
pub(crate) fn words(places: &[Place]) -> String {
    let words = places.iter().take(MOST).map(|place| {
        let address = encoded(place.address.as_bytes());
        format!("{address}:{}", encoded(&place.path))
    });
    let words = words.collect::<Vec<_>>().join(" ");
    // Somebody who wants none keeps none.
    if words.is_empty() {
        "none".into()
    } else {
        words
    }
}

/// What was kept. What cannot be read is left out.
pub(crate) fn places(words: &str) -> Vec<Place> {
    let usual = Place::favourites();
    let place = |word: &str| {
        let (address, path) = word.split_once(':')?;
        let (address, path) = (decoded(address)?, decoded(path)?);
        let place = Place::folder(&String::from_utf8(address).ok()?, path);
        let same = |p: &&Place| (&p.address, &p.path) == (&place.address, &place.path);
        Some(usual.iter().find(same).cloned().unwrap_or(place))
    };
    words.split(' ').filter_map(place).take(MOST).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_places_come_back_as_they_were_kept() {
        let all = vec![
            Place::folder("", b"/a b/c%\xff".to_vec()),
            Place::folder("sftp://ada@example.test:22", b"/srv".to_vec()),
            Place::folder("", b"/".to_vec()),
        ];
        let kept = words(&all);
        assert!(kept.is_ascii() && kept.split(' ').count() == 3, "{kept}");
        assert_eq!(places(&kept), all);
        assert_eq!(places("x %zz:a :%4"), []);
        assert_eq!((places(""), places(&words(&[]))), (vec![], vec![]));
    }

    #[test]
    fn a_kept_server_stands_among_the_devices_and_one_with_a_terminal_too() {
        for (url, address, path) in [
            ("ftp://ada@box:2121/a b/c", "ftp://ada@box:2121", "/a b/c"),
            ("sftp://ada@box/ä", "sftp://ada@box", "/ä"),
            ("ssh://ada@box:22", "sftp://ada@box:22", ""),
            ("sshfs://ada@box/srv", "sftp://ada@box", "/srv"),
        ] {
            let place = Place::server("The box", url).unwrap();
            let found = (place.address.as_str(), place.path.as_slice());
            assert_eq!(found, (address, path.as_bytes()), "{url}");
            assert_eq!((place.name.as_str(), place.icon), ("The box", "server"));
        }
        for url in ["shell://", "https://box/", "telnet://box"] {
            assert_eq!(Place::server("x", url), None, "{url}");
        }
    }

    #[test]
    fn mounts_for_people_are_found_and_those_of_the_system_not() {
        let list = "proc /proc proc rw 0 0\n/dev/sdb1 /media/ada/My\\040Disk vfat rw 0 0\n\
                    /dev/sda1 / ext4 rw 0 0\nada@h: /mnt/far fuse.sshfs rw 0 0\nbroken";
        assert_eq!(
            mounted(list),
            [b"/media/ada/My Disk".to_vec(), b"/mnt/far".to_vec()]
        );
    }

    #[test]
    fn a_folder_that_the_person_moved_is_where_the_desktop_says() {
        let home = std::path::Path::new("/home/ada");
        let kept = "# x\nXDG_MUSIC_DIR=\"$HOME/Musik\"\nXDG_DOWNLOAD_DIR=\"/big/in\"\nXDG_VIDEOS_DIR=\"x\"";
        let at = |name| named_there(kept, name, home);
        assert_eq!(at("Music"), Some(home.join("Musik")));
        assert_eq!(at("Downloads"), Some("/big/in".into()));
        assert_eq!((at("Videos"), at("Desktop")), (None, None));
    }
}
