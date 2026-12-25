//! What the child's environment holds, built without I/O so it is tested with a fake source:
//!
//! - a desktop tab ([`windows_tab_vars`], [`unix_tab_vars`]) gets the window's whole environment, as in any other
//!   terminal, but for the marks of the terminal that started Xiu, what a shell keeps for itself, and Xiu's own names;
//! - the OpenSSH client that Xiu starts gets a short list: terminal, locale, identity, search path and timezone
//!   settings;
//! - then added: `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=liminal-xiu`, its version, and the
//!   window's command address and the tab's id when there are any; in a desktop tab on Windows also their names in
//!   `WSLENV`, so that they reach a Linux shell;
//! - on Windows, written as `CreateProcessW` wants it with `CREATE_UNICODE_ENVIRONMENT`: `NAME=value` strings in
//!   UTF-16, sorted by name without regard to case, each name once, each string ended by a NUL and the block by a
//!   second one.
//!
//! The values are never logged: only their count is.

// Enumerate locale categories too, so a made-up LC_* name cannot smuggle
// credentials through. TERM and COLORTERM are always supplied by Xiu.
const COMMON: &[&str] = &[
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "PATH",
    "TZ",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LC_NUMERIC",
    "LC_TIME",
    "LC_COLLATE",
    "LC_MONETARY",
    "LC_MESSAGES",
    "LC_PAPER",
    "LC_NAME",
    "LC_ADDRESS",
    "LC_TELEPHONE",
    "LC_MEASUREMENT",
    "LC_IDENTIFICATION",
];

// Desktop ConPTY, PowerShell and wsl.exe need Windows system, executable
// search, profile and scratch directories. WSLENV can request arbitrary
// variable forwarding, so is deliberately absent (a desktop tab has it, see `wslenv`).
const WINDOWS_DESKTOP: &[&str] = &[
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "USERPROFILE",
    "USERNAME",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "TEMP",
    "TMP",
    "PSMODULEPATH",
];

// What a desktop tab does not take over from the window. Each of these speaks of the terminal, the shell or the
// service that started Xiu, and a program that believed it would be wrong in a tab. A user's own settings for another
// terminal (KITTY_CONFIG_DIRECTORY, TMUX_TMPDIR, ZELLIJ_CONFIG_DIR) are no such mark and stay.
const NOT_INHERITED: &[&str] = &[
    // Which terminal this is. Programs choose colours, pictures, links and key reports by them.
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "TERM_SESSION_ID",
    "TERM_FEATURES",
    "TERMINAL_EMULATOR",
    "LC_TERMINAL",
    "LC_TERMINAL_VERSION",
    "ITERM_PROFILE",
    "ITERM_SESSION_ID",
    "WT_SESSION",
    "WT_PROFILE_ID",
    "ANSICON",
    "ANSICON_DEF",
    "MSYSCON",
    "VTE_VERSION",
    "PTYXIS_PROFILE",
    "PTYXIS_VERSION",
    "TILIX_ID",
    "TERMINATOR_UUID",
    "TERMINATOR_DBUS_NAME",
    "TERMINATOR_DBUS_PATH",
    "GUAKE_TAB_UUID",
    "SHELL_SESSION_ID", // Konsole
    "TERMINOLOGY",
    "XTERM_VERSION",
    "XTERM_LOCALE",
    "XTERM_SHELL",
    "MLTERM",
    "KITTY_WINDOW_ID",
    "KITTY_PID",
    "KITTY_PUBLIC_KEY",
    "KITTY_LISTEN_ON",
    "KITTY_INSTALLATION_DIR",
    "KITTY_SHELL_INTEGRATION",
    "ALACRITTY_WINDOW_ID",
    "ALACRITTY_SOCKET",
    "ALACRITTY_LOG",
    "WEZTERM_PANE",
    "WEZTERM_UNIX_SOCKET",
    "WEZTERM_EXECUTABLE",
    "WEZTERM_EXECUTABLE_DIR",
    "GHOSTTY_RESOURCES_DIR",
    "GHOSTTY_BIN_DIR",
    "GHOSTTY_SHELL_FEATURES",
    "GHOSTTY_SURFACE_ID",
    "JEDITERM_SOURCE",
    "JEDITERM_SOURCE_ARGS",
    "VSCODE_INJECTION",
    "VSCODE_SHELL_INTEGRATION",
    "VSCODE_NONCE",
    // A multiplexer or an editor's terminal around the program.
    "TMUX",
    "TMUX_PANE",
    "STY",
    "ZELLIJ",
    "ZELLIJ_PANE_ID",
    "ZELLIJ_SESSION_NAME",
    "INSIDE_EMACS",
    "NVIM",
    "VIM_TERMINAL",
    // Another screen's description, colours, size, window and device.
    "TERMCAP",
    "COLORFGBG",
    "COLUMNS",
    "LINES",
    "WINDOWID",
    "GPG_TTY",
    "SSH_TTY",
    // One start of one program: used up, or meant for the window itself.
    "DESKTOP_STARTUP_ID",
    "XDG_ACTIVATION_TOKEN",
    "GIO_LAUNCHED_DESKTOP_FILE",
    "GIO_LAUNCHED_DESKTOP_FILE_PID",
    "WAYLAND_SOCKET",
    "INVOCATION_ID",
    "JOURNAL_STREAM",
    "LISTEN_FDS",
    "LISTEN_FDNAMES",
    "LISTEN_PID",
    "MAINPID",
    "MANAGERPID",
    "NOTIFY_SOCKET",
    "SYSTEMD_EXEC_PID",
    "WATCHDOG_PID",
    "WATCHDOG_USEC",
    // What a shell keeps for itself. The tab has its own folder and counts its own depth.
    "_",
    "OLDPWD",
    "PWD",
    "SHLVL",
];

// Whole families: Xiu's own names, and terminals that set many.
const NOT_INHERITED_PREFIXES: &[&str] =
    &["LIMINAL_", "XIU_", "KONSOLE_", "GNOME_TERMINAL_", "CONEMU"];

// Names a user may well have set, but which one of these programs has set when its own mark is there too.
const NOT_INHERITED_BESIDE: &[(&str, &[&str])] = &[
    ("TERMINFO", &["KITTY_WINDOW_ID", "GHOSTTY_RESOURCES_DIR"]),
    ("WINDOW", &["STY"]),
];

/// Whether a desktop tab takes `name` over from a window that has the names `has` knows.
fn inherited(name: &str, has: impl Fn(&str) -> bool) -> bool {
    !NOT_INHERITED.contains(&name)
        && !NOT_INHERITED_PREFIXES.iter().any(|p| name.starts_with(p))
        && !NOT_INHERITED_BESIDE
            .iter()
            .any(|(n, marks)| *n == name && marks.iter().any(|m| has(m)))
}

/// What Xiu adds of its own.
#[derive(Clone, Debug, Default)]
pub struct Additions {
    /// Xiu's version, for `TERM_PROGRAM_VERSION`.
    pub version: String,
    /// The window's command address (`XIU_SOCKET`, always absolute).
    pub socket: Option<String>,
    /// The tab's id (`XIU_TAB`: a number, never used twice in a window).
    pub tab: Option<String>,
}

/// A variable's name or value as Windows holds it: UTF-16 units, kept exactly end to end (a value may hold an
/// unpaired surrogate, which no `String` can carry). Names are folded only to be compared.
pub type Wide = Vec<u16>;

/// `text` as UTF-16 units.
pub fn wide(text: &str) -> Wide {
    text.encode_utf16().collect()
}

const EQUALS: u16 = b'=' as u16;

/// A name as the lists above write it.
fn listed(name: &[u16]) -> String {
    String::from_utf16_lossy(name).to_ascii_uppercase()
}

/// This process's whole environment, hidden names (`=C:`) included. For a desktop tab only.
#[cfg(windows)]
pub fn window_source() -> Vec<(Wide, Wide)> {
    use std::os::windows::ffi::OsStrExt;
    std::env::vars_os()
        .map(|(name, value)| (name.encode_wide().collect(), value.encode_wide().collect()))
        .collect()
}

/// The window's variables, with what changed in the account's own settings since the window started: `then` and `now`
/// are the account's environment at both times. So a tab finds a program that was installed meanwhile, and what nobody
/// changed stays as the window was started with it. `PSModulePath` is always the account's: each PowerShell writes its
/// own into its environment, and Windows PowerShell cannot load the modules of PowerShell 7.
pub fn refreshed(
    mut window: Vec<(Wide, Wide)>,
    then: &[(Wide, Wide)],
    now: &[(Wide, Wide)],
) -> Vec<(Wide, Wide)> {
    window.retain(|(name, held)| {
        if listed(name) == "PSMODULEPATH" {
            return false;
        }
        // Gone from the account's settings, unless the window was given another value.
        value(now, name).is_some() || value(then, name) != Some(held)
    });
    for (name, new) in now {
        if value(then, name) != Some(new) || listed(name) == "PSMODULEPATH" {
            set(&mut window, name, new.clone());
        }
    }
    window
}

/// Gives the variable `name` (without regard to case) this value, whether it was there or not.
fn set(vars: &mut Vec<(Wide, Wide)>, name: &[u16], new: Wide) {
    let key = fold_units(name);
    match vars.iter_mut().find(|(n, _)| fold_units(n) == key) {
        Some(slot) => slot.1 = new,
        None => vars.push((name.to_vec(), new)),
    }
}

/// The value of `name` (without regard to case), unit for unit.
fn value<'a>(vars: &'a [(Wide, Wide)], name: &[u16]) -> Option<&'a Wide> {
    let key = fold_units(name);
    vars.iter()
        .find(|(n, _)| fold_units(n) == key)
        .map(|(_, v)| v)
}

/// `WSLENV` as the user has it, and `ours` behind it: the names that `wsl.exe` hands on to Linux and back. An entry is
/// a name, or a name, `/` and flags. A name that is there already keeps the user's flags, and none stands twice.
/// Compared with case, since Linux makes two variables of two spellings.
fn wslenv(user: &[u16], ours: &[&str]) -> Wide {
    let name = |entry: &[u16]| -> Wide {
        let end = entry.iter().position(|&u| u == u16::from(b'/'));
        entry[..end.unwrap_or(entry.len())].to_vec()
    };
    let ours: Vec<Wide> = ours.iter().map(|n| wide(n)).collect();
    let mut entries: Vec<&[u16]> = Vec::new();
    for entry in user
        .split(|&u| u == u16::from(b':'))
        .chain(ours.iter().map(Vec::as_slice))
    {
        if !entry.is_empty() && !entries.iter().any(|e| name(e) == name(entry)) {
            entries.push(entry);
        }
    }
    entries.join(&u16::from(b':'))
}

/// A tab's variables on Windows: the whole `source` ([`window_source`], [`refreshed`]) but for what speaks of another
/// terminal.
pub fn windows_tab_vars(source: &[(Wide, Wide)], add: &Additions) -> Vec<(Wide, Wide)> {
    let present: Vec<String> = source.iter().map(|(n, _)| listed(n)).collect();
    let mut vars = windows_kept(source, add, |name| {
        inherited(name, |mark| present.iter().any(|n| n == mark))
    });
    let ours: Vec<&str> = [
        ("TERM_PROGRAM", true),
        ("TERM_PROGRAM_VERSION", true),
        ("COLORTERM", true),
        ("XIU_SOCKET", add.socket.is_some()),
        ("XIU_TAB", add.tab.is_some()),
    ]
    .into_iter()
    .filter_map(|(name, set)| set.then_some(name))
    .collect();
    let name = wide("WSLENV");
    let list = wslenv(value(&vars, &name).map_or(&[], Vec::as_slice), &ours);
    set(&mut vars, &name, list);
    sorted(vars)
}

/// The variables of the OpenSSH client that Xiu starts on Windows. It reads no settings and starts no program, and its
/// far end cannot reach this window, so it gets the short list and the user's agent. Only a pipe is one that it can
/// use: a Unix shell's agent has a socket's path.
pub fn windows_ssh_vars(source: &[(Wide, Wide)], add: &Additions) -> Vec<(Wide, Wide)> {
    let mut vars = windows_vars(source, add);
    let name = wide("SSH_AUTH_SOCK");
    if let Some(agent) = value(source, &name)
        && agent.starts_with(&wide(r"\\.\pipe\"))
    {
        set(&mut vars, &name, agent.clone());
    }
    sorted(vars)
}

/// In the order that `CreateProcessW` wants.
fn sorted(mut vars: Vec<(Wide, Wide)>) -> Vec<(Wide, Wide)> {
    vars.sort_by_cached_key(|(name, _)| fold_units(name));
    vars
}

/// Allowed variables, then Xiu's own values.
fn windows_vars(source: &[(Wide, Wide)], add: &Additions) -> Vec<(Wide, Wide)> {
    windows_kept(source, add, |name| {
        COMMON.contains(&name) || WINDOWS_DESKTOP.contains(&name)
    })
}

/// The variables of `source` whose upper-case name `keep` takes, then Xiu's own values.
fn windows_kept(
    source: &[(Wide, Wide)],
    add: &Additions,
    keep: impl Fn(&str) -> bool,
) -> Vec<(Wide, Wide)> {
    let mut vars: Vec<(Wide, Wide)> = Vec::new();
    let mut put = |name: &[u16], value: &[u16]| {
        if name.is_empty() || name[1..].contains(&EQUALS) || name.contains(&0) || value.contains(&0)
        {
            return;
        }
        let key = fold_units(name);
        match vars.iter_mut().find(|(n, _)| fold_units(n) == key) {
            Some(slot) => *slot = (name.to_vec(), value.to_vec()),
            None => vars.push((name.to_vec(), value.to_vec())),
        }
    };
    for (name, value) in source {
        if keep(&listed(name)) {
            put(name, value);
        }
    }
    put(&wide("TERM"), &wide("xterm-256color"));
    put(&wide("COLORTERM"), &wide("truecolor"));
    put(&wide("TERM_PROGRAM"), &wide("liminal-xiu"));
    put(&wide("TERM_PROGRAM_VERSION"), &wide(&add.version));
    if let Some(socket) = &add.socket {
        put(&wide("XIU_SOCKET"), &wide(socket));
    }
    if let Some(tab) = &add.tab {
        put(&wide("XIU_TAB"), &wide(tab));
    }
    sorted(vars)
}

/// The value of `name` among `vars` (without regard to case), as text; `None` when absent or not valid UTF-16.
pub fn lookup(vars: &[(Wide, Wide)], name: &str) -> Option<String> {
    String::from_utf16(value(vars, &wide(name))?).ok()
}

/// The block `CreateProcessW` takes with `CREATE_UNICODE_ENVIRONMENT`: each `NAME=value` in UTF-16 ended by a NUL,
/// and one more NUL at the end (two at the end of an empty block, as Windows asks).
pub fn windows_block(vars: &[(Wide, Wide)]) -> Vec<u16> {
    let mut block = Vec::new();
    for (name, value) in vars {
        block.extend_from_slice(name);
        block.push(EQUALS);
        block.extend_from_slice(value);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// A Unix variable's name or value: its bytes, kept exactly (a value need not be UTF-8).
pub type Bytes = Vec<u8>;

/// Whether any of the locale's variables names a locale (set and not empty).
fn has_locale(vars: &[(Bytes, Bytes)]) -> bool {
    ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .any(|n| vars.iter().any(|(k, v)| k == n.as_bytes() && !v.is_empty()))
}

/// This process's whole environment. For a desktop tab only.
#[cfg(unix)]
pub fn window_source() -> Vec<(Bytes, Bytes)> {
    use std::os::unix::ffi::OsStringExt;
    std::env::vars_os()
        .map(|(name, value)| (name.into_vec(), value.into_vec()))
        .collect()
}

/// A tab's variables on Unix: the whole `source` ([`window_source`]) but for what speaks of another terminal.
pub fn unix_tab_vars(source: &[(Bytes, Bytes)], add: &Additions) -> Vec<(Bytes, Bytes)> {
    unix_kept(source, add, |name| {
        inherited(&String::from_utf8_lossy(name), |mark| {
            source.iter().any(|(n, _)| n == mark.as_bytes())
        })
    })
}

/// Allowed variables, then Xiu's own values, each name once (case matters on Unix: a later one
/// replaces an earlier of the same name), then `LANG=C.UTF-8` only when none of `LC_ALL`, `LC_CTYPE` and `LANG` names
/// a locale, since Xiu speaks UTF-8 only. Names that are empty or hold `=` or a NUL, and values holding a NUL, are
/// dropped (no `execve` can carry them). The order of `source` is kept.
pub fn unix_vars(source: &[(Bytes, Bytes)], add: &Additions) -> Vec<(Bytes, Bytes)> {
    unix_kept(source, add, |name| {
        COMMON.iter().any(|allowed| name == allowed.as_bytes())
    })
}

/// The variables of `source` whose name `keep` takes, then what [`unix_vars`] tells.
fn unix_kept(
    source: &[(Bytes, Bytes)],
    add: &Additions,
    keep: impl Fn(&[u8]) -> bool,
) -> Vec<(Bytes, Bytes)> {
    let mut vars: Vec<(Bytes, Bytes)> = Vec::new();
    fn put(vars: &mut Vec<(Bytes, Bytes)>, name: &[u8], value: &[u8]) {
        if name.is_empty() || name.contains(&b'=') || name.contains(&0) || value.contains(&0) {
            return;
        }
        match vars.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = value.to_vec(),
            None => vars.push((name.to_vec(), value.to_vec())),
        }
    }
    for (name, value) in source {
        if keep(name) {
            put(&mut vars, name, value);
        }
    }
    put(&mut vars, b"TERM", b"xterm-256color");
    put(&mut vars, b"COLORTERM", b"truecolor");
    put(&mut vars, b"TERM_PROGRAM", b"liminal-xiu");
    put(&mut vars, b"TERM_PROGRAM_VERSION", add.version.as_bytes());
    if let Some(socket) = &add.socket {
        put(&mut vars, b"XIU_SOCKET", socket.as_bytes());
    }
    if let Some(tab) = &add.tab {
        put(&mut vars, b"XIU_TAB", tab.as_bytes());
    }
    if !has_locale(&vars) {
        put(&mut vars, b"LANG", b"C.UTF-8");
    }
    vars
}

/// Reads a block as `CreateEnvironmentBlock` returns it (the same form) back into pairs, unit for unit. Strings
/// without `=` past their first unit are skipped.
pub fn parse_windows_block(block: &[u16]) -> Vec<(Wide, Wide)> {
    block
        .split(|&u| u == 0)
        .take_while(|s| !s.is_empty())
        .filter_map(|s| {
            let at = s[1..].iter().position(|&u| u == EQUALS)? + 1;
            Some((s[..at].to_vec(), s[at + 1..].to_vec()))
        })
        .collect()
}

/// A name as Windows compares names: its UTF-16 units upper-cased one by one ("sorted alphabetically by name, case
/// insensitive, Unicode order, without regard to locale", CreateProcessW's page).
fn fold_units(name: &[u16]) -> Vec<u16> {
    name.iter().map(|&u| upcase_unit(u)).collect()
}

fn upcase_unit(u: u16) -> u16 {
    match char::from_u32(u32::from(u)) {
        Some(c) => {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(one), None) if (one as u32) <= 0xFFFF => one as u16,
                _ => u,
            }
        }
        None => u, // a surrogate: compared as it is
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(Wide, Wide)> {
        list.iter().map(|(n, v)| (wide(n), wide(v))).collect()
    }

    fn text(vars: &[(Wide, Wide)]) -> Vec<(String, String)> {
        vars.iter()
            .map(|(n, v)| (String::from_utf16_lossy(n), String::from_utf16_lossy(v)))
            .collect()
    }

    fn names(vars: &[(Wide, Wide)]) -> Vec<String> {
        text(vars).into_iter().map(|(n, _)| n).collect()
    }

    fn has(vars: &[(Wide, Wide)], name: &str, value: &str) -> bool {
        text(vars).contains(&(name.to_string(), value.to_string()))
    }

    fn add() -> Additions {
        Additions {
            version: "0.23.0".into(),
            socket: None,
            tab: None,
        }
    }

    fn unix(list: &[(&str, &str)]) -> Vec<(Bytes, Bytes)> {
        list.iter()
            .map(|(k, v)| (k.as_bytes().to_vec(), v.as_bytes().to_vec()))
            .collect()
    }

    fn get<'a>(vars: &'a [(Bytes, Bytes)], name: &str) -> Option<&'a [u8]> {
        vars.iter()
            .find(|(k, _)| k == name.as_bytes())
            .map(|(_, v)| v.as_slice())
    }

    #[test]
    fn only_allowlisted_settings_are_on_the_short_list() {
        let mut source = vec![
            ("SERVICE_TOKEN", "discard"),
            ("LIMINAL_PASSWORD", "discard"),
            ("FOO_KEY", "discard"),
            ("LIMINAL_OTHER", "discard"),
            ("LC_INVENTED", "discard"),
            ("LD_PRELOAD", "discard"),
            ("WSLENV", "discard"),
            ("XIU_SOCKET", "discard"),
            ("XIU_TAB", "discard"),
            ("SystemRoot", "system"),
            ("USERPROFILE", "profile"),
        ];
        let allowed = [
            "HOME",
            "USER",
            "LOGNAME",
            "SHELL",
            "PATH",
            "TZ",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "LC_NUMERIC",
            "LC_TIME",
            "LC_COLLATE",
            "LC_MONETARY",
            "LC_MESSAGES",
            "LC_PAPER",
            "LC_NAME",
            "LC_ADDRESS",
            "LC_TELEPHONE",
            "LC_MEASUREMENT",
            "LC_IDENTIFICATION",
        ];
        source.extend(allowed.map(|name| (name, "allowed")));
        let unix = unix_vars(&unix(&source), &add());
        assert_eq!(unix.len(), allowed.len() + 4);
        for name in allowed {
            assert_eq!(get(&unix, name), Some(&b"allowed"[..]));
        }
        let vars = windows_vars(&pairs(&source), &add());
        assert_eq!(vars.len(), allowed.len() + 4 + 2);
        assert_eq!(lookup(&vars, "SystemRoot").as_deref(), Some("system"));
        assert_eq!(lookup(&vars, "USERPROFILE").as_deref(), Some("profile"));
        assert!(text(&vars).iter().all(|(_, v)| v != "discard"));
    }

    /// A variable of every kind a window can have, and whether a desktop tab gets it.
    const WINDOW: &[(&str, bool)] = &[
        // the desktop, the account's settings and secrets, and what the user has set
        ("DISPLAY", true),
        ("WAYLAND_DISPLAY", true),
        ("XDG_RUNTIME_DIR", true),
        ("XDG_SESSION_TYPE", true),
        ("DBUS_SESSION_BUS_ADDRESS", true),
        ("SSH_AUTH_SOCK", true),
        ("COMPUTERNAME", true),
        ("PROCESSOR_ARCHITECTURE", true),
        ("EDITOR", true),
        ("JAVA_HOME", true),
        ("LD_LIBRARY_PATH", true),
        ("SERVICE_API_KEY", true),
        ("LC_INVENTED", true),
        ("TERMINFO", true),
        ("WINDOW", true),
        ("NO_COLOR", true),
        // the user's settings for other terminals, which are no marks
        ("KITTY_CONFIG_DIRECTORY", true),
        ("TMUX_TMPDIR", true),
        ("ZELLIJ_CONFIG_DIR", true),
        ("WEZTERM_CONFIG_FILE", true),
        ("GHOSTTY_LOG", true),
        ("VSCODE_PORTABLE", true),
        ("TERMINAL", true),
        // families
        ("LIMINAL_OTHER", false),
        ("LIMINAL_XIU_STATE", false),
        ("XIU_SOCKET", false),
        ("XIU_TAB", false),
        ("XIU_PERF", false),
        ("KONSOLE_VERSION", false),
        ("KONSOLE_DBUS_SESSION", false),
        ("GNOME_TERMINAL_SCREEN", false),
        ("CONEMUANSI", false),
    ];

    /// Every single name that must not reach a tab, written out: one lost from the list fails here.
    const MARKS: &str = "\
        TERM_PROGRAM TERM_PROGRAM_VERSION TERM_SESSION_ID TERM_FEATURES TERMINAL_EMULATOR LC_TERMINAL \
        LC_TERMINAL_VERSION ITERM_PROFILE ITERM_SESSION_ID WT_SESSION WT_PROFILE_ID ANSICON ANSICON_DEF MSYSCON \
        VTE_VERSION PTYXIS_PROFILE PTYXIS_VERSION TILIX_ID TERMINATOR_UUID TERMINATOR_DBUS_NAME \
        TERMINATOR_DBUS_PATH GUAKE_TAB_UUID SHELL_SESSION_ID TERMINOLOGY XTERM_VERSION XTERM_LOCALE XTERM_SHELL \
        MLTERM KITTY_WINDOW_ID KITTY_PID KITTY_PUBLIC_KEY KITTY_LISTEN_ON KITTY_INSTALLATION_DIR \
        KITTY_SHELL_INTEGRATION ALACRITTY_WINDOW_ID ALACRITTY_SOCKET ALACRITTY_LOG WEZTERM_PANE \
        WEZTERM_UNIX_SOCKET WEZTERM_EXECUTABLE WEZTERM_EXECUTABLE_DIR GHOSTTY_RESOURCES_DIR GHOSTTY_BIN_DIR \
        GHOSTTY_SHELL_FEATURES GHOSTTY_SURFACE_ID JEDITERM_SOURCE JEDITERM_SOURCE_ARGS VSCODE_INJECTION \
        VSCODE_SHELL_INTEGRATION VSCODE_NONCE TMUX TMUX_PANE STY ZELLIJ ZELLIJ_PANE_ID ZELLIJ_SESSION_NAME \
        INSIDE_EMACS NVIM VIM_TERMINAL TERMCAP COLORFGBG COLUMNS LINES WINDOWID GPG_TTY SSH_TTY \
        DESKTOP_STARTUP_ID XDG_ACTIVATION_TOKEN GIO_LAUNCHED_DESKTOP_FILE GIO_LAUNCHED_DESKTOP_FILE_PID \
        WAYLAND_SOCKET INVOCATION_ID JOURNAL_STREAM LISTEN_FDS LISTEN_FDNAMES LISTEN_PID MAINPID MANAGERPID \
        NOTIFY_SOCKET SYSTEMD_EXEC_PID WATCHDOG_PID WATCHDOG_USEC _ OLDPWD PWD SHLVL";

    fn window(value: &'static str) -> Vec<(&'static str, &'static str)> {
        WINDOW.iter().map(|(name, _)| (*name, value)).collect()
    }

    fn full() -> Additions {
        Additions {
            version: "0.23.0".into(),
            socket: Some("address".into()),
            tab: Some("7".into()),
        }
    }

    #[test]
    fn a_desktop_tab_has_the_window_s_environment() {
        let source = window("held");
        for (name, stays) in WINDOW {
            let tab = unix_tab_vars(&unix(&source), &add());
            assert_eq!(get(&tab, name).is_some(), *stays, "{name}");
            let tab = windows_tab_vars(&pairs(&source), &add());
            assert_eq!(lookup(&tab, name).is_some(), *stays, "{name}");
        }
    }

    #[test]
    fn no_mark_of_the_terminal_that_started_xiu_reaches_a_desktop_tab() {
        assert_eq!(MARKS.split_whitespace().count(), NOT_INHERITED.len());
        for name in MARKS.split_whitespace() {
            let source = [(name, "stale")];
            let tab = unix_tab_vars(&unix(&source), &full());
            assert!(tab.iter().all(|(_, v)| v != b"stale"), "{name}");
            // Windows compares names without case
            let lower = name.to_ascii_lowercase();
            let tab = windows_tab_vars(&pairs(&[(&lower, "stale")]), &full());
            assert!(text(&tab).iter().all(|(_, v)| v != "stale"), "{name}");
        }
        // Unix does not
        let tab = unix_tab_vars(&unix(&[("tmux", "mine")]), &add());
        assert_eq!(get(&tab, "tmux"), Some(&b"mine"[..]));
    }

    #[test]
    fn a_name_that_users_set_too_goes_only_beside_the_mark_of_its_terminal() {
        for (name, mark) in [
            ("TERMINFO", "KITTY_WINDOW_ID"),
            ("TERMINFO", "GHOSTTY_RESOURCES_DIR"),
            ("WINDOW", "STY"),
        ] {
            for (beside, stays) in [(mark, false), ("OTHER", true)] {
                let source = [(name, "x"), (beside, "1")];
                let tab = unix_tab_vars(&unix(&source), &add());
                assert_eq!(get(&tab, name).is_some(), stays, "{name} beside {beside}");
                let tab = windows_tab_vars(&pairs(&source), &add());
                assert_eq!(lookup(&tab, name).is_some(), stays, "{name} by {beside}");
            }
        }
    }

    #[test]
    fn a_desktop_tab_gets_xius_values_and_every_name_once() {
        let source = [
            ("TERM", "xterm-kitty"),
            ("COLORTERM", "no"),
            ("TERM_PROGRAM", "other"),
            ("XIU_SOCKET", "outer"),
            ("XIU_TAB", "outer"),
        ];
        let want = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "liminal-xiu"),
            ("TERM_PROGRAM_VERSION", "0.23.0"),
            ("XIU_SOCKET", "address"),
            ("XIU_TAB", "7"),
        ];
        let tab = unix_tab_vars(&unix(&source), &full());
        for (name, value) in want {
            assert_eq!(get(&tab, name), Some(value.as_bytes()));
        }
        assert_eq!(get(&tab, "LANG"), Some(&b"C.UTF-8"[..]));
        assert_eq!(tab.len(), want.len() + 1);
        let tab = windows_tab_vars(&pairs(&source), &full());
        for (name, value) in want {
            assert!(has(&tab, name, value), "{name}");
        }
        assert_eq!(tab.len(), want.len() + 1, "and WSLENV");
        // not UTF-8, and still the user's
        let odd = [(vec![b'N', 0xff], vec![0xfe])];
        let tab = unix_tab_vars(&odd, &add());
        assert!(tab.contains(&odd[0]));
    }

    #[test]
    fn a_desktop_block_keeps_hidden_names_and_values_no_text_can_hold() {
        let mut source = pairs(&[("=C:", "C:\\work"), ("=ExitCode", "0"), ("zeta", "a=b")]);
        source.push((wide("ODD"), vec![0xD800, 0x41]));
        let tab = windows_tab_vars(&source, &add());
        for pair in &source {
            assert!(tab.contains(pair));
        }
        assert_eq!(tab, sorted(tab.clone()), "Windows wants the block sorted");
        assert_eq!(names(&tab)[..2], ["=C:", "=ExitCode"]);
        assert_eq!(parse_windows_block(&windows_block(&tab)), tab);
        let tab = windows_tab_vars(&pairs(&[("path", "a"), ("PATH", "b")]), &add());
        assert_eq!(lookup(&tab, "Path").as_deref(), Some("b"));
        assert_eq!(names(&tab).iter().filter(|n| *n == "path").count(), 0);
    }

    #[test]
    fn wslenv_is_the_users_with_xius_names_behind_it_and_nothing_twice() {
        let of = |source: &[(&str, &str)], add: &Additions| {
            let tab = windows_tab_vars(&pairs(source), add);
            assert_eq!(names(&tab).iter().filter(|n| *n == "WSLENV").count(), 1);
            lookup(&tab, "WSLENV").unwrap()
        };
        let ours = "TERM_PROGRAM:TERM_PROGRAM_VERSION:COLORTERM";
        assert_eq!(of(&[], &add()), ours);
        assert_eq!(of(&[], &full()), format!("{ours}:XIU_SOCKET:XIU_TAB"));
        // the user's own come first and keep their flags, also for a name of ours
        assert_eq!(
            of(
                &[("WSLENV", "GOPATH/l:TERM_PROGRAM/u::Work/p:GOPATH/l:work:")],
                &add()
            ),
            "GOPATH/l:TERM_PROGRAM/u:Work/p:work:TERM_PROGRAM_VERSION:COLORTERM"
        );
        // a window started from a tab
        assert_eq!(of(&[("WSLENV", ours)], &add()), ours);
        // units that are no text stay
        let source = [(wide("WSLENV"), vec![0xD800])];
        let tab = windows_tab_vars(&source, &add());
        let (_, value) = tab.iter().find(|(n, _)| n == &wide("WSLENV")).unwrap();
        assert_eq!(value[..2], [0xD800, u16::from(b':')]);
    }

    #[test]
    fn the_ssh_client_gets_the_short_list_and_an_agent_it_can_use() {
        let pipe = r"\\.\pipe\agent";
        for (agent, given) in [(pipe, true), ("/tmp/agent", false), ("", false)] {
            let source = pairs(&[
                ("path", "p"),
                ("ssh_auth_sock", agent),
                ("SSH_ASKPASS", "x"),
                ("EDITOR", "x"),
                ("WSLENV", "x"),
            ]);
            let vars = windows_ssh_vars(&source, &add());
            assert_eq!(has(&vars, "SSH_AUTH_SOCK", pipe), given, "{agent}");
            assert_eq!(vars.len(), 5 + usize::from(given));
            assert!(!text(&vars).iter().any(|(_, v)| v == "x"));
            assert_eq!(vars, sorted(vars.clone()));
        }
    }

    #[test]
    fn a_later_tab_sees_what_changed_in_the_accounts_settings_and_only_that() {
        let then = pairs(&[
            ("Path", "old"),
            ("KEPT", "account"),
            ("UNSET", "account"),
            ("GONE", "account"),
            ("GONE_BUT_GIVEN", "account"),
            ("PSModulePath", "account"),
        ]);
        let window = pairs(&[
            ("PATH", "old"),
            ("Kept", "given"),
            ("GONE", "account"),
            ("GONE_BUT_GIVEN", "given"),
            ("ONLY_HERE", "given"),
            ("PSMODULEPATH", "of PowerShell 7"),
        ]);
        let same = refreshed(window.clone(), &then, &then);
        assert_eq!(lookup(&same, "Path").as_deref(), Some("old"));
        assert_eq!(lookup(&same, "KEPT").as_deref(), Some("given"));
        assert_eq!(lookup(&same, "UNSET"), None);
        assert_eq!(lookup(&same, "GONE").as_deref(), Some("account"));
        assert_eq!(lookup(&same, "ONLY_HERE").as_deref(), Some("given"));
        assert_eq!(lookup(&same, "PSModulePath").as_deref(), Some("account"));
        assert_eq!(same.len(), window.len());

        let now = pairs(&[
            ("PATH", "new"),
            ("KEPT", "account"),
            ("UNSET", "account"),
            ("ADDED", "account"),
        ]);
        let later = refreshed(window, &then, &now);
        assert_eq!(
            text(&later),
            [
                ("PATH", "new"),
                ("Kept", "given"),
                ("GONE_BUT_GIVEN", "given"),
                ("ONLY_HERE", "given"),
                ("ADDED", "account"),
            ]
            .map(|(n, v)| (n.to_string(), v.to_string()))
        );
    }

    #[test]
    fn linux_children_get_xius_own_environment_without_other_terminals_marks() {
        let mut src = unix(&[
            ("PATH", "/usr/bin"),
            ("TERM", "dumb"),
            ("TMUX", "/tmp/t"),
            ("KITTY_WINDOW_ID", "3"),
            ("XIU_SOCKET", "/run/outer"),
            ("COLUMNS", "80"),
            ("LC_ALL", "de_DE.UTF-8"),
        ]);
        src.push((b"HOME".to_vec(), vec![0xff, 0xfe]));
        let vars = unix_vars(&src, &add());
        assert_eq!(get(&vars, "PATH"), Some(&b"/usr/bin"[..]));
        assert_eq!(get(&vars, "TERM"), Some(&b"xterm-256color"[..]));
        assert_eq!(get(&vars, "COLORTERM"), Some(&b"truecolor"[..]));
        assert_eq!(get(&vars, "TERM_PROGRAM"), Some(&b"liminal-xiu"[..]));
        for gone in ["TMUX", "KITTY_WINDOW_ID", "XIU_SOCKET", "COLUMNS"] {
            assert_eq!(get(&vars, gone), None, "{gone}");
        }
        // a value that is not UTF-8 reaches the child unchanged
        assert_eq!(get(&vars, "HOME"), Some(&[0xff, 0xfe][..]));
        // a locale is set: no LANG added
        assert_eq!(get(&vars, "LANG"), None);
        assert_eq!(vars.iter().filter(|(k, _)| k == b"TERM").count(), 1);
    }

    #[test]
    fn lang_is_c_utf8_only_when_no_locale_is_named() {
        let vars = unix_vars(&unix(&[("PATH", "/bin")]), &add());
        assert_eq!(get(&vars, "LANG"), Some(&b"C.UTF-8"[..]));
        for set in ["LC_ALL", "LC_CTYPE", "LANG"] {
            let vars = unix_vars(&unix(&[(set, "en_US.UTF-8")]), &add());
            assert_eq!(get(&vars, "LANG").is_some(), set == "LANG", "{set}");
        }
        // an empty one names no locale
        let vars = unix_vars(&unix(&[("LC_ALL", "")]), &add());
        assert_eq!(get(&vars, "LANG"), Some(&b"C.UTF-8"[..]));
        // names Unix cannot carry are dropped; case matters
        let vars = unix_vars(&unix(&[("A=B", "x"), ("", "y"), ("term", "z")]), &add());
        assert_eq!(get(&vars, "term"), None);
        assert!(
            vars.iter()
                .all(|(k, _)| !k.is_empty() && !k.contains(&b'='))
        );
    }

    #[test]
    fn other_terminals_marks_and_an_outer_xius_address_are_removed() {
        let source = pairs(&[
            ("Path", "C:\\Windows"),
            ("WT_SESSION", "x"),
            ("wt_profile_id", "x"),
            ("TERM_PROGRAM_VERSION", "9"),
            ("KITTY_WINDOW_ID", "1"),
            ("ALACRITTY_LOG", "x"),
            ("WEZTERM_PANE", "1"),
            ("TMUX", "x"),
            ("TMUX_PANE", "%1"),
            ("STY", "x"),
            ("COLUMNS", "80"),
            ("LINES", "24"),
            ("VTE_VERSION", "7"),
            ("DESKTOP_STARTUP_ID", "x"),
            ("XDG_ACTIVATION_TOKEN", "x"),
            ("XIU_SOCKET", "\\\\.\\pipe\\outer"),
            ("XIU_TAB", "outer"),
            ("TERMINAL_EMULATOR", "unlisted"),
        ]);
        let vars = windows_vars(&source, &add());
        assert_eq!(
            names(&vars),
            [
                "COLORTERM",
                "Path",
                "TERM",
                "TERM_PROGRAM",
                "TERM_PROGRAM_VERSION"
            ]
        );
        assert!(!text(&vars).iter().any(|(_, v)| v.contains("outer")));
        assert!(has(&vars, "TERM_PROGRAM_VERSION", "0.23.0"));
    }

    #[test]
    fn xius_own_values_win_and_each_name_is_kept_once_without_regard_to_case() {
        let source = pairs(&[
            ("term", "dumb"),
            ("ColorTerm", "no"),
            ("path", "a"),
            ("PATH", "b"),
        ]);
        let vars = windows_vars(&source, &add());
        assert!(has(&vars, "TERM", "xterm-256color"));
        assert!(has(&vars, "COLORTERM", "truecolor"));
        let paths: Vec<_> = text(&vars)
            .into_iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("path"))
            .collect();
        assert_eq!(paths, [("PATH".to_string(), "b".to_string())]);
        assert_eq!(lookup(&vars, "Path").as_deref(), Some("b"));
        assert_eq!(lookup(&vars, "nothing"), None);
    }

    #[test]
    fn the_block_is_sorted_without_regard_to_case_and_omits_drive_folders() {
        let source = pairs(&[
            ("home", "1"),
            ("LANG", "2"),
            ("=C:", "C:\\x"),
            ("user", "3"),
            ("TZ", "4"),
        ]);
        let vars = windows_vars(&source, &add());
        let names = names(&vars);
        assert_eq!(names[..3], ["COLORTERM", "home", "LANG"]);
        assert_eq!(names[names.len() - 2..], ["TZ", "user"]);
    }

    #[test]
    fn the_new_address_and_tab_are_added_when_given() {
        let a = Additions {
            version: "0.23.0".into(),
            socket: Some("\\\\.\\pipe\\xiu-1".into()),
            tab: Some("00ff".into()),
        };
        let vars = windows_vars(&pairs(&[("XIU_SOCKET", "old")]), &a);
        assert!(has(&vars, "XIU_SOCKET", "\\\\.\\pipe\\xiu-1"));
        assert!(has(&vars, "XIU_TAB", "00ff"));
    }

    #[test]
    fn a_block_is_utf16_with_a_nul_after_each_string_and_two_at_the_end() {
        let block = windows_block(&pairs(&[("A", "é"), ("B", "")]));
        let want: Vec<u16> = "A=é\0B=\0\0".encode_utf16().collect();
        assert_eq!(block, want);
        assert_eq!(windows_block(&[]), [0, 0]);
        assert_eq!(parse_windows_block(&block), pairs(&[("A", "é"), ("B", "")]));
    }

    #[test]
    fn names_a_block_cannot_carry_are_dropped() {
        let source = pairs(&[("", "x"), ("A=B", "x"), ("N", "a\0b"), ("é=", "x")]);
        let vars = windows_vars(&source, &add());
        assert!(
            !text(&vars)
                .iter()
                .any(|(_, v)| v == "x" || v.contains('\0'))
        );
    }

    #[test]
    fn a_block_read_back_keeps_drive_folders_and_values_holding_equals() {
        let block: Vec<u16> = "=C:=C:\\w\0K=a=b\0\0".encode_utf16().collect();
        assert_eq!(
            parse_windows_block(&block),
            pairs(&[("=C:", "C:\\w"), ("K", "a=b")])
        );
    }

    /// Windows' UTF-16 may hold an unpaired surrogate; the child gets the value unchanged, never U+FFFD.
    #[test]
    fn a_value_with_an_unpaired_surrogate_reaches_the_child_unchanged() {
        let mut block = wide("HOME=x");
        block.push(0xD800);
        block.extend([0, 0]);
        let vars = parse_windows_block(&block);
        assert_eq!(windows_block(&vars), block);
        let child = windows_vars(&vars, &add());
        let a = child.iter().find(|(n, _)| n == &wide("HOME")).unwrap();
        assert_eq!(a.1, [u16::from(b'x'), 0xD800]);
        assert_eq!(
            lookup(&child, "HOME"),
            None,
            "not text, so not looked up as text"
        );
    }
}
