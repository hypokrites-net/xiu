//! D-Bus version 1. Validate the entire envelope and body before dispatch,
//! including variants a future bus may add to the header.
use std::io::{self, ErrorKind, Read, Result, Write};

pub(super) const BUS: &str = "org.freedesktop.DBus";
pub(super) const PROPS: &str = "org.freedesktop.DBus.Properties";
const LIMIT: usize = 1024 * 1024;
pub(super) fn bad() -> io::Error {
    ErrorKind::InvalidData.into()
}
pub(super) fn check(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(bad()) }
}

#[derive(Default)]
pub(super) struct Bytes(pub Vec<u8>);
impl Bytes {
    pub fn align(&mut self, n: usize) {
        self.0.resize(self.0.len().next_multiple_of(n), 0)
    }
    pub fn u(&mut self, v: u32) {
        self.align(4);
        self.0.extend(v.to_le_bytes())
    }
    pub fn i(&mut self, v: i32) {
        self.u(v as u32)
    }
    pub fn double(&mut self, v: f64) {
        self.align(8);
        self.0.extend(v.to_le_bytes())
    }
    pub fn string(&mut self, v: &str) {
        if self.0.len() > LIMIT {
            return;
        }
        if v.len() > LIMIT {
            self.0.resize(LIMIT + 1, 0);
            return;
        }
        self.u(v.len() as u32);
        self.0
            .extend(v.bytes().map(|b| if b == 0 { b' ' } else { b }));
        self.0.push(0)
    }
    pub fn sig(&mut self, v: &str) {
        self.0.push(v.len() as u8);
        self.0.extend(v.bytes());
        self.0.push(0)
    }
    pub fn object(&mut self, name: &str, path: &str) {
        self.align(8);
        self.string(name);
        self.string(path)
    }
    pub fn array(&mut self, align: usize, fill: impl FnOnce(&mut Self)) {
        self.u(0);
        let end = self.0.len();
        self.align(align);
        let start = self.0.len();
        fill(self);
        let n = self.0.len().saturating_sub(start) as u32;
        self.0[end - 4..end].copy_from_slice(&n.to_le_bytes());
    }
    fn field(&mut self, id: u8, sig: &str) {
        self.align(8);
        self.0.push(id);
        self.sig(sig)
    }
}

fn parts(name: &str, bus: bool) -> bool {
    let unique = bus && name.starts_with(':');
    let s = if unique { &name[1..] } else { name };
    name.len() <= 255
        && s.contains('.')
        && s.split('.').all(|part| {
            !part.is_empty()
                && (unique || !part.as_bytes()[0].is_ascii_digit())
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || bus && b == b'-')
        })
}
pub fn unique(s: &str) -> bool {
    s.starts_with(':') && parts(s, true)
}
fn path(s: &str) -> bool {
    s == "/"
        || s.strip_prefix('/').is_some_and(|p| {
            p.split('/')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        })
}

#[derive(Clone, Copy)]
pub(super) struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
    big: bool,
}
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let start = self.at;
        self.at = start.checked_add(n).ok_or_else(bad)?;
        self.data.get(start..self.at).ok_or_else(bad)
    }
    pub fn done(&self) -> bool {
        self.at == self.data.len()
    }
    pub fn align(&mut self, n: usize) -> Result<()> {
        check(
            self.take(self.at.next_multiple_of(n) - self.at)?
                .iter()
                .all(|&b| b == 0),
        )
    }
    pub fn u(&mut self) -> Result<u32> {
        self.align(4)?;
        let v = self.take(4)?.try_into().map_err(|_| bad())?;
        Ok(if self.big {
            u32::from_be_bytes(v)
        } else {
            u32::from_le_bytes(v)
        })
    }
    pub fn i(&mut self) -> Result<i32> {
        Ok(self.u()? as i32)
    }
    fn text(&mut self, n: usize) -> Result<&'a str> {
        let bytes = self.take(n)?;
        check(self.take(1)? == [0] && !bytes.contains(&0))?;
        std::str::from_utf8(bytes).map_err(|_| bad())
    }
    pub fn string(&mut self) -> Result<&'a str> {
        let n = self.u()?;
        self.text(n as usize)
    }
    pub fn sig(&mut self) -> Result<&'a str> {
        let n = self.take(1)?[0];
        self.text(n as usize)
    }
    pub fn array(&mut self, align: usize) -> Result<Self> {
        let n = self.u()?;
        self.align(align)?;
        let at = self.at;
        self.take(n as usize)?;
        Ok(Self {
            data: &self.data[..self.at],
            at,
            big: self.big,
        })
    }
    pub fn skip(&mut self, sig: &str) -> Result<()> {
        self.variant(sig, 32, true)
    }
    fn variant(&mut self, sig: &str, depth: u8, read: bool) -> Result<()> {
        let mut s = sig.as_bytes();
        self.value(&mut s, depth, read, false)?;
        check(s.is_empty())
    }
    fn sequence(&mut self, sig: &str, depth: u8, read: bool) -> Result<()> {
        let mut s = sig.as_bytes();
        while !s.is_empty() {
            self.value(&mut s, depth, read, false)?
        }
        Ok(())
    }
    // Walking the signature without consuming data also checks empty arrays.
    fn value(&mut self, s: &mut &[u8], depth: u8, read: bool, element: bool) -> Result<()> {
        let depth = depth.checked_sub(1).ok_or_else(bad)?;
        let (&k, tail) = s.split_first().ok_or_else(bad)?;
        *s = tail;
        let width = alignment(k)?;
        if read {
            self.align(width)?
        }
        match k {
            b'a' => {
                let start = *s;
                let align = alignment(*s.first().ok_or_else(bad)?)?;
                self.value(s, depth, false, true)?;
                if read {
                    let mut array = self.array(align)?;
                    while !array.done() {
                        let mut part = start;
                        array.value(&mut part, depth, true, true)?
                    }
                }
            }
            b'(' => {
                self.value(s, depth, read, false)?;
                while s.first() != Some(&b')') {
                    self.value(s, depth, read, false)?
                }
                *s = &s[1..];
            }
            b'{' => {
                check(element && s.first().is_some_and(|k| b"ybnqiuxtdsogh".contains(k)))?;
                self.value(s, depth, read, false)?;
                self.value(s, depth, read, false)?;
                check(s.first() == Some(&b'}'))?;
                *s = &s[1..];
            }
            _ if !read => (),
            b'v' => {
                let sig = self.sig()?;
                self.variant(sig, depth, true)?
            }
            b'g' => {
                let sig = self.sig()?;
                self.sequence(sig, depth, false)?
            }
            b's' => {
                self.string()?;
            }
            b'o' => check(path(self.string()?))?,
            b'b' => check(self.u()? <= 1)?,
            b'h' => return Err(bad()), // no file descriptor negotiation
            _ => {
                self.take(width)?;
            }
        }
        Ok(())
    }
}
fn alignment(k: u8) -> Result<usize> {
    match k {
        b'y' | b'g' | b'v' => Ok(1),
        b'n' | b'q' => Ok(2),
        b'i' | b'u' | b'h' | b'b' | b'a' | b'o' | b's' => Ok(4),
        b'x' | b't' | b'd' | b'(' | b'{' => Ok(8),
        _ => Err(bad()),
    }
}

#[derive(Default)]
pub(super) struct Message {
    pub kind: u8,
    pub flags: u8,
    pub serial: u32,
    pub reply: u32,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub error: String,
    pub destination: String,
    pub sender: String,
    pub signature: String,
    pub body: Bytes,
    big: bool,
}
impl Message {
    pub fn call(dest: &str, path: &str, interface: &str, member: &str, sig: &str) -> Self {
        Self {
            kind: 1,
            destination: dest.into(),
            path: path.into(),
            interface: interface.into(),
            member: member.into(),
            signature: sig.into(),
            ..Self::default()
        }
    }
    pub fn signal(path: &str, interface: &str, member: &str, sig: &str) -> Self {
        Self {
            kind: 4,
            flags: 1,
            ..Self::call("", path, interface, member, sig)
        }
    }
    pub fn answer(&self, sig: &str) -> Self {
        Self {
            kind: 2,
            flags: 1,
            reply: self.serial,
            destination: self.sender.clone(),
            signature: sig.into(),
            ..Self::default()
        }
    }
    pub fn failure(&self, error: &str) -> Self {
        let mut m = self.answer("s");
        m.kind = 3;
        m.error = format!("org.freedesktop.DBus.Error.{error}");
        m.body.string(error);
        m
    }
    pub fn cursor(&self) -> Cursor<'_> {
        Cursor {
            data: &self.body.0,
            at: 0,
            big: self.big,
        }
    }
    pub fn send(&self, w: &mut impl Write, serial: u32) -> Result<()> {
        let mut b = Bytes(vec![b'l', self.kind, self.flags, 1]);
        b.u(self.body.0.len() as u32);
        b.u(serial);
        b.u(0);
        for (id, value) in [
            (1, &self.path),
            (2, &self.interface),
            (3, &self.member),
            (4, &self.error),
            (6, &self.destination),
            (7, &self.sender),
        ] {
            if !value.is_empty() {
                b.field(id, if id == 1 { "o" } else { "s" });
                b.string(value)
            }
        }
        if self.reply != 0 {
            b.field(5, "u");
            b.u(self.reply)
        }
        if !self.signature.is_empty() {
            b.field(8, "g");
            b.sig(&self.signature)
        }
        let n = (b.0.len() - 16) as u32;
        b.0[12..16].copy_from_slice(&n.to_le_bytes());
        b.align(8);
        check(b.0.len() + self.body.0.len() <= LIMIT)?;
        w.write_all(&b.0)?;
        w.write_all(&self.body.0)
    }
    pub fn read(r: &mut impl Read) -> Result<Self> {
        let mut head = [0; 16];
        r.read_exact(&mut head)?;
        check(matches!(head[0], b'l' | b'B') && (1..=4).contains(&head[1]) && head[3] == 1)?;
        let big = head[0] == b'B';
        let mut h = Cursor {
            data: &head,
            at: 4,
            big,
        };
        let n = h.u()? as usize;
        let serial = h.u()?;
        let len = h.u()? as usize;
        check(serial != 0 && len <= 65536 && n <= LIMIT - 16 - len.next_multiple_of(8))?;
        let mut fields = vec![0; len.next_multiple_of(8)];
        r.read_exact(&mut fields)?;
        check(fields[len..].iter().all(|&b| b == 0))?;
        let mut h = Cursor {
            data: &fields[..len],
            at: 0,
            big,
        };
        let mut m = Self {
            kind: head[1],
            flags: head[2],
            big,
            serial,
            ..Self::default()
        };
        let mut seen = [false; 256];
        while !h.done() {
            h.align(8)?;
            let id = h.take(1)?[0] as usize;
            check(id != 0 && !std::mem::replace(&mut seen[id], true))?;
            let sig = h.sig()?;
            match (id, sig) {
                (1, "o") => {
                    m.path = h.string()?.into();
                    check(path(&m.path))?
                }
                (2, "s") => {
                    m.interface = h.string()?.into();
                    check(parts(&m.interface, false))?
                }
                (3, "s") => {
                    let v = h.string()?;
                    check(
                        !v.is_empty()
                            && v.len() <= 255
                            && !v.as_bytes()[0].is_ascii_digit()
                            && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                    )?;
                    m.member = v.into()
                }
                (4, "s") => {
                    m.error = h.string()?.into();
                    check(parts(&m.error, false))?
                }
                (5, "u") => {
                    m.reply = h.u()?;
                    check(m.reply != 0)?
                }
                (6, "s") => {
                    m.destination = h.string()?.into();
                    check(parts(&m.destination, true))?
                }
                (7, "s") => {
                    m.sender = h.string()?.into();
                    check(unique(&m.sender) || m.sender == BUS)?
                }
                (8, "g") => m.signature = h.sig()?.into(),
                (9, "u") => check(h.u()? == 0)?,
                (1..=9, _) => return Err(bad()),
                _ => h.skip(sig)?,
            }
        }
        check(match m.kind {
            1 => seen[1] && seen[3],
            2 => seen[5],
            3 => seen[4] && seen[5],
            _ => seen[1] && seen[2] && seen[3],
        })?;
        m.body.0.resize(n, 0);
        r.read_exact(&mut m.body.0)?;
        let mut body = m.cursor();
        body.sequence(&m.signature, 32, true)?;
        check(body.done())?;
        Ok(m)
    }
}
