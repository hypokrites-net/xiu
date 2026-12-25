//! One request on a verified local connection. Never retry a partially sent act.
use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;
use xiu_command::wire::{Call, Chunk, Decoder, Direction, Message, Progress};
use xiu_command::{Rating, Status, builtins, format_help};

mod discovery;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(test)]
mod tests;

fn main() -> ExitCode {
    let args = std::env::args_os()
        .skip(1)
        .map(|s| s.into_string())
        .collect::<Result<Vec<_>, _>>();
    let Ok(args) = args else {
        eprintln!("xiu: arguments must be Unicode");
        return ExitCode::from(Status::Usage.code());
    };
    let result = run(
        args,
        io::stdout().is_terminal(),
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
        platform::connect,
        || {
            Ok((
                std::env::current_dir()?
                    .into_os_string()
                    .into_encoded_bytes(),
                platform::size(),
            ))
        },
    );
    ExitCode::from(report(result, &mut io::stderr().lock()).code())
}

fn report(result: io::Result<Status>, err: &mut impl Write) -> Status {
    result.unwrap_or_else(|error| {
        let _ = writeln!(err, "xiu: {error}");
        Status::Failed
    })
}

type Metadata = (Vec<u8>, Option<(u16, u16)>);

fn run<S: Read + Write>(
    mut args: Vec<String>,
    terminal: bool,
    out: &mut impl Write,
    err: &mut impl Write,
    connect: impl FnOnce(Option<u32>, Rating) -> Result<(S, Option<u64>), discovery::Error>,
    metadata: impl FnOnce() -> io::Result<Metadata>,
) -> io::Result<Status> {
    let window = if args.first().is_some_and(|a| a == "--window") {
        let Some(pid) = args.get(1).and_then(|n| discovery::pid(n)) else {
            writeln!(err, "usage: xiu --window PID COMMAND")?;
            return Ok(Status::Usage);
        };
        args.drain(..2);
        Some(pid)
    } else {
        None
    };
    let registry = builtins();
    if args == ["--help"] || args == ["-h"] {
        writeln!(out, "usage: xiu [--window PID] COMMAND")?;
        for entry in registry.help() {
            writeln!(out, "{}", format_help(&entry))?;
        }
        return Ok(Status::Done);
    }
    if args == ["--version"] {
        args[0] = "version".into();
    }
    let Some((command, _)) = registry.lookup(&args) else {
        writeln!(err, "usage: xiu [--window PID] COMMAND (see xiu --help)")?;
        return Ok(Status::Usage);
    };
    let version = args == ["version"];
    if version {
        writeln!(out, "xiu {}", xiu_command::VERSION)?;
    }
    let (stream, tab) = match connect(window, command.rating()) {
        Ok(pair) => pair,
        Err(e) if version && window.is_none() && e.status == Status::NoWindow => {
            return Ok(Status::Done);
        }
        Err(e) => {
            writeln!(err, "xiu: {}", e.reason)?;
            return Ok(e.status);
        }
    };
    let (folder, size) = metadata()?;
    let call = Call {
        args,
        tab,
        folder,
        size,
    };
    exchange(stream, &call, terminal, out, err)
}

fn exchange(
    mut stream: impl Read + Write,
    call: &Call,
    terminal: bool,
    out: &mut impl Write,
    err: &mut impl Write,
) -> io::Result<Status> {
    let Ok(bytes) = call.encode() else {
        writeln!(err, "xiu: call exceeds 64 KiB")?;
        return Ok(Status::Usage);
    };
    stream.write_all(&bytes)?;
    let mut decoder = Decoder::new(Direction::Answer);
    let (mut stdout, mut stderr) = (Escaped::new(out, terminal), Escaped::new(err, true));
    let mut buf = [0; 8192];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) => return Ok(Status::NoWindow),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(Status::NoWindow),
        };
        let mut rest = &buf[..n];
        while !rest.is_empty() {
            match decoder.push(rest) {
                Progress::NeedMore => break,
                Progress::Message {
                    message: Message::Chunk(chunk),
                    consumed,
                } => {
                    rest = &rest[consumed..];
                    match chunk {
                        Chunk::Out(data) => stdout.push(&data, false)?,
                        Chunk::Err(data) => stderr.push(&data, false)?,
                        Chunk::End(status) if rest.is_empty() => {
                            stdout.push(&[], true)?;
                            stderr.push(&[], true)?;
                            return Ok(status);
                        }
                        Chunk::End(_) => return Ok(Status::Failed),
                    }
                }
                _ => return Ok(Status::Failed),
            }
        }
    }
}

// The server splits at CHUNK_MAX bytes, including inside UTF-8. Keep at most
// three incomplete bytes per channel.
struct Escaped<W> {
    writer: W,
    terminal: bool,
    pending: Vec<u8>,
}

impl<W: Write> Escaped<W> {
    fn new(writer: W, terminal: bool) -> Self {
        Self {
            writer,
            terminal,
            pending: Vec::new(),
        }
    }

    fn push(&mut self, data: &[u8], end: bool) -> io::Result<()> {
        self.pending.extend_from_slice(data);
        let mut safe = String::new();
        let mut chunks = self.pending.utf8_chunks().peekable();
        let mut keep = 0;
        while let Some(chunk) = chunks.next() {
            for c in chunk.valid().chars() {
                let layout = c == '\n' || (!self.terminal && matches!(c, '\t' | '\r'));
                if !layout && xiu_command::unsafe_char(c) {
                    safe.extend(c.escape_default());
                } else {
                    safe.push(c);
                }
            }
            let bad = chunk.invalid();
            if !end
                && chunks.peek().is_none()
                && std::str::from_utf8(bad).is_err_and(|e| e.error_len().is_none())
            {
                keep = bad.len();
            } else {
                for byte in bad {
                    safe.extend(std::ascii::escape_default(*byte).map(char::from));
                }
            }
        }
        self.pending.drain(..self.pending.len() - keep);
        self.writer.write_all(safe.as_bytes())
    }
}
