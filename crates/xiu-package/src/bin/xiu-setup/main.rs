//! The front of the setup file for Windows. `xiu-package setup` puts a package behind this program; started, it reads
//! the package out of its own file and installs it, with a window or, with /quiet, without. What it does is in
//! `xiu_package::setup`, what it is called in `xiu_package::product`.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(windows)]
mod window;

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("xiu-setup: this is the front of a setup file for Windows");
    std::process::ExitCode::FAILURE
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::from(own::run() as u8)
}

#[cfg(windows)]
mod own {
    use std::fs::File;
    use std::io::Write;
    use std::path::absolute;
    use std::sync::{Arc, Mutex};

    use xiu_package::manifest::Manifest;
    use xiu_package::setup::dialog::Dialog;
    use xiu_package::setup::{
        Contents, End, Look, Report, Step, USAGE, Words, act_in, look, open, programs, quiet_in,
        with_user,
    };
    use xiu_package::windows::{Folders, Wants, account_environment, known_folders, registry};
    use xiu_package::{Refused, Result, product};

    use crate::window::{self, House};

    /// This account's own Windows.
    struct Own {
        package: Contents,
        folders: Folders,
        log: Mutex<Log>,
    }

    struct Log {
        file: Option<File>,
        /// The last report, which is not written twice while the window waits.
        last: Option<Report>,
    }

    impl Log {
        fn write(&mut self, report: &Report) {
            if self.last.as_ref() == Some(report) {
                return;
            }
            self.last = Some(report.clone());
            if let Some(file) = &mut self.file {
                for line in &report.lines {
                    // a full disk does not stop an installation that went through
                    let _ = writeln!(file, "{line}");
                }
            }
        }
    }

    impl Own {
        fn look(&self, manifest: &Manifest) -> Result<Look> {
            with_user(&self.folders, &mut registry::User, false, |user| {
                look(user, manifest)
            })?
        }

        fn quiet(&self, uninstall: bool) -> Report {
            let (folders, package) = (&self.folders, &self.package);
            self.told(quiet_in(folders, &mut registry::User, package, uninstall))
        }

        fn told(&self, report: Report) -> Report {
            if let Ok(mut log) = self.log.lock() {
                log.write(&report);
            }
            report
        }
    }

    impl House for Own {
        fn act(&self, step: Step, wants: Wants) -> Report {
            let (folders, package) = (&self.folders, &self.package);
            self.told(act_in(folders, &mut registry::User, package, step, wants))
        }

        fn start(&self) -> std::result::Result<(), String> {
            // the account's own, with the new PATH, and nothing of what started this setup
            let account = account_environment().map_err(|e| e.to_string())?;
            let mut program = std::process::Command::new(self.folders.current(product::PROGRAM));
            program.env_clear().envs(account);
            if let Some(home) = std::env::var_os("USERPROFILE") {
                program.current_dir(home);
            }
            program.spawn().map(|_| ()).map_err(|e| e.to_string())
        }
    }

    pub fn run() -> End {
        // a name that is not Unicode is refused: put right, it would be another one
        let (mut args, mut plain) = (Vec::new(), true);
        for word in std::env::args_os().skip(1) {
            plain &= word.to_str().is_some();
            args.push(word.to_string_lossy().into_owned());
        }
        let silent = args.iter().any(|a| a.eq_ignore_ascii_case("/quiet"));
        let say = |text: &str| {
            if !silent {
                window::message(text);
            }
        };
        if args.iter().any(|a| a == "/?") {
            say(USAGE);
            return End::Done;
        }
        if !plain {
            say("A word of the command line is not Unicode.");
            return End::Words;
        }
        let words = match Words::read(&args) {
            Ok(words) => words,
            Err(why) => {
                say(&format!("{why}\n\n{USAGE}"));
                return End::Words;
            }
        };
        let mut log = Log {
            file: None,
            last: None,
        };
        if let Some(name) = &words.log {
            match File::options().append(true).create(true).open(name) {
                Ok(file) => log.file = Some(file),
                Err(why) => {
                    say(&format!("{name}: {why}"));
                    return End::Words;
                }
            }
        }
        let mut copy = log.file.as_ref().and_then(|f| f.try_clone().ok());
        let end = with(&words, log, &say);
        if let Some(file) = &mut copy {
            let _ = writeln!(file, "exit code {}", end as u8);
        }
        end
    }

    fn with(words: &Words, mut log: Log, say: &dyn Fn(&str)) -> End {
        let mut failed = |end, why: Refused| {
            say(&why.to_string());
            log.write(&Report::of(end, why));
            end
        };
        let own = std::env::current_exe().and_then(std::fs::read);
        let own = own.map_err(|e| Refused::one(format!("this file cannot be read: {e}")));
        let (package, manifest) = match own.and_then(|file| open(&file)) {
            Ok(found) => found,
            Err(why) => return failed(End::Damaged, why),
        };
        let version = match manifest.version() {
            Ok(version) => version.to_string(),
            Err(why) => return failed(End::Damaged, why),
        };
        let folders = match folders(words.dir.as_deref()) {
            Ok(folders) => folders,
            Err(why) => return failed(End::Failed, why),
        };
        if let Some(file) = &mut log.file {
            let _ = writeln!(file, "{} {version}, setup", product::NAME);
        }
        let own = Own {
            package,
            folders,
            log: Mutex::new(log),
        };
        if words.quiet {
            return own.quiet(words.uninstall).end;
        }
        match own.look(&manifest) {
            Ok(look) => window::run(Dialog::new(version, look, words.uninstall), Arc::new(own)),
            Err(why) => {
                say(&why.to_string());
                own.told(Report::of(End::Failed, why)).end
            }
        }
    }

    fn folders(named: Option<&str>) -> Result<Folders> {
        let fail = |what: &str, e: std::io::Error| Refused::one(format!("{what}: {e}"));
        let known = known_folders().map_err(|e| fail("your folders", e))?;
        let programs = programs(&registry::User, &known.programs, named)?;
        let full = absolute(&programs).map_err(|e| fail(&programs, e))?;
        let programs = full
            .to_str()
            .ok_or_else(|| Refused::one(format!("{programs}: not a name in Unicode")))?;
        Ok(Folders {
            programs: programs.into(),
            ..known
        })
    }
}
