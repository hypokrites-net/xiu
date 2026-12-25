//! A Windows profile's program, resolved to its full path before anything starts:
//!
//! - `cmd.exe` (`%ComSpec%` when it names one in the system folder), Windows PowerShell, `wsl.exe` and OpenSSH's
//!   `ssh.exe` from the system folder (`GetSystemDirectoryW`, not an environment variable a parent could set);
//! - `pwsh.exe` from the Program Files folder Windows names (`SHGetKnownFolderPath`, not `%ProgramFiles%`, which a
//!   parent could set) `\PowerShell\7`, else from an absolute entry of the PATH the child itself will get (your
//!   account's current environment, not Xiu's own);
//! - never from Xiu's own folder (`~/.cargo/bin`, which your programs can write) or the current folder.
//!
//! The decisions are pure: [`Probe`] says what the system holds, a fake in the tests.

/// The profiles Xiu knows on Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Cmd,
    WindowsPowerShell,
    Pwsh,
    Wsl,
    Ssh,
}

impl Profile {
    /// Every profile, in the order `xiu profile list` will show them.
    pub const ALL: [Profile; 5] = [
        Profile::WindowsPowerShell,
        Profile::Cmd,
        Profile::Pwsh,
        Profile::Wsl,
        Profile::Ssh,
    ];

    /// The profile's name, as a script or a hello names it.
    pub fn name(self) -> &'static str {
        match self {
            Profile::Cmd => "cmd",
            Profile::WindowsPowerShell => "powershell",
            Profile::Pwsh => "pwsh",
            Profile::Wsl => "wsl",
            Profile::Ssh => "ssh",
        }
    }

    /// The profile named `name`, if any.
    pub fn named(name: &str) -> Option<Profile> {
        Profile::ALL.into_iter().find(|p| p.name() == name)
    }

    /// Whether the tab carries a session somewhere else, so Xiu cannot see what runs there: asked before it
    /// closes, always.
    pub fn opaque(self) -> bool {
        matches!(self, Profile::Wsl | Profile::Ssh)
    }
}

/// What the system holds, as the resolution needs it.
pub trait Probe {
    /// The system folder (`GetSystemDirectoryW`), e.g. `C:\Windows\System32`.
    fn system_dir(&self) -> Option<String>;
    /// A variable of the environment the child will get (on Windows your account's current one, built fresh), never
    /// Xiu's own process's: `ComSpec` and `PATH`.
    fn var(&self, name: &str) -> Option<String>;
    /// The Program Files folder as Windows names it (`FOLDERID_ProgramFiles`).
    fn program_files(&self) -> Option<String>;
    /// Whether `path` names a file.
    fn is_file(&self, path: &str) -> bool;
    /// The folder of Xiu's own executable.
    fn own_dir(&self) -> Option<String>;
    /// The current folder.
    fn current_dir(&self) -> Option<String>;
}

/// Why a profile's program was not found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotFound {
    /// The system folder could not be read.
    NoSystemDir,
    /// The program is not on this system; the text names where it was looked for.
    Missing(String),
}

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotFound::NoSystemDir => write!(f, "the system folder could not be read"),
            NotFound::Missing(where_) => write!(f, "not found ({where_})"),
        }
    }
}

/// The full path of `profile`'s program on this system.
pub fn program(profile: Profile, probe: &dyn Probe) -> Result<String, NotFound> {
    let system = probe.system_dir().ok_or(NotFound::NoSystemDir)?;
    let system = system.trim_end_matches('\\').to_string();
    let in_system = |rest: &str| -> Result<String, NotFound> {
        let path = format!("{system}\\{rest}");
        if probe.is_file(&path) {
            Ok(path)
        } else {
            Err(NotFound::Missing(path))
        }
    };
    match profile {
        Profile::Cmd => {
            if let Some(comspec) = probe.var("ComSpec") {
                let comspec = comspec.trim().to_string();
                if parent(&comspec).is_some_and(|p| same_path(p, &system))
                    && file_name(&comspec).eq_ignore_ascii_case("cmd.exe")
                    && probe.is_file(&comspec)
                {
                    return Ok(comspec);
                }
            }
            in_system("cmd.exe")
        }
        Profile::WindowsPowerShell => in_system("WindowsPowerShell\\v1.0\\powershell.exe"),
        Profile::Wsl => in_system("wsl.exe"),
        Profile::Ssh => in_system("OpenSSH\\ssh.exe"),
        Profile::Pwsh => pwsh(probe),
    }
}

fn pwsh(probe: &dyn Probe) -> Result<String, NotFound> {
    let mut looked = Vec::new();
    let own = probe.own_dir();
    let current = probe.current_dir();
    let mine = |dir: &str| {
        own.as_deref().is_some_and(|o| same_path(o, dir))
            || current.as_deref().is_some_and(|c| same_path(c, dir))
    };
    if let Some(files) = probe.program_files() {
        let dir = format!("{}\\PowerShell\\7", files.trim_end_matches('\\'));
        let path = format!("{dir}\\pwsh.exe");
        if is_absolute(&path) && !mine(&dir) && probe.is_file(&path) {
            return Ok(path);
        }
        looked.push(path);
    }
    for entry in probe.var("PATH").unwrap_or_default().split(';') {
        let entry = entry.trim().trim_matches('"').trim_end_matches('\\');
        if !is_absolute(entry) || mine(entry) {
            continue;
        }
        let path = format!("{entry}\\pwsh.exe");
        if probe.is_file(&path) {
            return Ok(path);
        }
    }
    looked.push("absolute PATH entries".into());
    Err(NotFound::Missing(looked.join(", ")))
}

/// Whether Windows would drop the end of `path`, or read a part of it as a stream: the file is then not the one its
/// name shows, and a batch file would not be known as one.
fn strange(path: &str) -> bool {
    path.ends_with(['.', ' ']) || path.get(2..).is_none_or(|rest| rest.contains(':'))
}

/// What Windows starts without a program that opens it, in PATHEXT's own order. Scripts of other kinds are no
/// programs.
const RUNS: [&str; 4] = [".com", ".exe", ".bat", ".cmd"];

fn has_ending(path: &str, ending: &str) -> bool {
    path.len() >= ending.len()
        && path.is_char_boundary(path.len() - ending.len())
        && path[path.len() - ending.len()..].eq_ignore_ascii_case(ending)
}

/// Whether `cmd.exe` runs this file.
pub fn is_batch(path: &str) -> bool {
    has_ending(path, ".bat") || has_ending(path, ".cmd")
}

/// The file that a profile's own `program` names on Windows: a full path, or a plain name from the first folder of
/// `path` that has it. The ending may be left out. Never the current folder, nor a relative entry or program. An
/// entry is the user's own word, so Xiu's own folder counts here, unlike for [`program`].
pub fn windows_program(
    program: &str,
    path: &str,
    is_file: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let find = |file: String| {
        if strange(&file) {
            None
        } else if RUNS.iter().any(|e| has_ending(&file, e)) {
            is_file(&file).then_some(file)
        } else {
            RUNS.iter()
                .map(|ending| format!("{file}{ending}"))
                .find(|f| is_file(f))
        }
    };
    if is_absolute(program) {
        return find(program.into());
    }
    if program.is_empty() || program.contains(['\\', '/', ':']) {
        return None;
    }
    path.split(';')
        .map(|entry| entry.trim().trim_matches('"').trim_end_matches('\\'))
        .filter(|entry| is_absolute(&format!("{entry}\\")))
        .find_map(|entry| find(format!("{entry}\\{program}")))
}

/// As [`windows_program`], on Linux: `path` is PATH as it is, and `runs` whether this account may execute a file.
pub fn unix_program(program: &str, path: &[u8], runs: &dyn Fn(&str) -> bool) -> Option<String> {
    if program.starts_with('/') {
        return runs(program).then(|| program.into());
    }
    if program.is_empty() || program.contains('/') {
        return None;
    }
    path.split(|b| *b == b':')
        .filter_map(|entry| std::str::from_utf8(entry).ok())
        .filter(|entry| entry.starts_with('/'))
        .map(|entry| format!("{}/{program}", entry.trim_end_matches('/')))
        .find(|file| runs(file))
}

/// Whether `path` is absolute: a drive's root (`C:\...`) or a UNC path (`\\server\share`). `C:x` and `\x` are not.
pub fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || path.starts_with("\\\\")
}

fn parent(path: &str) -> Option<&str> {
    path.rfind(['\\', '/']).map(|i| &path[..i])
}

fn file_name(path: &str) -> &str {
    path.rfind(['\\', '/']).map_or(path, |i| &path[i + 1..])
}

/// Two folders compared as Windows compares names: without regard to case, `/` as `\`, a final `\` ignored.
fn same_path(a: &str, b: &str) -> bool {
    let norm = |p: &str| p.replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct Fake {
        system: Option<String>,
        vars: HashMap<String, String>,
        program_files: Option<String>,
        files: HashSet<String>,
        own: Option<String>,
        current: Option<String>,
    }

    impl Probe for Fake {
        fn system_dir(&self) -> Option<String> {
            self.system.clone()
        }
        fn var(&self, name: &str) -> Option<String> {
            self.vars.get(name).cloned()
        }
        fn program_files(&self) -> Option<String> {
            self.program_files.clone()
        }
        fn is_file(&self, path: &str) -> bool {
            self.files.contains(&path.to_lowercase())
        }
        fn own_dir(&self) -> Option<String> {
            self.own.clone()
        }
        fn current_dir(&self) -> Option<String> {
            self.current.clone()
        }
    }

    fn windows() -> Fake {
        let mut f = Fake {
            system: Some(r"C:\Windows\system32".into()),
            own: Some(r"C:\Users\u\.cargo\bin".into()),
            current: Some(r"C:\Users\u\work".into()),
            ..Fake::default()
        };
        for p in [
            r"C:\Windows\system32\cmd.exe",
            r"C:\Windows\system32\WindowsPowerShell\v1.0\powershell.exe",
            r"C:\Windows\system32\wsl.exe",
            r"C:\Windows\system32\OpenSSH\ssh.exe",
            // planted where Xiu must never look
            r"C:\Users\u\.cargo\bin\pwsh.exe",
            r"C:\Users\u\work\pwsh.exe",
            r"C:\Users\u\.cargo\bin\cmd.exe",
        ] {
            f.files.insert(p.to_lowercase());
        }
        f
    }

    #[test]
    fn the_system_programs_come_from_the_system_folder() {
        let f = windows();
        let get = |p| program(p, &f).unwrap();
        assert_eq!(get(Profile::Cmd), r"C:\Windows\system32\cmd.exe");
        assert_eq!(
            get(Profile::WindowsPowerShell),
            r"C:\Windows\system32\WindowsPowerShell\v1.0\powershell.exe"
        );
        assert_eq!(get(Profile::Wsl), r"C:\Windows\system32\wsl.exe");
        assert_eq!(get(Profile::Ssh), r"C:\Windows\system32\OpenSSH\ssh.exe");
    }

    #[test]
    fn comspec_is_taken_only_when_it_names_cmd_in_the_system_folder() {
        let mut f = windows();
        f.vars
            .insert("ComSpec".into(), r"C:\WINDOWS\System32\CMD.EXE".into());
        f.files.insert(r"c:\windows\system32\cmd.exe".into());
        assert_eq!(
            program(Profile::Cmd, &f).unwrap(),
            r"C:\WINDOWS\System32\CMD.EXE"
        );
        f.vars
            .insert("ComSpec".into(), r"C:\Users\u\.cargo\bin\cmd.exe".into());
        assert_eq!(
            program(Profile::Cmd, &f).unwrap(),
            r"C:\Windows\system32\cmd.exe"
        );
        f.vars
            .insert("ComSpec".into(), r"C:\Windows\system32\other.exe".into());
        assert_eq!(
            program(Profile::Cmd, &f).unwrap(),
            r"C:\Windows\system32\cmd.exe"
        );
    }

    #[test]
    fn pwsh_is_never_taken_from_xius_folder_the_current_one_or_a_relative_entry() {
        let mut f = windows();
        f.vars.insert(
            "PATH".into(),
            r".;work;C:\Users\u\.cargo\bin\;C:\Users\u\work;C:\tools".into(),
        );
        assert!(matches!(
            program(Profile::Pwsh, &f),
            Err(NotFound::Missing(_))
        ));
        f.files.insert(r"c:\tools\pwsh.exe".into());
        assert_eq!(program(Profile::Pwsh, &f).unwrap(), r"C:\tools\pwsh.exe");
        f.program_files = Some(r"C:\Program Files".into());
        f.files
            .insert(r"c:\program files\powershell\7\pwsh.exe".into());
        assert_eq!(
            program(Profile::Pwsh, &f).unwrap(),
            r"C:\Program Files\PowerShell\7\pwsh.exe"
        );
    }

    /// `%ProgramFiles%` is a variable a parent can set; only the folder Windows names counts, and never when it
    /// is Xiu's own folder or the current one.
    #[test]
    fn pwsh_is_never_taken_from_a_program_files_variable_or_xius_folder() {
        let mut f = windows();
        f.vars
            .insert("ProgramFiles".into(), r"C:\Users\u\planted".into());
        f.files
            .insert(r"c:\users\u\planted\powershell\7\pwsh.exe".into());
        assert!(matches!(
            program(Profile::Pwsh, &f),
            Err(NotFound::Missing(_))
        ));
        f.program_files = Some(r"C:\Users\u".into());
        f.current = Some(r"C:\Users\u\PowerShell\7".into());
        f.files.insert(r"c:\users\u\powershell\7\pwsh.exe".into());
        assert!(matches!(
            program(Profile::Pwsh, &f),
            Err(NotFound::Missing(_))
        ));
    }

    #[test]
    fn a_profile_s_own_program_comes_from_its_path_or_from_path() {
        let files = [
            r"C:\tools\zeta.exe",
            r"C:\tools\both.cmd",
            r"C:\tools\both.exe",
            r"C:\more\zeta.exe",
            r"C:\more\run.BAT",
            r"C:\more\python3.12.exe",
            r"C:\more\script.ps1",
            r"C:\more\my tool.exe",
            r"D:\x.exe",
            // where nobody may look
            "here.exe",
            r"rel\here.exe",
            r".\here.exe",
            r"\here.exe",
        ];
        let is_file = |p: &str| files.contains(&p);
        let path = r#".;;rel;\;C:rel;D:\;"C:\tools\";C:\more"#;
        let find = |p: &str| windows_program(p, path, &is_file);
        for (program, want) in [
            ("zeta", r"C:\tools\zeta.exe"),
            ("zeta.exe", r"C:\tools\zeta.exe"),
            ("both", r"C:\tools\both.exe"),
            ("both.cmd", r"C:\tools\both.cmd"),
            ("run.BAT", r"C:\more\run.BAT"),
            ("python3.12", r"C:\more\python3.12.exe"),
            ("my tool", r"C:\more\my tool.exe"),
            ("x", r"D:\x.exe"),
            (r"C:\more\zeta.exe", r"C:\more\zeta.exe"),
            (r"C:\more\zeta", r"C:\more\zeta.exe"),
        ] {
            assert_eq!(find(program).as_deref(), Some(want), "{program}");
        }
        for program in [
            "",
            "here",
            "here.exe",
            r"rel\here.exe",
            r".\here.exe",
            r"\here.exe",
            "C:here.exe",
            r"..\tools\zeta.exe",
            "script.ps1",
            r"C:\more\script.ps1",
            r"C:\gone.exe",
        ] {
            assert_eq!(find(program), None, "{program}");
        }
        // Windows opens x.bat for each of these.
        for program in [
            r"C:\x.bat.",
            r"C:\x.bat ",
            r"C:\x.bat::$DATA",
            r"C:\x.bat:a.exe",
        ] {
            assert_eq!(windows_program(program, "", &|_| true), None, "{program}");
        }
        for program in [r"rel\x.exe", r"..\x.exe", "rel/x.exe", "C:x.exe"] {
            assert_eq!(windows_program(program, r"C:\tools", &|_| true), None);
        }
        assert!(is_batch(r"C:\x.BaT") && is_batch("x.cmd"));
        assert!(!is_batch("x.exe") && !is_batch("修") && !is_batch("bat"));
    }

    #[test]
    fn on_linux_too_neither_the_current_folder_nor_a_relative_entry_counts() {
        let runs = |p: &str| {
            [
                "/b/zeta", "/c/zeta", "/c/only", "zeta", "./zeta", "rel/zeta",
            ]
            .contains(&p)
        };
        let path = b"::.:rel:/\xff:/a:/b/:/c";
        let find = |p: &str| unix_program(p, path, &runs);
        assert_eq!(find("zeta").as_deref(), Some("/b/zeta"));
        assert_eq!(find("only").as_deref(), Some("/c/only"));
        assert_eq!(find("/c/zeta").as_deref(), Some("/c/zeta"));
        for program in ["", "gone", "./zeta", "rel/zeta", "/d/zeta"] {
            assert_eq!(find(program), None, "{program}");
        }
        assert_eq!(unix_program("../zeta", b"/b", &|_| true), None);
    }

    #[test]
    fn a_missing_program_or_system_folder_is_said() {
        let mut f = windows();
        f.files.clear();
        assert_eq!(
            program(Profile::Wsl, &f),
            Err(NotFound::Missing(r"C:\Windows\system32\wsl.exe".into()))
        );
        f.system = None;
        assert_eq!(program(Profile::Cmd, &f), Err(NotFound::NoSystemDir));
    }

    #[test]
    fn absolute_paths_are_a_drives_root_or_unc() {
        assert!(is_absolute(r"C:\x") && is_absolute("c:/x") && is_absolute(r"\\srv\share"));
        assert!(
            !is_absolute(r"C:x") && !is_absolute(r"\x") && !is_absolute("x") && !is_absolute("")
        );
    }

    #[test]
    fn profiles_are_named_and_the_remote_ones_are_opaque() {
        for p in Profile::ALL {
            assert_eq!(Profile::named(p.name()), Some(p));
        }
        assert_eq!(Profile::named("bash"), None);
        assert!(Profile::Ssh.opaque() && Profile::Wsl.opaque() && !Profile::Cmd.opaque());
    }
}
