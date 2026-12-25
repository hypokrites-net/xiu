//! The real file system in a folder of its own below the build's temporary folder.

use super::*;
use crate::files::half_switch;
use crate::install::Place;
#[cfg(unix)]
use crate::linux::{ENTRY, stage};
#[cfg(unix)]
use crate::manifest::tests::made;
use crate::manifest::tests::program;
use crate::manifest::{Entry, FLAT, Manifest, Mode, System};
use crate::verify::verify;
use crate::version::Version;

/// A folder that goes with the test, also with one that fails.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("xiu-package-{}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn disk(&self) -> Disk {
        Disk::open(&self.0).unwrap()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        // links are removed as links, never what they point to
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn windows_package(files: &mut dyn Files, version: &str) {
    let mut entries = Vec::new();
    for (name, bytes, runs) in [
        ("liminal-xiu.exe", program(System::Windows, version), true),
        ("xiu.exe", program(System::Windows, version), true),
        ("xiu-package.exe", program(System::Windows, version), true),
        ("NOTICES.txt", b"none".to_vec(), false),
    ] {
        files.create(name, &bytes, runs).unwrap();
        entries.push(Entry::of(name, &bytes, runs));
    }
    let version = Version::parse(version).unwrap();
    let manifest = Manifest::new(version, System::Windows, Mode::Desktop, vec![], entries);
    files
        .create(FLAT.manifest, &manifest.bytes(), false)
        .unwrap();
    verify(files, "").unwrap();
}

#[test]
fn a_disk_stays_below_its_root_and_never_writes_over() {
    let temp = Temp::new("root");
    let mut disk = temp.disk();
    for bad in ["..", "../x", "a/../../x", "/x", "a//b", "a/."] {
        assert!(disk.kind(bad).is_err(), "{bad}");
        assert!(disk.create(bad, b"", false).is_err(), "{bad}");
    }
    disk.create("file", b"one", false).unwrap();
    assert_eq!(
        disk.create("file", b"two", false).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    disk.create("other", b"two", false).unwrap();
    assert_eq!(
        disk.rename("other", "file").unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(disk.read("file").unwrap(), b"one");
    assert!(disk.remove_folder("file").is_err() && disk.remove_link("file").is_err());
    disk.make_folder("folder").unwrap();
    assert!(disk.remove_file("folder").is_err() && disk.read("folder").is_err());
    assert_eq!(disk.kind("file/x").unwrap(), None);
    assert!(Disk::open(&temp.0.join("none")).is_err() && Disk::open(&temp.0.join("file")).is_err());
}

#[test]
fn a_link_switches_and_goes_without_its_target() {
    let temp = Temp::new("link");
    let mut disk = temp.disk();
    for folder in ["base", "base/v", "base/v/1", "base/v/2"] {
        disk.make_folder(folder).unwrap();
    }
    disk.create("base/v/1/x", b"1", false).unwrap();
    disk.create("base/v/2/x", b"2", false).unwrap();
    let through = || fs::read(temp.0.join("base/current/x")).unwrap();
    for (to, content) in [("base/v/1", b"1"), ("base/v/2", b"2"), ("base/v/1", b"1")] {
        disk.switch("base/current", to).unwrap();
        assert_eq!(
            disk.kind("base/current").unwrap(),
            Some(Kind::Link(Some(to.into())))
        );
        assert_eq!(through(), content);
        assert_eq!(disk.kind(&half_switch("base/current")).unwrap(), None);
    }
    // what a stopped switch left does not matter
    disk.remove_link("base/current").unwrap();
    disk.link(&half_switch("base/current"), "base/v/2").unwrap();
    disk.switch("base/current", "base/v/1").unwrap();
    assert_eq!(through(), b"1");
    assert!(disk.switch("base/v", "base/v/1").is_err());
    disk.remove_link("base/current").unwrap();
    assert_eq!(disk.read("base/v/1/x").unwrap(), b"1");
}

#[test]
fn windows_steps_on_the_disk() {
    // a junction on Windows, a symbolic link on Linux: the steps are the same
    let (temp, one, two) = (Temp::new("win"), Temp::new("win-1"), Temp::new("win-2"));
    windows_package(&mut one.disk(), "1.0.0.1");
    windows_package(&mut two.disk(), "1.0.0.2");
    let mut disk = temp.disk();
    disk.create("mine", b"mine", false).unwrap();
    let running = || fs::read(temp.0.join("liminal-xiu/current/liminal-xiu.exe")).unwrap();
    let mut place = Place::new(&mut disk, System::Windows);
    place.install(&one.disk(), "").unwrap();
    assert_eq!(running(), program(System::Windows, "1.0.0.1"));
    place.upgrade(&two.disk(), "").unwrap();
    assert_eq!(running(), program(System::Windows, "1.0.0.2"));
    place.rollback().unwrap();
    assert_eq!(running(), program(System::Windows, "1.0.0.1"));
    assert_eq!(place.uninstall().unwrap().kept, Vec::<String>::new());
    assert_eq!(disk.list("").unwrap(), ["mine"]);
}

#[cfg(unix)]
#[test]
fn linux_steps_on_the_disk() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let (temp, one, two) = (Temp::new("tree"), Temp::new("tree-1"), Temp::new("tree-2"));
    stage(&made("1.0.0.1"), &mut one.disk(), ".local").unwrap();
    stage(&made("1.0.0.2"), &mut two.disk(), ".local").unwrap();
    let mode = |path: &str| {
        fs::metadata(temp.0.join(path))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    let mut disk = temp.disk();
    disk.make_folder("state").unwrap();
    disk.create("state/profiles.txt", b"mine", false).unwrap();
    let mut place = Place::new(&mut disk, System::Linux);
    place.install(&one.disk(), ".local").unwrap();
    assert_eq!(
        (mode("bin/xiu"), mode(ENTRY), mode("bin")),
        (0o755, 0o644, 0o755)
    );
    let text = fs::read_link(temp.0.join(ENTRY)).unwrap();
    assert_eq!(text, Path::new("../../lib/liminal-xiu/current").join(ENTRY));
    place.upgrade(&two.disk(), ".local").unwrap();
    let program_of = |v| made(v).read("xiu").unwrap();
    assert_eq!(
        fs::read(temp.0.join("bin/xiu")).unwrap(),
        program_of("1.0.0.2")
    );
    place.rollback().unwrap();
    assert_eq!(
        fs::read(temp.0.join("bin/xiu")).unwrap(),
        program_of("1.0.0.1")
    );

    // the links are relative: the root may move
    let moved = Temp(temp.0.with_extension("moved"));
    fs::rename(&temp.0, &moved.0).unwrap();
    assert_eq!(
        fs::read(moved.0.join("bin/xiu")).unwrap(),
        program_of("1.0.0.1")
    );
    let mut disk = moved.disk();
    let done = Place::new(&mut disk, System::Linux).uninstall().unwrap();
    assert_eq!(done.kept, Vec::<String>::new());
    let files: Vec<_> = crate::files::walk(&disk, "")
        .unwrap()
        .into_iter()
        .filter(|(_, k)| *k != Kind::Folder)
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(disk.read("state/profiles.txt").unwrap(), b"mine");

    // a link of the user where a folder should be, and one that leaves the root
    fs::remove_dir(moved.0.join("bin")).unwrap();
    symlink(one.0.join(".local"), moved.0.join("bin")).unwrap();
    assert_eq!(disk.kind("bin").unwrap(), Some(Kind::Link(None)));
    let error = Place::new(&mut disk, System::Linux)
        .install(&one.disk(), ".local")
        .unwrap_err();
    assert_eq!(error.to_string(), "bin: in the way, it is not a folder");
    verify(&one.disk(), ".local").unwrap();
}

#[cfg(unix)]
#[test]
fn a_program_has_its_mark_and_a_link_does_not_verify() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let temp = Temp::new("mark");
    stage(&made("1.0.0.2"), &mut temp.disk(), "usr/local").unwrap();
    let tree = temp.0.join("usr/local");
    fs::set_permissions(tree.join("bin/xiu"), fs::Permissions::from_mode(0o644)).unwrap();
    let error = verify(&temp.disk(), "usr/local").unwrap_err().to_string();
    assert_eq!(error, "bin/xiu: not marked as a program (chmod +x)");
    fs::set_permissions(tree.join("bin/xiu"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(tree.join("share"), temp.0.join("share")).unwrap();
    symlink("../../share", tree.join("share")).unwrap();
    assert_eq!(
        verify(&temp.disk(), "usr/local").unwrap_err().to_string(),
        "share: a link"
    );
}

#[cfg(unix)]
#[test]
fn nothing_goes_behind_a_link_of_the_user() {
    use std::os::unix::fs::symlink;
    let (temp, tree) = (Temp::new("behind"), Temp::new("behind-1"));
    stage(&made("1.0.0.1"), &mut tree.disk(), ".local").unwrap();
    let mut disk = temp.disk();
    Place::new(&mut disk, System::Linux)
        .install(&tree.disk(), ".local")
        .unwrap();
    fs::rename(temp.0.join("bin"), temp.0.join("tools")).unwrap();
    symlink("tools", temp.0.join("bin")).unwrap();
    let done = Place::new(&mut disk, System::Linux).uninstall().unwrap();
    assert_eq!(done.kept, ["bin"]);
    assert!(fs::symlink_metadata(temp.0.join("tools/xiu")).is_ok());
}

#[cfg(windows)]
#[test]
fn a_file_in_use_is_seen_and_not_changed() {
    use std::os::windows::fs::OpenOptionsExt;
    // this test's own program runs
    let own = std::env::current_exe().unwrap();
    let folder = Disk::open(own.parent().unwrap()).unwrap();
    let name = folder.name_of(&own).unwrap();
    assert!(folder.in_use(&name).unwrap());

    let temp = Temp::new("used");
    let mut disk = temp.disk();
    disk.create("file", b"content", false).unwrap();
    assert!(!disk.in_use("file").unwrap());
    // somebody reads it and does not share its removal
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(temp.0.join("file"))
        .unwrap();
    assert!(disk.in_use("file").unwrap());
    drop(held);
    assert_eq!(disk.read("file").unwrap(), b"content");
}

#[test]
fn a_file_goes_aside_to_the_folder_that_is_named() {
    let (temp, aside) = (Temp::new("own"), Temp::new("own-aside"));
    let mut disk = temp.disk();
    disk.create("tool", b"tool", true).unwrap();
    assert!(disk.set_aside("tool").is_err());
    let mut disk = temp.disk().with_aside(aside.0.clone());
    let to = disk.set_aside("tool").unwrap();
    assert_eq!(fs::read(to).unwrap(), b"tool");
    assert_eq!(disk.kind("tool").unwrap(), None);
    // never over another file
    disk.create("tool", b"more", true).unwrap();
    assert!(disk.set_aside("tool").is_err());
    assert_eq!(disk.read("tool").unwrap(), b"more");
}

#[cfg(windows)]
#[test]
fn a_file_that_is_held_for_a_moment_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = Temp::new("moment");
    let mut disk = temp.disk();
    let hold = |path: &str| {
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(temp.0.join(path))
            .unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            drop(file);
        })
    };
    disk.make_folder("new").unwrap();
    disk.create("new/file", b"", false).unwrap();
    let scanner = hold("new/file");
    disk.rename("new", "kept").unwrap();
    scanner.join().unwrap();
    let scanner = hold("kept/file");
    assert!(!disk.in_use("kept/file").unwrap());
    scanner.join().unwrap();
    let scanner = hold("kept/file");
    disk.remove_file("kept/file").unwrap();
    scanner.join().unwrap();
}
