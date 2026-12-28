//! File drops are one paste per native event batch. The first event fixes
//! the destination, including rejection, for all files in that batch.
use super::*;
use std::path::Path;
use std::sync::Arc;
use xiu_pty::lifecycle::Kind;
use xiu_pty::session::Session;
use xiu_term::input::PASTE_MAX;

#[derive(Clone, Copy)]
enum ShellQuote {
    Posix,
    PowerShell,
    Cmd,
}

impl ShellQuote {
    fn for_tab(tab: &Tab) -> Option<Self> {
        match tab.launch_identity() {
            (_, _, true) | (Kind::Linux, _, _) => Some(Self::Posix),
            (Kind::Conpty, program, _) => {
                let name = program.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
                match name.as_str() {
                    "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe" => Some(Self::PowerShell),
                    "cmd" | "cmd.exe" => Some(Self::Cmd),
                    _ => None,
                }
            }
        }
    }

    fn quote(self, path: &Path) -> Option<String> {
        let path = path.to_str()?;
        // Paste cleaning would silently change some names. A CR, LF or tab
        // can also become an editor action before the shell parses quotes.
        if path.is_empty() || path.chars().any(char::is_control) {
            return None;
        }
        let prefix = if path.starts_with('-') {
            if matches!(self, Self::Posix) {
                "./"
            } else {
                r".\"
            }
        } else {
            ""
        };
        match self {
            Self::Posix => Some(format!("'{prefix}{}'", path.replace('\'', "'\\''"))),
            // PowerShell also recognizes typographic quotes as delimiters.
            Self::PowerShell if path.contains(['\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}']) => {
                None
            }
            Self::PowerShell => Some(format!("'{prefix}{}'", path.replace('\'', "''"))),
            // cmd expands percent variables and may expand exclamation
            // variables even within double quotes.
            Self::Cmd if path.contains(['"', '%', '!']) || path.ends_with('\\') => None,
            Self::Cmd => Some(format!("\"{prefix}{path}\"")),
        }
    }
}

#[derive(Default)]
pub(super) struct FileDrop {
    batch: Option<Option<Batch>>,
    page: Option<std::path::PathBuf>,
    hover: Option<(u64, String)>,
}

pub(super) struct Batch {
    tab: u64,
    session: Arc<Session>,
    shell: Option<ShellQuote>,
    text: String,
    bytes: usize,
    refused: bool,
}

impl Batch {
    fn new(tab: &Tab) -> Self {
        Self {
            tab: tab.id,
            session: tab.session.clone(),
            shell: ShellQuote::for_tab(tab),
            text: String::new(),
            bytes: 0,
            refused: false,
        }
    }

    fn push(&mut self, path: &Path) {
        if self.refused {
            return;
        }
        let Some(word) = self.shell.and_then(|shell| shell.quote(path)) else {
            self.refused = true;
            self.text.clear();
            return;
        };
        let separator = self.bytes != 0;
        self.bytes = self
            .bytes
            .saturating_add(word.len())
            .saturating_add(usize::from(separator));
        if self.bytes <= PASTE_MAX {
            if separator {
                self.text.push(' ');
            }
            self.text.push_str(&word);
        }
    }
}

impl FileDrop {
    pub(super) fn hover_for(&self, tab: Option<u64>) -> Option<&str> {
        self.hover
            .as_ref()
            .filter(|(id, _)| Some(*id) == tab)
            .map(|(_, text)| text.as_str())
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(super) fn drop_target(&self) -> Option<&Tab> {
        if !self.tab_visible() || self.surfaces.owner().is_some() || self.surfaces.address.is_some()
        {
            return None;
        }
        self.surfaces.tabs.as_ref().filter(|tab| tab.accepts_drop())
    }

    pub(super) fn clear_drop_hover(&mut self) {
        self.file_drop.hover = None;
    }

    pub(super) fn file_event(&mut self, event: &WindowEvent) -> bool {
        if self.folder_file_event(event) {
            return true;
        }
        match event {
            WindowEvent::HoveredFile(path) => {
                // A new gesture can arrive before the event loop goes idle.
                if self.file_drop.batch.is_some() {
                    let now = self.started.elapsed().as_millis() as u64;
                    self.flush_file_drop(now);
                }
                self.file_drop.hover = self.drop_target().map(|tab| {
                    let name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("file");
                    let shown: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
                    let action = if html::is_page(path) {
                        "paste or open"
                    } else {
                        "paste"
                    };
                    (tab.id, format!("Drop to {action} {shown}"))
                });
            }
            WindowEvent::HoveredFileCancelled => self.clear_drop_hover(),
            WindowEvent::DroppedFile(path) => {
                self.clear_drop_hover();
                if self.file_drop.batch.is_none() {
                    if self.popup_open() {
                        // It may have been left open on the way to the files.
                        let first = "Close what is open first, then drop the file again";
                        self.surfaces.message = Some(first.into());
                    }
                    self.file_drop.batch = Some(self.drop_target().map(Batch::new));
                    if html::is_page(path)
                        && self.surfaces.owner().is_none()
                        && self.surfaces.address.is_none()
                        && !self.keyboard.page.active()
                        && (!self.tab_visible() || self.drop_target().is_some())
                    {
                        self.file_drop.page = Some(path.clone());
                    }
                } else {
                    // Multiple files remain one paste, never a partial open.
                    self.file_drop.page = None;
                }
                if let Some(Some(batch)) = &mut self.file_drop.batch {
                    batch.push(path);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn flush_file_drop(&mut self, now: u64) -> bool {
        let landed = self.land_outside(now);
        let Some(batch) = self.file_drop.batch.take() else {
            return landed;
        };
        if let Some(path) = self.file_drop.page.take()
            && self.surfaces.owner().is_none()
            && self.surfaces.address.is_none()
            && !self.keyboard.page.active()
            && batch.as_ref().is_none_or(|b| {
                self.drop_target()
                    .is_some_and(|t| t.id == b.tab && Arc::ptr_eq(&t.session, &b.session))
            })
        {
            self.ask_html(path, batch);
            return true;
        }
        batch.is_some_and(|b| self.paste_drop(b, now))
    }

    pub(super) fn paste_drop(&mut self, batch: Batch, now: u64) -> bool {
        let Some(tab) = self
            .surfaces
            .get_mut(batch.tab)
            .filter(|tab| Arc::ptr_eq(&tab.session, &batch.session) && tab.accepts_drop())
        else {
            return false;
        };
        if batch.refused {
            tab.viewer_notice(
                now,
                "File drop refused: a path cannot be pasted safely for this shell".into(),
            );
        } else if batch.bytes > PASTE_MAX {
            tab.check_paste_size(batch.bytes);
        } else {
            tab.paste(now, &batch.text);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Harness;
    use crate::window::tests::{recv, ui};

    #[test]
    fn paths_are_quoted_for_each_shell_or_refused_as_a_whole() {
        use ShellQuote::*;
        for shell in [Posix, PowerShell, Cmd] {
            for hostile in ["a\nb", "a\rb", "a\tb", "a\x1b[201~", "a\u{85}b", ""] {
                assert_eq!(shell.quote(Path::new(hostile)), None, "{hostile:?}");
            }
        }
        let quote = |shell: ShellQuote, path: &str| shell.quote(Path::new(path));
        assert_eq!(
            quote(Posix, "-a'$%\" b").as_deref(),
            Some(r#"'./-a'\''$%" b'"#)
        );
        assert_eq!(
            quote(PowerShell, "-a'$% b").as_deref(),
            Some(r"'.\-a''$% b'")
        );
        assert_eq!(quote(PowerShell, "\u{2019}"), None);
        assert_eq!(quote(Cmd, "-a' $&b").as_deref(), Some(r#"".\-a' $&b""#));
        for hostile in ["a\"&b", "%PATH%", "!PATH!"] {
            assert_eq!(quote(Cmd, hostile), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_undecodable_name_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::OsStr::from_bytes(b"test-\xff");
        assert_eq!(ShellQuote::Posix.quote(Path::new(name)), None);
    }

    #[cfg(windows)]
    #[test]
    fn an_unpaired_surrogate_is_refused() {
        use std::os::windows::ffi::OsStringExt;
        let name = std::ffi::OsString::from_wide(&[0xD800]);
        assert_eq!(ShellQuote::PowerShell.quote(Path::new(&name)), None);
    }

    #[test]
    fn hover_renders_without_motion_and_a_batch_goes_to_the_tab_that_received_it() {
        let first = Harness::new(Kind::Linux);
        let mut x = ui(first.tab);
        let id = x.surfaces.tabs.as_ref().unwrap().id;
        let next_id = x.surfaces.tabs.push("shell://", "Shell");
        let second = Harness::numbered(next_id, Kind::Linux);
        x.surfaces.attach(second.tab);
        x.select_id(id);
        x.surfaces
            .tabs
            .as_ref()
            .unwrap()
            .state
            .with(|s| s.term.advance(b"\x1b[?2004h"));

        assert!(x.file_event(&WindowEvent::HoveredFile("a b".into())));
        assert_eq!(
            x.file_drop.hover_for(x.drop_target().map(|t| t.id)),
            Some("Drop to paste a b")
        );
        assert!(x.file_event(&WindowEvent::HoveredFileCancelled));
        assert_eq!(x.file_drop.hover_for(Some(id)), None);
        assert!(x.file_event(&WindowEvent::DroppedFile("a b".into())));
        assert!(first.writes.try_recv().is_err());
        x.select_id(next_id);
        assert!(x.file_event(&WindowEvent::DroppedFile("-c'$%".into())));
        assert!(x.flush_file_drop(1));
        assert!(!x.flush_file_drop(2));
        assert!(second.writes.try_recv().is_err());
        assert_eq!(
            recv(&first.writes),
            b"\x1b[200~'a b' './-c'\\''$%'\x1b[201~"
        );

        assert!(x.file_event(&WindowEvent::DroppedFile("third".into())));
        assert!(x.file_event(&WindowEvent::HoveredFile("fourth".into())));
        assert_eq!(recv(&second.writes), b"'third'");
        assert!(x.file_event(&WindowEvent::DroppedFile("fourth".into())));
        assert!(x.flush_file_drop(3));
        assert_eq!(recv(&second.writes), b"'fourth'");
    }

    #[test]
    fn blocked_or_unsafe_drops_never_send_partial_paths_or_replace_questions() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let id = x.surfaces.tabs.as_ref().unwrap().id;
        x.select_id(ROOT);
        x.file_event(&WindowEvent::DroppedFile("root".into()));
        x.select_id(id);
        x.file_event(&WindowEvent::DroppedFile("same batch".into()));
        assert!(!x.flush_file_drop(0));
        x.paste_in_tab(1, "first\nsecond");
        let question = x.surfaces.widget_ticket().unwrap();
        x.file_event(&WindowEvent::DroppedFile("question".into()));
        assert!(!x.flush_file_drop(2));
        assert_eq!(x.surfaces.widget_ticket(), Some(question));
        x.answer_widget(3, MenuOutcome::Activate(menu::Action::Cancel));
        x.surfaces.tabs.as_mut().unwrap().failed = true;
        x.file_event(&WindowEvent::DroppedFile("failed".into()));
        assert!(!x.flush_file_drop(4));
        x.surfaces.tabs.as_mut().unwrap().failed = false;
        x.file_event(&WindowEvent::DroppedFile("safe".into()));
        x.file_event(&WindowEvent::DroppedFile("unsafe\nname".into()));
        assert!(x.flush_file_drop(5));
        assert!(
            x.surfaces
                .tabs
                .as_ref()
                .unwrap()
                .status()
                .unwrap()
                .contains("File drop refused")
        );
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn the_combined_drop_uses_the_paste_size_question() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        for _ in 0..2 {
            x.file_event(&WindowEvent::DroppedFile("a".repeat(PASTE_MAX / 2).into()));
        }
        assert!(x.flush_file_drop(1));
        assert!(x.surfaces.widget().is_some());
        assert!(h.writes.try_recv().is_err());
    }
}
