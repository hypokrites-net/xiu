use super::{focus_due, resolve};
use crate::os::VisualSettings;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::{fs::OpenOptionsExt, net::UnixStream};
use std::path::Path;
use std::time::Instant;
use xiu_core::linux::settings::MAX_BYTES;
use xiu_core::wake::WakeSender;

mod x11;
use x11::XSettings;

fn read_file(path: &Path) -> Option<Vec<u8>> {
    // Don't wait for a writer on a FIFO. Bound the read even if the file
    // grows after stat or the filesystem reports a misleading size.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 == meta.len()).then_some(bytes)
}

/// The UI end of a wake pipe. Dropping it also wakes and stops the worker.
pub(crate) struct Monitor {
    focus: UnixStream,
    last: Instant,
}

impl Monitor {
    pub fn start<P: Send + 'static>(
        settings: VisualSettings,
        events: WakeSender<P>,
    ) -> Option<Self> {
        let (focus, mut worker) = UnixStream::pair().ok()?;
        focus.set_nonblocking(true).ok()?;
        std::thread::Builder::new()
            .name("desktop-settings".into())
            .spawn(move || {
                let mut x = XSettings::connect();
                loop {
                    let snapshot = x.as_mut().and_then(XSettings::read).unwrap_or_default();
                    let value = resolve(snapshot, |name| std::env::var_os(name), read_file);
                    settings.publish(value, &events);
                    if !wait_for_change(&mut worker, &mut x) {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            focus,
            last: Instant::now(),
        })
    }

    pub fn focused(&mut self) {
        if focus_due(&mut self.last, Instant::now()) {
            let _ = self.focus.write(&[1]);
        }
    }
}

fn wait_for_change(focus: &mut UnixStream, x: &mut Option<XSettings>) -> bool {
    loop {
        // A reply may have pulled events into x11rb's own queue already.
        if let Some(server) = x {
            match server.changed() {
                Ok(true) => return true,
                Ok(false) => {}
                Err(_) => {
                    *x = None;
                    return true;
                }
            }
        }
        let poll = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut fds = [
            poll(focus.as_raw_fd()),
            poll(x.as_ref().map_or(-1, |s| s.conn.stream().as_raw_fd())),
        ];
        // SAFETY: both descriptors stay borrowed during poll. A negative
        // descriptor is ignored when the desktop has no X display.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        }
        if fds[0].revents != 0 {
            return matches!(focus.read(&mut [0; 64]), Ok(1..));
        }
    }
}
