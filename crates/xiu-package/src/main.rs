//! `xiu-package`: the release's steps on a command line. It starts nothing, asks for no rights and changes no
//! PATH, no login shell and no default terminal; it says what is left for the user.

use std::path::Path;
use std::process::ExitCode;

use xiu_package::disk::Disk;
use xiu_package::install::{Done, Place, base};
use xiu_package::manifest::{Build, Mode, System, TREE, make};
use xiu_package::notices::{Source, texts, third_party};
use xiu_package::version::Version;
use xiu_package::{Refused, Result, evidence, icon, linux, pins, setup, verify, windows};

const HELP: &str = "\
xiu-package: what a release of Liminal Xiu consists of, and its installation.

  xiu-package manifest FOLDER --version A.B.C.D --system SYSTEM
                       --cargo-toml FILE --cargo-lock FILE --metadata FILE
      write NOTICES.txt and manifest.json beside the finished programs in FOLDER
      SYSTEM: linux-x86_64 or windows-x86_64
      the metadata is the output of
      cargo metadata --format-version 1 --locked --offline --filter-platform TARGET
  xiu-package notices [--check] FILE --cargo-lock FILE --linux METADATA --windows METADATA
      write THIRD-PARTY-NOTICES.md, or say whether it is what would be written
      METADATA: that of each system, as above
  xiu-package verify FOLDER
      check a folder against its manifest: every file, unchanged, and none more
  xiu-package evidence add FOLDER COMMIT ITEM TIME SOURCE CAPTURE [--exception NAME REASON]
      write one record from completed output saved by the release operator
  xiu-package evidence check FOLDER COMMIT LINUX-MANIFEST WINDOWS-MANIFEST
      report release evidence for both systems
  xiu-package stage-linux FOLDER OUT --prefix usr/local|.local
      make the Linux tree below OUT/PREFIX; OUT is an empty folder
  xiu-package stage-windows FOLDER OUT
      make the Windows package in OUT, an empty folder: the same files and the icon
  xiu-package setup PACKAGE OUT [--program FILE]
      write liminal-xiu-VERSION-setup.exe into the folder OUT: one file that installs the Windows
      package PACKAGE with a double click, and print its SHA-256
      FILE: xiu-setup.exe, if it is not beside this program
  xiu-package icon OUT
      write the icon into the folder OUT: liminal-xiu.ico for Windows, and for a Linux desktop
      the folder share, with the icon in each size and the desktop entry
  xiu-package install PACKAGE ROOT
  xiu-package upgrade PACKAGE ROOT
  xiu-package rollback ROOT
  xiu-package uninstall ROOT
      PACKAGE is a folder that verifies: OUT/PREFIX on Linux, OUT on Windows
      ROOT is the folder to install below, for example the .local of your home
  xiu-package user install PACKAGE     Windows, for you alone: with a Start menu shortcut, an entry in
  xiu-package user upgrade PACKAGE     the list of installed apps and liminal-xiu in the Run box
  xiu-package user rollback
  xiu-package user uninstall
      options: --programs FOLDER, --menu FOLDER, --desktop FOLDER instead of your own;
      --wait for Enter at the end

Run one installation at a time. docs/RELEASE.md describes the steps.
";

fn main() -> ExitCode {
    let args: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string().ok())
        .collect();
    let Some(args) = args else {
        eprintln!("xiu-package: an argument is not Unicode");
        return ExitCode::from(2);
    };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if let ["evidence", rest @ ..] = words.as_slice() {
        return match evidence::command(rest) {
            Ok(report) => {
                print!("{}", report.text);
                ExitCode::from(u8::from(!report.proven))
            }
            Err(why) => {
                eprintln!("xiu-package: {why}");
                ExitCode::FAILURE
            }
        };
    }
    let done = match words.as_slice() {
        ["--help" | "-h" | "help"] => Ok(HELP.to_owned()),
        ["--version"] => Ok(format!("xiu-package {}\n", xiu_command::VERSION)),
        ["manifest", folder, options @ ..] => manifest(folder, options),
        ["notices", "--check", file, options @ ..] => third_party_notices(file, options, true),
        ["notices", file, options @ ..] => third_party_notices(file, options, false),
        ["verify", folder] => check(folder),
        ["stage-linux", folder, out, "--prefix", prefix] => stage(folder, out, prefix),
        ["stage-windows", folder, out] => stage_windows(folder, out),
        ["setup", package, out, options @ ..] => write_setup(package, out, options),
        ["icon", out] => write_icon(out),
        ["user", rest @ ..] => user(rest),
        ["install", package, root] => put(package, root, false),
        ["upgrade", package, root] => put(package, root, true),
        ["rollback", root] => place(root, |p| p.rollback()),
        ["uninstall", root] => place(root, |p| p.uninstall()),
        _ => {
            eprint!("{HELP}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            for line in &why.0 {
                eprintln!("xiu-package: {line}");
            }
            ExitCode::FAILURE
        }
    }
}

fn open(folder: &str) -> Result<Disk> {
    Disk::open(Path::new(folder)).map_err(|e| Refused::one(format!("{folder}: {e}")))
}

fn text(file: &str) -> Result<String> {
    let bytes = std::fs::read(file).map_err(|e| Refused::one(format!("{file}: {e}")))?;
    decode(bytes).ok_or_else(|| Refused::one(format!("{file}: not text in UTF-8")))
}

/// UTF-8, or what `>` of Windows PowerShell makes of it.
fn decode(bytes: Vec<u8>) -> Option<String> {
    if let Some(wide) = bytes.strip_prefix(b"\xff\xfe") {
        let (units, []) = wide.as_chunks::<2>() else {
            return None;
        };
        return char::decode_utf16(units.iter().map(|u| u16::from_le_bytes(*u)))
            .collect::<std::result::Result<_, _>>()
            .ok();
    }
    let text = String::from_utf8(bytes).ok()?;
    Some(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

/// The values of these options, each of which is given once.
fn values<'a, const N: usize>(names: [&str; N], options: &[&'a str]) -> Result<[&'a str; N]> {
    let mut values = [None; N];
    for pair in options.chunks(2) {
        let place = names.iter().position(|n| *n == pair[0]);
        let (Some(place), Some(value)) = (place, pair.get(1)) else {
            return Err(Refused::one(format!(
                "{}: not an option with a value",
                pair[0]
            )));
        };
        if values[place].replace(*value).is_some() {
            return Err(Refused::one(format!("{}: given twice", pair[0])));
        }
    }
    if let Some(i) = values.iter().position(Option::is_none) {
        return Err(Refused::one(format!("{} is missing", names[i])));
    }
    Ok(values.map(Option::unwrap_or_default))
}

/// The first line that differs, whatever the line ends are.
fn differ(there: &str, page: &str) -> Option<usize> {
    let there = there.replace("\r\n", "\n");
    let same = |(a, b): &(&str, &str)| a == b;
    (there != page).then(|| there.lines().zip(page.lines()).take_while(same).count() + 1)
}

fn third_party_notices(file: &str, options: &[&str], check: bool) -> Result<String> {
    let [lock, linux, windows] = values(["--cargo-lock", "--linux", "--windows"], options)?;
    let locked = pins::lock(&text(lock)?)?;
    let (linux, windows) = (text(linux)?, text(windows)?);
    let source = |metadata| Source {
        metadata,
        locked: &locked,
        texts: &texts,
    };
    let (page, missing) = third_party(&[
        (System::Linux, source(&linux)),
        (System::Windows, source(&windows)),
    ])?;
    let mut said = if !check {
        std::fs::write(file, page).map_err(|e| Refused::one(format!("{file}: {e}")))?;
        format!("{file} is written\n")
    } else {
        if let Some(line) = differ(&text(file)?, &page) {
            return Err(Refused::one(format!(
                "{file} is out of date from line {line} on: write it again (the same command without --check)"
            )));
        }
        format!("{file} is up to date\n")
    };
    for name in missing {
        said += &format!("a licence text is missing: {name}\n");
    }
    Ok(said)
}

fn manifest(folder: &str, options: &[&str]) -> Result<String> {
    let names = [
        "--version",
        "--system",
        "--cargo-toml",
        "--cargo-lock",
        "--metadata",
    ];
    let [version, named, cargo_toml, lock, metadata] = values(names, options)?;
    let version = Version::parse(version)?;
    let system = System::ALL.into_iter().find(|s| s.name() == named);
    let system = system.ok_or_else(|| {
        Refused::one(format!(
            "system {named:?}: use linux-x86_64 or windows-x86_64"
        ))
    })?;
    let mode = Mode::Desktop;
    let (cargo_toml, lock, metadata) = (text(cargo_toml)?, text(lock)?, text(metadata)?);
    let locked = pins::lock(&lock)?;
    let source = Source {
        metadata: &metadata,
        locked: &locked,
        texts: &texts,
    };
    let build = Build {
        version,
        system,
        mode,
        cargo_toml: &cargo_toml,
        source,
    };
    let made = make(&mut open(folder)?, &build)?;
    Ok(format!(
        "{version} for {}, {}: {} files and the manifest\n",
        system.name(),
        mode.name(),
        made.files.len()
    ))
}

fn check(folder: &str) -> Result<String> {
    let (found, _) = verify::verify(&open(folder)?, "")?;
    Ok(format!(
        "{} for {}, {}: {} files, all unchanged\n",
        found.version()?,
        found.system.name(),
        found.mode.name(),
        found.files.len()
    ))
}

fn stage(folder: &str, out: &str, prefix: &str) -> Result<String> {
    let made = linux::stage(&open(folder)?, &mut open(out)?, prefix)?;
    Ok(format!(
        "{}: {} files and the manifest below {prefix}\n",
        made.version()?,
        made.files.len()
    ))
}

/// Files that a desktop shows Xiu by, without a package.
fn write_icon(out: &str) -> Result<String> {
    let mut files = linux::desktop();
    files.push((windows::ICON.to_owned(), icon::ico()));
    for (path, bytes) in &files {
        let path = Path::new(out).join(path);
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new("")))
            .and_then(|()| std::fs::write(&path, bytes))
            .map_err(|e| Refused::one(format!("{}: {e}", path.display())))?;
    }
    Ok(format!("{out}: {} files\n", files.len()))
}

fn here() -> Result<System> {
    System::here().ok_or_else(|| Refused::one("releases are made for Linux and Windows on x86_64"))
}

fn put(package: &str, root: &str, upgrade: bool) -> Result<String> {
    let package = open(package)?;
    place(root, |p| {
        if upgrade {
            p.upgrade(&package, "")
        } else {
            p.install(&package, "")
        }
    })
}

/// This program's own file, by its name below the root.
fn own(disk: &Disk) -> Option<String> {
    disk.name_of(&std::env::current_exe().ok()?)
}

fn place(root: &str, run: impl FnOnce(&mut Place) -> Result<Done>) -> Result<String> {
    let system = here()?;
    let mut disk = open(root)?.with_aside(std::env::temp_dir());
    let own = own(&disk);
    let done = run(&mut Place::new(&mut disk, system).run_by(own))?;
    Ok(told(&done, system, root))
}

/// The options of `user`: the three folders and whether to wait.
fn user_options<'a>(options: &[&'a str]) -> Result<([Option<&'a str>; 3], bool)> {
    let mut folders = [None; 3];
    let mut wait = false;
    let mut rest = options.iter();
    while let Some(option) = rest.next() {
        let place = match *option {
            "--wait" => {
                wait = true;
                continue;
            }
            "--programs" => 0,
            "--menu" => 1,
            "--desktop" => 2,
            other => return Err(Refused::one(format!("{other}: not an option of user"))),
        };
        let value = rest
            .next()
            .ok_or_else(|| Refused::one(format!("{option}: it needs a folder")))?;
        if folders[place].replace(*value).is_some() {
            return Err(Refused::one(format!("{option}: given twice")));
        }
    }
    Ok((folders, wait))
}

#[cfg(not(windows))]
fn user(options: &[&str]) -> Result<String> {
    user_options(options.get(1..).unwrap_or_default())?;
    Err(Refused::one(
        "user is for Windows; on Linux use install with the .local of your home",
    ))
}

#[cfg(windows)]
fn user(words: &[&str]) -> Result<String> {
    use xiu_package::files::Files;
    use xiu_package::windows::{Alone, Folders, User, known_folders, registry};
    let (package, options) = match words {
        ["install" | "upgrade", package, options @ ..] => (Some(open(package)?), options),
        ["rollback" | "uninstall", options @ ..] => (None, options),
        _ => {
            return Err(Refused::one(
                "user: use install PACKAGE, upgrade PACKAGE, rollback or uninstall",
            ));
        }
    };
    let ([programs, menu, desktop], wait) = user_options(options)?;
    let run = || {
        let known = known_folders().map_err(|e| Refused::one(format!("your folders: {e}")))?;
        if programs.is_none() && words[0] == "install" && !Path::new(&known.programs).exists() {
            std::fs::create_dir(&known.programs)
                .map_err(|e| Refused::one(format!("{}: {e}", known.programs)))?;
        }
        let mut programs =
            open(programs.unwrap_or(&known.programs))?.with_aside(std::env::temp_dir());
        let mut menu = open(menu.unwrap_or(&known.menu))?;
        let mut desktop = open(desktop.unwrap_or(&known.desktop)).ok();
        let shown = |d: &Disk| {
            d.shown()
                .map_err(|e| Refused::one(format!("a folder's name: {e}")))
        };
        let own = own(&programs);
        // a program keeps the folder it is in: not one that goes
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let mut user = User {
            folders: Folders {
                programs: shown(&programs)?,
                menu: shown(&menu)?,
                desktop: desktop.as_ref().map(shown).transpose()?.unwrap_or_default(),
            },
            programs: &mut programs,
            menu: &mut menu,
            desktop: desktop.as_mut().map(|d| d as &mut dyn Files),
            registry: &mut registry::User,
            own,
        };
        let _alone = Alone::new(&user.folders)
            .ok_or_else(|| Refused::one("a setup is at work on this installation: let it end"))?;
        let done = match (words[0], &package) {
            ("install", Some(package)) => user.install(package),
            ("upgrade", Some(package)) => user.upgrade(package),
            ("rollback", _) => user.rollback(),
            _ => user.uninstall(),
        }?;
        Ok(told_user(&done, &user.folders.programs))
    };
    let done = run();
    if wait {
        match &done {
            Ok(text) => print!("{text}"),
            Err(why) => eprintln!("{why}"),
        }
        println!("Press Enter to close.");
        let _ = std::io::stdin().read_line(&mut String::new());
        return done.map(|_| String::new());
    }
    done
}

#[cfg(any(windows, test))]
fn told_user(done: &Done, programs: &str) -> String {
    let mut out = done.told();
    if done.version.is_some() {
        out += &format!(
            "Start it from the Start menu, or type liminal-xiu in the Run box (Windows+R).\n\
             Your PATH is as before: for the xiu command add {programs}\\{}\\current to it, if it is not there.\n\
             Close open windows of Xiu to start the version in use now.\n",
            base(System::Windows)
        );
    }
    out
}

fn stage_windows(folder: &str, out: &str) -> Result<String> {
    let made = windows::stage(&open(folder)?, &mut open(out)?)?;
    Ok(format!(
        "{}: {} files and the manifest\n",
        made.version()?,
        made.files.len()
    ))
}

/// Makes the setup file of a Windows package.
fn write_setup(package: &str, out: &str, options: &[&str]) -> Result<String> {
    let program = match options {
        [] => {
            let own = std::env::current_exe()
                .map_err(|e| Refused::one(format!("this program's folder: {e}")))?;
            own.with_file_name("xiu-setup.exe")
        }
        ["--program", file] => Path::new(file).into(),
        _ => return Err(Refused::one("setup: use PACKAGE OUT [--program FILE]")),
    };
    let program = std::fs::read(&program).map_err(|e| {
        Refused::one(format!(
            "{}: {e}; it is built with xiu-package, --program names another one",
            program.display()
        ))
    })?;
    let mut out = open(out)?;
    let (name, sum) = setup::write(&program, &open(package)?, &mut out)?;
    Ok(format!("{name}\nSHA-256 {sum}\n"))
}

/// What was done and what the user has to do.
fn told(done: &Done, system: System, root: &str) -> String {
    let mut out = done.told();
    if done.version.is_some() {
        let programs = match system {
            System::Linux => format!("{root}/{}", TREE.programs),
            System::Windows => format!("{root}/{}/current", base(system)),
        };
        out += &format!(
            "PATH, your login shell and your default terminal are as before. What is left for you:\n\
             - have {programs} in the PATH of your session, then sign out and in once\n\
             - close open windows of Xiu to start the version in use now\n"
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_what_it_did_and_what_it_left_to_the_user() {
        let done = |before: Option<&str>, version: Option<&str>| Done {
            before: before.map(Into::into),
            version: version.map(Into::into),
            kept: vec!["bin/xiu".into()],
            aside: None,
        };
        let text = told(&done(None, Some("1.2.0.1")), System::Linux, "HOME/.local");
        assert!(
            text.starts_with(
                "1.2.0.1 is installed.\nleft alone: bin/xiu\nPATH, your login shell and"
            )
        );
        assert!(text.contains("have HOME/.local/bin in the PATH"));
        let text = told(
            &done(Some("1.2.0.1"), Some("1.2.0.2")),
            System::Windows,
            "PROGRAMS",
        );
        assert!(
            text.contains("PROGRAMS/liminal-xiu/current in the PATH"),
            "{text}"
        );
        let text = told(&done(Some("1.2.0.1"), None), System::Linux, "x");
        assert!(
            text.contains("profiles, state and logs are still there") && !text.contains("PATH")
        );
    }

    #[test]
    fn the_manifest_command_needs_each_option_once() {
        let why = |options: &[&str]| manifest("none", options).unwrap_err().to_string();
        assert_eq!(why(&[]), "--version is missing");
        assert_eq!(
            why(&["--version", "1.2.0.1", "--version", "1.2.0.1"]),
            "--version: given twice"
        );
        assert_eq!(why(&["--version"]), "--version: not an option with a value");
        assert_eq!(why(&["--sign", "x"]), "--sign: not an option with a value");
        let all = |version, system| {
            let files = ["--cargo-toml", "a", "--cargo-lock", "b", "--metadata", "c"];
            why(&[&["--version", version, "--system", system], &files[..]].concat())
        };
        assert!(all("1.2.3.1", "linux-x86_64").contains("odd SUB"));
        assert!(all("1.2.0.1", "mac").contains("system \"mac\""));
    }

    #[test]
    fn a_page_of_notices_is_compared_to_the_last_line() {
        assert_eq!(differ("one\r\ntwo\r\n", "one\ntwo\n"), None);
        assert_eq!(differ("one\nsix\n", "one\ntwo\n"), Some(2));
        assert_eq!(differ("one\n", "one\ntwo\n"), Some(2));
        assert_eq!(differ("one\ntwo\nsix\n", "one\ntwo\n"), Some(3));
    }

    #[test]
    fn a_file_that_powershell_wrote_is_read() {
        let wide = "\u{feff}{\"ä\"}".encode_utf16().flat_map(u16::to_le_bytes);
        for bytes in [
            "{\"ä\"}".as_bytes().to_vec(),
            "\u{feff}{\"ä\"}".into(),
            wide.collect(),
        ] {
            assert_eq!(decode(bytes).unwrap(), "{\"ä\"}");
        }
        assert_eq!(decode(vec![0xff, 0xfe, b'a']), None);
        assert_eq!(decode(vec![0xe4]), None);
    }

    #[test]
    fn a_users_installation_says_how_to_start_it_and_what_is_left() {
        let done = Done {
            version: Some("1.2.0.1".into()),
            ..Done::default()
        };
        let text = told_user(&done, "C:\\P");
        assert!(
            text.contains("type liminal-xiu in the Run box")
                && text.contains("add C:\\P\\liminal-xiu\\current")
        );
        let done = Done {
            before: Some("1.2.0.1".into()),
            aside: Some("T\\x.exe".into()),
            ..Done::default()
        };
        let text = told_user(&done, "C:\\P");
        assert!(
            text.contains("uninstalled")
                && text.contains("own: T\\x.exe")
                && !text.contains("Run box")
        );
    }

    #[test]
    fn the_options_of_user_are_read_once() {
        assert_eq!(user_options(&[]).unwrap(), ([None; 3], false));
        let all = ["--menu", "M", "--wait", "--programs", "P", "--desktop", "D"];
        assert_eq!(
            user_options(&all).unwrap(),
            ([Some("P"), Some("M"), Some("D")], true)
        );
        for bad in [&["--menu"][..], &["--menu", "a", "--menu", "b"], &["--all"]] {
            assert!(user_options(bad).is_err());
        }
    }
}
