//! The built `xiu-setup`, read and never started: what the linker put into it, and that a package goes behind it.
#![cfg(windows)]

use std::fs;
use std::path::{Path, PathBuf};

use xiu_package::disk::Disk;
use xiu_package::manifest::{Entry, Manifest, Mode, System};
use xiu_package::setup;
use xiu_package::version::Version;

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn package(folder: &Path) -> Disk {
    fs::create_dir(folder).unwrap();
    let files = [
        ("NOTICES.txt", false),
        ("liminal-xiu.exe", true),
        ("liminal-xiu.ico", false),
        ("xiu-package.exe", true),
        ("xiu.exe", true),
    ];
    let entries = files.map(|(name, runs)| {
        fs::write(folder.join(name), name).unwrap();
        Entry::of(name, name.as_bytes(), runs)
    });
    let version = Version::parse("1.2.0").unwrap();
    let manifest = Manifest::new(
        version,
        System::Windows,
        Mode::Desktop,
        vec![],
        entries.into(),
    );
    fs::write(folder.join("manifest.json"), manifest.bytes()).unwrap();
    Disk::open(folder).unwrap()
}

#[test]
fn the_front_asks_for_no_rights_and_takes_a_package() {
    let program = fs::read(env!("CARGO_BIN_EXE_xiu-setup")).unwrap();
    let has = |text: &str| program.windows(text.len()).any(|w| w == text.as_bytes());
    assert!(has("level=\"asInvoker\""));
    assert!(has("Microsoft.Windows.Common-Controls"));

    let name = format!("xiu-package-{}-front", std::process::id());
    let temp = Temp(std::env::temp_dir().join(name));
    let package = package(&temp.0);
    match setup::make(&program, &package) {
        Ok((_, bytes)) => {
            let (_, manifest) = setup::open(&bytes).unwrap();
            assert_eq!(manifest.version().unwrap().to_string(), "1.2.0");
        }
        // only what the way of building decides, which docs/RELEASE.md asks for
        Err(why) => {
            for line in why.0 {
                println!("{line}");
                let known = ["+crt-static", "another Rust"];
                assert!(known.iter().any(|k| line.contains(k)), "{line}");
            }
        }
    }
}
