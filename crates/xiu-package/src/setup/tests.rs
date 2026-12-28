use super::*;
use crate::fake::{Fake, FakeRegistry, Lost};
use crate::pe::tests::program;
use crate::windows::PROGRAM;
use crate::windows::tests::{Home, flat, folders, package};

fn front() -> Vec<u8> {
    program(&["KERNEL32.dll", "USER32.dll"], &[])
}

fn file(version: &str) -> Vec<u8> {
    make(&front(), &package(version)).unwrap().1
}

fn contents(version: &str) -> Contents {
    open(&file(version)).unwrap().0
}

fn why<T>(result: Result<T>) -> String {
    match result {
        Ok(_) => panic!("it went through"),
        Err(why) => why.to_string(),
    }
}

#[test]
fn the_file_has_the_package_and_the_same_one_every_time() {
    let from = package("1.1.0.4b");
    let (version, bytes) = make(&front(), &from).unwrap();
    assert_eq!(version.to_string(), "1.1.0.4b");
    assert_eq!(bytes, file("1.1.0.4b"));
    assert!(bytes.starts_with(&front()) && bytes[front().len()..].starts_with(MARK));
    let (contents, manifest) = open(&bytes).unwrap();
    assert_eq!(manifest.version().unwrap(), version);
    assert_eq!(contents.0.len(), from.tree.len());
    for (name, bytes) in &contents.0 {
        assert_eq!(from.read(name).unwrap(), *bytes, "{name}");
    }
    // a signature behind it changes nothing
    let signed = [&bytes[..], b"a signature"].concat();
    assert_eq!(open(&signed).unwrap().0, contents);

    let mut out = Fake::default();
    let (name, sum) = write(&front(), &from, &mut out).unwrap();
    assert_eq!(name, "liminal-xiu-1.1.0.4b-setup.exe");
    assert_eq!(out.read(&name).unwrap(), bytes);
    assert_eq!(sum, sha256(&bytes));
    // never over another file
    assert!(why(write(&front(), &from, &mut out)).contains("setup.exe"));
}

#[test]
fn a_damaged_file_is_told_and_gives_nothing() {
    let good = file("1.2.0");
    let start = front().len();
    for at in start..good.len() {
        let mut bad = good.clone();
        // all of the header and the first names, then some of the rest
        if at > start + 200 && at % 211 != 0 {
            continue;
        }
        bad[at] ^= 0x10;
        // a bit of the compressed stream may mean the same; then the content is the same too
        if let Ok((found, _)) = open(&bad) {
            assert_eq!(found, contents("1.2.0"), "{at}");
        }
        if at % 7 == 0 {
            assert!(why(open(&good[..at])).starts_with("this setup file is damaged"));
        }
    }
    assert!(why(open(&front())).contains("damaged"));

    // a file that was changed inside, with all lengths right
    let packed = |change: &dyn Fn(&mut Contents)| {
        let mut inside = contents("1.2.0");
        change(&mut inside);
        let plain = inside.bytes();
        let packed = miniz_oxide::deflate::compress_to_vec(&plain, 6);
        let mut out = front();
        out.extend(MARK);
        out.extend((packed.len() as u64).to_le_bytes());
        out.extend((plain.len() as u64).to_le_bytes());
        out.extend(packed);
        out
    };
    open(&packed(&|_| {})).unwrap();
    let changed = packed(&|c| *c.0.get_mut(PROGRAM).unwrap().last_mut().unwrap() ^= 1);
    assert!(why(open(&changed)).contains("liminal-xiu.exe: changed"));
    for name in ["..\\x.exe", "../x.exe", "C:\\x.exe", "sub/x.exe"] {
        let more = packed(&|c| {
            c.0.insert(name.into(), b"MZ".to_vec());
        });
        let why = why(open(&more));
        assert!(
            why.contains(&format!("{name}: not in the manifest")),
            "{why}"
        );
    }
}

#[test]
fn only_a_whole_package_and_a_fitting_program_make_a_setup() {
    let good = package("1.2.0");
    let with = |program: &[u8]| why(make(program, &good));
    assert!(with(b"MZ").contains("not one with a window"));
    let mut console = front();
    console[0x58 + 68] = 3;
    assert!(with(&console).contains("not one with a window"));
    assert!(with(&file("1.2.0")).contains("something is behind it already"));
    assert!(with(&program(&["VCRUNTIME140.dll"], &[])).contains("+crt-static"));
    let mut other = front();
    other.extend([&b"/rustc/"[..], &[b'5'; 40], b"/library"].concat());
    assert!(with(&other).contains("another Rust (555"));

    let from = |package: &dyn Files| why(make(&front(), package));
    assert!(from(&flat("1.2.0")).contains("make it with stage-windows"));
    assert!(from(&crate::manifest::tests::made("1.2.0")).contains("not a package for Windows"));
    let mut changed = good.clone();
    changed.put(PROGRAM, b"MZ");
    assert_eq!(from(&changed), "liminal-xiu.exe: changed");
}

#[test]
fn the_words_are_read_once_and_in_any_case() {
    let read =
        |words: &[&str]| Words::read(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>());
    assert_eq!(read(&[]).unwrap(), Words::default());
    let all = read(&[
        "/Quiet",
        "/LOG",
        "l.txt",
        "/dir",
        r"D:\My Programs",
        "/uninstall",
    ])
    .unwrap();
    assert_eq!(
        all,
        Words {
            quiet: true,
            uninstall: true,
            dir: Some(r"D:\My Programs".into()),
            log: Some("l.txt".into()),
        }
    );
    for (bad, reason) in [
        (&["/dir"][..], "a name has to follow"),
        (&["/log", ""], "a name has to follow"),
        (&["/quiet", "/QUIET"], "given twice"),
        (&["/dir", "a", "/dir", "b"], "given twice"),
        (&["/silent"], "not a word of this setup"),
        (&["quiet"], "not a word of this setup"),
    ] {
        assert!(why(read(bad)).contains(reason), "{bad:?}");
    }
}

#[test]
fn an_installation_is_found_where_windows_lists_it() {
    let mut registry = FakeRegistry::default();
    let place = |registry: &FakeRegistry, named| programs(registry, r"C:\Own", named).unwrap();
    assert_eq!(place(&registry, None), r"C:\Own");
    for (listed, found) in [
        (r"D:\Tools\liminal-xiu", r"D:\Tools"),
        (r"D:\liminal-xiu", r"D:\"),
        (r"D:\Tools\other", r"C:\Own"),
        ("liminal-xiu", r"C:\Own"),
    ] {
        registry
            .set(APPS, PLACE, &Value::Text(listed.into()))
            .unwrap();
        assert_eq!(place(&registry, None), found);
        assert_eq!(place(&registry, Some("E:\\x")), "E:\\x");
    }
}

#[test]
fn without_a_window_each_outcome_has_its_code() {
    let mut home = Home::new();
    let report = quiet(&mut home.user(), &contents("1.1.0b"), true);
    assert_eq!(report.end, End::Nothing);
    let report = quiet(&mut home.user(), &contents("1.1.0b"), false);
    assert_eq!(report.end, End::Done, "{report:?}");
    assert!(report.lines[0].starts_with("1.1.0b is installed in C:\\"));
    assert_eq!(home.files().as_deref(), Some("1.1.0b"));
    home.assert_entries(Some("1.1.0b"));
    // the first time: PATH yes, the desktop no
    assert_eq!(home.has(), [false, true]);

    let report = quiet(&mut home.user(), &contents("1.2.0"), false);
    assert_eq!(report.lines[0], "1.1.0b is upgraded to 1.2.0.");
    home.assert_entries(Some("1.2.0"));

    // the same one repairs
    let broken = "liminal-xiu/versions/1.2.0/xiu.exe";
    home.programs.put(broken, b"broken");
    let report = quiet(&mut home.user(), &contents("1.2.0"), false);
    assert_eq!(
        (report.end, home.files().as_deref()),
        (End::Done, Some("1.2.0"))
    );

    // a newer one stays
    let before = home.clone();
    let report = quiet(&mut home.user(), &contents("1.1.2b"), false);
    assert_eq!(report.end, End::Newer);
    assert_eq!(report.lines, ["1.2.0 is installed, 1.1.2b is older."]);
    assert_eq!(home.programs.tree, before.programs.tree);

    // a program that runs stops every step before its first change
    let running = "liminal-xiu/versions/1.1.0b/liminal-xiu.exe";
    home.programs.used.insert(running.into());
    for (version, uninstall) in [("1.4.0", false), ("1.2.0", false), ("1.2.0", true)] {
        let report = quiet(&mut home.user(), &contents(version), uninstall);
        assert_eq!(report.end, End::Running);
        assert!(report.lines[0].contains(running), "{report:?}");
        assert_eq!(home.programs.tree, before.programs.tree);
        assert_eq!(home.registry.keys, before.registry.keys);
    }
    home.programs.used.clear();

    let report = quiet(&mut home.user(), &contents("1.2.0"), true);
    assert_eq!(report.end, End::Done);
    let settings = report.lines.join(" ");
    assert!(product::SETTINGS.iter().all(|s| settings.contains(s)));
    assert_eq!(home.files(), None);
    home.assert_entries(None);
}

#[test]
fn what_the_user_chose_stays_through_an_upgrade() {
    let mut home = Home::new();
    let wants = Wants {
        desktop: Some(true),
        path: Some(false),
    };
    act(&mut home.user(), &contents("1.1.0b"), Step::Install, wants);
    assert_eq!(home.has(), [true, false]);
    let new = contents("1.2.0");
    let manifest = check(&new).unwrap();
    let look = look(&mut home.user(), &manifest).unwrap();
    assert_eq!(
        (look.found, look.wants),
        (Found::Older("1.1.0b".into()), wants)
    );
    quiet(&mut home.user(), &new, false);
    assert_eq!(home.has(), [true, false]);
}

#[test]
fn a_newer_version_is_replaced_after_a_yes() {
    let mut home = Home::with(&["1.4.0"]);
    let older = contents("1.2.0");
    let manifest = check(&older).unwrap();
    let found = look(&mut home.user(), &manifest).unwrap();
    assert_eq!(found.found, Found::Newer("1.4.0".into()));
    let report = act(&mut home.user(), &older, Step::Install, found.wants);
    assert_eq!(
        (report.end, home.files().as_deref()),
        (End::Newer, Some("1.4.0"))
    );
    let report = act(&mut home.user(), &older, Step::Replace, found.wants);
    assert_eq!(
        (report.end, home.files().as_deref()),
        (End::Done, Some("1.2.0"))
    );
    home.assert_entries(Some("1.2.0"));
}

#[test]
fn an_upgrade_that_fails_leaves_the_old_version_and_can_be_run_again() {
    let start = Home::with(&["1.1.0b"]);
    let new = contents("1.2.0");
    let steps = {
        let mut whole = start.clone();
        quiet(&mut whole.user(), &new, false);
        whole.steps()
    };
    for step in 0..steps {
        let mut home = start.clone();
        home.stop_after(step);
        let report = quiet(&mut home.user(), &new, false);
        let now = home.files().unwrap();
        if report.end == End::Failed {
            let last = report.lines.last().unwrap();
            assert_eq!(*last, format!("{now} is installed."), "step {step}");
        }
        let mut home = home.after(Lost::Nothing);
        assert_eq!(quiet(&mut home.user(), &new, false).end, End::Done);
        assert_eq!(home.files().as_deref(), Some("1.2.0"), "step {step}");
        home.assert_entries(Some("1.2.0"));
    }
}

#[test]
fn what_a_stopped_uninstall_leaves_is_seen_until_nothing_is_left() {
    let mut start = Home::new();
    let new = contents("1.2.0");
    let manifest = check(&new).unwrap();
    quiet(&mut start.user(), &new, false);
    let mut seen = 0;
    for step in 0.. {
        let mut home = start.clone();
        home.stop_after(step);
        let done = home.user().uninstall().is_ok();
        let mut home = home.after(Lost::Nothing);
        let found = look(&mut home.user(), &manifest).unwrap();
        if found.remains {
            seen += 1;
            assert_eq!((found.found, home.files()), (Found::Nothing, None));
        } else if home.files().is_none() {
            home.assert_entries(None);
        }
        if done {
            assert!(!found.remains);
            break;
        }
    }
    assert!(seen > 5, "{seen}");
}

/// Real folders below the temporary one, and the registry in memory.
#[cfg(windows)]
#[test]
fn a_setup_on_the_disk_installs_upgrades_and_leaves_nothing() {
    let temp = crate::disk::tests::Temp::new("setup");
    let named = |name: &str| temp.0.join(name).to_str().unwrap().to_owned();
    let folders = Folders {
        programs: named("Programs"),
        menu: named("menu"),
        desktop: named("desktop"),
    };
    std::fs::create_dir(&folders.menu).unwrap();
    std::fs::create_dir(&folders.desktop).unwrap();
    let mut registry = FakeRegistry::default();
    let wants = Wants {
        desktop: Some(true),
        path: Some(true),
    };
    // nothing is made for an uninstall
    let nothing = quiet_in(&folders, &mut registry, &contents("1.2.0"), true);
    assert_eq!(nothing.end, End::Nothing);
    assert!(!temp.0.join("Programs").exists());
    for version in ["1.1.0b", "1.2.0"] {
        let package = contents(version);
        let report = with_user(&folders, &mut registry, true, |user| {
            act(user, &package, Step::Install, wants)
        })
        .unwrap();
        assert_eq!(report.end, End::Done, "{report:?}");
        assert_eq!(
            std::fs::read(folders.current(PROGRAM)).unwrap(),
            package.0[PROGRAM]
        );
        assert!(temp.0.join("desktop").join(crate::windows::LINK).is_file());
    }
    // two at once would damage each other
    let shown = with_user(&folders, &mut registry, false, |user| user.folders.clone()).unwrap();
    let other = Alone::new(&shown).unwrap();
    let busy = quiet_in(&folders, &mut registry, &contents("1.4.0"), false);
    assert_eq!(busy.end, End::Running);
    assert!(busy.lines[0].contains("another setup"), "{busy:?}");
    drop(other);
    // the drive is gone: the entries can go all the same, and nothing else is touched
    let away = named("away");
    std::fs::rename(&folders.programs, &away).unwrap();
    let mut left = registry.clone();
    let manifest = check(&contents("1.2.0")).unwrap();
    let found = with_user(&folders, &mut left, false, |user| look(user, &manifest));
    let found = found.unwrap().unwrap();
    assert_eq!((found.found, found.remains), (Found::Nothing, true));
    let report = quiet_in(&folders, &mut left, &contents("1.2.0"), true);
    assert_eq!(report.end, End::Done, "{report:?}");
    assert!(report.lines.iter().any(|l| l.starts_with("No version")));
    assert!(left.keys.values().all(|key| key.is_empty()));
    assert!(!Path::new(&folders.programs).exists());
    std::fs::rename(&away, &folders.programs).unwrap();
    let report = act_in(
        &folders,
        &mut registry,
        &contents("1.2.0"),
        Step::Install,
        wants,
    );
    assert_eq!(report.end, End::Done, "{report:?}");
    // only the folder of the installation was written to
    let names = |name: &str| std::fs::read_dir(named(name)).unwrap().count();
    assert_eq!([names("Programs"), names("menu"), names("desktop")], [1; 3]);
    let report = with_user(&folders, &mut registry, false, |user| {
        quiet(user, &contents("1.2.0"), true)
    })
    .unwrap();
    assert_eq!(report.end, End::Done, "{report:?}");
    assert_eq!([names("Programs"), names("menu"), names("desktop")], [0; 3]);
    assert!(registry.keys.values().all(|key| key.is_empty()));
}

#[test]
fn the_made_up_folders_are_not_this_accounts() {
    assert!(folders().programs.contains("Zoë B"));
}
