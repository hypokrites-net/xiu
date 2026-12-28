//! Terminal output and an explicit local viewer gesture have separate entry
//! points. In particular the wake queue cannot dispatch an OS link action.
use super::{Xiu, copy::Clipboard, tabs::ROOT};
use crate::tab::{Tab, session_action};
use std::sync::{Arc, Mutex, PoisonError};
use url::Url;
use xiu_core::question;
use xiu_core::session_url::Launch;
use xiu_core::wake::UserEvent;
use xiu_term::select::Point;
use xiu_term::{Term, ViewerAction};

pub(super) fn deliver(
    tab: &mut Tab,
    now: u64,
    focused: bool,
    requests: Vec<ViewerAction>,
    clipboard: &mut Clipboard,
) {
    if focused {
        for request in requests {
            if let ViewerAction::Clipboard(text) = request {
                tab.write_osc52(now, text, |text| clipboard.set(text));
            }
        }
    }
}

/// Show the parsed destination, including ASCII IDN hostnames. Refused
/// addresses still get a safe preview, never a control in trusted chrome.
pub(super) fn hover(uri: &str) -> String {
    if let Ok(url) = Url::parse(uri)
        && matches!(url.scheme(), "http" | "https")
    {
        url.into()
    } else {
        xiu_term::clean_title(uri)
    }
}

/// Where a link leads, and the web site that its text shows when that is another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub(super) uri: String,
    pub(super) shown: Option<String>,
}

impl From<&str> for Target {
    fn from(uri: &str) -> Self {
        Self {
            uri: uri.into(),
            shown: None,
        }
    }
}

impl Target {
    /// The address that a program linked there or that is printed there.
    pub(super) fn address(term: &Term, at: Point) -> Option<Self> {
        match term.link_at_point(at) {
            Some(uri) => Some(uri.into()),
            None => Some(term.detected_url_at_point(at)?.as_str().into()),
        }
    }

    /// The same with what the text shows, for a gesture that opens it.
    pub(super) fn at(term: &Term, at: Point) -> Option<Self> {
        let mut target = Self::address(term, at)?;
        if let Some(real) = site(&target.uri) {
            target.shown = term
                .addresses_shown_at(at)
                .iter()
                // One that cannot be read as an address is shown as it is.
                .map(|a| site(a).unwrap_or_else(|| hover(a)))
                .find(|shown| bare(shown) != bare(&real));
        }
        Some(target)
    }
}

/// The host of a web address, in ASCII.
fn site(uri: &str) -> Option<String> {
    let url = Url::parse(uri).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.host_str().map(str::to_owned))?
}

/// `www.` is the same site.
fn bare(site: &str) -> &str {
    let site = site.trim_end_matches('.');
    site.strip_prefix("www.").unwrap_or(site)
}

/// A link that another program was asked to open and did not, told by the worker that waited for it.
struct Failure {
    tab: u64,
    what: &'static str,
    address: String,
}

#[derive(Clone, Default)]
pub(super) struct Unopened(Arc<Mutex<Vec<Failure>>>);

impl Unopened {
    fn take(&self) -> Vec<Failure> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Only from Ctrl+click or a menu activation. Always consult the current
    /// tab's sink again, even if the menu enabled the item at right-click.
    pub(super) fn follow_link(&mut self, now: u64, link: impl Into<Target>) {
        if !self.focused || !self.tab_visible() {
            return;
        }
        let Some(tab) = self.surfaces.tabs.as_ref() else {
            return;
        };
        let Target { uri, shown } = &link.into();
        let action = tab.link_action(uri);
        if let (Some(ViewerAction::Open(_)), Some(shown)) = (&action, shown) {
            self.ask_link(shown, uri);
            return;
        }
        let result = action
            .ok_or("Link refused")
            .and_then(|action| self.show_action(action));
        if let Err(message) = result
            && let Some(tab) = self.surfaces.tabs.as_mut()
        {
            tab.viewer_notice(now, message.into());
        }
    }

    /// The text of a link shows another web site than it leads to. The answer comes as from the terminal's menu.
    fn ask_link(&mut self, shown: &str, uri: &str) {
        let real = site(uri).unwrap_or_default();
        let mut menu = question::link(shown, &real, &hover(uri));
        menu.at = Some((0, 0));
        self.menu_link = Some(uri.into());
        self.surfaces.menu = Some(menu);
        self.widget_pointer.layout = None;
        self.cancel_composition();
        self.follow_overlay();
    }

    /// What a worker tells when nothing opened the target of `action`.
    fn report(&self, action: &ViewerAction) -> impl FnOnce(&'static str) + Send + 'static + use<P> {
        let (told, events) = (self.unopened.clone(), self.events.clone());
        // A page is no terminal's.
        let tab = if self.html_visible() {
            ROOT
        } else {
            self.surfaces.active_id()
        };
        let address = match action {
            ViewerAction::Open(uri) => hover(uri),
            ViewerAction::Reveal(path) => path.clone(),
            _ => String::new(),
        };
        move |what| {
            told.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Failure { tab, what, address });
            events.send(UserEvent::Wake);
        }
    }

    /// Say what did not open, in the tab whose link it was, else in the window's own line.
    pub(super) fn tell_unopened(&mut self, now: u64) -> bool {
        let failures = self.unopened.take();
        let any = !failures.is_empty();
        for Failure { tab, what, address } in failures {
            if let Some(tab) = self.surfaces.get_mut(tab) {
                tab.unopened_notice(now, what, address);
                continue;
            }
            let text = format!("{what}. {}", xiu_term::clean_title(&address));
            if self.html_visible() {
                self.surfaces.page_notice = Some(text);
            } else {
                self.surfaces.message = Some(text);
            }
        }
        any
    }

    /// Only from the local session URL command or address line.
    pub(super) fn view_session(&mut self, launch: &Launch) -> bool {
        self.focused
            && session_action(launch).is_some_and(|action| self.show_action(action).is_ok())
    }

    pub(super) fn show_action(&mut self, action: ViewerAction) -> Result<(), &'static str> {
        let _target = destination(&action).ok_or("Link refused")?;
        #[cfg(not(test))]
        if !show(_target, self.report(&action)) {
            return Err("Could not show the link target");
        }
        #[cfg(test)]
        self.viewer_actions.push(action);
        Ok(())
    }

    /// Opens a file of this computer with the program that the system has for it. Only from the answer to the
    /// question in a folder tab, never for a link or for a program in a tab.
    #[cfg(feature = "page")]
    pub(super) fn open_file(&mut self, path: &std::path::Path) -> bool {
        #[cfg(not(test))]
        {
            let shown = ViewerAction::Reveal(path.to_string_lossy().into_owned());
            show(Destination::File(path.into()), self.report(&shown))
        }
        #[cfg(test)]
        {
            self.opened_files.push(path.into());
            true
        }
    }
}

/// Only the two approved action kinds have native destinations. Never pass
/// arbitrary viewer data to platform launch code. A file comes only from [`Xiu::open_file`].
#[derive(Debug, PartialEq)]
enum Destination {
    Browser(Url),
    Folder(String),
    #[cfg_attr(any(test, not(feature = "page")), allow(dead_code))]
    File(std::path::PathBuf),
}

fn destination(action: &ViewerAction) -> Option<Destination> {
    match action {
        ViewerAction::Open(uri) => {
            let url = Url::parse(uri).ok()?;
            matches!(url.scheme(), "http" | "https").then_some(Destination::Browser(url))
        }
        ViewerAction::Reveal(path) => Some(Destination::Folder(path.clone())),
        _ => None,
    }
}

/// Windows says at once whether it took the target.
#[cfg(all(not(test), windows))]
fn show(target: Destination, _report: impl FnOnce(&'static str)) -> bool {
    match target {
        Destination::Browser(url) => platform::open(&url),
        Destination::Folder(path) => platform::reveal(&path),
        Destination::File(path) => platform::start(&path),
    }
}

#[cfg(all(not(test), windows))]
mod platform {
    use super::Url;
    use std::ptr::null;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::WindowsProgramming::{
        DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE,
    };
    use windows_sys::Win32::UI::Shell::{
        ILCreateFromPathW, ILFree, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
        SHOpenFolderAndSelectItems, ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn with_shell(call: impl FnOnce() -> bool) -> bool {
        // SAFETY: null reserved pointer. Balance S_OK and S_FALSE on this thread.
        if unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) } < 0 {
            return false;
        }
        let ok = call();
        // SAFETY: successful initialization above.
        unsafe { CoUninitialize() };
        ok
    }

    pub(super) fn open(address: &Url) -> bool {
        let url = wide(address.as_str());
        execute(&url)
    }

    /// A whole path on a drive to something that is a file now.
    pub(super) fn start(path: &std::path::Path) -> bool {
        use std::os::windows::ffi::OsStrExt;
        let drive = path.to_str().and_then(super::drive_path).is_some();
        if !drive || !path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
            return false;
        }
        let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        execute(&file)
    }

    fn execute(url: &[u16]) -> bool {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: windows_sys::w!("open"),
            lpFile: url.as_ptr(),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        };
        // SAFETY: only a parsed web URL or the path of a file, held NUL-terminated for this synchronous call.
        with_shell(|| unsafe { ShellExecuteExW(&mut info) != 0 })
    }

    pub(super) fn reveal(path: &str) -> bool {
        let Some(path) = super::drive_path(path) else {
            return false;
        };
        let root = wide(&path[..3]);
        // SAFETY: root is a NUL-terminated drive root. Reject mapped network drives.
        if !matches!(
            unsafe { GetDriveTypeW(root.as_ptr()) },
            DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_CDROM | DRIVE_RAMDISK
        ) {
            return false;
        }
        // A drive-local spelling may still traverse a redirect to a share.
        // Inspect from the root outwards, before asking Explorer to parse it.
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        let ancestors: Vec<_> = std::path::Path::new(&path).ancestors().collect();
        for part in ancestors.into_iter().rev() {
            let Ok(meta) = std::fs::symlink_metadata(part) else {
                return false;
            };
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return false;
            }
        }
        let file = wide(&path);
        // SAFETY: hold the terminated name through parsing. With zero children
        // Explorer selects this absolute item in its parent. Never execute it.
        with_shell(|| unsafe {
            let item = ILCreateFromPathW(file.as_ptr());
            if item.is_null() {
                return false;
            }
            let ok = SHOpenFolderAndSelectItems(item, 0, null(), 0) >= 0;
            ILFree(item);
            ok
        })
    }
}

/// The Linux programs that show a target. All but [`run`] is also tested on Windows, and no test starts a program.
#[cfg(any(test, target_os = "linux"))]
mod linux {
    use super::{Destination, Url};
    use std::ffi::OsString;
    use std::io;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use xiu_pty::env::{Additions, Bytes, unix_tab_vars};

    /// Where the system keeps its programs (the last: NixOS). Never `PATH`, which a user's files can come first in.
    const FOLDERS: [&str; 4] = [
        "/usr/bin",
        "/bin",
        "/usr/local/bin",
        "/run/current-system/sw/bin",
    ];

    pub(super) fn find(tool: &str, is_executable: impl Fn(&str) -> bool) -> Option<String> {
        FOLDERS
            .iter()
            .map(|folder| format!("{folder}/{tool}"))
            .find(|path| is_executable(path))
    }

    pub(super) struct Words {
        tools: &'static [&'static str],
        missing: &'static str,
        pub(super) failed: &'static str,
    }

    pub(super) fn words(target: &Destination) -> Words {
        match target {
            Destination::Browser(_) => Words {
                tools: &["gio", "xdg-open"],
                missing: "Link not opened: gio and xdg-open are missing",
                failed: "Link not opened: no browser took it",
            },
            Destination::Folder(_) => Words {
                tools: &["dbus-send", "gio", "xdg-open"],
                missing: "File not shown: dbus-send, gio and xdg-open are missing",
                failed: "File not shown: no file manager took it",
            },
            Destination::File(_) => Words {
                tools: &["gio", "xdg-open"],
                missing: "File not opened: gio and xdg-open are missing",
                failed: "File not opened: no program took it",
            },
        }
    }

    /// What to say when this system has none of the programs for a target.
    pub(super) fn missing(
        target: &Destination,
        find: impl Fn(&str) -> Option<String>,
    ) -> Option<&'static str> {
        let words = words(target);
        let none = words.tools.iter().all(|tool| find(tool).is_none());
        none.then_some(words.missing)
    }

    /// The ways to show a target, the best first, each with the program's absolute path.
    pub(super) fn commands(
        target: &Destination,
        source: &[(Bytes, Bytes)],
        find: impl Fn(&str) -> Option<String>,
    ) -> io::Result<Vec<Command>> {
        let mut ways: Vec<(&str, Vec<String>)> = Vec::new();
        let place = match target {
            Destination::Browser(address) => Some(address.as_str().to_owned()),
            // As an address, so that no name is taken for a switch.
            Destination::File(path) => {
                let file = Url::from_file_path(path).map_err(|()| io::ErrorKind::InvalidInput)?;
                Some(file.as_str().to_owned())
            }
            Destination::Folder(path) => {
                let file = Url::from_file_path(path).map_err(|_| io::ErrorKind::InvalidInput)?;
                ways.push((
                    "dbus-send",
                    vec![
                        "--session".into(),
                        // Without it dbus-send does not learn whether anybody answers.
                        "--print-reply".into(),
                        "--reply-timeout=10000".into(),
                        "--type=method_call".into(),
                        "--dest=org.freedesktop.FileManager1".into(),
                        "/org/freedesktop/FileManager1".into(),
                        "org.freedesktop.FileManager1.ShowItems".into(),
                        // dbus-send separates array elements with commas. A link gets one item.
                        format!("array:string:{}", file.as_str().replace(',', "%2C")),
                        "string:".into(),
                    ],
                ));
                // The openers run what they are given, so they get a folder or nothing: a link can name a
                // program as if it were the folder.
                let path = Path::new(path);
                Some(path.parent().unwrap_or(path))
                    .filter(|folder| folder.is_dir())
                    .and_then(Path::to_str)
                    .map(str::to_owned)
            }
        };
        if let Some(place) = place {
            ways.push(("gio", vec!["open".into(), place.clone()]));
            ways.push(("xdg-open", vec![place]));
        }
        let vars = vars(source);
        Ok(ways
            .into_iter()
            .filter_map(|(tool, args)| {
                let mut command = Command::new(find(tool)?);
                command
                    .env_clear()
                    .envs(vars.iter().cloned())
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                Some(command)
            })
            .collect())
    }

    /// The desktop's own variables, as a tab gets them: a browser that starts here lives on them. What says that
    /// this is a terminal is left out, and so is everything of Xiu's.
    fn vars(source: &[(Bytes, Bytes)]) -> Vec<(OsString, OsString)> {
        const TERMINAL: [&[u8]; 4] = [
            b"TERM",
            b"COLORTERM",
            b"TERM_PROGRAM",
            b"TERM_PROGRAM_VERSION",
        ];
        unix_tab_vars(source, &Additions::default())
            .into_iter()
            .filter(|(name, _)| !TERMINAL.contains(&name.as_slice()))
            .map(|(name, value)| (os(name), os(value)))
            .collect()
    }

    #[cfg(unix)]
    fn os(bytes: Bytes) -> OsString {
        std::os::unix::ffi::OsStringExt::from_vec(bytes)
    }

    #[cfg(not(unix))]
    fn os(bytes: Bytes) -> OsString {
        String::from_utf8_lossy(&bytes).into_owned().into()
    }

    /// Try each way once until one works, away from the window, and tell when none did.
    pub(super) fn in_background(
        commands: impl FnOnce() -> io::Result<Vec<Command>> + Send + 'static,
        run: impl FnMut(Command) -> bool + Send + 'static,
        failed: impl FnOnce() + Send + 'static,
    ) -> bool {
        std::thread::Builder::new()
            .spawn(move || {
                if !commands().is_ok_and(|ways| ways.into_iter().any(run)) {
                    failed();
                }
            })
            .is_ok()
    }

    /// Start a program and learn whether it did its work. One that still runs after a while did: an opener may stay
    /// as long as the browser that it started. It is waited for all the same, so that nothing is left of it.
    #[cfg(not(test))]
    pub(super) fn run(mut command: Command) -> bool {
        use std::time::{Duration, Instant};
        let Ok(mut child) = command.spawn() else {
            return false;
        };
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(None) => {
                    let _ = std::thread::Builder::new().spawn(move || child.wait());
                    return true;
                }
                Err(_) => return false,
            }
        }
    }
}

/// False only when nothing can be tried. What the programs make of it is told later, through `report`.
#[cfg(all(not(test), target_os = "linux"))]
fn show(target: Destination, report: impl FnOnce(&'static str) + Send + 'static) -> bool {
    use xiu_pty::shell::{Account, SystemAccount};
    let find = |tool: &str| linux::find(tool, |path| SystemAccount.is_executable(path));
    if let Some(why) = linux::missing(&target, find) {
        report(why);
        return false;
    }
    let failed = linux::words(&target).failed;
    linux::in_background(
        move || {
            let source = xiu_pty::env::window_source();
            linux::commands(&target, &source, find)
        },
        linux::run,
        move || report(failed),
    )
}

#[cfg(not(any(test, windows, target_os = "linux")))]
fn show(_: Destination, _: impl FnOnce(&'static str)) -> bool {
    false
}

#[cfg(any(windows, test))]
fn drive_path(path: &str) -> Option<String> {
    let path = path.strip_prefix('/').unwrap_or(path).replace('/', "\\");
    // Refuse relative, UNC and device names, including after percent decoding.
    match path.as_bytes() {
        [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic() && !path[3..].contains(':') => {
            Some(path)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Harness;
    use crate::window::tests::ui;
    use xiu_core::menu::{Action, MenuOutcome};
    use xiu_pty::lifecycle::Kind;

    #[test]
    fn resolved_sessions_need_a_desktop_gesture_and_can_only_browse_or_reveal() {
        use xiu_core::session_url::resolve;
        let mut x = ui(Harness::new(Kind::Linux).tab);
        let page = "https://example.test/offer?next=shell://#header";
        let plan = |url| resolve(url).unwrap();
        let web = plan(page);
        let file = plan("file://sub folder/run.exe");
        for launch in [&web, &file] {
            x.focused = false;
            assert!(!x.view_session(launch));
            x.focused = true;
        }
        for denied in [
            plan("shell://"),
            plan("wsl://"),
            plan("ssh://reader@example.test"),
            Launch::Viewer(Url::parse("http://example.test/").unwrap()),
            Launch::Viewer(Url::parse("https://example.test@elsewhere.test/").unwrap()),
        ] {
            assert!(!x.view_session(&denied));
        }
        x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
            s.term.advance(b"\x1b]7;file:///elsewhere\x07");
        });
        x.tab_wake(1);
        assert!(x.viewer_actions.is_empty());
        assert!(x.view_session(&web));
        assert!(x.view_session(&file));
        let local = std::path::absolute("sub folder/run.exe").unwrap();
        assert_eq!(
            x.viewer_actions,
            [
                ViewerAction::Open(page.into()),
                ViewerAction::Reveal(local.to_str().unwrap().into())
            ]
        );
    }

    #[test]
    fn only_a_page_or_a_folder_has_a_destination() {
        let address = ViewerAction::Open("https://bücher.test/abc?one=1&two=2".into());
        let file = if cfg!(windows) {
            "C:/tmp/file,name.exe"
        } else {
            "/tmp/file,name.exe"
        };
        let reveal = ViewerAction::Reveal(file.into());
        let page = Url::parse("https://xn--bcher-kva.test/abc?one=1&two=2").unwrap();
        assert_eq!(destination(&address), Some(Destination::Browser(page)));
        let folder = Destination::Folder(file.into());
        assert_eq!(destination(&reveal), Some(folder));
        for action in [
            ViewerAction::Folder("file:///local".into()),
            ViewerAction::Clipboard("session".into()),
            ViewerAction::Open("file:///local".into()),
            ViewerAction::Open("javascript:bad".into()),
        ] {
            assert_eq!(destination(&action), None);
        }
    }

    type Source = Vec<(Vec<u8>, Vec<u8>)>;

    fn source(vars: &[(&str, &str)]) -> Source {
        vars.iter()
            .map(|(n, v)| (n.as_bytes().to_vec(), v.as_bytes().to_vec()))
            .collect()
    }

    /// What would be started, inspected on either build host.
    fn ways(action: &ViewerAction, source: &Source, tools: &[&str]) -> Vec<std::process::Command> {
        let target = destination(action).unwrap();
        let there = |path: &str| tools.contains(&path);
        linux::commands(&target, source, |tool| linux::find(tool, there)).unwrap()
    }

    fn line(command: &std::process::Command) -> Vec<&str> {
        std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(|s| s.to_str().unwrap())
            .collect()
    }

    const TOOLS: &[&str] = &["/usr/bin/gio", "/bin/dbus-send", "/usr/local/bin/xdg-open"];

    #[test]
    fn a_link_has_two_ways_by_absolute_path_and_a_file_three() {
        let address = ViewerAction::Open("https://bücher.test/abc?one=1&two=$(x)".into());
        let real = "https://xn--bcher-kva.test/abc?one=1&two=$(x)";
        let open = ways(&address, &Source::new(), TOOLS);
        assert_eq!(line(&open[0]), ["/usr/bin/gio", "open", real]);
        assert_eq!(line(&open[1]), ["/usr/local/bin/xdg-open", real]);
        assert_eq!(open.len(), 2);

        let folder = env!("CARGO_MANIFEST_DIR");
        let file = |name: &str| ViewerAction::Reveal(format!("{folder}/{name}"));
        let show = ways(&file("a,name.exe"), &Source::new(), TOOLS);
        let select = line(&show[0]);
        assert_eq!(select[0], "/bin/dbus-send");
        assert!(
            select.contains(&"--print-reply"),
            "else nobody's answer is known"
        );
        assert!(select.contains(&"org.freedesktop.FileManager1.ShowItems"));
        let item = select[select.len() - 2];
        assert!(item.starts_with("array:string:file:///") && item.ends_with("/a%2Cname.exe"));
        let shown = std::path::Path::new(folder).to_str().unwrap();
        assert_eq!(line(&show[1]), ["/usr/bin/gio", "open", shown]);
        assert_eq!(line(&show[2]), ["/usr/local/bin/xdg-open", shown]);
        assert_eq!(show.len(), 3);
        // A file that somebody opens by hand goes to the openers whole, and is no switch of theirs.
        let there = |path: &str| TOOLS.contains(&path);
        let file_ways = linux::commands(
            &Destination::File(std::path::Path::new(folder).join("-a b.pdf")),
            &Source::new(),
            |tool| linux::find(tool, there),
        )
        .unwrap();
        assert_eq!(file_ways.len(), 2);
        let opened = line(&file_ways[0]);
        assert_eq!(opened[..2], ["/usr/bin/gio", "open"]);
        assert!(opened[2].starts_with("file:///") && opened[2].ends_with("/-a%20b.pdf"));
        // The folder that a link names can be a program. An opener would run it.
        for hostile in ["Cargo.toml/x", "missing/x"] {
            assert_eq!(ways(&file(hostile), &Source::new(), TOOLS).len(), 1);
        }

        // What is missing is left out, and nothing is looked for in other places.
        assert_eq!(ways(&address, &Source::new(), &TOOLS[2..]).len(), 1);
        assert!(ways(&address, &Source::new(), &["gio", "./gio", "/tmp/gio"]).is_empty());

        // One program is enough. Without any, the message names them all.
        let missing = |action: &ViewerAction, tools: &[&str]| {
            let target = destination(action).unwrap();
            linux::missing(&target, |tool| {
                linux::find(tool, |path| tools.contains(&path))
            })
        };
        for one in TOOLS {
            assert_eq!(missing(&file("a"), &[one]), None);
        }
        assert_eq!(missing(&address, &["/usr/bin/xdg-open"]), None);
        assert_eq!(
            missing(&address, &["/bin/dbus-send"]),
            Some("Link not opened: gio and xdg-open are missing")
        );
        assert_eq!(
            missing(&file("a"), &[]),
            Some("File not shown: dbus-send, gio and xdg-open are missing")
        );
    }

    #[test]
    fn a_helper_gets_the_desktops_variables_and_nothing_of_a_terminal_or_of_xiu() {
        let kept = [
            ("PATH", "/usr/bin"),
            ("HOME", "/home/u"),
            ("USER", "u"),
            ("LC_TIME", "de_DE.UTF-8"),
            ("DISPLAY", ":0"),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("XDG_DATA_HOME", "/home/u/data"),
            ("XDG_CONFIG_HOME", "/home/u/config"),
            ("XDG_SESSION_TYPE", "wayland"),
            ("XDG_CURRENT_DESKTOP", "GNOME"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("BROWSER", "firefox"),
        ];
        let dropped = [
            ("TERM", "xterm"),
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "another"),
            ("TERM_PROGRAM_VERSION", "1"),
            ("VTE_VERSION", "7600"),
            ("XDG_ACTIVATION_TOKEN", "used"),
            ("LIMINAL_KEY", "secret"),
            ("XIU_SOCKET", "/run/x"),
        ];
        let all = source(&[&kept[..], &dropped[..]].concat());
        let address = ViewerAction::Open("https://a.test/".into());
        let ways = ways(&address, &all, TOOLS);
        assert_eq!(ways.len(), 2);
        for command in ways {
            let mut got: Vec<_> = command
                .get_envs()
                .map(|(n, v)| (n.to_str().unwrap(), v.unwrap().to_str().unwrap()))
                .filter(|(n, _)| *n != "LANG")
                .collect();
            let mut want = kept.to_vec();
            got.sort_unstable();
            want.sort_unstable();
            assert_eq!(got, want);
        }
    }

    /// Asks as [`show`] does, with `run` for the programs. True when the failure was told.
    fn asked(
        x: &Xiu<()>,
        action: &ViewerAction,
        tools: &'static [&'static str],
        run: impl FnMut(std::process::Command) -> bool + Send + 'static,
    ) -> bool {
        let target = destination(action).unwrap();
        let (report, failed) = (x.report(action), linux::words(&target).failed);
        let (done, end) = std::sync::mpsc::channel::<()>();
        let told = done.clone();
        assert!(linux::in_background(
            move || {
                let _held = done;
                linux::commands(&target, &[], |tool| {
                    linux::find(tool, |path| tools.contains(&path))
                })
            },
            run,
            move || {
                report(failed);
                told.send(()).unwrap();
            },
        ));
        end.recv().is_ok()
    }

    #[test]
    fn each_way_is_tried_once_and_only_the_last_failure_is_told_with_the_address() {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        x.clipboard.writes = Some(Vec::new());
        let status = |x: &Xiu<()>| {
            x.surfaces
                .tabs
                .as_ref()
                .unwrap()
                .status()
                .map(str::to_owned)
        };
        let address = ViewerAction::Open("https://bücher.test/a".into());
        let real = "https://xn--bcher-kva.test/a";
        let (tried, runs) = std::sync::mpsc::channel();
        for (works, count) in [(Some("gio"), 1), (Some("xdg-open"), 2), (None, 2)] {
            let tried = tried.clone();
            let failed = asked(&x, &address, TOOLS, move |command| {
                let program = command.get_program().to_str().unwrap().to_owned();
                tried.send(()).unwrap();
                works.is_some_and(|w| program.ends_with(w))
            });
            assert_eq!(failed, works.is_none());
            assert_eq!(runs.try_iter().count(), count);
            assert_eq!(x.tell_unopened(1), failed);
            if works.is_some() {
                assert_eq!(status(&x), None);
            }
        }
        let told = format!("Link not opened: no browser took it. Ctrl+Shift+C copies {real}");
        assert_eq!(status(&x), Some(told));
        assert!(!x.tell_unopened(2), "told once");
        x.copy_selection();
        assert_eq!(x.clipboard.text().as_deref(), Some(real));

        // The copy key copies nothing any more when the message is gone.
        let tab = x.surfaces.tabs.as_mut().unwrap();
        assert!(!tab.poll_io(15_000, false));
        assert!(tab.poll_io(15_001, false));
        x.copy_selection();
        assert_eq!(x.clipboard.writes.as_ref().unwrap().len(), 1);

        // A selection is what the key copies, so the message does not promise another thing.
        x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
            s.term.advance(b"text");
            s.term
                .select_start(Point { line: 0, col: 0 }, xiu_term::select::SelKind::Lines);
        });
        let file = ViewerAction::Reveal(format!("{}/x", env!("CARGO_MANIFEST_DIR")));
        assert!(asked(&x, &file, TOOLS, |_| false));
        assert!(x.tell_unopened(20_000));
        let told = status(&x).unwrap();
        assert!(told.starts_with("File not shown: no file manager took it. "));
        assert!(!told.contains("Ctrl+") && told.ends_with("/x"), "{told}");
        x.copy_selection();
        assert_eq!(x.clipboard.text().as_deref(), Some("text"));
    }

    #[test]
    fn a_failure_is_told_where_the_link_was_and_the_window_does_not_wait_for_it() {
        let first = Harness::new(Kind::Linux);
        let mut x = ui(first.tab);
        let action = ViewerAction::Open("https://a.test/".into());
        // The program hangs. The window goes on, and the user to another tab.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let (told, end) = std::sync::mpsc::channel();
        let report = x.report(&action);
        let command = ways(&action, &Source::new(), TOOLS);
        assert!(linux::in_background(
            move || Ok(command),
            move |_| held.recv().is_err(),
            move || {
                report("Link not opened: no browser took it");
                told.send(()).unwrap();
            },
        ));
        assert!(!x.tell_unopened(1));
        let id = x.surfaces.tabs.push("shell://", "Shell");
        let second = Harness::numbered(id, Kind::Linux);
        x.surfaces.attach(second.tab);
        x.select_id(id);
        // Taken by neither way: the first is let go with an error, the second at once.
        release.send(()).unwrap();
        release.send(()).unwrap();
        end.recv().unwrap();
        assert!(x.tell_unopened(2));
        assert_eq!(x.surfaces.tabs.as_ref().unwrap().status(), None);
        x.select_id(1);
        let status = x.surfaces.tabs.as_ref().unwrap().status().unwrap();
        assert!(status.starts_with("Link not opened: "));

        // The tab is gone meanwhile, or there was none: the window's own line.
        x.unopened.0.lock().unwrap().push(Failure {
            tab: 99,
            what: "Link not opened: gio and xdg-open are missing",
            address: "https://a.test/".into(),
        });
        assert!(x.tell_unopened(3));
        assert_eq!(
            x.surfaces.message.as_deref(),
            Some("Link not opened: gio and xdg-open are missing. https://a.test/")
        );
        // The event loop, which no test has, tells them.
        assert!(include_str!("../window.rs").contains("redraw |= self.tell_unopened(now);"));
    }

    #[test]
    fn a_link_that_shows_another_site_asks_first_with_no_as_the_answer() {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        x.set_modifiers(Default::default());
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        let link = |to: &str, text: &str| {
            state.with(|s| {
                let all = format!("\x1bc\x1b]8;;{to}\x07{text}\x1b]8;;\x07");
                s.term.advance(all.as_bytes());
                let line = s.term.line_of(0, 0);
                Target::at(&s.term, Point { line, col: 0 }).unwrap()
            })
        };
        let evil = "https://evil.test/login?x=1";
        // The same site, or words.
        for (to, text) in [
            (evil, "https://evil.test/"),
            (evil, "HTTP://EVIL.test:8080/other"),
            (evil, "www.evil.test"),
            ("https://www.evil.test/", "https://evil.test"),
            ("https://b\u{fc}cher.test/", "https://xn--bcher-kva.test"),
            (evil, "log in here"),
            (evil, "bank.rs"),
        ] {
            x.follow_link(1, link(to, text));
            assert_eq!(x.viewer_actions.pop(), Some(ViewerAction::Open(to.into())));
            assert!(x.surfaces.menu.is_none(), "{text}");
        }
        // A file is only shown in its folder.
        x.follow_link(1, link("file:///C:/a", "https://bank.test"));
        assert!(matches!(
            x.viewer_actions.pop(),
            Some(ViewerAction::Reveal(_))
        ));

        for (text, shown) in [
            ("https://bank.test/", "bank.test"),
            ("Your bank: https://bank.test/", "bank.test"),
            ("www.bank.test", "www.bank.test"),
            ("https://evil.test.bank.test/", "evil.test.bank.test"),
            ("https://bank.test:99999/", "https://bank.test:99999/"),
        ] {
            x.follow_link(1, link(evil, text));
            let menu = x.surfaces.menu.as_ref().expect(text);
            assert_eq!(
                menu.title_lines,
                [
                    format!("The text says {shown}, the link goes to evil.test"),
                    evil.into()
                ]
            );
            assert_eq!(menu.items[menu.focus].action, Action::Cancel);
            assert!(x.viewer_actions.is_empty());
            for no in [MenuOutcome::Activate(Action::Cancel), MenuOutcome::Back] {
                x.follow_link(1, link(evil, text));
                x.answer_widget(2, no);
                assert!(x.surfaces.menu.is_none() && x.menu_link.is_none());
                assert!(x.viewer_actions.is_empty());
            }
            x.follow_link(1, link(evil, text));
            x.answer_widget(2, MenuOutcome::Activate(Action::OpenLink));
            assert_eq!(
                x.viewer_actions.pop(),
                Some(ViewerAction::Open(evil.into()))
            );
            assert!(x.surfaces.menu.is_none(), "asked once");
        }
        // Another tab takes the question away with its link.
        x.follow_link(1, link(evil, "https://bank.test"));
        x.select_id(ROOT);
        assert!(x.surfaces.menu.is_none() && x.menu_link.is_none());
    }

    #[test]
    fn only_a_gesture_dispatches_the_sink_result() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let uri = "https://example.test/page";
        x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
            s.term.advance(
                format!("\x1b]8;;{uri}\x07x\x1b]8;;\x07\x1b]8;;file:///local\x07y\x1b]8;;\x07")
                    .as_bytes(),
            );
            // Inject even approved requests on the wake path.
            s.term.request_open_link(0, 0);
            s.term.request_open_link(0, 1);
        });
        x.tab_wake(1);
        assert!(x.viewer_actions.is_empty());
        x.follow_link(1, "javascript:alert(1)");
        assert_eq!(
            x.surfaces.tabs.as_ref().unwrap().status(),
            Some("Link refused")
        );
        x.focused = false;
        x.follow_link(2, uri);
        x.focused = true;
        x.follow_link(3, uri);
        x.follow_link(4, "file:///C:/local%20files/unsafe.lnk");
        assert_eq!(
            x.viewer_actions,
            [
                ViewerAction::Open(uri.into()),
                ViewerAction::Reveal("/C:/local files/unsafe.lnk".into())
            ]
        );
    }

    #[test]
    fn hover_displays_the_ascii_host_and_reveal_needs_a_drive() {
        assert_eq!(hover("HTTPS://bücher.test/"), "https://xn--bcher-kva.test/");
        assert_eq!(hover("other:\u{202e}foo\n"), "other:foo");
        assert_eq!(
            drive_path("/C:/dir/file.exe").as_deref(),
            Some("C:\\dir\\file.exe")
        );
        assert_eq!(
            drive_path("D:\\dir\\file.exe").as_deref(),
            Some("D:\\dir\\file.exe")
        );
        for bad in [
            "/\\remote\\file",
            "\\\\remote\\file",
            "\\\\?\\C:\\file",
            "shell:Open",
            "C:file",
            "C:/file:ads",
            "relative",
        ] {
            assert!(drive_path(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn output_needs_focused_tab_consent_and_reads_are_silent() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.clipboard.writes = Some(vec![]);
        let request = |x: &mut Xiu<()>| {
            x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
                s.term.advance(b"\x1b]52;c;QQoCQg==\x07\x1b]52;c;?\x07");
                assert!(s.term.take_replies().is_empty());
            });
            x.tab_wake(1);
        };
        request(&mut x);
        assert_eq!(x.clipboard.text(), None);
        x.surfaces.tabs.as_mut().unwrap().toggle_osc52();
        x.focused = false;
        request(&mut x);
        x.focused = true;
        x.switch_root();
        request(&mut x);
        x.switch_root();
        assert_eq!(x.clipboard.text(), None);
        request(&mut x);
        assert_eq!(x.clipboard.text().as_deref(), Some("A\nB"));
        assert_eq!(
            x.surfaces.tabs.as_ref().unwrap().status(),
            Some("A program copied 3 characters: A")
        );
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn attached_tabs_share_one_native_clipboard_but_only_the_foreground_can_write() {
        let first = Harness::new(Kind::Linux);
        let mut x = ui(first.tab);
        x.clipboard.writes = Some(Vec::new());
        x.surfaces.tabs.as_mut().unwrap().toggle_osc52();
        x.select_id(ROOT);
        let id = x.surfaces.tabs.push("shell://", "Shell");
        let second = Harness::numbered(id, Kind::Conpty);
        x.surfaces.attach(second.tab);
        x.select_id(id);

        // The background session already opted in. Its output still cannot
        // write to the foreground session's clipboard.
        let output = |x: &mut Xiu<()>| {
            x.surfaces.get_mut(1).unwrap().state.with(|s| {
                s.term.advance(b"\x1b]52;c;b25lCnR3bw==\x07");
            });
            x.tab_wake(1);
        };
        output(&mut x);
        assert_eq!(x.clipboard.text(), None);
        x.select_id(1);
        output(&mut x);
        assert_eq!(x.clipboard.text().as_deref(), Some("one\ntwo"));

        x.select_id(id);
        let t = x.surfaces.tabs.as_mut().unwrap();
        assert!(!t.osc52());
        t.toggle_osc52();
        t.write_osc52(999, "three".into(), |_| panic!("per-tab rate limit"));
        t.state.with(|s| s.term.advance(b"\x1b[?2004h"));
        t.paste(999, "one\r\ntwo");
        assert!(t.widget.is_some());
        assert!(second.writes.try_recv().is_err());
    }

    #[test]
    fn viewer_write_limit_preview_and_bracketed_paste_provenance() {
        let mut h = Harness::new(Kind::Linux);
        let t = &mut h.tab;
        t.toggle_osc52();
        let mut clipboard = Clipboard::default();
        clipboard.writes = Some(vec![]);
        let write = |t: &mut Tab, now, clipboard: &mut Clipboard| {
            // "one\ntwo", followed by a read request.
            t.state.with(|s| {
                s.term
                    .advance(b"\x1b[?2004h\x1b]52;c;b25lCnR3bw==\x07\x1b]52;c;?\x07")
            });
            let data = t.take_wake(now).viewer;
            deliver(t, now, true, data, clipboard);
        };
        write(t, 10, &mut clipboard);
        write(t, 1009, &mut clipboard);
        assert_eq!(clipboard.writes.as_ref().unwrap().len(), 1);
        write(t, 1010, &mut clipboard);
        assert_eq!(clipboard.writes.unwrap().len(), 2);
        assert_eq!(t.io_deadline(), Some(6010));
        t.poll_io(6009, false);
        assert_eq!(t.status(), Some("A program copied 7 characters: one"));
        assert!(t.poll_io(6010, false));
        assert_eq!(t.status(), None);
        t.toggle_osc52();
        t.paste(601_009, "one\r\ntwo");
        assert!(t.widget.is_some());
        assert!(h.writes.try_recv().is_err());
        t.answer_widget(601_009, Action::Cancel);
        t.paste(601_009, "one\nother");
        assert!(t.widget.is_none());
        t.paste(601_010, "one\ntwo");
        assert!(t.widget.is_none());
    }
}
