//! Only the native starter crosses the child-process boundary. Its launch specifications can
//! be built with an account, program probe, and environment supplied by a test.

use std::cell::RefCell;
use std::io;
use xiu_pty::lifecycle::Kind;
#[cfg(windows)]
use xiu_pty::windows;
use xiu_pty::{Size, Spawned};

pub(crate) struct Started {
    pub spawned: Spawned,
    pub profile: String,
    /// The executable that was started, a path or a file name. Not the profile's display name.
    pub program: String,
    pub kind: Kind,
    /// The connection of a telnet session, which has no program.
    pub telnet: Option<std::sync::Arc<super::telnet::Link>>,
}

#[derive(Debug)]
pub(crate) enum StartError {
    Io {
        profile: String,
        kind: io::ErrorKind,
    },
    /// The program that a profile names.
    Program { program: String, why: &'static str },
    #[cfg(any(test, not(any(windows, target_os = "linux"))))]
    NoPty,
}

impl StartError {
    pub(super) fn io(profile: &str, error: io::Error) -> Self {
        Self::Io {
            profile: profile.to_owned(),
            kind: error.kind(),
        }
    }

    fn program(program: &str, why: &'static str) -> Self {
        Self::Program {
            program: program.to_owned(),
            why,
        }
    }

    /// The system refused to start `program`, which was there.
    #[cfg(any(windows, target_os = "linux"))]
    fn refused(program: &str, folder: &str, error: io::Error) -> Self {
        if !folder.is_empty() && !std::path::Path::new(folder).is_dir() {
            return Self::program(program, "its starting folder was not found");
        }
        Self::io(program, error)
    }

    pub(crate) fn notice(&self) -> String {
        match self {
            Self::Program { program, why } => {
                log::warn!("term.open: a profile's program: {why}");
                format!("{program} could not start: {why}.")
            }
            Self::Io { profile, kind } => {
                log::warn!("term.open: {kind:?}");
                format!("{profile} could not start ({kind}).")
            }
            #[cfg(any(test, not(any(windows, target_os = "linux"))))]
            Self::NoPty => {
                log::warn!("term.open: no pty");
                "The login shell could not start (no pty on this system).".into()
            }
        }
    }
}

pub(crate) trait Starter {
    /// The starter fixes the program. Keep the resolved argv as separate
    /// entries and the folder literal. An empty folder uses the account home. `tab` is
    /// the window's tab that the program runs in, for `xiu`. Classic mode has none.
    fn start(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError>;

    /// As [`Self::start`], with the program that a profile names, a full path or a name to look up in the PATH that
    /// the tab gets. `args` are its words.
    fn start_program(
        &self,
        program: &str,
        _tab: Option<u64>,
        _size: Size,
        _folder: &str,
        _args: &[String],
    ) -> Result<Started, StartError> {
        Err(StartError::program(program, "not on this system"))
    }

    /// As [`Self::start`], with pipes for the program's data beside its terminal ([`Spawned::take_data`]).
    fn start_data(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        self.start(tab, size, folder, args)
    }

    /// Start the session's workers separately: a thread can fail to start even after the
    /// operating system has successfully created the pty and its child.
    fn connect(
        &self,
        spawned: Spawned,
        state: std::sync::Arc<xiu_pty::rules::FairLock<super::TabState>>,
        notify: xiu_pty::session::Notify,
    ) -> io::Result<xiu_pty::session::Session> {
        xiu_pty::session::Session::start(
            spawned,
            state,
            notify,
            std::sync::Arc::new(xiu_pty::rules::SystemClock::new()),
        )
    }
}

pub(crate) struct SystemStarter;
pub(crate) struct WslStarter;
pub(crate) struct SshStarter;
pub(super) const WSL: &str = "WSL";
pub(super) const SSH: &str = "SSH";
#[cfg(any(windows, target_os = "linux"))]
const SFTP: &str = "SFTP";

/// What the window knows when it starts and every tab needs. Tabs start on the window's thread.
#[derive(Default)]
struct Origin {
    /// Where the window answers `xiu`, when it does.
    address: Option<String>,
    /// The account's own environment, to see later what changed in it.
    #[cfg(windows)]
    account: Option<WindowsVars>,
}

#[cfg(windows)]
type WindowsVars = Vec<(xiu_pty::env::Wide, xiu_pty::env::Wide)>;

thread_local! {
    static ORIGIN: RefCell<Origin> = RefCell::default();
}

/// Before the first tab starts.
pub(crate) fn window_starts(address: Option<String>) {
    let origin = Origin {
        address,
        #[cfg(windows)]
        account: xiu_pty::windows::account_environment().ok(),
    };
    ORIGIN.set(origin);
}

pub(crate) fn window_stops() {
    ORIGIN.take();
}

/// The window's variables with what changed in the account's settings since the window started. Classic mode starts
/// its shell at once, and notes no earlier settings: nothing has changed.
#[cfg(windows)]
fn since_start(window: WindowsVars, now: &WindowsVars) -> WindowsVars {
    ORIGIN.with_borrow(|o| xiu_pty::env::refreshed(window, o.account.as_ref().unwrap_or(now), now))
}

#[cfg(any(windows, target_os = "linux"))]
fn additions(tab: Option<u64>) -> xiu_pty::env::Additions {
    let socket = tab.and_then(|_| ORIGIN.with_borrow(|o| o.address.clone()));
    xiu_pty::env::Additions {
        version: xiu_command::VERSION.into(),
        tab: socket.as_ref().and(tab).map(|id| id.to_string()),
        socket,
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum WindowsShell {
    PowerShell,
    Wsl,
    Ssh,
    /// The SSH client as the way to another computer's files.
    Sftp,
}

#[cfg(windows)]
impl WindowsShell {
    fn profile(self) -> (xiu_pty::resolve::Profile, &'static str) {
        use xiu_pty::resolve::Profile;
        match self {
            Self::PowerShell => (Profile::WindowsPowerShell, "Windows PowerShell"),
            Self::Wsl => (Profile::Wsl, WSL),
            Self::Ssh => (Profile::Ssh, SSH),
            Self::Sftp => (Profile::Ssh, SFTP),
        }
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)] // one call, and its tests
fn windows_start(
    shell: WindowsShell,
    tab: Option<u64>,
    size: Size,
    folder: &str,
    args: &[String],
    probe: &dyn xiu_pty::resolve::Probe,
    account: impl FnOnce() -> io::Result<WindowsVars>,
) -> Result<xiu_pty::windows::Start, StartError> {
    use xiu_pty::{env, resolve};
    let (profile, name) = shell.profile();
    let source = account().map_err(|e| StartError::io(name, e))?;
    let program = resolve::program(profile, probe)
        .map_err(|_| StartError::io(name, io::ErrorKind::NotFound.into()))?;
    let vars = match shell {
        WindowsShell::Ssh | WindowsShell::Sftp => env::windows_ssh_vars(&source, &additions(None)),
        WindowsShell::PowerShell | WindowsShell::Wsl => {
            env::windows_tab_vars(&source, &additions(tab))
        }
    };
    Ok(windows::Start {
        program,
        args: args.to_vec(),
        line: None,
        cwd: if folder.is_empty() {
            env::lookup(&vars, "USERPROFILE").map(Into::into)
        } else {
            Some(folder.into())
        },
        env: env::windows_block(&vars),
        size,
        flags: windows::Flags::tab(),
        pipes: matches!(shell, WindowsShell::Sftp),
    })
}

#[cfg(windows)]
fn windows_spawn(
    shell: WindowsShell,
    tab: Option<u64>,
    size: Size,
    folder: &str,
    args: &[String],
) -> Result<Started, StartError> {
    use xiu_pty::windows::{Api, SystemProbe};
    let start = windows_start(shell, tab, size, folder, args, &SystemProbe, || {
        let now = windows::account_environment()?;
        Ok(since_start(xiu_pty::env::window_source(), &now))
    })?;
    let (_, name) = shell.profile();
    let spawned = windows::spawn(&Api::inbox(), &start).map_err(|e| StartError::io(name, e))?;
    Ok(Started {
        spawned,
        profile: name.to_owned(),
        program: start.program,
        kind: Kind::Conpty,
        telnet: None,
    })
}

#[cfg(any(windows, target_os = "linux"))]
const MISSING: &str = "it was not found";

/// What a tab with a profile's own program is known by: its file name, without `.exe` and the like.
#[cfg(any(windows, target_os = "linux"))]
fn program_name(file: &str) -> String {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    match name.rsplit_once('.') {
        Some((stem, _)) if cfg!(windows) => stem,
        _ => name,
    }
    .to_owned()
}

/// The start of the program that a profile names, and its name.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)] // one call, and its tests
fn windows_program_start(
    program: &str,
    tab: Option<u64>,
    size: Size,
    folder: &str,
    args: &[String],
    probe: &dyn xiu_pty::resolve::Probe,
    account: impl FnOnce() -> io::Result<WindowsVars>,
) -> Result<(windows::Start, String), StartError> {
    use xiu_pty::{cmdline::Line, env, resolve};
    let source = account().map_err(|e| StartError::io(program, e))?;
    let vars = env::windows_tab_vars(&source, &additions(tab));
    let path = env::lookup(&vars, "PATH").unwrap_or_default();
    let file = resolve::windows_program(program, &path, &|p| probe.is_file(p))
        .ok_or_else(|| StartError::program(program, MISSING))?;
    let cmd = resolve::program(resolve::Profile::Cmd, probe).unwrap_or_default();
    if resolve::is_batch(&file) && cmd.is_empty() {
        return Err(StartError::program(program, "cmd.exe was not found"));
    }
    let line = Line::of(&file, args, &cmd).map_err(|why| StartError::program(program, why))?;
    let start = windows::Start {
        program: line.program,
        args: Vec::new(),
        line: Some(line.text),
        cwd: if folder.is_empty() {
            env::lookup(&vars, "USERPROFILE").map(Into::into)
        } else {
            Some(folder.into())
        },
        env: env::windows_block(&vars),
        size,
        flags: windows::Flags::tab(),
        pipes: false,
    };
    Ok((start, program_name(&file)))
}

#[cfg(windows)]
impl Starter for SystemStarter {
    fn start(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        windows_spawn(WindowsShell::PowerShell, tab, size, folder, args)
    }

    fn start_program(
        &self,
        program: &str,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        use xiu_pty::windows::{Api, SystemProbe};
        let (start, profile) =
            windows_program_start(program, tab, size, folder, args, &SystemProbe, || {
                let now = windows::account_environment()?;
                Ok(since_start(xiu_pty::env::window_source(), &now))
            })?;
        let spawned = windows::spawn(&Api::inbox(), &start)
            .map_err(|e| StartError::refused(program, folder, e))?;
        Ok(Started {
            spawned,
            profile,
            program: start.program,
            kind: Kind::Conpty,
            telnet: None,
        })
    }
}

impl Starter for WslStarter {
    #[cfg(windows)]
    fn start(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        windows_spawn(WindowsShell::Wsl, tab, size, folder, args)
    }

    #[cfg(not(windows))]
    fn start(&self, _: Option<u64>, _: Size, _: &str, _: &[String]) -> Result<Started, StartError> {
        Err(StartError::io(WSL, io::ErrorKind::Unsupported.into()))
    }
}

impl Starter for SshStarter {
    #[cfg(windows)]
    fn start(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        windows_spawn(WindowsShell::Ssh, tab, size, folder, args)
    }

    #[cfg(windows)]
    fn start_data(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        windows_spawn(WindowsShell::Sftp, tab, size, folder, args)
    }

    #[cfg(target_os = "linux")]
    fn start(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        linux_spawn(LinuxShell::Ssh, tab, size, folder, args)
    }

    #[cfg(target_os = "linux")]
    fn start_data(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        linux_spawn(LinuxShell::Sftp, tab, size, folder, args)
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn start(&self, _: Option<u64>, _: Size, _: &str, _: &[String]) -> Result<Started, StartError> {
        Err(StartError::io(SSH, io::ErrorKind::Unsupported.into()))
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
enum LinuxShell {
    Login,
    Ssh,
    /// The SSH client as the way to another computer's files.
    Sftp,
}

#[cfg(target_os = "linux")]
type LinuxAccount<'a> = (
    &'a dyn xiu_pty::shell::Account,
    Vec<(xiu_pty::env::Bytes, xiu_pty::env::Bytes)>,
);

#[cfg(target_os = "linux")]
fn linux_start<'a>(
    shell: LinuxShell,
    tab: Option<u64>,
    size: Size,
    folder: &str,
    args: &[String],
    probe: impl FnOnce() -> LinuxAccount<'a>,
) -> Result<(String, xiu_pty::linux::Start), StartError> {
    let name = match shell {
        LinuxShell::Login => "Login shell",
        LinuxShell::Ssh => SSH,
        LinuxShell::Sftp => SFTP,
    };
    let (account, source) = probe();
    let (profile, program, arg0, home, env) = match shell {
        LinuxShell::Login => {
            let sh = xiu_pty::shell::login_shell(account, None);
            let profile = sh.program.rsplit('/').next().unwrap_or(name).to_owned();
            let env = xiu_pty::env::unix_tab_vars(&source, &additions(tab));
            (profile, sh.program, sh.arg0, sh.home, env)
        }
        LinuxShell::Ssh | LinuxShell::Sftp => {
            let ssh = xiu_pty::shell::ssh_client(account)
                .ok_or_else(|| StartError::io(name, io::ErrorKind::NotFound.into()))?;
            // As `env::windows_ssh_vars` says: the short list and the user's agent.
            let mut env = xiu_pty::env::unix_vars(&source, &additions(None));
            if let Some(socket) = ssh.agent {
                env.push((b"SSH_AUTH_SOCK".to_vec(), socket.into_bytes()));
            }
            (
                name.to_owned(),
                ssh.program.into(),
                ssh.arg0.into(),
                ssh.home,
                env,
            )
        }
    };
    Ok((
        profile,
        xiu_pty::linux::Start {
            program,
            arg0,
            args: args.to_vec(),
            env,
            cwd: Some(if folder.is_empty() {
                home.into()
            } else {
                folder.into()
            }),
            size,
            pipes: matches!(shell, LinuxShell::Sftp),
        },
    ))
}

/// The start of the program that a profile names, and its name. No shell reads its words.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)] // one call, and its tests
fn linux_program_start<'a>(
    program: &str,
    tab: Option<u64>,
    size: Size,
    folder: &str,
    args: &[String],
    probe: impl FnOnce() -> LinuxAccount<'a>,
) -> Result<(String, xiu_pty::linux::Start), StartError> {
    let (account, source) = probe();
    let env = xiu_pty::env::unix_tab_vars(&source, &additions(tab));
    let path = env
        .iter()
        .find(|(name, _)| name == b"PATH")
        .map_or(&b"/usr/local/bin:/usr/bin:/bin"[..], |(_, path)| path);
    let file = xiu_pty::resolve::unix_program(program, path, &|p| account.is_executable(p))
        .ok_or_else(|| StartError::program(program, MISSING))?;
    let name = program_name(&file);
    let home = xiu_pty::shell::login_shell(account, None).home;
    Ok((
        name.clone(),
        xiu_pty::linux::Start {
            program: file,
            arg0: name,
            args: args.to_vec(),
            env,
            cwd: Some(if folder.is_empty() {
                home.into()
            } else {
                folder.into()
            }),
            size,
            pipes: false,
        },
    ))
}

#[cfg(target_os = "linux")]
fn linux_spawn(
    shell: LinuxShell,
    tab: Option<u64>,
    size: Size,
    folder: &str,
    args: &[String],
) -> Result<Started, StartError> {
    let (profile, start) = linux_start(shell, tab, size, folder, args, || {
        (
            &xiu_pty::shell::SystemAccount,
            xiu_pty::env::window_source(),
        )
    })?;
    let spawned = xiu_pty::linux::spawn(&start).map_err(|e| StartError::io(&profile, e))?;
    Ok(Started {
        spawned,
        profile,
        program: start.program,
        kind: Kind::Linux,
        telnet: None,
    })
}

#[cfg(target_os = "linux")]
impl Starter for SystemStarter {
    fn start(
        &self,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        linux_spawn(LinuxShell::Login, tab, size, folder, args)
    }

    fn start_program(
        &self,
        program: &str,
        tab: Option<u64>,
        size: Size,
        folder: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        let (profile, start) = linux_program_start(program, tab, size, folder, args, || {
            (
                &xiu_pty::shell::SystemAccount,
                xiu_pty::env::window_source(),
            )
        })?;
        let spawned =
            xiu_pty::linux::spawn(&start).map_err(|e| StartError::refused(program, folder, e))?;
        Ok(Started {
            spawned,
            profile,
            program: start.program,
            kind: Kind::Linux,
            telnet: None,
        })
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
impl Starter for SystemStarter {
    fn start(&self, _: Option<u64>, _: Size, _: &str, _: &[String]) -> Result<Started, StartError> {
        Err(StartError::NoPty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(windows, target_os = "linux"))]
    fn set_address(address: &str) {
        ORIGIN.with_borrow_mut(|o| o.address = Some(address.into()));
    }

    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn a_tab_is_named_only_with_the_address_that_knows_it() {
        let of = |tab| {
            let add = additions(tab);
            (add.socket, add.tab)
        };
        assert_eq!(of(Some(7)), (None, None), "no window answers");
        set_address("here");
        assert_eq!(of(Some(7)), (Some("here".into()), Some("7".into())));
        assert_eq!(of(None), (None, None), "Classic mode and the SSH client");
        window_stops();
        assert_eq!(of(Some(7)), (None, None));
    }

    #[cfg(windows)]
    struct Files(&'static str);

    #[cfg(windows)]
    impl xiu_pty::resolve::Probe for Files {
        fn system_dir(&self) -> Option<String> {
            Some(r"C:\OS\System32".into())
        }
        fn is_file(&self, path: &str) -> bool {
            path == self.0
        }
        fn var(&self, _: &str) -> Option<String> {
            None
        }
        fn program_files(&self) -> Option<String> {
            None
        }
        fn own_dir(&self) -> Option<String> {
            None
        }
        fn current_dir(&self) -> Option<String> {
            None
        }
    }

    #[test]
    #[cfg(windows)]
    fn a_tab_has_a_path_that_changed_after_the_window_started() {
        let path = |value: &str| vec![(xiu_pty::env::wide("Path"), xiu_pty::env::wide(value))];
        // Classic mode: the terminal's own path stays
        assert_eq!(since_start(path("given"), &path("new")), path("given"));
        ORIGIN.with_borrow_mut(|o| o.account = Some(path("old")));
        assert_eq!(since_start(path("given"), &path("old")), path("given"));
        assert_eq!(since_start(path("given"), &path("new")), path("new"));
    }

    /// What a failed start tells, in the window and in the log, holds no variable's value.
    #[test]
    #[cfg(any(windows, target_os = "linux"))]
    fn a_failed_start_shows_nothing_of_the_environment() {
        let size = Size::cells(75, 19);
        #[cfg(windows)]
        let failed = windows_start(
            WindowsShell::PowerShell,
            Some(7),
            size,
            "",
            &[],
            &Files("nowhere"),
            || {
                let secret = xiu_pty::env::wide("a-secret-value");
                Ok(vec![(xiu_pty::env::wide("SERVICE_API_KEY"), secret)])
            },
        )
        .err()
        .unwrap();
        #[cfg(target_os = "linux")]
        let failed = {
            struct Nothing;
            impl xiu_pty::shell::Account for Nothing {
                fn passwd_shell(&self) -> Option<String> {
                    None
                }
                fn passwd_home(&self) -> Option<String> {
                    None
                }
                fn var(&self, _: &str) -> Option<String> {
                    Some("/a-secret-value".into())
                }
                fn is_executable(&self, _: &str) -> bool {
                    false
                }
            }
            linux_start(LinuxShell::Ssh, Some(7), size, "", &[], || {
                let secret = b"a-secret-value".to_vec();
                (&Nothing, vec![(b"SERVICE_API_KEY".to_vec(), secret)])
            })
            .err()
            .unwrap()
        };
        for shown in [failed.notice(), format!("{failed:?}")] {
            assert!(!shown.contains("a-secret-value"), "{shown}");
        }
    }

    #[test]
    #[cfg(windows)]
    fn powershell_spec_uses_the_system_profile_home_and_tab_flags() {
        use xiu_pty::env;
        let files = Files(r"C:\OS\System32\WindowsPowerShell\v1.0\powershell.exe");
        let size = Size::cells(75, 19);
        let source = [
            (env::wide("USERPROFILE"), env::wide(r"D:\account")),
            (env::wide("XIU_TAB"), env::wide("old")),
            (env::wide("EDITOR"), env::wide("mine")),
        ];
        set_address("where it answers");
        let start = windows_start(
            WindowsShell::PowerShell,
            Some(7),
            size,
            "",
            &[],
            &files,
            || Ok(source.into()),
        )
        .unwrap();
        assert_eq!(start.program, files.0);
        assert_eq!(
            start.cwd.as_deref(),
            Some(std::path::Path::new(r"D:\account"))
        );
        assert!(start.args.is_empty());
        assert_eq!(start.size, size);
        assert_eq!(start.flags.raw(), 0);
        let vars = env::parse_windows_block(&start.env);
        assert_eq!(
            env::lookup(&vars, "TERM_PROGRAM_VERSION").as_deref(),
            Some(xiu_command::VERSION)
        );
        assert_eq!(env::lookup(&vars, "EDITOR").as_deref(), Some("mine"));
        assert_eq!(env::lookup(&vars, "XIU_TAB").as_deref(), Some("7"));
        assert_eq!(
            env::lookup(&vars, "XIU_SOCKET").as_deref(),
            Some("where it answers")
        );
        let wslenv = env::lookup(&vars, "WSLENV").unwrap();
        assert!(wslenv.ends_with(":XIU_SOCKET:XIU_TAB"), "{wslenv}");
    }

    #[test]
    #[cfg(windows)]
    fn a_profile_s_program_is_found_in_the_path_of_the_tab_and_starts_without_a_shell() {
        use xiu_pty::env;
        struct Disk;
        impl xiu_pty::resolve::Probe for Disk {
            fn system_dir(&self) -> Option<String> {
                Some(r"C:\OS\System32".into())
            }
            fn is_file(&self, path: &str) -> bool {
                [
                    r"C:\OS\System32\cmd.exe",
                    r"D:\bin\fish.exe",
                    r"D:\bin\go.cmd",
                ]
                .contains(&path)
            }
            fn var(&self, _: &str) -> Option<String> {
                None
            }
            fn program_files(&self) -> Option<String> {
                None
            }
            fn own_dir(&self) -> Option<String> {
                None
            }
            fn current_dir(&self) -> Option<String> {
                Some(r"D:\bin".into())
            }
        }
        let size = Size::cells(75, 19);
        let path = |value: &str| {
            Ok(vec![
                (env::wide("Path"), env::wide(value)),
                (env::wide("USERPROFILE"), env::wide(r"D:\account")),
            ])
        };
        let start = |program: &str, folder: &str, args: &[&str], on: &str| {
            let args: Vec<_> = args.iter().map(|a| (*a).to_owned()).collect();
            windows_program_start(program, Some(7), size, folder, &args, &Disk, || path(on))
        };
        set_address("where it answers");
        let (found, name) = start("fish", "", &["a b", "%X%"], r"D:\bin").unwrap();
        assert_eq!(
            (found.program.as_str(), name.as_str()),
            (r"D:\bin\fish.exe", "fish")
        );
        assert_eq!(
            found.line.as_deref(),
            Some(r#""D:\bin\fish.exe" "a b" "%X%""#)
        );
        assert_eq!(
            found.cwd.as_deref(),
            Some(std::path::Path::new(r"D:\account"))
        );
        assert_eq!(found.flags.raw(), 0);
        let vars = env::parse_windows_block(&found.env);
        assert_eq!(env::lookup(&vars, "XIU_TAB").as_deref(), Some("7"));

        let (batch, name) = start("go", r"D:\x", &["a b"], r"D:\bin").unwrap();
        assert_eq!(
            (batch.program.as_str(), name.as_str()),
            (r"C:\OS\System32\cmd.exe", "go")
        );
        assert!(
            batch
                .line
                .unwrap()
                .ends_with(r#"/c ""D:\bin\go.cmd" "a b"""#)
        );
        assert_eq!(batch.cwd.as_deref(), Some(std::path::Path::new(r"D:\x")));
        let refused = start("go", "", &["a&calc"], r"D:\bin")
            .err()
            .unwrap()
            .notice();
        assert!(
            refused.starts_with("go could not start: cmd.exe and batch files"),
            "{refused}"
        );
        for (program, on) in [
            ("fish", ""),
            ("fish", ".;bin"),
            ("gone", r"D:\bin"),
            (r".\fish", r"D:\bin"),
        ] {
            let missing = start(program, "", &[], on).err().unwrap().notice();
            assert_eq!(
                missing,
                format!("{program} could not start: it was not found.")
            );
        }
        let lost =
            StartError::refused("fish", r"D:\no such folder", io::ErrorKind::NotFound.into());
        assert!(
            lost.notice()
                .contains("fish could not start: its starting folder")
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_profile_s_program_is_found_in_the_path_of_the_tab_and_starts_without_a_shell() {
        struct Account;
        impl xiu_pty::shell::Account for Account {
            fn passwd_shell(&self) -> Option<String> {
                None
            }
            fn passwd_home(&self) -> Option<String> {
                Some("/account".into())
            }
            fn var(&self, _: &str) -> Option<String> {
                None
            }
            fn is_executable(&self, path: &str) -> bool {
                ["/x/fish.d", "/usr/bin/htop", "fish.d", "./fish.d"].contains(&path)
            }
        }
        let size = Size::cells(75, 19);
        let start = |program: &str, folder: &str, args: &[&str], path: Option<&str>| {
            let args: Vec<_> = args.iter().map(|a| (*a).to_owned()).collect();
            linux_program_start(program, Some(7), size, folder, &args, || {
                let path = path.map(|p| (b"PATH".to_vec(), p.as_bytes().to_vec()));
                (&Account, path.into_iter().collect())
            })
        };
        set_address("/run/where it answers");
        let words = ["a b", "$HOME", "*"];
        let (name, found) = start("fish.d", "", &words, Some(".:/x")).unwrap();
        assert_eq!(
            (found.program.as_str(), name.as_str()),
            ("/x/fish.d", "fish.d")
        );
        assert_eq!(found.arg0, "fish.d");
        assert_eq!(found.args, words);
        assert_eq!(found.cwd.as_deref(), Some(std::path::Path::new("/account")));
        assert!(found.env.contains(&(b"XIU_TAB".to_vec(), b"7".to_vec())));
        let (_, found) = start("htop", "/work", &[], None).unwrap();
        assert_eq!(found.program, "/usr/bin/htop");
        assert_eq!(found.cwd.as_deref(), Some(std::path::Path::new("/work")));
        for (program, path) in [("fish.d", ".:"), ("gone", "/x"), ("./fish.d", "/x")] {
            let missing = start(program, "", &[], Some(path)).err().unwrap().notice();
            assert_eq!(
                missing,
                format!("{program} could not start: it was not found.")
            );
        }
        let lost = StartError::refused("htop", "/no such folder", io::ErrorKind::NotFound.into());
        assert!(
            lost.notice()
                .contains("htop could not start: its starting folder")
        );
    }

    #[test]
    #[cfg(windows)]
    fn the_folder_and_the_arguments_of_a_profile_are_literal() {
        let size = Size::cells(75, 19);
        let folder = r"D:\work & archives\%TEMP%";
        for (shell, files) in [
            (
                WindowsShell::PowerShell,
                Files(r"C:\OS\System32\WindowsPowerShell\v1.0\powershell.exe"),
            ),
            (WindowsShell::Wsl, Files(r"C:\OS\System32\wsl.exe")),
        ] {
            let start =
                windows_start(shell, None, size, folder, &[], &files, || Ok(Vec::new())).unwrap();
            assert_eq!(start.cwd.as_deref(), Some(std::path::Path::new(folder)));
            assert_eq!(start.program, files.0);
            assert!(start.args.is_empty());
            let args = ["-NoProfile".into(), "a b & c".into()];
            let start =
                windows_start(shell, None, size, folder, &args, &files, || Ok(Vec::new())).unwrap();
            assert_eq!(start.args, args);
        }
    }

    #[test]
    #[cfg(windows)]
    fn wsl_starts_the_system_s_own_program_and_is_opaque() {
        let size = Size::cells(75, 19);
        let files = Files(r"C:\OS\System32\wsl.exe");
        let shell = WindowsShell::Wsl;
        let start = windows_start(shell, None, size, "", &[], &files, || Ok(Vec::new())).unwrap();
        assert_eq!(start.program, files.0);
        assert!(start.args.is_empty());
        assert_eq!(start.size, size);
        assert_eq!(start.flags.raw(), 0);
        assert!(xiu_pty::running::is_opaque(shell.profile().1));
    }

    #[test]
    #[cfg(windows)]
    fn desktop_ssh_uses_only_system_openssh_and_preserves_the_resolved_argv() {
        use xiu_pty::env;
        let size = Size::cells(75, 19);
        let files = Files(r"C:\OS\System32\OpenSSH\ssh.exe");
        let shell = WindowsShell::Ssh;
        let args = ["-C", "-p", "9771", "--", "dev@example.test"].map(String::from);
        assert!(matches!(
            windows_start(
                shell,
                Some(7),
                size,
                "",
                &args,
                &Files(r"D:\work\ssh.exe"),
                || Ok(Vec::new())
            ),
            Err(StartError::Io {
                kind: io::ErrorKind::NotFound,
                ..
            })
        ));
        set_address("where it answers");
        let start = windows_start(shell, Some(7), size, "", &args, &files, || {
            Ok(vec![
                (env::wide("USERPROFILE"), env::wide(r"D:\account")),
                (env::wide("SSH_ASKPASS"), env::wide("discard")),
                (env::wide("EDITOR"), env::wide("discard")),
                (env::wide("SSH_AUTH_SOCK"), env::wide(r"\\.\pipe\agent")),
            ])
        })
        .unwrap();
        assert_eq!(start.program, files.0);
        assert_eq!(start.args, args);
        assert_eq!(
            start.cwd.as_deref(),
            Some(std::path::Path::new(r"D:\account"))
        );
        assert_eq!(start.size, size);
        assert_eq!(start.flags.raw(), 0);
        let vars = env::parse_windows_block(&start.env);
        for gone in ["SSH_ASKPASS", "EDITOR", "WSLENV", "XIU_SOCKET", "XIU_TAB"] {
            assert_eq!(env::lookup(&vars, gone), None, "{gone}");
        }
        assert_eq!(
            env::lookup(&vars, "SSH_AUTH_SOCK").as_deref(),
            Some(r"\\.\pipe\agent")
        );
        assert_eq!(shell.profile().1, SSH);
        assert!(xiu_pty::running::is_opaque(shell.profile().1));
        // The way to its files is the same client with the same few variables, and only its data has pipes.
        assert!(!start.pipes);
        let account = || {
            Ok(vec![
                (env::wide("USERPROFILE"), env::wide(r"D:\account")),
                (env::wide("SSH_ASKPASS"), env::wide("discard")),
            ])
        };
        let shell = WindowsShell::Sftp;
        let start = windows_start(shell, Some(7), size, "", &args, &files, account).unwrap();
        assert_eq!((start.program.as_str(), start.pipes), (files.0, true));
        let vars = env::parse_windows_block(&start.env);
        for gone in ["SSH_ASKPASS", "XIU_SOCKET", "XIU_TAB"] {
            assert_eq!(env::lookup(&vars, gone), None, "{gone}");
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn wsl_never_substitutes_an_unrelated_login_shell() {
        assert!(matches!(
            WslStarter.start(None, Size::cells(75, 19), "", &[]),
            Err(StartError::Io {
                kind: io::ErrorKind::Unsupported,
                ..
            })
        ));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn login_spec_uses_the_accounts_shell_home_and_environment() {
        struct Account;
        impl xiu_pty::shell::Account for Account {
            fn passwd_shell(&self) -> Option<String> {
                Some("/bin/zsh".into())
            }
            fn passwd_home(&self) -> Option<String> {
                Some("/account".into())
            }
            fn var(&self, _: &str) -> Option<String> {
                None
            }
            fn is_executable(&self, path: &str) -> bool {
                path == "/bin/zsh"
            }
        }
        let size = Size::cells(75, 19);
        set_address("/run/where it answers");
        let (profile, start) = linux_start(LinuxShell::Login, Some(7), size, "", &[], || {
            (
                &Account,
                vec![
                    (b"XIU_TAB".to_vec(), b"old".to_vec()),
                    (b"SSH_AUTH_SOCK".to_vec(), b"/run/agent".to_vec()),
                ],
            )
        })
        .unwrap();
        assert_eq!(profile, "zsh");
        assert_eq!(start.program, "/bin/zsh");
        assert_eq!(start.arg0, "-zsh");
        assert!(start.args.is_empty());
        assert_eq!(start.cwd.as_deref(), Some(std::path::Path::new("/account")));
        assert_eq!(start.size, size);
        assert!(start.env.contains(&(
            b"TERM_PROGRAM_VERSION".to_vec(),
            xiu_command::VERSION.as_bytes().to_vec()
        )));
        for (name, value) in [
            ("XIU_TAB", "7"),
            ("XIU_SOCKET", "/run/where it answers"),
            ("SSH_AUTH_SOCK", "/run/agent"),
        ] {
            let pair = (name.as_bytes().to_vec(), value.as_bytes().to_vec());
            assert_eq!(start.env.iter().filter(|p| **p == pair).count(), 1);
            assert_eq!(start.env.iter().filter(|p| p.0 == pair.0).count(), 1);
        }
        // Neither a message nor a crash can show what a variable or an argument holds.
        let shown = format!("{start:?}");
        assert!(
            shown.contains("/bin/zsh") && !shown.contains("/run/"),
            "{shown}"
        );
        let folder = "/work & archives/$HOME";
        let (_, custom) = linux_start(LinuxShell::Login, None, size, folder, &[], || {
            (&Account, Vec::new())
        })
        .unwrap();
        assert_eq!(custom.cwd.as_deref(), Some(std::path::Path::new(folder)));
        assert_eq!(custom.program, start.program);
        assert_eq!(custom.arg0, start.arg0);
        assert!(custom.args.is_empty());
        let args = ["-l".into(), "a b & c".into()];
        let (_, custom) = linux_start(LinuxShell::Login, None, size, folder, &args, || {
            (&Account, Vec::new())
        })
        .unwrap();
        assert_eq!(custom.args, args);
        let shown = format!("{custom:?}");
        let counts = format!("args: 2, env: {},", custom.env.len());
        assert!(shown.contains(&counts), "{shown}");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_ssh_keeps_argv_and_only_the_agent_reference() {
        struct Account(bool);
        impl xiu_pty::shell::Account for Account {
            fn passwd_shell(&self) -> Option<String> {
                panic!("SSH must never resolve the login shell")
            }
            fn passwd_home(&self) -> Option<String> {
                Some("/account".into())
            }
            fn var(&self, name: &str) -> Option<String> {
                assert_eq!(name, "SSH_AUTH_SOCK");
                Some("/run/agent".into())
            }
            fn is_executable(&self, path: &str) -> bool {
                assert_eq!(path, "/usr/bin/ssh");
                self.0
            }
        }
        let size = Size::cells(75, 19);
        let args = ["-C", "-p", "9771", "--", "dev@example.test"].map(String::from);
        assert!(matches!(
            linux_start(LinuxShell::Ssh, None, size, "", &args, || (
                &Account(false),
                Vec::new()
            )),
            Err(StartError::Io {
                kind: io::ErrorKind::NotFound,
                ..
            })
        ));
        set_address("/run/where it answers");
        let (profile, start) = linux_start(LinuxShell::Ssh, Some(7), size, "", &args, || {
            (
                &Account(true),
                vec![
                    (b"SSH_AUTH_SOCK".to_vec(), b"/wrong".to_vec()),
                    (b"SSH_ASKPASS".to_vec(), b"discard".to_vec()),
                    (b"EDITOR".to_vec(), b"discard".to_vec()),
                ],
            )
        })
        .unwrap();
        assert_eq!(profile, SSH);
        assert!(xiu_pty::running::is_opaque(&profile));
        assert_eq!(start.program, "/usr/bin/ssh");
        assert_eq!(start.arg0, "ssh");
        assert_eq!(start.args, args);
        assert_eq!(start.size, size);
        assert_eq!(start.cwd.as_deref(), Some(std::path::Path::new("/account")));
        assert!(
            start
                .env
                .contains(&(b"SSH_AUTH_SOCK".to_vec(), b"/run/agent".to_vec()))
        );
        assert!(
            !start
                .env
                .iter()
                .any(|(k, v)| k.starts_with(b"XIU_") || v == b"discard" || v == b"/wrong")
        );
        // The way to its files is the same client with the same few variables, and only its data has pipes.
        assert!(!start.pipes);
        let (profile, files) = linux_start(LinuxShell::Sftp, Some(7), size, "", &args, || {
            let secret = (b"SSH_ASKPASS".to_vec(), b"discard".to_vec());
            (&Account(true), vec![secret])
        })
        .unwrap();
        assert_eq!((profile.as_str(), files.pipes), (SFTP, true));
        assert_eq!((&files.program, &files.env), (&start.program, &start.env));
    }
}
