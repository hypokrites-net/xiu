//! Every place that starts a process. Inventory both native targets on either build host. A new
//! process boundary needs a deliberate review even before it is wired.

use std::{fs, path::Path};

fn inspect(dir: &Path, inspect_file: &mut impl FnMut(&Path, &str)) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            inspect(&path, inspect_file);
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            inspect_file(&path, &fs::read_to_string(&path).unwrap());
        }
    }
}

#[test]
fn local_process_creation_is_confined_to_reviewed_desktop_sites() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut sites = Vec::new();
    for entry in fs::read_dir(crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if !src.is_dir() {
            continue;
        }
        inspect(&src, &mut |path, source| {
            let name = path
                .strip_prefix(crates)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            let compact: String = source.split_whitespace().collect();
            for denied in ["xdg-open", "ShellExecute", "env::vars_os(", "env::vars("] {
                if name == "xiu-app/src/window/viewer.rs" && denied == "ShellExecute" {
                    // One import and one call in the desktop viewer, pinned below.
                    assert_eq!(compact.matches(denied).count(), 2);
                    assert!(compact.contains("ShellExecuteExW(&mutinfo)"));
                    continue;
                }
                if name == "xiu-app/src/window/viewer.rs" && denied == "xdg-open" {
                    // Linux' second way, by absolute path as the first (its tests pin the arguments).
                    assert_eq!(compact.matches("Command::new(").count(), 1);
                    assert!(compact.contains("Command::new(find(tool)?)"));
                    continue;
                }
                if name == "xiu-pty/src/env.rs" && denied == "env::vars_os(" {
                    // The window's environment, for a desktop tab: one reader for each system.
                    assert_eq!(compact.matches(denied).count(), 2);
                    assert_eq!(compact.matches("pubfnwindow_source()").count(), 2);
                    continue;
                }
                assert!(!compact.contains(denied), "{name} uses {denied}");
            }
            for api in ["Command::new(", "CreateProcessW(", "CreateProcessA("] {
                for (at, _) in compact.match_indices(api) {
                    sites.push(name.clone());
                    if api == "Command::new(" {
                        assert!(compact[at..].contains(".env_clear().envs("), "{name}");
                    }
                }
            }
        });
    }
    sites.sort();
    assert_eq!(
        sites,
        [
            "xiu-app/src/window/viewer.rs",
            // the button Start of the setup for Windows: Xiu itself, as it was just installed
            "xiu-package/src/bin/xiu-setup/main.rs",
            "xiu-pty/src/linux.rs",
            "xiu-pty/src/windows.rs",
        ]
    );
}

#[test]
fn only_a_desktop_gesture_can_submit_a_browser_destination() {
    let viewer: String = include_str!("../src/window/viewer.rs")
        .split_whitespace()
        .collect();
    let (wake, gesture) = viewer.split_once("fnfollow_link(").unwrap();
    assert!(!wake.contains("show(") && !wake.contains("platform::"));
    let gesture = gesture.split_once("enumDestination").unwrap().0;
    let (_, checked) = gesture.split_once("tab.link_action(uri)").unwrap();
    let (_, checked) = checked.split_once("destination(&action)").unwrap();
    assert!(checked.contains("show(_target,self.report(&action))"));
    assert!(viewer.contains("Destination::Browser(url)=>platform::open(&url)"));
    assert!(viewer.contains("Destination::Folder(path)=>platform::reveal(&path)"));
    assert_eq!(viewer.matches("platform::open(").count(), 1);
    // A file is opened from one place, after the question in a folder tab.
    assert_eq!(viewer.matches("platform::start(").count(), 1);
    assert_eq!(viewer.matches("show(Destination::File(").count(), 1);
    assert!(viewer.contains("fnopen_file(&mutself,path:&std::path::Path)->bool"));
    let folders = include_str!("../src/window/files.rs");
    assert_eq!(folders.matches(".open_file(").count(), 1);
    assert!(folders.contains("Wish::Program(path) => {"));
    let explorer = include_str!("../src/window/files/explorer.rs");
    assert_eq!(explorer.matches("Wish::Program(").count(), 1);
    let (_, answered) = explorer.split_once("fn yes(").unwrap();
    assert!(answered.contains("Wish::Program("));
    let (open, reveal) = viewer.split_once("fnreveal(path:").unwrap();
    assert!(open.contains("fnopen(address:&Url)"));
    assert!(open.contains("leturl=wide(address.as_str());"));
    assert!(open.contains("lpFile:url.as_ptr()"));
    assert!(!reveal.contains("ShellExecute"));
}

#[test]
fn a_tab_has_the_window_s_environment_and_the_ssh_client_the_short_list() {
    let tab = include_str!("../src/tab/start.rs");
    assert_eq!(tab.matches("env::window_source()").count(), 4);
    // On each system a tab starts the shell, or the program that a profile names.
    assert_eq!(tab.matches("env::windows_tab_vars(").count(), 2);
    assert_eq!(tab.matches("env::unix_tab_vars(").count(), 2);
    // The OpenSSH client's list.
    assert_eq!(tab.matches("env::windows_ssh_vars(").count(), 1);
    assert_eq!(tab.matches("env::unix_vars(").count(), 1);
}
