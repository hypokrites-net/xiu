//! FTP. It is as old as it looks: nothing is secret, a list of a folder is text for people, and one file goes at a
//! time. The data comes from the computer that has the connection, whatever address the server names. A name with a
//! line end in it never becomes a command.
use super::names::told;
use super::source::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(30);
const TO_CONNECT: Duration = Duration::from_secs(10);
/// The longest line, and the most lines of one answer.
const LINE: u64 = 64 * 1024;
const LINES: usize = 1000;
/// Who takes a list is asked at least so often whether it is to go on.
const ASKS: Duration = Duration::from_secs(1);
/// So long the names of a folder are believed while something is written there.
const FRESH: Duration = Duration::from_secs(5);

struct Data {
    path: Vec<u8>,
    write: bool,
    at: u64,
    /// None when the file has ended.
    stream: Option<TcpStream>,
}

/// Names as they are and in small letters. True is one that stands there just so.
type Names = HashMap<Vec<u8>, bool>;

pub(crate) struct Ftp {
    control: BufReader<TcpStream>,
    peer: IpAddr,
    data: Option<Data>,
    mlst: bool,
    /// The server does not know the newer way to ask for a connection.
    old: bool,
    home: Vec<u8>,
    /// The names in the folder that is written to.
    names: Option<(Vec<u8>, Names, Instant)>,
    broken: bool,
}

struct Reply {
    code: u16,
    lines: Vec<Vec<u8>>,
}

impl Reply {
    fn good(&self) -> bool {
        (200..300).contains(&self.code)
    }

    fn fault(&self) -> Fault {
        let last = self.lines.last().map_or(&b""[..], |line| line);
        let words = told(&String::from_utf8_lossy(last), 200);
        let why = match self.code {
            421 => Why::Lost,
            430 | 530 | 532 => Why::Login,
            500 | 502 | 504 => Why::Unsupported,
            450 | 550 => Why::NotFound,
            _ => Why::Other,
        };
        Fault::new(why, format!("The server says: {words}"))
    }
}

impl Ftp {
    /// Tries each address of the name in turn.
    pub(crate) fn connect(host: &str, port: u16) -> Done<Self> {
        let found = (host, port).to_socket_addrs();
        let found =
            found.map_err(|_| Fault::new(Why::Lost, "There is no computer of this name."))?;
        let mut why = Fault::new(Why::Lost, "There is no computer of this name.");
        for address in found {
            match TcpStream::connect_timeout(&address, TO_CONNECT) {
                Ok(stream) => return Self::greet(stream, address),
                Err(e) => {
                    let words = match e.kind() {
                        std::io::ErrorKind::ConnectionRefused => "It refused the connection.",
                        std::io::ErrorKind::TimedOut => "It did not answer.",
                        _ => "It could not be reached.",
                    };
                    why = Fault::new(Why::Lost, words);
                }
            }
        }
        Err(why)
    }

    fn greet(stream: TcpStream, address: SocketAddr) -> Done<Self> {
        patient(&stream)?;
        let mut new = Self {
            control: BufReader::new(stream),
            peer: address.ip(),
            data: None,
            mlst: false,
            old: false,
            home: Vec::new(),
            names: None,
            broken: false,
        };
        let mut hello = new.reply()?;
        // "In a moment."
        if hello.code == 120 {
            hello = new.reply()?;
        }
        match hello.good() {
            true => Ok(new),
            false => Err(hello.fault()),
        }
    }

    pub(crate) fn login(&mut self, user: &str, password: &str) -> Done<()> {
        let mut answer = self.command("USER", user.as_bytes())?;
        if answer.code == 331 {
            answer = self.command("PASS", password.as_bytes())?;
        }
        if !answer.good() {
            // The server could say the password again.
            let lost = answer.code == 421;
            let why = if lost { Why::Lost } else { Why::Login };
            return Err(Fault::new(
                why,
                "The server did not take the name and the password.",
            ));
        }
        let features = self.command("FEAT", b"")?;
        let has = |name: &str| {
            features.good()
                && features.lines.iter().any(|line| {
                    let line = String::from_utf8_lossy(line).trim().to_uppercase();
                    line.split_whitespace().next() == Some(name)
                })
        };
        self.mlst = has("MLST") || has("MLSD");
        if has("UTF8") {
            self.command("OPTS", b"UTF8 ON")?;
        }
        let binary = self.command("TYPE", b"I")?;
        if !binary.good() {
            return Err(binary.fault());
        }
        let home = self.command("PWD", b"")?;
        let quoted = home.lines.first().and_then(|line| quoted(line));
        self.home = quoted.filter(|_| home.good()).unwrap_or(b"/".to_vec());
        Ok(())
    }

    fn lose(&mut self) -> Fault {
        self.broken = true;
        self.data = None;
        Fault::lost()
    }

    fn line(&mut self) -> Done<Vec<u8>> {
        match line(&mut self.control) {
            Ok(Some(line)) => Ok(line),
            _ => Err(self.lose()),
        }
    }

    fn reply(&mut self) -> Done<Reply> {
        let first = self.line()?;
        let code = |line: &[u8]| {
            let digits = line.get(..3).filter(|d| d.iter().all(u8::is_ascii_digit))?;
            std::str::from_utf8(digits).ok()?.parse::<u16>().ok()
        };
        let Some(number) = code(&first) else {
            self.lose();
            return Err(Fault::new(
                Why::Lost,
                "The server answered something that is no FTP.",
            ));
        };
        let mut more = first.get(3) == Some(&b'-');
        let mut lines = vec![first.get(4..).unwrap_or_default().to_vec()];
        while more {
            let line = self.line()?;
            more = code(&line) != Some(number) || line.get(3) == Some(&b'-');
            lines.push(if more {
                line
            } else {
                line.get(4..).unwrap_or_default().to_vec()
            });
            if more && lines.len() > LINES {
                return Err(self.lose());
            }
        }
        Ok(Reply {
            code: number,
            lines,
        })
    }

    fn send(&mut self, word: &str, with: &[u8]) -> Done<()> {
        if self.broken {
            return Err(Fault::lost());
        }
        if with.iter().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
            return Err(Fault::other("FTP cannot say this name."));
        }
        let mut whole = word.as_bytes().to_vec();
        if !with.is_empty() {
            whole.push(b' ');
            whole.extend_from_slice(with);
        }
        whole.extend_from_slice(b"\r\n");
        let sent = self.control.get_mut().write_all(&whole);
        sent.map_err(|_| self.lose())
    }

    fn command(&mut self, word: &str, with: &[u8]) -> Done<Reply> {
        self.settle()?;
        self.send(word, with)?;
        self.reply()
    }

    fn expect(&mut self, word: &str, with: &[u8]) -> Done<()> {
        let answer = self.command(word, with)?;
        match answer.good() {
            true => Ok(()),
            false => Err(answer.fault()),
        }
    }

    /// A connection for data, to the computer that has the other one.
    fn passive(&mut self) -> Done<TcpStream> {
        let mut port = None;
        if !self.old {
            let answer = self.command("EPSV", b"")?;
            if answer.code == 229 {
                port = answer.lines.first().and_then(|line| extended_port(line));
            } else {
                self.old = true;
            }
        }
        if port.is_none() {
            let answer = self.command("PASV", b"")?;
            if answer.code != 227 {
                return Err(answer.fault());
            }
            port = answer.lines.first().and_then(|line| old_port(line));
        }
        let port = port.ok_or_else(|| Fault::other("The server named no port for the data."))?;
        let address = SocketAddr::new(self.peer, port);
        let stream = TcpStream::connect_timeout(&address, TO_CONNECT)
            .map_err(|_| Fault::other("The connection for the data could not be made."))?;
        patient(&stream)?;
        Ok(stream)
    }

    /// Begins a transfer.
    fn begin(&mut self, word: &str, with: &[u8], at: u64) -> Done<TcpStream> {
        self.settle()?;
        let stream = self.passive()?;
        if at > 0 && word == "RETR" {
            let rest = self.command("REST", at.to_string().as_bytes())?;
            if rest.code != 350 {
                return Err(Fault::new(
                    Why::Unsupported,
                    "The server cannot go on in the middle of a file.",
                ));
            }
        }
        self.send(word, with)?;
        let answer = self.reply()?;
        match answer.code {
            100..200 => Ok(stream),
            _ => Err(answer.fault()),
        }
    }

    /// Ends the transfer that goes on, whole or not.
    fn settle(&mut self) -> Done<()> {
        let Some(data) = self.data.take() else {
            return Ok(());
        };
        let Some(stream) = data.stream else {
            return Ok(());
        };
        if data.write {
            let _ = stream.shutdown(std::net::Shutdown::Write);
        }
        drop(stream);
        let answer = self.reply()?;
        match answer.good() || !data.write {
            true => Ok(()),
            false => Err(answer.fault()),
        }
    }

    /// The lines of the list of a folder.
    fn lines(&mut self, path: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        // The path stands in no list command: some servers read `-` or `*` there.
        self.expect("CWD", path)?;
        let mlst = self.mlst;
        let stream = self.begin(if mlst { "MLSD" } else { "LIST" }, b"", 0)?;
        let mut lines = BufReader::new(stream);
        let now = now();
        let mut batch = Vec::new();
        let (mut taken, mut asked, mut goes_on) = (0, Instant::now(), true);
        let whole = loop {
            match line(&mut lines) {
                Ok(Some(text)) => {
                    taken += text.len() + 1;
                    if taken > LONG_LIST || text.len() > LONG_NAME + 1024 {
                        break false;
                    }
                    let entry = if mlst {
                        machine(&text)
                    } else {
                        listed(&text, now)
                    };
                    batch.extend(entry.filter(|e| e.name != b"." && e.name != b".."));
                }
                Ok(None) => break true,
                Err(_) => break false,
            }
            // A list of nothing but lines that say nothing has an end, too.
            if batch.len() == 500 || asked.elapsed() > ASKS {
                asked = Instant::now();
                goes_on = each(std::mem::take(&mut batch));
                if !goes_on {
                    break true;
                }
            }
        };
        drop(lines);
        let answer = self.reply()?;
        if !whole {
            return Err(match taken > LONG_LIST {
                true => endless(),
                false => Fault::other("The list of the folder ended early."),
            });
        }
        if goes_on {
            each(batch);
        }
        match answer.good() || answer.code == 426 {
            true => Ok(()),
            false => Err(answer.fault()),
        }
    }

    /// Whether something is there, large letters or small: some servers do not tell them apart, and to write there
    /// would be to write over it.
    fn taken(&mut self, path: &[u8], but: Option<&[u8]>) -> Done<bool> {
        let Some((folder, name)) = split(path) else {
            return Ok(true);
        };
        let fresh =
            |(at, _, when): &(Vec<u8>, Names, Instant)| at == folder && when.elapsed() < FRESH;
        if !self.names.as_ref().is_some_and(fresh) {
            let mut names = HashMap::new();
            self.lines(folder, &mut |batch| {
                for entry in batch {
                    names.entry(small(&entry.name)).or_insert(false);
                    names.insert(entry.name, true);
                }
                true
            })?;
            self.names = Some((folder.to_vec(), names, Instant::now()));
        }
        let (_, names, _) = self.names.as_ref().unwrap();
        // Only its letters become large or small: it is in its own way, if there is not one of the very name beside it.
        let but = but.and_then(split).filter(|(at, _)| *at == folder);
        if but.is_some_and(|(_, other)| small(other) == small(name) && other != name) {
            return Ok(names.get(name) == Some(&true));
        }
        Ok(names.contains_key(&small(name)))
    }

    fn free(&mut self, path: &[u8], but: Option<&[u8]>) -> Done<()> {
        match self.taken(path, but)? {
            true => Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into()),
            false => Ok(()),
        }
    }
}

impl Source for Ftp {
    fn first(&mut self) -> Done<Vec<u8>> {
        Ok(self.home.clone())
    }

    fn list(&mut self, path: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        self.names = None;
        self.lines(path, each)
    }

    fn facts(&mut self, path: &[u8]) -> Done<Entry> {
        let Some((folder, name)) = split(path) else {
            return Ok(Entry {
                name: path.to_vec(),
                kind: Kind::Folder,
                size: None,
                time: None,
                rights: None,
                hidden: false,
            });
        };
        if self.mlst {
            let answer = self.command("MLST", path)?;
            if answer.good() {
                let line = answer.lines.iter().find(|line| line.starts_with(b" "));
                if let Some(mut entry) = line.and_then(|line| machine(&line[1..])) {
                    entry.name = name.to_vec();
                    return Ok(entry);
                }
            }
        }
        let mut found = None;
        self.lines(folder, &mut |batch| {
            found = batch.into_iter().find(|entry| entry.name == name);
            found.is_none()
        })?;
        found.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound).into())
    }

    fn read(&mut self, path: &[u8], at: u64, most: usize) -> Done<Vec<u8>> {
        let goes_on = |d: &Data| !d.write && d.path == path && d.at == at;
        if !self.data.as_ref().is_some_and(goes_on) {
            let stream = self.begin("RETR", path, at)?;
            self.data = Some(Data {
                path: path.to_vec(),
                write: false,
                at,
                stream: Some(stream),
            });
        }
        let data = self.data.as_mut().unwrap();
        let Some(stream) = &mut data.stream else {
            return Ok(Vec::new());
        };
        let mut bytes = vec![0; most.min(PIECE)];
        let n = loop {
            match stream.read(&mut bytes) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => {
                    self.settle()?;
                    return Err(Fault::other("The data stopped."));
                }
                Ok(n) => break n,
            }
        };
        bytes.truncate(n);
        data.at += n as u64;
        if n == 0 {
            data.stream = None;
            // Only this says that the file was whole.
            let answer = self.reply()?;
            if !answer.good() {
                self.data = None;
                return Err(answer.fault());
            }
        }
        Ok(bytes)
    }

    fn make_file(&mut self, path: &[u8]) -> Done<()> {
        self.free(path, None)?;
        let stream = self.begin("STOR", path, 0)?;
        self.data = Some(Data {
            path: path.to_vec(),
            write: true,
            at: 0,
            stream: Some(stream),
        });
        if let (Some((_, names, _)), Some((_, name))) = (&mut self.names, split(path)) {
            names.entry(small(name)).or_insert(false);
            names.insert(name.to_vec(), true);
        }
        Ok(())
    }

    fn write(&mut self, path: &[u8], at: u64, bytes: &[u8]) -> Done<()> {
        let goes_on = |d: &Data| d.write && d.path == path && d.at == at;
        if !self.data.as_ref().is_some_and(goes_on) {
            // Only behind what is there: nothing in the middle can be written.
            self.settle()?;
            if self.facts(path)?.size != Some(at) {
                return Err(Fault::new(
                    Why::Unsupported,
                    "The server cannot go on with this file.",
                ));
            }
            let stream = self.begin("APPE", path, 0)?;
            self.data = Some(Data {
                path: path.to_vec(),
                write: true,
                at,
                stream: Some(stream),
            });
        }
        let data = self.data.as_mut().unwrap();
        let sent = data.stream.as_mut().map(|stream| stream.write_all(bytes));
        if !matches!(sent, Some(Ok(()))) {
            self.settle()?;
            return Err(Fault::other("The server stopped taking the data."));
        }
        data.at += bytes.len() as u64;
        Ok(())
    }

    fn close(&mut self) -> Done<()> {
        self.settle()
    }

    fn make_folder(&mut self, path: &[u8]) -> Done<()> {
        self.free(path, None)?;
        self.names = None;
        self.expect("MKD", path)
    }

    fn rename(&mut self, from: &[u8], to: &[u8]) -> Done<()> {
        self.settle()?;
        self.free(to, Some(from))?;
        self.names = None;
        let first = self.command("RNFR", from)?;
        if first.code != 350 {
            return Err(first.fault());
        }
        self.expect("RNTO", to)
    }

    fn delete(&mut self, path: &[u8], folder: bool) -> Done<()> {
        self.names = None;
        self.expect(if folder { "RMD" } else { "DELE" }, path)
    }
}

fn small(name: &[u8]) -> Vec<u8> {
    String::from_utf8_lossy(name).to_lowercase().into_bytes()
}

fn patient(stream: &TcpStream) -> Done<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    Ok(())
}

/// A line without its end. None at the end of everything.
fn line(from: &mut impl BufRead) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    if from.by_ref().take(LINE).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    if line.pop_if(|b| *b == b'\n').is_none() && line.len() as u64 == LINE {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    line.pop_if(|b| *b == b'\r');
    Ok(Some(line))
}

/// What stands in quotes, where two of them are one.
fn quoted(line: &[u8]) -> Option<Vec<u8>> {
    let text = String::from_utf8(line.to_vec()).ok()?;
    let (_, rest) = text.split_once('"')?;
    let end = rest.rfind('"')?;
    let path = rest[..end].replace("\"\"", "\"");
    (path.starts_with('/') && path.len() <= LONG_NAME).then(|| path.into_bytes())
}

/// `229 Entering Extended Passive Mode (|||6446|)`
fn extended_port(line: &[u8]) -> Option<u16> {
    let text = String::from_utf8_lossy(line);
    let (_, inside) = text.split_once('(')?;
    let mark = inside.chars().next()?;
    let port = inside.split(mark).nth(3)?;
    port.parse().ok().filter(|port| *port != 0)
}

/// `227 Entering Passive Mode (192,0,2,7,25,46)`. Its address is not looked at: it could be anybody's.
fn old_port(line: &[u8]) -> Option<u16> {
    let text = String::from_utf8_lossy(line);
    let numbers = text.split(|c: char| !(c.is_ascii_digit() || c == ','));
    let six = numbers
        .map(|run| run.split(',').map(str::parse::<u8>).collect::<Vec<_>>())
        .find(|run| run.len() == 6)?;
    let (high, low) = (six[4].clone().ok()?, six[5].clone().ok()?);
    Some(u16::from_be_bytes([high, low])).filter(|port| *port != 0)
}

/// `type=file;size=12;modify=20260102030405;UNIX.mode=0644; name`
fn machine(line: &[u8]) -> Option<Entry> {
    let at = line.iter().position(|b| *b == b' ')?;
    let (facts, name) = (String::from_utf8_lossy(&line[..at]), &line[at + 1..]);
    let mut entry = Entry {
        name: name.to_vec(),
        kind: Kind::Other,
        size: None,
        time: None,
        rights: None,
        hidden: name.starts_with(b"."),
    };
    for fact in facts.split(';') {
        let Some((what, value)) = fact.split_once('=') else {
            continue;
        };
        match what.to_ascii_lowercase().as_str() {
            "type" => {
                entry.kind = match value.to_ascii_lowercase().as_str() {
                    "file" => Kind::File,
                    "dir" => Kind::Folder,
                    // The folder itself and the one above.
                    "cdir" | "pdir" => return None,
                    link if link.starts_with("os.unix=slink")
                        || link.starts_with("os.unix=symlink") =>
                    {
                        Kind::Link
                    }
                    _ => Kind::Other,
                }
            }
            "size" => entry.size = value.parse().ok(),
            "modify" => entry.time = stamp(value),
            "unix.mode" => entry.rights = u32::from_str_radix(value, 8).ok().map(|m| m & 0o7777),
            _ => {}
        }
    }
    Some(entry)
}

/// `YYYYMMDDHHMMSS`, in UTC.
fn stamp(text: &str) -> Option<i64> {
    let digits = text
        .get(..14)
        .filter(|t| t.bytes().all(|b| b.is_ascii_digit()))?;
    let n = |from: usize, to: usize| digits[from..to].parse::<i64>().unwrap_or(0);
    seconds(
        [n(0, 4), n(4, 6), n(6, 8)],
        n(8, 10) * 3600 + n(10, 12) * 60 + n(12, 14),
    )
}

/// Since 1970, for a day of the calendar and the seconds in it.
fn seconds([year, month, day]: [i64; 3], time: i64) -> Option<i64> {
    let day_is =
        (0..10_000).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day);
    if !day_is || !(0..86_401).contains(&time) {
        return None;
    }
    // The year begins in March, so that the odd day is its last.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some(days * 86_400 + time)
}

fn now() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |now| now.as_secs() as i64)
}

/// A line of a list for people, as Unix or Windows writes it.
fn listed(line: &[u8], now: i64) -> Option<Entry> {
    // The words, and where each of them ends.
    let mut words: Vec<(String, usize)> = Vec::new();
    let mut at = 0;
    while words.len() < 9 {
        let start = at + line[at..].iter().position(|b| *b != b' ')?;
        let end = line[start..].iter().position(|b| *b == b' ');
        let Some(end) = end.map(|end| start + end) else {
            break;
        };
        words.push((String::from_utf8_lossy(&line[start..end]).into_owned(), end));
        at = end;
    }
    let first = &words.first()?.0;
    if first.as_bytes()[0].is_ascii_digit() {
        return windows_listed(line, &words);
    }
    let kind = match first.as_bytes()[0] {
        b'-' => Kind::File,
        b'd' => Kind::Folder,
        b'l' => Kind::Link,
        b'b' | b'c' | b'p' | b's' => Kind::Other,
        // "total 12"
        _ => return None,
    };
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let month_of = |word: &str| MONTHS.iter().position(|m| word.eq_ignore_ascii_case(m));
    let dated = |at: &usize| {
        month_of(&words[*at].0).is_some()
            && words.get(at + 1).is_some_and(|w| w.0.parse::<u8>().is_ok())
            && words.get(at + 2).is_some()
    };
    let at = (2..words.len()).find(dated)?;
    let month = month_of(&words[at].0)? as i64 + 1;
    let day = words[at + 1].0.parse().ok()?;
    let last = &words[at + 2];
    let time = match last.0.split_once(':') {
        None => seconds([last.0.parse().ok()?, month, day], 0),
        Some((h, m)) => {
            let [h, m] = [h.parse::<u8>().ok()?, m.parse::<u8>().ok()?].map(i64::from);
            let time = h * 3600 + m * 60;
            let year = 1970 + now / 31_556_952;
            // Without a year it is the last time that this day was.
            let near = |year| seconds([year, month, day], time).filter(|t| *t < now + 86_400);
            near(year + 1)
                .or_else(|| near(year))
                .or_else(|| near(year - 1))
        }
    };
    let mut name = line.get(last.1 + 1..)?;
    if kind == Kind::Link
        && let Some(arrow) = name.windows(4).position(|w| w == b" -> ")
    {
        name = &name[..arrow];
    }
    Some(Entry {
        name: name.to_vec(),
        kind,
        size: words[at - 1].0.parse().ok().filter(|_| kind == Kind::File),
        time,
        rights: rights(first),
        hidden: name.starts_with(b"."),
    })
}

/// `rwxr-xr-x` behind the letter of the kind.
fn rights(text: &str) -> Option<u32> {
    let bits = text.as_bytes().get(1..10)?;
    let bit = |rights: u32, b: &u8| {
        rights << 1 | u32::from(matches!(b, b'r' | b'w' | b'x' | b's' | b't'))
    };
    Some(bits.iter().fold(0, bit))
}

/// `01-31-26  04:05PM       <DIR>          name`
fn windows_listed(line: &[u8], words: &[(String, usize)]) -> Option<Entry> {
    let [date, clock, size, ..] = words else {
        return None;
    };
    let day: Vec<i64> = date.0.split('-').map(|n| n.parse().unwrap_or(-1)).collect();
    let [month, day, year] = day[..] else {
        return None;
    };
    let year = match year {
        0..70 => 2000 + year,
        70..100 => 1900 + year,
        _ => year,
    };
    let (hour, rest) = clock.0.split_once(':')?;
    let minute: i64 = rest.get(..2)?.parse().ok()?;
    let mut hour = i64::from(hour.parse::<u8>().ok()?);
    match rest.get(2..).map(str::to_ascii_uppercase).as_deref() {
        Some("PM") if hour < 12 => hour += 12,
        Some("AM") if hour == 12 => hour = 0,
        _ => {}
    }
    let folder = size.0 == "<DIR>";
    let start = size.1 + line[size.1..].iter().position(|b| *b != b' ')?;
    Some(Entry {
        name: line[start..].to_vec(),
        kind: if folder { Kind::Folder } else { Kind::File },
        size: size.0.parse().ok(),
        time: seconds([year, month, day], hour * 3600 + minute * 60),
        rights: None,
        hidden: false,
    })
}

#[cfg(test)]
#[path = "ftp_tests.rs"]
pub(crate) mod tests;
