//! One sink per viewer and session incarnation. Only the attached viewer can opt in to clipboard
//! writes. Nothing here invokes an OS opener, fetches a URI or writes a clipboard.

use std::cell::RefCell;
use std::hash::{BuildHasher, RandomState};
use std::rc::Rc;
use xiu_core::session_url::Launch;
use xiu_term::ViewerAction;
use xiu_term::links::{LinkAction, judge};

use super::{HostKind, Tab};

/// A resolved address is a separate gesture, never an event from the terminal.
/// File sessions carry literal paths (no URI decoding). Keep them reveal-only.
pub(crate) fn session_action(launch: &Launch) -> Option<ViewerAction> {
    let mut viewer = Sink::new(false);
    match launch {
        Launch::Viewer(url) if url.scheme() == "https" => {
            viewer.route(ViewerAction::Open(url.as_str().into()))
        }
        Launch::DesktopFile(path) => {
            // Resolve relative names against the desktop process's directory,
            // never against OSC 7. No file is opened or executed here.
            let path = std::path::absolute(path).ok()?;
            Some(ViewerAction::Reveal(path.to_str()?.into()))
        }
        _ => None,
    }
}

pub(super) struct Sink {
    pub(super) host: HostKind,
    clipboard: bool,
    pub(super) discarded: u64,
    pub(super) desktop_folder: Option<String>,
}

impl Sink {
    pub(super) fn local(host: HostKind) -> Self {
        Self {
            host,
            ..Self::new(false)
        }
    }

    pub(super) fn new(clipboard_opt_in: bool) -> Self {
        Self {
            host: HostKind::Local,
            clipboard: clipboard_opt_in,
            discarded: 0,
            desktop_folder: None,
        }
    }

    fn link(&self, uri: &str, wsl: bool) -> Option<ViewerAction> {
        // A web address means the same from every computer, and an SSH tab is a terminal like the console. `judge`
        // opens no others. A file or a folder that another computer names is not here.
        if self.host.elsewhere() && self.host != HostKind::Ssh {
            return None;
        }
        match judge(uri, wsl, "") {
            LinkAction::Open(address) if url::Url::parse(&address).is_ok() => {
                Some(ViewerAction::Open(address))
            }
            // Desktop file links are reveal-only. They are never executed.
            LinkAction::Reveal(path) if !self.host.elsewhere() => Some(ViewerAction::Reveal(path)),
            _ => None,
        }
    }

    /// Return viewer-bound data only. Cwd reports stay with this session.
    pub(super) fn route(&mut self, action: ViewerAction) -> Option<ViewerAction> {
        match &action {
            ViewerAction::Open(uri) => self.link(uri, false),
            ViewerAction::Reveal(_) => None, // output only, never a terminal request
            ViewerAction::Clipboard(_) if self.clipboard => Some(action),
            ViewerAction::Clipboard(_) => {
                self.discarded += 1;
                None
            }
            ViewerAction::Folder(_) if self.host.elsewhere() => None,
            ViewerAction::Folder(uri) => {
                self.desktop_folder = Some(uri.clone());
                None
            }
        }
    }
}

/// Remember a fingerprint, never a second copy of the clipboard. Normalise
/// native line endings on paste, since Windows may return LF as CRLF.
struct ProgramCopy {
    key: RandomState,
    hash: u64,
    at: u64,
}

/// One per native clipboard, retained on the UI thread even between tabs.
/// Viewer opt-in stays in each tab's Sink.
#[derive(Clone, Default)]
pub(crate) struct ClipboardHistory {
    latest: Rc<RefCell<Option<ProgramCopy>>>,
}

impl Tab {
    /// Off on every fresh session, including a remote one.
    pub(crate) fn osc52(&self) -> bool {
        self.viewer.clipboard
    }

    pub(crate) fn toggle_osc52(&mut self) {
        let on = !self.viewer.clipboard;
        self.state.with(|s| s.term.allow_clipboard(on));
        self.viewer.clipboard = on;
    }

    /// A local gesture can use the same sink on a live or historical link.
    /// The URI is owned by the caller before validation starts.
    pub(crate) fn link_action(&self, uri: &str) -> Option<ViewerAction> {
        self.viewer.link(uri, self.viewer.host == HostKind::Wsl)
    }

    pub(crate) fn write_osc52(
        &mut self,
        now: u64,
        text: String,
        write: impl FnOnce(String) -> bool,
    ) {
        if !self.osc52()
            || !self.accepts_input()
            || self
                .last_copy
                .latest
                .borrow()
                .as_ref()
                .is_some_and(|c| now.saturating_sub(c.at) < 1000)
        {
            return;
        }
        let key = RandomState::new();
        let hash = key.hash_one(&text);
        let count = text.chars().count();
        let first = xiu_term::clean_title(text.split('\n').next().unwrap_or(""));
        if write(text) {
            self.last_copy
                .latest
                .replace(Some(ProgramCopy { key, hash, at: now }));
            self.viewer_notice(now, format!("A program copied {count} characters: {first}"));
        } else {
            self.viewer_notice(now, "Clipboard write failed".into());
        }
    }

    pub(super) fn program_copy(&self, now: u64, text: &str) -> bool {
        self.last_copy.latest.borrow().as_ref().is_some_and(|copy| {
            now.saturating_sub(copy.at) < 600_000
                && copy.hash == copy.key.hash_one(xiu_term::clipboard_clean(text).0)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Harness;
    use xiu_pty::lifecycle::Kind;
    use xiu_term::{Config, Event, Term};

    #[test]
    fn conpty_wsl_only_reveals_mounted_drives() {
        let mut tab = Harness::new(Kind::Conpty).tab;
        let local = "file:///C:/tmp/test.txt";
        assert!(tab.link_action(local).is_some());
        tab.viewer.host = HostKind::Wsl;
        assert!(tab.link_action(local).is_none());
        assert!(tab.link_action("file:///home/test.txt").is_none());
        assert_eq!(
            tab.link_action("file:///mnt/c/tmp/test.txt"),
            Some(ViewerAction::Reveal(r"C:\tmp\test.txt".into()))
        );
    }

    #[test]
    fn the_clipboard_shares_limits_and_provenance_but_never_consent() {
        let mut first = Harness::new(Kind::Linux).tab;
        let mut second = Harness::new(Kind::Conpty).tab;
        let other = Harness::new(Kind::Linux).tab;
        second.last_copy = first.last_copy.clone();
        first.toggle_osc52();
        first.write_osc52(100, "one\ntwo".into(), |_| true);
        assert!(!second.osc52());
        assert!(second.program_copy(101, "one\r\ntwo"));
        assert!(!other.program_copy(101, "one\ntwo"));
        second.toggle_osc52();
        second.write_osc52(1099, "three".into(), |_| panic!("shared limit skipped"));
        assert!(second.program_copy(1099, "one\ntwo"));
        second.write_osc52(1100, "three".into(), |_| true);
        assert!(!first.program_copy(1100, "one\ntwo"));
        assert!(first.program_copy(1100, "three"));
        drop(second);
        assert!(first.program_copy(1101, "three"));
    }

    #[test]
    fn a_wsl_tab_s_link_opens_a_page_or_reveals_a_file_and_nothing_else() {
        let mut tab = Harness::new(Kind::Conpty).tab;
        let uri = "https://example.test/offer";
        tab.viewer.host = HostKind::Wsl;
        assert_eq!(tab.link_action(uri), Some(ViewerAction::Open(uri.into())));
        assert_eq!(
            tab.link_action("file:///mnt/c/tmp/tool.exe"),
            Some(ViewerAction::Reveal("C:\\tmp\\tool.exe".into()))
        );
        for denied in [
            "file:///tmp/tool.exe",
            "file://elsewhere/mnt/c/path",
            "javascript:alert(1)",
            "https://h:bad",
            "http://user@elsewhere",
        ] {
            assert!(tab.link_action(denied).is_none(), "{denied}");
        }
    }

    #[test]
    fn consent_and_focus_do_not_authorize_older_writes() {
        let mut tab = Harness::new(Kind::Conpty).tab;
        assert!(!tab.osc52());
        let queue = |tab: &Tab| tab.state.with(|s| s.term.advance(b"\x1b]52;c;YQ==\x07"));
        queue(&tab);
        assert!(tab.take_wake(0).viewer.is_empty());
        queue(&tab);
        tab.toggle_osc52();
        assert!(tab.take_wake(1).viewer.is_empty());
        queue(&tab);
        tab.focus(true);
        assert!(tab.take_wake(2).viewer.is_empty());
        queue(&tab);
        assert_eq!(
            tab.take_wake(3).viewer,
            [ViewerAction::Clipboard("a".into())]
        );
        tab.toggle_osc52();
        queue(&tab);
        assert!(tab.take_wake(4).viewer.is_empty());
    }

    /// XTGETTCAP says `Ms` (4D73) while the user allows the writes, and no longer.
    #[test]
    fn a_program_learns_of_the_clipboard_only_with_consent() {
        let mut tab = Harness::new(Kind::Linux).tab;
        for allowed in [false, true, false] {
            assert_eq!(tab.osc52(), allowed);
            let answer = tab.state.with(|s| {
                s.term.advance(b"\x1bP+q4D73\x1b\\");
                s.term.take_replies()
            });
            assert_eq!(answer.starts_with(b"\x1bP1+r4D73="), allowed);
            tab.toggle_osc52();
        }
    }

    fn send(sink: &mut Sink, bytes: &[u8], click: bool) -> Vec<ViewerAction> {
        let mut term = Term::new(Config::default());
        term.advance(bytes);
        if click {
            term.request_open_link(0, 0);
        }
        assert!(term.take_replies().is_empty());
        term.take_events()
            .into_iter()
            .filter_map(|e| match e {
                Event::Viewer(request) => sink.route(request),
                _ => panic!("unexpected side effect"),
            })
            .collect()
    }

    #[test]
    fn links_need_a_gesture_and_open_a_page_or_reveal_a_file() {
        let mut sink = Sink::new(false);
        let file = b"\x1b]8;;file:///local\x07click\x1b]8;;\x07";
        assert!(send(&mut sink, file, false).is_empty());
        assert_eq!(
            send(&mut sink, file, true),
            [ViewerAction::Reveal("/local".into())]
        );
        assert!(sink.route(ViewerAction::Reveal("/local".into())).is_none());
        for uri in ["http://example.test/", "HTTPS://example.test/path"] {
            let bytes = format!("\x1b]8;;{uri}\x07click\x1b]8;;\x07");
            assert!(send(&mut sink, bytes.as_bytes(), false).is_empty());
            assert_eq!(
                send(&mut sink, bytes.as_bytes(), true),
                [ViewerAction::Open(uri.into())]
            );
        }
        for uri in [
            "file://elsewhere/local",
            "javascript:x",
            "data:text/plain,x",
            "vbscript:x",
            "https://a@b",
            "https://h:bad",
            "shell://",
        ] {
            let bytes = format!("\x1b]8;;{uri}\x07click\x1b]8;;\x07");
            assert!(send(&mut sink, bytes.as_bytes(), true).is_empty(), "{uri}");
        }
    }

    #[test]
    fn clipboard_consent_belongs_to_one_viewer_and_reads_are_silent() {
        let mut first = Sink::new(true);
        let mut second = Sink::new(false);
        let bytes = b"\x1b]52;c;WWVz\x07\x1b]52;c;?\x07";
        assert!(send(&mut second, bytes, false).is_empty());
        assert_eq!(
            send(&mut first, bytes, false),
            [ViewerAction::Clipboard("Yes".into())]
        );
        assert!(send(&mut second, bytes, false).is_empty());
    }
}
