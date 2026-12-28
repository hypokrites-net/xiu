//! What can be chosen for a `telnet://` session, in a profile's words and in the menu of its tab. No I/O.

use crate::menu::{Action, MenuItem, Scope};
use crate::session_url::Refusal;
use std::net::Ipv6Addr;

/// Where none is given.
pub const PORT: u16 = 23;

/// What stands on the other side of a [`crate::menu::MenuItem`] that is chosen, and of one that is not.
const MARKS: [char; 2] = ['○', '●'];

/// The host and the port of what follows `telnet://`. A host is a name, an IPv4 address, or an IPv6 one in brackets.
pub fn endpoint(body: &str) -> Result<(&str, u16), Refusal> {
    // Before all else: what stands before it can be a password, and nothing is said of it but this.
    if body.contains('@') {
        return Err(Refusal::Login);
    }
    endpoint_or(body.strip_suffix('/').unwrap_or(body), PORT)
}

/// The host and the port, `usual` where none is given.
pub(crate) fn endpoint_or(body: &str, usual: u16) -> Result<(&str, u16), Refusal> {
    let (host, rest) = match body.strip_prefix('[') {
        Some(inside) => {
            let (host, rest) = inside.split_once(']').ok_or(Refusal::Syntax)?;
            host.parse::<Ipv6Addr>().map_err(|_| Refusal::Syntax)?;
            (host, rest)
        }
        None => {
            let (host, rest) = body.split_at(body.find(':').unwrap_or(body.len()));
            let plain = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
            if host.is_empty()
                || host.len() > 253
                || host.starts_with('-')
                || !host.bytes().all(plain)
            {
                return Err(Refusal::Syntax);
            }
            (host, rest)
        }
    };
    let port = match rest.strip_prefix(':') {
        None if rest.is_empty() => usual,
        Some(digits) if digits.bytes().all(|b| b.is_ascii_digit()) => digits
            .parse()
            .ok()
            .filter(|port| *port != 0)
            .ok_or(Refusal::Syntax)?,
        _ => return Err(Refusal::Syntax),
    };
    Ok((host, port))
}

/// What the Enter key sends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Enter {
    /// As the protocol says: CR LF, and CR alone once both sides send eight bits as they are.
    #[default]
    Standard,
    CrLf,
    /// CR, with the NUL behind it that the protocol wants.
    Cr,
    Lf,
}

/// Whether Xiu itself shows what is typed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Echo {
    /// While the server does not say that it does.
    #[default]
    Auto,
    On,
    Off,
}

/// The first of [`SETS`], and the only one that needs no table.
pub const UTF_8: &str = "utf-8";

/// The sets of letters by their names. None of them changes its meaning in the middle of a line.
pub const SETS: [&str; 16] = [
    UTF_8,
    "windows-1252",
    "iso-8859-2",
    "iso-8859-5",
    "iso-8859-7",
    "iso-8859-15",
    "windows-1250",
    "windows-1251",
    "koi8-r",
    "koi8-u",
    "ibm866",
    "shift_jis",
    "euc-jp",
    "euc-kr",
    "gbk",
    "big5",
];

/// How a session is held with its server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choices {
    pub enter: Enter,
    pub echo: Echo,
    /// One of [`SETS`].
    pub set: &'static str,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            enter: Enter::default(),
            echo: Echo::default(),
            set: UTF_8,
        }
    }
}

impl Choices {
    /// From the arguments of a profile: `--enter crlf`, `--echo off`, `--text koi8-r`, each at most once.
    pub fn from_args(args: &[String]) -> Option<Self> {
        let mut choices = Self::default();
        let mut seen: Vec<&str> = Vec::new();
        for pair in args.chunks(2) {
            let [name, value] = pair else { return None };
            if seen.contains(&name.as_str()) {
                return None;
            }
            seen.push(name);
            match (name.as_str(), value.as_str()) {
                ("--enter", "crlf") => choices.enter = Enter::CrLf,
                ("--enter", "cr") => choices.enter = Enter::Cr,
                ("--enter", "lf") => choices.enter = Enter::Lf,
                ("--echo", "on") => choices.echo = Echo::On,
                ("--echo", "off") => choices.echo = Echo::Off,
                ("--text", set) => {
                    choices.set = SETS.iter().find(|known| set.eq_ignore_ascii_case(known))?;
                }
                _ => return None,
            }
        }
        Some(choices)
    }
}

/// What can be asked for in the menu of a telnet tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Break,
    AreYouThere,
    Enter(Enter),
    Echo(Echo),
    Set(&'static str),
    /// Ends the connection, or the attempt at one.
    HangUp,
}

/// How far a connection is, for its menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Connecting,
    Connected,
    Over,
}

/// The row of a tab's menu that leads to what is telnet's own. `sets` are those of [`SETS`] that this Xiu has.
pub fn menu_item(now: Choices, stage: Stage, sets: &[&'static str]) -> MenuItem {
    let row = |id, label: &str, ask| MenuItem::new(id, label, Scope::Tab, Action::Telnet(ask));
    let one_of = |id, label: &str, ask, chosen: bool| {
        let mut row = row(id, label, ask).switches(label, chosen);
        row.glyph = Some(MARKS[usize::from(chosen)]);
        row
    };
    let leads = |id, label: &str, children| {
        let mut row = MenuItem::new(id, label, Scope::Tab, Action::Submenu);
        row.children = children;
        row
    };
    let mut items = vec![
        row("xiu.telnet.break", "Send Break", Ask::Break),
        row(
            "xiu.telnet.there",
            "Ask \"Are you there?\"",
            Ask::AreYouThere,
        ),
    ];
    if stage != Stage::Connected {
        for item in &mut items {
            item.enabled = Err("not connected");
        }
    }
    let enter = [
        ("xiu.telnet.enter", "As the protocol says", Enter::Standard),
        ("xiu.telnet.enter.crlf", "CR LF", Enter::CrLf),
        ("xiu.telnet.enter.cr", "CR", Enter::Cr),
        ("xiu.telnet.enter.lf", "LF", Enter::Lf),
    ];
    let enter = enter.map(|(id, label, to)| one_of(id, label, Ask::Enter(to), now.enter == to));
    items.push(leads("xiu.telnet.enters", "Enter sends", enter.to_vec()));
    let echo = [
        (
            "xiu.telnet.echo",
            "When the server does not show it",
            Echo::Auto,
        ),
        ("xiu.telnet.echo.on", "Always", Echo::On),
        ("xiu.telnet.echo.off", "Never", Echo::Off),
    ];
    let echo = echo.map(|(id, label, to)| one_of(id, label, Ask::Echo(to), now.echo == to));
    items.push(leads(
        "xiu.telnet.echoes",
        "Xiu shows what you type",
        echo.to_vec(),
    ));
    let sets = sets
        .iter()
        .map(|&set| one_of(set, set, Ask::Set(set), now.set == set));
    items.push(leads("xiu.telnet.sets", "Letters", sets.collect()));
    let (label, over) = match stage {
        Stage::Connecting => ("Stop connecting", false),
        Stage::Connected => ("Disconnect", false),
        Stage::Over => ("Disconnect", true),
    };
    let mut end = row("xiu.telnet.end", label, Ask::HangUp);
    if over {
        end.enabled = Err("not connected");
    }
    items.push(end);
    leads("xiu.telnet", "Telnet", items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::{Identity, Menu, MenuOutcome, activate};

    #[test]
    fn an_address_has_a_host_and_perhaps_a_port() {
        for (body, expected) in [
            ("box", ("box", 23)),
            ("box/", ("box", 23)),
            ("box-1.example.test:2323", ("box-1.example.test", 2323)),
            ("192.0.2.7:65535", ("192.0.2.7", 65535)),
            ("[2001:db8::1]", ("2001:db8::1", 23)),
            ("[::1]:7000", ("::1", 7000)),
        ] {
            assert_eq!(endpoint(body), Ok(expected), "{body}");
        }
        for body in [
            "",
            "/",
            ":23",
            "-x",
            "box:",
            "box:0",
            "box:65536",
            "box:+23",
            "box:23:24",
            "box/path",
            "box//",
            "box?x",
            "box#x",
            "bo x",
            "bö",
            "a%20b",
            "::1",
            "[::1",
            "[::1]x",
            "[box]",
            "[]",
        ] {
            assert_eq!(endpoint(body), Err(Refusal::Syntax), "{body}");
        }
        assert_eq!(endpoint(&"a".repeat(254)), Err(Refusal::Syntax));
    }

    #[test]
    fn an_address_with_a_name_or_a_password_is_refused_as_such() {
        for body in [
            "ada@box",
            "ada:secret@box:23",
            "@box",
            "box@",
            "ada:se/cr et@box",
        ] {
            assert_eq!(endpoint(body), Err(Refusal::Login), "{body}");
        }
    }

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn a_profile_chooses_with_words_and_nothing_else_passes() {
        assert_eq!(Choices::from_args(&[]), Some(Choices::default()));
        let all = Choices::from_args(&words("--text KOI8-R --echo off --enter cr"));
        let expected = Choices {
            enter: Enter::Cr,
            echo: Echo::Off,
            set: "koi8-r",
        };
        assert_eq!(all, Some(expected));
        for no in [
            "--echo",
            "--echo maybe",
            "--echo on --echo off",
            "--text iso-2022-jp",
            "--text",
            "-4",
            "on --echo",
        ] {
            assert_eq!(Choices::from_args(&words(no)), None, "{no}");
        }
    }

    #[test]
    fn the_menu_shows_what_is_chosen_and_offers_only_what_can_be_done_now() {
        let now = Choices {
            echo: Echo::Off,
            ..Choices::default()
        };
        let item = menu_item(now, Stage::Connected, &SETS[..2]);
        let mut menu = Menu::new(Identity::Menu, Vec::new(), vec![item], 0);
        assert_eq!(activate(&mut menu, 0), MenuOutcome::Stay);
        let labels = |menu: &Menu| -> Vec<String> {
            menu.items.iter().map(|item| item.label.clone()).collect()
        };
        assert_eq!(
            labels(&menu),
            [
                "Send Break",
                "Ask \"Are you there?\"",
                "Enter sends",
                "Xiu shows what you type",
                "Letters",
                "Disconnect"
            ]
        );
        let ask = |ask| MenuOutcome::Activate(Action::Telnet(ask));
        assert_eq!(activate(&mut menu, 0), ask(Ask::Break));
        assert_eq!(activate(&mut menu, 1), ask(Ask::AreYouThere));
        assert_eq!(activate(&mut menu, 5), ask(Ask::HangUp));
        assert_eq!(activate(&mut menu, 3), MenuOutcome::Stay);
        let on: Vec<_> = menu.items.iter().map(|i| i.spoken.checked).collect();
        assert_eq!(on, [Some(false), Some(false), Some(true)]);
        assert_eq!(activate(&mut menu, 1), ask(Ask::Echo(Echo::On)));

        let off = |stage| {
            let item = menu_item(now, stage, &SETS);
            let rows = item.children.iter().filter(|i| i.enabled.is_err());
            (rows.count(), item.children[5].label.clone())
        };
        assert_eq!(off(Stage::Connected), (0, "Disconnect".into()));
        assert_eq!(off(Stage::Connecting), (2, "Stop connecting".into()));
        assert_eq!(off(Stage::Over), (3, "Disconnect".into()));
    }
}
