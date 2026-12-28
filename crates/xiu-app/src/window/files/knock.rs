//! The way to the files of an SFTP server. The system's SSH client starts in a tab like any other and asks there what it
//! has to ask. Its data has two pipes of its own. Once a server of files answers on them, the folder takes the tab.
use super::sftp::Sftp;
use super::source::{Done, Link, Source};
use super::*;
use std::io::{self, Write};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use xiu_pty::session::Session;

/// A client that is on its way.
pub(super) struct Knock {
    id: u64,
    session: Arc<Session>,
    told: Receiver<Done<(Link, Vec<u8>)>>,
}

impl Knock {
    pub(super) fn of(&self, id: u64) -> bool {
        self.id == id
    }
}

/// The way to the client. The client and its terminal are there as long as somebody can ask it something. What it says
/// is read by a thread that ends only after the client, so it is not there that they are held.
struct Held {
    to: Box<dyn Write + Send>,
    _session: Arc<Session>,
}

impl Write for Held {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.to.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// The words with which a shell on another computer starts in this folder, as one option of the SSH client. None for a
/// name that cannot be said there. Which shell reads it is not known, and each has other quotes: to `cmd` they are none
/// at all, others know `\` in them. So only characters that mean nothing to any of them are taken.
pub(super) fn starts_in(path: &[u8]) -> Option<String> {
    let path = std::str::from_utf8(path).ok()?;
    let means_nothing = |c: char| c.is_alphanumeric() || " /._-+,=@~#()[]:".contains(c);
    if !path.starts_with('/') || !path.chars().all(means_nothing) {
        return None;
    }
    Some(format!(
        "-oRemoteCommand=cd -- '{path}'; exec \"$SHELL\" -l"
    ))
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Tab `id` has started what `url` asks for. If that brings files, the folder comes when they do.
    pub(in crate::window) fn await_folder(&mut self, id: u64, url: &str) {
        let place = places::Place::server("", url);
        let Some(tab) = self.surfaces.get_mut(id) else {
            return;
        };
        let (Some((from, to)), Some(place)) = (tab.take_data(), place) else {
            return;
        };
        let session = tab.session.clone();
        let to = Held {
            to,
            _session: session.clone(),
        };
        let (tell, told) = channel();
        let events = self.events.clone();
        let look = move || {
            let mut sftp = Sftp::open(from, Box::new(to))?;
            let path = match place.path.is_empty() {
                true => sftp.first()?,
                false => place.path,
            };
            Ok((Link::new(Box::new(sftp), &place.address), path))
        };
        let thread = std::thread::Builder::new().name("sftp".into());
        let begun = thread.spawn(move || {
            let _ = tell.send(look());
            events.send(UserEvent::Wake);
        });
        if begun.is_err() {
            log::warn!("no thread for the files of another computer");
        }
        // Another start in the same tab makes the one before it void.
        self.html.folders.knocks.retain(|knock| knock.id != id);
        self.html.folders.knocks.push(Knock { id, session, told });
    }

    /// The folders that have come. Whether there was one.
    pub(super) fn hear_knocks(&mut self) -> bool {
        let mut come = Vec::new();
        self.html
            .folders
            .knocks
            .retain(|knock| match knock.told.try_recv() {
                Err(TryRecvError::Empty) => true,
                Ok(Ok(folder)) => {
                    come.push((knock.id, knock.session.clone(), folder));
                    false
                }
                // The client itself has said why, and its tab shows it.
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => false,
            });
        let any = !come.is_empty();
        for (id, session, (link, path)) in come {
            let attaches = self
                .surfaces
                .tabs
                .by_id_mut(id)
                .is_some_and(|slot| slot.attaches());
            self.let_in(id, &session, link, path);
            if attaches && let Some(x) = self.html.folders.tabs.get_mut(&id) {
                x.message = Some(
                    "To have this folder among those of this computer, choose Attach in its menu."
                        .into(),
                );
            }
        }
        any
    }

    fn let_in(&mut self, id: u64, session: &Arc<Session>, link: Link, path: Vec<u8>) {
        let own = |tab: &&mut Tab| Arc::ptr_eq(&tab.session, session);
        let tab = self.surfaces.get_mut(id).filter(own);
        // A tab that is asked whether it may close, or closes, stays what it is.
        if tab.is_none_or(|tab| tab.close_target().is_some()) {
            return;
        }
        let front = self.surfaces.active_id() == id;
        if front {
            self.leave_surface();
        }
        let slot = self.surfaces.tabs.by_id_mut(id).unwrap();
        if let Some(tab) = slot.pty.take() {
            tab.state.with(|s| s.term.leave_history_budget());
        }
        slot.forget_find();
        self.surfaces.sessions.remove(id);
        self.show_folder(id, link, path);
        if front {
            self.surfaces.front = Front::Tab;
            self.text_follows(false);
            self.sync_console();
            self.transfer_owner();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_elsewhere_starts_in_a_folder_and_does_nothing_that_its_name_says() {
        for path in ["/srv", "/C:/Übung (2)/a_b-c, d.e"] {
            let option = format!("-oRemoteCommand=cd -- '{path}'; exec \"$SHELL\" -l");
            assert_eq!(starts_in(path.as_bytes()), Some(option));
        }
        for none in [&b"/a\nb"[..], b"/\xff", b"-x", b""] {
            assert_eq!(starts_in(none), None);
        }
        // Each of them ends the quotes or begins something in one shell or another.
        for c in "'\"`\\&|;<>^%!$*?{}\u{2018}\u{2019}\u{201b}".chars() {
            assert_eq!(starts_in(format!("/a{c}b").as_bytes()), None, "{c}");
        }
    }
}
