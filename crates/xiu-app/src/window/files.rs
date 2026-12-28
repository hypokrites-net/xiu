//! The folder explorer: the folders of this computer, of an SFTP and of an FTP server in a tab. Here it meets the
//! window: which tab is one, what its page shows, and what the mouse and the keys do in it.
mod attach;
mod explorer;
#[cfg(test)]
mod fake;
mod ftp;
#[cfg(windows)]
mod give_out;
mod icons;
mod jobs;
mod kept;
mod knock;
mod local;
mod names;
mod outside;
mod page;
mod places;
mod pointer;
mod seek;
mod sftp;
mod share;
mod source;
mod view;

use super::*;
use explorer::{Common, Explorer, FIELDS, Wish};
use pointer::{Event, Mods};
use source::Link;
use std::path::PathBuf;
use winit::event::{MouseButton, TouchPhase};
use xiu_core::recent::{FileKind, Recent};
use xiu_core::session_url::Launch;

/// The folder tabs of a window, by the number of their tab.
#[derive(Default)]
pub(super) struct Folders {
    tabs: HashMap<u64, Explorer>,
    common: Option<Common>,
    /// The template of the page as it was written last, and of which tab.
    written: Option<(u64, String)>,
    /// A finger that is held, where, and since when.
    held: Option<([f32; 2], u64)>,
    /// Where a finger is that moves the list.
    pans: Option<[f64; 2]>,
    /// The explorer has read the page and gone on from there: what it says now holds, and not the page.
    acted: bool,
    /// What the folders ask of the window, and which tab it was.
    wishes: Vec<(u64, Wish)>,
    knocks: Vec<knock::Knock>,
    /// What another program let go here, until all of it has come.
    dropped: Vec<Vec<u8>>,
}

fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs() as i64)
}

/// What a tab is by its place.
fn label(link: &Link) -> &'static str {
    match () {
        _ if link.at.here() => "Files",
        _ if link.at.not_secret() => tabs::FTP,
        _ if link.at.share() => tabs::SHARE,
        _ => tabs::SFTP,
    }
}

fn folder_bytes(path: &std::path::Path) -> Vec<u8> {
    let mut bytes = local::bytes(path);
    while bytes.len() > 1 && bytes.ends_with(b"/") && !bytes.ends_with(b":/") {
        bytes.pop();
    }
    bytes
}

impl Folders {
    pub(super) fn has(&self, id: u64) -> bool {
        self.tabs.contains_key(&id)
    }

    pub(super) fn forget(&mut self, id: u64) {
        self.tabs.remove(&id);
        self.knocks.retain(|knock| !knock.of(id));
        if self.written.as_ref().is_some_and(|(of, _)| *of == id) {
            self.written = None;
        }
    }

    /// The page is not there any more, whatever was written.
    pub(super) fn unwritten(&mut self) {
        self.written = None;
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// The folder tab in front.
    pub(super) fn folder_tab(&self) -> Option<u64> {
        let (id, paged) = self.surfaces.paged()?;
        matches!(paged, tabs::Paged::Folder(_)).then_some(id)
    }

    fn folder_common(&mut self) -> &mut Common {
        let store = &self.store;
        self.html.folders.common.get_or_insert_with(|| {
            let kept = store.load_places().unwrap_or_else(|e| {
                log::warn!("cannot read the places: {e}");
                None
            });
            match kept {
                Some(words) => Common::from_words(&words),
                None => Common::new(places::Place::favourites()),
            }
        })
    }

    /// Tab `id` shows this folder.
    pub(super) fn show_folder(&mut self, id: u64, link: Link, path: Vec<u8>) {
        let events = self.events.clone();
        let poke = Arc::new(move || {
            events.send(UserEvent::Wake);
        });
        let mut devices = places::Place::devices();
        let profiles = self.shell.iter().flat_map(|shell| shell.profiles().all());
        devices.extend(profiles.filter_map(|p| places::Place::server(&p.name, &p.url)));
        self.folder_common().devices = devices;
        let common = self.html.folders.common.as_mut().unwrap();
        let url = explorer::address(&link, &path);
        let explorer = Explorer::new(link, path, common, poke);
        let name = explorer::title(explorer.view());
        self.html.folders.tabs.insert(id, explorer);
        if let Some(slot) = self.surfaces.tabs.by_id_mut(id) {
            slot.show_folder(name, url);
        }
    }

    /// What an address of a place asks for: the folder and where it is. None for what is no folder.
    fn folder_of(launch: &Launch) -> Option<(Link, Vec<u8>)> {
        match launch {
            Launch::Ftp {
                user,
                host,
                port,
                path,
            } => {
                let address = explorer::ftp_address(user.as_ref(), host, *port);
                Some((Link::closed(&address), path.clone().into_bytes()))
            }
            Launch::Share { computer, path } => {
                // Without a share it is the list of them.
                let path = if path.is_empty() { "/" } else { path };
                Some((share::link(computer), path.as_bytes().to_vec()))
            }
            Launch::DesktopFile(path) => {
                if path.as_os_str().is_empty() {
                    let first = if cfg!(windows) { "" } else { "/" };
                    return Some((explorer::here(), first.into()));
                }
                let path = std::path::absolute(path).ok()?;
                path.is_dir()
                    .then(|| (explorer::here(), folder_bytes(&path)))
            }
            _ => None,
        }
    }

    /// Look only on opening, before replacing the picker. The previous kind
    /// describes the card, but the target may have changed or disappeared.
    pub(super) fn open_file_session(
        &mut self,
        url: &str,
        path: &std::path::Path,
        picker: Option<u64>,
    ) {
        let target =
            std::path::absolute(path).and_then(|path| path.metadata().map(|meta| (path, meta)));
        let (path, meta) = match target {
            Ok(target) => target,
            Err(e) => {
                self.surfaces.message = Some(
                    match e.kind() {
                        std::io::ErrorKind::NotFound => "That file or folder is no longer there.",
                        _ => "Cannot reach that file or folder.",
                    }
                    .into(),
                );
                return;
            }
        };
        let kind = if meta.is_dir() {
            self.enter_folder(url, picker, explorer::here(), folder_bytes(&path));
            FileKind::Folder
        } else if meta.is_file() && html::is_page(&path) {
            // Only remember it once the person agrees and the viewer shows it.
            self.ask_page_address(path, url);
            return;
        } else if let Some(parent) = path.parent() {
            let id = self.enter_folder(url, picker, explorer::here(), folder_bytes(parent));
            let explorer = self.html.folders.tabs.get_mut(&id).unwrap();
            explorer.view_mut().awaited = Some(local::bytes(&path));
            FileKind::Other
        } else {
            self.surfaces.message = Some("Cannot find the folder of this file.".into());
            return;
        };
        self.remember(Recent::File(url.into(), kind));
    }

    /// Opens an address that is a folder: in the tab `picker`, on which it was chosen, or in a new one. False when it
    /// is none.
    pub(super) fn open_folder(&mut self, launch: &Launch, url: &str, picker: Option<u64>) -> bool {
        let Some((link, path)) = Self::folder_of(launch) else {
            return false;
        };
        self.enter_folder(url, picker, link, path);
        true
    }

    fn enter_folder(&mut self, url: &str, picker: Option<u64>, link: Link, path: Vec<u8>) -> u64 {
        let page = self.surfaces.paged().is_some();
        let label = label(&link);
        let id = if let Some(id) = picker {
            self.leave_surface();
            self.surfaces.tabs.turn(id, url, label);
            self.forget_tab_page(id);
            id
        } else {
            self.leave_for_new_tab();
            self.surfaces.tabs.push(url, label)
        };
        self.show_folder(id, link, path);
        self.surfaces.front = Front::Tab;
        self.surfaces.root_first = false;
        self.surfaces.message = None;
        self.surfaces.find = None;
        self.presented_tab = None;
        self.cancel_pointer();
        self.text_follows(page);
        self.sync_console();
        self.transfer_owner();
        id
    }

    /// The page of the folder tab in front says what is so now.
    pub(super) fn sync_folders(&mut self) {
        let Some(id) = self.folder_tab() else {
            return;
        };
        if self.closing.is_some() || self.broken_tab() == Some(id) {
            return;
        }
        // A button that is held stays where it is until it is let go.
        if !self.html.folders.has(id) || self.html_held() {
            return;
        }
        let light =
            self.window.as_ref().and_then(|w| w.theme()) == Some(winit::window::Theme::Light);
        let contrast = self.visuals.visual_preferences().high_contrast;
        let window_focused = self.html_ready() && self.pointer.focus.current().is_none();
        let viewport = self.page_viewport();
        let composing = self.composing;
        let source = self.html.source.clone();
        let acted = std::mem::take(&mut self.html.folders.acted);
        self.folder_common();
        self.look_after_attached();
        let common = self.html.folders.common.as_mut().unwrap();
        let x = self.html.folders.tabs.get_mut(&id).unwrap();
        let known = self
            .html
            .folders
            .written
            .as_ref()
            .is_some_and(|(of, _)| *of == id);
        x.hear(common);
        (x.light, x.contrast) = (light, contrast);
        x.window_focused = window_focused;
        x.size = [viewport.width, viewport.height];
        if let Some(mut page) = source
            .as_ref()
            .and_then(|s| s.lock().ok())
            .filter(|_| known)
        {
            // A cancelled press may have no corresponding mouse-up here.
            page.paint_held(None);
            // What an input method has not committed is not to be written there for good.
            if composing && page.composes() {
                return;
            }
            if !acted {
                read_page(x, &*page);
            }
            x.follow_filter();
        }
        if std::mem::take(&mut x.reveals) {
            x.reveal_in(common);
        }
        for wish in std::mem::take(&mut x.wishes) {
            self.html.folders.wishes.push((id, wish));
        }
        self.write_folders(id);
        self.keep_places();
    }

    fn write_folders(&mut self, id: u64) {
        let (Some(common), Some(x)) = (
            &self.html.folders.common,
            self.html.folders.tabs.get_mut(&id),
        ) else {
            return;
        };
        if let Some(menu) = &x.menu {
            x.focus = format!("m-{}", menu.on);
        } else if x.focus.is_empty() && !x.large && !x.view().rows().is_empty() {
            let view = x.view();
            x.focus = format!("r-{}-{}-{}", x.front, view.active, view.cursor);
        }
        let template = page::template(x, common, now());
        let scrolled = std::mem::take(&mut x.scrolled);
        let to: Vec<_> = scrolled
            .iter()
            .map(|id| (id.clone(), x.scroll(id)))
            .collect();
        let name = explorer::title(x.view());
        let url = explorer::address(&x.view().link, &x.view().path);
        let written = self.html.folders.written.as_ref();
        // Where only a field or what has the keys is another, somebody typed or went there, and the page has it already.
        let same = written.is_some_and(|(of, old)| *of == id && *old == template)
            && self
                .html
                .source
                .as_ref()
                .and_then(|s| s.lock().ok())
                .is_some_and(|page| {
                    let field =
                        |id: &&str| !page.has(id) || x.fields.get(id) == Some(&page.field(id));
                    let keys = page.focused_id().as_deref() == Some(&x.focus);
                    FIELDS.iter().all(field) && (keys || !page.has(&x.focus))
                });
        let html = (!same).then(|| page::filled(&template, x));
        if html.is_some_and(|html| !self.write_own(id, &html)) {
            return;
        }
        if let Some(slot) = self.surfaces.tabs.by_id_mut(id) {
            slot.show_folder(name.clone(), url);
        }
        if self.surfaces.page_name.as_deref() != Some(&name) {
            self.surfaces.page_name = Some(name);
            self.update_title();
        }
        if let Some(mut page) = self.html.source.as_ref().and_then(|s| s.lock().ok()) {
            page.scroll_to(&to);
        }
        if !same {
            self.html.folders.written = Some((id, template));
            self.html_redraw();
        }
    }

    /// The places at the side as somebody changed them.
    fn keep_places(&mut self) {
        let Some(common) = self.html.folders.common.as_mut().filter(|c| c.changed) else {
            return;
        };
        common.changed = false;
        if let Err(e) = self.store.save_places(&common.words()) {
            log::warn!("cannot keep the places: {e}");
        }
    }

    /// Reads what the page has now, and gives the explorer in front with what all share.
    fn folder_now(&mut self) -> Option<(&mut Explorer, &mut Common)> {
        let id = self.folder_tab()?;
        let page = self.html.source.clone();
        let common = self.html.folders.common.as_mut()?;
        let x = self.html.folders.tabs.get_mut(&id)?;
        if let Some(page) = page.as_ref().and_then(|s| s.lock().ok())
            && self
                .html
                .folders
                .written
                .as_ref()
                .is_some_and(|(of, _)| *of == id)
        {
            read_page(x, &*page);
        }
        Some((x, common))
    }

    /// What a button of the page asks for. False when the page is no folder's.
    pub(super) fn press_folders(&mut self, press: &str) -> bool {
        let Some((x, common)) = self.folder_now() else {
            return false;
        };
        let at = [x.mouse.last[0], x.mouse.last[1].max(pointer::TOOLS)];
        x.press(press, at, common);
        self.html.folders.acted = true;
        self.sync_folders();
        self.html_redraw();
        true
    }

    /// After a click on a button the keys are the list's again. Who reached the button with a key stays on it.
    pub(super) fn folder_clicked(&mut self) {
        let Some(id) = self.folder_tab() else { return };
        let Some((x, _)) = self.folder_now() else {
            return;
        };
        let stays = FIELDS.contains(&x.focus.as_str());
        if x.ask.is_none() && x.menu.is_none() && !x.large && !stays {
            x.focus.clear();
            self.write_folders(id);
        }
    }

    fn folder_mods(&self) -> Mods {
        Mods {
            ctrl: self.modifiers.control_key(),
            shift: self.modifiers.shift_key(),
            alt: self.modifiers.alt_key(),
        }
    }

    /// The keys that a folder has beside those of every page.
    pub(super) fn folder_key(&mut self, stroke: &Stroke) -> bool {
        if stroke.mods.super_key() || stroke.altgr {
            return false;
        }
        let ms = self.started.elapsed().as_millis() as u64;
        let mods = Mods {
            ctrl: stroke.mods.control_key(),
            shift: stroke.mods.shift_key(),
            alt: stroke.mods.alt_key(),
        };
        let Some((x, common)) = self.folder_now() else {
            return false;
        };
        let held = matches!(
            stroke.logical.as_str(),
            "Enter" | "Escape" | "Delete" | " " | "Space"
        );
        if stroke.repeat && (held || mods.ctrl) {
            return true;
        }
        // A digit by its place, as for the tabs: on some keyboards it needs `Shift`.
        let digit = stroke.code.strip_prefix("Digit").filter(|_| mods.alt);
        let name = digit.unwrap_or(&stroke.logical);
        if !x.key(name, stroke.text.as_deref(), mods, ms, common) {
            return false;
        }
        self.html_key_is_down(stroke);
        self.html.folders.acted = true;
        self.sync_folders();
        self.html_redraw();
        true
    }

    /// The mouse or a finger over a folder. False leaves it to the page.
    pub(super) fn folder_pointer(&mut self, event: &WindowEvent, ms: u64) -> bool {
        if self.folder_tab().is_none() {
            return false;
        }
        let (event, at) = match event {
            WindowEvent::CursorMoved { position, .. } => (Event::Move, (position.x, position.y)),
            WindowEvent::MouseInput { button, state, .. } => {
                let Some(at) = self.widget_pointer.point else {
                    return false;
                };
                let secondary = match button {
                    MouseButton::Left => false,
                    MouseButton::Right => true,
                    // The two at the side of a mouse.
                    MouseButton::Back | MouseButton::Forward if state.is_pressed() => {
                        let back = *button == MouseButton::Back;
                        return self.press_folders(if back { "back" } else { "forward" });
                    }
                    _ => return false,
                };
                match state.is_pressed() {
                    true => (Event::Down { secondary }, at),
                    false => (Event::Up, at),
                }
            }
            WindowEvent::Touch(touch) => {
                let at = (touch.location.x, touch.location.y);
                return self.folder_touch(touch.phase, at, ms);
            }
            _ => return false,
        };
        self.folder_event(event, at, ms)
    }

    fn folder_event(&mut self, event: Event, at: (f64, f64), ms: u64) -> bool {
        let mods = self.folder_mods();
        let ready = self.html_ready();
        let top = self.page_room().0;
        let inside = self.pointer.layout().zone(at.0, at.1) == controls::Zone::Content;
        let begins = matches!(event, Event::Down { .. });
        if begins && (!ready || !inside) {
            return false;
        }
        let Some((point, press, repaint)) = self.html.source.as_ref().and_then(|s| {
            let mut page = s.lock().ok()?;
            let point = page.point(at, top);
            let (press, repaint) = page::control_at(&mut *page, event, point);
            Some((point, press, repaint))
        }) else {
            return false;
        };
        if repaint {
            self.html_redraw();
        }
        let tab = self.tab_under(at);
        let Some((x, common)) = self.folder_now() else {
            return false;
        };
        let press = press.filter(|_| inside);
        // While another program drags, the mouse is not this window's. That is over, whatever was heard of it.
        if x.mouse.drag.as_ref().is_some_and(|drag| drag.outside) {
            x.mouse.drag = None;
        }
        let used = x.pointer(event, point, press.as_deref(), mods, ms, common);
        if let Some(tab) = tab.filter(|_| x.mouse.drag.is_some()) {
            x.aim_at(Some(pointer::Target::Tab(tab)), point, mods, ms);
        }
        if used {
            self.html.folders.acted = true;
            self.sync_folders();
            self.html_redraw();
        }
        if used && matches!(event, Event::Move) {
            self.give_out();
        }
        used
    }

    /// The tab in the row at this point of the window, but not the one in front.
    fn tab_under(&self, at: (f64, f64)) -> Option<u64> {
        let tab = self.widget_pointer.bars.tab_hit(at.0, at.1)?;
        let front = self.surfaces.active_id();
        Some(tab).filter(|id| *id != front && self.html.folders.has(*id))
    }

    /// A finger that is held asks for the menu, and one that is held and then goes drags.
    fn folder_touch(&mut self, phase: TouchPhase, at: (f64, f64), ms: u64) -> bool {
        match phase {
            TouchPhase::Started => {
                self.html.folders.held = Some(([at.0 as f32, at.1 as f32], ms));
                self.html.folders.pans = None;
                false
            }
            TouchPhase::Moved if self.html.folders.pans.is_some() => {
                let [x, y] = self.html.folders.pans.replace([at.0, at.1]).unwrap();
                self.folder_pan((x, y), at);
                true
            }
            TouchPhase::Moved => {
                let Some((x, _)) = self.folder_now() else {
                    return false;
                };
                if x.mouse.drag.is_some() {
                    return self.folder_event(Event::Move, at, ms);
                }
                let Some(([x, y], since)) = self.html.folders.held else {
                    return false;
                };
                let far = (at.0 as f32 - x).hypot(at.1 as f32 - y) > 8.;
                if !far {
                    return false;
                }
                self.html.folders.held = None;
                if ms.saturating_sub(since) < 500 {
                    // The list goes with the finger, and what was under it is not pressed.
                    self.cancel_html_press();
                    self.html.folders.pans = Some([at.0, at.1]);
                    self.folder_pan((f64::from(x), f64::from(y)), at);
                    return true;
                }
                let start = (f64::from(x), f64::from(y));
                self.folder_event(Event::Down { secondary: false }, start, ms)
                    && self.folder_event(Event::Move, at, ms)
            }
            TouchPhase::Ended => {
                let held = self.html.folders.held.take();
                if let Some((x, _)) = self.folder_now()
                    && x.mouse.drag.is_some()
                {
                    return self.folder_event(Event::Up, at, ms);
                }
                if self.html.folders.pans.take().is_some() {
                    return false;
                }
                let long = held.is_some_and(|(_, since)| ms.saturating_sub(since) >= 500);
                long && self.folder_event(Event::Down { secondary: true }, at, ms)
                    && self.folder_event(Event::Up, at, ms)
            }
            TouchPhase::Cancelled => {
                self.html.folders.held = None;
                self.folder_event(Event::Cancel, at, ms)
            }
        }
    }

    /// A finger goes from one point of the window to another, and what is under it goes along.
    fn folder_pan(&mut self, from: (f64, f64), to: (f64, f64)) {
        let top = self.page_room().0;
        let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
        let Some(([x, y], [nx, ny])) = page.map(|p| (p.point(from, top), p.point(to, top))) else {
            return;
        };
        let (dx, dy) = (x - nx, y - ny);
        self.html_wheel_at([x, y], [dx, dy]);
    }

    /// The pointer while something is dragged, as the system shows such a thing.
    pub(super) fn folder_cursor(&self) -> Option<winit::window::CursorIcon> {
        use winit::window::CursorIcon;
        let x = self.html.folders.tabs.get(&self.folder_tab()?)?;
        let drag = x.mouse.drag.as_ref()?;
        Some(match (&drag.over, drag.act) {
            (Some(pointer::Target::Side(_)), _) => CursorIcon::Alias,
            (_, Some(jobs::Act::Copy)) => CursorIcon::Copy,
            (_, Some(_)) => CursorIcon::Move,
            _ if drag.favourite.is_some() => CursorIcon::Grabbing,
            _ => CursorIcon::NoDrop,
        })
    }

    /// Jobs go on whatever tab is in front, and a folder under what is dragged opens after a moment.
    pub(super) fn poll_folders(&mut self, now: u64, deadline: &mut Option<u64>) -> bool {
        let come = self.hear_knocks();
        let Some(id) = self.folder_tab() else {
            return come;
        };
        let come = self.follow_outside(now, deadline) || come;
        let Some((x, common)) = self.folder_now() else {
            return come;
        };
        let heard = x.hear(common);
        let due = x.due();
        let turn = x.tick(now, common);
        let changed = heard || due.is_some_and(|due| due <= now);
        if let Some(due) = x.due() {
            *deadline = Some(deadline.map_or(due, |d| d.min(due)));
        }
        if let Some(to) = turn {
            // What is dragged goes with the mouse to the tab that comes to the front.
            let drag = x.mouse.drag.take();
            x.pointer(Event::Cancel, [0.; 2], None, Mods::default(), now, common);
            if let (Some(drag), Some(other)) = (drag, self.html.folders.tabs.get_mut(&to)) {
                other.take_over(drag, now);
            }
            self.choose(to);
            debug_assert_ne!(to, id);
        } else if heard {
            // The next click is on what is seen, so what has come is on the page before it.
            self.sync_folders();
        }
        come || changed
    }

    /// Does what the folders asked of the window. Whether there was anything.
    pub(super) fn grant_folders(&mut self, host: &tabs::Launchers<'_>) -> bool {
        let wishes = std::mem::take(&mut self.html.folders.wishes);
        let any = !wishes.is_empty();
        for (id, wish) in wishes {
            match wish {
                Wish::Tab(link, path) => {
                    if !self.full() {
                        let address = explorer::address(&link, &path);
                        self.leave_for_new_tab();
                        let new = self.surfaces.tabs.push(&address, label(&link));
                        self.show_folder(new, link, path);
                        self.choose(new);
                    }
                }
                Wish::Address(url) => self.open_address(&url, false, true, host),
                Wish::Again(url) => {
                    // The same tab, as from the page on which one picks a session.
                    if let Some(slot) = self.surfaces.tabs.by_id_mut(id) {
                        slot.pick_again();
                    }
                    self.open_address(&url, false, true, host);
                }
                Wish::Page(path) => self.open_html(path),
                Wish::Program(path) => {
                    if !self.open_file(&path) {
                        self.surfaces.message =
                            Some("The system has nothing that opens it.".into());
                    }
                }
                Wish::Terminal(link, path) => self.folder_terminal(&link, &path, host),
                Wish::Attach(link, path) => self.attach(&link, &path, host),
                Wish::TakeOff(address) => self.take_off(&address),
                Wish::Clipboard(words) => {
                    let words = super::copy::line_endings(&words, cfg!(windows));
                    let done = self.clipboard.set_retrying(words);
                    if let Some(x) = self
                        .html
                        .folders
                        .tabs
                        .get_mut(&id)
                        .filter(|x| x.message.is_none())
                    {
                        let words = if done {
                            "Copied."
                        } else {
                            "The clipboard did not take it."
                        };
                        x.message = Some(words.into());
                    }
                }
            }
        }
        any
    }

    fn folder_terminal(&mut self, link: &Link, path: &[u8], host: &tabs::Launchers<'_>) {
        if link.at.here() {
            let Ok(folder) = local::native(path) else {
                return;
            };
            let folder: PathBuf = folder;
            let text = folder.to_string_lossy();
            let text = text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned();
            let profile = xiu_core::profiles::Profile {
                name: names::plain(source::split(path).map_or(path, |(_, name)| name)),
                folder: text,
                ..Default::default()
            };
            self.open_unkept(&profile, host);
            return;
        }
        let Some(rest) = link.at.address.strip_prefix("sftp://") else {
            return;
        };
        match knock::starts_in(path) {
            Some(there) => self.open_shell_in(&format!("ssh://{rest}"), &there, host),
            None => {
                self.surfaces.message =
                    Some("A terminal cannot start in a folder of this name.".into());
            }
        }
    }
}

/// What somebody typed there and how far it is scrolled.
fn read_page(x: &mut Explorer, page: &dyn crate::page::input::Interactive) {
    for id in FIELDS {
        if page.has(id) {
            x.fields.insert(id, page.field(id));
        }
    }
    let focus = page.focused_id().unwrap_or_default();
    // The row with the cursor has the keys, wherever the cursor is now.
    x.focus = if focus.starts_with("r-") {
        String::new()
    } else {
        focus
    };
    let now: HashMap<_, _> = page.scrolls().into_iter().collect();
    for id in now.keys() {
        x.scrolls.entry(id.clone()).or_default();
    }
    for (id, at) in &mut x.scrolls {
        // What the explorer itself has scrolled is not on the page yet.
        if !x.scrolled.contains(id) {
            *at = now.get(id).copied().unwrap_or_default();
        }
    }
}

#[cfg(test)]
#[path = "files/window_tests.rs"]
mod tests;
