//! The shell on Linux, resolved without I/O so it is tested with a fake account and file system:
//!
//! 1. the passwd entry's shell (`getpwuid_r(getuid())`'s `pw_shell`), when set, absolute and executable;
//! 2. else `$SHELL`, when absolute and executable;
//! 3. else `/bin/sh`.
//!
//! **A login shell, or not:** outside a desktop session (WSL, a console: no `XDG_SESSION_TYPE`
//! of `x11` or `wayland`) argv\[0] is `-` plus the shell's name (`-bash`, `-zsh`), as login and WSL start shells, so
//! `~/.profile` or `~/.zprofile` is read; inside one, a plain shell, as desktop terminals start one. A profile can say
//! otherwise. **The start folder** is the passwd entry's home.
//!
//! The window can also start the installed OpenSSH client.

/// What the system holds, as the resolution needs it.
pub trait Account {
    /// The passwd entry's shell (`pw_shell`), if any.
    fn passwd_shell(&self) -> Option<String>;
    /// The passwd entry's home folder (`pw_dir`), if any.
    fn passwd_home(&self) -> Option<String>;
    /// A named variable for profile resolution, including `SSH_AUTH_SOCK` for OpenSSH.
    fn var(&self, name: &str) -> Option<String>;
    /// Whether `path` names a regular file this account may execute.
    fn is_executable(&self, path: &str) -> bool;
}

/// Where the shell came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Passwd,
    ShellVar,
    BinSh,
}

/// The shell a Linux tab starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    /// Its absolute path.
    pub program: String,
    /// Its argv\[0]: `-bash` for a login shell, `bash` otherwise.
    pub arg0: String,
    pub login: bool,
    /// The start folder: the passwd entry's home, else `$HOME`, else `/`.
    pub home: String,
    pub from: Source,
}

/// The last fallback.
pub const BIN_SH: &str = "/bin/sh";

/// The shell for this account. `login` is a profile's own say (`None`: by the session, as above).
pub fn login_shell(acct: &dyn Account, login: Option<bool>) -> Shell {
    let usable = |p: &str| p.starts_with('/') && acct.is_executable(p);
    let (program, from) = match acct.passwd_shell().filter(|s| usable(s)) {
        Some(s) => (s, Source::Passwd),
        None => match acct.var("SHELL").filter(|s| usable(s)) {
            Some(s) => (s, Source::ShellVar),
            None => (BIN_SH.to_string(), Source::BinSh),
        },
    };
    let desktop = matches!(
        acct.var("XDG_SESSION_TYPE").as_deref(),
        Some("x11") | Some("wayland")
    );
    let login = login.unwrap_or(!desktop);
    let name = program.rsplit('/').next().unwrap_or(&program).to_string();
    let arg0 = if login { format!("-{name}") } else { name };
    Shell {
        program,
        arg0,
        login,
        home: home(acct),
        from,
    }
}

fn home(acct: &dyn Account) -> String {
    acct.passwd_home()
        .filter(|h| h.starts_with('/'))
        .or_else(|| acct.var("HOME").filter(|h| h.starts_with('/')))
        .unwrap_or_else(|| "/".into())
}

/// Native Linux SSH profile. Only OpenSSH talks to the agent and reads host keys.
pub struct Ssh {
    pub program: &'static str,
    pub arg0: &'static str,
    pub home: String,
    pub agent: Option<String>,
}

/// No shell, PATH search or working-directory fallback.
pub fn ssh_client(acct: &dyn Account) -> Option<Ssh> {
    const CLIENT: &str = "/usr/bin/ssh";
    acct.is_executable(CLIENT).then(|| Ssh {
        program: CLIENT,
        arg0: "ssh",
        home: home(acct),
        agent: acct
            .var("SSH_AUTH_SOCK")
            .filter(|s| s.starts_with('/') && !s.contains('\0')),
    })
}

/// The real account on Linux: libc's passwd entry (rustix has no passwd calls), the process's environment, and
/// `access(X_OK)` on a regular file.
#[cfg(unix)]
pub struct SystemAccount;

#[cfg(unix)]
impl SystemAccount {
    fn passwd(&self) -> Option<(String, String)> {
        use std::ffi::CStr;
        let mut buf = vec![0u8; 4096];
        loop {
            // SAFETY: `pwd` and `buf` live through the call; `result` points into them or is null.
            let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
            let mut result: *mut libc::passwd = std::ptr::null_mut();
            let rc = unsafe {
                libc::getpwuid_r(
                    libc::getuid(),
                    &mut pwd,
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    &mut result,
                )
            };
            if rc == libc::ERANGE && buf.len() < 1 << 20 {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            if rc != 0 || result.is_null() {
                return None;
            }
            let text = |p: *const libc::c_char| {
                if p.is_null() {
                    String::new()
                } else {
                    // SAFETY: getpwuid_r filled these with NUL-ended strings inside `buf`.
                    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
                }
            };
            return Some((text(pwd.pw_shell), text(pwd.pw_dir)));
        }
    }
}

#[cfg(unix)]
impl Account for SystemAccount {
    fn passwd_shell(&self) -> Option<String> {
        self.passwd().map(|(s, _)| s).filter(|s| !s.is_empty())
    }
    fn passwd_home(&self) -> Option<String> {
        self.passwd().map(|(_, h)| h).filter(|h| !h.is_empty())
    }
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
    fn is_executable(&self, path: &str) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        let Ok(c) = std::ffi::CString::new(std::ffi::OsStr::new(path).as_bytes()) else {
            return false;
        };
        // SAFETY: a NUL-ended path.
        meta.is_file() && unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Fake {
        shell: Option<String>,
        home: Option<String>,
        vars: HashMap<String, String>,
        exec: Vec<String>,
    }

    impl Account for Fake {
        fn passwd_shell(&self) -> Option<String> {
            self.shell.clone()
        }
        fn passwd_home(&self) -> Option<String> {
            self.home.clone()
        }
        fn var(&self, name: &str) -> Option<String> {
            self.vars.get(name).cloned()
        }
        fn is_executable(&self, path: &str) -> bool {
            self.exec.iter().any(|e| e == path)
        }
    }

    fn fake(shell: Option<&str>, var: Option<&str>, exec: &[&str]) -> Fake {
        let mut f = Fake {
            shell: shell.map(String::from),
            home: Some("/home/u".into()),
            exec: exec.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        if let Some(v) = var {
            f.vars.insert("SHELL".into(), v.into());
        }
        f
    }

    #[test]
    fn passwd_then_shell_then_bin_sh() {
        let f = fake(
            Some("/usr/bin/zsh"),
            Some("/bin/bash"),
            &["/usr/bin/zsh", "/bin/bash"],
        );
        let s = login_shell(&f, None);
        assert_eq!(
            (s.program.as_str(), s.from),
            ("/usr/bin/zsh", Source::Passwd)
        );
        // passwd's not executable: $SHELL
        let f = fake(Some("/usr/bin/zsh"), Some("/bin/bash"), &["/bin/bash"]);
        assert_eq!(login_shell(&f, None).from, Source::ShellVar);
        // passwd's empty, $SHELL relative: /bin/sh
        let f = fake(Some(""), Some("bash"), &["bash", "/bin/sh"]);
        let s = login_shell(&f, None);
        assert_eq!((s.program.as_str(), s.from), ("/bin/sh", Source::BinSh));
        // nothing at all
        let f = fake(None, None, &[]);
        assert_eq!(login_shell(&f, None).program, BIN_SH);
        // a relative passwd shell is never taken, even if a file of that name runs
        let f = fake(Some("zsh"), None, &["zsh"]);
        assert_eq!(login_shell(&f, None).from, Source::BinSh);
    }

    #[test]
    fn a_login_shell_outside_a_desktop_session_and_a_plain_one_inside() {
        let mut f = fake(Some("/bin/bash"), None, &["/bin/bash"]);
        let s = login_shell(&f, None);
        assert!(s.login);
        assert_eq!(s.arg0, "-bash");
        for (kind, login) in [
            ("x11", false),
            ("wayland", false),
            ("tty", true),
            ("", true),
        ] {
            f.vars.insert("XDG_SESSION_TYPE".into(), kind.into());
            let s = login_shell(&f, None);
            assert_eq!(s.login, login, "{kind}");
            assert_eq!(s.arg0, if login { "-bash" } else { "bash" });
        }
        // a profile's own say wins
        f.vars.insert("XDG_SESSION_TYPE".into(), "wayland".into());
        assert_eq!(login_shell(&f, Some(true)).arg0, "-bash");
        f.vars.remove("XDG_SESSION_TYPE");
        assert_eq!(login_shell(&f, Some(false)).arg0, "bash");
    }

    #[test]
    fn the_start_folder_is_the_passwd_home() {
        let mut f = fake(Some("/bin/bash"), None, &["/bin/bash"]);
        f.vars.insert("HOME".into(), "/elsewhere".into());
        assert_eq!(login_shell(&f, None).home, "/home/u");
        f.home = None;
        assert_eq!(login_shell(&f, None).home, "/elsewhere");
        f.vars.insert("HOME".into(), "relative".into());
        assert_eq!(login_shell(&f, None).home, "/");
    }

    #[test]
    fn native_ssh_requires_the_installed_client_and_only_an_absolute_agent_reference() {
        let mut f = fake(Some("/bin/sh"), None, &["/bin/sh", "ssh", "/work/ssh"]);
        f.vars.insert("PATH".into(), "/work".into());
        assert!(ssh_client(&f).is_none());

        f.exec.push("/usr/bin/ssh".into());
        f.home = Some("/account".into());
        f.vars.insert("SSH_AUTH_SOCK".into(), "/run/agent".into());
        let ssh = ssh_client(&f).unwrap();
        assert_eq!((ssh.program, ssh.arg0), ("/usr/bin/ssh", "ssh"));
        assert_eq!(ssh.home, "/account");
        assert_eq!(ssh.agent.as_deref(), Some("/run/agent"));
        for invalid in ["", "relative", "/bad\0path"] {
            f.vars.insert("SSH_AUTH_SOCK".into(), invalid.into());
            assert!(ssh_client(&f).unwrap().agent.is_none());
        }
    }
}
