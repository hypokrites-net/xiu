//! SFTP, version 3, over the two pipes of the system's SSH client. The other side answers what it wants: every length
//! is looked at before it is believed, and an answer that does not fit ends the connection.
use super::names::told;
use super::source::*;
use std::io::{self, Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::Duration;

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const RENAME: u8 = 18;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;
const EXTENDED: u8 = 200;
const EXTENDED_REPLY: u8 = 201;

/// What every server takes in one packet.
const BLOCK: usize = 32 * 1024;
/// The longest answer that is taken.
const LONGEST: usize = 1024 * 1024;
const STATVFS: &[u8] = b"statvfs@openssh.com";

const READING: u32 = 1;
/// Writing, making, and only where nothing is.
const MAKING: u32 = 0x02 | 0x08 | 0x20;
const WRITING: u32 = 0x02;

/// So long an answer may take once the server of files has begun. Before that somebody types a password.
const PATIENCE: Duration = Duration::from_secs(60);

/// What the server says, read beside whoever waits for it: a pipe itself waits for ever.
struct Answers {
    pieces: Receiver<Vec<u8>>,
    piece: Vec<u8>,
    at: usize,
    patience: Option<Duration>,
}

impl Answers {
    fn of(mut from: Box<dyn Read + Send>) -> Done<Self> {
        // A few at most: a server that says more than was asked waits.
        let (tell, pieces) = sync_channel(4);
        let thread = std::thread::Builder::new().name("sftp-in".into());
        thread.spawn(move || {
            let mut piece = vec![0; 64 * 1024];
            loop {
                match from.read(&mut piece) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Ok(0) | Err(_) => break,
                    Ok(n) if tell.send(piece[..n].to_vec()).is_err() => break,
                    Ok(_) => {}
                }
            }
        })?;
        Ok(Self {
            pieces,
            piece: Vec::new(),
            at: 0,
            patience: None,
        })
    }
}

impl Read for Answers {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at == self.piece.len() {
            let next = match self.patience {
                None => self.pieces.recv().ok(),
                Some(patience) => match self.pieces.recv_timeout(patience) {
                    Err(RecvTimeoutError::Timeout) => return Err(io::ErrorKind::TimedOut.into()),
                    next => next.ok(),
                },
            };
            let Some(next) = next else { return Ok(0) };
            (self.piece, self.at) = (next, 0);
        }
        let n = buf.len().min(self.piece.len() - self.at);
        buf[..n].copy_from_slice(&self.piece[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

pub(crate) struct Sftp {
    from: Answers,
    to: Box<dyn Write + Send>,
    next: u32,
    /// What was asked and is not answered, and the answers that nobody has taken yet. A few at most.
    asked: Vec<u32>,
    early: Vec<(u32, u8, Vec<u8>)>,
    /// The file that is read or written now, and its handle.
    open: Option<(Vec<u8>, bool, Vec<u8>)>,
    statvfs: bool,
    /// Nothing can be believed any more.
    broken: bool,
}

/// Reads the parts of an answer.
struct Parts<'a>(&'a [u8]);

impl<'a> Parts<'a> {
    fn take(&mut self, n: usize) -> Done<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n).ok_or_else(odd)?;
        self.0 = rest;
        Ok(head)
    }

    fn number(&mut self) -> Done<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn long(&mut self) -> Done<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn string(&mut self) -> Done<&'a [u8]> {
        let n = self.number()? as usize;
        self.take(n)
    }

    fn facts(&mut self, name: &[u8]) -> Done<Entry> {
        let flags = self.number()?;
        let size = if flags & 1 != 0 {
            Some(self.long()?)
        } else {
            None
        };
        if flags & 2 != 0 {
            self.take(8)?;
        }
        let mode = if flags & 4 != 0 {
            Some(self.number()?)
        } else {
            None
        };
        let mut time = None;
        if flags & 8 != 0 {
            self.number()?;
            time = Some(i64::from(self.number()?));
        }
        if flags & 0x8000_0000 != 0 {
            for _ in 0..self.number()? {
                self.string()?;
                self.string()?;
            }
        }
        let kind = match mode.map(|mode| mode & 0o170_000) {
            Some(0o040_000) => Kind::Folder,
            Some(0o100_000) => Kind::File,
            Some(0o120_000) => Kind::Link,
            _ => Kind::Other,
        };
        Ok(Entry {
            name: name.to_vec(),
            kind,
            size: size.filter(|_| kind == Kind::File),
            time,
            rights: mode.map(|mode| mode & 0o7777),
            hidden: name.starts_with(b"."),
        })
    }
}

fn odd() -> Fault {
    Fault::new(Why::Lost, "The server answered something that is no SFTP.")
}

fn string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// What a status that is no success means.
fn fault(parts: &mut Parts<'_>) -> Fault {
    let Ok(code) = parts.number() else {
        return odd();
    };
    let words = told(
        &String::from_utf8_lossy(parts.string().unwrap_or_default()),
        200,
    );
    match code {
        2 => Fault::new(Why::NotFound, "It is not there."),
        3 => Fault::new(Why::Denied, "Access is denied."),
        6 | 7 => Fault::lost(),
        8 => Fault::new(Why::Unsupported, "The server cannot do this."),
        _ if words.is_empty() => Fault::other("The server could not do it."),
        _ => Fault::other(format!("The server could not do it: {words}")),
    }
}

impl Sftp {
    pub(crate) fn open(from: Box<dyn Read + Send>, to: Box<dyn Write + Send>) -> Done<Self> {
        let mut new = Self {
            from: Answers::of(from)?,
            to,
            next: 0,
            asked: Vec::new(),
            early: Vec::new(),
            open: None,
            statvfs: false,
            broken: false,
        };
        new.packet(INIT, &3u32.to_be_bytes())?;
        new.to.flush()?;
        let (kind, body) = new.answer()?;
        let mut parts = Parts(&body);
        if kind != VERSION || parts.number()? < 3 {
            return Err(odd());
        }
        while !parts.0.is_empty() {
            let name = parts.string()?;
            let value = parts.string()?;
            new.statvfs |= name == STATVFS && value == b"2";
        }
        new.from.patience = Some(PATIENCE);
        Ok(new)
    }

    fn packet(&mut self, kind: u8, body: &[u8]) -> Done<()> {
        if self.broken {
            return Err(Fault::lost());
        }
        let mut whole = Vec::with_capacity(body.len() + 5);
        whole.extend_from_slice(&(body.len() as u32 + 1).to_be_bytes());
        whole.push(kind);
        whole.extend_from_slice(body);
        self.to.write_all(&whole).map_err(|_| self.lose())
    }

    fn lose(&mut self) -> Fault {
        self.broken = true;
        self.open = None;
        Fault::lost()
    }

    fn answer(&mut self) -> Done<(u8, Vec<u8>)> {
        let mut head = [0; 5];
        if self.from.read_exact(&mut head).is_err() {
            return Err(self.lose());
        }
        let length = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        if !(1..=LONGEST).contains(&length) {
            self.lose();
            return Err(odd());
        }
        let mut body = vec![0; length - 1];
        if self.from.read_exact(&mut body).is_err() {
            return Err(self.lose());
        }
        Ok((head[4], body))
    }

    /// Sends a question and gives its number.
    fn ask(&mut self, kind: u8, body: &[u8]) -> Done<u32> {
        self.next = self.next.wrapping_add(1);
        let id = self.next;
        self.packet(kind, &[&id.to_be_bytes(), body].concat())?;
        self.asked.push(id);
        Ok(id)
    }

    /// The answer to question `id`. A server may answer those that were asked together in any order.
    fn reply(&mut self, id: u32) -> Done<(u8, Vec<u8>)> {
        if let Some(at) = self.early.iter().position(|(of, ..)| *of == id) {
            let (_, kind, body) = self.early.swap_remove(at);
            return Ok((kind, body));
        }
        if self.to.flush().is_err() {
            return Err(self.lose());
        }
        loop {
            let (kind, mut body) = self.answer()?;
            let of = body.first_chunk::<4>().map(|of| u32::from_be_bytes(*of));
            let Some(of) = of.filter(|of| self.asked.contains(of)) else {
                self.lose();
                return Err(odd());
            };
            self.asked.retain(|asked| *asked != of);
            body.drain(..4);
            if of == id {
                return Ok((kind, body));
            }
            self.early.push((of, kind, body));
        }
    }

    fn call(&mut self, kind: u8, body: &[u8]) -> Done<(u8, Vec<u8>)> {
        let id = self.ask(kind, body)?;
        self.reply(id)
    }

    /// An answer that fits no question: what follows cannot be believed either.
    fn unfit<T>(&mut self, kind: u8, body: &[u8]) -> Done<T> {
        if kind == STATUS {
            return Err(fault(&mut Parts(body)));
        }
        self.lose();
        Err(odd())
    }

    fn done(&mut self, (kind, body): (u8, Vec<u8>)) -> Done<()> {
        if kind == STATUS && body.starts_with(&[0; 4]) {
            return Ok(());
        }
        self.unfit(kind, &body)
    }

    fn handle(&mut self, kind: u8, body: &[u8]) -> Done<Vec<u8>> {
        let (kind, body) = self.call(kind, body)?;
        if kind != HANDLE {
            return self.unfit(kind, &body);
        }
        let handle = Parts(&body).string()?.to_vec();
        match handle.len() {
            0..=256 => Ok(handle),
            _ => Err(odd()),
        }
    }

    fn file(&mut self, path: &[u8], how: u32) -> Done<Vec<u8>> {
        let write = how != READING;
        if let Some((at, w, handle)) = &self.open
            && at == path
            && *w == write
            && how != MAKING
        {
            return Ok(handle.clone());
        }
        self.close()?;
        let mut body = Vec::new();
        string(&mut body, path);
        body.extend_from_slice(&how.to_be_bytes());
        body.extend_from_slice(&[0; 4]);
        let handle = self.handle(OPEN, &body)?;
        self.open = Some((path.to_vec(), write, handle.clone()));
        Ok(handle)
    }

    fn with_path(&mut self, kind: u8, path: &[u8]) -> Done<(u8, Vec<u8>)> {
        let mut body = Vec::new();
        string(&mut body, path);
        if kind == MKDIR {
            body.extend_from_slice(&[0; 4]);
        }
        self.call(kind, &body)
    }

    fn names(&mut self, handle: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        let mut taken = 0;
        loop {
            let (kind, body) = self.call(READDIR, handle)?;
            let mut parts = Parts(&body);
            if kind == STATUS && body.starts_with(&[0, 0, 0, 1]) {
                return Ok(());
            }
            if kind != NAME {
                return self.unfit(kind, &body);
            }
            let mut batch = Vec::new();
            let count = parts.number()?;
            taken += body.len();
            // One without a name in it could follow another for ever.
            if count == 0 || taken > LONG_LIST {
                return Err(endless());
            }
            for _ in 0..count {
                let name = parts.string()?;
                if name.len() > LONG_NAME {
                    return Err(Fault::other("The server's list has a name without an end."));
                }
                // What `ls` would write. It is not needed.
                parts.string()?;
                let entry = parts.facts(name)?;
                if name != b"." && name != b".." {
                    batch.push(entry);
                }
            }
            if !each(batch) {
                return Ok(());
            }
        }
    }
}

impl Source for Sftp {
    fn first(&mut self) -> Done<Vec<u8>> {
        let (kind, body) = self.with_path(REALPATH, b".")?;
        let mut parts = Parts(&body);
        if kind != NAME || parts.number()? != 1 {
            return self.unfit(kind, &body);
        }
        let path = parts.string()?.to_vec();
        match path.starts_with(b"/") && path.len() <= LONG_NAME {
            true => Ok(path),
            false => Err(odd()),
        }
    }

    fn list(&mut self, path: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        let mut body = Vec::new();
        string(&mut body, path);
        let raw = self.handle(OPENDIR, &body)?;
        let mut handle = Vec::new();
        string(&mut handle, &raw);
        let listed = self.names(&handle, each);
        if !self.broken {
            let closed = self.call(CLOSE, &handle)?;
            self.done(closed)?;
        }
        listed
    }

    fn facts(&mut self, path: &[u8]) -> Done<Entry> {
        let (kind, body) = self.with_path(LSTAT, path)?;
        if kind != ATTRS {
            return self.unfit(kind, &body);
        }
        let name = split(path).map_or(path, |(_, name)| name);
        Parts(&body).facts(name)
    }

    fn read(&mut self, path: &[u8], at: u64, most: usize) -> Done<Vec<u8>> {
        let handle = self.file(path, READING)?;
        let most = most.min(PIECE);
        let mut asked = Vec::new();
        for from in (0..most).step_by(BLOCK) {
            let mut body = Vec::new();
            string(&mut body, &handle);
            body.extend_from_slice(&(at + from as u64).to_be_bytes());
            let size = BLOCK.min(most - from);
            body.extend_from_slice(&(size as u32).to_be_bytes());
            asked.push((self.ask(READ, &body)?, size));
        }
        let mut whole = Vec::new();
        let (mut short, mut wrong) = (false, None);
        // Every answer is taken, so that the next question gets its own.
        for (id, size) in asked {
            let (kind, body) = self.reply(id)?;
            if kind == DATA {
                let data = Parts(&body).string()?;
                if data.len() > size {
                    self.lose();
                    return Err(odd());
                }
                if !short {
                    whole.extend_from_slice(data);
                }
                // What follows a short piece does not belong behind it.
                short |= data.len() < size;
            } else if !(kind == STATUS && body.starts_with(&[0, 0, 0, 1])) {
                let fault = self.unfit::<()>(kind, &body).unwrap_err();
                if fault.why == Why::Lost {
                    return Err(fault);
                }
                wrong.get_or_insert(fault);
            } else {
                short = true;
            }
        }
        match wrong {
            Some(fault) if whole.is_empty() => Err(fault),
            _ => Ok(whole),
        }
    }

    fn make_file(&mut self, path: &[u8]) -> Done<()> {
        match self.file(path, MAKING) {
            // The protocol has no word of its own for this.
            Err(fault) if fault.why == Why::Other && self.facts(path).is_ok() => {
                Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into())
            }
            made => made.map(drop),
        }
    }

    fn write(&mut self, path: &[u8], at: u64, bytes: &[u8]) -> Done<()> {
        let handle = self.file(path, WRITING)?;
        let mut asked = Vec::new();
        for (number, piece) in bytes.chunks(BLOCK).enumerate() {
            let mut body = Vec::new();
            string(&mut body, &handle);
            body.extend_from_slice(&(at + (number * BLOCK) as u64).to_be_bytes());
            string(&mut body, piece);
            asked.push(self.ask(WRITE, &body)?);
        }
        let mut wrong = None;
        for id in asked {
            let answer = self.reply(id)?;
            if let Err(fault) = self.done(answer) {
                wrong.get_or_insert(fault);
            }
        }
        wrong.map_or(Ok(()), Err)
    }

    fn close(&mut self) -> Done<()> {
        let Some((_, _, raw)) = self.open.take() else {
            return Ok(());
        };
        let mut handle = Vec::new();
        string(&mut handle, &raw);
        let answer = self.call(CLOSE, &handle)?;
        self.done(answer)
    }

    fn make_folder(&mut self, path: &[u8]) -> Done<()> {
        let answer = self.with_path(MKDIR, path)?;
        match self.done(answer) {
            Err(fault) if fault.why == Why::Other && self.facts(path).is_ok() => {
                Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into())
            }
            made => made,
        }
    }

    fn rename(&mut self, from: &[u8], to: &[u8]) -> Done<()> {
        self.close()?;
        // Most servers refuse it themselves. Not all do.
        match self.facts(to) {
            Ok(_) => return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into()),
            Err(fault) if fault.why == Why::NotFound => {}
            Err(fault) => return Err(fault),
        }
        let mut body = Vec::new();
        string(&mut body, from);
        string(&mut body, to);
        let answer = self.call(RENAME, &body)?;
        self.done(answer)
    }

    fn delete(&mut self, path: &[u8], folder: bool) -> Done<()> {
        self.close()?;
        let answer = self.with_path(if folder { RMDIR } else { REMOVE }, path)?;
        self.done(answer)
    }

    fn room(&mut self, path: &[u8]) -> Option<u64> {
        if !self.statvfs {
            return None;
        }
        let mut body = Vec::new();
        string(&mut body, STATVFS);
        string(&mut body, path);
        let (kind, body) = self.call(EXTENDED, &body).ok()?;
        if kind != EXTENDED_REPLY {
            return None;
        }
        let mut parts = Parts(&body);
        let _block = parts.long().ok()?;
        let unit = parts.long().ok()?;
        parts.take(16).ok()?;
        parts.long().ok()?.checked_mul(unit)
    }
}

#[cfg(test)]
#[path = "sftp_tests.rs"]
pub(crate) mod tests;
