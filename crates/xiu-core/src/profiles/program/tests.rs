use super::super::*;
use super::{absolute, name, parse, valid};
use ProfileRequest::*;

/// An absolute path of the system the test runs on.
const PATH: &str = if cfg!(windows) {
    r"C:\Program Files\tools\fish.exe"
} else {
    "/opt/my tools/fish"
};

fn set(p: &mut Profiles, name: &str, field: &str, value: &str) -> Result<(), &'static str> {
    p.apply(Set(name, field, value), &[]).map(|_| ())
}

/// `work` with a program and its words, beside the built-in profile.
fn with_program(program: &str, args: &str) -> Profiles {
    let mut p = Profiles::default();
    p.apply(New("work", None), &[]).unwrap();
    set(&mut p, "work", "program", program).unwrap();
    set(&mut p, "work", "args", args).unwrap();
    p
}

#[test]
fn a_program_is_a_full_path_or_a_plain_name() {
    for text in ["pwsh", "zeta", "python3.12", "g++", "[", "修"] {
        assert!(name(text), "{text}");
        assert_eq!(parse(text, true).as_deref(), Ok(text));
        assert_eq!(parse(text, false).as_deref(), Ok(text));
    }
    for text in [r"C:\a b\x.exe", "d:/x.exe", r"\\server\share\x.exe"] {
        assert_eq!(parse(text, true).as_deref(), Ok(text));
        assert!(parse(text, false).is_err(), "{text}");
        assert!(valid(text));
    }
    assert_eq!(
        parse("/usr/bin/htop", false).as_deref(),
        Ok("/usr/bin/htop")
    );
    assert!(parse("/usr/bin/htop", true).is_err());
    // As the Explorer copies a path.
    assert_eq!(
        parse(r#" "C:\a b\x.exe" "#, true).as_deref(),
        Ok(r"C:\a b\x.exe")
    );
    for text in [
        "",
        " ",
        ".",
        "..",
        "./x",
        r".\x",
        "x/y",
        r"x\y",
        "~/x",
        "C:x",
        r"\x",
        "pwsh -NoLogo",
        "-x",
        "x.",
        "a\tb",
        "a\nb",
        "a\u{202e}b",
        r"C:\x.bat.",
        r"\\.\pipe\x",
        r"\\?\C:\x",
        "\"",
    ] {
        assert!(parse(text, true).is_err(), "{text:?}");
        if !text.starts_with('/') {
            assert!(parse(text, false).is_err(), "{text:?}");
        }
    }
    assert!(!absolute(r#"C:\a"b"#, true));
    assert!(parse(&"x".repeat(1024), true).is_ok());
    assert!(parse(&"x".repeat(1025), true).is_err());
}

#[test]
fn a_program_takes_any_words_and_they_come_back_as_they_were() {
    let words = [
        "-c",
        "two words",
        "",
        r#"say "hi""#,
        r"C:\a b\",
        "%PATH%",
        "a&b",
        "-",
        "it's",
        "\"",
    ];
    let p = with_program(
        PATH,
        r#"-c "two words" "" "say ""hi""" "C:\a b\" %PATH% a&b - it's """""#,
    );
    let work = p.get("work").unwrap();
    assert_eq!(work.program, PATH);
    assert_eq!(work.args, words);
    let again = Profiles::decode(&p.encode()).unwrap();
    assert_eq!(again, p);
    assert_eq!(again.load_notice(), None);
    let text = work.args_text();
    assert_eq!(args::parse(&text).unwrap(), words);
    let shown = p.show("work").unwrap();
    assert!(
        shown.contains(&format!("\nprogram {PATH}\nargs {text}\n")),
        "{shown}"
    );
    assert!(p.list().contains(&work.command().unwrap()));

    // One word that is a lone hyphen is not the empty setting.
    let mut p = with_program("cat", r#""-""#);
    assert_eq!(p.get("work").unwrap().args, ["-"]);
    assert_eq!(Profiles::decode(&p.encode()).unwrap(), p);
    set(&mut p, "work", "args", "-").unwrap();
    assert!(p.get("work").unwrap().args.is_empty());

    let many = |n: usize| vec!["x"; n].join(" ");
    assert!(set(&mut p, "work", "args", &many(32)).is_ok());
    for bad in [
        many(33).as_str(),
        "a\"b",
        "\"open",
        "\"a\"b",
        "a\u{202e}b",
        "a\tb",
    ] {
        let before = p.clone();
        assert!(set(&mut p, "work", "args", bad).is_err(), "{bad:?}");
        assert_eq!(p, before);
    }
}

#[test]
fn the_shell_wsl_and_ssh_keep_their_own_switches_only() {
    let mut p = with_program("cat", "file");
    // Without its program a word is nothing the shell may get.
    set(&mut p, "work", "program", "-").unwrap();
    assert_eq!(
        p.get("work").unwrap(),
        &Profile {
            name: "work".into(),
            ..Default::default()
        }
    );
    assert!(set(&mut p, "work", "args", "file").is_err());
    set(&mut p, "work", "args", "-i").unwrap();
    set(&mut p, "work", "program", "-").unwrap();
    assert_eq!(p.get("work").unwrap().args, ["-i"], "there was no program");

    set(&mut p, "work", "url", "wsl://").unwrap_err();
    set(&mut p, "work", "args", "-").unwrap();
    set(&mut p, "work", "url", "wsl://").unwrap();
    assert_eq!(
        set(&mut p, "work", "program", "cat"),
        Err(super::ONLY_SHELL)
    );
    let mut p = with_program("cat", "file");
    assert_eq!(set(&mut p, "work", "url", "wsl://"), Err(super::ONLY_SHELL));
}

/// What an Xiu from before this field reads: rows of these columns, of which it knows none that
/// is named, and arguments that are switches of the shell, WSL or SSH.
#[test]
fn an_older_xiu_reads_every_profile_and_keeps_the_program() {
    let mut p = with_program(PATH, r#""a b" --x"#);
    p.apply(New("remote", Some("ssh://dev@host.test")), &[])
        .unwrap();
    for with_switches in [false, true] {
        if with_switches {
            set(&mut p, "remote", "args", "-4").unwrap();
        }
        let new = p.encode();
        // Without switches it stays one that the oldest Xiu with fonts reads.
        assert!(new.starts_with(if with_switches { "3\t" } else { "2\t" }));
        let unknown = new.replace("\tprogram", "\tolder-does-not-know");
        let mut old = Profiles::decode(&unknown).unwrap();
        assert_eq!(
            old.load_notice().unwrap(),
            "Ignored profile settings (unknown keys)"
        );
        assert_eq!(old.get("remote"), p.get("remote"));
        let work = old.get("work").unwrap();
        assert_eq!((work.url.as_str(), work.args.len()), ("shell://", 0));
        // It changes something and saves. The program is still there.
        set(&mut old, "work", "size", "20").unwrap();
        let back = old.encode().replace("\tolder-does-not-know", "\tprogram");
        let back = Profiles::decode(&back).unwrap();
        assert_eq!(back.load_notice(), None);
        let (now, then) = (back.get("work").unwrap(), p.get("work").unwrap());
        assert_eq!((&now.program, &now.args), (&then.program, &then.args));
        assert_eq!(now.size, Some(20));
    }
}

#[test]
fn what_does_not_fit_beside_a_program_leaves_the_usual_shell() {
    let row = |url: &str, args: &str, rest: &str| {
        format!("3\twork\t\nwork\t{url}\t\tsystem\t\t10\ton\t{args}\t\t\t130\t0\t6{rest}")
    };
    let read = |text: &str| {
        let p = Profiles::decode(text).unwrap();
        let work = p.get("work").unwrap();
        (work.program.clone(), work.args.clone(), p.load_notice())
    };
    let none = |args: &[&str], notice: bool| {
        let args: Vec<_> = args.iter().map(|a| (*a).to_owned()).collect();
        let notice = notice.then(|| "Ignored profile settings (program)".to_owned());
        (String::new(), args, notice)
    };
    assert_eq!(read(&row("shell://", "-", "")), none(&[], false));
    // An older Xiu turned the profile into one for WSL, or gave its shell a switch.
    assert_eq!(
        read(&row("wsl://", "-d Ubuntu", "\tprogram=cat")),
        none(&["-d", "Ubuntu"], true)
    );
    let (program, args, _) = read(&row("shell://", "-i", "\tprogram=cat\tprogram-args=x"));
    assert_eq!((program.as_str(), args), ("cat", vec!["x".to_owned()]));
    for bad in [
        "program=",
        "program=./x",
        "program=a b",
        "program=cat\tprogram-args=\"",
        "program-args=x",
    ] {
        assert_eq!(
            read(&row("shell://", "-i", &format!("\t{bad}"))),
            none(&["-i"], true),
            "{bad}"
        );
    }
}

#[test]
fn a_program_that_starts_anew_or_oftener_is_named() {
    let starts = |now: &Profiles, before: &Profiles| -> Vec<(String, String, bool, bool)> {
        now.new_starts(before)
            .into_iter()
            .map(|s| (s.name, s.command, s.default, s.startup))
            .collect()
    };
    let one = |name: &str, command: &str, default, startup| {
        vec![(name.to_owned(), command.to_owned(), default, startup)]
    };
    let base = with_program("cat", "a");
    assert_eq!(
        starts(&base, &Profiles::default()),
        one("work", "cat a", false, false)
    );
    assert_eq!(starts(&base, &base), []);
    for (field, value, want) in [
        ("program", "dog", one("work", "dog a", false, false)),
        ("args", "\"b c\"", one("work", "cat \"b c\"", false, false)),
        ("args", "-", one("work", "cat", false, false)),
        ("folder", "elsewhere", one("work", "cat a", false, false)),
        ("name", "other", one("other", "cat a", false, false)),
        ("default", "on", one("work", "cat a", true, true)),
        ("startup", "default,work", one("work", "cat a", false, true)),
        ("program", "-", vec![]),
        ("size", "20", vec![]),
        ("startup", "default,default", vec![]),
    ] {
        let mut next = base.clone();
        set(&mut next, "work", field, value).unwrap();
        assert_eq!(starts(&next, &base), want, "{field} {value}");
        // Undoing it brings nothing new in beyond what stood there.
        assert!(starts(&base, &next).iter().all(|s| s.1 == "cat a"));
    }
    let mut twice = base.clone();
    set(&mut twice, "work", "startup", "work").unwrap();
    let once = twice.clone();
    set(&mut twice, "work", "startup", "work,work").unwrap();
    assert_eq!(starts(&twice, &once), one("work", "cat a", false, true));
    assert_eq!(starts(&once, &twice), []);
    // The console starts the default profile with the window, whatever the list holds.
    let mut default = base.clone();
    set(&mut default, "work", "startup", "default").unwrap();
    let other = default.clone();
    set(&mut default, "work", "default", "on").unwrap();
    assert_eq!(starts(&default, &other), one("work", "cat a", true, true));
    let mut empty = default.clone();
    set(&mut empty, "work", "startup", "-").unwrap();
    assert_eq!(starts(&empty, &default), []);
    // A tab beside the console is one start more.
    let mut both = empty.clone();
    set(&mut both, "work", "startup", "work").unwrap();
    assert_eq!(starts(&both, &empty), one("work", "cat a", true, true));
}

#[test]
fn an_offer_is_one_edit_that_another_window_s_copy_takes_whole() {
    let offer = |url: &str, program: &str, args: &[&str]| Offer {
        label: "x".into(),
        url: url.into(),
        program: program.into(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
    };
    let wsl = offer("wsl://", "", &["-d", "Ubuntu"]);
    let cat = offer("shell://", "cat", &["x"]);
    let base = Profiles::default();
    let mut here = base.clone();
    assert_eq!(here.choose("default", &wsl), Ok(true));
    assert_eq!(here.choose("default", &cat), Ok(true));
    assert_eq!(here.choose("default", &cat), Ok(false));
    assert!(
        here.choose("default", &offer("wsl://", "cat", &[]))
            .is_err()
    );
    let many = offer("shell://", "cat", &["x"; 33]);
    assert!(here.choose("default", &many).is_err());
    assert!(cat.is_of(here.get("default").unwrap()));
    let edits = here.take_edits();

    let mut there = base.clone();
    set(&mut there, "default", "size", "20").unwrap();
    assert!(there.replay(&edits).is_empty());
    assert!(cat.is_of(there.get("default").unwrap()));
    assert_eq!(there.get("default").unwrap().size, Some(20));

    let mut there = base;
    set(&mut there, "default", "program", "dog").unwrap();
    assert_eq!(there.replay(&edits), ["default program"]);
    assert_eq!(there.get("default").unwrap().program, "dog");
}
