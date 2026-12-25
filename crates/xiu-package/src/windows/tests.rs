use std::collections::BTreeMap;

use super::*;
use crate::fake::{Clock, Fake, FakeRegistry, Lost};
use crate::manifest::Mode;
use crate::manifest::tests::binaries;
use crate::version::Version;

const PROGRAMS: &str = r"C:\Users\Zoë B\AppData\Local\Programs";
const MENU: &str = r"C:\Users\Zoë B\Start Menu\Programs";
const OTHER: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Other";

fn folders() -> Folders {
    Folders {
        programs: PROGRAMS.into(),
        menu: MENU.into(),
    }
}

/// The flat folder of a Windows build.
fn flat(version: &str) -> Fake {
    let mut folder = binaries(System::Windows, Mode::Desktop, version);
    folder.create(FLAT.notices, b"notices", false).unwrap();
    let programs = Mode::Desktop
        .programs(System::Windows)
        .iter()
        .map(|p| format!("{p}.exe"));
    let mut entries: Vec<Entry> = programs
        .map(|p| Entry::of(&p, &folder.read(&p).unwrap(), true))
        .collect();
    entries.push(Entry::of(FLAT.notices, b"notices", false));
    let version = Version::parse(version).unwrap();
    let manifest = Manifest::new(version, System::Windows, Mode::Desktop, vec![], entries);
    folder
        .create(FLAT.manifest, &manifest.bytes(), false)
        .unwrap();
    folder
}

fn package(version: &str) -> Fake {
    let mut out = Fake::default();
    stage(&flat(version), &mut out).unwrap();
    out
}

/// One user's computer, with programs of others.
#[derive(Clone, Default)]
struct Home {
    programs: Fake,
    menu: Fake,
    registry: FakeRegistry,
    own: Option<String>,
}

impl Home {
    fn new() -> Self {
        let mut home = Self::default();
        home.programs.put("Other/other.exe", b"other");
        home.programs
            .put("Liminal/Xiu/profiles.txt", b"the user's state");
        home.menu.put("Other.lnk", b"other");
        home.registry
            .set(OTHER, "DisplayName", &Value::Text("Other".into()))
            .unwrap();
        home.settle();
        home
    }
    fn with(versions: &[&str]) -> Self {
        let mut home = Self::new();
        for (i, version) in versions.iter().enumerate() {
            let package = package(version);
            let done = if i == 0 {
                home.user().install(&package)
            } else {
                home.user().upgrade(&package)
            };
            assert_eq!(done.unwrap().kept, Vec::<String>::new());
        }
        home.settle();
        home
    }
    fn settle(&mut self) {
        self.programs.settle();
        self.menu.settle();
        self.registry.settle();
    }
    fn user(&mut self) -> User<'_> {
        User {
            folders: folders(),
            programs: &mut self.programs,
            menu: &mut self.menu,
            registry: &mut self.registry,
            own: self.own.clone(),
        }
    }
    fn stop_after(&mut self, steps: usize) {
        let clock = Some(Clock::new(steps));
        self.programs.clock = clock.clone();
        self.menu.clock = clock.clone();
        self.registry.clock = clock;
    }
    fn after(&self, lost: Lost) -> Self {
        Self {
            programs: self.programs.after(lost),
            menu: self.menu.after(lost),
            registry: self.registry.after(lost),
            own: self.own.clone(),
        }
    }
    fn steps(&self) -> usize {
        self.programs.steps + self.menu.steps + self.registry.steps
    }
    /// The version whose files are in use, whole; and that nothing of others changed.
    fn files(&self) -> Option<String> {
        assert_eq!(self.programs.open("Other/other.exe").unwrap(), b"other");
        assert_eq!(
            self.programs.open("Liminal/Xiu/profiles.txt").unwrap(),
            b"the user's state"
        );
        assert_eq!(self.menu.open("Other.lnk").unwrap(), b"other");
        assert_eq!(
            self.registry.keys[OTHER],
            BTreeMap::from([("DisplayName".into(), Value::Text("Other".into()))])
        );
        let version = Place::new(&mut self.programs.clone(), System::Windows)
            .current()
            .unwrap()?;
        verify(&self.programs, &format!("liminal-xiu/versions/{version}")).unwrap();
        assert!(
            self.programs
                .open("liminal-xiu/current/liminal-xiu.exe")
                .is_some()
        );
        Some(version)
    }
    /// The three entries say this version, or are not there.
    fn assert_entries(&self, version: Option<&str>) {
        let Some(version) = version else {
            assert_eq!(self.registry.keys.keys().collect::<Vec<_>>(), [OTHER]);
            assert_eq!(self.menu.list("").unwrap(), ["Other.lnk"]);
            return;
        };
        let app = &self.registry.keys[APPS];
        assert_eq!(app["DisplayVersion"], Value::Text(version.into()));
        assert_eq!(
            app["InstallLocation"],
            Value::Text(format!("{PROGRAMS}\\liminal-xiu"))
        );
        let size: usize = ["liminal-xiu.exe", "xiu.exe", TOOL, ICON, FLAT.notices]
            .iter()
            .map(|f| {
                self.programs
                    .open(&format!("liminal-xiu/current/{f}"))
                    .unwrap()
                    .len()
            })
            .sum();
        assert_eq!(
            app["EstimatedSize"],
            Value::Number(size.div_ceil(1024) as u32)
        );
        assert_eq!(app.len(), 10);
        let target = format!("{PROGRAMS}\\liminal-xiu\\current\\liminal-xiu.exe");
        assert_eq!(
            self.registry.keys[RUN_BOX],
            BTreeMap::from([(String::new(), Value::Text(target.clone()))])
        );
        assert_eq!(
            shortcut::target(&self.menu.open(LINK).unwrap()),
            Some(target)
        );
        assert_eq!(self.menu.list("").unwrap().len(), 2);
    }
}

type Step<'a> = &'a dyn Fn(&mut Home) -> Result<Done>;

fn stop_everywhere(start: &Home, run: Step, old: Option<&str>, new: Option<&str>) {
    let mut whole = start.clone();
    run(&mut whole).unwrap();
    assert_eq!(whole.files().as_deref(), new);
    whole.assert_entries(new);
    let steps = whole.steps();
    // what is done lasts
    assert_eq!(whole.menu.after(Lost::All).tree, whole.menu.tree);
    assert_eq!(whole.programs.after(Lost::All).tree, whole.programs.tree);
    assert!(steps > 3);
    for step in 0..steps {
        for lost in [Lost::Nothing, Lost::All, Lost::AllButLast] {
            let mut stopped = start.clone();
            stopped.stop_after(step);
            let _ = run(&mut stopped);
            let mut home = stopped.after(lost);
            let found = home.files();
            assert!(
                found.as_deref() == old || found.as_deref() == new,
                "step {step} {lost:?}: {found:?}"
            );
            // the same again finishes; a rollback that is through, and an uninstall that is, say so
            let again = run(&mut home);
            if let Err(error) = &again {
                assert_eq!(
                    home.files().as_deref(),
                    new,
                    "step {step} {lost:?}: {error}"
                );
            }
            assert_eq!(home.files().as_deref(), new, "step {step} {lost:?}");
            if new.is_none() || again.is_ok() {
                home.assert_entries(new);
            }
            if new.is_some() {
                assert_eq!(home.user().uninstall().unwrap().kept, Vec::<String>::new());
                assert_eq!(home.files(), None);
                home.assert_entries(None);
            }
        }
    }
}

#[test]
fn an_install_stopped_anywhere_can_be_finished_or_removed() {
    let package = package("1.0.0.2");
    stop_everywhere(
        &Home::new(),
        &|home| home.user().install(&package),
        None,
        Some("1.0.0.2"),
    );
}

#[test]
fn an_upgrade_stopped_anywhere_has_the_old_or_the_new_files() {
    let start = Home::with(&["1.0.0.1", "1.0.0.2"]);
    let package = package("1.0.0.4");
    stop_everywhere(
        &start,
        &|home| home.user().upgrade(&package),
        Some("1.0.0.2"),
        Some("1.0.0.4"),
    );
}

#[test]
fn a_rollback_stopped_anywhere_has_the_old_or_the_new_files() {
    let start = Home::with(&["1.0.0.1", "1.0.0.2"]);
    stop_everywhere(
        &start,
        &|home| home.user().rollback(),
        Some("1.0.0.2"),
        Some("1.0.0.1"),
    );
}

#[test]
fn an_uninstall_stopped_anywhere_can_be_finished() {
    let mut start = Home::with(&["1.0.0.1", "1.0.0.2"]);
    // by the program in the version itself
    let own = "liminal-xiu/versions/1.0.0.2/xiu-package.exe";
    start.own = Some(own.into());
    start.programs.used.insert(own.into());
    stop_everywhere(
        &start,
        &|home| home.user().uninstall(),
        Some("1.0.0.2"),
        None,
    );
    // as long as another program is there, this one is: it has to finish
    for step in 0.. {
        let mut home = start.clone();
        home.stop_after(step);
        let done = home.user().uninstall().is_ok();
        let mut left = home
            .programs
            .tree
            .keys()
            .filter(|p| p.starts_with("liminal-xiu/"));
        if !home.programs.tree.contains_key(own) {
            assert!(left.all(|p| !p.ends_with(".exe")), "step {step}");
        }
        if done {
            break;
        }
    }
    let mut home = start.clone();
    let done = home.user().uninstall().unwrap();
    assert_eq!(
        (done.aside.as_deref(), done.before.as_deref()),
        (Some("aside.exe"), Some("1.0.0.2"))
    );
    assert!(home.programs.aside.contains(own));
    assert_eq!(home.user().uninstall().unwrap_err().to_string(), NOTHING);
}

#[test]
fn a_running_xiu_is_told_and_keeps_everything() {
    let start = Home::with(&["1.0.0.1", "1.0.0.2"]);
    let running = "liminal-xiu/versions/1.0.0.1/liminal-xiu.exe";
    let mut home = start.clone();
    home.programs.used.insert(running.into());
    let error = home.user().uninstall().unwrap_err().to_string();
    assert_eq!(error, format!("{running}: in use, close Xiu first"));
    assert_eq!(
        (&home.programs.tree, &home.menu.tree),
        (&start.programs.tree, &start.menu.tree)
    );
    home.assert_entries(Some("1.0.0.2"));
    // an upgrade goes on beside it and leaves the version that runs
    let done = home.user().upgrade(&package("1.0.0.4")).unwrap();
    assert_eq!(done.kept, [format!("{running}: in use, close Xiu first")]);
    verify(&home.programs, "liminal-xiu/versions/1.0.0.1").unwrap();
    home.assert_entries(Some("1.0.0.4"));
}

#[test]
fn an_entry_of_somebody_else_is_never_changed() {
    let text = |t: &str| Value::Text(t.into());
    let elsewhere = Folders {
        programs: r"D:\Else".into(),
        ..folders()
    };
    type Change<'a> = Box<dyn Fn(&mut Home) + 'a>;
    let cases: [(&str, Change); 6] = [
        (
            "Uninstall\\LiminalXiu: it belongs to D:\\Else\\liminal-xiu",
            Box::new(|h| {
                h.registry
                    .set(APPS, MARK, &text("D:\\Else\\liminal-xiu"))
                    .unwrap();
            }),
        ),
        (
            "Uninstall\\LiminalXiu: not of this installation",
            Box::new(|h| {
                h.registry
                    .set(APPS, "DisplayName", &text("Liminal Xiu"))
                    .unwrap();
            }),
        ),
        (
            "App Paths\\liminal-xiu.exe: it belongs to D:\\own.exe",
            Box::new(|h| {
                h.registry.set(RUN_BOX, "", &text("D:\\own.exe")).unwrap();
            }),
        ),
        (
            "App Paths\\liminal-xiu.exe: not of this installation",
            Box::new(|h| {
                h.registry
                    .set(&format!("{RUN_BOX}\\sub"), "", &text("x"))
                    .unwrap();
                h.registry.keys.insert(RUN_BOX.into(), BTreeMap::new());
            }),
        ),
        (
            "Liminal Xiu.lnk: it belongs to D:\\Else\\liminal-xiu\\current\\liminal-xiu.exe",
            Box::new(move |h| {
                h.menu.put(LINK, &elsewhere.shortcut());
            }),
        ),
        (
            "Liminal Xiu.lnk: not a shortcut of this installation",
            Box::new(|h| h.menu.put(LINK, b"mine")),
        ),
    ];
    for (why, change) in cases {
        // before an installation: refused, nothing written
        let mut home = Home::new();
        change(&mut home);
        home.settle();
        let before = home.clone();
        let same = |home: &Home| {
            assert_eq!(home.menu.tree, before.menu.tree, "{why}");
            assert_eq!(home.registry.keys, before.registry.keys, "{why}");
        };
        let error = home
            .user()
            .install(&package("1.0.0.2"))
            .unwrap_err()
            .to_string();
        assert!(error.contains(why), "{why}: {error}");
        same(&home);
        assert_eq!(home.programs.tree, before.programs.tree);
        assert!(home.user().uninstall().is_err());
        same(&home);

        // it took the place of ours: an uninstall leaves it and says so
        let mut home = Home::with(&["1.0.0.2"]);
        home.registry.keys.remove(if why.contains("App Paths") {
            RUN_BOX
        } else {
            ""
        });
        if why.contains("Uninstall") {
            home.registry.keys.remove(APPS);
        }
        change(&mut home);
        let (link, keys) = (home.menu.open(LINK), home.registry.keys.clone());
        assert!(home.user().upgrade(&package("1.0.0.4")).is_err());
        let done = home.user().uninstall().unwrap();
        assert_eq!(done.kept.len(), 1, "{:?}", done.kept);
        assert!(done.kept[0].contains(why), "{:?}", done.kept);
        assert_eq!(home.files(), None);
        if why.contains(".lnk") {
            assert_eq!(home.menu.open(LINK), link);
        } else {
            let key = if why.contains("App Paths") {
                RUN_BOX
            } else {
                APPS
            };
            assert_eq!(home.registry.keys[key], keys[key]);
        }
    }
}

#[test]
fn entries_of_an_older_version_and_of_windows_are_taken_over() {
    let mut home = Home::with(&["1.0.0.2"]);
    // an older version wrote less, and other words
    home.registry
        .keys
        .get_mut(APPS)
        .unwrap()
        .remove("QuietUninstallString");
    home.registry
        .set(APPS, "DisplayName", &Value::Text("Xiu".into()))
        .unwrap();
    home.registry.keys.remove(RUN_BOX);
    // Windows wrote the shortcut anew with a list of shell items
    let mut link = home.menu.open(LINK).unwrap();
    link[20] |= 1;
    link.splice(76..76, [4, 0, 9, 9, 0, 0]);
    home.menu.put(LINK, &link);
    home.user().upgrade(&package("1.0.0.4")).unwrap();
    home.assert_entries(Some("1.0.0.4"));
    assert_eq!(
        home.registry.keys[APPS]["DisplayName"],
        Value::Text("Liminal Xiu".into())
    );
    assert_eq!(home.menu.open(LINK).unwrap(), link);
    home.user().uninstall().unwrap();
    home.assert_entries(None);
}

#[test]
fn a_value_that_was_added_stays_and_is_told() {
    let mut home = Home::with(&["1.0.0.2"]);
    home.registry
        .set(RUN_BOX, "Path", &Value::Text("mine".into()))
        .unwrap();
    let done = home.user().uninstall().unwrap();
    assert_eq!(
        done.kept,
        [format!(
            "registry, {RUN_BOX}: it has more values than this installation wrote"
        )]
    );
    assert_eq!(
        home.registry.keys[RUN_BOX],
        BTreeMap::from([("Path".into(), Value::Text("mine".into()))])
    );
}

#[test]
fn a_part_of_a_shortcut_that_is_not_ours_stays() {
    let half = install_half();
    let mut home = Home::new();
    home.menu.put(&half, b"mine");
    let error = home
        .user()
        .install(&package("1.0.0.2"))
        .unwrap_err()
        .to_string();
    assert_eq!(error, "Start menu, Liminal Xiu.lnk.new: in the way");
    assert_eq!(home.files(), None);
    assert_eq!(home.menu.open(&half).unwrap(), b"mine");
}

#[test]
fn two_installs_one_after_the_other_are_one() {
    let mut home = Home::with(&["1.0.0.2"]);
    let done = home.user().install(&package("1.0.0.2")).unwrap();
    assert_eq!(done.before, done.version);
    assert_eq!(home.steps(), 0, "nothing is written again");
    let error = home
        .user()
        .install(&package("1.0.0.4"))
        .unwrap_err()
        .to_string();
    assert_eq!(error, "1.0.0.2 is installed here: use upgrade");
    home.assert_entries(Some("1.0.0.2"));
}

#[test]
fn the_package_is_the_flat_folder_with_the_icon() {
    let out = package("1.0.0.2");
    let (manifest, _) = verify(&out, "").unwrap();
    let names: Vec<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(names, [FLAT.notices, PROGRAM, ICON, TOOL, "xiu.exe"]);
    assert_eq!(out.read(ICON).unwrap(), icon::ico());
    // again from the package itself
    let mut again = Fake::default();
    stage(&out, &mut again).unwrap();
    assert_eq!(again.tree, out.tree);
    let mut full = Fake::default();
    full.put("x", b"");
    assert!(
        stage(&flat("1.0.0.2"), &mut full)
            .unwrap_err()
            .to_string()
            .contains("not empty")
    );
    let linux = crate::manifest::tests::made("1.0.0.2");
    assert!(
        stage(&linux, &mut Fake::default())
            .unwrap_err()
            .to_string()
            .contains("Windows build")
    );
    // without the icon a shortcut would have none
    let error = Home::new()
        .user()
        .install(&flat("1.0.0.2"))
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        "liminal-xiu.ico: not in the package; make it with stage-windows"
    );
}

/// Microsoft's rules for the arguments after the program: the other side of [`quote`].
fn split(line: &str) -> Vec<String> {
    let (mut out, mut word, mut open, mut some) = (Vec::new(), String::new(), false, false);
    let mut rest = line.chars().peekable();
    loop {
        let mut slashes = 0;
        while rest.next_if_eq(&'\\').is_some() {
            slashes += 1;
        }
        let quote = slashes > 0 && rest.peek() == Some(&'"');
        word.extend(std::iter::repeat_n(
            '\\',
            if quote { slashes / 2 } else { slashes },
        ));
        some |= slashes > 0;
        match rest.next() {
            Some('"') if slashes % 2 == 1 => word.push('"'),
            Some('"') => (open, some) = (!open, true),
            Some(' ' | '\t') if !open => {
                if std::mem::take(&mut some) {
                    out.push(std::mem::take(&mut word));
                }
            }
            Some(c) => {
                word.push(c);
                some = true;
            }
            None => break,
        }
    }
    if some {
        out.push(word);
    }
    out
}

#[test]
fn arguments_come_back_as_they_were() {
    for (argument, quoted) in [
        ("plain", "plain"),
        ("", "\"\""),
        (r"C:\a b", r#""C:\a b""#),
        (r"C:\a b\", r#""C:\a b\\""#),
        (r"C:\ab\", r"C:\ab\"),
        ("Zoë\u{1F600} 修", "\"Zoë\u{1F600} 修\""),
        ("say \"hi\"", r#""say \"hi\"""#),
        (r#"a\"b"#, r#""a\\\"b""#),
        ("a\tb", "\"a\tb\""),
    ] {
        assert_eq!(quote(argument), quoted);
        assert_eq!(split(&quote(argument)), [argument]);
    }
    let all = ["", r"\\srv\share\", r#"\"\\""#, " ", "x"];
    let line = command(r"C:\Zoë B\t.exe", &all);
    let rest = line.strip_prefix(r#""C:\Zoë B\t.exe" "#).unwrap();
    assert_eq!(split(rest), all);
}

#[test]
fn the_uninstall_command_names_the_folders() {
    let app = BTreeMap::from_iter(folders().app("1.0.0.2", 1));
    let line = format!(
        r#""{PROGRAMS}\liminal-xiu\current\xiu-package.exe" user uninstall --programs "{PROGRAMS}" --menu "{MENU}""#
    );
    assert_eq!(app["QuietUninstallString"], Value::Text(line.clone()));
    assert_eq!(app["UninstallString"], Value::Text(line + " --wait"));
    assert_eq!(app["EstimatedSize"], Value::Number(1));
}

#[test]
fn folders_that_windows_cannot_start_from_are_refused_first() {
    let why = |programs: &str, menu: &str| {
        let mut home = Home::new();
        let mut user = home.user();
        user.folders = Folders {
            programs: programs.into(),
            menu: menu.into(),
        };
        let error = user
            .install(&package("1.0.0.2"))
            .err()
            .map(|e| e.to_string());
        if error.is_some() {
            assert_eq!(home.files(), None);
            assert_eq!(home.steps(), 0);
        }
        error.unwrap_or_default()
    };
    assert_eq!(why(r"D:\", MENU), "");
    for network in [
        r"\\server\home\Local\Programs",
        r"\\?\C:\x",
        "Programs",
        "C:relative",
    ] {
        assert!(
            why(network, MENU).contains("not on a drive of this computer"),
            "{network}"
        );
    }
    assert!(why("C:\\a\"b", MENU).contains("not a path of Windows"));
    // the longest name of the package is the tool's or the program's in its version's folder
    let longest = r"\liminal-xiu\versions\1.0.0.2\liminal-xiu.exe".len();
    let folder = |len: usize| format!(r"C:\{}", "é".repeat(len - 3));
    assert_eq!(why(&folder(259 - longest), MENU), "");
    assert!(why(&folder(260 - longest), MENU).contains("longer than the 259 characters"));
    assert!(why(PROGRAMS, &folder(250)).contains("Liminal Xiu.lnk.new: longer than"));
}

#[cfg(windows)]
mod shell;
