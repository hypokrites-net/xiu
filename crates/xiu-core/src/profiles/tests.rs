use super::*;
use ProfileRequest::*;

fn edit(profiles: &mut Profiles, request: ProfileRequest<'_>) {
    let (_, changed) = profiles
        .apply(request, &[("ball".into(), String::new())])
        .unwrap();
    assert!(changed);
}

#[test]
fn defaults_and_every_setting_survive_a_roundtrip() {
    let mut p = Profiles::default();
    let first = p.get("default").unwrap();
    assert_eq!(first.url, "shell://");
    assert!(first.args.is_empty());
    assert_eq!(first.layout, Layout::System);
    assert!(first.bell && first.scheme.is_empty() && first.folder.is_empty());
    assert_eq!(first.scrollback, ROWS_MAX);
    assert_eq!((&first.font, first.size), (&None, None));
    assert_eq!(first.console(), Console::default());
    assert!(p.startup().is_empty());
    assert_eq!(Profiles::decode(&p.encode()), Some(p.clone()));

    edit(&mut p, New("work", None));
    for (field, value) in [
        ("url", "wsl://"),
        ("args", r#"--distribution "Ubuntu  Work" -u dev"#),
        ("layout", "French AZERTY"),
        ("scheme", "BALL"),
        ("folder", r#"D:\project  "修""#),
        ("scrollback", "0"),
        ("bell", "off"),
        ("font", "Test Mono"),
        ("size", "22"),
        ("line-height", "1.54"),
        ("letter-spacing", "3"),
        ("padding", "18"),
        ("opacity", "70"),
        ("default", "on"),
        ("startup", "work,default,work"),
        ("name", "dev"),
    ] {
        edit(&mut p, Set("work", field, value));
    }
    assert_eq!(p.default_name(), "dev");
    assert_eq!(p.startup(), ["dev", "default", "dev"]);
    assert!(p.get("work").is_none());
    assert_eq!(
        p.get("dev").unwrap(),
        &Profile {
            name: "dev".into(),
            url: "wsl://".into(),
            program: String::new(),
            args: ["--distribution", "Ubuntu  Work", "-u", "dev"]
                .map(String::from)
                .into(),
            folder: r#"D:\project  "修""#.into(),
            layout: Layout::French,
            scheme: "ball".into(),
            scrollback: 0,
            bell: false,
            font: Some("Test Mono".into()),
            size: Some(22),
            style: ConsoleStyle {
                line_height: 154,
                letter_spacing: 3,
                padding: 18,
            },
            opacity: Some(70),
        }
    );
    assert_eq!(Profiles::decode(&p.encode()), Some(p.clone()));
    assert!(
        p.show("dev")
            .unwrap()
            .contains(r#"args --distribution "Ubuntu  Work" -u dev"#)
    );
    assert!(
        p.list()
            .contains("dev (default)  wsl://\nStartup tabs  dev,default,dev")
    );
    assert!(Profiles::default().list().ends_with("\nStartup tabs  none"));
    assert!(
        p.show("dev")
            .unwrap()
            .contains("layout french\nscheme ball\nscrollback 0\nbell off\ndefault on")
    );
    let settings = p.get("dev").unwrap().console();
    assert_eq!(settings.font.as_deref(), Some("Test Mono"));
    assert_eq!(settings.size, 22);
    assert_eq!(settings.style, p.get("dev").unwrap().style);

    edit(&mut p, Set("dev", "font", "-"));
    edit(&mut p, Set("dev", "size", "-"));
    assert!(
        p.show("dev")
            .unwrap()
            .contains("font -\nsize -\nline-height 154")
    );
    assert_eq!(p.get("dev").unwrap().console().size, DEFAULT_SIZE);
    edit(&mut p, Set("dev", "folder", "-"));
    edit(&mut p, Set("dev", "scheme", "-"));
    assert!(p.get("dev").unwrap().folder.is_empty());
    assert!(p.get("dev").unwrap().scheme.is_empty());
    edit(&mut p, Set("dev", "startup", "-"));
    edit(&mut p, Set("default", "default", "on"));
    edit(&mut p, Delete("dev"));
    assert_eq!(p, Profiles::default());
}

#[test]
fn a_profile_s_opacity_is_a_named_column_and_a_bad_one_is_left_out() {
    let mut p = Profiles::default();
    let plain = p.encode();
    edit(&mut p, Set("default", "opacity", "70"));
    let kept = p.encode();
    assert_eq!(kept, format!("{plain}\topacity=70"));
    assert!(p.show("default").unwrap().ends_with("\nopacity 70"));
    assert_eq!(Profiles::decode(&kept), Some(p.clone()));
    for bad in ["29", "101", "300", "", "half", "7 0"] {
        assert_eq!(
            p.apply(Set("default", "opacity", bad), &[]),
            Err("Opacity must be 30 to 100 percent"),
            "{bad:?}"
        );
        // one in the kept file is left out, and nothing else with it
        let read = Profiles::decode(&format!("{plain}\topacity={bad}")).unwrap();
        assert_eq!(read, Profiles::default());
        assert!(read.load_notice().unwrap().contains("opacity"));
    }
    edit(&mut p, Set("default", "opacity", "-"));
    assert_eq!(p.encode(), plain);
}

#[test]
fn startup_switches_round_trip_and_clear_without_changing_legacy_pairs() {
    let mut p = Profiles::default();
    edit(&mut p, New("remote", Some("ssh://dev@host.test")));
    edit(&mut p, New("linux", Some("wsl://")));
    let before = p.encode();
    assert!(before.starts_with("2\t"));
    assert_eq!(Profiles::decode(&before), Some(p.clone()));
    for (name, value) in [
        ("remote", "-4 -C"),
        ("remote", "-C -6"),
        ("linux", "-d Ubuntu --user dev"),
        ("default", "-NoLogo -NoProfile -NoExit"),
        ("default", "-i -l --login --noprofile --norc"),
    ] {
        edit(&mut p, Set(name, "args", value));
        assert_eq!(
            p.get(name).unwrap().args,
            value.split(' ').collect::<Vec<_>>()
        );
        assert!(p.show(name).unwrap().contains(&format!("args {value}\n")));
        assert!(p.encode().starts_with("3\t"));
        assert_eq!(Profiles::decode(&p.encode()), Some(p.clone()));
    }
    for name in ["remote", "linux", "default"] {
        edit(&mut p, Set(name, "args", "-"));
        assert!(p.get(name).unwrap().args.is_empty());
    }
    assert_eq!(p.encode(), before);
}

#[test]
fn restored_ssh_addresses_must_pass_the_endpoint_grammar_before_display() {
    let mut p = Profiles::default();
    edit(&mut p, New("remote", Some("ssh://dev@host.test:2222")));
    for switches in ["-", "-C"] {
        p.apply(Set("remote", "args", switches), &[]).unwrap();
        let pair = p.encode();
        assert_eq!(Profiles::decode(&pair), Some(p.clone()));
        for invalid in ["x:y@h", "a@h:0", "a@-x", "a@h?x", "a@h/path"] {
            assert!(Profiles::decode(&pair.replace("dev@host.test:2222", invalid)).is_none());
        }
    }
}

#[test]
fn a_telnet_profile_keeps_its_choices_and_never_a_password() {
    let mut p = Profiles::default();
    edit(&mut p, New("router", Some("telnet://router.test:2323")));
    edit(
        &mut p,
        Set("router", "args", "--enter cr --echo off --text koi8-r"),
    );
    let kept = p.encode();
    assert_eq!(Profiles::decode(&kept), Some(p.clone()));
    for bad in ["-4", "--echo", "--echo loud", "--enter lf --enter cr"] {
        let reason = p.apply(Set("router", "args", bad), &[]).unwrap_err();
        assert!(reason.starts_with("Telnet accepts"), "{reason}");
    }
    let secret = concat!("telnet://ada:", "secret@router.test");
    for edit in [Set("router", "url", secret), New("other", Some(secret))] {
        let reason = p.apply(edit, &[]).unwrap_err();
        assert!(reason.contains("no password") && !reason.contains("secret"));
    }
    // Nor from a kept file that somebody changed.
    let changed = kept.replace("router.test:2323", "ada:secret@router.test");
    assert!(changed != kept && Profiles::decode(&changed).is_none());
}

#[test]
fn startup_arguments_cannot_override_the_resolver_or_supply_commands() {
    let mut p = Profiles::default();
    for (name, url) in [
        ("remote", "ssh://dev@host.test"),
        ("linux", "wsl://"),
        ("viewer", "https://example.org/"),
        ("file", "file://project"),
    ] {
        edit(&mut p, New(name, Some(url)));
    }
    edit(&mut p, Set("remote", "args", "-C"));
    let before = p.clone();
    for (name, value) in [
        ("remote", "-4 -6"),
        ("remote", "-C -C"),
        ("remote", "-C -o StrictHostKeyChecking=no"),
        ("remote", "-i path"),
        ("remote", "-F config"),
        ("remote", "-p 1234"),
        ("remote", "-- dev@other"),
        ("remote", "command"),
        ("remote", "-C\0"),
        ("remote", "-C\n"),
        ("remote", " "),
        ("linux", "--exec command"),
        ("linux", "-d"),
        ("linux", "-d --exec"),
        ("linux", "-d One --distribution Two"),
        ("linux", "-d \"Two names"),
        ("linux", "-d \"One\"Two"),
        ("linux", "-u \"Two names\""),
        ("linux", "-u one --user two"),
        ("linux", "-d bad\u{202e}name"),
        ("linux", "-d bad\tname"),
        ("linux", &format!("-d {}", "a".repeat(129))),
        ("default", "-Command run"),
        ("default", "-c run"),
        ("viewer", "-C"),
        ("file", "-l"),
    ] {
        let reason = p.apply(Set(name, "args", value), &[]).unwrap_err();
        assert!(!reason.contains("command") && !reason.contains("path"));
        assert_eq!(p, before);
    }
    // URL edits must not reinterpret an existing set of switches.
    assert!(p.apply(Set("remote", "url", "shell://"), &[]).is_err());
    assert_eq!(p, before);
    let pair = p.encode();
    for replacement in ["-o ProxyCommand=other", "-C\tfield", "-4 -6", ""] {
        assert!(Profiles::decode(&pair.replace("-C", replacement)).is_none());
    }
    assert!(Profiles::decode(&pair.replacen("3\t", "2\t", 1)).is_none());
    assert!(Profiles::decode(&pair.replace("\t-C", "")).is_none());
}

#[test]
fn invalid_edits_are_atomic_and_never_break_references() {
    let mut p = Profiles::default();
    edit(&mut p, New("two", Some("file:///two spaces")));
    edit(&mut p, Set("two", "startup", "two"));
    let before = p.clone();
    for bad in [
        New("", None),
        New("-", None),
        New("two", None),
        New("shell://", None),
        New("a,b", None),
        New("a b", None),
        New(&"a".repeat(65), None),
        Delete("default"),
        Delete("two"),
        Delete("missing"),
        Show("missing"),
        Set("missing", "layout", "french"),
        Set("default", "name", "two"),
        Set("two", "name", "a\tb"),
        Set("two", "folder", "bad\0tail"),
        Set("two", "folder", "line\nbreak"),
        Set("two", "url", "file:///a\u{202e}b"),
        Set("two", "layout", "?"),
        Set("two", "scheme", "?"),
        Set("two", "scrollback", "10001"),
        Set("two", "scrollback", "-1"),
        Set("two", "bell", "true"),
        Set("two", "unrecognized", "later"),
        Set("two", "default", "off"),
        Set("two", "startup", "unknown"),
        Set("two", "startup", "two,,default"),
        Set("two", "startup", &["two"; 65].join(",")),
    ] {
        assert!(p.apply(bad, &[]).is_err(), "{bad:?}");
        assert_eq!(p, before);
    }
    edit(&mut p, Set("two", "startup", &["two"; 64].join(",")));
    assert_eq!(p.startup().len(), 64);
}

#[test]
fn v2_checks_family_size_and_spacing_in_both_commands_and_kept_text() {
    let mut p = Profiles::default();
    for (field, value) in [
        ("font", "Test Mono"),
        ("size", "20"),
        ("line-height", "150"),
        ("letter-spacing", "10"),
        ("padding", "22"),
    ] {
        edit(&mut p, Set("default", field, value));
    }
    let encoded = p.encode();
    assert!(encoded.starts_with("2\tdefault\t\n"));
    assert!(encoded.ends_with("\tTest Mono\t20\t150\t10\t22"));
    let before = p.clone();
    for (field, old, invalid) in [
        ("font", "Test Mono", r"C:\fonts\Test"),
        ("font", "Test Mono", "/tmp/font"),
        ("font", "Test Mono", "../Test"),
        ("font", "Test Mono", "Test.ttf"),
        ("font", "Test Mono", "url(example.org)"),
        ("font", "Test Mono", "https://example.org/font"),
        ("font", "Test Mono", "Mono,serif"),
        ("font", "Test Mono", " Test Mono"),
        ("font", "Test Mono", "a\tb"),
        ("font", "Test Mono", "a\nb"),
        ("font", "Test Mono", "a\u{202e}b"),
        ("font", "Test Mono", "a\x1b[0mb"),
        ("font", "Test Mono", &"s".repeat(129)),
        ("size", "20", "7"),
        ("size", "20", "65"),
        ("size", "20", "-1"),
        ("size", "20", "65536"),
        ("size", "20", "12.5"),
        ("size", "20", "+10"),
        ("line-height", "150", "99"),
        ("line-height", "150", "201"),
        ("line-height", "150", "1.299"),
        ("line-height", "150", "2.01"),
        ("line-height", "150", "NaN"),
        ("letter-spacing", "10", "-1"),
        ("letter-spacing", "10", "17"),
        ("padding", "22", "-1"),
        ("padding", "22", "65"),
    ] {
        assert!(
            p.apply(Set("default", field, invalid), &[]).is_err(),
            "{field} {invalid}"
        );
        assert_eq!(p, before);
        let (prefix, suffix) = encoded.rsplit_once(old).unwrap();
        let bad = format!("{prefix}{invalid}{suffix}");
        if invalid.contains(['\t', '\n']) {
            assert!(Profiles::decode(&bad).is_none(), "{field} {invalid:?}");
            continue;
        }
        // Kept text with a wrong value falls back for that key only.
        let mut expected = before.clone();
        let (_, changed) = expected
            .apply(Set("default", field, "-"), &[])
            .or_else(|_| {
                let d = ConsoleStyle::default();
                let reset = match field {
                    "line-height" => d.line_height,
                    "letter-spacing" => d.letter_spacing,
                    _ => d.padding,
                };
                expected.apply(Set("default", field, &reset.to_string()), &[])
            })
            .unwrap();
        assert!(changed);
        assert_eq!(Profiles::decode(&bad), Some(expected), "{field} {invalid}");
    }
    for bad in [
        encoded.replacen("2\t", "3\t", 1),
        encoded.replacen("2\t", "1\t", 1),
        encoded.trim_end_matches("\t22").into(),
        format!("{encoded}\textra"),
    ] {
        assert!(Profiles::decode(&bad).is_none(), "{bad:?}");
    }
    assert_eq!(Profiles::decode(&encoded), Some(before));
}

#[test]
fn bounds_and_decimal_line_heights_are_exact() {
    let mut p = Profiles::default();
    for (field, value) in [
        ("font", "ＭＳ ゴシック"),
        ("size", "8"),
        ("line-height", "1"),
        ("letter-spacing", "16"),
        ("padding", "0"),
        ("size", "64"),
        ("line-height", "2.00"),
        ("letter-spacing", "0"),
        ("padding", "64"),
        ("line-height", "1.3"),
    ] {
        edit(&mut p, Set("default", field, value));
        assert_eq!(Profiles::decode(&p.encode()), Some(p.clone()));
    }
    assert_eq!(p.get("default").unwrap().style.line_height, 130);
}

#[test]
fn new_and_set_check_the_url_and_change_nothing_when_it_is_refused() {
    let mut p = Profiles::default();
    edit(&mut p, New("work", Some("wsl://")));
    let mut next = Profiles::decode(&p.encode()).unwrap();
    for (url, reason) in [
        ("shell://x", "Session URL refused"),
        ("wsl://Ubuntu", "Session URL refused"),
        ("https://user@example.org", "Invalid session URL"),
        ("unknown://", "Unknown session URL scheme"),
    ] {
        for request in [New("other", Some(url)), Set("work", "url", url)] {
            assert_eq!(next.apply(request, &[]), Err(reason));
            assert_eq!(next, p);
        }
    }
    for url in [
        "shell://",
        "file:///project",
        "ssh://dev@example.org",
        "https://example.org/",
    ] {
        next.apply(Set("work", "url", url), &[]).unwrap();
        assert_eq!(next.get("work").unwrap().url, url);
    }
}

#[test]
fn bad_or_partial_pairs_never_restore_half_a_profile() {
    let row = "a\tshell://\t\tsystem\t\t10000\ton";
    let valid = format!("1\ta\ta\n{row}");
    for bad in [
        String::new(),
        valid.replace("1\t", "2\t"),
        valid.replace("1\ta", "1\tx"),
        valid.replace("a\ta", "a\tx"),
        valid.replace("shell://", ""),
        valid.replace("shell://", "shell://\0"),
        format!("{valid}\textra"),
        format!("{valid}\n{row}"),
        format!("{valid}\n"),
        format!("{valid}{}", "x".repeat(4096)),
    ] {
        assert!(Profiles::decode(&bad).is_none(), "{bad:?}");
    }
    let restored = Profiles::decode(&valid).unwrap();
    assert_eq!(restored.get("a").unwrap().console(), Console::default());
    let migrated = restored.encode();
    assert_eq!(migrated, format!("2\ta\ta\n{row}\t\t\t130\t0\t6"));
    assert_eq!(Profiles::decode(&migrated), Some(restored));
}

#[test]
fn an_exactly_full_v1_pair_loads_and_v2_growth_must_fit_before_writing() {
    let base = "1\ta\t\na\tshell://\t\tsystem\t\t10000\ton";
    let used = base.len() + base.matches(['\t', '\n']).count() + 2;
    let full = base.replace(
        "\t\tsystem",
        &format!("\t{}\tsystem", "修".repeat(4096 - used)),
    );
    assert!(fits_pair(&full));
    let mut p = Profiles::decode(&full).unwrap();
    assert_eq!(p.encode(), full);
    for (field, value) in [("font", "Mono"), ("size", "16"), ("padding", "0")] {
        assert_eq!(p.apply(Set("a", field, value), &[]), Err(TOO_LARGE));
        assert_eq!(p.encode(), full);
    }
    edit(&mut p, Set("a", "folder", "-"));
    edit(&mut p, Set("a", "font", "Mono"));
    assert!(p.encode().starts_with("2\t"));
    assert_eq!(Profiles::decode(&p.encode()), Some(p));
}

#[test]
fn pair_limit_includes_json_escapes_and_counts_characters() {
    assert!(fits_pair(&"修".repeat(4094)));
    assert!(!fits_pair(&"a".repeat(4095)));
    for c in ['\\', '"', '\t', '\n'] {
        assert!(fits_pair(&c.to_string().repeat(2047)));
        assert!(!fits_pair(&c.to_string().repeat(2048)));
    }
    let mut p = Profiles::default();
    let before = p.clone();
    assert_eq!(
        p.apply(Set("default", "folder", &"\\".repeat(2048)), &[]),
        Err(TOO_LARGE)
    );
    assert_eq!(p, before);
    for i in 1..LIMIT {
        edit(&mut p, New(&i.to_string(), None));
    }
    assert!(p.apply(New("over", None), &[]).is_err());
    assert_eq!(Profiles::decode(&p.encode()), Some(p));
}

#[test]
fn all_versions_preserve_switches_and_appearance() {
    let row = "\ta\ta\na\tssh://dev@host\t\tsystem\t\t10000\ton";
    let style = "\tMono\t24\t150\t2\t9";
    for (version, args, appearance) in [
        ("1", "", ""),
        ("1+args", "\t-4 -C", ""),
        ("2", "", style),
        ("3", "\t-4 -C", style),
    ] {
        let mut p = Profiles::decode(&format!("{version}{row}{args}{appearance}")).unwrap();
        let a = p.get("a").unwrap();
        assert_eq!(a.args.join(" "), args.trim());
        assert_eq!(
            a.font.as_deref(),
            (!appearance.is_empty()).then_some("Mono")
        );
        assert_eq!(Profiles::decode(&p.encode()), Some(p.clone()));
        if args.is_empty() {
            edit(&mut p, Set("a", "args", "-4 -C"));
        }
        if appearance.is_empty() {
            for (field, value) in [
                ("font", "Mono"),
                ("size", "24"),
                ("line-height", "150"),
                ("letter-spacing", "2"),
                ("padding", "9"),
            ] {
                edit(&mut p, Set("a", field, value));
            }
        }
        assert_eq!(p.encode(), format!("3{row}\t-4 -C{style}"));
    }
}

#[test]
fn full_legacy_arguments_survive_until_there_is_room_for_style() {
    let base = "1+args\ta\t\na\tssh://dev@host\t\tsystem\t\t10000\ton\t-4 -C";
    let used = base.len() + base.matches(['\t', '\n']).count() + 2;
    let full = base.replace(
        "\t\tsystem",
        &format!("\t{}\tsystem", "x".repeat(4096 - used)),
    );
    let mut p = Profiles::decode(&full).unwrap();
    assert_eq!(p.encode(), full);
    assert_eq!(p.apply(Set("a", "size", "20"), &[]), Err(TOO_LARGE));
    assert_eq!(p.encode(), full);
    edit(&mut p, Set("a", "folder", "-"));
    edit(&mut p, Set("a", "size", "20"));
    assert!(p.encode().starts_with("3\t"));
    assert_eq!(p.get("a").unwrap().args, ["-4", "-C"]);
    assert_eq!(Profiles::decode(&p.encode()), Some(p));
}

const ROW: &str = "a\tshell://\t\tsystem\t\t200\toff";

#[test]
fn one_bom_before_the_version_preserves_extensions_and_migration() {
    let text = format!("1\ta\t\n{ROW}\tfont-size=19\tfuture=xyz");
    let p = Profiles::decode(&format!("\u{feff}{text}")).unwrap();
    assert_eq!(p.get("a").unwrap().size, Some(19));
    assert!(p.encode().ends_with("\tfuture=xyz"));
    assert!(Profiles::decode(&format!("\u{feff}\u{feff}{text}")).is_none());
}

#[test]
fn invalid_field_names_are_reported_once_without_echoing_values() {
    let row = "shell://\t\tbad\t\tmany\ttrue\tbad.ttf\tx\t0\t999\t-1\tnew-key=private";
    let p = Profiles::decode(&format!("2\ta\t\na\t{row}\nb\t{row}")).unwrap();
    assert_eq!(
        p.load_notice().unwrap(),
        "Ignored profile settings (layout, scrollback, bell, font, size, line-height, letter-spacing, padding, unknown keys)"
    );
    assert_eq!(p.encode().matches("new-key=private").count(), 2);
    assert_eq!(
        Profiles::decode(&p.encode())
            .unwrap()
            .load_notice()
            .unwrap(),
        "Ignored profile settings (unknown keys)"
    );
}

#[test]
fn wrong_typed_values_fall_back_for_that_key_only() {
    let pair = format!("2\ta\t\n{ROW}\tMono\t20\t150\t10\t22").replace("system", "uk");
    let good = Profiles::decode(&pair).unwrap();
    let d = Profile::default();
    for (from, to, check) in [
        (
            "uk",
            "qwerty?",
            (|p: &Profile| p.layout == Layout::System) as fn(&Profile) -> bool,
        ),
        ("200", "many", |p| p.scrollback == ROWS_MAX),
        ("off", "true", |p| p.bell),
        ("Mono", "Mono.ttf", |p| p.font.is_none()),
        ("\t20\t", "\tx\t", |p| p.size.is_none()),
        ("150", "1.5", |p| {
            p.style.line_height == ConsoleStyle::default().line_height
        }),
        ("\t10\t", "\t-3\t", |p| p.style.letter_spacing == 0),
        ("22", "99", |p| {
            p.style.padding == ConsoleStyle::default().padding
        }),
    ] {
        let p = Profiles::decode(&pair.replacen(from, to, 1)).unwrap();
        let p = p.get("a").unwrap();
        assert!(check(p), "{from} -> {to}");
        // Every other key is the file's value, not the default.
        let g = good.get("a").unwrap();
        let same = [
            p.layout == g.layout,
            p.scrollback == g.scrollback,
            p.bell == g.bell,
            p.font == g.font,
            p.size == g.size,
            p.style.line_height == g.style.line_height,
            p.style.letter_spacing == g.style.letter_spacing,
            p.style.padding == g.style.padding,
        ];
        assert_eq!(same.iter().filter(|s| !**s).count(), 1, "{from} -> {to}");
        assert_eq!(p.url, d.url);
    }
}

#[test]
fn unknown_keys_are_kept_ignored_and_follow_renames() {
    let pair = format!("2\ta\t\n{ROW}\t\t\t130\t0\t6\tglow=on\tfuture-x=1 2");
    let mut p = Profiles::decode(&pair).unwrap();
    assert_eq!(p.get("a").unwrap().console(), Console::default());
    assert_eq!(p.encode(), pair);
    edit(&mut p, Set("a", "name", "b"));
    assert!(p.encode().ends_with("\t6\tglow=on\tfuture-x=1 2"));
    assert_eq!(Profiles::decode(&p.encode()), Some(p.clone()));
    edit(&mut p, New("c", None));
    edit(&mut p, Set("c", "default", "on"));
    edit(&mut p, Delete("b"));
    assert!(!p.encode().contains("glow"));
    for bad in ["\tglow", "\t=on", "\tGlow=on", "\tglow=\u{202e}"] {
        assert!(
            Profiles::decode(&format!("{pair}{bad}")).is_none(),
            "{bad:?}"
        );
    }
}

#[test]
fn an_old_field_name_is_read_once_and_migrated() {
    let old = format!("1\ta\t\n{ROW}\tfont-size=18");
    let p = Profiles::decode(&old).unwrap();
    assert_eq!(p.get("a").unwrap().size, Some(18));
    let saved = p.encode();
    assert_eq!(saved, format!("2\ta\t\n{ROW}\t\t18\t130\t0\t6"));
    assert_eq!(Profiles::decode(&saved), Some(p));
    // The current column wins over the old name; a bad old value is ignored.
    let both = format!("2\ta\t\n{ROW}\t\t20\t130\t0\t6\tfont-size=18");
    assert_eq!(
        Profiles::decode(&both).unwrap().get("a").unwrap().size,
        Some(20)
    );
    let bad = format!("1\ta\t\n{ROW}\tfont-size=big");
    assert_eq!(Profiles::decode(&bad).unwrap().get("a").unwrap().size, None);
}
