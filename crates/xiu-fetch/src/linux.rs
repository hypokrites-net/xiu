//! Linux: rustls with the certificates that the system keeps, and HTTP/1.1 with one request for each connection.

use super::{Certificate, Error, Framing, Head, Hop, Receiver, Settings};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{CertificateError, ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use url::{Host, Url};

/// Where the distributions keep the one file with all certificates that they trust; the first that is there counts.
/// No variable of the environment changes it.
const ROOTS: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/ssl/cert.pem",
];

/// The longest line before a chunk: its size and what a server may add to that.
const CHUNK_LINE: usize = 256;

pub(crate) fn get(hop: &Hop<'_>, receiver: &mut Receiver<'_>) -> Result<(), Error> {
    let limits = hop.settings.limits;
    let deadline = Instant::now() + limits.connect;
    // Before the connection: a system without certificates needs none.
    let tls = match hop.address.scheme() {
        "https" => Some(client(hop)?),
        _ => None,
    };
    let tcp = connect(hop, deadline)?;
    let closer = tcp.try_clone().map_err(|error| system(&error))?;
    let _hooked = hop.stop.hook(move || {
        let _ = closer.shutdown(Shutdown::Both);
    });
    let mut tcp = Timed {
        tcp,
        silent: limits.connect,
        deadline: Some(deadline),
    };
    let mut stream = match tls {
        Some(mut tls) => {
            while tls.is_handshaking() {
                tls.complete_io(&mut tcp)
                    .map_err(|error| handshake(&error))?;
            }
            Stream::Secure(Box::new(StreamOwned::new(tls, tcp)))
        }
        None => Stream::Plain(tcp),
    };

    let head_deadline = Instant::now() + limits.silent;
    let timed = stream.timed();
    timed.silent = limits.silent;
    timed.deadline = Some(head_deadline);
    let host = &hop.address[url::Position::BeforeHost..url::Position::AfterPort];
    let mut request = format!("GET {} HTTP/1.1\r\nHost: {host}\r\n", hop.target());
    for (name, value) in &hop.headers {
        request.extend([name, ": ", value, "\r\n"]);
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|error| transfer(&error))?;

    let mut wire = Wire {
        stream,
        buffer: vec![0; 64 * 1024],
        from: 0,
        to: 0,
    };
    let mut left = limits.headers;
    let head = loop {
        let head = wire.head(&mut left)?;
        // 100 and 103 go before the answer itself; 101 changes the protocol, which nobody asked for.
        match Head::parse(&head)?.status {
            101 => return Err(Error::BadAnswer("another protocol")),
            100..=199 => {}
            _ => break head,
        }
    };
    let framing = receiver.head(&head)?;
    wire.stream.timed().deadline = None;
    match framing {
        Framing::Empty => Ok(()),
        Framing::Length(length) => wire.exactly(length, hop, receiver),
        Framing::Chunked => wire.chunks(limits.headers, hop, receiver),
        Framing::Close => loop {
            if wire.from == wire.to && wire.fill()? == 0 {
                return Ok(());
            }
            wire.pass(u64::MAX, hop, receiver)?;
        },
    }
}

/// The name and the connection on a thread of their own: the system lets neither be stopped, but it can be left alone.
/// Such a thread ends by itself, at the latest when the time to connect is over and the name has an answer.
fn connect(hop: &Hop<'_>, deadline: Instant) -> Result<TcpStream, Error> {
    let port = hop
        .address
        .port_or_known_default()
        .ok_or(Error::BadAddress)?;
    let target = match hop.address.host() {
        Some(Host::Domain(name)) => (name.to_owned(), port),
        Some(Host::Ipv4(ip)) => (ip.to_string(), port),
        Some(Host::Ipv6(ip)) => (ip.to_string(), port),
        None => return Err(Error::BadAddress),
    };
    let (sender, connected) = mpsc::channel();
    let stopped = sender.clone();
    let _hooked = hop.stop.hook(move || {
        let _ = stopped.send(Err(Error::Stopped));
    });
    std::thread::Builder::new()
        .name("fetch-connect".into())
        .spawn(move || {
            let _ = sender.send(first_of(&target, deadline));
        })
        .map_err(|error| system(&error))?;
    match connected.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(result) => result,
        Err(_) => Err(Error::ConnectTooSlow),
    }
}

/// The first address of the name that answers. Each gets its share of the time, so that one that is silent, such as
/// IPv6 behind a router that drops it, leaves some for the next.
fn first_of(target: &(String, u16), deadline: Instant) -> Result<TcpStream, Error> {
    let addresses: Vec<_> = target
        .to_socket_addrs()
        .map_err(|_| Error::NoConnection)?
        .collect();
    let mut result = Err(Error::NoConnection);
    for (index, address) in addresses.iter().enumerate() {
        let left =
            deadline.saturating_duration_since(Instant::now()) / (addresses.len() - index) as u32;
        if left.is_zero() {
            return Err(Error::ConnectTooSlow);
        }
        match TcpStream::connect_timeout(address, left) {
            Ok(tcp) => return Ok(tcp),
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                result = Err(Error::ConnectTooSlow)
            }
            Err(_) => {}
        }
    }
    result
}

fn client(hop: &Hop<'_>) -> Result<ClientConnection, Error> {
    // Said to be old for its lack of post-quantum algorithms; the other one, aws-lc, is not allowed here (deny.toml).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| Error::NotSecure)?
        .with_root_certificates(roots(hop.settings)?)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    // Nothing of one page is kept for the next.
    config.resumption = rustls::client::Resumption::disabled();
    ClientConnection::new(Arc::new(config), server_name(hop.address)?).map_err(|_| Error::NotSecure)
}

fn server_name(address: &Url) -> Result<ServerName<'static>, Error> {
    match address.host() {
        Some(Host::Domain(name)) => {
            ServerName::try_from(name.to_owned()).map_err(|_| Error::BadAddress)
        }
        Some(Host::Ipv4(ip)) => Ok(ServerName::from(std::net::IpAddr::from(ip))),
        Some(Host::Ipv6(ip)) => Ok(ServerName::from(std::net::IpAddr::from(ip))),
        None => Err(Error::BadAddress),
    }
}

fn roots(settings: &Settings) -> Result<RootCertStore, Error> {
    if let Some(roots) = &settings.roots {
        return Ok(roots.clone());
    }
    for path in ROOTS {
        let Ok(list) = std::fs::read(path) else {
            continue;
        };
        let mut roots = RootCertStore::empty();
        // Some lists have certificates that are too old to be read; the others count all the same.
        roots.add_parsable_certificates(CertificateDer::pem_slice_iter(&list).flatten());
        if !roots.is_empty() {
            return Ok(roots);
        }
    }
    Err(Error::NoCertificates)
}

enum Stream {
    Plain(Timed),
    Secure(Box<StreamOwned<ClientConnection, Timed>>),
}

impl Stream {
    fn timed(&mut self) -> &mut Timed {
        match self {
            Stream::Plain(tcp) => tcp,
            Stream::Secure(tls) => &mut tls.sock,
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(tcp) => tcp.read(buffer),
            Stream::Secure(tls) => tls.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(tcp) => tcp.write(bytes),
            Stream::Secure(tls) => tls.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(tcp) => tcp.flush(),
            Stream::Secure(tls) => tls.flush(),
        }
    }
}

/// A connection whose every step has an end: after `silent`, and at `deadline` however the bytes trickle.
struct Timed {
    tcp: TcpStream,
    silent: Duration,
    deadline: Option<Instant>,
}

impl Timed {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = match self.deadline {
            Some(deadline) => deadline
                .saturating_duration_since(Instant::now())
                .min(self.silent),
            None => self.silent,
        };
        // The system would take zero for "without an end".
        if left.is_zero() {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(Some(left))
        }
    }
}

impl Read for Timed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(self.left()?)?;
        self.tcp.read(buffer)
    }
}

impl Write for Timed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(self.left()?)?;
        self.tcp.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

/// The answer as it comes in; `buffer[from..to]` is read and not yet used.
struct Wire {
    stream: Stream,
    buffer: Vec<u8>,
    from: usize,
    to: usize,
}

impl Wire {
    /// More bytes into the empty buffer; 0 at the end of the connection.
    fn fill(&mut self) -> Result<usize, Error> {
        self.from = 0;
        self.to = 0;
        loop {
            match self.stream.read(&mut self.buffer) {
                Ok(count) => {
                    self.to = count;
                    return Ok(count);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(transfer(&error)),
            }
        }
    }

    fn byte(&mut self) -> Result<u8, Error> {
        if self.from == self.to && self.fill()? == 0 {
            return Err(Error::CutOff);
        }
        self.from += 1;
        Ok(self.buffer[self.from - 1])
    }

    /// Up to and with the empty line; `left` counts down over all heads of one answer.
    fn head(&mut self, left: &mut usize) -> Result<Vec<u8>, Error> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            *left = left.checked_sub(1).ok_or(Error::HeadersTooLarge)?;
            head.push(self.byte()?);
        }
        Ok(head)
    }

    /// A line without its end; `None` if it is longer than `most`.
    fn line(&mut self, most: usize) -> Result<Option<Vec<u8>>, Error> {
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            if line.len() == most + 2 {
                return Ok(None);
            }
            line.push(self.byte()?);
        }
        line.truncate(line.len() - 2);
        Ok(Some(line))
    }

    /// What the buffer has, but no more than `most`, to the receiver.
    fn pass(
        &mut self,
        most: u64,
        hop: &Hop<'_>,
        receiver: &mut Receiver<'_>,
    ) -> Result<u64, Error> {
        if hop.stop.is_stopped() {
            return Err(Error::Stopped);
        }
        let count = most.min((self.to - self.from) as u64) as usize;
        receiver.body(&self.buffer[self.from..self.from + count])?;
        self.from += count;
        Ok(count as u64)
    }

    fn exactly(
        &mut self,
        mut left: u64,
        hop: &Hop<'_>,
        receiver: &mut Receiver<'_>,
    ) -> Result<(), Error> {
        while left > 0 {
            if self.from == self.to && self.fill()? == 0 {
                return Err(Error::CutOff);
            }
            left -= self.pass(left, hop, receiver)?;
        }
        Ok(())
    }

    fn chunks(
        &mut self,
        trailers: usize,
        hop: &Hop<'_>,
        receiver: &mut Receiver<'_>,
    ) -> Result<(), Error> {
        const BROKEN: Error = Error::BadAnswer("a broken chunk");
        loop {
            let line = self.line(CHUNK_LINE)?.ok_or(BROKEN)?;
            let size = line
                .split(|b| *b == b';')
                .next()
                .unwrap_or_default()
                .trim_ascii_end();
            // from_str_radix would take a sign as well
            if size.is_empty() || !size.iter().all(u8::is_ascii_hexdigit) || line.contains(&b'\n') {
                return Err(BROKEN);
            }
            let size = std::str::from_utf8(size).map_err(|_| BROKEN)?;
            let size = u64::from_str_radix(size, 16).map_err(|_| BROKEN)?;
            if size == 0 {
                break;
            }
            self.exactly(size, hop, receiver)?;
            if [self.byte()?, self.byte()?] != *b"\r\n" {
                return Err(BROKEN);
            }
        }
        // Headers after the last chunk are allowed, and nobody needs them.
        let mut left = trailers;
        loop {
            let line = self.line(left)?.ok_or(Error::HeadersTooLarge)?;
            if line.is_empty() {
                return Ok(());
            }
            left = left.saturating_sub(line.len() + 2);
        }
    }
}

fn system(error: &io::Error) -> Error {
    error.raw_os_error().map_or(Error::NoConnection, |code| {
        Error::System(code.unsigned_abs())
    })
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

fn transfer(error: &io::Error) -> Error {
    if is_timeout(error) {
        Error::Silent
    } else {
        Error::CutOff
    }
}

fn handshake(error: &io::Error) -> Error {
    if is_timeout(error) {
        return Error::ConnectTooSlow;
    }
    let Some(error) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    else {
        return Error::NotSecure;
    };
    let rustls::Error::InvalidCertificate(why) = error else {
        return Error::NotSecure;
    };
    Error::Certificate(match why {
        CertificateError::Expired
        | CertificateError::ExpiredContext { .. }
        | CertificateError::NotValidYet
        | CertificateError::NotValidYetContext { .. } => Certificate::Expired,
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
            Certificate::OtherName
        }
        CertificateError::UnknownIssuer => Certificate::Unknown,
        _ => Certificate::Bad,
    })
}
