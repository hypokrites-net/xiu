//! AT-SPI provider. Only the socket and wake pipe need Linux.
use super::{Link, Tree};
use bus::Bus;
use events::Pending;
use map::View;
use std::io::{Read, Result, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod bus;
mod events;
#[cfg(target_os = "linux")]
mod linux;
mod map;
mod text;
mod wire;
#[cfg(target_os = "linux")]
pub(super) use linux::Teller;
#[cfg(test)]
mod tests;

trait Transport: Read + Write {
    /// Start an absolute deadline, including short reads and writes.
    fn begin(&mut self);
}

#[derive(Default)]
struct Ready {
    session: bool,
    reader: bool,
    frame: bool,
}
trait Host {
    type Stream: Transport;
    fn open(&self, address: Option<&str>) -> Result<Bus<Self::Stream>>;
    fn wait(&mut self, session: &Self::Stream, reader: Option<&Self::Stream>) -> Result<Ready>;
    fn pause(&mut self, duration: Duration) -> bool;
}

fn run(mut host: impl Host, link: Link, pending: Arc<Pending>) {
    let mut delay = Duration::from_millis(250);
    loop {
        let since = Instant::now();
        let _ = session(&mut host, &link, &pending);
        if link.state().wanted {
            link.disconnect()
        }
        pending.take();
        if since.elapsed() > Duration::from_secs(30) {
            delay = Duration::from_millis(250)
        }
        if !host.pause(delay) {
            break;
        }
        delay = (delay * 2).min(Duration::from_secs(30));
    }
}

fn session(host: &mut impl Host, link: &Link, pending: &Pending) -> Result<()> {
    let mut session = host.open(None)?;
    let mut status = session.monitor()?;
    loop {
        while !status.active() {
            let ready = host.wait(&session.io, None)?;
            if ready.frame {
                pending.take();
            }
            if ready.session {
                status.receive(&mut session)?
            }
        }
        let mut reader = host.open(Some(&session.address(&status)?))?;
        link.connect();
        let mut app = None;
        let mut old: Option<Arc<Tree>> = None;
        let mut origin = None;
        while status.active() {
            let ready = host.wait(&session.io, app.as_ref().map(|_| &reader.io))?;
            if ready.session {
                status.receive(&mut session)?;
                if !status.active() {
                    break;
                }
            }
            if ready.frame
                && let Some(frame) = pending.take()
            {
                origin = frame.origin;
                if app.is_none() {
                    app = Some(reader.embed(link, origin)?)
                }
                let view = View {
                    app: app.as_ref().ok_or_else(wire::bad)?,
                    tree: &frame.tree,
                    link,
                    origin,
                };
                let mut changes = frame.changes;
                // A coalesced frame may still have a small structural delta.
                if matches!(changes.first(), Some(super::Change::Everything))
                    && let Some(before) = old.as_deref()
                {
                    changes.clear();
                    super::tree::changes(before, &frame.tree, &mut changes);
                }
                for m in view.signals(old.as_deref(), &changes, &frame.events) {
                    if !link.tree().is_some_and(|t| {
                        t.focus == frame.tree.focus
                            && t.document().map(|n| n.id) == frame.tree.document().map(|n| n.id)
                    }) {
                        break;
                    }
                    reader.send(&m)?;
                }
                old = Some(frame.tree);
            }
            if ready.reader
                && let Some(app) = &mut app
            {
                let q = reader.read()?;
                let tree = link.tree().ok_or_else(wire::bad)?;
                let view = View {
                    tree: &tree,
                    link,
                    app,
                    origin,
                };
                if let Some(id) = reader.serve(&q, &view)? {
                    app.id = id
                }
            }
        }
        link.disconnect();
        pending.take();
    }
}
