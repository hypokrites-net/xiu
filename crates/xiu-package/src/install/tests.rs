use super::*;
use crate::fake::{Clock, Fake, Lost};
use crate::linux::tests::staged;
use crate::manifest::{Entry, TREE};

const LINUX: System = System::Linux;
/// The user's own files in the same root.
const OWN: [&str; 4] = [
    "bin/my-script",
    "share/applications/other.desktop",
    "state/liminal-xiu/profiles.txt",
    "state/liminal-xiu/logs/xiu.log",
];

fn home() -> Fake {
    let mut home = Fake::default();
    for path in OWN {
        home.put(path, path.as_bytes());
    }
    home
}

fn own_files_are_there(home: &Fake) {
    for path in OWN {
        assert_eq!(home.open(path).as_deref(), Some(path.as_bytes()), "{path}");
    }
}

/// A package with one more file, or without one of the usual ones.
fn package(version: &str, more: Option<&str>) -> Fake {
    let mut tree = staged(version);
    if let Some(more) = more {
        let (mut m, _) = verify(&tree, ".local").unwrap();
        m.files.push(Entry::of(more, version.as_bytes(), false));
        m.files.sort_by(|a, b| a.path.cmp(&b.path));
        tree.put(&join(".local", more), version.as_bytes());
        tree.put(&join(".local", TREE.manifest), &m.bytes());
        verify(&tree, ".local").unwrap();
    }
    tree
}

fn installed(versions: &[&str]) -> Fake {
    let mut home = home();
    for (i, version) in versions.iter().enumerate() {
        let mut place = Place::new(&mut home, LINUX);
        let tree = package(version, None);
        let done = if i == 0 {
            place.install(&tree, ".local")
        } else {
            place.upgrade(&tree, ".local")
        }
        .unwrap();
        assert_eq!(done.kept, Vec::<String>::new());
    }
    home.settle();
    home
}

/// The version that a user finds: every file of the package at its place, or none at all. Anything between is a
/// broken installation.
fn in_use(home: &Fake) -> Option<String> {
    own_files_are_there(home);
    let mut copy = home.clone();
    let current = Place::new(&mut copy, LINUX).current().unwrap();
    let Some(version) = current else {
        for path in ["bin/liminal-xiu", "bin/xiu", crate::linux::ENTRY] {
            assert_eq!(home.open(path), None, "{path} without a version");
        }
        return None;
    };
    let folder = format!("lib/liminal-xiu/versions/{version}");
    let (manifest, _) = verify(home, &folder).unwrap();
    assert_eq!(manifest.version().unwrap().to_string(), version);
    for entry in &manifest.files {
        let found = home
            .open(&entry.path)
            .unwrap_or_else(|| panic!("{} of {version} is not there", entry.path));
        assert!(entry.fits(&found), "{} is not of {version}", entry.path);
    }
    Some(version)
}

type Step<'a> = &'a dyn Fn(&mut Fake) -> Result<Done>;

/// Stops `run` before each of its changes in turn, with and without a loss of power, and runs it again.
fn stop_everywhere(start: &Fake, run: Step, old: Option<&str>, new: Option<&str>) {
    let mut whole = start.clone();
    run(&mut whole).unwrap();
    let steps = whole.steps;
    assert_eq!(in_use(&whole).as_deref(), new);
    assert!(steps > 5);
    let (mut olds, mut news) = (0, 0);
    for step in 0..steps {
        for lost in [Lost::Nothing, Lost::All, Lost::AllButLast] {
            let mut stopped = start.clone();
            stopped.clock = Some(Clock::new(step));
            // after the switch a failure is only told, so the result does not matter
            let _ = run(&mut stopped);
            let mut home = stopped.after(lost);
            let found = in_use(&home);
            assert!(
                found.as_deref() == old || found.as_deref() == new,
                "step {step} {lost:?}: {found:?}"
            );
            if found.as_deref() == new {
                news += 1
            } else {
                olds += 1
            }
            // the same command again ends as if it had never been stopped
            if let Err(error) = run(&mut home) {
                assert_eq!(found.as_deref(), new, "step {step} {lost:?}: {error}");
            }
            assert_eq!(in_use(&home).as_deref(), new, "step {step} {lost:?}");
            if new.is_none() {
                assert!(
                    home.tree.keys().all(|k| !k.starts_with("lib/")),
                    "step {step} {lost:?}: {:?}",
                    home.tree.keys()
                );
            }
            assert!(
                home.tree
                    .keys()
                    .all(|k| !k.contains("incoming") && !k.ends_with(".new")),
                "step {step} {lost:?}"
            );
            // and whatever happened, everything can be taken away
            let mut place = Place::new(&mut home, LINUX);
            if new.is_some() {
                assert_eq!(place.uninstall().unwrap().kept, Vec::<String>::new());
                clean(&home);
            }
        }
    }
    assert!(olds > 0 && news > 0, "{olds} {news}");
}

/// Nothing of Xiu is left: only the user's files, and folders outside `lib/liminal-xiu`.
fn clean(home: &Fake) {
    own_files_are_there(home);
    let files: Vec<&String> = home
        .tree
        .iter()
        .filter(|(_, n)| **n != crate::fake::Node::Folder)
        .map(|(p, _)| p)
        .collect();
    assert_eq!(files.len(), OWN.len(), "{files:?}");
    assert!(!home.tree.contains_key("lib/liminal-xiu"));
}

#[test]
fn an_install_stopped_anywhere_is_nothing_or_whole() {
    let tree = package("1.2.0.1", None);
    stop_everywhere(
        &home(),
        &|home| Place::new(home, LINUX).install(&tree, ".local"),
        None,
        Some("1.2.0.1"),
    );
}

#[test]
fn an_upgrade_stopped_anywhere_is_the_old_or_the_new_version() {
    // the new version has one file more, the old one a file the new one has not, and an older one goes
    let mut start = installed(&["1.2.0.1"]);
    Place::new(&mut start, LINUX)
        .upgrade(&package("1.2.0.2", Some("share/man/man1/old.1")), ".local")
        .unwrap();
    start.settle();
    let tree = package("1.2.0.3", Some("share/man/man1/xiu.1"));
    let run = |home: &mut Fake| {
        let done = Place::new(home, LINUX).upgrade(&tree, ".local")?;
        Ok(done)
    };
    stop_everywhere(&start, &run, Some("1.2.0.2"), Some("1.2.0.3"));

    let mut home = start.clone();
    let done = run(&mut home).unwrap();
    assert_eq!(
        (done.before.as_deref(), done.version.as_deref()),
        (Some("1.2.0.2"), Some("1.2.0.3"))
    );
    assert_eq!(done.kept, Vec::<String>::new());
    assert_eq!(
        home.open("share/man/man1/xiu.1").as_deref(),
        Some(b"1.2.0.3".as_slice())
    );
    assert!(!home.tree.contains_key("share/man/man1/old.1"));
    // the one before stays, the one before that does not
    assert!(home.tree.contains_key("lib/liminal-xiu/versions/1.2.0.2"));
    assert!(!home.tree.contains_key("lib/liminal-xiu/versions/1.2.0.1"));
}

#[test]
fn a_rollback_stopped_anywhere_is_the_old_or_the_new_version() {
    let mut start = home();
    Place::new(&mut start, LINUX)
        .install(&package("1.2.0.1", Some("share/man/man1/old.1")), ".local")
        .unwrap();
    Place::new(&mut start, LINUX)
        .upgrade(&package("1.2.0.2", Some("share/man/man1/new.1")), ".local")
        .unwrap();
    start.settle();
    stop_everywhere(
        &start,
        &|home| Place::new(home, LINUX).rollback(),
        Some("1.2.0.2"),
        Some("1.2.0.1"),
    );

    let mut home = start.clone();
    Place::new(&mut home, LINUX).rollback().unwrap();
    assert!(
        home.tree.contains_key("share/man/man1/old.1")
            && !home.tree.contains_key("share/man/man1/new.1")
    );
    let error = Place::new(&mut home, LINUX)
        .rollback()
        .unwrap_err()
        .to_string();
    assert_eq!(error, "no version before 1.2.0.1 is here");
    // and forward again
    Place::new(&mut home, LINUX)
        .upgrade(&package("1.2.0.2", None), ".local")
        .unwrap();
    assert_eq!(in_use(&home).as_deref(), Some("1.2.0.2"));
}

#[test]
fn an_uninstall_stopped_anywhere_is_whole_or_gone() {
    let start = installed(&["1.2.0.1", "1.2.0.2"]);
    let run = |home: &mut Fake| Place::new(home, LINUX).uninstall();
    stop_everywhere(&start, &run, Some("1.2.0.2"), None);
    let mut home = start.clone();
    assert_eq!(run(&mut home).unwrap().kept, Vec::<String>::new());
    clean(&home);
    assert_eq!(
        run(&mut home).unwrap_err().to_string(),
        "nothing is installed here"
    );
    // a stopped one does not stand in the way of a new installation
    let steps = {
        let mut whole = start.clone();
        run(&mut whole).unwrap();
        whole.steps
    };
    for step in 0..steps {
        let mut stopped = start.clone();
        stopped.clock = Some(Clock::new(step));
        let _ = run(&mut stopped);
        let mut home = stopped.after(Lost::All);
        if in_use(&home).is_none() {
            Place::new(&mut home, LINUX)
                .install(&package("1.2.0.2", None), ".local")
                .unwrap();
            assert_eq!(in_use(&home).as_deref(), Some("1.2.0.2"), "step {step}");
        }
    }
}

#[test]
fn an_uninstall_keeps_what_was_changed_or_added() {
    let mut home = installed(&["1.2.0.1", "1.2.0.2"]);
    let version = "lib/liminal-xiu/versions/1.2.0.2";
    home.put(&format!("{version}/bin/xiu"), b"patched");
    home.put(&format!("{version}/share/mine"), b"mine");
    // a link of ours that the user replaced
    home.tree.remove("bin/liminal-xiu");
    home.put("bin/liminal-xiu", b"a wrapper");
    let done = Place::new(&mut home, LINUX).uninstall().unwrap();
    assert_eq!(
        done.kept,
        [
            "bin/liminal-xiu".to_owned(),
            format!("{version}/bin/xiu"),
            format!("{version}/share/mine")
        ]
    );
    assert_eq!(home.open("bin/liminal-xiu").unwrap(), b"a wrapper");
    assert_eq!(
        home.open(&format!("{version}/bin/xiu")).unwrap(),
        b"patched"
    );
    assert_eq!(
        home.open(&format!("{version}/share/mine")).unwrap(),
        b"mine"
    );
    let files = home
        .tree
        .iter()
        .filter(|(p, n)| p.starts_with("lib/") && **n != crate::fake::Node::Folder);
    assert_eq!(files.count(), 2);
    // that version cannot come back over the user's files; another one can
    home.tree.remove("bin/liminal-xiu");
    home.settle();
    let before = home.tree.clone();
    let error = Place::new(&mut home, LINUX)
        .install(&package("1.2.0.2", None), ".local")
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        format!("{version}/bin/xiu: in the way\n{version}/share/mine: in the way")
    );
    assert_eq!(home.tree, before);
    Place::new(&mut home, LINUX)
        .install(&package("1.2.0.4", None), ".local")
        .unwrap();
    assert_eq!(in_use(&home).as_deref(), Some("1.2.0.4"));
    assert_eq!(
        home.open(&format!("{version}/bin/xiu")).unwrap(),
        b"patched"
    );
}

#[test]
fn a_file_of_the_user_in_the_way_stops_it_before_the_first_change() {
    let tree = package("1.2.0.1", None);
    for (path, why) in [
        (
            "bin/xiu",
            "bin/xiu: in the way, it is not of this installation",
        ),
        (
            "share/applications/liminal-xiu.desktop",
            "share/applications/liminal-xiu.desktop: in the way",
        ),
        ("share/icons", "share/icons: in the way, it is not a folder"),
        (
            "lib/liminal-xiu",
            "lib/liminal-xiu: in the way, it is not a folder",
        ),
        (
            "lib/liminal-xiu/current",
            "lib/liminal-xiu/current: in the way, it is not a link to a version",
        ),
        (
            "lib/liminal-xiu/incoming/x",
            "lib/liminal-xiu/incoming/x: in the way",
        ),
    ] {
        let mut home = home();
        home.put(path, b"the user's");
        let before = home.tree.clone();
        let error = Place::new(&mut home, LINUX)
            .install(&tree, ".local")
            .unwrap_err()
            .to_string();
        assert!(error.contains(why), "{path}: {error}");
        assert_eq!(home.tree, before, "{path}");
    }
    // a link elsewhere is the user's too, and so is a folder that is one
    for (path, to) in [
        ("bin/xiu", "/opt/xiu"),
        ("bin/xiu", "bin/my-script"),
        ("share/icons", "/usr/share/icons"),
        ("lib", "/srv"),
    ] {
        let mut home = home();
        home.link(path, to).unwrap_or_else(|_| panic!("{path}"));
        home.settle();
        let before = home.tree.clone();
        let error = Place::new(&mut home, LINUX)
            .install(&tree, ".local")
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!("{path}: in the way")),
            "{path}: {error}"
        );
        assert_eq!(home.tree, before, "{path}");
    }
}

#[test]
fn a_new_file_of_an_upgrade_does_not_replace_the_users() {
    let mut home = installed(&["1.2.0.1"]);
    home.put("share/man/man1/xiu.1", b"mine");
    let before = home.tree.clone();
    let tree = package("1.2.0.2", Some("share/man/man1/xiu.1"));
    assert!(
        Place::new(&mut home, LINUX)
            .upgrade(&tree, ".local")
            .is_err()
    );
    assert_eq!(home.tree, before);
}

#[test]
fn each_command_has_its_case() {
    let one = package("1.2.0.1", None);
    let two = package("1.2.0.2", None);
    let mut empty = home();
    let mut place = Place::new(&mut empty, LINUX);
    for error in [
        place.upgrade(&one, ".local"),
        place.rollback(),
        place.uninstall(),
    ] {
        assert!(
            error
                .unwrap_err()
                .to_string()
                .starts_with("nothing is installed here")
        );
    }
    let mut home = installed(&["1.2.0.2"]);
    let before = home.tree.clone();
    let mut place = Place::new(&mut home, LINUX);
    let why = |r: Result<Done>| r.unwrap_err().to_string();
    assert_eq!(
        why(place.install(&package("1.2.0.4", None), ".local")),
        "1.2.0.2 is installed here: use upgrade"
    );
    assert_eq!(
        why(place.upgrade(&one, ".local")),
        "1.2.0.2 is installed, 1.2.0.1 is older: use rollback"
    );
    assert_eq!(why(place.rollback()), "no version before 1.2.0.2 is here");
    // the same again is done already, another build of the same number is not
    assert_eq!(
        place.install(&two, ".local").unwrap().version.as_deref(),
        Some("1.2.0.2")
    );
    assert_eq!(
        place.upgrade(&two, ".local").unwrap().version.as_deref(),
        Some("1.2.0.2")
    );
    let other = package("1.2.0.2", Some("share/more"));
    assert!(why(place.upgrade(&other, ".local")).contains("differs from this package"));
    assert!(
        why(Place::new(&mut home, System::Windows).install(&two, ".local"))
            .contains("not for windows-x86_64")
    );
    assert_eq!(home.tree, before);
}

#[test]
fn a_damaged_package_or_version_is_not_used() {
    let mut tree = package("1.2.0.2", None);
    tree.put(".local/bin/xiu", b"changed");
    let mut home = installed(&["1.2.0.1"]);
    let before = home.tree.clone();
    let error = Place::new(&mut home, LINUX)
        .upgrade(&tree, ".local")
        .unwrap_err()
        .to_string();
    assert_eq!(error, "bin/xiu: changed");
    assert_eq!(home.tree, before);

    let mut home = installed(&["1.2.0.1", "1.2.0.2"]);
    home.put("lib/liminal-xiu/versions/1.2.0.1/bin/xiu", b"changed");
    let error = Place::new(&mut home, LINUX)
        .rollback()
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        "no version before 1.2.0.2 is here\n1.2.0.1: bin/xiu: changed"
    );
    assert_eq!(in_use(&home).as_deref(), Some("1.2.0.2"));
}

#[test]
fn a_repair_puts_back_what_is_missing_or_changed_and_nothing_else() {
    let tree = package("1.2.0.2", None);
    let version = "lib/liminal-xiu/versions/1.2.0.2";
    let repair = |home: &mut Fake| Place::new(home, LINUX).repair(&tree, ".local");
    let mut home = installed(&["1.2.0.1", "1.2.0.2"]);
    let before = home.tree.clone();
    // whole: nothing is written but the switch, to where it is
    repair(&mut home).unwrap();
    assert_eq!(home.tree, before);

    let mut start = home.clone();
    start.put(&format!("{version}/bin/xiu"), b"changed");
    start.tree.remove(&format!("{version}/bin/liminal-xiu"));
    start
        .tree
        .retain(|p, _| !p.starts_with(&format!("{version}/share/doc")));
    start.put(&format!("{version}/{}", TREE.manifest), b"{");
    start.tree.remove("bin/xiu");
    start.settle();
    let mut home = start.clone();
    let done = repair(&mut home).unwrap();
    assert_eq!(
        (done.version, done.before.as_deref()),
        (Some("1.2.0.2".into()), Some("1.2.0.2"))
    );
    assert_eq!(done.kept, Vec::<String>::new());
    // `put` of the test loses the mark of a program: the files alone are held against each other
    let files = |home: &Fake| {
        let all = home.tree.keys().map(|p| (p.clone(), home.open(p)));
        all.collect::<Vec<_>>()
    };
    let mut whole = Fake::default();
    whole.tree = before.clone();
    assert_eq!(files(&home), files(&whole));
    assert_eq!(in_use(&home).as_deref(), Some("1.2.0.2"));
    // the whole folder is gone, the link to it is not
    let mut gone = start.clone();
    gone.tree.retain(|p, _| !p.starts_with(version));
    gone.settle();
    repair(&mut gone).unwrap();
    assert_eq!(files(&gone), files(&whole));

    let steps = home.steps;
    for step in 0..steps {
        for lost in [Lost::Nothing, Lost::All, Lost::AllButLast] {
            let mut stopped = start.clone();
            stopped.clock = Some(Clock::new(step));
            let _ = repair(&mut stopped);
            let mut home = stopped.after(lost);
            repair(&mut home).unwrap_or_else(|e| panic!("step {step} {lost:?}: {e}"));
            assert_eq!(files(&home), files(&whole), "step {step} {lost:?}");
        }
    }
}

#[test]
fn a_repair_is_refused_before_its_first_change() {
    let two = package("1.2.0.2", None);
    let why = |home: &mut Fake, tree: &Fake| {
        let before = home.tree.clone();
        let error = Place::new(home, LINUX).repair(tree, ".local");
        assert_eq!(home.tree, before);
        error.unwrap_err().to_string()
    };
    let version = "lib/liminal-xiu/versions/1.2.0.2";
    assert_eq!(why(&mut home(), &two), NOTHING);
    let mut start = installed(&["1.2.0.2"]);
    assert_eq!(
        why(&mut start, &package("1.2.0.4", None)),
        "1.2.0.2 is installed here, the package is 1.2.0.4"
    );
    // a damaged version whose program runs
    let mut home = start.clone();
    home.put(&format!("{version}/bin/xiu"), b"changed");
    home.used.insert(format!("{version}/bin/liminal-xiu"));
    assert!(why(&mut home, &two).contains("in use, close Xiu first"));
    // a link or a folder in the place of a file
    let mut home = start.clone();
    home.tree.remove(&format!("{version}/bin/xiu"));
    home.link(&format!("{version}/bin/xiu"), "bin/my-script")
        .unwrap();
    home.settle();
    assert!(why(&mut home, &two).contains("bin/xiu: in the way"));
    let mut home = start.clone();
    home.tree
        .retain(|p, _| !p.starts_with(&format!("{version}/bin")));
    home.link(&format!("{version}/bin"), "bin").unwrap();
    home.settle();
    assert!(why(&mut home, &two).contains("bin: in the way, it is not a folder"));
    // what the user put beside the files stays, and is told
    let mut home = start.clone();
    home.put(&format!("{version}/mine"), b"mine");
    let done = Place::new(&mut home, LINUX).repair(&two, ".local").unwrap();
    assert_eq!(done.kept, ["mine: not in the manifest"]);
}

#[test]
fn a_newer_version_goes_only_when_it_is_said() {
    let mut home = installed(&["1.2.0.4"]);
    let older = package("1.2.0.2", None);
    let mut place = Place::new(&mut home, LINUX);
    assert!(place.put(&older, ".local", How::Upgrade).is_err());
    let done = place.put(&older, ".local", How::Replace).unwrap();
    assert_eq!(done.before.as_deref(), Some("1.2.0.4"));
    assert_eq!(in_use(&home).as_deref(), Some("1.2.0.2"));
    // and back
    Place::new(&mut home, LINUX)
        .upgrade(&package("1.2.0.4", None), ".local")
        .unwrap();
    assert_eq!(in_use(&home).as_deref(), Some("1.2.0.4"));
}

#[test]
fn a_link_inside_a_version_is_not_followed_when_it_goes() {
    let mut home = installed(&["1.2.0.1"]);
    // the version's bin is now the user's folder with a file of the same content
    let folder = "lib/liminal-xiu/versions/1.2.0.1";
    let xiu = home.read(&format!("{folder}/bin/xiu")).unwrap();
    home.put("elsewhere/xiu", &xiu);
    home.tree
        .retain(|p, _| !p.starts_with(&format!("{folder}/bin")));
    home.link(&format!("{folder}/bin"), "elsewhere").unwrap();
    home.settle();
    let done = Place::new(&mut home, LINUX).uninstall().unwrap();
    assert_eq!(done.kept, [format!("{folder}/bin")]);
    assert_eq!(home.open("elsewhere/xiu"), Some(xiu));
}

#[test]
fn a_link_of_the_user_at_our_name_stays() {
    let mut home = installed(&["1.2.0.1"]);
    home.remove_link("bin/xiu").unwrap();
    home.link("bin/xiu", "bin/my-script").unwrap();
    // the user keeps the icons elsewhere now
    home.tree.retain(|p, _| !p.starts_with("share/icons"));
    home.link("share/icons", "elsewhere").unwrap();
    home.settle();
    let done = Place::new(&mut home, LINUX).uninstall().unwrap();
    assert_eq!(done.kept, ["bin/xiu", "share/icons"]);
    assert_eq!(home.open("bin/xiu").as_deref(), Some(OWN[0].as_bytes()));
    assert!(home.tree.contains_key("share/icons") && !home.tree.contains_key("bin/liminal-xiu"));
}

#[test]
fn a_version_in_use_stays_whole() {
    let start = installed(&["1.2.0.1", "1.2.0.2"]);
    let program = |v: &str| format!("lib/liminal-xiu/versions/{v}/bin/liminal-xiu");
    // the version that an upgrade would take away
    let mut home = start.clone();
    home.used.insert(program("1.2.0.1"));
    let done = Place::new(&mut home, LINUX)
        .upgrade(&package("1.2.0.3", None), ".local")
        .unwrap();
    assert_eq!(
        done.kept,
        [format!("{}: in use, close Xiu first", program("1.2.0.1"))]
    );
    assert_eq!(in_use(&home).as_deref(), Some("1.2.0.3"));
    verify(&home, "lib/liminal-xiu/versions/1.2.0.1").unwrap();
    // the next one takes it
    home.used.clear();
    Place::new(&mut home, LINUX)
        .upgrade(&package("1.2.0.4", None), ".local")
        .unwrap();
    assert!(!home.tree.contains_key("lib/liminal-xiu/versions/1.2.0.1"));

    // an uninstall is refused before its first change, whichever version runs
    for version in ["1.2.0.1", "1.2.0.2"] {
        let mut home = start.clone();
        home.used.insert(program(version));
        let error = Place::new(&mut home, LINUX)
            .uninstall()
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            format!("{}: in use, close Xiu first", program(version))
        );
        assert_eq!(home.tree, start.tree);
    }

    // the running program itself goes aside, and says where to
    let mut home = start.clone();
    let own = "lib/liminal-xiu/versions/1.2.0.2/bin/xiu".to_owned();
    home.used.insert(own.clone());
    let done = Place::new(&mut home, LINUX)
        .run_by(Some(own.clone()))
        .uninstall()
        .unwrap();
    assert_eq!(
        (done.aside.as_deref(), done.kept.len()),
        (Some("aside.exe"), 0)
    );
    assert_eq!(home.aside, BTreeSet::from([own]));
    clean(&home);
}
