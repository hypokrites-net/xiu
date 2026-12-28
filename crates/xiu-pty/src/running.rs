//! "What still runs in this tab", decided from a process list without I/O: the job's processes on
//! Windows. Names only. The one look at a command line is at zeta's own, and only a yes or no is kept of it
//! ([`Proc::idle_helper`]).

/// A process of a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    /// Its executable's file name (`vim.exe`), or empty when it could not be read.
    pub name: String,
    /// It is a helper that the shell zeta keeps ready at its prompt, so a part of the shell and nothing that runs
    /// ([`is_idle_helper`]). What such a helper starts is a process of its own, and counts.
    pub idle_helper: bool,
}

/// The words after its name with which zeta starts a helper that waits. One with work has a third.
const IDLE_HELPER: [&str; 2] = ["--zeta-worker", "11"];

/// Whether the process `name` is an idle helper of zeta. `started_so` reads how it was started and is asked for
/// zeta's processes alone. When it cannot tell (`None`), the process counts as a program.
pub fn is_idle_helper(name: &str, started_so: impl FnOnce() -> Option<bool>) -> bool {
    same_program(name, "zeta") && started_so() == Some(true)
}

/// Whether `/proc/<pid>/cmdline`, words that each end with a NUL, is that of an idle helper.
pub fn idle_helper_words(cmdline: &[u8]) -> bool {
    let Some(words) = cmdline.strip_suffix(&[0]) else {
        return false;
    };
    words
        .split(|&b| b == 0)
        .skip(1)
        .eq(IDLE_HELPER.map(str::as_bytes))
}

/// The same of a Windows command line, where the program's name may stand in quotes and so may each word.
pub fn idle_helper_line(line: &str) -> bool {
    let rest = match line.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').map(|(_, rest)| rest),
        None => line.find([' ', '\t']).map(|at| &line[at..]),
    };
    let Some(rest) = rest.filter(|rest| rest.starts_with([' ', '\t'])) else {
        return false;
    };
    let bare = |word| {
        let inner = str::strip_prefix(word, '"').and_then(|w| w.strip_suffix('"'));
        inner.unwrap_or(word)
    };
    rest.split([' ', '\t'])
        .filter(|word| !word.is_empty())
        .map(bare)
        .eq(IDLE_HELPER)
}

/// The names as a question says them: each once, in the order they first come, with its number if there are more
/// (`cargo.exe (3)`).
pub fn counted(names: &[String]) -> Vec<String> {
    let mut each: Vec<(&String, usize)> = Vec::new();
    for name in names {
        match each.iter_mut().find(|(known, _)| *known == name) {
            Some((_, n)) => *n += 1,
            None => each.push((name, 1)),
        }
    }
    each.into_iter()
        .map(|(name, n)| match n {
            1 => name.clone(),
            _ => format!("{name} ({n})"),
        })
        .collect()
}

/// What runs besides the shell: every process of the tab but the shell itself and the helpers it keeps ready, by
/// name (`?` when unreadable), in
/// the list's order. An idle shell's tab gives none, and closes at once. When the tab's processes cannot be
/// told (`None`: no job, or it could not be read), neither can this: such a tab is asked about, like an opaque one.
///
/// This drops `shell_pid` even after `exec` kept that pid for another program. A close that knows the program it
/// started uses [`besides_started_shell`], which counts that program.
pub fn besides_shell(procs: Option<&[Proc]>, shell_pid: u32) -> Option<Vec<String>> {
    Some(
        procs?
            .iter()
            .filter(|p| !p.idle_helper && p.pid != shell_pid)
            .map(shown)
            .collect(),
    )
}

/// As [`besides_shell`], except the process at `shell_pid` is the shell only while its name is still `shell`.
/// `shell` is the program the tab started, a path or a file name (`/bin/bash`, `powershell.exe`). The same program
/// in any case, with or without `.exe`, is still the shell. Linux `comm` keeps at most 15 bytes, so a longer shell
/// name also matches that prefix. After `exec` the name is
/// someone else's and that program counts as running. An empty name is not the shell.
pub fn besides_started_shell(
    procs: Option<&[Proc]>,
    shell_pid: u32,
    shell: &str,
) -> Option<Vec<String>> {
    Some(
        procs?
            .iter()
            .filter(|p| !p.idle_helper && (p.pid != shell_pid || !same_program(&p.name, shell)))
            .map(shown)
            .collect(),
    )
}

/// The shells that wait for you when nothing runs in them, by name.
const SHELLS: &[&str] = &[
    "ash",
    "bash",
    "cmd",
    "csh",
    "dash",
    "elvish",
    "fish",
    "ksh",
    "mksh",
    "nu",
    "powershell",
    "pwsh",
    "sh",
    "tcsh",
    "xonsh",
    "yash",
    "zeta",
    "zsh",
];

/// What runs in a tab whose profile names `program` itself, started at `pid` as `started` (`cmd.exe` for a batch
/// file). A shell counts as in [`besides_started_shell`]. Of any other program Xiu cannot know whether it only waits,
/// so it is running as long as it is there, as if a shell had started it.
pub fn besides_own_program(
    procs: Option<&[Proc]>,
    pid: u32,
    started: &str,
    program: &str,
) -> Option<Vec<String>> {
    if !SHELLS.iter().any(|s| same_program(program, s)) {
        let programs = procs?.iter().filter(|p| !p.idle_helper);
        return Some(programs.map(shown).collect());
    }
    let mut besides = besides_started_shell(procs, pid, started)?;
    // Git's `bin\bash.exe` starts the `usr\bin\bash.exe` beside it and waits for that. Both are the one shell.
    let started = started.replace('/', "\\").to_ascii_lowercase();
    if started.ends_with("\\bin\\bash.exe")
        && !started.ends_with("\\usr\\bin\\bash.exe")
        && let Some(at) = besides.iter().position(|n| same_program(n, "bash"))
    {
        besides.remove(at);
    }
    Some(besides)
}

fn shown(p: &Proc) -> String {
    if p.name.is_empty() {
        "?".to_string()
    } else {
        p.name.clone()
    }
}

/// Whether `name` is the program `shell`: the file name, in any case, with or without `.exe`.
/// Linux `comm` (`TASK_COMM_LEN`, including its NUL) keeps at most 15 bytes of that name, so a longer
/// shell name also matches its first 15 bytes. A shorter observed name does not.
fn same_program(name: &str, shell: &str) -> bool {
    let name = file_stem(name);
    let shell = file_stem(shell);
    if name.is_empty() {
        return false;
    }
    if name.eq_ignore_ascii_case(shell) {
        return true;
    }
    let shell_bytes = shell.as_bytes();
    shell_bytes.len() > 15 && eq_ascii_ignore_case(name.as_bytes(), &shell_bytes[..15])
}

fn eq_ascii_ignore_case(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// The file name without a trailing `.exe`.
fn file_stem(path: &str) -> &str {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match base.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("exe") => stem,
        _ => base,
    }
}

/// The name of a program as a person says it: the file name without a trailing `.exe`.
pub fn program_name(path: &str) -> &str {
    file_stem(path)
}

/// Whether `name` is one of the shells that wait for you, with or without `.exe`, in any case.
pub fn is_shell(name: &str) -> bool {
    SHELLS.iter().any(|shell| same_program(name, shell))
}

/// The programs that carry a session somewhere else, so Xiu cannot see what runs there: such a tab always asks before
/// it closes.
pub const OPAQUE: &[&str] = &[
    "ssh",
    "wsl",
    "docker",
    "kubectl",
    "mosh",
    "mosh-client",
    "podman",
    "lxc",
];

/// Whether a process named `name` (with or without `.exe`, in any case) is one of [`OPAQUE`].
pub fn is_opaque(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    OPAQUE.contains(&stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_is_known_by_its_name_and_a_program_is_named_without_its_folder() {
        for shell in [
            "zsh",
            "ZSH",
            "pwsh.exe",
            "PowerShell.EXE",
            "/bin/bash",
            "cmd",
        ] {
            assert!(is_shell(shell), "{shell}");
        }
        for other in ["vim", "", "bashful", "sshd", "zsh.bak"] {
            assert!(!is_shell(other), "{other}");
        }
        assert_eq!(program_name("C:\\tools\\Vim.EXE"), "Vim");
        assert_eq!(program_name("/usr/bin/htop"), "htop");
        assert_eq!(program_name("mosh-client"), "mosh-client");
    }

    fn p(pid: u32, name: &str) -> Proc {
        Proc {
            pid,
            name: name.into(),
            idle_helper: false,
        }
    }

    /// zeta keeps helpers ready at its prompt. Only the exact two words make one: with a third it has a job's work,
    /// and a program of another name may use the same words for anything.
    #[test]
    fn only_zeta_with_exactly_the_two_words_is_an_idle_helper() {
        for (words, idle) in [
            (&b"zeta\0--zeta-worker\x0011\0"[..], true),
            (b"/opt/my tools/zeta\0--zeta-worker\x0011\0", true),
            (b"zeta\0--zeta-worker\x0011\x004242\0", false),
            (b"zeta\0--zeta-worker\x0011\0\0", false),
            (b"zeta\0--zeta-worker\x0012\0", false),
            (b"zeta\0--zeta-worker\0", false),
            (b"zeta\0--zeta-worker 11\0", false),
            (b"zeta\0", false),
            (b"", false),
        ] {
            let shown = String::from_utf8_lossy(words);
            assert_eq!(idle_helper_words(words), idle, "{shown:?}");
        }
        for (line, idle) in [
            ("zeta --zeta-worker 11", true),
            (r#""C:\my tools\zeta.exe" --zeta-worker 11"#, true),
            (r#""C:\my tools\zeta.exe"  "--zeta-worker" "11" "#, true),
            (r"C:\tools\zeta.exe --zeta-worker 11 4242", false),
            (r#"zeta --zeta-worker 11 """#, false),
            (r#"zeta "--zeta-worker 11""#, false),
            ("zeta --zeta-worker 12", false),
            ("zeta --zeta-worker", false),
            ("zeta", false),
            (r#""zeta"#, false),
            ("", false),
        ] {
            assert_eq!(idle_helper_line(line), idle, "{line:?}");
        }
        for name in ["zeta", "zeta.exe", "Zeta.EXE"] {
            assert!(is_idle_helper(name, || Some(true)), "{name}");
            assert!(!is_idle_helper(name, || Some(false)), "{name}");
            assert!(!is_idle_helper(name, || None), "{name}, unreadable");
        }
        for name in ["vim", "zetas", "", "?"] {
            let read = || panic!("the words of {name:?} are not looked at");
            assert!(!is_idle_helper(name, read));
        }
    }

    /// The helpers are the shell's own, in every way of asking what runs. A program that a helper started is not.
    #[test]
    fn idle_helpers_are_left_out_and_what_they_start_counts() {
        let helper = |pid| Proc {
            idle_helper: true,
            ..p(pid, "zeta.exe")
        };
        let idle = [p(10, "zeta.exe"), helper(11), helper(12)];
        let mut busy = idle.to_vec();
        busy.push(p(13, "cargo.exe"));
        let mut works = idle.to_vec();
        works.push(p(13, "zeta.exe"));
        for (list, runs) in [
            (&idle[..], &[][..]),
            (&busy, &["cargo.exe"]),
            (&works, &["zeta.exe"]),
        ] {
            let runs: Vec<String> = runs.iter().map(|r| r.to_string()).collect();
            let list = Some(list);
            assert_eq!(besides_shell(list, 10).as_ref(), Some(&runs));
            let started = besides_started_shell(list, 10, "zeta.exe");
            assert_eq!(started.as_ref(), Some(&runs));
            let own = besides_own_program(list, 10, "zeta.exe", "zeta");
            assert_eq!(own.as_ref(), Some(&runs));
        }
        // A tab of another program, in which a zeta waits with its helper.
        let other = [p(10, "tool.exe"), p(11, "zeta.exe"), helper(12)];
        let own = besides_own_program(Some(&other), 10, "tool.exe", "tool");
        assert_eq!(own.unwrap(), ["tool.exe", "zeta.exe"]);
    }

    /// Six of one name filled the question and said nothing more than one of them with its number.
    #[test]
    fn programs_of_one_name_are_said_once_with_their_number() {
        let names = ["cargo.exe", "vim.exe", "cargo.exe", "cargo.exe"].map(String::from);
        assert_eq!(counted(&names), ["cargo.exe (3)", "vim.exe"]);
        assert_eq!(counted(&names[..2]), ["cargo.exe", "vim.exe"]);
        assert!(counted(&[]).is_empty());
    }

    #[test]
    fn an_idle_shell_leaves_nothing_besides_it() {
        assert_eq!(
            besides_shell(Some(&[p(10, "powershell.exe")]), 10),
            Some(vec![])
        );
        assert_eq!(besides_shell(Some(&[]), 10), Some(vec![]));
    }

    /// Unknown is never idle, so a busy tab whose job could not be read is never closed without a question.
    #[test]
    fn a_tab_whose_processes_cannot_be_told_is_unknown_not_idle() {
        assert_eq!(besides_shell(None, 10), None);
    }

    #[test]
    fn other_programs_are_named_and_an_unreadable_one_is_a_question_mark() {
        let list = [p(10, "cmd.exe"), p(11, "vim.exe"), p(12, "")];
        assert_eq!(
            besides_shell(Some(&list), 10),
            Some(vec!["vim.exe".to_string(), "?".to_string()])
        );
    }

    #[test]
    fn a_program_of_the_profile_runs_until_it_ends_and_a_shell_only_while_something_runs_in_it() {
        let run = |list: &[Proc], started: &str, program: &str| {
            besides_own_program(Some(list), 10, started, program).unwrap()
        };
        let none: [&str; 0] = [];
        assert_eq!(run(&[p(10, "htop")], "/usr/bin/htop", "htop"), ["htop"]);
        assert_eq!(run(&[p(10, "fish")], "/usr/bin/fish", "fish"), none);
        assert_eq!(
            run(
                &[p(10, "pwsh.exe"), p(11, "vim.exe")],
                r"C:\pwsh.exe",
                "pwsh"
            ),
            ["vim.exe"]
        );
        assert_eq!(run(&[p(10, "vim")], "/bin/zsh", "zsh"), ["vim"], "exec");
        assert_eq!(
            run(&[p(10, "cmd.exe")], r"C:\OS\cmd.exe", "build"),
            ["cmd.exe"]
        );
        assert_eq!(besides_own_program(None, 10, "x", "htop"), None);
        assert_eq!(besides_own_program(None, 10, "x", "zsh"), None);

        let git = r"C:\Program Files\Git\bin\bash.exe";
        let bash = [p(10, "bash.exe"), p(11, "bash.exe"), p(12, "bash.exe")];
        assert_eq!(run(&bash[..1], git, "bash"), none);
        assert_eq!(run(&bash[..2], git, "bash"), none);
        assert_eq!(
            run(&bash, git, "bash"),
            ["bash.exe"],
            "one more was started"
        );
        let inner = r"C:\Program Files\Git\usr\bin\bash.exe";
        assert_eq!(run(&bash[..2], inner, "bash"), ["bash.exe"]);
    }

    #[test]
    fn remote_and_container_programs_are_opaque() {
        for name in ["ssh.exe", "SSH", "wsl.exe", "docker", "kubectl.exe", "mosh"] {
            assert!(is_opaque(name), "{name}");
        }
        for name in ["vim.exe", "sshd-helper", "cmd.exe", ""] {
            assert!(!is_opaque(name), "{name}");
        }
    }

    /// `exec vim` keeps the shell's pid. That program counts. [`besides_shell`] still
    /// drops the pid, whatever it is named now.
    #[test]
    fn an_execd_program_that_kept_the_shells_pid_still_counts() {
        assert_eq!(
            besides_started_shell(Some(&[p(10, "bash")]), 10, "/bin/bash"),
            Some(vec![])
        );
        assert_eq!(
            besides_started_shell(Some(&[p(10, "Bash")]), 10, "/usr/bin/bash"),
            Some(vec![])
        );
        assert_eq!(
            besides_started_shell(
                Some(&[p(10, "PowerShell.EXE")]),
                10,
                r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            ),
            Some(vec![])
        );
        assert_eq!(
            besides_started_shell(Some(&[p(10, "vim")]), 10, "/bin/bash"),
            Some(vec!["vim".to_string()])
        );
        assert_eq!(
            besides_started_shell(
                Some(&[p(10, "vim.exe")]),
                10,
                r"C:\Windows\System32\cmd.exe"
            ),
            Some(vec!["vim.exe".to_string()])
        );
        let replaced = [p(10, "vim"), p(11, "sleep")];
        assert_eq!(
            besides_started_shell(Some(&replaced), 10, "/usr/bin/bash"),
            Some(vec!["vim".to_string(), "sleep".to_string()])
        );
        // a nested shell is another program; only the started pid is the shell
        let nested = [p(10, "bash"), p(11, "bash")];
        assert_eq!(
            besides_started_shell(Some(&nested), 10, "/bin/bash"),
            Some(vec!["bash".to_string()])
        );
        assert_eq!(
            besides_started_shell(Some(&[p(10, "")]), 10, "/bin/bash"),
            Some(vec!["?".to_string()])
        );
        assert_eq!(
            besides_started_shell(Some(&[]), 10, "/bin/bash"),
            Some(vec![])
        );
        assert_eq!(besides_started_shell(None, 10, "/bin/bash"), None);
        assert_eq!(besides_shell(Some(&[p(10, "vim")]), 10), Some(vec![]));
    }

    /// Linux `comm` keeps 15 bytes. A shell name longer than that is still the idle shell when the
    /// process is named with that prefix.
    #[test]
    fn a_shell_name_longer_than_comm_still_counts_as_the_idle_shell() {
        let shell = "/usr/bin/my-custom-shells";
        let stem = "my-custom-shells";
        assert_eq!(stem.len(), 16, "the shell name must exceed what comm keeps");
        let comm = std::str::from_utf8(&stem.as_bytes()[..15]).unwrap();
        assert_eq!(comm.len(), 15);
        assert_eq!(
            besides_started_shell(Some(&[p(10, comm)]), 10, shell),
            Some(vec![])
        );
        assert_eq!(
            besides_started_shell(Some(&[p(10, &comm.to_ascii_uppercase())]), 10, shell),
            Some(vec![])
        );
        // The uncut name (Windows, or a comm that was not truncated) is still the shell.
        assert_eq!(
            besides_started_shell(Some(&[p(10, stem)]), 10, shell),
            Some(vec![])
        );
        // Not a prefix of any length: only the 15 bytes comm would have kept.
        let shorter = std::str::from_utf8(&stem.as_bytes()[..14]).unwrap();
        assert_eq!(
            besides_started_shell(Some(&[p(10, shorter)]), 10, shell),
            Some(vec![shorter.to_string()])
        );
        assert_eq!(
            besides_started_shell(Some(&[p(10, "my-custom-shelX")]), 10, shell),
            Some(vec!["my-custom-shelX".to_string()])
        );
        assert_eq!(
            besides_started_shell(Some(&[p(10, "vim")]), 10, shell),
            Some(vec!["vim".to_string()])
        );
    }
}
