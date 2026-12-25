//! Who may change what a profile starts: a hand at once, anyone else after an answer.
use super::super::{Key, ShellInfo};
use super::*;
use crate::profiles::Profile;

fn shell() -> Shell {
    let mut shell = Shell::new(ShellInfo {
        version: "1".into(),
        renderer: "test".into(),
        adapter: String::new(),
        account: "test".into(),
    });
    shell.set_overlay(true);
    shell
}

fn hand(shell: &mut Shell, line: &str) {
    shell.key(Key::Text(line.into()));
    shell.key(Key::Enter);
}

/// As `xiu` does it from another program.
fn wire(shell: &mut Shell, line: &str) -> Result<String, &'static str> {
    let args: Vec<_> = line.splitn(4, ' ').map(String::from).collect();
    Context::profile(shell, parse(&args).unwrap())
}

fn work(shell: &Shell) -> &Profile {
    shell.profiles().get("work").unwrap()
}

/// `work` starts `cat a`, by hand, and nothing waits.
fn with_program() -> Shell {
    let mut shell = shell();
    for line in ["new work", "set work program cat", "set work args a"] {
        hand(&mut shell, &format!("profile {line}"));
    }
    assert_eq!(work(&shell).command().unwrap(), "cat a");
    assert!(shell.asked.is_empty());
    shell.take_profile_change();
    shell
}

#[test]
fn a_hand_changes_a_program_at_once_and_another_program_only_after_a_yes() {
    for line in [
        "set work program dog",
        "set work args b",
        "set work args -",
        "set work folder elsewhere",
        "set work default on",
        "set work startup default,work",
        "set work name other",
        "set default program dog",
    ] {
        let mut shell = with_program();
        let before = shell.profiles().clone();
        assert_eq!(wire(&mut shell, line), Err(ASKS), "{line}");
        assert_eq!(shell.profiles(), &before);
        assert_eq!(shell.take_profile_change(), None);
        let shown = shell.asked_starts();
        assert_eq!(shown.len(), 1, "{line}");
        assert!(shell.answer_asked(&shown, false));
        assert_eq!(shell.profiles(), &before, "no is no");
        assert!(shell.asked_starts().is_empty());

        assert_eq!(wire(&mut shell, line), Err(ASKS));
        assert!(shell.answer_asked(&shown, true));
        let after = shell.profiles().clone();
        assert_ne!(after, before);
        assert!(shell.asked.is_empty());
        assert!(shell.take_profile_change().is_some(), "it is kept");

        let mut same = with_program();
        hand(&mut same, &format!("profile {line}"));
        assert_eq!(same.profiles(), &after, "{line}");
        assert!(same.asked.is_empty());
    }
}

#[test]
fn what_starts_nothing_new_needs_no_answer() {
    let mut shell = with_program();
    for line in [
        "list",
        "show work",
        "new more",
        "set more folder elsewhere",
        "set more args -NoLogo",
        "set work size 20",
        "set work folder -",
        "set more default on",
        "set more startup more,default",
        "delete work",
    ] {
        assert!(wire(&mut shell, line).is_ok(), "{line}");
        assert!(shell.asked.is_empty());
    }
    // Taking a program away brings back the shell.
    let mut shell = with_program();
    assert!(wire(&mut shell, "set work program -").is_ok());
    assert_eq!(work(&shell).command(), None);
    assert!(
        wire(&mut shell, "set work program ./x")
            .unwrap_err()
            .contains("full path")
    );
    assert!(shell.asked.is_empty());
}

#[test]
fn no_part_of_a_pasted_line_counts_as_typed() {
    let whole = "profile set work program dog\n";
    let (head, tail) = whole.split_at(20);
    type Way = fn(&mut Shell, &str, &str);
    let ways: [(&str, Way); 5] = [
        ("whole", |s, a, b| {
            s.paste(&format!("{a}{b}"));
        }),
        ("without its end", |s, a, b| {
            s.paste(&format!("{a}{}", b.trim_end()));
            s.key(Key::Enter);
        }),
        ("its first part", |s, a, b| {
            s.paste(a);
            hand(s, b.trim_end());
        }),
        ("its last part", |s, a, b| {
            s.key(Key::Text(a.into()));
            s.paste(b);
        }),
        ("only its end", |s, a, b| {
            s.key(Key::Text(format!("{a}{}", b.trim_end())));
            s.paste("\n");
        }),
    ];
    for (what, way) in ways {
        let mut shell = with_program();
        way(&mut shell, head, tail);
        assert_eq!(work(&shell).command().unwrap(), "cat a", "{what}");
        assert_eq!(shell.asked_starts()[0].command, "dog a", "{what}");
        assert_eq!(shell.lines().last().unwrap().text, ASKS);
        // The next line is typed again.
        hand(&mut shell, "profile set work args c");
        assert_eq!(work(&shell).command().unwrap(), "cat c", "{what}");
    }
    let mut shell = with_program();
    shell.paste("something");
    for _ in 0.."something".len() {
        shell.key(Key::Backspace);
    }
    hand(&mut shell, whole.trim_end());
    assert_eq!(work(&shell).command().unwrap(), "dog a");
}

#[test]
fn one_question_shows_the_whole_of_what_waits() {
    let mut shell = shell();
    shell
        .paste("profile new work\nprofile set work program cat\nprofile set work args a \"b c\"\n");
    // Without a program, neither of these starts one. The answer covers them all the same.
    assert!(wire(&mut shell, "set work folder elsewhere").is_ok());
    assert!(wire(&mut shell, "set work default on").is_ok());
    let shown = shell.asked_starts();
    assert_eq!(
        shown,
        [NewStart {
            name: "work".into(),
            command: r#"cat a "b c""#.into(),
            folder: "elsewhere".into(),
            default: true,
            startup: true,
        }]
    );
    assert_eq!(work(&shell).command(), None);

    // A yes to something else than what is there now makes nothing.
    assert_eq!(wire(&mut shell, "set work args z"), Err(ASKS));
    assert!(!shell.answer_asked(&shown, true));
    assert_eq!(work(&shell).command(), None);
    let shown = shell.asked_starts();
    assert_eq!(shown[0].command, "cat z");
    assert!(wire(&mut shell, "set work folder nowhere").is_ok());
    assert!(!shell.answer_asked(&shown, true), "another folder");
    let shown = shell.asked_starts();
    assert!(shell.answer_asked(&shown, true));
    assert_eq!(work(&shell).command().unwrap(), "cat z");
    assert_eq!(work(&shell).folder, "nowhere");
}

#[test]
fn questions_neither_pile_up_nor_come_again_at_once_after_a_no() {
    let mut shell = with_program();
    for i in 0..MAX_ASKED {
        assert_eq!(wire(&mut shell, &format!("set work args {i}")), Err(ASKS));
        assert_eq!(wire(&mut shell, &format!("set work args {i}")), Err(ASKS));
    }
    assert_eq!(shell.asked.len(), MAX_ASKED);
    assert_eq!(wire(&mut shell, "set work args x"), Err(ASKS_ENOUGH));
    shell.answer_asked(&[], false);
    assert!(shell.asked.is_empty());
    shell.pause_asking(true);
    assert_eq!(wire(&mut shell, "set work args x"), Err(SAID_NO));
    assert!(shell.asked.is_empty());
    assert!(wire(&mut shell, "set work size 20").is_ok());
    // Who pastes sits at the window.
    shell.paste("profile set work args x\n");
    assert_eq!(shell.asked.len(), 1);
    shell.answer_asked(&[], false);
    shell.pause_asking(false);
    assert_eq!(wire(&mut shell, "set work args x"), Err(ASKS));
}
