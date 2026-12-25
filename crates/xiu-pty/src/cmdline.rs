//! A Windows command line from a program and its arguments, quoted so that the C runtime's rules (those of
//! `CommandLineToArgvW`) give the arguments back exactly; and a pure reading of a line by those rules, so the quoting
//! is tested by round trips. The program's full path also goes to `CreateProcessW` as its application name, so the
//! line's first word never decides what runs.
//!
//! `cmd.exe` reads its line by rules of its own, and it is also what runs a batch file. [`Line::of`] knows both.

/// What `CreateProcessW` gets for a program that a profile names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// The file that starts: the program, or `cmd.exe` for a batch file.
    pub program: String,
    pub text: String,
}

/// Why a word cannot go to `cmd.exe`.
pub const NOT_FOR_CMD: &str =
    "cmd.exe and batch files read \" % ! ^ & | < > in their own way, so args may not hold them";

impl Line {
    /// The line for `program`, a full path, with `args` as separate words.
    ///
    /// - A program reads them as the C runtime does ([`command_line`]).
    /// - `cmd.exe` takes the words up to `/c`, `/k` or `/r` as they are. What follows is one command: `/s` and an outer
    ///   pair of quotes make it take the rest unchanged, whatever that begins with.
    /// - A batch file runs in `cmd`, the system's `cmd.exe`, in the same way.
    ///
    /// `cmd.exe` has no way to write `%` or `"` that each command and batch file reads back, and a batch file reads its
    /// words a second time, where `&` or `|` in one would start another program. So such words are refused.
    pub fn of(program: &str, args: &[String], cmd: &str) -> Result<Line, &'static str> {
        let mut words = Vec::new();
        let batch = crate::resolve::is_batch(program);
        let name = program.rsplit(['\\', '/']).next().unwrap_or(program);
        if !batch && !name.eq_ignore_ascii_case("cmd.exe") {
            return Ok(Line {
                program: program.into(),
                text: command_line(program, args),
            });
        }
        for arg in args {
            words.push(for_cmd(arg)?);
        }
        if batch {
            // Within quotes a path keeps all but this.
            if program.contains(['%', '"']) {
                return Err(NOT_FOR_CMD);
            }
            words.insert(0, format!("\"{program}\""));
            return Ok(Line {
                program: cmd.into(),
                text: format!("\"{cmd}\" /d /e:on /v:off /s /c \"{}\"", words.join(" ")),
            });
        }
        let mut text = format!("\"{program}\"");
        let last = words
            .iter()
            .position(|w| ["/c", "/k", "/r"].iter().any(|s| w.eq_ignore_ascii_case(s)));
        let (switches, command) = words.split_at(last.unwrap_or(words.len()));
        for switch in switches {
            text.push(' ');
            text.push_str(switch);
        }
        if let [run, command @ ..] = command {
            text.push_str(&match command {
                [] => format!(" {run}"),
                _ => format!(" /s {run} \"{}\"", command.join(" ")),
            });
        }
        Ok(Line {
            program: program.into(),
            text,
        })
    }
}

/// `word` as `cmd.exe` and a batch file read one, quoted where a space or a mark would part it. A backslash before
/// the closing quote is doubled: a program further on reads one, and in a path two are one.
fn for_cmd(word: &str) -> Result<String, &'static str> {
    if word.contains(['"', '%', '!', '^', '&', '|', '<', '>']) || word.chars().any(char::is_control)
    {
        return Err(NOT_FOR_CMD);
    }
    if is_plain(word) {
        return Ok(word.into());
    }
    let end = word.len() - word.trim_end_matches('\\').len();
    Ok(format!("\"{word}{}\"", "\\".repeat(end)))
}

/// Whether every reader takes `word` for one word without quotes. The shells of Git and MSYS also look for `'`, `*`,
/// `~` and brackets in it.
fn is_plain(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./\\:+".contains(c))
}

/// The command line: the program in quotes, then each argument quoted when it must be.
pub fn command_line(program: &str, args: &[String]) -> String {
    let mut line = String::new();
    // a path cannot hold `"`, so plain quotes keep its spaces in one word
    line.push('"');
    line.push_str(program);
    line.push('"');
    for arg in args {
        line.push(' ');
        push_quoted(&mut line, arg);
    }
    line
}

/// Appends `arg` as one word: as it is when it needs nothing, else in quotes with each run of backslashes before a
/// quote (or before the closing quote) doubled and each quote escaped.
pub fn push_quoted(line: &mut String, arg: &str) {
    if is_plain(arg) {
        line.push_str(arg);
        return;
    }
    line.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                line.push('"');
                backslashes = 0;
            }
            _ => {
                line.extend(std::iter::repeat_n('\\', backslashes));
                line.push(c);
                backslashes = 0;
            }
        }
    }
    line.extend(std::iter::repeat_n('\\', backslashes * 2));
    line.push('"');
}

/// The words of `line` by `CommandLineToArgvW`'s rules: the first (the program) runs to the next space or tab, or
/// to its closing quote, with no escapes; after it, 2n backslashes and a quote give n backslashes and open or close
/// a quoted part, 2n+1 backslashes and a quote give n backslashes and a quote, other backslashes are themselves,
/// and `""` inside a quoted part is one quote that ends the part. A stand-in for Windows' own parser where there is
/// none (Linux, and tests without I/O); on Windows the tests hold it to `CommandLineToArgvW` itself, on generated
/// lines that start with a quoted program and a space (a program word Windows would end early, as in `"p"x`, is not
/// covered).
pub fn split(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    // the program
    let mut program = String::new();
    if chars.peek() == Some(&'"') {
        chars.next();
        for c in chars.by_ref() {
            if c == '"' {
                break;
            }
            program.push(c);
        }
    } else {
        while let Some(&c) = chars.peek() {
            if c == ' ' || c == '\t' {
                break;
            }
            program.push(c);
            chars.next();
        }
    }
    words.push(program);
    loop {
        while matches!(chars.peek(), Some(' ' | '\t')) {
            chars.next();
        }
        if chars.peek().is_none() {
            break;
        }
        let mut word = String::new();
        let mut quoted = false;
        while let Some(&c) = chars.peek() {
            match c {
                ' ' | '\t' if !quoted => break,
                '\\' => {
                    let mut n = 0;
                    while chars.peek() == Some(&'\\') {
                        chars.next();
                        n += 1;
                    }
                    if chars.peek() == Some(&'"') {
                        word.extend(std::iter::repeat_n('\\', n / 2));
                        if n % 2 == 1 {
                            word.push('"');
                            chars.next();
                        }
                    } else {
                        word.extend(std::iter::repeat_n('\\', n));
                    }
                }
                '"' => {
                    chars.next();
                    if quoted && chars.peek() == Some(&'"') {
                        // `""` inside quotes: one quote, and the quoted part ends (Windows' reading, not the
                        // C runtime's since 2008, which stays quoted)
                        word.push('"');
                        quoted = false;
                        chars.next();
                    } else {
                        quoted = !quoted;
                    }
                }
                _ => {
                    word.push(c);
                    chars.next();
                }
            }
        }
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";

    fn round_trip(args: &[&str]) {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let line = command_line(PROGRAM, &args);
        let mut want = vec![PROGRAM.to_string()];
        want.extend(args.iter().cloned());
        assert_eq!(split(&line), want, "the line was {line}");
    }

    #[test]
    fn arguments_come_back_exactly() {
        round_trip(&[]);
        round_trip(&["-NoLogo", "-NoProfile"]);
        round_trip(&[""]);
        round_trip(&["two words", "tab\there"]);
        round_trip(&[r#"say "hi""#, r"C:\path with space\", r"\\server\share\"]);
        round_trip(&[r#"a\\"b"#, r#"\""#, r"\", r"\\", r#"""#, r#""""#]);
        round_trip(&["é漢字😀", "x=y;z", "%PATH%", "^&|<>"]);
    }

    const CMD: &str = r"C:\OS\cmd.exe";

    fn line(program: &str, args: &[&str]) -> Result<Line, &'static str> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        Line::of(program, &args, CMD)
    }

    #[test]
    fn a_program_reads_every_word_back_whatever_is_in_it() {
        let program = r"C:\a b\fish.exe";
        let args = [
            "two words",
            r#"say "hi""#,
            "a&b",
            "%PATH%",
            r"C:\a b\",
            r"C:\x\",
            "",
            "it's",
            "*",
        ];
        let line = line(program, &args).unwrap();
        assert_eq!(line.program, program);
        assert_eq!(split(&line.text)[1..], args);
        assert_eq!(
            line.text,
            r#""C:\a b\fish.exe" "two words" "say \"hi\"" "a&b" "%PATH%" "C:\a b\\" C:\x\ "" "it's" "*""#
        );
    }

    #[test]
    fn cmd_gets_its_command_in_one_pair_of_quotes() {
        let program = r"C:\OS\CMD.EXE";
        let text = |args: &[&str]| line(program, args).unwrap().text;
        assert_eq!(text(&[]), r#""C:\OS\CMD.EXE""#);
        assert_eq!(text(&["/d", "/Q"]), r#""C:\OS\CMD.EXE" /d /Q"#);
        assert_eq!(text(&["/k"]), r#""C:\OS\CMD.EXE" /k"#);
        assert_eq!(
            text(&["/q", "/K", "echo", "hi"]),
            r#""C:\OS\CMD.EXE" /q /s /K "echo hi""#
        );
        assert_eq!(
            text(&["/k", r"C:\my tools\set.cmd", r"D:\a b\", "x=1", ""]),
            r#""C:\OS\CMD.EXE" /s /k ""C:\my tools\set.cmd" "D:\a b\\" "x=1" """#.to_owned() + "\""
        );
        assert_eq!(line(program, &["/k", "dir"]).unwrap().program, program);
    }

    #[test]
    fn a_batch_file_runs_in_the_system_s_cmd() {
        let run = line(r"C:\R&D (x86)\run.CMD", &["a b", "c", r"D:\e f\"]).unwrap();
        assert_eq!(run.program, CMD);
        assert_eq!(
            run.text,
            r#""C:\OS\cmd.exe" /d /e:on /v:off /s /c ""C:\R&D (x86)\run.CMD" "a b" c "D:\e f\\"""#
        );
        assert_eq!(line(r"C:\50%\run.bat", &[]), Err(NOT_FOR_CMD));
        assert_eq!(
            line(r"C:\50%\run.exe", &[]).unwrap().program,
            r"C:\50%\run.exe"
        );
    }

    #[test]
    fn a_word_that_cmd_would_read_otherwise_is_refused() {
        for bad in [
            "%PATH%",
            "a&calc",
            "a|b",
            "<in",
            ">out",
            "^",
            "hi!",
            "\"",
            "a\" & calc \"",
            "a\nb",
        ] {
            for program in [CMD, r"C:\run.bat", r"C:\run.cmd"] {
                assert_eq!(line(program, &["/c", bad]), Err(NOT_FOR_CMD), "{bad:?}");
                assert_eq!(line(program, &[bad]), Err(NOT_FOR_CMD), "{bad:?}");
            }
            assert!(line(r"C:\run.exe", &[bad]).is_ok());
        }
        for good in ["a b", "(x86)", "a;b,c=d", "修", "it's", "@x", "#1", "*.txt"] {
            assert!(line(r"C:\run.bat", &[good]).is_ok(), "{good}");
        }
    }

    #[test]
    fn plain_words_are_not_quoted_and_the_program_always_is() {
        let line = command_line(r"C:\Windows\System32\cmd.exe", &["/d".into(), "/q".into()]);
        assert_eq!(line, r#""C:\Windows\System32\cmd.exe" /d /q"#);
    }

    #[test]
    fn backslashes_before_the_closing_quote_are_doubled() {
        let mut line = String::new();
        push_quoted(&mut line, r"C:\a b\");
        assert_eq!(line, r#""C:\a b\\""#);
        let mut line = String::new();
        push_quoted(&mut line, r#"a"b"#);
        assert_eq!(line, r#""a\"b""#);
    }

    #[test]
    fn the_programs_word_has_no_escapes() {
        assert_eq!(split(r#""C:\x\"  y"#), [r"C:\x\", "y"]);
        assert_eq!(split(r"C:\x\y.exe a"), [r"C:\x\y.exe", "a"]);
    }

    #[test]
    fn a_generated_set_of_arguments_round_trips() {
        // a fixed-seed walk over the characters that matter to the rules
        let alphabet = ['a', ' ', '\t', '\\', '"', 'é', '='];
        let mut seed: u32 = 0x9E37_79B9;
        for _ in 0..500 {
            let mut args = Vec::new();
            for _ in 0..(seed % 4) {
                let mut arg = String::new();
                for _ in 0..(seed % 7) {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    arg.push(alphabet[(seed >> 16) as usize % alphabet.len()]);
                }
                args.push(arg);
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            }
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            round_trip(&refs);
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        }
    }
}

/// Windows' own reading of a command line (shell32's `CommandLineToArgvW`, which starts nothing): the quoting and
/// [`split`] are held to it.
#[cfg(all(test, windows))]
mod against_windows {
    use super::*;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

    fn argv(line: &str) -> Vec<String> {
        let wide: Vec<u16> = line.encode_utf16().chain([0]).collect();
        let mut argc = 0i32;
        // SAFETY: a NUL-ended line; the array is freed once below.
        let list = unsafe { CommandLineToArgvW(wide.as_ptr(), &mut argc) };
        assert!(!list.is_null());
        let out = (0..argc as usize)
            .map(|i| {
                // SAFETY: `argc` NUL-ended strings.
                unsafe {
                    let p = *list.add(i);
                    let n = (0..).take_while(|&j| *p.add(j) != 0).count();
                    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
                }
            })
            .collect();
        // SAFETY: allocated by CommandLineToArgvW.
        unsafe { LocalFree(list as _) };
        out
    }

    /// A fixed walk, so a failure names a line that comes again.
    fn walk(seed: &mut u32) -> u32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *seed >> 16
    }

    #[test]
    fn the_quoting_round_trips_through_windows_own_parser() {
        let program = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
        let alphabet = ['a', ' ', '\t', '\\', '"', 'é', '='];
        let mut seed: u32 = 0x2545_F491;
        for _ in 0..3000 {
            let n = walk(&mut seed) % 4;
            let args: Vec<String> = (0..n)
                .map(|_| {
                    let len = walk(&mut seed) % 8;
                    (0..len)
                        .map(|_| alphabet[walk(&mut seed) as usize % alphabet.len()])
                        .collect()
                })
                .collect();
            let line = command_line(program, &args);
            let mut want = vec![program.to_string()];
            want.extend(args.iter().cloned());
            assert_eq!(argv(&line), want, "Windows reads {line:?} otherwise");
        }
    }

    #[test]
    fn split_reads_any_line_as_windows_does() {
        for line in [
            r#""C:\p.exe" "a""b""#,
            r#""C:\p.exe" a""b"#,
            r#""C:\p.exe" """"#,
            r#""C:\p.exe" "a"b"c""#,
            r#""C:\p.exe" "a\"#,
        ] {
            assert_eq!(split(line), argv(line), "{line}");
        }
        let alphabet = ['a', ' ', '\t', '\\', '"'];
        let mut seed: u32 = 0x9E37_79B9;
        for _ in 0..5000 {
            let len = walk(&mut seed) % 12;
            let rest: String = (0..len)
                .map(|_| alphabet[walk(&mut seed) as usize % alphabet.len()])
                .collect();
            let line = format!(r#""C:\p.exe" {rest}"#);
            assert_eq!(split(&line), argv(&line), "{line:?}");
        }
    }
}
