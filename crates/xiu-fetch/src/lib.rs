//! Fetches one web page: an https address in; the bytes, the final address and the media type out, or a plain error.
//!
//! - Only https. The system says which certificates are good, and nothing here can overrule it.
//! - Only GET: no cookies, no sign-in (a 401 is an answer like any other), no client certificate, no referrer.
//! - At most [`REDIRECTS`] redirects, and the [`Caller`] decides on each that leaves the origin.
//! - Fixed limits for size, time and headers, also for what comes out of gzip.
//! - Nothing is written to disk and nothing is logged. A caller that keeps pages gives [`Page::etag`] and
//!   [`Page::last_modified`] back in the next [`Request`]; the answer 304 then says that the kept page is still good.
//!
//! [`fetch`] blocks its thread. [`Stop`] ends it from any other.

use flate2::write::MultiGzDecoder;
use std::fmt;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use url::{Host, Url};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;
#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    pub(crate) fn get(_: &super::Hop<'_>, _: &mut super::Receiver<'_>) -> Result<(), super::Error> {
        Err(super::Error::NotInThisBuild)
    }
}
#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests;

/// The most bytes of one page, on the wire and after gzip.
pub const PAGE_BYTES: u64 = 64 * 1024 * 1024;
/// The most bytes of an answer's headers.
pub const HEADER_BYTES: usize = 64 * 1024;
/// The time for the name, the connection and its encryption together.
pub const CONNECT_TIME: Duration = Duration::from_secs(10);
/// The time without a byte after which an answer counts as dead. The headers have to be complete within it.
pub const SILENT_TIME: Duration = Duration::from_secs(30);
/// The most redirects of one fetch.
pub const REDIRECTS: usize = 5;

/// Xiu and its version, without the system or the user.
fn user_agent() -> String {
    format!("Xiu/{}", xiu_command::VERSION)
}

/// What to fetch.
#[derive(Clone, Copy, Debug, Default)]
pub struct Request<'a> {
    pub address: &'a str,
    /// [`Page::etag`] of the page that the caller has. It goes to `address` alone, not to where a redirect leads.
    pub etag: Option<&'a str>,
    /// [`Page::last_modified`] of the page that the caller has; as `etag`.
    pub last_modified: Option<&'a str>,
}

/// An answer. Whether its status is one of success is the caller's to judge.
#[derive(Clone, Debug)]
pub struct Page {
    /// Where the page came from, after all redirects.
    pub address: Url,
    pub status: u16,
    /// In lower case and without parameters, such as `text/html`; `None` if the server does not say it.
    pub media_type: Option<String>,
    /// The `charset` beside the media type, in lower case.
    pub charset: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// The whole page, with one exception: if the server gives neither a length nor chunks, Windows does not tell a
    /// connection that was cut from one that has ended.
    pub bytes: Vec<u8>,
}

/// How far a fetch is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Bytes on the wire, before gzip is undone.
    pub received: u64,
    /// `None` if the server does not say it.
    pub total: Option<u64>,
}

/// What a fetch tells and asks while it runs, on the thread that called [`fetch`].
pub trait Caller {
    fn progress(&mut self, _progress: Progress) {}

    /// Whether a redirect may leave the origin (host and port). Without an answer of the caller's own it may not.
    fn may_leave(&mut self, _from: &Url, _to: &Url) -> bool {
        false
    }
}

/// A caller that wants no progress and lets no redirect leave the origin.
impl Caller for () {}

/// Why a server's certificate was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Certificate {
    /// Its time is over or has not come.
    Expired,
    /// It is made out to another name.
    OtherName,
    /// Nobody whom this system trusts has signed it.
    Unknown,
    /// Broken or not made for this use. Whether its authority has withdrawn it is not asked.
    Bad,
}

/// Why there is no page. The texts name no address, so they may stand in a log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    BadAddress,
    NotHttps,
    /// The address has a user name or a password in it.
    SignInAddress,
    /// The given ETag or date cannot stand in a header.
    BadCondition,
    NoConnection,
    ConnectTooSlow,
    Certificate(Certificate),
    /// The system has no list of certificates that it trusts.
    NoCertificates,
    /// The two sides found no common encryption, or the server asked for a certificate of the user's.
    NotSecure,
    Silent,
    /// The connection ended before the answer did.
    CutOff,
    /// The answer breaks the rules of HTTP; the words say where.
    BadAnswer(&'static str),
    HeadersTooLarge,
    TooLarge,
    TooManyRedirects,
    /// The caller did not let a redirect leave the origin.
    LeftOrigin,
    ProxySignIn,
    /// The proxy answered by itself instead of opening the way to the server.
    ProxyRefused,
    Stopped,
    /// An error number of the system's.
    System(u32),
    NotInThisBuild,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::BadAddress => "this is not a web address",
            Error::NotHttps => "only https addresses are fetched",
            Error::SignInAddress => "an address with a user name or a password is not fetched",
            Error::BadCondition => "the kept ETag or date cannot be sent",
            Error::NoConnection => "no connection to the server",
            Error::ConnectTooSlow => "the server did not take the connection in time",
            Error::Certificate(Certificate::Expired) => {
                "the server's certificate is not valid at this time"
            }
            Error::Certificate(Certificate::OtherName) => {
                "the server's certificate is for another name"
            }
            Error::Certificate(Certificate::Unknown) => {
                "the server's certificate is from nobody whom this system trusts"
            }
            Error::Certificate(Certificate::Bad) => "the server's certificate is not valid",
            Error::NoCertificates => "this system has no list of certificates that it trusts",
            Error::NotSecure => "no secure connection to the server",
            Error::Silent => "the server stopped answering",
            Error::CutOff => "the connection ended before the page did",
            Error::BadAnswer(what) => return write!(f, "the server's answer is broken: {what}"),
            Error::HeadersTooLarge => "the headers of the server's answer are too large",
            Error::TooLarge => "the page is too large",
            Error::TooManyRedirects => {
                "the server sends from one address to the next without an end"
            }
            Error::LeftOrigin => "the page leads to another server",
            Error::ProxySignIn => "the proxy asks for a sign-in",
            Error::ProxyRefused => "the proxy does not let the connection through",
            Error::Stopped => "stopped",
            Error::System(code) => return write!(f, "the system reports error {code}"),
            Error::NotInThisBuild => "fetching web pages is not in this build",
        })
    }
}

impl std::error::Error for Error {}

/// Ends the fetches that it was given to, from any thread and for good. Clones are the same stop.
#[derive(Clone, Default)]
pub struct Stop(Arc<Mutex<Stopping>>);

#[derive(Default)]
struct Stopping {
    stopped: bool,
    next: u64,
    hooks: Vec<(u64, Hook)>,
}

type Hook = Box<dyn FnOnce() + Send>;

impl Stop {
    pub fn new() -> Stop {
        Stop::default()
    }

    pub fn stop(&self) {
        let hooks = {
            let mut inner = self.lock();
            inner.stopped = true;
            std::mem::take(&mut inner.hooks)
        };
        for (_, hook) in hooks {
            hook();
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.lock().stopped
    }

    /// Runs `hook` at the stop, or now if that was already. The returned guard takes it out again, but a stop at that
    /// very moment may still run it, so a hook has to own all that it uses.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    fn hook(&self, hook: impl FnOnce() + Send + 'static) -> Hooked<'_> {
        let mut inner = self.lock();
        let id = inner.next;
        inner.next += 1;
        if inner.stopped {
            drop(inner);
            hook();
        } else {
            inner.hooks.push((id, Box::new(hook)));
        }
        Hooked { stop: self, id }
    }

    fn lock(&self) -> MutexGuard<'_, Stopping> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Hooked<'a> {
    stop: &'a Stop,
    id: u64,
}

impl Drop for Hooked<'_> {
    fn drop(&mut self) {
        self.stop.lock().hooks.retain(|(id, _)| *id != self.id);
    }
}

#[derive(Clone, Copy, Debug)]
struct Limits {
    page: u64,
    headers: usize,
    connect: Duration,
    silent: Duration,
}

const LIMITS: Limits = Limits {
    page: PAGE_BYTES,
    headers: HEADER_BYTES,
    connect: CONNECT_TIME,
    silent: SILENT_TIME,
};

/// What a caller cannot change; no public function takes it.
struct Settings {
    limits: Limits,
    /// Instead of the system's list. `None` outside this crate's tests.
    #[cfg(target_os = "linux")]
    roots: Option<rustls::RootCertStore>,
    /// Instead of the system's proxy. `None` outside this crate's tests.
    #[cfg(windows)]
    proxy: Option<String>,
}

impl Settings {
    fn new() -> Settings {
        Settings {
            limits: LIMITS,
            #[cfg(target_os = "linux")]
            roots: None,
            #[cfg(windows)]
            proxy: None,
        }
    }
}

/// Fetches `request` and blocks until the page, an error or the stop.
pub fn fetch(request: &Request<'_>, stop: &Stop, caller: &mut dyn Caller) -> Result<Page, Error> {
    fetch_with(&Settings::new(), request, stop, caller)
}

fn fetch_with(
    settings: &Settings,
    request: &Request<'_>,
    stop: &Stop,
    caller: &mut dyn Caller,
) -> Result<Page, Error> {
    let mut address = Url::parse(request.address).map_err(|_| Error::BadAddress)?;
    let mut conditions = Vec::new();
    for (name, value) in [
        ("If-None-Match", request.etag),
        ("If-Modified-Since", request.last_modified),
    ] {
        if let Some(value) = value {
            if !fits_header(value) {
                return Err(Error::BadCondition);
            }
            conditions.push((name, value));
        }
    }
    let agent = user_agent();
    for followed in 0..=REDIRECTS {
        check(&address)?;
        let mut headers = vec![
            ("User-Agent", agent.as_str()),
            ("Accept", "*/*"),
            ("Accept-Encoding", "gzip"),
            ("Connection", "close"),
        ];
        headers.append(&mut conditions);
        let hop = Hop {
            address: &address,
            headers,
            settings,
            stop,
        };
        let mut receiver = Receiver::new(settings.limits, caller);
        if stop.is_stopped() {
            return Err(Error::Stopped);
        }
        let got = system::get(&hop, &mut receiver);
        // Whatever the stop broke on its way is no error of the server's.
        if stop.is_stopped() {
            return Err(Error::Stopped);
        }
        got?;
        let (head, bytes) = receiver.finish()?;
        let Some(location) = head.redirect()? else {
            return Ok(page(address, &head, bytes));
        };
        // Before the caller is asked about a step that is not taken.
        if followed == REDIRECTS {
            break;
        }
        let mut next = address
            .join(location)
            .map_err(|_| Error::BadAnswer("a redirect to no address"))?;
        if next.fragment().is_none() {
            next.set_fragment(address.fragment());
        }
        check(&next)?;
        if next.origin() != address.origin() && !caller.may_leave(&address, &next) {
            return Err(Error::LeftOrigin);
        }
        address = next;
    }
    Err(Error::TooManyRedirects)
}

/// Whether an address may be asked at all: the first one and each that a redirect names.
fn check(address: &Url) -> Result<(), Error> {
    // Without encryption only to this computer, and only in this crate's own tests: a program has no such way.
    if address.scheme() != "https"
        && !(cfg!(test) && address.scheme() == "http" && is_loopback(address))
    {
        return Err(Error::NotHttps);
    }
    if !address.username().is_empty() || address.password().is_some() {
        return Err(Error::SignInAddress);
    }
    if address.host_str().is_none_or(str::is_empty) || address.port() == Some(0) {
        return Err(Error::BadAddress);
    }
    Ok(())
}

/// This computer by number, not by name: a name could lead anywhere.
fn is_loopback(address: &Url) -> bool {
    match address.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    }
}

/// Whether a value can stand in a header without becoming another one.
fn fits_header(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && value.bytes().all(|b| (0x20..0x7f).contains(&b))
}

fn page(address: Url, head: &Head, bytes: Vec<u8>) -> Page {
    let (media_type, charset) = head.one("content-type").map(media_type).unwrap_or_default();
    // Only what `Request` takes back.
    let condition = |name| {
        head.one(name)
            .filter(|value| fits_header(value))
            .map(str::to_owned)
    };
    Page {
        address,
        status: head.status,
        media_type,
        charset,
        etag: condition("etag"),
        last_modified: condition("last-modified"),
        bytes,
    }
}

/// `Text/HTML; charset="UTF-8"` as `text/html` and `utf-8`.
fn media_type(value: &str) -> (Option<String>, Option<String>) {
    let mut parts = value.split(';').map(str::trim);
    let media = parts
        .next()
        .filter(|m| m.contains('/'))
        .map(str::to_ascii_lowercase);
    let charset = parts.find_map(|part| {
        let (name, value) = part.split_once('=')?;
        let value = value.trim().trim_matches('"');
        (name.trim().eq_ignore_ascii_case("charset") && !value.is_empty())
            .then(|| value.to_ascii_lowercase())
    });
    (media, charset)
}

/// One request to one address, for the system's half.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
struct Hop<'a> {
    address: &'a Url,
    /// All that is sent beside `Host`.
    headers: Vec<(&'a str, &'a str)>,
    settings: &'a Settings,
    stop: &'a Stop,
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
impl Hop<'_> {
    /// Path and query as they are sent; the fragment stays here.
    fn target(&self) -> &str {
        &self.address[url::Position::BeforePath..url::Position::AfterQuery]
    }
}

/// How the end of an answer's body is known.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    /// There is no body, or nobody wants it.
    Empty,
    Length(u64),
    Chunked,
    /// The end of the connection.
    Close,
}

/// Takes an answer from the system's half and holds it to the rules and the limits, the same for every system.
struct Receiver<'a> {
    limits: Limits,
    caller: &'a mut dyn Caller,
    head: Option<Head>,
    received: u64,
    total: Option<u64>,
    body: Body,
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
impl<'a> Receiver<'a> {
    fn new(limits: Limits, caller: &'a mut dyn Caller) -> Receiver<'a> {
        let body = Body::Plain(Capped {
            bytes: Vec::new(),
            limit: limits.page,
        });
        Receiver {
            limits,
            caller,
            head: None,
            received: 0,
            total: None,
            body,
        }
    }

    /// The status line and the headers, each with its line end.
    fn head(&mut self, raw: &[u8]) -> Result<Framing, Error> {
        if raw.len() > self.limits.headers {
            return Err(Error::HeadersTooLarge);
        }
        let head = Head::parse(raw)?;
        if head.status == 407 {
            // It is the proxy that speaks here, and its text must not pass for the server's.
            return Err(Error::ProxySignIn);
        }
        let mut framing = head.framing()?;
        if head.redirect()?.is_some() {
            framing = Framing::Empty;
        }
        if framing != Framing::Empty {
            if let Framing::Length(length) = framing {
                if length > self.limits.page {
                    return Err(Error::TooLarge);
                }
                self.total = Some(length);
            }
            if head.is_gzip()? {
                let capped = Capped {
                    bytes: Vec::new(),
                    limit: self.limits.page,
                };
                self.body = Body::Gzip(Box::new(MultiGzDecoder::new(capped)));
            }
        }
        self.head = Some(head);
        Ok(framing)
    }

    /// The next bytes of the body, without the marks of its chunks.
    fn body(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.received += bytes.len() as u64;
        if self.received > self.limits.page {
            return Err(Error::TooLarge);
        }
        match &mut self.body {
            Body::Plain(capped) => capped.write_all(bytes),
            Body::Gzip(gzip) => gzip.write_all(bytes),
        }
        .map_err(|error| body_error(&error))?;
        self.caller.progress(Progress {
            received: self.received,
            total: self.total,
        });
        Ok(())
    }

    fn finish(self) -> Result<(Head, Vec<u8>), Error> {
        let head = self.head.ok_or(Error::CutOff)?;
        let capped = match self.body {
            Body::Plain(capped) => capped,
            // No byte at all is an empty page, although it is no gzip.
            Body::Gzip(_) if self.received == 0 => return Ok((head, Vec::new())),
            Body::Gzip(gzip) => gzip.finish().map_err(|error| body_error(&error))?,
        };
        Ok((head, capped.bytes))
    }
}

enum Body {
    Plain(Capped),
    Gzip(Box<MultiGzDecoder<Capped>>),
}

/// Bytes up to a limit. Gzip writes into it piece by piece, so a small file that unpacks into a huge one ends here.
struct Capped {
    bytes: Vec<u8>,
    limit: u64,
}

impl Write for Capped {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if (self.bytes.len() + bytes.len()) as u64 > self.limit {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn body_error(error: &io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::FileTooLarge => Error::TooLarge,
        _ => Error::BadAnswer("its gzip cannot be unpacked"),
    }
}

/// The status and the headers of an answer, their names in lower case.
#[derive(Debug)]
struct Head {
    status: u16,
    fields: Vec<(String, String)>,
}

impl Head {
    fn parse(raw: &[u8]) -> Result<Head, Error> {
        let text = String::from_utf8_lossy(raw);
        let mut lines = text.split("\r\n");
        let status = lines
            .next()
            .and_then(status)
            .ok_or(Error::BadAnswer("it is not HTTP"))?;
        let mut fields = Vec::new();
        for line in lines.take_while(|line| !line.is_empty()) {
            // A line that goes on in the next one, or half a line break: two programs could read two different things.
            if line.starts_with([' ', '\t']) || line.contains(['\r', '\n']) {
                return Err(Error::BadAnswer("a header with a line break"));
            }
            let (name, value) = line
                .split_once(':')
                .ok_or(Error::BadAnswer("a header without a name"))?;
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_graphic() && !b"()<>@,;\\\"/[]?={}".contains(&b))
            {
                return Err(Error::BadAnswer("a header without a name"));
            }
            let value = value.trim_matches([' ', '\t']);
            if value.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
                return Err(Error::BadAnswer("a header with control characters"));
            }
            fields.push((name.to_ascii_lowercase(), value.to_owned()));
        }
        Ok(Head { status, fields })
    }

    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.fields
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }

    fn one(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }

    fn framing(&self) -> Result<Framing, Error> {
        let mut length = None;
        for value in self
            .all("content-length")
            .flat_map(|value| value.split(','))
        {
            let value = value.trim();
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Error::BadAnswer("a length that is no number"));
            }
            let value = value.parse::<u64>().map_err(|_| Error::TooLarge)?;
            if length.is_some_and(|before| before != value) {
                return Err(Error::BadAnswer("two different lengths"));
            }
            length = Some(value);
        }
        let mut codings = self.all("transfer-encoding");
        let chunked = match (codings.next(), codings.next()) {
            (None, _) => false,
            (Some(coding), None) if coding.eq_ignore_ascii_case("chunked") => true,
            _ => return Err(Error::BadAnswer("an unknown transfer encoding")),
        };
        if matches!(self.status, 100..=199 | 204 | 304) {
            return Ok(Framing::Empty);
        }
        match (chunked, length) {
            (true, Some(_)) => Err(Error::BadAnswer("chunks and a length at once")),
            (true, None) => Ok(Framing::Chunked),
            (false, Some(length)) => Ok(Framing::Length(length)),
            (false, None) => Ok(Framing::Close),
        }
    }

    fn is_gzip(&self) -> Result<bool, Error> {
        let mut gzip = false;
        for coding in self
            .all("content-encoding")
            .flat_map(|value| value.split(','))
        {
            match coding.trim().to_ascii_lowercase().as_str() {
                "" | "identity" => {}
                "gzip" | "x-gzip" if !gzip => gzip = true,
                _ => return Err(Error::BadAnswer("an encoding that was not asked for")),
            }
        }
        Ok(gzip)
    }

    /// Where the answer sends to, if it does.
    fn redirect(&self) -> Result<Option<&str>, Error> {
        if !matches!(self.status, 301 | 302 | 303 | 307 | 308) {
            return Ok(None);
        }
        let mut places = self.all("location");
        let first = places.next();
        if places.any(|place| Some(place) != first) {
            return Err(Error::BadAnswer("two different redirects"));
        }
        Ok(first)
    }
}

/// The number in `HTTP/1.1 200 OK`.
fn status(line: &str) -> Option<u16> {
    let rest = line.strip_prefix("HTTP/1.")?;
    let rest = rest
        .strip_prefix(|c: char| c.is_ascii_digit())?
        .strip_prefix(' ')?;
    let (number, reason) = rest.split_at_checked(3)?;
    // Half a line break in the reason would hide the header after it.
    let fine = number.bytes().all(|b| b.is_ascii_digit())
        && (reason.is_empty() || reason.starts_with(' '))
        && !reason.contains(['\r', '\n', '\0']);
    number
        .parse()
        .ok()
        .filter(|status| fine && (100..600).contains(status))
}
