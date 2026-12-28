//! What is there and was found, as the cards of the page of a new tab: one for each place, those used last first.
use super::kinds::{KINDS, Kind, folder_address, folder_path, folder_words, lent, place};
use crate::window::newtab::{FOLDER, WSL};
use xiu_core::controls::NewTabs;
use xiu_core::found::{Drive, Host, Places};
use xiu_core::profiles::Profile;
use xiu_core::recent::{FileKind, Recent, is_distribution};
use xiu_core::shell::Shell;

/// So many cards stand there before somebody asks for all.
pub(super) const MOST: usize = 12;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Card {
    /// Every name of the place. Two cards that share one are one card. The first is the name under which it is kept
    /// when it is taken off the page.
    pub keys: Vec<String>,
    pub kind: &'static str,
    pub name: String,
    /// What the line takes for it.
    pub words: String,
    /// The address that fills the parts of its kind.
    pub whole: Option<String>,
    /// The small line.
    pub detail: String,
    pub drive: bool,
    /// How full it is, in percent.
    pub full: Option<u8>,
    pub profile: bool,
    /// The digit that opens it from the empty line.
    pub digit: Option<usize>,
    /// Something is missing in its address, and has to be typed first.
    pub incomplete: bool,
    /// Somebody took it off the page.
    pub off: bool,
}

impl Card {
    /// The address that fills the parts of `kind`: its own, or for a computer of SSH that of its folders.
    pub fn whole_for(&self, kind: &str) -> Option<String> {
        let whole = self.whole.as_deref()?;
        if self.kind == kind {
            Some(whole.to_owned())
        } else {
            lent(kind, whole)
        }
    }

    /// The path of the folder that this card opens in the tab. None for the card of anything else, for all of the
    /// computer, and where the card starts the shell there itself.
    pub fn folder(&self) -> Option<String> {
        let opens = self.kind == "files" && !self.profile && !self.words.starts_with(FOLDER);
        let path = folder_path(&self.words);
        (opens && !path.is_empty()).then_some(path)
    }
}

/// One way to write a path.
fn path_key(path: &str) -> String {
    if cfg!(windows) {
        let path = path.replace('/', "\\").to_lowercase();
        path.trim_end_matches('\\').to_owned()
    } else {
        path.trim_end_matches('/').to_owned()
    }
}

/// The name of a folder of this computer. All of the computer, which has no path, is not the folder at the top.
fn folder_key(path: &str) -> String {
    if path.is_empty() {
        "here:".into()
    } else {
        format!("d:{}", path_key(path))
    }
}

/// The parts of an address, by the table.
fn parts(kind: &str, address: &str) -> Vec<String> {
    let kind = place(&KINDS, kind).map(|at| &KINDS[at]);
    kind.and_then(|kind| (kind.read)(address))
        .unwrap_or_default()
}

/// The name of a place, by the words that open it.
fn key(words: &str) -> String {
    if let Some(name) = words.strip_prefix(WSL) {
        return format!("w:{}", name.to_lowercase());
    }
    if let Some(path) = words.strip_prefix(FOLDER) {
        return format!("d:{}", path_key(path));
    }
    let or = |port: &str, usual: &str| if port.is_empty() { usual } else { port }.to_owned();
    match kind_of(words) {
        "ssh" => match parts("ssh", words).as_slice() {
            [user, computer, port] => {
                format!("ssh:{user}@{}:{}", computer.to_lowercase(), or(port, "22"))
            }
            _ => words.into(),
        },
        "telnet" => match parts("telnet", words).as_slice() {
            [computer, port] => {
                format!("telnet:{}:{}", computer.to_lowercase(), or(port, "23"))
            }
            _ => words.into(),
        },
        // One share however it is written, and whatever letters are large in it.
        "smb" => match parts("smb", words).as_slice() {
            [computer, share, folder] => {
                let folder = folder.trim_end_matches('/');
                format!("smb:{computer}/{share}/{folder}").to_lowercase()
            }
            _ => words.into(),
        },
        // The folder is one place, whether it opens in the tab or a shell starts in it.
        "files" => folder_key(&folder_path(words)),
        "file" => format!("f:{}", path_key(words)),
        _ => format!("a:{}", words.trim_end_matches('/')),
    }
}

/// The kind of an address or a path.
fn kind_of(words: &str) -> &'static str {
    match words.split_once("://") {
        Some(("ssh", _)) => "ssh",
        Some(("telnet", _)) => "telnet",
        Some(("sftp", _)) => "sftp",
        Some(("sshfs", _)) => "sshfs",
        Some(("ftp", _)) => "ftp",
        Some(("smb", _)) => "smb",
        _ if words.starts_with(r"\\") => "smb",
        Some(("file", _)) => "files",
        Some(("ntfs", _)) if cfg!(windows) => "files",
        Some(("wsl", _)) => "linux",
        Some(("shell", _)) => "shell",
        Some(("https" | "http", _)) => "site",
        _ if words.starts_with(WSL) => "linux",
        _ if words.starts_with(FOLDER) => "files",
        _ => "file",
    }
}

/// The kind and where it is.
fn detail(kind: &str, place_name: &str) -> String {
    let name = place(&KINDS, kind).map_or("", |at| KINDS[at].name);
    if place_name.is_empty() {
        name.into()
    } else {
        format!("{name} \u{b7} {place_name}")
    }
}

/// The last part of a path, or all of it where it has none.
fn last(path: &str) -> &str {
    let ends = if cfg!(windows) {
        &['/', '\\'][..]
    } else {
        &['/']
    };
    let short = path.trim_end_matches(ends);
    short
        .rsplit(ends)
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
}

/// The part of an address that says which computer. What follows can be somebody's key.
fn computer(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())]
}

fn of_profile(profile: &Profile) -> Card {
    let kind = kind_of(&profile.url);
    let args: Vec<&str> = profile.args.iter().map(String::as_str).collect();
    let whole = match (kind, args.as_slice()) {
        ("shell", _) => None,
        ("linux", ["-d", system]) => Some(format!("{WSL}{system}")),
        ("linux", ["-d", system, "-u", user]) => Some(format!("{WSL}{user}@{system}")),
        // What follows a website's computer is not shown, here as on the card.
        ("site", [])
            if profile
                .url
                .trim_end_matches('/')
                .ends_with(computer(&profile.url)) =>
        {
            Some(profile.url.clone())
        }
        ("site", _) => None,
        (_, []) => Some(profile.url.clone()),
        _ => None,
    };
    let mut keys = vec![format!("p:{}", profile.name)];
    keys.extend(whole.as_deref().map(key));
    if kind == "shell" && profile.program.is_empty() && args.is_empty() && profile.folder.is_empty()
    {
        keys.push(key("shell://"));
    }
    let mut at = match kind {
        "shell" if profile.program.is_empty() => "this account's".to_owned(),
        "shell" => last(&profile.program).to_owned(),
        "linux" => whole
            .as_deref()
            .and_then(|w| w.strip_prefix(WSL))
            .unwrap_or("")
            .to_owned(),
        "file" => profile.url.clone(),
        "files" => folder_path(&profile.url),
        "sftp" | "sshfs" | "ftp" | "smb" => behind_scheme(&profile.url).to_owned(),
        _ => computer(&profile.url).to_owned(),
    };
    if !profile.folder.is_empty() {
        at = format!("{at} \u{b7} {}", profile.folder);
    }
    Card {
        keys,
        kind,
        name: profile.name.clone(),
        words: profile.name.clone(),
        whole,
        detail: detail(kind, &at),
        profile: true,
        ..Card::default()
    }
}

/// An address without its scheme.
fn behind_scheme(address: &str) -> &str {
    address.split_once("://").map_or(address, |(_, rest)| rest)
}

/// What the small line of a folder says: where it is, and that a shell starts there where the card does that.
fn folder_at(words: &str, path: &str) -> String {
    if words.starts_with(FOLDER) {
        format!("shell in {path}")
    } else {
        path.to_owned()
    }
}

/// The card of a folder of this computer. It opens in the tab where an address can name it, and else the default
/// shell starts in it. Without a path it is all of the computer.
fn of_folder(path: &str) -> Card {
    // Half a path is what the address said, and opens as that does.
    let words = folder_words(path).unwrap_or_else(|_| folder_address(path));
    let (name, at) = if path.is_empty() {
        ("This computer".to_owned(), "drives and folders".to_owned())
    } else {
        (last(path).to_owned(), folder_at(&words, path))
    };
    Card {
        keys: vec![folder_key(path)],
        kind: "files",
        name,
        whole: Some(folder_address(path)),
        detail: detail("files", &at),
        words,
        ..Card::default()
    }
}

fn of_words(words: &str) -> Card {
    let kind = kind_of(words);
    if kind == "files" {
        let path = words.strip_prefix(FOLDER).map(str::to_owned);
        return of_folder(&path.unwrap_or_else(|| folder_path(words)));
    }
    let (name, at) = match kind {
        "linux" => match words.strip_prefix(WSL) {
            Some(system) => (system.to_owned(), String::new()),
            None => ("Linux".into(), "your default system".into()),
        },
        "shell" => ("This account's shell".into(), String::new()),
        "file" => (last(words).into(), words.into()),
        "sftp" | "sshfs" | "ftp" => {
            let parts = parts(kind, words);
            let name = parts.get(1).cloned().unwrap_or_default();
            // The folder is what one comes for. An address with a password is never kept, so none is here.
            (name, behind_scheme(words).into())
        }
        "smb" => {
            let parts = parts("smb", words);
            let named = |at: usize| parts.get(at).filter(|part| !part.is_empty());
            // The folder, else the share, else the computer with all its shares.
            let folder = named(2).map(|folder| last(folder).to_owned());
            let name = folder.or(named(1).cloned()).or(named(0).cloned());
            let at = behind_scheme(words).trim_start_matches('\\');
            (name.unwrap_or_default(), at.replace('\\', "/"))
        }
        "ssh" => {
            let parts = parts("ssh", words);
            let name = parts.get(1).cloned().unwrap_or_default();
            (name, computer(words).into())
        }
        _ => (computer(words).into(), computer(words).into()),
    };
    Card {
        keys: vec![key(words)],
        kind,
        name,
        words: words.into(),
        whole: Some(words.into()),
        detail: detail(kind, &at),
        ..Card::default()
    }
}

/// Keep the original address for a click, including the name of a file to
/// select. Its parent can have a card of its own. No filesystem lookups here.
fn of_file(url: &str, target: FileKind) -> Card {
    let path = folder_path(url);
    if target == FileKind::Folder {
        return of_folder(&path);
    }
    let page = target == FileKind::Page;
    let kind = if page { "file" } else { "files" };
    let mut keys = vec![key(url)];
    if page {
        // A page opened by path and later by address is still one page.
        keys.push(format!("f:{}", path_key(&path)));
    }
    Card {
        keys,
        kind,
        name: last(&path).into(),
        words: url.into(),
        whole: Some(url.into()),
        detail: detail(kind, &path),
        ..Card::default()
    }
}

fn of_host(host: &Host) -> Card {
    let address = host.address();
    let mut card = of_words(&address);
    let real = host.real_address();
    let other = key(&real);
    if !card.keys.contains(&other) {
        card.keys.push(other);
    }
    card.name = host.name.clone();
    card.detail = detail("ssh", computer(&real));
    card.incomplete = host.user.is_none();
    card
}

fn of_drive(drive: &Drive) -> Card {
    let mut card = of_words(&format!("{FOLDER}{}", drive.path));
    let short = drive.path.trim_end_matches('\\');
    card.name = match (drive.label.as_str(), drive.far) {
        ("", true) => format!("Network drive {short}"),
        ("", false) => format!("Drive {short}"),
        (label, _) => format!("{label} ({short})"),
    };
    card.drive = true;
    card.full = drive.room.filter(|room| room.all > 0).map(|room| {
        let used = room.all.saturating_sub(room.free) as f64 / room.all as f64;
        (used * 100.).round() as u8
    });
    if let Some(full) = card.full {
        let at = folder_at(&card.words, &drive.path);
        card.detail = detail("files", &format!("{full} % full \u{b7} {at}"));
    }
    card
}

/// What a person set or did. The page follows it at once, and what was found when nothing is under the pointer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Mine {
    profiles: Vec<Card>,
    recents: String,
    /// New tabs skip this page.
    pub skipped: bool,
    pub light: bool,
    pub contrast: bool,
}

/// What the page tells of the window. It is written anew when this changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Model {
    pub mine: Mine,
    /// In the order of the page, and those that are off it, too.
    pub cards: Vec<Card>,
    /// The name of the default profile.
    pub default: String,
    /// Whether there are last sessions to forget.
    pub recents: bool,
    /// Whether this computer has Linux systems, or may have.
    pub systems: bool,
}

/// Adds a card, or its names to the one of the same place.
fn add(all: &mut Vec<Card>, card: Card) {
    let same = |other: &&mut Card| other.keys.iter().any(|key| card.keys.contains(key));
    match all.iter_mut().find(same) {
        Some(one) => {
            for key in card.keys {
                if !one.keys.contains(&key) {
                    one.keys.push(key);
                }
            }
            one.full = one.full.or(card.full);
            one.drive |= card.drive;
        }
        None => all.push(card),
    }
}

impl Model {
    pub fn of(shell: &Shell, found: &Places, light: bool, contrast: bool) -> Self {
        let set = shell.profiles();
        let default = set.default_name();
        let (first, others): (Vec<_>, Vec<_>) = set.all().iter().partition(|p| p.name == default);
        let ordered = first.into_iter().chain(others);
        // Each profile has its card, even where two of them go to one place.
        let mut all: Vec<Card> = ordered.map(of_profile).collect();
        for (at, card) in all.iter_mut().enumerate() {
            card.digit = Some(at + 1).filter(|digit| *digit <= 9);
            if at == 0 {
                card.detail = format!("Default \u{b7} {}", card.detail);
            }
        }
        let profiles = all.clone();
        let offers = shell.offers();
        let mut systems = offers.is_none();
        for offer in offers.unwrap_or_default() {
            let name = offer.label.strip_prefix(WSL);
            if offer.url == "wsl://" && name.is_some_and(is_distribution) {
                systems = true;
                add(&mut all, of_words(&offer.label));
            }
        }
        for host in &found.hosts {
            add(&mut all, of_host(host));
        }
        if let Some(home) = &found.home {
            let mut card = of_words(&format!("{FOLDER}{home}"));
            card.name = "Home folder".into();
            add(&mut all, card);
        }
        for drive in found.drives() {
            add(&mut all, of_drive(&drive));
        }
        // Only those that this computer is connected to. Nothing looks around the network for more.
        for share in &found.shares {
            add(&mut all, of_words(share));
        }
        // Without a profile that is one, this computer has a shell all the same.
        if !all.iter().any(|card| card.kind == "shell") {
            add(&mut all, of_words("shell://"));
        }
        let recents = shell.recents();
        let mut cards: Vec<Card> = Vec::new();
        for recent in recents.list() {
            let key = match recent {
                Recent::Profile(name) => format!("p:{name}"),
                other => key(&other.text()),
            };
            let known = all.iter().position(|card| card.keys.contains(&key));
            match (known, recent) {
                (Some(at), _) => cards.push(all.remove(at)),
                // It is in the list above already, or its profile has gone.
                (None, Recent::Profile(_)) => {}
                (None, Recent::File(url, target)) => add(&mut cards, of_file(url, *target)),
                (None, other) => add(&mut cards, of_words(&other.text())),
            }
        }
        cards.extend(all);
        for card in &mut cards {
            card.off = card.keys.iter().any(|key| recents.off().contains(key));
        }
        Self {
            mine: Mine {
                profiles,
                recents: recents.words(),
                skipped: shell.new_tabs() == NewTabs::Default,
                light,
                contrast,
            },
            cards,
            default: default.into(),
            recents: recents.on() && !recents.list().is_empty(),
            systems,
        }
    }

    /// While somebody looks at the page, what stands there stays where it is, and what is new comes behind it.
    pub fn stay_as(&mut self, old: &Self) {
        let mut left = std::mem::take(&mut self.cards);
        for was in &old.cards {
            let same = |card: &Card| card.keys.iter().any(|key| was.keys.contains(key));
            // Two profiles can go to one place, so the first name counts before the others.
            let first = left
                .iter()
                .position(|card| card.keys.first() == was.keys.first());
            if let Some(at) = first.or_else(|| left.iter().position(same)) {
                self.cards.push(left.remove(at));
            }
        }
        self.cards.extend(left);
    }

    /// The numbers of the cards on the page.
    pub fn shown(&self) -> impl Iterator<Item = usize> {
        let on = |(at, card): (usize, &Card)| (!card.off).then_some(at);
        self.cards.iter().enumerate().filter_map(on)
    }

    /// The numbers of the places of a kind.
    pub fn of_kind(&self, kind: &Kind) -> Vec<usize> {
        let is = |at: &usize| {
            let card = &self.cards[*at];
            card.kind == kind.id || card.whole_for(kind.id).is_some()
        };
        (0..self.cards.len()).filter(is).collect()
    }

    /// The profiles in the order of their digits.
    pub fn profiles(&self) -> impl Iterator<Item = &str> {
        self.mine.profiles.iter().map(|card| card.name.as_str())
    }

    /// What has the typed text in its address or its name, each once: profiles, then the others.
    pub fn suggestions(&self, typed: &str, most: usize) -> Vec<String> {
        let typed = typed.to_lowercase();
        let mut out: Vec<String> = Vec::new();
        let (first, then): (Vec<_>, Vec<_>) = self.cards.iter().partition(|card| card.profile);
        for card in first.into_iter().chain(then) {
            let has = |text: &str| text.to_lowercase().contains(&typed);
            if out.len() < most && (has(&card.words) || has(&card.name)) {
                out.push(card.words.clone());
            }
        }
        out
    }

    /// The card that is meant by a whole name, or by its words.
    pub fn named(&self, typed: &str) -> Option<usize> {
        let find = |is: &dyn Fn(&Card) -> bool| self.cards.iter().position(is);
        find(&|card| card.words == typed)
            // Half a path has another meaning, and nobody gets a session that is not secret by a name alone.
            .or_else(|| {
                find(&|card| card.name == typed && !["file", "telnet", "ftp"].contains(&card.kind))
            })
    }

    /// The number that the card `at` of `old` has here.
    pub fn number_of(&self, old: &Self, at: usize) -> Option<usize> {
        let was = &old.cards.get(at)?.keys;
        let first = self
            .cards
            .iter()
            .position(|card| card.keys.first() == was.first());
        let same = |card: &Card| card.keys.iter().any(|key| was.contains(key));
        first.or_else(|| self.cards.iter().position(same))
    }
}
