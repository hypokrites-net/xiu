//! Version 1 of the local command protocol. Each direction starts with one version byte. Each field has a one-byte tag,
//! a little-endian u32 byte count, then exactly that many bytes. One call completes the request. A sequence of Out and
//! Err fields followed by End completes the reply.

use std::time::Duration;

use crate::Status;

pub const VERSION: u8 = 1;
/// Counts the entire encoded call, including the version and both levels of field headers.
pub const CALL_MAX: usize = 64 * 1024;
/// Counts the bytes of an individual Out or Err payload.
pub const CHUNK_MAX: usize = 64 * 1024;
pub const CALL_DEADLINE: Duration = Duration::from_secs(5);

/// The caller supplies time elapsed since connecting.
pub fn is_late(elapsed: Duration) -> bool {
    elapsed > CALL_DEADLINE
}

const HEADER: usize = 5;
const CALL: u8 = 1;
const OUT: u8 = 2;
const ERR: u8 = 3;
const END: u8 = 4;

// Tags inside Call. Arg may repeat and its ordering matters. Unknown extension fields are skipped.
const ARG: u8 = 1;
const TAB: u8 = 2;
const FOLDER: u8 = 3;
const SIZE: u8 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub args: Vec<String>,
    pub tab: Option<u64>,
    pub folder: Vec<u8>,
    /// Columns, then rows.
    pub size: Option<(u16, u16)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chunk {
    Out(Vec<u8>),
    Err(Vec<u8>),
    End(Status),
}

/// Refusals contain no arguments, folders or output bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Version,
    Tag,
    Oversize,
    Overflow,
    Truncated,
    Trailing,
    InvalidField,
    DuplicateField,
    MissingFolder,
    InvalidStatus,
}

fn write_field(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) {
    // Both encoders cap the payload before calling.
    out.push(tag);
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

impl Call {
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let mut out = vec![VERSION, CALL, 0, 0, 0, 0];
        let mut field = |tag, bytes: &[u8]| {
            let len = HEADER.checked_add(bytes.len()).ok_or(Error::Overflow)?;
            if len > CALL_MAX - out.len() {
                return Err(Error::Oversize);
            }
            write_field(&mut out, tag, bytes);
            Ok(())
        };
        for arg in &self.args {
            field(ARG, arg.as_bytes())?;
        }
        if let Some(tab) = self.tab {
            field(TAB, &tab.to_le_bytes())?;
        }
        field(FOLDER, &self.folder)?;
        if let Some((cols, rows)) = self.size {
            let [c0, c1] = cols.to_le_bytes();
            let [r0, r1] = rows.to_le_bytes();
            field(SIZE, &[c0, c1, r0, r1])?;
        }
        let payload_len = (out.len() - 1 - HEADER) as u32;
        out[2..2 + 4].copy_from_slice(&payload_len.to_le_bytes());
        Ok(out)
    }
}

/// Writes the version with the first chunk. Concatenate successive results in order.
#[derive(Default)]
pub struct AnswerEncoder {
    started: bool,
    ended: bool,
}

impl AnswerEncoder {
    pub fn encode(&mut self, chunk: &Chunk) -> Result<Vec<u8>, Error> {
        if self.ended {
            return Err(Error::Trailing);
        }
        let code;
        let (tag, bytes): (u8, &[u8]) = match chunk {
            Chunk::Out(bytes) => (OUT, bytes),
            Chunk::Err(bytes) => (ERR, bytes),
            Chunk::End(Status::NoWindow) => return Err(Error::InvalidStatus),
            Chunk::End(status) => {
                code = [status.code()];
                (END, &code)
            }
        };
        if bytes.len() > CHUNK_MAX {
            return Err(Error::Oversize);
        }
        let mut out = Vec::with_capacity(1 + HEADER + bytes.len());
        if !self.started {
            out.push(VERSION);
            self.started = true;
        }
        write_field(&mut out, tag, bytes);
        self.ended = tag == END;
        Ok(out)
    }
}

// Reject lengths that would overflow a 32-bit frame offset even on a 64-bit host.
fn field_len([_, a, b, c, d]: [u8; HEADER]) -> Result<usize, Error> {
    u32::from_le_bytes([a, b, c, d])
        .checked_add(HEADER as u32)
        .map(|n| n as usize)
        .ok_or(Error::Overflow)
}

fn decode_call(mut bytes: &[u8]) -> Result<Call, Error> {
    let mut args = Vec::new();
    let mut tab = None;
    let mut folder = None;
    let mut size = None;
    while !bytes.is_empty() {
        let header = *bytes.first_chunk().ok_or(Error::Truncated)?;
        let (field, rest) = bytes
            .split_at_checked(field_len(header)?)
            .ok_or(Error::Truncated)?;
        bytes = rest;
        let value = &field[HEADER..];
        match header[0] {
            ARG => args.push(
                str::from_utf8(value)
                    .map_err(|_| Error::InvalidField)?
                    .to_owned(),
            ),
            TAB if tab.is_none() => {
                tab = Some(u64::from_le_bytes(
                    value.try_into().map_err(|_| Error::InvalidField)?,
                ));
            }
            FOLDER if folder.is_none() => folder = Some(value.to_vec()),
            SIZE if size.is_none() => {
                let &[a, b, c, d] = value else {
                    return Err(Error::InvalidField);
                };
                size = Some((u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d])));
            }
            TAB | FOLDER | SIZE => return Err(Error::DuplicateField),
            _ => {}
        }
    }
    Ok(Call {
        args,
        tab,
        folder: folder.ok_or(Error::MissingFolder)?,
        size,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Call,
    Answer,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Call(Call),
    Chunk(Chunk),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Progress {
    /// All supplied bytes were consumed. Provide more, or call Decoder::finish at EOF.
    NeedMore,
    /// A whole message. Pass the unconsumed suffix to push again.
    Message {
        message: Message,
        consumed: usize,
    },
    /// An empty push after a complete call or End.
    Finished,
    Refused(Error),
}

/// Keeps at most one bounded frame, even when a read contains many reply chunks.
pub struct Decoder {
    direction: Direction,
    version_seen: bool,
    frame: Vec<u8>,
    ended: bool,
    refused: Option<Error>,
}

impl Decoder {
    pub fn new(direction: Direction) -> Self {
        Self {
            direction,
            version_seen: false,
            frame: Vec::new(),
            ended: false,
            refused: None,
        }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Progress {
        if let Some(error) = self.refused {
            return Progress::Refused(error);
        }
        match self.read(bytes) {
            Ok(progress) => progress,
            Err(error) => {
                self.refused = Some(error);
                Progress::Refused(error)
            }
        }
    }

    /// Signal EOF so an incomplete prefix can be distinguished from a fragmented read.
    pub fn finish(&mut self) -> Result<(), Error> {
        if let Some(error) = self.refused {
            return Err(error);
        }
        if !self.ended {
            self.refused = Some(Error::Truncated);
            return Err(Error::Truncated);
        }
        Ok(())
    }

    fn read(&mut self, mut rest: &[u8]) -> Result<Progress, Error> {
        if self.ended {
            return if rest.is_empty() {
                Ok(Progress::Finished)
            } else {
                Err(Error::Trailing)
            };
        }
        let supplied = rest.len();
        if !self.version_seen {
            let Some((&version, tail)) = rest.split_first() else {
                return Ok(Progress::NeedMore);
            };
            if version != VERSION {
                return Err(Error::Version);
            }
            self.version_seen = true;
            rest = tail;
        }

        let n = HEADER.saturating_sub(self.frame.len()).min(rest.len());
        self.frame.extend_from_slice(&rest[..n]);
        rest = &rest[n..];
        let Some(&header) = self.frame.first_chunk() else {
            return Ok(Progress::NeedMore);
        };
        let len = field_len(header)?;
        let tag = header[0];
        match (self.direction, tag) {
            (Direction::Call, CALL) if len > CALL_MAX - 1 => return Err(Error::Oversize),
            (Direction::Answer, OUT | ERR) if len - HEADER > CHUNK_MAX => {
                return Err(Error::Oversize);
            }
            (Direction::Answer, END) if len != HEADER + 1 => return Err(Error::InvalidField),
            (Direction::Call, CALL) | (Direction::Answer, OUT | ERR | END) => {}
            _ => return Err(Error::Tag),
        }
        let n = (len - self.frame.len()).min(rest.len());
        self.frame.extend_from_slice(&rest[..n]);
        rest = &rest[n..];
        if self.frame.len() != len {
            return Ok(Progress::NeedMore);
        }
        if matches!(tag, CALL | END) && !rest.is_empty() {
            return Err(Error::Trailing);
        }
        let value = &self.frame[HEADER..];
        let message = match tag {
            CALL => Message::Call(decode_call(value)?),
            OUT => Message::Chunk(Chunk::Out(value.to_vec())),
            ERR => Message::Chunk(Chunk::Err(value.to_vec())),
            END => {
                let status = Status::try_from(value[0]).map_err(|_| Error::InvalidStatus)?;
                if status == Status::NoWindow {
                    return Err(Error::InvalidStatus);
                }
                Message::Chunk(Chunk::End(status))
            }
            _ => return Err(Error::Tag),
        };
        self.ended = matches!(tag, CALL | END);
        self.frame.clear();
        Ok(Progress::Message {
            message,
            consumed: supplied - rest.len(),
        })
    }
}
