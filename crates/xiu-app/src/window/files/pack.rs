//! Zip archives, packed and unpacked through what every place can do: read a file from somewhere in it and write one
//! from its start. So it works on this computer, over SFTP and FTP and on a share alike. An archive is written under
//! another name until it is whole, and what is unpacked goes into a new folder: nothing is written over. A name in an
//! archive is somebody's words, as a name from a server is: one that leads out of the folder is not unpacked.
//!
//! Only the short form of the archive is written and read: up to 65,535 things and 4 GB. What is larger is told.
use super::*;
use miniz_oxide::deflate::core::{
    CompressorOxide, TDEFLFlush, TDEFLStatus, compress, create_comp_flags_from_zip_params,
};
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const DESCRIPTOR: u32 = 0x0807_4b50;
/// What the short form can say.
const THINGS: usize = 65_535;
const LARGEST: u64 = u32::MAX as u64;
/// The list at the end of an archive is not believed to be longer.
const LIST: u64 = 64 << 20;
/// No way of packing makes a file so many times smaller. What says more of itself is made to fill a disk.
const SMALLER: u64 = 1100;
/// The name is written in UTF-8, and the sizes of a file stand behind it.
const UTF8: u16 = 0x0800;
const SIZES_BEHIND: u16 = 0x0008;
const LOCKED: u16 = 0x0001;
/// So many folders one archive may make. Folders have no size, so the sizes that it says do not bound them.
const FOLDERS: usize = 100_000;

const SUMS: [u32; 256] = {
    let mut sums = [0u32; 256];
    let mut at = 0;
    while at < 256 {
        let mut sum = at as u32;
        let mut bit = 0;
        while bit < 8 {
            sum = if sum & 1 != 0 {
                0xedb8_8320 ^ (sum >> 1)
            } else {
                sum >> 1
            };
            bit += 1;
        }
        sums[at] = sum;
        at += 1;
    }
    sums
};

/// The check sum of an archive (CRC-32), over `bytes` after what gave `sum`.
pub(super) fn sum(sum: u32, bytes: &[u8]) -> u32 {
    let mut sum = !sum;
    for byte in bytes {
        sum = SUMS[usize::from((sum as u8) ^ byte)] ^ (sum >> 8);
    }
    !sum
}

/// It cannot go on: the job ends, or this one thing is told and left.
enum Stop {
    Halt(Halt),
    Told(Vec<u8>, String),
}

impl From<Halt> for Stop {
    fn from(halt: Halt) -> Self {
        Self::Halt(halt)
    }
}

fn told<T>(about: &[u8], why: &str) -> Result<T, Stop> {
    Err(Stop::Told(about.to_vec(), why.into()))
}

/// A lost connection ends the job, anything else is told of `about`.
fn done<T>(about: &[u8], result: Done<T>) -> Result<T, Stop> {
    result.map_err(|fault| match fault.why {
        Why::Lost => Stop::Halt(Halt::Lost(fault)),
        _ => Stop::Told(about.to_vec(), fault.words),
    })
}

/// One thing in an archive, as the list at its end says it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Packed {
    name: Vec<u8>,
    flags: u16,
    /// 0 is as it is, 8 is deflate.
    method: u16,
    when: (u16, u16),
    sum: u32,
    packed: u64,
    size: u64,
    /// What Unix says it is, where the archive tells.
    mode: u32,
    at: u64,
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// The time as an archive keeps it: the day and the clock of this place, in steps of two seconds, from 1980 on.
fn dos_time(time: Option<i64>) -> (u16, u16) {
    let Some(time) = time else {
        return (0, 0x21);
    };
    let local = time.saturating_add(i64::from(xiu_core::stamp::local_offset(time)));
    let (year, month, day) = xiu_core::stamp::civil_from_days(local.div_euclid(86_400));
    if !(1980..=2107).contains(&year) {
        return (0, 0x21);
    }
    let of_day = local.rem_euclid(86_400) as u32;
    let clock = (of_day / 3600) << 11 | (of_day % 3600 / 60) << 5 | (of_day % 60 / 2);
    let date = ((year - 1980) as u32) << 9 | month << 5 | day;
    (clock as u16, date as u16)
}

fn head(of: &Packed, central: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(46 + of.name.len());
    let folder = of.name.ends_with(b"/");
    out.extend(if central { CENTRAL } else { LOCAL }.to_le_bytes());
    if central {
        out.extend(20u16.to_le_bytes());
    }
    out.extend(20u16.to_le_bytes());
    out.extend(of.flags.to_le_bytes());
    out.extend(of.method.to_le_bytes());
    out.extend(of.when.0.to_le_bytes());
    out.extend(of.when.1.to_le_bytes());
    // In front of a file they are not known yet, and stand behind it.
    let known = central || folder;
    for number in [u64::from(of.sum), of.packed, of.size] {
        out.extend((if known { number as u32 } else { 0 }).to_le_bytes());
    }
    out.extend((of.name.len() as u16).to_le_bytes());
    out.extend(0u16.to_le_bytes());
    if central {
        out.extend([0; 6]);
        out.extend((if folder { 0x10u32 } else { 0 }).to_le_bytes());
        out.extend((of.at as u32).to_le_bytes());
    }
    out.extend(&of.name);
    out
}

/// The list at the end of an archive, from its last bytes `tail` and with what reads the bytes before them.
fn listed(
    size: u64,
    tail: &[u8],
    read: &mut dyn FnMut(u64, u64) -> Result<Vec<u8>, Stop>,
) -> Result<Vec<Packed>, String> {
    let damaged = || "it is no zip archive, or it is damaged".to_owned();
    let long = || "it has the long form of very large archives, which is not read here".to_owned();
    let end = (0..=tail.len().saturating_sub(22))
        .rev()
        .find(|at| tail.len() >= 22 && u32_at(tail, *at) == END)
        .ok_or_else(damaged)?;
    let count = usize::from(u16_at(tail, end + 10));
    let (long_list, list_at) = (u32_at(tail, end + 12), u32_at(tail, end + 16));
    if count == THINGS || long_list == u32::MAX || list_at == u32::MAX {
        return Err(long());
    }
    let (long_list, list_at) = (u64::from(long_list), u64::from(list_at));
    if long_list > LIST || list_at + long_list > size {
        return Err(damaged());
    }
    let list = match read(list_at, long_list) {
        Ok(list) => list,
        Err(Stop::Told(_, why)) => return Err(why),
        Err(Stop::Halt(_)) => return Err(String::new()),
    };
    let mut all = Vec::with_capacity(count);
    let mut at = 0;
    for _ in 0..count {
        if list.len() < at + 46 || u32_at(&list, at) != CENTRAL {
            return Err(damaged());
        }
        let lengths = [28, 30, 32].map(|field| usize::from(u16_at(&list, at + field)));
        let name = list
            .get(at + 46..at + 46 + lengths[0])
            .ok_or_else(damaged)?;
        let (packed, size) = (u32_at(&list, at + 20), u32_at(&list, at + 24));
        let from = u32_at(&list, at + 42);
        if packed == u32::MAX || size == u32::MAX || from == u32::MAX {
            return Err(long());
        }
        all.push(Packed {
            name: name.to_vec(),
            flags: u16_at(&list, at + 8),
            method: u16_at(&list, at + 10),
            when: (u16_at(&list, at + 12), u16_at(&list, at + 14)),
            sum: u32_at(&list, at + 16),
            packed: u64::from(packed),
            size: u64::from(size),
            mode: u32_at(&list, at + 38) >> 16,
            at: u64::from(from),
        });
        at += 46 + lengths.iter().sum::<usize>();
    }
    Ok(all)
}

/// The steps of a name in an archive that can be a path in the folder, or why it cannot.
fn steps(name: &[u8], windows: bool) -> Result<Vec<&[u8]>, &'static str> {
    if std::str::from_utf8(name).is_err() {
        return Err("its name is written in letters that are not read here");
    }
    // Whoever made the archive chose its names, and a server that runs Windows takes this for a step.
    if name.contains(&b'\\') {
        return Err("its name has a backslash, which leads elsewhere on some computers");
    }
    let name = name.strip_suffix(b"/").unwrap_or(name);
    let steps: Vec<&[u8]> = name.split(|byte| *byte == b'/').collect();
    if steps.len() > DEEP {
        return Err("it lies too deep");
    }
    match steps.iter().find_map(|step| refused(step, windows)) {
        Some(why) => Err(why),
        None => Ok(steps),
    }
}

/// What is written to one file, from its start on. A place that does one thing at a time gets much at once.
struct Out<'a> {
    work: &'a Work<'a>,
    path: Vec<u8>,
    at: u64,
    kept: Vec<u8>,
    turn: usize,
}

impl<'a> Out<'a> {
    fn new(work: &'a Work<'a>, path: Vec<u8>) -> Self {
        let to = work.to.as_ref().unwrap();
        let turn = match work.from.same(to) && to.at.not_secret() {
            true => TURN,
            false => PIECE,
        };
        Self {
            work,
            path,
            at: 0,
            kept: Vec::new(),
            turn,
        }
    }

    /// Where the next byte will stand.
    fn end(&self) -> u64 {
        self.at + self.kept.len() as u64
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), Stop> {
        self.kept.extend_from_slice(bytes);
        if self.kept.len() >= self.turn {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), Stop> {
        let to = self.work.to.as_ref().unwrap();
        for piece in std::mem::take(&mut self.kept).chunks(PIECE) {
            self.work.go()?;
            done(&self.path, to.lock().write(&self.path, self.at, piece))?;
            self.at += piece.len() as u64;
        }
        Ok(())
    }
}

impl Work<'_> {
    /// A name in `into` that nothing has: `name` itself, or with a number.
    fn free(&self, into: &[u8], name: &[u8]) -> Result<Option<Vec<u8>>, Halt> {
        let to = self.to.as_ref().unwrap();
        if let Some(why) = refused(name, to.at.windows_names()) {
            self.tell(name, why);
            return Ok(None);
        }
        let path = join(into, name);
        let there = to.lock().facts(&path);
        match there {
            Ok(_) => self.other_name(into, name),
            Err(fault) if fault.why == Why::NotFound => Ok(Some(name.to_vec())),
            Err(fault) => self.check(&path, Err(fault)),
        }
    }

    /// What an earlier run of this job began and could not take away, because the connection had gone.
    fn clear_halves(&self) -> Result<(), Halt> {
        let to = self.to.as_ref().unwrap();
        let halves: Vec<Vec<u8>> = self.job.memory().parts.keys().cloned().collect();
        for half in halves {
            let gone = to.lock().delete(&half, false);
            if matches!(&gone, Err(fault) if fault.why == Why::Lost) {
                self.check(&half, gone)?;
            }
            self.job.memory().parts.remove(&half);
        }
        Ok(())
    }

    /// What was begun and is not whole goes. If the connection has gone with it, it is remembered, and goes when
    /// somebody goes on or gives up.
    fn give_up(&self, path: &[u8], stop: Stop) -> Result<(), Halt> {
        let to = self.to.as_ref().unwrap();
        let _ = self.from.lock().close();
        if matches!(&stop, Stop::Halt(Halt::Lost(_))) {
            let half = Entry {
                name: Vec::new(),
                kind: Kind::File,
                size: None,
                time: None,
                rights: None,
                hidden: false,
            };
            let kept = (path.to_vec(), half);
            self.job.memory().parts.insert(path.to_vec(), kept);
        } else {
            let mut to = to.lock();
            let _ = to.close();
            let _ = to.delete(path, false);
        }
        match stop {
            Stop::Halt(halt) => Err(halt),
            Stop::Told(about, why) => {
                self.tell(&about, &why);
                Ok(())
            }
        }
    }

    /// All of `items` in one archive in the folder `into`.
    pub(super) fn zip(&self, items: &[Vec<u8>], into: &[u8]) -> Result<(), Halt> {
        let to = self.to.as_ref().unwrap();
        self.clear_halves()?;
        let stem = match items {
            [one] => split(one).map_or(&b"Archive"[..], |(_, name)| name),
            _ => b"Archive",
        };
        let Some(name) = self.free(into, &[stem, b".zip"].concat())? else {
            return Ok(());
        };
        let path = join(into, &name);
        // A beginning that somebody else left there is not written into, and does not stand in the way.
        let mut part = Vec::new();
        for number in 1..100 {
            let end = match number {
                1 => PART.to_owned(),
                _ => format!("{PART}{number}"),
            };
            let name = [&path[..], end.as_bytes()].concat();
            let made = to.lock().make_file(&name);
            if matches!(&made, Err(fault) if fault.why == Why::Exists) {
                continue;
            }
            if self.check(&path, made)?.is_none() {
                return Ok(());
            }
            part = name;
            break;
        }
        if part.is_empty() {
            self.tell(&path, "there are too many beginnings of it");
            return Ok(());
        }
        let mut out = Out::new(self, part.clone());
        let packed = self.zip_all(items, &mut out).and_then(|()| {
            out.flush()?;
            done(&path, to.lock().close())?;
            done(&path, self.put(&part, &path, false))
        });
        match packed {
            Ok(()) => {
                self.job.state().made.push((path, None));
                Ok(())
            }
            Err(stop) => self.give_up(&part, stop),
        }
    }

    fn zip_all(&self, items: &[Vec<u8>], out: &mut Out) -> Result<(), Stop> {
        let mut all: Vec<Packed> = Vec::new();
        let mut left: Vec<(Vec<u8>, Vec<u8>, usize)> = Vec::new();
        // Two of one name from two folders would be one name in the archive: the first is packed, the other told.
        let mut names: HashSet<&[u8]> = HashSet::new();
        let mut twice = Vec::new();
        for item in items {
            match split(item) {
                Some((_, name)) if names.insert(name) => {
                    left.push((item.clone(), name.to_vec(), 0))
                }
                Some(_) => twice.push(item),
                None => self.tell(item, "a whole disk is not packed"),
            }
        }
        for item in twice {
            self.tell(
                item,
                "another of this name is in the archive, so this one is not",
            );
        }
        // The last first, so that the first is taken first.
        left.reverse();
        while let Some((path, name, deep)) = left.pop() {
            // The archive itself, if it is written into a folder that is packed.
            if path == out.path {
                continue;
            }
            self.now(&path)?;
            let Some(facts) = self.check(&path, self.from.lock().facts(&path))? else {
                continue;
            };
            if std::str::from_utf8(&name).is_err() || name.len() > LONG_NAME {
                self.tell(&path, "its name is no text, or too long for an archive");
                continue;
            }
            if all.len() >= THINGS - 1 {
                return told(
                    &path,
                    "these are more than 65,534 things, too many for one archive",
                );
            }
            if out.end() > LARGEST {
                return told(&path, "the archive would be larger than 4 GB");
            }
            let mut of = Packed {
                name,
                flags: UTF8,
                method: 0,
                when: dos_time(facts.time),
                sum: 0,
                packed: 0,
                size: 0,
                mode: 0,
                at: out.end(),
            };
            match facts.kind {
                Kind::Folder if deep >= DEEP => self.tell(&path, "it lies too deep"),
                Kind::Folder => {
                    let Some(mut inside) = self.list(&path)? else {
                        continue;
                    };
                    // In an order that is the same every time.
                    inside.sort_by(|a, b| b.name.cmp(&a.name));
                    for entry in inside {
                        if !is_real(&entry) {
                            self.tell(&entry.name, "its name leads out of the folder");
                            continue;
                        }
                        let inner = [&of.name[..], b"/", &entry.name[..]].concat();
                        left.push((join(&path, &entry.name), inner, deep + 1));
                    }
                    of.name.push(b'/');
                    out.put(&head(&of, false))?;
                    all.push(of);
                }
                Kind::File => {
                    if facts.size.is_some_and(|size| size > LARGEST) {
                        self.tell(
                            &path,
                            "it is larger than 4 GB, too large for an archive of this kind",
                        );
                        continue;
                    }
                    // Before anything of it stands in the archive: what cannot be read is left out whole.
                    let first = self.from.lock().read(&path, 0, PIECE);
                    let Some(first) = self.check(&path, first)? else {
                        let _ = self.from.lock().close();
                        continue;
                    };
                    of.flags |= SIZES_BEHIND;
                    of.method = 8;
                    out.put(&head(&of, false))?;
                    let begun = out.end();
                    self.deflate(&path, first, &mut of, out)?;
                    of.packed = out.end() - begun;
                    let mut behind = DESCRIPTOR.to_le_bytes().to_vec();
                    for number in [u64::from(of.sum), of.packed, of.size] {
                        behind.extend((number as u32).to_le_bytes());
                    }
                    out.put(&behind)?;
                    self.job.state().files += 1;
                    all.push(of);
                }
                Kind::Link => self.tell(&path, "a link is not packed"),
                Kind::Other => self.tell(&path, "it is no file"),
            }
        }
        let list_at = out.end();
        for of in &all {
            out.put(&head(of, true))?;
        }
        let long = out.end() - list_at;
        if out.end() > LARGEST {
            return told(&out.path.clone(), "the archive would be larger than 4 GB");
        }
        let mut end = END.to_le_bytes().to_vec();
        end.extend([0; 4]);
        end.extend((all.len() as u16).to_le_bytes());
        end.extend((all.len() as u16).to_le_bytes());
        end.extend((long as u32).to_le_bytes());
        end.extend((list_at as u32).to_le_bytes());
        end.extend(0u16.to_le_bytes());
        out.put(&end)
    }

    /// One file into the archive, made smaller. `first` is its beginning, which was read already.
    fn deflate(
        &self,
        path: &[u8],
        first: Vec<u8>,
        of: &mut Packed,
        out: &mut Out,
    ) -> Result<(), Stop> {
        let mut packer = CompressorOxide::new(create_comp_flags_from_zip_params(6, -15, 0));
        let mut small = vec![0; 64 * 1024];
        let mut piece = first;
        loop {
            self.go()?;
            let ended = piece.is_empty();
            of.sum = sum(of.sum, &piece);
            of.size += piece.len() as u64;
            if of.size > LARGEST {
                return told(
                    path,
                    "it is larger than 4 GB, too large for an archive of this kind",
                );
            }
            let mut rest = &piece[..];
            let flush = match ended {
                true => TDEFLFlush::Finish,
                false => TDEFLFlush::None,
            };
            loop {
                let (status, taken, made) = compress(&mut packer, rest, &mut small, flush);
                out.put(&small[..made])?;
                rest = &rest[taken..];
                match status {
                    TDEFLStatus::Done => break,
                    TDEFLStatus::Okay if rest.is_empty() && !ended && made < small.len() => break,
                    // It goes on only while something goes in or comes out.
                    TDEFLStatus::Okay if taken > 0 || made > 0 => {}
                    _ => return told(path, "it could not be packed"),
                }
            }
            self.job.state().done += piece.len() as u64;
            self.poke();
            if ended {
                break;
            }
            piece = done(path, self.from.lock().read(path, of.size, PIECE))?;
        }
        done(path, self.from.lock().close())
    }

    /// So many bytes of `item` from `at` on, and no fewer.
    fn bytes(&self, item: &[u8], at: u64, long: u64) -> Result<Vec<u8>, Stop> {
        let mut all = Vec::with_capacity(long as usize);
        while (all.len() as u64) < long {
            self.go()?;
            let most = (long - all.len() as u64).min(PIECE as u64) as usize;
            let mut more = done(
                item,
                self.from.lock().read(item, at + all.len() as u64, most),
            )?;
            if more.is_empty() {
                return told(item, "it ends early: it is damaged");
            }
            more.truncate(most);
            all.append(&mut more);
        }
        Ok(all)
    }

    /// What is in the archive `item` comes into a new folder beside it, in `into`.
    pub(super) fn unzip(&self, item: &[u8], into: &[u8]) -> Result<(), Halt> {
        let to = self.to.as_ref().unwrap();
        if self.job.memory().whole.contains(item) {
            return Ok(());
        }
        self.clear_halves()?;
        // Beside the archive itself, also where several from different folders were chosen.
        let into = split(item).map_or(into, |(folder, _)| folder);
        self.now(item)?;
        let Some(facts) = self.check(item, self.from.lock().facts(item))? else {
            return Ok(());
        };
        let Some(size) = facts.size.filter(|_| facts.kind == Kind::File) else {
            self.tell(
                item,
                "it is no file of which the place says how large it is",
            );
            return Ok(());
        };
        let tail = size.min(22 + 65_535);
        let read = |at: u64, long: u64| self.bytes(item, at, long);
        let all = match read(size - tail, tail) {
            Ok(tail) => listed(size, &tail, &mut |at, long| read(at, long)),
            Err(Stop::Halt(halt)) => return Err(halt),
            Err(Stop::Told(_, why)) => Err(why),
        };
        let _ = self.from.lock().close();
        self.go()?;
        let all = match all {
            Ok(all) => all,
            // The list could not be read because the connection went: the place says so when it is asked next.
            Err(why) if why.is_empty() => {
                return self.check(item, self.from.lock().facts(item)).map(|_| ());
            }
            Err(why) => {
                self.tell(item, &why);
                return Ok(());
            }
        };
        let whole = all.iter().fold(0u64, |sum, of| sum.saturating_add(of.size));
        if whole > size.saturating_mul(SMALLER).saturating_add(1 << 20) {
            self.tell(item, "it says that more is in it than can be in it");
            return Ok(());
        }
        let room = to.lock().room(into);
        if room.is_some_and(|room| whole > room) {
            self.tell(item, "there is not room for what is in it");
            return Ok(());
        }
        {
            let mut state = self.job.state();
            state.total = Some(state.total.unwrap_or(0).saturating_add(whole));
        }
        let name = split(item).map_or(item, |(_, name)| name);
        let stem = match name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(b".zip") {
            true => &name[..name.len() - 4],
            false => name,
        };
        // A folder cannot have the name of the archive itself.
        let stem = [
            stem,
            if stem == name {
                &b" unpacked"[..]
            } else {
                &b""[..]
            },
        ]
        .concat();
        // Somebody who goes on after a stop goes on in the folder that was made then.
        let known = self.job.memory().unpacked.get(item).cloned();
        let folder = match known {
            Some(folder) => folder,
            None => {
                let Some(folder) = self.free(into, &stem)? else {
                    return Ok(());
                };
                let folder = join(into, &folder);
                if self
                    .check(&folder, to.lock().make_folder(&folder))?
                    .is_none()
                {
                    return Ok(());
                }
                let kept = (item.to_vec(), folder.clone());
                self.job.memory().unpacked.insert(kept.0, kept.1);
                folder
            }
        };
        self.job.state().made.push((folder.clone(), None));
        let mut made: HashSet<Vec<u8>> = HashSet::new();
        for (number, of) in all.iter().enumerate() {
            // What came whole before a stop is not asked for again.
            let key = [item, b"\0", number.to_string().as_bytes()].concat();
            if self.job.memory().whole.contains(&key) {
                self.job.state().done += of.size;
                continue;
            }
            self.now(&of.name)?;
            let mut path = Vec::new();
            match self.unzip_one(item, size, of, &folder, &mut made, &mut path) {
                Ok(()) => {
                    self.job.memory().whole.insert(key);
                }
                Err(stop) if path.is_empty() => match stop {
                    Stop::Halt(halt) => return Err(halt),
                    Stop::Told(about, why) => self.tell(&about, &why),
                },
                Err(stop) => self.give_up(&path, stop)?,
            }
        }
        self.job.memory().whole.insert(item.to_vec());
        Ok(())
    }

    /// One thing of an archive. `path` is the file that is being written, as soon as there is one.
    fn unzip_one(
        &self,
        item: &[u8],
        size: u64,
        of: &Packed,
        folder: &[u8],
        made: &mut HashSet<Vec<u8>>,
        path: &mut Vec<u8>,
    ) -> Result<(), Stop> {
        let to = self.to.as_ref().unwrap();
        let steps = match steps(&of.name, to.at.windows_names()) {
            Ok(steps) => steps,
            Err(why) => return told(&of.name, why),
        };
        let is_folder = of.name.ends_with(b"/");
        if of.mode & 0o170_000 == 0o120_000 {
            return told(&of.name, "a link is not unpacked");
        }
        if of.flags & LOCKED != 0 {
            return told(&of.name, "it is locked with a password");
        }
        if !is_folder && !matches!(of.method, 0 | 8) {
            return told(&of.name, "it is packed in a way that is not read here");
        }
        // The folders that it is in, each made once.
        let folders = steps.len() - usize::from(!is_folder);
        let mut at = folder.to_vec();
        for step in &steps[..folders] {
            at = join(&at, step);
            if made.contains(&at) {
                continue;
            }
            if made.len() >= FOLDERS {
                return told(&of.name, "the archive makes too many folders");
            }
            match to.lock().make_folder(&at) {
                Err(fault) if fault.why != Why::Exists => return done(&of.name, Err(fault)),
                _ => made.insert(at.clone()),
            };
        }
        if is_folder {
            return Ok(());
        }
        let file = join(&at, steps[steps.len() - 1]);
        // Where its bytes begin stands in front of them, and not in the list.
        let front = self.bytes(item, of.at, 30).map_err(|stop| match stop {
            Stop::Told(..) => Stop::Told(of.name.clone(), "the archive is damaged".into()),
            halt => halt,
        })?;
        if u32_at(&front, 0) != LOCAL {
            return told(&of.name, "the archive is damaged");
        }
        let begins = of.at + 30 + u64::from(u16_at(&front, 26)) + u64::from(u16_at(&front, 28));
        if begins + of.packed > size {
            return told(&of.name, "the archive is damaged");
        }
        // Never one that is there: two of one name in an archive do not write over each other.
        done(&of.name, to.lock().make_file(&file))?;
        *path = file.clone();
        let mut out = Out::new(self, file.clone());
        let mut unpacker = (of.method == 8).then(|| InflateState::new_boxed(DataFormat::Raw));
        let mut large = vec![0; PIECE];
        let (mut taken, mut check, mut ended) = (0u64, 0u32, of.method == 0);
        let damaged = || told::<()>(&of.name, "it is damaged in the archive");
        while taken < of.packed {
            let most = (of.packed - taken).min(PIECE as u64);
            let piece = self.bytes(item, begins + taken, most)?;
            taken += piece.len() as u64;
            let mut rest = &piece[..];
            while !rest.is_empty() && !(ended && of.method == 8) {
                let (used, made) = match &mut unpacker {
                    None => {
                        large[..rest.len()].copy_from_slice(rest);
                        (rest.len(), rest.len())
                    }
                    Some(unpacker) => {
                        let step = inflate(unpacker, rest, &mut large, MZFlush::None);
                        match step.status {
                            Ok(MZStatus::StreamEnd) => ended = true,
                            Ok(_) | Err(MZError::Buf) => {}
                            Err(_) => return damaged(),
                        }
                        if step.bytes_consumed == 0 && step.bytes_written == 0 && !ended {
                            return damaged();
                        }
                        (step.bytes_consumed, step.bytes_written)
                    }
                };
                rest = &rest[used..];
                check = sum(check, &large[..made]);
                if out.end() + made as u64 > of.size {
                    return told(&of.name, "more is in it than the archive says");
                }
                out.put(&large[..made])?;
                self.job.state().done += made as u64;
                self.poke();
            }
        }
        // What is still held back comes out without more to read.
        while let Some(unpacker) = unpacker.as_mut().filter(|_| !ended) {
            let step = inflate(unpacker, &[], &mut large, MZFlush::None);
            ended = matches!(step.status, Ok(MZStatus::StreamEnd));
            if !ended && step.bytes_written == 0 {
                return damaged();
            }
            check = sum(check, &large[..step.bytes_written]);
            if out.end() + step.bytes_written as u64 > of.size {
                return told(&of.name, "more is in it than the archive says");
            }
            out.put(&large[..step.bytes_written])?;
        }
        out.flush()?;
        // Where the archive and the folder are one place, the first of these ends the file: what it says counts.
        let closed = self.from.lock().close();
        done(&of.name, closed.and_then(|()| to.lock().close()))?;
        if out.end() != of.size || check != of.sum {
            return damaged();
        }
        if !self.from.at.here() || self.from.lock().is_foreign(item) {
            to.lock().mark_foreign(&file);
        }
        path.clear();
        self.job.state().files += 1;
        Ok(())
    }
}

#[cfg(test)]
#[path = "pack_tests.rs"]
mod tests;
