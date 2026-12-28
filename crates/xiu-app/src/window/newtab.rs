//! A new tab is a page of Xiu's own on which one picks the session that this same tab turns into. The window is never
//! without a tab: it starts with that page, and has it again after its last session. The console is put away behind it.
use super::*;
use xiu_core::controls::NewTabs;
use xiu_core::profiles::Profile;
use xiu_core::recent::{Recent, is_distribution};

/// Before the name of a distribution, in the line and in the list of the last sessions.
pub(super) const WSL: &str = "WSL: ";

/// Before the path of a folder in which the default shell starts.
pub(super) const FOLDER: &str = "Folder: ";

/// What the line takes for a distribution, whether it is there or not: the start says that.
fn distribution(text: &str) -> Option<&str> {
    text.strip_prefix(WSL).filter(|name| {
        // Each of the two stands on the command line.
        let (user, system) = user_and_system(name);
        is_distribution(system) && user.is_none_or(is_distribution)
    })
}

/// Who is to log in to a distribution and which one it is, of `ada@Debian`.
pub(super) fn user_and_system(name: &str) -> (Option<&str>, &str) {
    match name.split_once('@') {
        Some((user, system)) => (Some(user), system),
        None => (None, name),
    }
}

/// A session in the distribution, as the settings would write its profile.
fn distribution_profile(name: &str) -> Profile {
    let (user, system) = user_and_system(name);
    let mut args = vec!["-d".into(), system.into()];
    if let Some(user) = user {
        args.extend(["-u".into(), user.into()]);
    }
    Profile {
        name: format!("{WSL}{name}"),
        url: "wsl://".into(),
        args,
        ..Profile::default()
    }
}

/// The whole path of a folder, as somebody types or copies it.
pub(super) fn folder(text: &str) -> Option<String> {
    let text = text.trim().trim_matches('"').trim();
    let mut path = text.to_owned();
    if cfg!(windows) && text.len() == 2 && text.ends_with(':') {
        // Alone it would be whatever folder is the current one of that drive.
        path.push('\\');
    }
    let whole = std::path::Path::new(&path).is_absolute();
    (whole && !path.chars().any(char::is_control)).then_some(path)
}

/// The shell of the default profile in this folder. Where that one is no shell of this computer, the account's shell
/// with its looks.
fn folder_profile(default: Profile, path: String) -> Profile {
    let usual = Profile::default();
    let shell = matches!(default.url.as_str(), "shell://" | "wsl://");
    let (url, program, args) = if shell {
        (default.url, default.program, default.args)
    } else {
        (usual.url, usual.program, usual.args)
    };
    Profile {
        name: format!("{FOLDER}{path}"),
        url,
        program,
        args,
        folder: path,
        ..default
    }
}

/// The address of a file by its path, as somebody types or copies it. None for what is no whole path.
pub(super) fn file_address(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let drive = cfg!(windows)
        && bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), Some(b'\\' | b'/'));
    if drive {
        Some(format!("file:///{}", text.replace('\\', "/")))
    } else {
        (!cfg!(windows) && text.starts_with('/')).then(|| format!("file://{text}"))
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Whether another tab has room. If not, the window says so.
    pub(super) fn full(&mut self) -> bool {
        let full = self.surfaces.tabs.order.len() >= tabs::LIMIT;
        if full {
            self.surfaces.message = Some("Window already has 64 tabs".into());
        }
        full
    }

    /// What is in front goes behind a tab that is not there yet, and is where one comes back to.
    pub(super) fn leave_for_new_tab(&mut self) {
        let from = self.surfaces.active_id();
        self.leave_surface();
        if from != ROOT {
            self.abandon_unseen_paste(from);
        }
        self.surfaces.before = Some(from);
    }

    /// The key, the button in the row, the menus and `tab new`: a tab in which one picks its session, or the default
    /// profile's session where that was chosen. A window without pages asks for the address in its row.
    pub(super) fn new_tab(&mut self, local: bool, host: &tabs::Launchers<'_>) {
        let Some(shell) = self.shell.as_ref().filter(|_| self.surfaces.picks) else {
            self.ask_address();
            return;
        };
        if self.window_closing() {
            return;
        }
        if shell.new_tabs() == NewTabs::Default {
            let name = shell.profiles().default_name().to_owned();
            self.open_profile(&name, local, host);
            if local {
                self.remember_opened(Some(Recent::Profile(name)));
            }
            return;
        }
        if self.full() {
            return;
        }
        self.read_recents();
        self.leave_for_new_tab();
        let id = self.surfaces.tabs.push_picker();
        self.choose(id);
    }

    /// Without a tab the window gets one on which one picks the session. What is in front stays there.
    pub(super) fn keep_picker(&mut self) -> Option<u64> {
        // What the window is to open with comes first.
        let starts = !self.surfaces.attempted && self.shown();
        if !self.surfaces.picks
            || !self.surfaces.tabs.order.is_empty()
            || starts
            || self.window_closing()
        {
            return None;
        }
        let front = self.surfaces.tabs.selected();
        let id = self.surfaces.tabs.push_picker();
        self.surfaces.tabs.stay_on(front);
        Some(id)
    }

    /// Where one was before what is in front, if that is still there.
    fn back(&self) -> Option<u64> {
        let front = self.surfaces.active_id();
        let there = |id: &u64| matches!(*id, ROOT | CONSOLE) || self.surfaces.tabs.holds(*id);
        self.surfaces.before.filter(|id| *id != front).filter(there)
    }

    /// `Esc` on the page of a new tab: the tab goes, and one is where one was. The last tab stays; it may have the
    /// console behind it.
    #[cfg(feature = "page")]
    pub(super) fn leave_picker(&mut self) {
        let Some(id) = self.surfaces.picker() else {
            return;
        };
        let back = self.back();
        if let Some(back) = back {
            self.choose(back);
        }
        if self.surfaces.tabs.order.len() > 1 {
            self.close_child(id);
        }
    }

    /// Puts the console away: the tab that was in front before it comes back, and what runs in the console goes on.
    /// False when the console is not what is seen.
    pub(super) fn put_away(&mut self) -> bool {
        if !self.surfaces.picks || !self.shown() || self.surfaces.active_id() != CONSOLE {
            return false;
        }
        self.keep_picker();
        let first = || self.surfaces.tabs.order.first().map(|slot| slot.id);
        let Some(tab) = self.back().filter(|id| *id != ROOT).or_else(first) else {
            return false;
        };
        log::info!("the console is put away");
        self.switch_to(tab);
        true
    }

    /// `λ`, the circle and their keys: as [`Xiu::choose`], but the console comes over a page, and goes from it, as
    /// the text does that is switched on and off.
    pub(super) fn switch_to(&mut self, id: u64) {
        self.surfaces.plays = true;
        self.choose(id);
        self.surfaces.plays = false;
    }

    /// A page is seen where the text is hidden, and leaving one shows the text. That is played as a tube television's
    /// switch only for [`Xiu::switch_to`]. `page` is whether one was in front before.
    pub(super) fn text_follows(&mut self, page: bool) {
        let now = self.surfaces.paged().is_some();
        // The console may still be coming on when a session takes its place. That one is there at once.
        if !self.surfaces.plays
            && self.surfaces.active_id() != CONSOLE
            && self.shown()
            && let Some(tube) = &mut self.tube
            && tube.moving()
        {
            tube.rest(true);
        }
        if (now || page)
            && let Some(shell) = &mut self.shell
        {
            shell.set_overlay(!now);
            let plays = self.surfaces.plays;
            self.surfaces.leaving = (plays && now).then_some(CONSOLE);
            if !plays {
                if let Some(tube) = &mut self.tube {
                    tube.rest(!now);
                }
                self.surfaces.fading = false;
            }
        }
        self.place_tab_page();
    }

    /// Whether the console printed something since it was last seen. What it prints before anybody has seen it is only
    /// that it is there.
    pub(super) fn note_news(&mut self) {
        let seen = self.shown() && self.surfaces.active_id() == CONSOLE;
        let printed = self
            .surfaces
            .get_mut(CONSOLE)
            .is_some_and(|tab| tab.state.with(|s| std::mem::take(&mut s.printed)));
        if seen {
            self.surfaces.console_seen = true;
            self.surfaces.news = false;
        } else if printed && self.surfaces.console_seen && !self.surfaces.news {
            self.surfaces.news = true;
            self.redraw_scene();
        }
    }

    /// Opens what somebody typed or chose: an address, a page's file, a file by its path, a distribution or a
    /// profile. The line in the row and every choice on the page of a new tab come here, so none can do more than the
    /// words. What opened is remembered as one of the last sessions.
    pub(super) fn open_text(&mut self, text: &str, host: &tabs::Launchers<'_>) {
        let known = |x: &Self| {
            let shell = x.shell.as_ref();
            shell.is_some_and(|s| s.profiles().get(text).is_some())
        };
        #[cfg(feature = "page")]
        if !known(self)
            && let Some(url) = self.typed_site(text)
        {
            self.open_site(url);
            return;
        }
        let mut file = None;
        if !text.contains("://") && !known(self) {
            // A share as Windows writes it, `\\computer\share`, is opened and kept as its address.
            if let Ok(xiu_core::session_url::Launch::Share { computer, path }) =
                xiu_core::session_url::resolve(text)
            {
                self.open_typed_address(&format!("smb://{computer}{path}"), host);
                return;
            }
            // A folder can be called as a page is.
            if !text.starts_with(FOLDER) && html::is_page(std::path::Path::new(text)) {
                self.ask_html(text.into(), None);
                return;
            }
            if let Some(name) = distribution(text).filter(|_| cfg!(windows)) {
                self.open_unkept(&distribution_profile(name), host);
                self.remember_opened(Some(Recent::Wsl(name.into())));
                return;
            }
            if let Some(path) = text.strip_prefix(FOLDER).and_then(folder) {
                let profiles = self.shell.as_ref().map(|shell| shell.profiles());
                let default = profiles.and_then(|p| p.get(p.default_name())).cloned();
                let profile = folder_profile(default.unwrap_or_default(), path.clone());
                self.open_unkept(&profile, host);
                self.remember_opened(Some(Recent::Folder(path)));
                return;
            }
            file = file_address(text);
        }
        if let Some(url) = file {
            // A bare file path still asks the system to show it. Its card, like
            // one opened by address, can then select it in Xiu's explorer.
            self.open_address(&url, false, true, host);
            #[cfg(feature = "page")]
            {
                use xiu_core::recent::FileKind;
                let kind = if self.folder_tab().is_some() {
                    FileKind::Folder
                } else {
                    FileKind::Other
                };
                self.remember_opened(Some(Recent::File(url, kind)));
            }
        } else if text.contains("://") {
            self.open_typed_address(text, host);
        } else {
            self.open_profile(text, true, host);
            self.remember_opened(Some(Recent::Profile(text.into())));
        }
    }

    /// An address entered on the page, in the row or with the local open command.
    pub(super) fn open_typed_address(&mut self, url: &str, host: &tabs::Launchers<'_>) {
        #[cfg(feature = "page")]
        if let Some(url) = self.site_of(url) {
            self.open_site(url);
            return;
        }
        #[cfg(feature = "page")]
        if self.surfaces.picks
            && url.starts_with("file://")
            && let Ok(xiu_core::session_url::Launch::DesktopFile(path)) = tabs::plan(url, true)
            && !path.as_os_str().is_empty()
        {
            let picker = self.surfaces.picker();
            if !self.window_closing() && (picker.is_some() || !self.full()) {
                self.open_file_session(url, &path, picker);
            }
            return;
        }
        self.open_address(url, false, true, host);
        self.remember_opened(Recent::address(url));
    }

    /// `recent` was asked for by hand. It counts when a tab has come of it: a refusal says so in the window.
    pub(super) fn remember_opened(&mut self, recent: Option<Recent>) {
        let refused = self.surfaces.message.is_some();
        if let (false, Some(recent)) = (refused, recent) {
            self.remember(recent);
        }
    }

    /// Only for the page of a new tab, so not in a window that has none.
    pub(super) fn remember(&mut self, recent: Recent) {
        if !self.surfaces.picks {
            return;
        }
        self.read_recents();
        if let Some(shell) = &mut self.shell {
            shell.opened_by_hand(recent);
        }
        self.keep_row();
    }

    /// The list is that of all windows: what another one opened, cleared or switched off since holds here, too.
    pub(super) fn read_recents(&mut self) {
        self.keep_row();
        match self.store.load_recent() {
            Ok(Some(kept)) => {
                if let Some(shell) = &mut self.shell {
                    shell.restore_recents(Some(&kept));
                }
            }
            Ok(None) => {}
            Err(e) => log::warn!("cannot read the last sessions: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_path_is_the_address_of_its_file() {
        if cfg!(windows) {
            assert_eq!(
                file_address(r"C:\a b\notes.txt").as_deref(),
                Some("file:///C:/a b/notes.txt")
            );
            for no in [
                "notes.txt",
                "/tmp/a",
                r"C:a",
                r"\\host\share\a",
                "7:\\a",
                "",
            ] {
                assert_eq!(file_address(no), None, "{no}");
            }
        } else {
            assert_eq!(file_address("/tmp/a b").as_deref(), Some("file:///tmp/a b"));
            for no in ["notes.txt", "~/a", r"C:\a", ""] {
                assert_eq!(file_address(no), None, "{no}");
            }
        }
    }

    #[test]
    fn a_distribution_is_named_whole_and_never_a_switch() {
        assert_eq!(distribution("WSL: Debian"), Some("Debian"));
        assert_eq!(distribution("WSL: ada@Debian"), Some("ada@Debian"));
        for no in [
            "WSL: ",
            "WSL: -e",
            "WSL:Debian",
            "Debian",
            "WSL: a\"b",
            "WSL: ada@-e",
            "WSL: -e@Debian",
            "WSL: @Debian",
        ] {
            assert_eq!(distribution(no), None, "{no}");
        }
        assert_eq!(distribution_profile("Debian").args, ["-d", "Debian"]);
        let with_user = distribution_profile("ada@My Linux");
        assert_eq!(with_user.args, ["-d", "My Linux", "-u", "ada"]);
        assert!(with_user.validate_args().is_ok());
    }

    #[test]
    fn a_folder_has_the_default_shell_or_the_account_s_where_that_is_none() {
        let (whole, half) = if cfg!(windows) {
            (r"C:\a b", r"a\b")
        } else {
            ("/a b", "a/b")
        };
        assert_eq!(folder(&format!(" \"{whole}\"")).as_deref(), Some(whole));
        for no in [half, "", "\"\"", &format!("{whole}\u{7}")] {
            assert_eq!(folder(no), None, "{no:?}");
        }
        if cfg!(windows) {
            assert_eq!(folder("D:").as_deref(), Some(r"D:\"));
        }
        let mine = Profile {
            url: "shell://".into(),
            program: "zeta".into(),
            args: vec!["-i".into()],
            folder: "elsewhere".into(),
            bell: false,
            ..Profile::default()
        };
        let there = folder_profile(mine.clone(), whole.into());
        assert_eq!(
            (there.program.as_str(), there.folder.as_str()),
            ("zeta", whole)
        );
        assert_eq!(there.args, ["-i"]);
        let far = Profile {
            url: "ssh://ada@a.test".into(),
            program: String::new(),
            args: vec!["-4".into()],
            ..mine
        };
        let there = folder_profile(far, whole.into());
        assert_eq!(
            (there.url.as_str(), there.folder.as_str()),
            ("shell://", whole)
        );
        assert!(there.args.is_empty() && !there.bell);
    }
}
