//! The last sessions that somebody opened by hand, as the page of a new tab offers them again. What is kept says
//! only where to go: a profile by its name, a WSL distribution by its name, an address, a folder, or the path of a
//! page. No arguments are kept, and of a website only its host, because what follows can be somebody's key.
//!
//! Beside them stand the places that somebody took off that page.

use crate::session_url::{Launch, resolve};
use url::Url;

/// So many are kept. The oldest goes first.
pub const MOST: usize = 10;

/// The longest entry in bytes. A longer one is not kept.
const LONGEST: usize = 1024;

/// All of them together. An older Xiu reads no longer list.
const ALL: usize = (MOST + 1) * (LONGEST + 1);

/// So many places can be off the page. The oldest comes back first.
const MOST_OFF: usize = 64;

/// What a local address opened last time. Only opening it can tell, even for
/// a name ending in .html, which can be a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Folder,
    Page,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recent {
    /// By its name, as the profile was called when it was opened.
    Profile(String),
    /// A distribution of the Windows Subsystem for Linux, with `user@` before it where one was named.
    Wsl(String),
    /// The shell in this folder.
    Folder(String),
    /// `ssh://`, `sftp://`, `ftp://`, `telnet://`, `shell://`, `wsl://`, `file://`, or `https://` with the host alone.
    Address(String),
    /// A file address and what was there when it opened. Older entries are still Address.
    File(String, FileKind),
    /// A page from a file.
    Page(String),
}

/// Whether `name` can be the name of a distribution: it stands on a command line, so it never looks like a switch.
pub fn is_distribution(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && !name.contains(['/', '\\', '"'])
        && !name.chars().any(char::is_control)
}

impl Recent {
    /// An address as it may be kept: none for one that opens nothing.
    pub fn address(url: &str) -> Option<Self> {
        let kept = match resolve(url).ok()? {
            Launch::Viewer(url) => host_alone(&url),
            _ => url.to_owned(),
        };
        Some(Self::Address(kept))
    }

    /// What the page and the line show, and what the line takes for it.
    pub fn text(&self) -> String {
        match self {
            Self::Profile(name) | Self::Address(name) | Self::File(name, _) | Self::Page(name) => {
                name.clone()
            }
            Self::Wsl(name) => format!("WSL: {name}"),
            Self::Folder(path) => format!("Folder: {path}"),
        }
    }

    /// Learning the kind, or finding a different one, updates the same session.
    fn same_place(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Address(a) | Self::File(a, _), Self::Address(b) | Self::File(b, _)) => a == b,
            _ => self == other,
        }
    }

    fn word(&self) -> String {
        let (kind, text) = match self {
            Self::Profile(name) => ("p", name),
            Self::Wsl(name) => ("w", name),
            Self::Address(url) => ("a", url),
            Self::Folder(path) => ("d", path),
            Self::Page(path) => ("f", path),
            Self::File(url, FileKind::Folder) => ("folder", url),
            Self::File(url, FileKind::Page) => ("page", url),
            Self::File(url, FileKind::Other) => ("file", url),
        };
        format!("{kind}:{}", written(text))
    }

    fn from_word(word: &str) -> Option<Self> {
        let (kind, rest) = word.split_once(':')?;
        let text = read(rest)?;
        Some(match kind {
            "p" => Self::Profile(text),
            "w" if is_distribution(&text) => Self::Wsl(text),
            "d" => Self::Folder(text),
            // What was changed by hand is brought to what may be kept, too.
            "a" => Self::address(&text)?,
            "folder" | "page" | "file" if matches!(resolve(&text), Ok(Launch::DesktopFile(_))) => {
                let kind = match kind {
                    "folder" => FileKind::Folder,
                    "page" => FileKind::Page,
                    _ => FileKind::Other,
                };
                Self::File(text, kind)
            }
            "f" => Self::Page(text),
            _ => return None,
        })
    }
}

/// Not the path, the query or the fragment: a link to a private thing often has its key in one of them.
fn host_alone(url: &Url) -> String {
    url.origin().ascii_serialization()
}

fn written(text: &str) -> String {
    let mut word = String::new();
    for byte in text.bytes() {
        if plain(byte) {
            word.push(char::from(byte));
        } else {
            word.push_str(&format!("%{byte:02x}"));
        }
    }
    word
}

/// What [`written`] wrote. None for what holds nothing, no text or a control character.
fn read(word: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut left = word.as_bytes();
    while let [first, more @ ..] = left {
        left = more;
        if *first != b'%' {
            bytes.push(*first);
            continue;
        }
        let digits = std::str::from_utf8(more.get(..2)?).ok()?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        bytes.push(u8::from_str_radix(digits, 16).ok()?);
        left = &more[2..];
    }
    let text = String::from_utf8(bytes).ok()?;
    (!text.is_empty() && !text.chars().any(char::is_control)).then_some(text)
}

fn plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~/:@".contains(&byte)
}

/// Whether `text` is what a store keeps of them: words of plain characters and `%`.
pub fn is_kept(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= ALL
        && text.bytes().all(|b| plain(b) || b == b'%' || b == b' ')
}

/// The list, the newest first, and whether one is kept at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recents {
    on: bool,
    list: Vec<Recent>,
    /// The names of places that are off the page, the newest first.
    off: Vec<String>,
}

impl Default for Recents {
    fn default() -> Self {
        Self {
            on: true,
            list: Vec::new(),
            off: Vec::new(),
        }
    }
}

impl Recents {
    pub fn on(&self) -> bool {
        self.on
    }

    pub fn list(&self) -> &[Recent] {
        &self.list
    }

    /// Puts `recent` at the front. False when that changed nothing.
    pub fn add(&mut self, recent: Recent) -> bool {
        if !self.on || self.list.first() == Some(&recent) || recent.word().len() > LONGEST {
            return false;
        }
        self.list.retain(|other| !other.same_place(&recent));
        self.list.insert(0, recent);
        self.list.truncate(MOST);
        self.fit();
        true
    }

    /// The places that somebody took off the page, whether sessions are kept or not.
    pub fn off(&self) -> &[String] {
        &self.off
    }

    /// Takes `place` off the page. False when that changed nothing.
    pub fn take_off(&mut self, place: &str) -> bool {
        let word = written(place);
        let fits = word.len() < LONGEST && read(&word).is_some();
        if !fits || self.off.iter().any(|other| other == place) {
            return false;
        }
        self.off.insert(0, place.into());
        self.off.truncate(MOST_OFF);
        self.fit();
        true
    }

    /// All of them are on the page again.
    pub fn put_back(&mut self) {
        self.off.clear();
    }

    /// The places that are off the page are those of `other`.
    pub fn take_over_off(&mut self, other: &Self) {
        self.off.clone_from(&other.off);
        self.fit();
    }

    /// The sessions go before the places that are off.
    fn fit(&mut self) {
        while self.words().len() > ALL && self.off.pop().is_some() {}
    }

    pub fn clear(&mut self) {
        self.list.clear();
    }

    /// Switched off, nothing stays.
    pub fn switch(&mut self, on: bool) {
        self.on = on;
        if !on {
            self.clear();
        }
    }

    /// As it is kept: `on` or `off`, then a word for each, and one with `-` before it for each place off the page.
    pub fn words(&self) -> String {
        let switch = if self.on { "on" } else { "off" };
        std::iter::once(switch.to_owned())
            .chain(self.list.iter().map(Recent::word))
            .chain(self.off.iter().map(|place| format!("-{}", written(place))))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// From what [`Recents::words`] gave. A word that cannot be read is left out.
    pub fn from_words(words: &str) -> Self {
        let mut words = words.split(' ');
        let on = words.next() != Some("off");
        let mut kept = Self {
            on,
            ..Self::default()
        };
        for word in words {
            if let Some(place) = word.strip_prefix('-') {
                let place = read(place).filter(|place| !kept.off.contains(place));
                if kept.off.len() < MOST_OFF {
                    kept.off.extend(place);
                }
            } else if on
                && kept.list.len() < MOST
                && let Some(recent) = Recent::from_word(word)
                && !kept.list.iter().any(|other| other.same_place(&recent))
            {
                kept.list.push(recent);
            }
        }
        kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_kind_survives_storage_and_replaces_the_older_address_once() {
        let url = "file://some place";
        let mut kept = Recents::from_words("on a:file://some%20place -p:work");
        assert_eq!(kept.list(), [Recent::Address(url.into())]);
        for kind in [FileKind::Folder, FileKind::Page, FileKind::Other] {
            let file = Recent::File(url.into(), kind);
            assert!(kept.add(file.clone()));
            assert_eq!(kept.list(), [file]);
            assert_eq!(kept.list()[0].text(), url);
            let words = kept.words();
            assert!(is_kept(&words));
            assert_eq!(Recents::from_words(&words), kept);
        }
        let both = format!("{} a:file://some%20place", kept.words());
        assert_eq!(Recents::from_words(&both), kept);
    }

    #[test]
    fn a_file_kind_cannot_make_a_different_or_refused_address_a_local_file() {
        let kept = Recents::from_words(
            "on page:https://example.test/private file:file://bad%23path folder:shell://",
        );
        assert!(kept.list().is_empty());
    }

    #[test]
    fn what_is_kept_has_no_arguments_and_nothing_of_a_link_but_its_host() {
        for (typed, kept) in [
            (
                "https://example.test/reset/KEY?token=SECRET#SECRET",
                Some("https://example.test"),
            ),
            (
                "https://example.test:8443/a",
                Some("https://example.test:8443"),
            ),
            (
                "ssh://ada@example.test:2222",
                Some("ssh://ada@example.test:2222"),
            ),
            ("telnet://[::1]:2323", Some("telnet://[::1]:2323")),
            ("telnet://ada:SECRET@example.test", None),
            (
                "ftp://ada@example.test/pub/a b",
                Some("ftp://ada@example.test/pub/a b"),
            ),
            ("ftp://ada:SECRET@example.test/pub", None),
            ("ftp://ada:SEC/RET@example.test/pub", None),
            ("sftp://ada:SECRET@example.test/pub", None),
            ("sftp://ada:SEC/RET@example.test/pub", None),
            ("sshfs://ada:SECRET@example.test", None),
            ("shell://", Some("shell://")),
            ("shell://?program=x", None),
            ("https://ada:SECRET@example.test/", None),
            ("http://example.test/", None),
            ("work", None),
        ] {
            let is = Recent::address(typed);
            assert_eq!(is, kept.map(|k| Recent::Address(k.into())), "{typed}");
            // Nor does it come back from what somebody wrote there.
            let word = Recent::Address(typed.into()).word();
            assert_eq!(Recent::from_word(&word), is, "{typed}");
        }
    }

    #[test]
    fn the_newest_ten_stand_once_each_and_survive_being_kept() {
        let mut recents = Recents::default();
        for i in 0..12 {
            assert!(recents.add(Recent::Profile(format!("Größe {i} %|\"="))));
        }
        assert!(!recents.add(Recent::Profile("Größe 11 %|\"=".into())));
        assert!(recents.add(Recent::Profile("Größe 5 %|\"=".into())));
        assert!(recents.add(Recent::Wsl("Debian".into())));
        assert!(recents.add(Recent::Page(r"C:\Users\u b\index.html".into())));
        assert_eq!(recents.list().len(), MOST);
        assert_eq!(recents.list()[2].text(), "Größe 5 %|\"=");
        assert_eq!(recents.list()[1].text(), "WSL: Debian");
        let words = recents.words();
        assert!(is_kept(&words) && !words.contains('"'));
        assert_eq!(Recents::from_words(&words), recents);
        let long = Recent::Page("x".repeat(LONGEST));
        assert!(!recents.add(long));
        recents.clear();
        assert_eq!(recents.words(), "on");
    }

    #[test]
    fn switched_off_it_forgets_and_takes_nothing() {
        let mut recents = Recents::default();
        recents.add(Recent::Profile("work".into()));
        recents.switch(false);
        assert!(!recents.add(Recent::Profile("work".into())));
        assert_eq!(recents.words(), "off");
        assert_eq!(Recents::from_words("off p:work"), recents);
        recents.switch(true);
        assert!(recents.list().is_empty() && recents.add(Recent::Profile("work".into())));
    }

    #[test]
    fn places_off_the_page_stay_off_until_all_are_put_back() {
        let mut recents = Recents::default();
        recents.add(Recent::Folder(r"C:\a b".into()));
        assert_eq!(recents.list()[0].text(), r"Folder: C:\a b");
        assert!(recents.take_off("p:work") && recents.take_off(r"d:c:\größe"));
        assert!(!recents.take_off("p:work") && !recents.take_off(""));
        let words = recents.words();
        assert_eq!(words, "on d:C:%5ca%20b -d:c:%5cgr%c3%b6%c3%9fe -p:work");
        assert!(is_kept(&words));
        assert_eq!(Recents::from_words(&words), recents);
        // Neither forgetting the sessions nor keeping none brings them back.
        recents.clear();
        recents.switch(false);
        assert_eq!(recents.words(), "off -d:c:%5cgr%c3%b6%c3%9fe -p:work");
        assert_eq!(Recents::from_words(&recents.words()), recents);
        recents.put_back();
        assert_eq!(recents.words(), "off");
        // However many and long they are, the whole can be kept, and the sessions go first.
        let mut recents = Recents::default();
        for i in 0..70 {
            assert!(recents.take_off(&format!("{i}{}", "x".repeat(400))));
            recents.add(Recent::Page(format!("{i}{}", "y".repeat(900))));
        }
        assert_eq!(recents.list().len(), MOST);
        assert!(is_kept(&recents.words()) && recents.off()[0].starts_with("69"));
        for i in 0..70 {
            recents.take_off(&i.to_string());
        }
        assert!(recents.off().len() <= MOST_OFF);
    }

    #[test]
    fn words_that_cannot_be_read_are_left_out() {
        let kept = Recents::from_words(
            "on p:work x:a p: p:%zz p:%4 p:%+1 p:%0a w:-e w:Debian p p:work p:%ff",
        );
        let expected = [Recent::Profile("work".into()), Recent::Wsl("Debian".into())];
        assert_eq!(kept.list(), expected);
        for no in ["", "on p:\"", "on\np:a", "on p:ü"] {
            assert!(!is_kept(no), "{no:?}");
        }
    }
}
