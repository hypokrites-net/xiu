//! The programs the settings offer for a tab, from what lies on this computer. Looking starts nothing: files are
//! looked for, `/etc/shells` or the list of WSL's distributions is read. A PATH can name a slow network folder, so
//! the window looks on a thread of its own, and only when the settings show the list.
//!
//! The decisions are pure: what is installed is handed in, made up in the tests.

use crate::resolve::{self, Probe, Profile};
use xiu_core::profiles::Offer;

fn offer(label: &str, url: &str, program: &str, args: &[&str]) -> Offer {
    Offer {
        label: label.into(),
        url: url.into(),
        program: program.into(),
        args: args.iter().map(|a| (*a).into()).collect(),
    }
}

const SHELL: &str = "shell://";

/// Windows. `local` is the account's local application data, `path` the PATH a tab gets, `distributions` the names
/// WSL knows. Windows PowerShell is what a profile without a program starts.
pub fn windows(
    probe: &dyn Probe,
    local: Option<&str>,
    path: &str,
    distributions: &[String],
) -> Vec<Offer> {
    let mut found = Vec::new();
    if let Ok(pwsh) = resolve::program(Profile::Pwsh, probe) {
        found.push(offer("PowerShell 7", SHELL, &pwsh, &[]));
    }
    found.push(offer("Windows PowerShell", SHELL, "", &[]));
    if let Ok(cmd) = resolve::program(Profile::Cmd, probe) {
        found.push(offer("Command Prompt", SHELL, &cmd, &[]));
    }
    // Docker's and Rancher's own ones hold no shell for a user.
    for name in distributions
        .iter()
        .filter(|n| !n.starts_with("docker-desktop") && !n.starts_with("rancher-desktop"))
    {
        found.push(offer(&format!("WSL: {name}"), "wsl://", "", &["-d", name]));
    }
    let folders = [
        probe.program_files(),
        local.map(|l| format!("{}\\Programs", l.trim_end_matches('\\'))),
    ];
    let bash = folders
        .into_iter()
        .flatten()
        .map(|f| format!("{}\\Git\\bin\\bash.exe", f.trim_end_matches('\\')))
        .find(|p| resolve::is_absolute(p) && probe.is_file(p));
    if let Some(bash) = bash {
        found.push(offer("Git Bash", SHELL, &bash, &["--login", "-i"]));
    }
    if let Some(zeta) = resolve::windows_program("zeta", path, &|p| probe.is_file(p)) {
        found.push(offer("zeta", SHELL, &zeta, &[]));
    }
    found
}

/// Linux: the account's shell, then the ones of `shells` (the text of `/etc/shells`), then zeta.
pub fn unix(shells: &str, path: &[u8], runs: &dyn Fn(&str) -> bool) -> Vec<Offer> {
    let mut found = vec![offer("Your login shell", SHELL, "", &[])];
    // Where /bin is /usr/bin, each shell stands there twice.
    let plain = |p: &str| p.strip_prefix("/usr").unwrap_or(p).to_owned();
    let listed = shells
        .lines()
        .map(|l| l.split('#').next().unwrap_or_default().trim())
        .filter(|l| l.starts_with('/') && !l.ends_with("/nologin") && !l.ends_with("/false"))
        .map(str::to_owned);
    for program in listed.chain(resolve::unix_program("zeta", path, runs)) {
        let known = |o: &Offer| plain(&o.program) == plain(&program);
        if runs(&program) && !found.iter().any(known) {
            found.push(offer(&program, SHELL, &program, &[]));
        }
    }
    found
}

/// What this computer has.
#[cfg(windows)]
pub fn here() -> Vec<Offer> {
    use crate::windows::{SystemProbe, account_environment, wsl_distributions};
    let vars = account_environment().unwrap_or_default();
    let var = |name| crate::env::lookup(&vars, name);
    windows(
        &SystemProbe,
        var("LOCALAPPDATA").as_deref(),
        &var("PATH").unwrap_or_default(),
        &wsl_distributions(),
    )
}

#[cfg(target_os = "linux")]
pub fn here() -> Vec<Offer> {
    use crate::shell::{Account, SystemAccount};
    use std::os::unix::ffi::OsStringExt;
    let shells = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let path = std::env::var_os("PATH").map_or_else(Vec::new, OsStringExt::into_vec);
    unix(&shells, &path, &|p| SystemAccount.is_executable(p))
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn here() -> Vec<Offer> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Computer(&'static [&'static str]);

    impl Probe for Computer {
        fn system_dir(&self) -> Option<String> {
            Some(r"C:\OS\System32".into())
        }
        fn var(&self, name: &str) -> Option<String> {
            (name == "PATH").then(|| r"C:\alias".into())
        }
        fn program_files(&self) -> Option<String> {
            Some(r"C:\Programs".into())
        }
        fn is_file(&self, path: &str) -> bool {
            self.0.contains(&path)
        }
        fn own_dir(&self) -> Option<String> {
            None
        }
        fn current_dir(&self) -> Option<String> {
            None
        }
    }

    fn lines(offers: &[Offer]) -> Vec<String> {
        offers
            .iter()
            .map(|o| {
                let args = o.args.join(" ");
                format!("{} | {} {} {args}", o.label, o.url, o.program)
            })
            .collect()
    }

    #[test]
    fn windows_offers_what_is_there_in_a_fixed_order() {
        let full = Computer(&[
            r"C:\Programs\PowerShell\7\pwsh.exe",
            r"C:\OS\System32\cmd.exe",
            r"C:\Programs\Git\bin\bash.exe",
            r"D:\me\Programs\Git\bin\bash.exe",
            r"D:\bin\zeta.exe",
        ]);
        let names = ["Ubuntu", "docker-desktop", "My Linux"].map(String::from);
        assert_eq!(
            lines(&windows(&full, Some(r"D:\me"), r"rel;D:\bin", &names)),
            [
                r"PowerShell 7 | shell:// C:\Programs\PowerShell\7\pwsh.exe ",
                "Windows PowerShell | shell://  ",
                r"Command Prompt | shell:// C:\OS\System32\cmd.exe ",
                "WSL: Ubuntu | wsl://  -d Ubuntu",
                "WSL: My Linux | wsl://  -d My Linux",
                r"Git Bash | shell:// C:\Programs\Git\bin\bash.exe --login -i",
                r"zeta | shell:// D:\bin\zeta.exe ",
            ]
        );
        // From the Store, and Git for this account only.
        let other = Computer(&[r"C:\alias\pwsh.exe", r"D:\me\Programs\Git\bin\bash.exe"]);
        assert_eq!(
            lines(&windows(&other, Some(r"D:\me\"), "", &[])),
            [
                r"PowerShell 7 | shell:// C:\alias\pwsh.exe ",
                "Windows PowerShell | shell://  ",
                r"Git Bash | shell:// D:\me\Programs\Git\bin\bash.exe --login -i",
            ]
        );
        assert_eq!(windows(&Computer(&[]), None, "", &[]).len(), 1);
    }

    #[test]
    fn linux_offers_the_listed_shells_that_run_once_each_and_zeta() {
        let listed = "# /etc/shells\n/bin/sh\n/bin/bash\n/usr/bin/bash\n/usr/bin/fish # new\n\n\
                      bash\n/opt/gone\n/usr/sbin/nologin\n/bin/false\n";
        let runs = |p: &str| p != "/opt/gone";
        let programs = |shells: &str, path: &str| -> Vec<String> {
            let offers = unix(shells, path.as_bytes(), &runs);
            assert!(offers.iter().all(|o| o.args.is_empty() && o.url == SHELL));
            offers.into_iter().map(|o| o.program).collect()
        };
        assert_eq!(
            programs(listed, "rel:/home/u/bin:/x"),
            [
                "",
                "/bin/sh",
                "/bin/bash",
                "/usr/bin/fish",
                "/home/u/bin/zeta"
            ]
        );
        assert_eq!(programs("/usr/bin/zeta", "/bin"), ["", "/usr/bin/zeta"]);
        assert_eq!(unix("", b"", &|_| false).len(), 1);
    }
}
