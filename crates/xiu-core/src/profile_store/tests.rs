use super::*;
use crate::shell::{Shell, ShellInfo};
use std::sync::atomic::{AtomicU32, Ordering};

/// A window as far as the store knows it.
struct Window {
    shell: Shell,
    layout: Layout,
    store: ProfileStore,
}

impl Window {
    fn with(mut store: ProfileStore) -> Self {
        let mut shell = Shell::new(ShellInfo {
            version: "1".into(),
            renderer: "test".into(),
            adapter: String::new(),
            account: "owner".into(),
        });
        shell.set_schemes(&[("ball", "ball")], None);
        let mut layout = Layout::System;
        if let Some((profiles, kept)) = store.load() {
            shell.restore_profiles(profiles);
            layout = kept;
        }
        Window {
            shell,
            layout,
            store,
        }
    }

    fn open(folder: &MemoryFolder) -> Self {
        Self::with(ProfileStore::new(folder.clone()))
    }

    fn edit(&mut self, line: &str) {
        let args: Vec<_> = line.splitn(4, ' ').map(String::from).collect();
        self.shell.profile_command(&args).expect(line);
    }

    fn keep(&mut self, layout: Option<Layout>) -> Option<String> {
        self.layout = layout.unwrap_or(self.layout);
        let change = self.shell.take_profile_change();
        if let Some(merged) = self.store.keep(self.shell.profiles(), change, layout) {
            self.shell.merge_profiles(merged);
        }
        self.store.take_notice()
    }

    /// One event with these edits.
    fn event(&mut self, lines: &[&str]) -> Option<String> {
        for line in lines {
            self.edit(line);
        }
        self.keep(None)
    }

    fn size(&self, name: &str) -> Option<u16> {
        self.shell.profiles().get(name)?.size
    }
}

fn text(folder: &MemoryFolder) -> String {
    String::from_utf8(folder.file().unwrap()).unwrap()
}

#[test]
fn one_event_is_one_save_and_the_next_window_has_all_of_it() {
    let folder = MemoryFolder::default();
    let mut a = Window::open(&folder);
    assert_eq!(a.store.take_notice(), None, "no file is no fault");
    let lines = [
        "new tools",
        "set tools size 21",
        "set tools font Test Mono",
        "set tools default on",
        "set tools startup tools,default",
    ];
    assert_eq!(a.event(&lines), None);
    assert_eq!(folder.saves(), 1);
    assert_eq!(a.keep(Some(Layout::German)), None);
    assert_eq!(folder.saves(), 2);
    let mut b = Window::open(&folder);
    assert_eq!(b.store.take_notice(), None);
    assert_eq!(b.shell.profiles(), a.shell.profiles());
    assert_eq!(b.shell.profiles().startup(), ["tools", "default"]);
    assert_eq!(b.layout, Layout::German);
    // The same choice again changes nothing in the file.
    assert_eq!(b.keep(Some(Layout::German)), None);
    assert_eq!(folder.saves(), 2);
}

#[test]
fn a_broken_cut_oversized_or_newer_file_is_told_once_and_never_written_over() {
    let folder = MemoryFolder::default();
    let mut a = Window::open(&folder);
    a.event(&["new tools", "set tools padding 18"]);
    let whole = text(&folder);
    let mut broken: Vec<(Vec<u8>, &str)> = (0..whole.len() - 1)
        .map(|cut| (whole.as_bytes()[..cut].to_vec(), "incomplete"))
        .collect();
    broken.extend([
        (vec![b'x'; MAX_BYTES + 1], "too large"),
        (whole.replace("profiles 1", "profiles 2").into(), "newer"),
        (whole.replace("profiles 1", "profiles 1.1").into(), "newer"),
        (
            whole.replace("[profiles]\n2", "[profiles]\n4").into(),
            "newer",
        ),
        (b"garbage\n".to_vec(), "cannot be read"),
        (vec![0; 64], "cannot be read"),
        (b"\xff\xfe\n".to_vec(), "cannot be read"),
        (whole.replace("tools\tshell", "tools\0\tshell").into(), ""),
        (whole.replace("shell://", "nothing").into(), ""),
        (whole.replace("[profiles]", "[profile]").into(), ""),
        (whole.replace("layout =", "layout").into(), ""),
        (
            whole
                .replace("[profiles]", "layout = us\n[profiles]")
                .into(),
            "",
        ),
    ]);
    for (bytes, what) in broken {
        folder.set_file(Some(&bytes));
        let saves = folder.saves();
        let mut w = Window::open(&folder);
        let notice = w.store.take_notice().expect(what);
        assert!(notice.contains(what), "{notice}");
        assert_eq!(w.shell.profiles(), &Profiles::default());
        assert_eq!(w.event(&["new mine"]), None, "told once");
        assert_eq!(w.keep(Some(Layout::French)), None);
        assert_eq!(folder.file().unwrap(), bytes, "left as it is");
        assert_eq!(folder.saves(), saves);
        // Repaired by hand: the edits made meanwhile are kept on top of what it holds.
        folder.set_file(Some(whole.as_bytes()));
        assert_eq!(w.event(&["set mine size 9"]), None);
        let next = Window::open(&folder);
        assert_eq!(next.size("mine"), Some(9));
        assert!(next.shell.profiles().get("tools").is_some());
        assert_eq!(next.layout, Layout::French);
    }
}

#[test]
fn a_file_that_breaks_while_the_window_is_open_is_told_then() {
    let folder = MemoryFolder::default();
    let mut a = Window::open(&folder);
    a.event(&["new tools"]);
    folder.set_file(Some(b""));
    assert!(
        a.event(&["set tools size 9"])
            .unwrap()
            .contains("incomplete")
    );
    assert_eq!(a.event(&["set tools size 10"]), None);
    assert_eq!(folder.file().unwrap(), b"");
    // Removed: everything the window has is kept again.
    folder.set_file(None);
    assert_eq!(a.event(&["set tools bell off"]), None);
    assert_eq!(Window::open(&folder).size("tools"), Some(10));
}

#[test]
fn a_save_that_fails_at_any_step_is_told_and_done_with_the_next_change() {
    use io::ErrorKind::{PermissionDenied, StorageFull};
    for (step, kind) in [
        (Step::Lock, PermissionDenied),
        (Step::Read, PermissionDenied),
        (Step::Create, PermissionDenied),
        (Step::Write, StorageFull),
        (Step::Flush, StorageFull),
        (Step::Replace, PermissionDenied),
    ] {
        let folder = MemoryFolder::default();
        let mut a = Window::open(&folder);
        a.event(&["new tools", "set tools size 20"]);
        let before = folder.file();
        folder.fail(Some((step, kind)));
        for line in ["set tools size 30", "set tools padding 9"] {
            let notice = a.event(&[line]).expect("every failure is told");
            assert!(notice.contains("Could not save"), "{step:?}: {notice}");
            assert_eq!(folder.file(), before, "{step:?}");
        }
        assert!(a.keep(Some(Layout::Uk)).is_some());
        assert_eq!(a.size("tools"), Some(30), "the window goes on with it");
        // Another window saves something else meanwhile; nothing of either is lost.
        folder.fail(None);
        Window::open(&folder).event(&["set tools bell off"]);
        assert_eq!(a.event(&["new last"]), None);
        let next = Window::open(&folder);
        let tools = next.shell.profiles().get("tools").unwrap();
        assert_eq!((tools.size, tools.style.padding), (Some(30), 9), "{step:?}");
        assert!(!tools.bell && next.shell.profiles().get("last").is_some());
        assert_eq!(next.layout, Layout::Uk);
    }
}

#[test]
fn a_file_that_cannot_be_read_at_the_start_is_told_and_not_taken_for_none() {
    let folder = MemoryFolder::default();
    Window::open(&folder).event(&["new tools"]);
    folder.fail(Some((Step::Read, io::ErrorKind::PermissionDenied)));
    let mut a = Window::open(&folder);
    assert!(a.store.take_notice().unwrap().contains("could not be read"));
    folder.fail(None);
    assert_eq!(a.event(&["new mine"]), None);
    assert!(
        Window::open(&folder)
            .shell
            .profiles()
            .get("tools")
            .is_some()
    );
}

#[test]
fn two_windows_keep_each_other_s_edits() {
    let folder = MemoryFolder::default();
    let mut a = Window::open(&folder);
    a.event(&["new tools", "new old", "set default size 12"]);
    let mut b = Window::open(&folder);
    // A renames, deletes and edits; B edits other things of the same profiles.
    assert_eq!(
        a.event(&[
            "set default size 14",
            "delete old",
            "new lab ssh://dev@example.test"
        ]),
        None
    );
    let console = b.shell.bind_console("tools").unwrap();
    assert_eq!(
        b.event(&[
            "set default padding 9",
            "set tools name work",
            "set work scheme BALL",
            "set work default on",
            "set work startup work,default",
        ]),
        None
    );
    assert_eq!(b.keep(Some(Layout::German)), None);
    let next = Window::open(&folder);
    let p = next.shell.profiles();
    assert_eq!(p, b.shell.profiles(), "B goes on with both");
    assert!(
        b.shell.console(console).is_some(),
        "its open tabs stay bound"
    );
    let default = p.get("default").unwrap();
    assert_eq!((default.size, default.style.padding), (Some(14), 9));
    assert!(p.get("old").is_none() && p.get("lab").is_some());
    assert_eq!(p.get("work").unwrap().scheme, "ball");
    assert_eq!(p.default_name(), "work");
    assert_eq!(p.startup(), ["work", "default"]);
    // A's layout is its own until it chooses one.
    assert_eq!(a.event(&["set lab bell off"]), None);
    assert_eq!(a.layout, Layout::System);
    assert_eq!(Window::open(&folder).layout, Layout::German);
}

#[test]
fn an_edit_that_no_longer_fits_is_named_and_the_others_are_kept() {
    let folder = MemoryFolder::default();
    let mut a = Window::open(&folder);
    a.event(&["new tools", "new spare", "new both"]);
    let mut b = Window::open(&folder);
    a.event(&[
        "set tools size 20",
        "set both name shared",
        "new lab wsl://",
        "set spare bell off",
        "set default startup spare",
    ]);
    a.keep(Some(Layout::French));
    b.edit("set tools size 30");
    b.edit("set tools padding 3");
    b.edit("set both size 31");
    b.edit("new lab");
    b.edit("set lab size 32");
    b.edit("delete spare");
    b.edit("new spare");
    b.edit("set spare size 33");
    b.edit("set default startup tools");
    let notice = b.keep(Some(Layout::German)).unwrap();
    for named in [
        "tools size",
        "both size",
        "new profile lab",
        "lab size",
        "deleting spare",
        "default startup",
        "and ",
    ] {
        assert!(notice.contains(named), "{named}: {notice}");
    }
    assert!(!notice.contains("padding"), "{notice}");
    let next = Window::open(&folder);
    let p = next.shell.profiles();
    assert_eq!(p, b.shell.profiles());
    let tools = p.get("tools").unwrap();
    assert_eq!((tools.size, tools.style.padding), (Some(20), 3));
    assert_eq!(p.get("shared").unwrap().size, None);
    let lab = p.get("lab").unwrap();
    assert_eq!((lab.url.as_str(), lab.size), ("wsl://", None));
    let spare = p.get("spare").unwrap();
    assert!(!spare.bell && spare.size.is_none());
    assert_eq!(p.startup(), ["spare"]);
    assert_eq!(next.layout, Layout::French);
    // Now that B has seen the other's choices, its own goes in.
    assert_eq!(b.keep(Some(Layout::German)), None);
    assert_eq!(b.event(&["set tools size 30"]), None);
    let next = Window::open(&folder);
    assert_eq!(
        (next.layout, next.size("tools")),
        (Layout::German, Some(30))
    );
}

#[test]
fn a_profile_edited_in_another_window_is_not_deleted_unseen() {
    let folder = MemoryFolder::default();
    let mut a = Window::open(&folder);
    a.event(&["new tools", "new spare"]);
    let mut b = Window::open(&folder);
    a.event(&["set tools size 20"]);
    let notice = b.event(&["delete tools", "delete spare"]).unwrap();
    assert!(notice.contains("deleting tools") && !notice.contains("spare"));
    let next = Window::open(&folder);
    assert_eq!(next.size("tools"), Some(20));
    assert!(next.shell.profiles().get("spare").is_none());
    // Seen now, it can go.
    assert_eq!(b.event(&["delete tools"]), None);
    assert!(
        Window::open(&folder)
            .shell
            .profiles()
            .get("tools")
            .is_none()
    );
}

#[test]
fn both_windows_making_the_same_change_is_no_conflict() {
    let folder = MemoryFolder::default();
    let mut a = Window::open(&folder);
    let mut b = Window::open(&folder);
    for w in [&mut a, &mut b] {
        w.edit("new tools");
        w.edit("set tools size 20");
        assert_eq!(w.keep(Some(Layout::Uk)), None);
    }
    assert_eq!(folder.saves(), 1);
}

#[test]
fn unknown_keys_an_unknown_layout_a_bom_and_other_line_ends_survive() {
    let folder = MemoryFolder::default();
    let mut a = Window::open(&folder);
    a.event(&["new tools"]);
    let known = text(&folder);
    let odd = known
        .replace(
            "layout = system",
            "# mine\nlayout = klingon\nfuture = a = b",
        )
        .replace("\n[end]", "\tnext-key=7\n[end]");
    folder.set_file(Some(
        format!("\u{feff}{}", odd.replace('\n', "\r\n")).as_bytes(),
    ));
    let mut b = Window::open(&folder);
    assert!(b.store.take_notice().unwrap().contains("keyboard layout"));
    assert_eq!(b.event(&["set tools size 20"]), None);
    let saved = text(&folder);
    assert!(saved.contains("# mine\nlayout = klingon\nfuture = a = b\n[profiles]\n"));
    assert!(saved.contains("\tnext-key=7\n[end]\n"), "{saved}");
    assert_eq!(b.keep(Some(Layout::System)), None);
    assert!(text(&folder).contains("# mine\nlayout = system\nfuture = a = b\n"));
}

#[test]
fn edits_that_cannot_be_kept_do_not_pile_up_without_end() {
    let folder = MemoryFolder::default();
    let mut a = Window::open(&folder);
    let mut b = Window::open(&folder);
    folder.fail(Some((Step::Lock, io::ErrorKind::PermissionDenied)));
    for n in 0..2000 {
        a.event(&[if n % 2 == 0 {
            "set default size 20"
        } else {
            "set default size 21"
        }]);
    }
    folder.fail(None);
    b.event(&["set default padding 9"]);
    let notice = a.event(&["set default bell off"]).unwrap();
    assert!(notice.contains("later changes"), "{notice}");
    assert_eq!(a.shell.profiles().get("default").unwrap().style.padding, 9);
}

/// A fresh folder under the system's temp folder, removed when dropped.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        TempFolder(std::env::temp_dir().join(format!(
            "xiu-profiles-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        )))
    }

    fn window(&self) -> Window {
        Window::with(ProfileStore::new(DiskFolder {
            folder: self.0.clone(),
        }))
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_real_folder_is_made_and_the_file_replaced_whole() {
    let temp = TempFolder::new();
    let mut a = temp.window();
    assert_eq!(a.store.take_notice(), None);
    assert!(!temp.0.exists(), "a start alone writes nothing");
    assert_eq!(a.event(&["new tools"]), None);
    let (file, new) = (temp.0.join(PROFILES_FILE), temp.0.join("profiles.txt.new"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&file), mode(&temp.0)), (0o600, 0o700));
        // Opened up by hand: the next save closes it again.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        a.event(&["set tools bell off"]);
        assert_eq!(mode(&file), 0o600);
    }
    let kept = fs::read(&file).unwrap();
    // A folder in its way refuses the new file on both systems.
    fs::create_dir(&new).unwrap();
    assert!(a.event(&["set tools size 20"]).is_some());
    assert_eq!(fs::read(&file).unwrap(), kept);
    fs::remove_dir(&new).unwrap();
    // What a run that ended half way left is no hindrance.
    fs::write(&new, "liminal-xiu pro").unwrap();
    assert_eq!(a.event(&["set tools padding 9"]), None);
    assert!(!new.exists());
    assert_eq!(temp.window().size("tools"), Some(20));
    // Something else in the file's place is not replaced.
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let notice = a.event(&["set tools size 21"]).unwrap();
    assert!(notice.contains("not a file"), "{notice}");
    assert!(file.is_dir() && !new.exists());
}

#[test]
fn a_window_waits_for_the_other_s_save_only_so_long() {
    let temp = TempFolder::new();
    let mut a = temp.window();
    let other = DiskFolder {
        folder: temp.0.clone(),
    };
    let lock = other.lock().unwrap();
    assert!(a.event(&["new tools"]).unwrap().contains("another window"));
    drop(lock);
    assert_eq!(a.event(&["set tools size 20"]), None);
    assert_eq!(temp.window().size("tools"), Some(20));
}

#[test]
fn an_unfinished_new_file_goes_with_its_save() {
    let temp = TempFolder::new();
    let folder = DiskFolder {
        folder: temp.0.clone(),
    };
    let _lock = folder.lock().unwrap();
    let mut new = folder.create().unwrap();
    new.write(b"half").unwrap();
    let path = temp.0.join("profiles.txt.new");
    assert!(path.exists());
    drop(new);
    assert!(!path.exists());
}

#[test]
fn a_real_file_over_the_limit_is_not_read_to_its_end() {
    let temp = TempFolder::new();
    fs::create_dir_all(&temp.0).unwrap();
    fs::write(temp.0.join(PROFILES_FILE), vec![b' '; 4 * MAX_BYTES]).unwrap();
    let folder = DiskFolder {
        folder: temp.0.clone(),
    };
    assert_eq!(folder.read().unwrap().unwrap().len(), MAX_BYTES + 1);
}

#[test]
fn the_folder_is_the_state_folder_or_the_account_s_own() {
    let root = std::env::temp_dir();
    let env = |names: &'static [&str]| {
        let root = root.clone();
        move |k: &str| names.contains(&k).then(|| root.join(k).into_os_string())
    };
    assert_eq!(
        profiles_folder(env(&[STATE_ENV, "LOCALAPPDATA", "XDG_STATE_HOME"])),
        Some(root.join(STATE_ENV))
    );
    assert_eq!(
        profiles_folder(env(&["LOCALAPPDATA", "XDG_STATE_HOME"])),
        Some(if cfg!(windows) {
            root.join("LOCALAPPDATA").join("Liminal").join("Xiu")
        } else {
            root.join("XDG_STATE_HOME").join("liminal-xiu")
        })
    );
    // Nowhere to keep them: the window works and says so with the first change.
    let mut w = Window::with(ProfileStore::of_account(|_| None));
    assert_eq!(w.store.take_notice(), None);
    assert!(w.event(&["new tools"]).unwrap().contains("no state folder"));
}
