//! The exact form of a recorded session. A newline commits a frame, even when the file ends in an escape or in the
//! middle of a UTF-8 character.

use std::io::{self, BufRead, Read};

use crate::{Config, TabKind, Term};

/// Maximum bytes per recording file, including its frame delimiters.
/// This also leaves room for a styled dump of the emulator's largest grid.
pub const LIMIT: usize = 128 << 20;

pub struct Frame {
    pub kind: String,
    pub data: Vec<u8>,
}

/// Reads one complete frame. EOF, including an unfinished final line, ends the recording.
pub fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<Frame>> {
    let mut line = Vec::new();
    reader.take(LIMIT as u64 + 1).read_until(b'\n', &mut line)?;
    if line.len() > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "recording frame exceeds limit",
        ));
    }
    if !line.ends_with(b"\n") {
        return Ok(None);
    }
    parse_frame(&line)
        .map(Some)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid recording frame"))
}

fn parse_frame(line: &[u8]) -> Option<Frame> {
    let line = str::from_utf8(line).ok()?.strip_suffix('\n')?;
    let line = line.strip_suffix('\r').unwrap_or(line);
    let (time, rest) = line.strip_prefix("{\"t\":")?.split_once(",\"k\":\"")?;
    let (kind, data) = rest.split_once("\",\"d\":\"")?;
    if !time.parse::<f64>().ok()?.is_finite() || !kind.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let mut chars = data.strip_suffix("\"}")?.chars();
    let binary = matches!(kind, "o" | "i" | "a");
    let mut data = Vec::new();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                '\\' => data.push(b'\\'),
                '"' => data.push(b'"'),
                'u' => {
                    let mut code = 0;
                    for _ in 0..4 {
                        code = code * 16 + chars.next()?.to_digit(16)?;
                    }
                    if binary {
                        data.push(u8::try_from(code).ok()?);
                    } else {
                        data.extend_from_slice(
                            char::from_u32(code)?.encode_utf8(&mut [0; 4]).as_bytes(),
                        );
                    }
                }
                _ => return None,
            },
            '"' | '\0'..='\u{1f}' => return None,
            c if binary && !c.is_ascii() => return None,
            c => data.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    Some(Frame {
        kind: kind.into(),
        data,
    })
}

/// The emulator as recording and replay use it. Its answers and window events are unused here.
pub struct Screen(Term);

impl Screen {
    pub fn new(inbox: bool, cols: u16, rows: u16) -> Self {
        Self(Term::new(Config {
            cols: cols.into(),
            rows: rows.into(),
            kind: if inbox {
                TabKind::ConptyInbox
            } else {
                TabKind::Program
            },
            ..Config::default()
        }))
    }

    pub fn advance(&mut self, bytes: &[u8]) {
        self.0.advance(bytes);
        self.0.take_replies();
        self.0.take_events();
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.0.resize(cols.into(), rows.into());
    }

    pub fn dump(&self) -> String {
        self.0.dump()
    }
}

fn size(text: &str) -> Option<(u16, u16)> {
    let (cols, rows) = text.split_once('x')?;
    Some((cols.parse().ok()?, rows.parse().ok()?))
}

/// Replays the latest session's visible screen. A checkpoint (`p`) supplies the screen directly
/// after compaction, while uncompact recordings use output (`o`) and the recorded geometry.
pub fn replay(mut reader: impl BufRead) -> io::Result<Option<String>> {
    let mut screen = None;
    let mut checkpoint = None;
    let mut modern = false;
    while let Some(Frame { kind, data }) = read_frame(&mut reader)? {
        let text = || str::from_utf8(&data).unwrap_or_default();
        match kind.as_str() {
            "b" => {
                if let Some((host, dims)) = text().split_once(' ')
                    && let Some((cols, rows)) = size(dims)
                {
                    screen = Some(Screen::new(host == "inbox", cols, rows));
                    checkpoint = None;
                    modern = true;
                }
            }
            "s" if !modern => {
                // Some recordings only name the starting size in the session note.
                let (cols, rows) = text()
                    .split_once(", flags 0x")
                    .and_then(|(prefix, _)| prefix.rsplit_once(", "))
                    .and_then(|(_, dims)| size(dims))
                    .unwrap_or((120, 30));
                screen = Some(Screen::new(!text().contains(", OpenConsole "), cols, rows));
            }
            "o" => screen
                .get_or_insert_with(|| Screen::new(true, 120, 30))
                .advance(&data),
            "r" => {
                if let Some((cols, rows)) = size(text()) {
                    screen
                        .get_or_insert_with(|| Screen::new(true, 120, 30))
                        .resize(cols, rows);
                }
            }
            "p" => {
                checkpoint = Some(String::from_utf8(data).expect("text frame is UTF-8"));
                modern = true;
            }
            _ => {}
        }
    }
    Ok(checkpoint.or_else(|| screen.map(|screen| screen.dump())))
}
