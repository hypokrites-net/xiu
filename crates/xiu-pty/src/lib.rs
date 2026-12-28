//! Liminal Xiu's pseudo-terminals: ConPTY on Windows and a pty on Unix.
//!
//! - [`Pty`]: what a tab holds of its pty: resize, the child's identity, what still runs, the wait for its exit, a
//!   graceful close and a forced end that only you can order. A fake stands in for it in the tests;
//! - [`session`]: a tab's reader, writer, waiter and closer threads and the rules they keep, whose decisions are
//!   [`rules`]'s, each testable by its order without a thread or a process;
//! - [`env`]: the child's environment block, [`cmdline`]: Windows' command-line quoting, [`resolve`]: a profile's
//!   program by its full path, [`offers`]: the programs found on this computer, [`status`]: how a child's end is said,
//!   [`running`]: "what still runs" read from a process list, [`size`]: the console's size and its clamp;
//! - `windows` (Windows only): ConPTY (inbox), the pipes, the
//!   job object per tab, the environment from the account, the program's folder and `SetDefaultDllDirectories`;
//! - `linux` (Linux only, WSL included): the Unix pty on rustix 1.1 (`IUTF8`, the size with its pixels, the reader's
//!   and writer's wake), [`preexec`]: the child's steps between fork and exec, [`procs`]: what still runs, from
//!   `/proc`, [`shell`]: the account's login shell, and `env::unix_vars`;
//! - [`lifecycle`]: a session's states and [`close`]: a tab's close and its questions, both on the
//!   caller's clock.
//!
//! Nothing here logs what a program writes, what you type, a title or a program's arguments.

pub mod close;
pub mod cmdline;
#[cfg(any(windows, test))]
mod console;
pub mod env;
pub mod lifecycle;
pub mod offers;
pub mod preexec;
pub mod procs;
pub mod resolve;
pub mod rules;
pub mod running;
pub mod session;
pub mod shell;
pub mod size;
pub mod status;

#[cfg(any(target_os = "linux", test))]
pub mod linux;
#[cfg(windows)]
pub mod windows;

pub use running::Proc;
pub use size::Size;
pub use status::Ended;

/// What a tab holds of its pty once the child runs, shared by its threads: read, write, resize, the child's identity,
/// what still runs in this tab, a graceful close, and a forced end that only you can order. The bytes themselves move
/// through the reader and writer handed out beside it ([`Spawned`]).
pub trait Pty: Send + Sync {
    /// The child's process id.
    fn pid(&self) -> u32;
    /// A new size: `ResizePseudoConsole` on Windows. Called by the writer thread only, between writes.
    fn resize(&self, size: Size) -> std::io::Result<()>;
    /// Blocks until the child has ended, and says how (the waiter thread's call).
    fn wait(&self) -> Ended;
    /// The graceful close: `ClosePseudoConsole` on Windows. Called once, by the closer thread only,
    /// never while a resize is in flight: [`Spawned`] keeps the pty to the session's threads.
    fn close(&self);
    /// The processes of this tab (the job's on Windows), or `None` when they cannot be told: no job, or the job
    /// could not be read. Unknown is never "nothing runs": such a tab is asked about before it closes.
    fn running(&self) -> Option<Vec<Proc>>;
    /// Ends every process of the tab (`TerminateJobObject`, or SIGKILL to the session's processes). Only ever at your
    /// order, never by Xiu itself.
    fn end_forcibly(&self) -> std::io::Result<()>;
    /// Whether the close waits for rule 6's gate (output, child exit, or [`rules::CLOSE_AFTER`]): ConPTY's, whose console host
    /// must not be closed while its child starts. A Unix pty's close is the hang-up at once.
    fn close_gated(&self) -> bool {
        true
    }
    /// Whether the console needs a close to finish producing output after the child exits.
    fn close_on_exit(&self) -> bool {
        false
    }
    /// Prepare the writer before handing it to a session that can retry a full input pipe.
    fn prepare_session_input(&self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A child started in a pty: its output to read, its input to write, and the pty itself, which only the session's
/// threads use ([`session::Session::start`]), so its close and its resizes keep rule 6's order.
pub struct Spawned {
    pub(crate) reader: Box<dyn std::io::Read + Send>,
    pub(crate) writer: Box<dyn std::io::Write + Send>,
    pub(crate) pty: std::sync::Arc<dyn Pty>,
    pub(crate) data: Option<Data>,
}

/// The two pipes of a program whose data does not go through its terminal: what it writes and what it reads. The
/// terminal is still there for its questions and its errors.
pub type Data = (
    Box<dyn std::io::Read + Send>,
    Box<dyn std::io::Write + Send>,
);

impl Spawned {
    /// A child's ends and its pty, as a pty layer makes them (or a stand-in, in another crate's tests).
    pub fn new(
        reader: Box<dyn std::io::Read + Send>,
        writer: Box<dyn std::io::Write + Send>,
        pty: std::sync::Arc<dyn Pty>,
    ) -> Spawned {
        Spawned {
            reader,
            writer,
            pty,
            data: None,
        }
    }

    pub fn with_data(mut self, data: Option<Data>) -> Spawned {
        self.data = data;
        self
    }

    /// The program's data, once.
    pub fn take_data(&mut self) -> Option<Data> {
        self.data.take()
    }

    /// The pty, for what the session does not carry (a Unix pty's foreground group).
    pub fn pty(&self) -> &std::sync::Arc<dyn Pty> {
        &self.pty
    }

    /// The child's process id.
    pub fn pid(&self) -> u32 {
        self.pty.pid()
    }
}

/// A pin on the sources: no log macro in xiu-pty carries what a program writes, what you type, a title, an OSC string
/// or a program's arguments. Each macro's interpolated names and its code outside the string are read; only counts and
/// identities may appear.
#[cfg(test)]
mod log_pin {
    const SOURCES: &[(&str, &str)] = &[
        ("close.rs", include_str!("close.rs")),
        ("cmdline.rs", include_str!("cmdline.rs")),
        ("console.rs", include_str!("console.rs")),
        ("env.rs", include_str!("env.rs")),
        ("lifecycle.rs", include_str!("lifecycle.rs")),
        ("linux.rs", include_str!("linux.rs")),
        ("offers.rs", include_str!("offers.rs")),
        ("preexec.rs", include_str!("preexec.rs")),
        ("procs.rs", include_str!("procs.rs")),
        ("resolve.rs", include_str!("resolve.rs")),
        ("rules.rs", include_str!("rules.rs")),
        ("running.rs", include_str!("running.rs")),
        ("session.rs", include_str!("session.rs")),
        ("shell.rs", include_str!("shell.rs")),
        ("size.rs", include_str!("size.rs")),
        ("status.rs", include_str!("status.rs")),
        ("windows.rs", include_str!("windows.rs")),
    ];

    /// Names that hold what a program wrote or what you typed, a title, an OSC string, arguments or variables.
    const NEVER: &[&str] = &[
        "chunk", "buf", "bytes", "data", "text", "seen", "title", "osc", "paste", "reply",
        "replies", "answer", "args", "line", "env", "env_vars", "vars", "value", "source", "add",
    ];

    /// Each log macro's text, from its name to its closing parenthesis.
    fn macros(source: &str) -> Vec<String> {
        let mut out = Vec::new();
        let levels = ["error", "warn", "info", "debug", "trace"];
        let mut rest = source;
        while let Some(at) = rest.find(concat!("log", "::")) {
            let tail = &rest[at..];
            let named = levels
                .iter()
                .find(|l| tail[5..].starts_with(&format!("{l}!(")));
            let Some(level) = named else {
                rest = &rest[at + 5..];
                continue;
            };
            let start = 5 + level.len() + 2;
            let (mut depth, mut quoted, mut end) = (1, false, start);
            let bytes = tail.as_bytes();
            while depth > 0 && end < bytes.len() {
                match bytes[end] {
                    b'\\' if quoted => end += 1,
                    b'"' => quoted = !quoted,
                    b'(' if !quoted => depth += 1,
                    b')' if !quoted => depth -= 1,
                    _ => {}
                }
                end += 1;
            }
            out.push(tail[..end].to_string());
            rest = &tail[end..];
        }
        out
    }

    /// The names a macro reads: its code outside strings, and the names inside `{...}` within them.
    fn names(text: &str) -> Vec<String> {
        let (mut code, mut quoted, mut chars) = (String::new(), false, text.chars().peekable());
        while let Some(ch) = chars.next() {
            match ch {
                '\\' if quoted => {
                    chars.next();
                }
                '"' => {
                    quoted = !quoted;
                    code.push(' ');
                }
                '{' if quoted => {
                    if chars.peek() == Some(&'{') {
                        chars.next();
                        continue;
                    }
                    code.push(' ');
                    for inner in chars.by_ref() {
                        if inner == '}' {
                            break;
                        }
                        code.push(inner);
                    }
                    code.push(' ');
                }
                _ if !quoted => code.push(ch),
                _ => {}
            }
        }
        let mut found = Vec::new();
        let words: Vec<&str> = code
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .collect();
        for (i, word) in words.iter().enumerate() {
            // a count is no content: `args.len()`
            let counted = words.get(i + 1) == Some(&"len");
            if NEVER.contains(word) && !counted {
                found.push(word.to_string());
            }
        }
        found
    }

    #[test]
    fn no_log_macro_carries_output_input_titles_or_arguments() {
        let mut bad = Vec::new();
        let mut seen = 0;
        for (file, source) in SOURCES {
            for m in macros(source) {
                seen += 1;
                let names = names(&m);
                if !names.is_empty() {
                    bad.push(format!("{file}: {names:?} in {m}"));
                }
            }
        }
        assert!(seen >= 16, "the pin found only {seen} log macros");
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn the_pin_catches_a_chunk_logged() {
        let source = concat!(
            "x; log",
            "::debug!(\"read {}\", String::from_utf8_lossy(&chunk)); y"
        );
        let found = macros(source);
        assert_eq!(found.len(), 1);
        assert_eq!(names(&found[0]), ["chunk"]);
        let inline = concat!("log", "::info!(\"typed {text}\");");
        assert_eq!(names(&macros(inline)[0]), ["text"]);
        let counted = concat!("log", "::info!(\"{} arguments\", s.args.len());");
        assert!(names(&macros(counted)[0]).is_empty());
    }
}
