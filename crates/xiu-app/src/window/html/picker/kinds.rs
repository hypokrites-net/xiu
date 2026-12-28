//! The kinds of session that a new tab can become, in the order of their tiles. A new kind is one row more in [`KINDS`]:
//! what stands on its tile, the parts that its pop-up asks for, and how they are one address.
use crate::window::html::is_page;
use crate::window::newtab::{FOLDER, WSL, file_address, folder, user_and_system};
use std::path::Path;
use xiu_core::session_url::{Launch, resolve};
use zero::Secret;

/// One thing that is asked for before a session opens. Each is a field.
pub(super) struct Part {
    pub name: &'static str,
    pub hint: &'static str,
    /// A few digits are enough room.
    pub narrow: bool,
}

/// What a kind that takes a password does with it: it gets the address and the password, once.
pub(super) type Hand = fn(&str, Secret);

pub(super) struct Kind {
    /// The same in every version: what is typed is remembered under it.
    pub id: &'static str,
    pub name: &'static str,
    pub title: &'static str,
    /// Lines in a square of 24 units.
    pub icon: &'static str,
    /// Whether it can work here. `true` tells that this computer has systems of its own to offer, or may have.
    pub works: fn(bool) -> bool,
    pub parts: &'static [Part],
    /// The name of the field with the whole address. A kind without one opens only what is in its list.
    pub whole: Option<&'static str>,
    /// Under the fields, and on the button.
    pub says: &'static str,
    pub go: &'static str,
    /// Only for a kind that hands a password on itself. Else the program asks in the tab.
    pub password: Option<Hand>,
    /// The address of the parts, as far as they are typed.
    pub write: fn(&[String]) -> String,
    /// The parts of an address, as far as it is typed. None for one of another kind.
    pub read: fn(&str) -> Option<Vec<String>>,
    /// The words that the line of the page takes for this address, or what is missing.
    pub words: fn(&str) -> Result<String, &'static str>,
}

const fn part(name: &'static str, hint: &'static str) -> Part {
    Part {
        name,
        hint,
        narrow: false,
    }
}

const PORT: Part = Part {
    name: "Port",
    hint: "Port",
    narrow: true,
};

/// What an address of the folders of another computer is made of.
const FAR_PARTS: [Part; 4] = [
    part("User", "User"),
    part("Computer", "Name or address"),
    PORT,
    part("Folder", "Where you are after the login"),
];

pub(super) static KINDS: [Kind; 11] = [
    Kind {
        id: "shell",
        name: "Shell",
        title: "Open a shell",
        icon: "<path d='M5 6l6 6-6 6M13 18h6'/>",
        works: |_| true,
        parts: &[],
        whole: None,
        says: "More of them: a profile in Sessions & Preferences.",
        go: "",
        password: None,
        write: |_| String::new(),
        read: |_| None,
        words: |_| Err("Choose a shell"),
    },
    Kind {
        id: "ssh",
        name: "SSH",
        title: "Connect with SSH",
        icon: "<rect x='5' y='11' width='14' height='9' rx='2'/><path d='M8 11V8a4 4 0 0 1 8 0v3M12 14.5v2'/>",
        works: |_| true,
        parts: &[
            part("User", "User"),
            part("Computer", "Name or address"),
            PORT,
        ],
        whole: Some("Whole address"),
        says: "SSH asks for a password in the tab.",
        go: "Connect",
        password: None,
        write: write_ssh,
        read: read_ssh,
        words: |typed| {
            let parts = read_ssh(typed).unwrap_or_default();
            match parts.as_slice() {
                [user, computer, _] if !user.is_empty() && !computer.is_empty() => {
                    Ok(write_ssh(&parts))
                }
                _ => Err("Type the computer and the user"),
            }
        },
    },
    Kind {
        id: "telnet",
        name: "Telnet",
        title: "Connect with Telnet",
        icon: "<rect x='3' y='4' width='8' height='6' rx='1.2'/><rect x='13' y='14' width='8' height='6' rx='1.2'/>\
               <path d='M7 10v7h6'/>",
        works: |_| true,
        parts: &[part("Computer", "Name or address"), PORT],
        whole: Some("Whole address"),
        says: "Not secret: everything, passwords too, can be read on the way. The other side asks for them in the tab.",
        go: "Connect, not secret",
        password: None,
        write: write_telnet,
        read: read_telnet,
        words: |typed| {
            let parts = read_telnet(typed).unwrap_or_default();
            match parts.first() {
                Some(computer) if !computer.is_empty() => Ok(write_telnet(&parts)),
                _ => Err("Type the computer"),
            }
        },
    },
    Kind {
        id: "files",
        name: "Files",
        title: "Open a folder",
        icon: "<path d='M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>",
        works: |_| true,
        parts: &[part("Folder or drive", "Its whole path")],
        whole: Some("Whole address"),
        says: "Opens the folder in this tab. With nothing typed you get the drives and folders of this computer.",
        go: "Open",
        password: None,
        write: |parts| match parts {
            [path] => folder_address(path),
            _ => String::new(),
        },
        read: |typed| {
            let other = typed.contains("://") && !is_folder_address(typed.trim());
            (!other).then(|| vec![folder_path(typed)])
        },
        words: folder_words,
    },
    Kind {
        id: "sftp",
        name: "SFTP",
        title: "Open files with SFTP",
        icon: "<path d='M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>\
               <rect x='9' y='12.5' width='6' height='4' rx='1'/><path d='M10.5 12.5v-1a1.5 1.5 0 0 1 3 0v1'/>",
        works: |_| true,
        parts: &FAR_PARTS,
        whole: Some("Whole address"),
        says: "The folders of another computer, over SSH. SSH asks for a password in the tab.",
        go: "Open the folder",
        password: None,
        write: |parts| write_far("sftp", parts),
        read: |typed| read_far("sftp", typed),
        words: |typed| far_words("sftp", typed, true),
    },
    Kind {
        id: "sshfs",
        name: "SSHFS",
        title: "Attach files with SSHFS",
        icon: "<path d='M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>\
               <path d='M12 11v6M9 14h6'/>",
        works: |_| true,
        parts: &FAR_PARTS,
        whole: Some("Whole address"),
        says: "Opens the folder over SSH and makes it a drive or a folder of this computer. That needs the program \
               sshfs, which Xiu does not bring. SSH asks for a password in the tab.",
        go: "Open and attach",
        password: None,
        write: |parts| write_far("sshfs", parts),
        read: |typed| read_far("sshfs", typed),
        words: |typed| far_words("sshfs", typed, true),
    },
    Kind {
        id: "ftp",
        name: "FTP",
        title: "Open files with FTP",
        icon: "<path d='M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>\
               <path d='M10 17v-5.5l-1.6 1.6M14 11.5V17l1.6-1.6'/>",
        works: |_| true,
        parts: &[
            part("User", "If the server asks for one"),
            part("Computer", "Name or address"),
            PORT,
            part("Folder", "Where you are after the login"),
        ],
        whole: Some("Whole address"),
        says: "Not secret: everything, passwords too, can be read on the way. The tab asks for the password.",
        go: "Open the folder, not secret",
        password: None,
        write: |parts| write_far("ftp", parts),
        read: |typed| read_far("ftp", typed),
        words: |typed| far_words("ftp", typed, false),
    },
    Kind {
        id: "smb",
        name: "Windows share",
        title: "Open a Windows share",
        icon: "<path d='M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z'/>\
               <circle cx='9' cy='14.5' r='1.3'/><circle cx='15' cy='14.5' r='1.3'/><path d='M10.3 14.5h3.4'/>",
        works: |_| true,
        parts: &[
            part("Computer", "Name or address"),
            part("Share", "Empty lists its shares"),
            part("Folder", "In the share"),
        ],
        whole: Some("Whole address"),
        says: SHARE_SAYS,
        go: "Open the share",
        password: None,
        write: write_share,
        read: read_share,
        words: |typed| {
            let parts = read_share(typed).unwrap_or_default();
            match parts.first() {
                Some(computer) if xiu_core::session_url::is_computer(computer) => {
                    Ok(write_share(&parts))
                }
                Some(computer) if computer.contains(['@', ':']) => {
                    Err("Type the computer alone: Windows itself asks who you are")
                }
                _ => Err("Type the computer"),
            }
        },
    },
    Kind {
        id: "site",
        name: "Website",
        title: "Open a website",
        icon: "<circle cx='12' cy='12' r='9'/><path d='M3 12h18M12 3c4 4.5 4 13.5 0 18M12 3c-4 4.5-4 13.5 0 18'/>",
        works: |_| true,
        parts: &[part("Address", "example.org")],
        whole: Some("Whole address"),
        says: "Opens in your browser, or here if it is one of the \"Sites in Xiu\" of the preferences.",
        go: "Open the website",
        password: None,
        write: |parts| match parts {
            [site] if site.contains("://") => site.clone(),
            [site] if !site.is_empty() => format!("https://{site}"),
            _ => String::new(),
        },
        read: |typed| {
            let site = typed.trim();
            Some(vec![site.strip_prefix("https://").unwrap_or(site).into()])
        },
        words: |typed| match typed.trim() {
            "" | "https://" => Err("Type the address of a website"),
            site if site.contains("://") => Ok(site.into()),
            site => Ok(format!("https://{site}")),
        },
    },
    Kind {
        id: "linux",
        name: "Linux (WSL)",
        title: "Open a Linux system",
        icon: "<path d='M12 3l9 4.5-9 4.5-9-4.5zM3 12l9 4.5 9-4.5M3 16.5l9 4.5 9-4.5'/>",
        works: |systems| cfg!(windows) && systems,
        parts: &[
            part("System", "Your default one"),
            part("User", "Its usual user"),
        ],
        whole: Some("Whole address"),
        says: "Linux asks for a password in the tab, where it needs one.",
        go: "Open",
        password: None,
        write: |parts| match parts {
            [system, user] if !user.is_empty() => format!("{WSL}{user}@{system}"),
            [system, _] if !system.is_empty() => format!("{WSL}{system}"),
            _ => String::new(),
        },
        read: |typed| {
            let typed = typed.trim();
            if typed.contains("://") {
                return (typed == "wsl://").then(|| vec![String::new(); 2]);
            }
            let typed = typed.strip_prefix(WSL.trim_end()).unwrap_or(typed);
            let (user, system) = user_and_system(typed.trim());
            Some(vec![system.into(), user.unwrap_or_default().into()])
        },
        words: |typed| {
            let typed = typed.trim();
            let typed = typed.strip_prefix(WSL.trim_end()).unwrap_or(typed).trim();
            match user_and_system(typed) {
                (None, "" | "wsl://") => Ok("wsl://".into()),
                (Some(_), "") => Err("Type the system, too"),
                _ => Ok(format!("{WSL}{typed}")),
            }
        },
    },
    Kind {
        id: "file",
        name: "Page or file",
        title: "Open a page or file",
        icon: "<path d='M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6'/>",
        works: |_| true,
        parts: &[],
        whole: Some("Whole path"),
        says: "An HTML file opens as a page in this tab. Any other file is shown in its folder.",
        go: "Open",
        password: None,
        write: |_| String::new(),
        read: |_| Some(Vec::new()),
        words: |typed| {
            // Copied paths come in quotes.
            let path = typed.trim().trim_matches('"');
            let whole = Path::new(path);
            let is = path.starts_with("file://")
                || file_address(path).is_some()
                || (whole.is_absolute() && is_page(whole));
            is.then(|| path.to_owned())
                .ok_or("Type the whole path of a page or a file")
        },
    },
];

/// The place of a kind in a table.
pub(super) fn place(kinds: &[Kind], id: &str) -> Option<usize> {
    kinds.iter().position(|kind| kind.id == id)
}

fn port(port: &str) -> String {
    if port.is_empty() {
        String::new()
    } else {
        format!(":{port}")
    }
}

fn write_ssh(parts: &[String]) -> String {
    match parts {
        [user, computer, number] if parts.iter().any(|part| !part.is_empty()) => {
            let at = if user.is_empty() { "" } else { "@" };
            format!("ssh://{user}{at}{computer}{}", port(number))
        }
        _ => String::new(),
    }
}

/// What follows `scheme`, or all of it where none is typed. None for another scheme.
fn behind<'a>(typed: &'a str, scheme: &str) -> Option<&'a str> {
    let typed = typed.trim();
    match typed.split_once("://") {
        Some((is, rest)) => is.eq_ignore_ascii_case(scheme).then_some(rest),
        None => Some(typed),
    }
}

fn read_ssh(typed: &str) -> Option<Vec<String>> {
    let rest = behind(typed, "ssh")?;
    let (user, rest) = rest.split_once('@').unwrap_or(("", rest));
    let (computer, port) = rest.split_once(':').unwrap_or((rest, ""));
    Some([user, computer, port].map(str::to_owned).to_vec())
}

fn write_telnet(parts: &[String]) -> String {
    match parts {
        [computer, number] if parts.iter().any(|part| !part.is_empty()) => {
            // The colons of such an address are not the one before the port.
            let bare = computer.matches(':').count() > 1 && !computer.starts_with('[');
            let (open, close) = if bare { ("[", "]") } else { ("", "") };
            format!("telnet://{open}{computer}{close}{}", port(number))
        }
        _ => String::new(),
    }
}

fn read_telnet(typed: &str) -> Option<Vec<String>> {
    let rest = behind(typed, "telnet")?;
    let inside = rest.strip_prefix('[').and_then(|rest| rest.split_once(']'));
    let (computer, port) = match inside {
        Some((computer, rest)) => (computer, rest.strip_prefix(':').unwrap_or(rest)),
        None => rest.split_once(':').unwrap_or((rest, "")),
    };
    Some([computer, port].map(str::to_owned).to_vec())
}

/// The computer and the port of what stands before a path. The brackets of an IPv6 address are not part of it.
fn computer_and_port(rest: &str) -> (&str, &str) {
    let inside = rest.strip_prefix('[').and_then(|rest| rest.split_once(']'));
    match inside {
        Some((computer, rest)) => (computer, rest.strip_prefix(':').unwrap_or(rest)),
        None => rest.split_once(':').unwrap_or((rest, "")),
    }
}

/// The address of a folder of another computer: user, computer, port and folder, as far as they are typed.
fn write_far(scheme: &str, parts: &[String]) -> String {
    match parts {
        [user, computer, number, folder] if parts.iter().any(|part| !part.is_empty()) => {
            let at = if user.is_empty() { "" } else { "@" };
            let bare = computer.matches(':').count() > 1 && !computer.starts_with('[');
            let (open, close) = if bare { ("[", "]") } else { ("", "") };
            // A folder there is named from the top.
            let top = if folder.is_empty() || folder.starts_with('/') {
                ""
            } else {
                "/"
            };
            format!(
                "{scheme}://{user}{at}{open}{computer}{close}{}{top}{folder}",
                port(number)
            )
        }
        _ => String::new(),
    }
}

fn read_far(scheme: &str, typed: &str) -> Option<Vec<String>> {
    let rest = behind(typed, scheme)?;
    let (login, folder) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (user, rest) = login.rsplit_once('@').unwrap_or(("", login));
    let (computer, port) = computer_and_port(rest);
    Some([user, computer, port, folder].map(str::to_owned).to_vec())
}

/// The words for such an address, or what is missing. SSH needs to know who logs in.
fn far_words(scheme: &str, typed: &str, named: bool) -> Result<String, &'static str> {
    let parts = read_far(scheme, typed).unwrap_or_default();
    match parts.as_slice() {
        [user, computer, ..] if !computer.is_empty() && !(named && user.is_empty()) => {
            Ok(write_far(scheme, &parts))
        }
        _ if named => Err("Type the computer and the user"),
        _ => Err("Type the computer"),
    }
}

/// Who signs in on a share and how is the system's matter, and the page says so.
const SHARE_SAYS: &str = if cfg!(windows) {
    "A shared folder of another computer, as Windows itself reaches it. Where a name and a password are needed, \
     Windows asks in its own window. Xiu never sees them."
} else {
    "A shared folder of another computer that is connected already: mounted, or opened in the file manager of \
     your desktop. Xiu does not connect by itself and never sees a password."
};

/// The address of a share: computer, share and folder, as far as they are typed.
fn write_share(parts: &[String]) -> String {
    match parts {
        [computer, share, folder] if parts.iter().any(|part| !part.is_empty()) => {
            let folder = folder.replace('\\', "/");
            let folder = folder.trim_matches('/');
            let mut address = format!("smb://{computer}");
            for step in [share.trim_matches(['/', '\\']), folder] {
                if !step.is_empty() {
                    address += &format!("/{step}");
                }
            }
            address
        }
        _ => String::new(),
    }
}

/// The parts of the address of a share, written as an address or as Windows writes it: `\\computer\share\folder`.
fn read_share(typed: &str) -> Option<Vec<String>> {
    let typed = typed.trim().trim_matches('"');
    let rest = match typed.strip_prefix(r"\\") {
        Some(rest) => rest.replace('\\', "/"),
        None => behind(typed, "smb")?.to_owned(),
    };
    let mut steps = rest.splitn(3, '/');
    let mut part = || steps.next().unwrap_or_default().to_owned();
    Some(vec![part(), part(), part()])
}

/// The address of a place of another kind as this kind opens it: a computer that SSH reaches has folders, too. None
/// where this kind has no such place.
pub(super) fn lent(kind: &str, whole: &str) -> Option<String> {
    let rest = whole.strip_prefix("ssh://")?;
    matches!(kind, "sftp" | "sshfs").then(|| format!("{kind}://{rest}"))
}

/// Whether it is the address of a folder of this computer, whole or half typed.
fn is_folder_address(typed: &str) -> bool {
    typed.starts_with("file://") || (cfg!(windows) && typed.starts_with("ntfs://"))
}

/// The address of a folder of this computer by its path, as far as it is typed.
pub(super) fn folder_address(path: &str) -> String {
    let path = path.trim().trim_matches('"').trim();
    // As the line takes the shell in a folder.
    let path = path.strip_prefix(FOLDER.trim_end()).map_or(path, str::trim);
    if path.is_empty() || path.contains("://") {
        return path.into();
    }
    if cfg!(windows) {
        let path = path.replace('\\', "/");
        let drive = path.as_bytes().get(1) == Some(&b':');
        format!("file://{}{path}", if drive { "/" } else { "" })
    } else {
        format!("file://{path}")
    }
}

/// The path of a folder of this computer by its address, as far as it is typed. A path stays what it is.
pub(super) fn folder_path(typed: &str) -> String {
    let typed = typed.trim();
    if cfg!(windows)
        && let Some(rest) = typed.strip_prefix("ntfs://")
    {
        let (drive, path) = rest.split_once('/').unwrap_or((rest, ""));
        let letter = drive.strip_suffix(':').unwrap_or(drive);
        if letter.len() == 1 {
            return format!("{letter}:\\{}", path.replace('/', "\\"));
        }
    }
    let Some(rest) = typed.strip_prefix("file://") else {
        let path = typed.strip_prefix(FOLDER.trim_end());
        return path.map_or(typed, str::trim).into();
    };
    if cfg!(windows) {
        let rest = match rest.as_bytes() {
            [b'/', _, b':', ..] => &rest[1..],
            _ => rest,
        };
        rest.replace('/', "\\")
    } else {
        rest.into()
    }
}

/// The words for a folder of this computer, by its path or its address: its address, which opens it in the tab, or
/// for a folder that no address can name the words that start the default shell there. Nothing is all of the computer.
pub(super) fn folder_words(typed: &str) -> Result<String, &'static str> {
    const MISSING: &str = "Type the whole path of a folder or a drive";
    let address = folder_address(typed);
    if address.is_empty() || address == "file://" || (cfg!(windows) && address == "ntfs://") {
        return Ok("file://".into());
    }
    // Another window has another folder, so half a path is none, and so is the address of anything else.
    let path = folder(&folder_path(&address)).ok_or(MISSING)?;
    let address = folder_address(&path);
    let opens = matches!(resolve(&address), Ok(Launch::DesktopFile(_)));
    Ok(if opens {
        address
    } else {
        format!("{FOLDER}{path}")
    })
}

pub(super) mod zero {
    /// A password on its way to the session. It is never shown or logged, and its bytes are wiped when it goes.
    #[derive(Default)]
    pub(in crate::window) struct Secret(String);

    impl Secret {
        pub(in crate::window::html) fn push(&mut self, text: &str) {
            // Growing would leave the old bytes behind.
            let mut longer = String::with_capacity(self.0.len() + text.len());
            longer.push_str(&self.0);
            longer.push_str(text);
            *self = Self(longer);
        }

        /// Takes the last letter away. Whether there was one.
        pub(in crate::window::html) fn pop(&mut self) -> bool {
            let mut shorter = self.0.clone();
            let was = shorter.pop().is_some();
            *self = Self(shorter);
            was
        }

        pub(in crate::window::html) fn letters(&self) -> usize {
            self.0.chars().count()
        }

        #[cfg(test)]
        pub(in crate::window::html) fn told(&self) -> &str {
            &self.0
        }
    }

    impl std::fmt::Debug for Secret {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Secret")
        }
    }

    impl Drop for Secret {
        fn drop(&mut self) {
            let mut bytes = std::mem::take(&mut self.0).into_bytes();
            bytes.fill(0);
            std::hint::black_box(&bytes);
        }
    }
}
