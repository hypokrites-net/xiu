//! What Windows itself says of how a tab's processes were started, which no stand-in can show. The programs are copies
//! of the system's command prompt, which waits for a line whatever it was started with. They show no window.
#![cfg(windows)]

use std::path::PathBuf;

use xiu_pty::resolve::Probe;
use xiu_pty::windows::{Api, Flags, Start, SystemProbe, account_environment, spawn};
use xiu_pty::{Size, Spawned};

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Ends its program before the folder with it goes.
struct Running(Spawned);

impl Drop for Running {
    fn drop(&mut self) {
        if self.0.pty().end_forcibly().is_ok() {
            self.0.pty().wait();
        }
    }
}

/// Only zeta with exactly the two words is a helper that waits. One with a third word works for a job, and another
/// program may be started with the same words: both are asked about before their tab closes.
#[test]
fn a_tab_tells_zetas_idle_helper_from_its_worker_and_from_other_programs() {
    let folder = Folder(std::env::temp_dir().join(format!("xiu helpers {}", std::process::id())));
    std::fs::create_dir_all(&folder.0).unwrap();
    let prompt = PathBuf::from(SystemProbe.system_dir().unwrap()).join("cmd.exe");
    let env = xiu_pty::env::windows_block(&account_environment().unwrap());
    for (name, words, idle) in [
        ("zeta.exe", &["--zeta-worker", "11"][..], true),
        ("zeta.exe", &["--zeta-worker", "11", "4242"], false),
        ("zeta.exe", &[], false),
        ("other.exe", &["--zeta-worker", "11"], false),
    ] {
        let program = folder.0.join(name);
        if !program.exists() {
            std::fs::copy(&prompt, &program).unwrap();
        }
        let start = Start {
            program: program.to_str().unwrap().into(),
            args: words.iter().map(|w| w.to_string()).collect(),
            line: None,
            cwd: None,
            env: env.clone(),
            size: Size::cells(80, 24),
            flags: Flags::tab(),
            pipes: false,
        };
        let tab = Running(spawn(&Api::inbox(), &start).unwrap());
        let listed = tab.0.pty().running().unwrap();
        let own = listed.iter().find(|p| p.pid == tab.0.pid()).unwrap();
        assert_eq!((own.name.as_str(), own.idle_helper), (name, idle));
    }
}
