//! The places that this computer knows already, for the page of a new tab: the computers of the person's own OpenSSH
//! configuration, the home folder and the drives. Nothing here starts a program or asks another computer, and whatever
//! can be slow happens on threads of its own.
//!
//! Of the configuration only `Host`, `HostName`, `User`, `Port` and `Include` are read; `Match` is known, because it
//! ends the part of a `Host`. No key and no list of known computers is ever opened.

use crate::session_url::is_ssh_name;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A larger file is no configuration that somebody wrote.
const LARGEST: u64 = 256 << 10;
/// So many files one configuration can have, one including the other this deep.
const FILES: usize = 64;
const DEEPEST: usize = 8;
/// More computers than this are not offered.
const HOSTS: usize = 256;
const NAMES_IN_FOLDER: usize = 1024;
const SSH_PORT: u16 = 22;
/// Among the drives that were asked, the configuration. No drive is called so.
const HOSTS_ASKED: &str = "hosts";
const SHARES_ASKED: &str = "shares";

/// A computer that the configuration names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Host {
    /// What stands behind `Host`. `ssh` finds the rest by it, so it is what a session is opened with.
    pub name: String,
    /// Where it really is, if that is said.
    pub host_name: String,
    /// None where nobody is named, or somebody whom an address cannot name.
    pub user: Option<String>,
    pub port: u16,
}

impl Host {
    fn at(&self, computer: &str) -> String {
        let user = self.user.iter().map(|user| format!("{user}@"));
        let port = Some(self.port).filter(|port| *port != SSH_PORT);
        let port = port.iter().map(|port| format!(":{port}"));
        let parts = user.chain([computer.to_owned()]).chain(port);
        format!("ssh://{}", parts.collect::<String>())
    }

    /// The address to open. Without a user it opens nothing yet.
    pub fn address(&self) -> String {
        self.at(&self.name)
    }

    /// The same place by its real name.
    pub fn real_address(&self) -> String {
        self.at(&self.host_name)
    }
}

/// Which computers the lines that follow are about.
#[derive(Clone)]
enum About {
    All,
    Named(Vec<String>),
    /// A condition that is not looked into.
    Unknown,
}

enum Setting {
    HostName(String),
    User(String),
    Port(u16),
}

/// The rest of `path` behind `folder`, by the names alone: nothing is looked up for a path that leads elsewhere.
fn below<'a>(path: &'a Path, folder: &Path) -> Option<&'a Path> {
    let mut rest = path.components();
    for part in folder.components() {
        let (part, own) = (part.as_os_str(), rest.next()?.as_os_str());
        if part != own && !(cfg!(windows) && part.eq_ignore_ascii_case(own)) {
            return None;
        }
    }
    Some(rest.as_path())
}

struct Reader {
    /// As the system calls it, and as its owner does.
    folder: PathBuf,
    named: PathBuf,
    left: usize,
    /// The file that is read, behind those that include it.
    open: Vec<PathBuf>,
    names: Vec<String>,
    lines: Vec<(About, Setting)>,
}

/// Whether a file of this name is somebody's key or a list of computers, which is never opened.
fn is_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["id_", "known_hosts", "authorized_keys", "ssh_host_"]
        .iter()
        .any(|start| name.starts_with(start))
        || [
            ".pub", ".pem", ".key", ".ppk", "_rsa", "_dsa", "_ecdsa", "_ed25519",
        ]
        .iter()
        .any(|end| name.ends_with(end))
}

/// `*` and `?` as OpenSSH has them.
fn fits(pattern: &str, name: &str) -> bool {
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    let (mut p, mut n) = (0, 0);
    let mut star = None;
    while n < name.len() {
        if pattern.get(p) == Some(&'*') {
            star = Some((p, n));
            p += 1;
        } else if pattern.get(p).is_some_and(|c| *c == '?' || *c == name[n]) {
            p += 1;
            n += 1;
        } else if let Some((at, from)) = star {
            star = Some((at, from + 1));
            p = at + 1;
            n = from + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

impl About {
    fn covers(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Unknown => false,
            Self::Named(patterns) => {
                let not = |p: &String| p.strip_prefix('!').is_some_and(|p| fits(p, name));
                patterns.iter().any(|p| fits(p, name)) && !patterns.iter().any(not)
            }
        }
    }
}

/// The words of a line. None for a line that is broken.
fn words(line: &str) -> Option<Vec<String>> {
    let line = line.trim();
    let end = line.find(|c: char| c.is_whitespace() || c == '=');
    let (key, rest) = line.split_at(end.unwrap_or(line.len()));
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=').unwrap_or(rest);
    let mut out = vec![key.to_ascii_lowercase()];
    let mut word: Option<String> = None;
    let mut quoted = false;
    for c in rest.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '#' if !quoted && word.is_none() => break,
            c if c.is_whitespace() && !quoted => out.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    (!quoted).then_some(out)
}

impl Reader {
    /// The text of a file that can be a configuration.
    fn text(&mut self, path: &Path) -> Option<String> {
        self.left = self.left.checked_sub(1)?;
        let name = path.file_name()?.to_str()?;
        let what = std::fs::metadata(path).ok()?;
        if is_secret(name) || !what.is_file() || what.len() > LARGEST {
            return None;
        }
        let mut bytes = Vec::new();
        let file = std::fs::File::open(path).ok()?;
        file.take(LARGEST + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > LARGEST {
            return None;
        }
        let text = String::from_utf8(bytes).ok()?;
        (!text.contains('\0')).then_some(text)
    }

    fn read(&mut self, path: &Path, mut about: About) {
        if self.open.len() == DEEPEST || self.open.iter().any(|open| open == path) {
            return;
        }
        let Some(text) = self.text(path) else { return };
        self.open.push(path.to_owned());
        for line in text.trim_start_matches('\u{feff}').lines() {
            let Some(words) = words(line) else { continue };
            let [key, values @ ..] = words.as_slice() else {
                continue;
            };
            let value = values.first();
            let setting = match (key.as_str(), value) {
                ("host", Some(_)) => {
                    for name in values {
                        if is_ssh_name(name)
                            && !self.names.contains(name)
                            && self.names.len() < HOSTS
                        {
                            self.names.push(name.clone());
                        }
                    }
                    about = About::Named(values.to_vec());
                    None
                }
                ("match", _) => {
                    about = About::Unknown;
                    None
                }
                ("include", Some(_)) => {
                    let files: Vec<_> = values.iter().flat_map(|v| self.included(v)).collect();
                    for file in files {
                        self.read(&file, about.clone());
                    }
                    None
                }
                ("hostname", Some(name)) => Some(Setting::HostName(name.clone())),
                ("user", Some(name)) => Some(Setting::User(name.clone())),
                ("port", Some(port)) => port.parse().ok().filter(|p| *p != 0).map(Setting::Port),
                _ => None,
            };
            self.lines.extend(setting.map(|s| (about.clone(), s)));
        }
        self.open.pop();
    }

    /// The files that `Include` names, as far as they are in the folder of the configuration or below it.
    fn included(&self, written: &str) -> Vec<PathBuf> {
        let below = written
            .strip_prefix("~/.ssh/")
            .map(Path::new)
            .or_else(|| below(Path::new(written), &self.folder))
            .or_else(|| below(Path::new(written), &self.named))
            .unwrap_or(Path::new(written));
        let mut found = vec![self.folder.clone()];
        let parts: Vec<_> = below.components().collect();
        for (at, part) in parts.iter().enumerate() {
            let part = match part {
                Component::Normal(part) => part.to_str(),
                Component::CurDir => continue,
                // Another folder, an absolute one or somebody else's.
                _ => None,
            };
            let Some(part) = part.filter(|part| !part.starts_with('~')) else {
                return Vec::new();
            };
            if !part.contains(['*', '?']) {
                found.iter_mut().for_each(|path| path.push(part));
                continue;
            }
            // Right in the folder lie the keys, too, and their owner names them as they like.
            let among_keys = at == 0 && parts.len() == 1;
            let mut next = Vec::new();
            for folder in found {
                let names = std::fs::read_dir(folder).into_iter().flatten();
                let mut names: Vec<_> = names
                    .take(NAMES_IN_FOLDER)
                    .filter_map(|entry| entry.ok())
                    .filter(|entry| {
                        let name = entry.file_name();
                        name.to_str().is_some_and(|name| {
                            fits(part, name)
                                && (part.starts_with('.') || !name.starts_with('.'))
                                && (!among_keys || name.contains("conf"))
                        })
                    })
                    .map(|entry| entry.path())
                    .collect();
                names.sort();
                next.extend(names);
            }
            found = next;
        }
        // A link can lead out of the folder, or to a key in it.
        let real = found.iter().filter_map(|path| path.canonicalize().ok());
        real.filter(|path| path.starts_with(&self.folder)).collect()
    }
}

/// The computers that the configuration in `folder` names one by one, in its order. `account` is who logs in where the
/// configuration names nobody, as with `ssh` itself.
pub fn hosts(folder: &Path, account: &str) -> Vec<Host> {
    let named = folder.to_owned();
    let Ok(folder) = folder.canonicalize() else {
        return Vec::new();
    };
    // The file itself may be a link to where its owner keeps such files.
    let Ok(first) = folder.join("config").canonicalize() else {
        return Vec::new();
    };
    let mut reader = Reader {
        folder,
        named,
        left: FILES,
        open: Vec::new(),
        names: Vec::new(),
        lines: Vec::new(),
    };
    reader.read(&first, About::All);
    let names = std::mem::take(&mut reader.names);
    let of = |name: String| {
        let about = || reader.lines.iter().filter(|(about, _)| about.covers(&name));
        // The first one counts.
        let host_name = about().find_map(|(_, setting)| match setting {
            Setting::HostName(real) => Some(real.replace("%h", &name)),
            _ => None,
        });
        let user = about().find_map(|(_, setting)| match setting {
            Setting::User(user) => Some(user.as_str()),
            _ => None,
        });
        let port = about().find_map(|(_, setting)| match setting {
            Setting::Port(port) => Some(*port),
            _ => None,
        });
        let user = user.unwrap_or(account);
        Host {
            host_name: host_name.unwrap_or_else(|| name.clone()),
            user: is_ssh_name(user).then(|| user.to_owned()),
            port: port.unwrap_or(SSH_PORT),
            name,
        }
    };
    names.into_iter().map(of).collect()
}

/// How full a drive is, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    pub free: u64,
    pub all: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    pub path: String,
    /// What its owner calls it. Empty where it has no name.
    pub label: String,
    pub room: Option<Room>,
    /// On another computer. That one is not asked anything.
    pub far: bool,
}

impl Drive {
    fn unasked(path: String, far: bool) -> Self {
        Self {
            path,
            label: String::new(),
            room: None,
            far,
        }
    }
}

/// A drive as the system lists it, before the drive itself was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub drive: Drive,
    /// It can be empty, as one for discs. It counts once it has answered.
    pub may_be_empty: bool,
}

/// What a drive says of itself: its label and how full it is.
pub type Answer = Option<(String, Room)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Hosts(Vec<Host>),
    Home(String),
    Drives(Vec<Listed>),
    Drive(String, Answer),
    /// The addresses of the shares that this computer is connected to now.
    Shares(Vec<String>),
}

/// Everything that was found up to now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    pub hosts: Vec<Host>,
    pub home: Option<String>,
    /// `smb://computer/share` for each share that is connected. No other computer was asked for it.
    pub shares: Vec<String>,
    drives: Vec<Listed>,
    /// By path. A drive that was silent since keeps what it said last.
    said: Vec<(String, Answer)>,
}

impl Places {
    pub fn take(&mut self, found: Found) {
        match found {
            Found::Hosts(hosts) => self.hosts = hosts,
            Found::Home(home) => self.home = Some(home),
            Found::Drives(drives) => self.drives = drives,
            Found::Shares(shares) => self.shares = shares,
            Found::Drive(path, answer) => {
                self.said.retain(|(known, _)| *known != path);
                self.said.push((path, answer));
            }
        }
    }

    pub fn drives(&self) -> Vec<Drive> {
        let known = |listed: &Listed| {
            let said = self.said.iter().find(|(p, _)| *p == listed.drive.path);
            let mut drive = listed.drive.clone();
            match said.and_then(|(_, answer)| answer.clone()) {
                Some((label, room)) => (drive.label, drive.room) = (label, Some(room)),
                None if listed.may_be_empty => return None,
                None => {}
            }
            Some(drive)
        };
        self.drives.iter().filter_map(known).collect()
    }
}

type List = dyn Fn() -> Vec<Listed> + Send + Sync;
type Ask = dyn Fn(&str) -> Answer + Send + Sync;
type Shares = dyn Fn() -> Vec<String> + Send + Sync;

/// Where to look.
#[derive(Clone)]
pub struct Sources {
    /// The folder of the OpenSSH configuration.
    pub ssh: Option<PathBuf>,
    pub home: Option<String>,
    pub account: String,
    pub list: Arc<List>,
    /// May take as long as it wants, and may never come back.
    pub ask: Arc<Ask>,
    /// The addresses of the shares that are connected. It asks this computer only, never the network.
    pub shares: Arc<Shares>,
    /// The drives that have not answered yet. They are not asked again meanwhile.
    asked: Arc<Mutex<HashSet<String>>>,
}

impl Sources {
    pub fn new(
        ssh: Option<PathBuf>,
        home: Option<String>,
        account: &str,
        list: Arc<List>,
        ask: Arc<Ask>,
    ) -> Self {
        Self {
            ssh,
            home,
            account: account.into(),
            list,
            ask,
            shares: Arc::new(Vec::new),
            asked: Arc::default(),
        }
    }

    /// Those of the person who uses this computer.
    pub fn of_account(var: impl Fn(&str) -> Option<String>) -> Self {
        let (home, user) = if cfg!(windows) {
            ("USERPROFILE", "USERNAME")
        } else {
            ("HOME", "USER")
        };
        let home = var(home).filter(|home| Path::new(home).is_absolute());
        let ssh = home.as_ref().map(|home| Path::new(home).join(".ssh"));
        let account = var(user).unwrap_or_default();
        let mut own = Self::new(
            ssh,
            home,
            &account,
            Arc::new(system::list),
            Arc::new(system::ask),
        );
        own.shares = Arc::new(crate::shares::connected_addresses);
        own
    }

    /// Looks, and tells `say` what there is as it comes. Returns at once.
    pub fn look(&self, say: impl Fn(Found) + Clone + Send + 'static) {
        let thread = |name: &str, work: Box<dyn FnOnce() + Send>| {
            let started = std::thread::Builder::new().name(name.into()).spawn(work);
            if let Err(why) = &started {
                log::warn!("cannot look for places: {why}");
            }
            started.is_ok()
        };
        let (from, tell) = (self.clone(), say.clone());
        thread(
            "xiu-hosts",
            Box::new(move || {
                if let Some(home) = from.home {
                    tell(Found::Home(home));
                }
                // A folder that does not answer has one thread that waits for it, as a drive has.
                let lock = || from.asked.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(folder) = &from.ssh
                    && lock().insert(HOSTS_ASKED.into())
                {
                    let there = hosts(folder, &from.account);
                    lock().remove(HOSTS_ASKED);
                    tell(Found::Hosts(there));
                }
            }),
        );
        let (from, tell) = (self.clone(), say.clone());
        thread(
            "xiu-shares",
            Box::new(move || {
                // The system's list of them can wait, too.
                let lock = || from.asked.lock().unwrap_or_else(|e| e.into_inner());
                if lock().insert(SHARES_ASKED.into()) {
                    let there = (from.shares)();
                    lock().remove(SHARES_ASKED);
                    tell(Found::Shares(there));
                }
            }),
        );
        let from = self.clone();
        thread(
            "xiu-drives",
            Box::new(move || {
                let drives = (from.list)();
                say(Found::Drives(drives.clone()));
                for path in drives
                    .into_iter()
                    .filter(|d| !d.drive.far)
                    .map(|d| d.drive.path)
                {
                    let asked = from.asked.clone();
                    let lock = || asked.lock().unwrap_or_else(|e| e.into_inner());
                    if !lock().insert(path.clone()) {
                        continue;
                    }
                    let (ask, say, asked) = (from.ask.clone(), say.clone(), asked.clone());
                    let of = path.clone();
                    let started = thread(
                        "xiu-drive",
                        Box::new(move || {
                            let answer = ask(&of);
                            asked.lock().unwrap_or_else(|e| e.into_inner()).remove(&of);
                            say(Found::Drive(of, answer));
                        }),
                    );
                    if !started {
                        lock().remove(&path);
                    }
                }
            }),
        );
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SetThreadErrorMode,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// `GetDriveTypeW`: what the system knows of a drive without asking the drive.
    fn kind(path: &str) -> Option<Listed> {
        // SAFETY: a path that ends in NUL and outlives the call.
        let kind = unsafe { GetDriveTypeW(wide(path).as_ptr()) };
        // removable, fixed, on another computer, for discs, in memory
        matches!(kind, 2..=6).then(|| Listed {
            drive: Drive::unasked(path.into(), kind == 4),
            may_be_empty: matches!(kind, 2 | 5),
        })
    }

    pub fn list() -> Vec<Listed> {
        // SAFETY: takes nothing.
        let there = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|bit| there & (1 << bit) != 0)
            .filter_map(|bit| kind(&format!("{}:\\", char::from(b'A' + bit))))
            .collect()
    }

    pub fn ask(path: &str) -> Answer {
        let path = wide(path);
        let (mut free, mut all) = (0, 0);
        let mut label = [0u16; 261];
        // SAFETY: the path ends in NUL, and each place written to is as large as is said and outlives its call.
        // Without the first call Windows would ask for a disc in a window of its own.
        unsafe {
            SetThreadErrorMode(SEM_FAILCRITICALERRORS, null_mut());
            if GetDiskFreeSpaceExW(path.as_ptr(), &mut free, &mut all, null_mut()) == 0 {
                return None;
            }
            let named = GetVolumeInformationW(
                path.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            );
            if named == 0 {
                label[0] = 0;
            }
        }
        let end = label.iter().position(|c| *c == 0).unwrap_or(0);
        Some((String::from_utf16_lossy(&label[..end]), Room { free, all }))
    }
}

#[cfg(unix)]
mod system {
    use super::*;

    pub fn list() -> Vec<Listed> {
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        mounted(&mounts)
    }

    pub fn ask(path: &str) -> Answer {
        let path = std::ffi::CString::new(path).ok()?;
        let mut said = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: the path ends in NUL, and the place written to is one `statvfs`.
        if unsafe { libc::statvfs(path.as_ptr(), said.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: the call above succeeded, so it is filled in.
        let said = unsafe { said.assume_init() };
        #[allow(clippy::unnecessary_cast, reason = "other widths on other systems")]
        let bytes = |blocks| (blocks as u64).saturating_mul(said.f_frsize as u64);
        let room = Room {
            free: bytes(said.f_bavail),
            all: bytes(said.f_blocks),
        };
        Some((String::new(), room))
    }
}

/// The drives in the text of `/proc/self/mountinfo`: file systems on a device, each once, and those of other
/// computers. What a person never opens is left out.
#[cfg(any(unix, test))]
fn mounted(text: &str) -> Vec<Listed> {
    const FAR: [&str; 7] = ["nfs", "nfs4", "cifs", "smb3", "fuse.sshfs", "ceph", "afs"];
    const INNER: [&str; 6] = ["/boot", "/efi", "/snap", "/var", "/usr", "/nix"];
    let mut devices = HashSet::new();
    let mut out: Vec<Listed> = Vec::new();
    for line in text.lines() {
        let Some((place, system)) = line.split_once(" - ") else {
            continue;
        };
        let mut system = system.split(' ');
        let (Some(path), Some(kind), Some(device)) =
            (place.split(' ').nth(4), system.next(), system.next())
        else {
            continue;
        };
        let far = FAR.contains(&kind);
        let near = device.starts_with("/dev/") && !device.starts_with("/dev/loop");
        let path = unescaped(path);
        let inner = INNER
            .iter()
            .any(|inner| Path::new(&path).starts_with(inner));
        if (far || near) && !inner && devices.insert(device.to_owned()) {
            out.push(Listed {
                drive: Drive::unasked(path, far),
                may_be_empty: false,
            });
        }
    }
    out.sort_by(|a, b| a.drive.path.cmp(&b.drive.path));
    out
}

/// Spaces and the like stand there as `\040`.
pub(crate) fn unescaped(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some((before, after)) = rest.split_once('\\') {
        out.push_str(before);
        let code = after.get(..3).and_then(|d| u8::from_str_radix(d, 8).ok());
        if let Some(code) = code.filter(u8::is_ascii) {
            out.push(char::from(code));
            rest = &after[3..];
        } else {
            out.push('\\');
            rest = after;
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let scratch = Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .unwrap();
            let name = format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let folder = scratch.join("target/found-scratch").join(name);
            std::fs::create_dir_all(folder.join(".ssh/more")).unwrap();
            Self(folder)
        }

        fn write(&self, name: &str, text: impl AsRef<[u8]>) -> &Self {
            std::fs::write(self.0.join(".ssh").join(name), text).unwrap();
            self
        }

        fn hosts(&self) -> Vec<Host> {
            hosts(&self.0.join(".ssh"), "me")
        }

        fn addresses(&self) -> Vec<String> {
            self.hosts().iter().map(Host::address).collect()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn each_computer_that_is_named_is_found_with_what_ssh_would_use() {
        let tmp = Folder::new();
        tmp.write(
            "config",
            "\u{feff}# mine\n\
             host box other # two names\n\
             \tHostName=box.example.test\n  user ada\n\
             IdentityFile ~/.ssh/id_box\n\
             Host \"quoted\"\nPort = 2222\nPort 99\n\
             Host *.example.test !not ? -x a/b\nUser nobody\n\
             Host far\nUser \"DOMAIN\\ada\"\nPort none\n\
             Host broken\nUser \"open\n\
             Match host box\nPort 7\nUser eve\n\
             Host late\nHostName %h.example.test\n\
             Host *\nUser ben\nPort 2200\n",
        );
        assert_eq!(
            tmp.addresses(),
            [
                "ssh://ada@box:2200",
                "ssh://ada@other:2200",
                "ssh://ben@quoted:2222",
                "ssh://far:2200",
                "ssh://ben@broken:2200",
                "ssh://ben@late:2200",
            ]
        );
        let hosts = tmp.hosts();
        assert_eq!(hosts[0].real_address(), "ssh://ada@box.example.test:2200");
        assert_eq!(hosts[2].host_name, "quoted");
        assert_eq!(hosts[5].host_name, "late.example.test");
        // Nobody is named, so it is the account, as with ssh.
        tmp.write("config", "Host a\nHost a b\n");
        assert_eq!(tmp.addresses(), ["ssh://me@a", "ssh://me@b"]);
        assert!(hosts_of_nothing().is_empty());
    }

    fn hosts_of_nothing() -> Vec<Host> {
        hosts(Path::new("no such folder"), "me")
    }

    #[test]
    fn only_files_in_the_folder_are_included_and_never_a_key() {
        let tmp = Folder::new();
        std::fs::write(tmp.0.join("outside"), "Host outside\n").unwrap();
        // As its owner writes it, which is not what the system calls it.
        let inside = tmp.0.join(".ssh").join("more/whole");
        tmp.write("more/one", "Host one\nPort 1\n")
            .write("more/two", "Host two\nInclude more/one more/two\n")
            .write("more/whole", "Host whole\n")
            .write("more/id_key", "Host key\n")
            .write("more/.hidden", "Host hidden\n")
            .write("known_hosts", "Host known\n")
            .write("private", "Host private\n")
            .write("work.conf", "Host work\n")
            .write("named", "Host named\n")
            .write(
                "config",
                format!(
                    "Include more/t* ~/.ssh/named\nInclude \"{}\"\n\
                     Include ../outside {} ~/outside ~ben/x more/../../outside\n\
                     Include known_hosts more/id_* *\nHost last\nInclude more/one\nPort 3\n",
                    inside.display(),
                    tmp.0.join("outside").display(),
                ),
            );
        let names: Vec<_> = tmp.hosts().into_iter().map(|h| (h.name, h.port)).collect();
        let expected = [
            ("two", 22),
            ("one", 1),
            ("named", 22),
            ("whole", 22),
            ("work", 22),
            ("last", 3),
        ];
        assert_eq!(names, expected.map(|(name, port)| (name.to_owned(), port)));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_or_to_a_key_is_not_followed() {
        use std::os::unix::fs::symlink;
        let tmp = Folder::new();
        std::fs::write(tmp.0.join("outside"), "Host outside\n").unwrap();
        tmp.write("id_key", "Host key\n");
        let ssh = tmp.0.join(".ssh");
        symlink(tmp.0.join("outside"), ssh.join("more/out")).unwrap();
        symlink(ssh.join("id_key"), ssh.join("more/key-link")).unwrap();
        // The configuration itself may be kept elsewhere.
        std::fs::write(tmp.0.join("mine"), "Host mine\nInclude more/*\n").unwrap();
        symlink(tmp.0.join("mine"), ssh.join("config")).unwrap();
        assert_eq!(tmp.addresses(), ["ssh://me@mine"]);
    }

    #[test]
    fn a_broken_or_very_large_file_is_skipped() {
        let tmp = Folder::new();
        let large = "Host a\n".to_owned() + &"#".repeat(LARGEST as usize);
        tmp.write("more/large", large.clone())
            .write(
                "more/bytes",
                [b"Host b\n".as_slice(), &[0xff, 0xfe]].concat(),
            )
            .write("more/nul", "Host c\n\0")
            .write("config", "Include more/*\nHost d\n");
        assert_eq!(tmp.addresses(), ["ssh://me@d"]);
        tmp.write("config", large);
        assert!(tmp.addresses().is_empty());
        std::fs::remove_file(tmp.0.join(".ssh/config")).unwrap();
        std::fs::create_dir(tmp.0.join(".ssh/config")).unwrap();
        assert!(tmp.addresses().is_empty());
        // Many small ones end, too.
        std::fs::remove_dir(tmp.0.join(".ssh/config")).unwrap();
        let many: String = (0..2 * HOSTS).map(|i| format!("Host h{i}\n")).collect();
        tmp.write("config", many);
        assert_eq!(tmp.addresses().len(), HOSTS);
    }

    #[test]
    fn stars_and_marks_fit_as_in_ssh() {
        for (pattern, name, is) in [
            ("*", "", true),
            ("a*c", "abbc", true),
            ("a*c", "abcd", false),
            ("a?c", "abc", true),
            ("a?", "a", false),
            ("*.b.*", "a.b.b.c", true),
        ] {
            assert_eq!(fits(pattern, name), is, "{pattern} {name}");
        }
    }

    fn listed(path: &str, far: bool, may_be_empty: bool) -> Listed {
        Listed {
            drive: Drive::unasked(path.into(), far),
            may_be_empty,
        }
    }

    #[test]
    fn a_silent_drive_holds_up_nothing_and_is_not_asked_twice() {
        let (gate, held) = mpsc::channel::<()>();
        let held = Mutex::new(held);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let mut sources = Sources::new(
            None,
            Some("/made/up".into()),
            "me",
            Arc::new(|| {
                vec![
                    listed("dead", false, false),
                    listed("empty", false, true),
                    listed("far", true, false),
                    listed("good", false, false),
                    listed("stick", false, true),
                ]
            }),
            Arc::new(move |path| {
                log.lock().unwrap().push(path.to_owned());
                match path {
                    "dead" => {
                        let _ = held.lock().unwrap().recv();
                        None
                    }
                    "empty" => None,
                    _ => Some((format!("My {path}"), Room { free: 1, all: 4 })),
                }
            }),
        );
        // Without a made-up list nothing is told of shares: no test reads the connections of who runs it.
        assert!((sources.shares)().is_empty());
        sources.shares = Arc::new(|| vec!["smb://box/films".into()]);
        let (tx, rx) = mpsc::channel();
        let mut places = Places::default();
        let mut round = |answers: usize| {
            let tx = tx.clone();
            sources.look(move |found| drop(tx.send(found)));
            // The home folder, the connected shares, the list, and the drives that answer.
            for _ in 0..3 + answers {
                places.take(rx.recv_timeout(Duration::from_secs(10)).unwrap());
            }
            let drives = places.drives();
            let told = |d: &Drive| (d.path.clone(), d.label.clone(), d.room.is_some());
            drives.iter().map(told).collect::<Vec<_>>()
        };
        let expected = [
            ("dead", "", false),
            ("far", "", false),
            ("good", "My good", true),
            ("stick", "My stick", true),
        ]
        .map(|(path, label, room)| (path.to_owned(), label.to_owned(), room));
        for _ in 0..2 {
            assert_eq!(round(3), expected);
        }
        assert_eq!(places.home.as_deref(), Some("/made/up"));
        assert_eq!(places.shares, ["smb://box/films"]);
        let count = |path: &str| {
            let asked = asked.lock().unwrap();
            asked.iter().filter(|p| *p == path).count()
        };
        assert_eq!((count("dead"), count("good"), count("far")), (1, 2, 0));
        // Once it has answered it can be asked again.
        drop(gate);
        let last = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(last, Found::Drive("dead".into(), None));
        assert!(sources.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn the_mounted_drives_of_linux_are_those_with_a_device_and_those_far_away() {
        let text = "21 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
                    22 21 0:5 / /proc rw - proc proc rw\n\
                    23 21 8:1 /home /home rw - ext4 /dev/sda1 rw\n\
                    24 21 8:2 / /media/ada/My\\040Stick rw - vfat /dev/sdb1 rw\n\
                    25 21 8:3 / /boot/efi rw - vfat /dev/sda3 rw\n\
                    26 21 7:1 / /snap/x/1 ro - squashfs /dev/loop1 ro\n\
                    27 21 0:50 / /far rw - nfs4 server:/share rw\n\
                    broken\n28 21 - x\n";
        assert_eq!(
            mounted(text),
            [
                listed("/", false, false),
                listed("/far", true, false),
                listed("/media/ada/My Stick", false, false),
            ]
        );
        assert_eq!(unescaped(r"a\134b\0"), r"a\b\0");
    }

    #[test]
    fn the_places_of_the_account_are_below_its_home() {
        let var = |home: &'static str| {
            move |name: &str| match name {
                "HOME" | "USERPROFILE" => Some(home.to_owned()),
                "USER" | "USERNAME" => Some("ada".into()),
                _ => None,
            }
        };
        let home = if cfg!(windows) {
            r"C:\made\up"
        } else {
            "/made/up"
        };
        let sources = Sources::of_account(var(home));
        assert_eq!(sources.ssh, Some(Path::new(home).join(".ssh")));
        assert_eq!(
            (sources.home.as_deref(), &*sources.account),
            (Some(home), "ada")
        );
        assert_eq!(Sources::of_account(var("relative")).ssh, None);
    }
}
