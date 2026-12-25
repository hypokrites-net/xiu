//! Block in poll on a private worker. The window only writes a wake byte
//! to a nonblocking local socket, never to either bus.
use super::super::{Change, Event};
use super::*;
use std::io::{self, ErrorKind};
use std::os::{
    fd::{AsRawFd, FromRawFd},
    linux::net::SocketAddrExt,
    unix::{
        ffi::OsStrExt,
        net::{SocketAddr, UnixStream},
    },
};
use std::sync::Weak;
use winit::window::Window;

pub(in crate::window::access) struct Teller {
    pending: Arc<Pending>,
    wake: UnixStream,
    x11: Option<Weak<Window>>,
}
impl Teller {
    pub fn start(link: Link, x11: Option<Weak<Window>>) -> Option<Self> {
        let (wake, pipe) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let pending = Arc::<Pending>::default();
        let frames = pending.clone();
        std::thread::Builder::new()
            .name("at-spi".into())
            .spawn(move || run(Worker(pipe), link, frames))
            .ok()?;
        Some(Self { wake, pending, x11 })
    }
    pub fn tell(&mut self, tree: Arc<Tree>, changes: Vec<Change>, events: Vec<Event>) {
        let origin = self
            .x11
            .as_ref()
            .and_then(Weak::upgrade)
            .and_then(|window| window.inner_position().ok())
            .map(|p| (p.x, p.y));
        self.pending.post(events::Frame {
            tree,
            changes,
            events,
            origin,
        });
        let _ = self.wake.write(&[1]);
    }
}

fn address(entry: &str) -> Option<SocketAddr> {
    let (key, value) = entry
        .strip_prefix("unix:")?
        .split(',')
        .filter_map(|arg| arg.split_once('='))
        .find(|(k, _)| matches!(*k, "path" | "abstract"))?;
    let mut bytes = value.bytes();
    let mut name = Vec::new();
    while let Some(b) = bytes.next() {
        name.push(if b == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else {
            b
        });
        if name.len() > 107 {
            return None;
        }
    }
    if name.is_empty() {
        return None;
    }
    if key == "abstract" {
        SocketAddr::from_abstract_name(name).ok()
    } else if name[0] == b'/' {
        SocketAddr::from_pathname(std::ffi::OsStr::from_bytes(&name)).ok()
    } else {
        None
    }
}

// A full AF_UNIX listen queue can block even before authentication.
// Linux returns EAGAIN for that case on a nonblocking socket. Retry
// through the same backoff as a lost connection.
fn connect(addr: SocketAddr) -> Option<UnixStream> {
    let mut raw = libc::sockaddr_un {
        sun_family: libc::AF_UNIX as _,
        sun_path: [0; 108],
    };
    let (start, bytes) = match addr.as_pathname() {
        Some(path) => (0, path.as_os_str().as_bytes()),
        None => (1, addr.as_abstract_name()?),
    };
    if bytes.len() >= raw.sun_path.len() {
        return None;
    }
    for (dst, src) in raw.sun_path.get_mut(start..)?.iter_mut().zip(bytes) {
        *dst = *src as _;
    }
    let len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1;
    // SAFETY: socket returns a fresh descriptor or -1. The stream takes
    // sole ownership and closes it on every failure path.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: fd is the valid, owned stream descriptor above.
    let io = unsafe { UnixStream::from_raw_fd(fd) };
    // SAFETY: address() caps names at 107 bytes, leaving one NUL
    // (leading for abstract addresses, trailing for filesystem paths).
    if unsafe { libc::connect(fd, (&raw as *const libc::sockaddr_un).cast(), len as _) } != 0 {
        return None;
    }
    io.set_nonblocking(false).ok()?;
    Some(io)
}

struct Socket {
    io: UnixStream,
    until: Instant,
}
impl Transport for Socket {
    fn begin(&mut self) {
        self.until = Instant::now() + Duration::from_secs(2)
    }
}
impl Socket {
    fn remaining(&self) -> Result<Duration> {
        self.until
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| ErrorKind::TimedOut.into())
    }
}
impl Read for Socket {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        self.io.set_read_timeout(Some(self.remaining()?))?;
        self.io.read(b)
    }
}
impl Write for Socket {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        self.io.set_write_timeout(Some(self.remaining()?))?;
        self.io.write(b)
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

struct Worker(UnixStream);
impl Worker {
    fn poll(
        &mut self,
        session: Option<&Socket>,
        reader: Option<&Socket>,
        timeout: i32,
    ) -> Result<Ready> {
        let fd = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut fds = [
            fd(self.0.as_raw_fd()),
            fd(session.map_or(-1, |s| s.io.as_raw_fd())),
            fd(reader.map_or(-1, |s| s.io.as_raw_fd())),
        ];
        loop {
            // SAFETY: the three descriptors are borrowed for the whole call.
            if unsafe { libc::poll(fds.as_mut_ptr(), 3, timeout) } >= 0 {
                break;
            }
            let e = io::Error::last_os_error();
            if e.kind() != ErrorKind::Interrupted {
                return Err(e);
            }
        }
        let frame = fds[0].revents != 0;
        if frame && (fds[0].revents & libc::POLLHUP != 0 || self.0.read(&mut [0; 256])? == 0) {
            return Err(ErrorKind::BrokenPipe.into());
        }
        Ok(Ready {
            session: fds[1].revents != 0,
            reader: fds[2].revents != 0,
            frame,
        })
    }
}
impl Host for Worker {
    type Stream = Socket;
    fn open(&self, list: Option<&str>) -> Result<Bus<Socket>> {
        // SAFETY: geteuid has no arguments or failure case.
        let uid = unsafe { libc::geteuid() };
        let session;
        let list = match list {
            Some(list) => list,
            None => {
                session = std::env::var("DBUS_SESSION_BUS_ADDRESS")
                    .ok()
                    .or_else(|| {
                        std::env::var("XDG_RUNTIME_DIR")
                            .ok()
                            .map(|dir| format!("unix:path={dir}/bus"))
                    })
                    .ok_or_else(wire::bad)?;
                &session
            }
        };
        let io = list
            .split(';')
            .filter_map(address)
            .take(8)
            .find_map(connect)
            .ok_or_else(wire::bad)?;
        Bus::open(
            Socket {
                io,
                until: Instant::now(),
            },
            uid,
        )
    }
    fn wait(&mut self, session: &Socket, reader: Option<&Socket>) -> Result<Ready> {
        self.poll(Some(session), reader, -1)
    }
    fn pause(&mut self, duration: Duration) -> bool {
        let until = Instant::now() + duration;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            if self.poll(None, None, left.as_millis() as i32 + 1).is_err() {
                return false;
            }
        }
        true
    }
}

#[test]
fn unix_addresses_only() {
    assert_eq!(
        address("unix:guid=g,abstract=a%00b%2c")
            .unwrap()
            .as_abstract_name(),
        Some(&b"a\0b,"[..])
    );
    for name in [
        "tcp:host=example",
        "unix:path=relative",
        "unix:abstract=%zz",
        "unix:abstract=",
    ] {
        assert!(address(name).is_none());
    }
    assert!(address(&format!("unix:abstract={}", "z".repeat(108))).is_none());
}
