//! Trusted questions are display data. The app retains clipboard contents and
//! the closer's choices until the user answers through chrome.
use crate::menu::{Action, Capability, Identity, Menu, MenuItem, Reserved, Scope};
use crate::profiles::NewStart;
use std::fmt::Write;

fn visible(text: &str) -> String {
    let mut shown = String::new();
    for c in text.chars() {
        match c {
            '\0'..='\u{1f}' => {
                shown.push('^');
                shown.push(char::from(c as u8 + b'@'));
            }
            '\u{7f}' => shown.push_str("^?"),
            // C1 and directional formatting could disguise the trusted words.
            '\u{80}'..='\u{9f}'
            | '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => {
                write!(shown, "\\u{{{:x}}}", c as u32).unwrap();
            }
            _ => shown.push(c),
        }
    }
    shown
}

fn choice(
    id: &'static str,
    label: &'static str,
    action: Action,
    cap: Option<Capability>,
) -> MenuItem {
    let mut item = MenuItem::new(id, label, Scope::Tab, action);
    item.capability = cap;
    item
}

pub fn paste(first_line: &str, lines: usize) -> Menu {
    Menu::new(
        Identity::Reserved(Reserved::Trust),
        vec![format!("Paste {lines} lines?"), visible(first_line)],
        vec![
            choice(
                "xiu.q.paste.paste",
                "Paste",
                Action::Paste,
                Some(Capability::SendInput),
            ),
            choice("xiu.q.paste.cancel", "Cancel", Action::Cancel, None),
        ],
        1,
    )
}

pub fn oversize(bytes: usize) -> Menu {
    notice(format!(
        "Paste is {bytes} bytes. The limit is 1 MiB (1048576 bytes)."
    ))
}

/// A separate identity keeps the paste shortcut and preview handling out of
/// a keyboard consent request. Escape and the initial Enter both decline.
pub fn keyboard(words: &str) -> Menu {
    Menu::new(
        Identity::Reserved(Reserved::Keyboard),
        vec![visible(words)],
        vec![
            choice(
                "xiu.q.keyboard.allow",
                "Allow",
                Action::AllowKeyboard,
                Some(Capability::SendInput),
            ),
            choice("xiu.q.keyboard.cancel", "Cancel", Action::Cancel, None),
        ],
        1,
    )
}

/// The marks of `text` that take no room, or look like a space and are none, as numbers. Whoever
/// answers has to see the whole command.
fn plain(text: &str) -> String {
    let mut shown = String::new();
    for c in visible(text).chars() {
        let hidden = matches!(c, '\u{ad}' | '\u{34f}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200d}' | '\u{2060}'..='\u{206f}' | '\u{2800}'
            | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{e0000}'..='\u{e0fff}');
        if hidden || (c.is_whitespace() && c != ' ') {
            write!(shown, "\\u{{{:x}}}", c as u32).unwrap();
        } else {
            shown.push(c);
        }
    }
    shown
}

/// Whether profiles may start `starts` from now on. Escape and the first Enter leave them as they
/// are.
pub fn program(starts: &[NewStart]) -> Menu {
    let mut lines = vec![
        "Let a profile start this?".to_owned(),
        "A program or a paste asks, not the settings.".into(),
    ];
    for start in starts {
        lines.push(format!("{}: {}", start.name, plain(&start.command)));
        if !start.folder.is_empty() {
            lines.push(format!("in {}", plain(&start.folder)));
        }
        match (start.default, start.startup) {
            (true, true) => lines.push("with the window and in every new tab".into()),
            (true, false) => lines.push("in every new tab".into()),
            (false, true) => lines.push("with the window".into()),
            (false, false) => {}
        }
    }
    let mut menu = Menu::new(
        Identity::Reserved(Reserved::Program),
        lines,
        vec![
            choice(
                "xiu.q.program.allow",
                "Allow it",
                Action::AllowProgram,
                None,
            ),
            choice(
                "xiu.q.program.cancel",
                "Leave as it is",
                Action::Cancel,
                None,
            ),
        ],
        1,
    );
    for item in &mut menu.items {
        item.scope = Scope::Window;
    }
    menu
}

/// Only a complete OpenSSH fingerprint may be approved. A malformed or
/// unsupported prompt still has a safe way out.
pub fn ssh_key(endpoint: &str, fingerprint: Option<&str>) -> Menu {
    let mut accept = choice(
        "xiu.q.ssh.trust",
        "Trust and continue",
        Action::TrustSshKey,
        Some(Capability::SendInput),
    );
    if fingerprint.is_none() {
        accept.enabled = Err("Fingerprint unavailable");
    }
    Menu::new(
        Identity::Reserved(Reserved::SshKey),
        vec![
            format!("Unknown SSH host {}", visible(endpoint)),
            "Verify this fingerprint independently.".into(),
            visible(fingerprint.unwrap_or("Cancel and check the host outside Xiu.")),
        ],
        vec![
            accept,
            choice("xiu.q.ssh.cancel", "Cancel", Action::Cancel, None),
        ],
        1,
    )
}

pub fn close(words: impl Into<String>, choices: &[Action], default: Action) -> Menu {
    let items: Vec<_> = choices
        .iter()
        .filter_map(|&action| {
            let (id, label) = match action {
                Action::InterruptAndClose => ("xiu.q.close.interrupt", "Interrupt and close"),
                Action::CloseNow => ("xiu.q.close.now", "Close now"),
                Action::EndForcibly => ("xiu.q.close.force", "End forcibly"),
                Action::Cancel => ("xiu.q.close.cancel", "Cancel"),
                _ => return None,
            };
            Some(choice(
                id,
                label,
                action,
                (action != Action::Cancel).then_some(Capability::Close),
            ))
        })
        .collect();
    let focus = items.iter().position(|i| i.action == default).unwrap_or(0);
    Menu::new(
        Identity::Reserved(Reserved::End),
        vec![visible(&words.into())],
        items,
        focus,
    )
}

pub fn left_behind(names: &[String]) -> Menu {
    Menu::new(
        Identity::Reserved(Reserved::End),
        vec![format!(
            "The shell exited. Still running: {}",
            visible(&names.join(", "))
        )],
        vec![
            choice(
                "xiu.q.left.close",
                "Close them",
                Action::CloseThem,
                Some(Capability::Close),
            ),
            choice("xiu.q.left.keep", "Keep the tab", Action::KeepTab, None),
        ],
        1,
    )
}

/// A link whose text shows one web site and that leads to another. `address` is the whole real address.
pub fn link(shown: &str, real: &str, address: &str) -> Menu {
    Menu::new(
        Identity::Reserved(Reserved::Notice),
        vec![
            format!(
                "The text says {}, the link goes to {}",
                visible(shown),
                visible(real)
            ),
            visible(address),
        ],
        vec![
            choice("xiu.q.link.open", "Open link", Action::OpenLink, None),
            choice("xiu.q.link.cancel", "Cancel", Action::Cancel, None),
        ],
        1,
    )
}

pub fn notice(text: impl Into<String>) -> Menu {
    Menu::new(
        Identity::Reserved(Reserved::Notice),
        vec![visible(&text.into())],
        vec![choice("xiu.q.notice.ok", "OK", Action::Ok, None)],
        0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::{MenuKey, MenuOutcome, key};

    #[test]
    fn paste_preview_escapes_controls_and_escape_declines_even_from_paste() {
        let mut menu = paste("a\u{1b}[mb\t\u{7f}\u{9b}\u{202e}", 7);
        assert_eq!(
            menu.title_lines,
            ["Paste 7 lines?", "a^[[mb^I^?\\u{9b}\\u{202e}"]
        );
        assert_eq!(menu.identity, Identity::Reserved(Reserved::Trust));
        assert_eq!(
            key(&mut menu, MenuKey::Enter),
            MenuOutcome::Activate(Action::Cancel)
        );
        key(&mut menu, MenuKey::Up);
        assert_eq!(menu.items[menu.focus].action, Action::Paste);
        assert_eq!(
            key(&mut menu, MenuKey::Escape),
            MenuOutcome::Activate(Action::Cancel)
        );
    }

    #[test]
    fn a_new_program_is_shown_whole_and_no_first_key_allows_it() {
        let start = |command: &str, folder: &str, default, startup| NewStart {
            name: "work".into(),
            command: command.into(),
            folder: folder.into(),
            default,
            startup,
        };
        let long = format!("cat {}", "x".repeat(900));
        let mut menu = program(&[
            start(
                "cat \u{200b}a\u{a0}\u{feff}\u{202e}b  c",
                "a\u{2060}b",
                true,
                true,
            ),
            start(&long, "", false, true),
        ]);
        let shown = &menu.title_lines[2..];
        assert_eq!(
            shown[..3],
            [
                r"work: cat \u{200b}a\u{a0}\u{feff}\u{202e}b  c",
                r"in a\u{2060}b",
                "with the window and in every new tab",
            ]
        );
        assert_eq!(shown[3], format!("work: {long}"));
        let layout = crate::menu::layout(
            &menu,
            (800, 600),
            crate::grid::CellSize {
                width: 8,
                height: 16,
            },
            1.0,
            crate::menu::Anchor::Center,
            |_| 1,
        );
        assert_eq!(layout.title_text.concat(), menu.title_lines.concat());
        assert_eq!(layout.rows.len(), 2);
        // Whoever goes on typing gives the answer no, or none.
        for ch in "allow it".chars() {
            assert_eq!(key(&mut menu, MenuKey::TypeAhead(ch, 1)), MenuOutcome::Stay);
        }
        for answer in [MenuKey::Enter, MenuKey::Space, MenuKey::Escape] {
            assert_eq!(
                key(&mut menu, answer),
                MenuOutcome::Activate(Action::Cancel)
            );
        }
        key(&mut menu, MenuKey::Up);
        assert_eq!(
            key(&mut menu, MenuKey::Enter),
            MenuOutcome::Activate(Action::AllowProgram)
        );
    }

    #[test]
    fn a_link_question_names_both_sites_and_enter_and_escape_decline() {
        let mut menu = link("a.test", "b.test", "https://b.test/\u{202e}x");
        assert_eq!(
            menu.title_lines,
            [
                "The text says a.test, the link goes to b.test",
                "https://b.test/\\u{202e}x"
            ]
        );
        for decline in [MenuKey::Enter, MenuKey::Escape] {
            assert_eq!(
                key(&mut menu, decline),
                MenuOutcome::Activate(Action::Cancel)
            );
        }
        key(&mut menu, MenuKey::Up);
        assert_eq!(
            key(&mut menu, MenuKey::Enter),
            MenuOutcome::Activate(Action::OpenLink)
        );
    }

    #[test]
    fn close_retains_only_the_offered_choices_and_the_closers_default() {
        let offered = [Action::CloseNow, Action::Cancel];
        let menu = close("program", &offered, Action::CloseNow);
        assert_eq!(menu.identity, Identity::Reserved(Reserved::End));
        assert_eq!(
            menu.items.iter().map(|i| i.action).collect::<Vec<_>>(),
            offered
        );
        assert_eq!(menu.items[menu.default].action, Action::CloseNow);
        let mut left = left_behind(&["job".into()]);
        assert!(left.title_lines[0].contains("job"));
        assert_eq!(
            key(&mut left, MenuKey::Escape),
            MenuOutcome::Activate(Action::KeepTab)
        );
        let large = oversize(2_000_000);
        assert_eq!(large.identity, Identity::Reserved(Reserved::Notice));
        assert!(large.title_lines[0].contains("2000000"));
        assert!(large.title_lines[0].contains("1 MiB"));
        assert_eq!(large.items.len(), 1);
        assert_eq!(large.items[0].action, Action::Ok);
    }
}
