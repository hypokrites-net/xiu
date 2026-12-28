//! A single optional subscription per window. Capture under the preparation
//! lock, publish after presentation, never diff across focus boundaries.
//! [`tree`] is what a provider reads, [`build`] makes it from a frame and
//! [`act`] carries out what is asked of it.
use super::tabs::ROOT;
use super::widget_input::Owner;
use super::{Surfaces, TermExtras, WakeSender, Xiu};
use crate::keyboard_page::Choice;
use crate::tab::access::{Event, Reach, Snapshot, changes};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use xiu_core::controls::Symbol;
use xiu_core::menu::preferences::Stage;
use xiu_core::scene::{Camera, Grid};
use xiu_core::shell::View;
use xiu_core::wake::UserEvent;
use xiu_term::{Term, access::Text};

mod act;
#[cfg(any(target_os = "linux", test))]
mod atspi;
mod build;
#[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
mod common;
#[cfg(feature = "page")]
mod html;
#[cfg_attr(not(windows), allow(dead_code, reason = "for the native adapters"))]
mod passage;
#[cfg(test)]
#[path = "access/tests.rs"]
pub(super) mod surface_tests;
pub(crate) mod tree;
#[cfg(windows)]
mod uia;
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used on Windows, tested everywhere")
)]
mod uia_map;
use build::Frame;
use tree::{Action, Change, Draft, Id, Tree};

/// What a node stands for. The same key keeps its [`Id`] from frame to frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Window,
    Control(Symbol),
    /// The search field of a tab.
    Find(u64),
    Tabs,
    /// A tab, or λ for the console.
    Tab(u64),
    CloseTab(u64),
    /// The text of a tab, of the console or of Root.
    Document(u64),
    #[cfg(feature = "page")]
    Html(u64, Option<u32>),
    /// Text of a page: its first node, and which part of a long one.
    #[cfg(feature = "page")]
    HtmlText(u64, u32, usize),
    /// Root's line.
    Input,
    Address,
    /// What the line of an address can be completed to.
    Suggestions,
    /// A profile, by its number among all of them.
    Suggestion(usize),
    NewTab,
    Notice,
    /// The title of what is in front, in the window's first line.
    Title,
    /// A menu, one of its panels, or a question. Never the same for two questions.
    Panel(Panel),
    Words(Panel),
    Item(Panel, &'static str),
    Page,
    Hint,
    /// The line that is edited in a panel of the preferences, and a row of it.
    Editor(Stage),
    Row(Stage, &'static str),
    /// `‹` of a row, or `›`, which is more.
    Arrow(Stage, &'static str, bool),
    Offer(Choice),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Panel {
    owner: Option<(Owner, u64)>,
    depth: usize,
    at: Option<(u32, u32)>,
}

type Drawn = (Key, Arc<Snapshot>);

#[derive(Default)]
pub(super) struct Access {
    reader: Option<Box<Reader>>,
    link: Option<Link>,
    builds: u64,
    trees: u64,
    /// The last id given. A reader that comes back never meets an old one again.
    last_id: Id,
    #[cfg(windows)]
    teller: Option<uia::Teller>,
    #[cfg(target_os = "linux")]
    teller: Option<atspi::Teller>,
}

#[derive(Default)]
struct Reader {
    prepared: Option<(u64, Text, Option<Reach>)>,
    current: Option<Arc<Snapshot>>,
    /// Text that was not drawn from a terminal.
    drawn: Option<Drawn>,
    events: Vec<Event>,
    bell: Option<u64>,
    ids: HashMap<Key, Id>,
    tree: Option<Arc<Tree>>,
    changes: Vec<Change>,
}

/// A provider's end. It may be used from any thread and outlives the window: then there is no
/// tree, and nothing is taken any more.
#[derive(Clone)]
pub(crate) struct Link(Arc<Shared>);

struct Shared {
    wake: Box<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
}

/// Why an action was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The node or the window is no more, or there is no tree yet.
    Gone,
    /// The node does not do this now.
    NotOffered,
    /// No field holds a value of this length.
    TooLong,
    /// Too many wait.
    Busy,
}

#[derive(Default)]
struct State {
    wanted: bool,
    tree: Option<Arc<Tree>>,
    asked: VecDeque<(Id, Action)>,
}

/// More requests than a person makes while a frame is drawn.
const MAX_ASKED: usize = 64;
/// No field holds more bytes than this.
const MAX_VALUE: usize = 4 * xiu_core::shell::MAX_PASTE_CHARS;

#[allow(dead_code, reason = "subscription API for the native adapters")]
impl Link {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks for a tree with every frame from now on. The first comes with the next one.
    pub fn connect(&self) {
        let was = std::mem::replace(&mut self.state().wanted, true);
        if !was {
            (self.0.wake)();
        }
    }

    pub fn disconnect(&self) {
        *self.state() = State::default();
        (self.0.wake)();
    }

    /// The last published tree. Takes no other lock and waits for no frame.
    pub fn tree(&self) -> Option<Arc<Tree>> {
        self.state().tree.clone()
    }

    /// Hands an action to the event loop, which carries it out if it still can.
    pub fn ask(&self, id: Id, action: Action) -> Result<(), Refused> {
        if matches!(&action, Action::SetValue(text) if text.len() > MAX_VALUE) {
            return Err(Refused::TooLong);
        }
        {
            let mut s = self.state();
            let node = s.tree.as_ref().and_then(|t| t.get(id));
            if !node.ok_or(Refused::Gone)?.allows.has(action.kind()) {
                return Err(Refused::NotOffered);
            }
            if s.asked.len() >= MAX_ASKED {
                return Err(Refused::Busy);
            }
            s.asked.push_back((id, action));
        }
        (self.0.wake)();
        Ok(())
    }

    fn publish(&self, tree: Option<Arc<Tree>>) {
        let mut s = self.state();
        if s.wanted {
            s.tree = tree;
        }
    }
}

#[allow(dead_code, reason = "subscription API for the native adapters")]
impl Access {
    pub(super) fn connect(&mut self) {
        self.reader.get_or_insert_with(Box::default);
    }

    pub(super) fn disconnect(&mut self) {
        self.reader = None;
    }

    /// How often the text of a terminal was read.
    pub(super) fn builds(&self) -> u64 {
        self.builds
    }

    /// How many trees were made.
    pub(super) fn trees(&self) -> u64 {
        self.trees
    }

    pub(super) fn snapshot(&self) -> Option<&Snapshot> {
        self.reader.as_ref()?.current.as_deref()
    }

    pub(super) fn tree(&self) -> Option<&Arc<Tree>> {
        self.reader.as_ref()?.tree.as_ref()
    }

    /// The text events of the last frame.
    pub(super) fn take_events(&mut self) -> Vec<Event> {
        self.reader
            .as_mut()
            .map(|r| std::mem::take(&mut r.events))
            .unwrap_or_default()
    }

    /// What changed in the tree since the last call.
    pub(super) fn take_changes(&mut self) -> Vec<Change> {
        self.reader
            .as_mut()
            .map(|r| std::mem::take(&mut r.changes))
            .unwrap_or_default()
    }
}

impl Access {
    pub(super) fn connected(&self) -> bool {
        self.reader.is_some()
    }

    pub(super) fn retain_focus(&mut self, owner: Option<u64>) {
        let Some(r) = &mut self.reader else { return };
        r.bell = r.bell.filter(|id| Some(*id) == owner);
        r.prepared = None;
        if r.current.as_ref().is_some_and(|s| Some(s.id) != owner) {
            r.current = None;
            r.events.clear();
            r.events.push(Event::FocusChanged(None));
            self.withdraw();
        }
    }

    /// The window lost the keys. No frame need follow, so this does not wait for one.
    pub(super) fn blur(&mut self) {
        self.retain_focus(None);
        if let Some(r) = &mut self.reader {
            r.drawn = None;
            self.withdraw();
            #[cfg(target_os = "linux")]
            self.tell();
        }
    }

    /// Takes the text and the focus out of the published tree.
    fn withdraw(&mut self) {
        if let Some(r) = &mut self.reader
            && let Some(old) = r.tree.take()
        {
            self.set_tree(old.withdrawn(), Some(old));
        }
    }

    fn set_tree(&mut self, tree: Tree, old: Option<Arc<Tree>>) {
        let Some(r) = &mut self.reader else { return };
        match old {
            Some(old) => {
                if tree.input_selection_changed(&old) {
                    r.events.clear();
                }
                tree::changes(&old, &tree, &mut r.changes);
            }
            None => r.changes = vec![Change::Focus(tree.focus)],
        }
        let tree = Arc::new(tree);
        if let Some(link) = &self.link {
            link.publish(Some(tree.clone()));
        }
        r.tree = Some(tree);
    }

    /// `lives` says which keys keep their id though this frame did not show them.
    fn publish(&mut self, draft: Draft, lives: impl Fn(Key) -> bool) {
        let Some(r) = &mut self.reader else { return };
        let mut ids = HashMap::new();
        let tree = draft.build(|key| {
            let id = r.ids.remove(&key).unwrap_or_else(|| {
                self.last_id += 1;
                self.last_id
            });
            ids.insert(key, id);
            id
        });
        ids.extend(r.ids.drain().filter(|(key, _)| lives(*key)));
        r.ids = ids;
        let old = r.tree.take();
        self.set_tree(tree, old);
    }

    fn text(&self, key: Key) -> Option<Arc<Snapshot>> {
        let r = self.reader.as_ref()?;
        let drawn = r.drawn.as_ref().filter(|(k, _)| *k == key);
        let current = || r.current.as_ref().filter(|s| key == Key::Document(s.id));
        drawn.map(|(_, s)| s).or_else(current).cloned()
    }

    /// Tells a provider's readers what this frame changed.
    #[cfg(any(windows, target_os = "linux"))]
    fn tell(&mut self) {
        let Some(tree) = self.tree().cloned() else {
            return;
        };
        if let Some(teller) = &mut self.teller {
            let Some(r) = &mut self.reader else { return };
            let changes = std::mem::take(&mut r.changes);
            let events = std::mem::take(&mut r.events);
            #[cfg(windows)]
            teller.tell(tree, &changes, &events);
            #[cfg(target_os = "linux")]
            teller.tell(tree, changes, events);
        }
    }

    /// Before the window goes: no provider is answered any more.
    pub(super) fn leave(&mut self) {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.teller = None;
        }
        self.reader = None;
        if let Some(link) = self.link.take() {
            *link.state() = State::default();
        }
    }

    /// What the last frame's node `id` stands for, if `action` could be asked of it.
    fn asked(&self, id: Id, action: &Action) -> Option<Key> {
        let (key, node) = self.tree()?.key(id)?;
        node.allows.has(action.kind()).then_some(key)
    }

    /// Follows what the provider's end asked for.
    fn wake(&mut self) -> VecDeque<(Id, Action)> {
        let Some(link) = self.link.clone() else {
            return VecDeque::new();
        };
        let (wanted, asked) = {
            let mut s = link.state();
            (s.wanted, std::mem::take(&mut s.asked))
        };
        if wanted {
            self.connect();
        } else {
            self.disconnect();
        }
        asked
    }

    pub(super) fn bell(&mut self, id: u64) {
        if let Some(r) = &mut self.reader {
            r.bell = Some(id);
        }
    }

    pub(super) fn prepare(&mut self, id: u64, term: &Term, extras: &TermExtras<'_>) {
        if extras.focused
            && let Some(r) = &mut self.reader
        {
            self.builds += 1;
            let top = extras.first_line(term);
            r.prepared = Some((id, term.accessible(top), Reach::of(term, top)));
        }
    }

    /// The text of a frame without a terminal, or none.
    fn draw(&mut self, drawn: Option<Drawn>) {
        let Some(r) = &mut self.reader else { return };
        let old = std::mem::replace(&mut r.drawn, drawn);
        let Some((key, new)) = &r.drawn else { return };
        r.events.clear();
        match old.filter(|(k, _)| k == key) {
            Some((_, old)) => changes(&old.content, &new.content, &mut r.events),
            None => r.events.push(Event::FocusChanged(Some(new.id))),
        }
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Surfaces {
    pub(super) fn publish_access(&mut self, presented: Option<(Camera, Grid)>) {
        let Some(r) = &mut self.access.reader else {
            return;
        };
        let (Some((id, content, reach)), Some((camera, grid))) = (r.prepared.take(), presented)
        else {
            return;
        };
        let Some(slot) = self.tabs.current().filter(|s| s.id == id) else {
            return;
        };
        r.events.clear();
        if let Some(old) = r.current.as_ref().filter(|s| s.id == id) {
            changes(&old.content, &content, &mut r.events);
        } else {
            r.events.push(Event::FocusChanged(Some(id)));
        }
        if r.bell.take() == Some(id) {
            r.events.push(Event::Bell);
        }
        r.current = Some(Arc::new(Snapshot {
            id,
            title: slot.title().into(),
            content,
            reach,
            camera,
            grid,
        }));
    }

    fn panel(&self) -> Panel {
        let menu = self.widget();
        Panel {
            owner: self.widget_ticket(),
            depth: menu.map_or(0, xiu_core::menu::Menu::depth),
            at: menu.and_then(|m| m.at),
        }
    }

    /// A menu that an open pop-up was opened from: the same owner, its own place in the chain.
    fn panel_below(&self, parent: &xiu_core::menu::Menu) -> Panel {
        Panel {
            owner: self.widget_ticket(),
            depth: parent.depth(),
            at: parent.at,
        }
    }

    fn panel_key(&self) -> Key {
        Key::Panel(self.panel())
    }

    fn words_key(&self) -> Key {
        Key::Words(self.panel())
    }

    fn item_key(&self, id: &'static str) -> Key {
        Key::Item(self.panel(), id)
    }

    /// Whether what `key` stands for is still there though no frame shows it.
    fn lives(&self, key: Key) -> bool {
        match key {
            Key::Tab(id) | Key::CloseTab(id) | Key::Document(id) => {
                id == ROOT || self.tabs.slots().any(|s| s.id == id)
            }
            Key::Find(id) => self.has_find(id),
            Key::Window | Key::Control(_) | Key::Tabs | Key::Input | Key::NewTab => true,
            _ => false,
        }
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// The end for a provider of this window. Costs nothing until it connects.
    #[allow(dead_code, reason = "subscription API for the native adapters")]
    pub(super) fn access_link(&mut self) -> Link {
        let events: WakeSender<P> = self.events.clone();
        self.surfaces
            .access
            .link
            .get_or_insert_with(|| {
                Link(Arc::new(Shared {
                    wake: Box::new(move || events.send(UserEvent::Access)),
                    state: Mutex::default(),
                }))
            })
            .clone()
    }

    /// After a frame was presented. `view` is what it showed when that was no terminal.
    pub(super) fn publish_access(&mut self, view: Option<View>, now: u64) {
        if let Some(frame) = self.renderer.as_ref().map(Frame::of) {
            self.publish_frame(view.as_ref(), &frame, now);
        }
    }

    fn publish_frame(&mut self, view: Option<&View>, frame: &Frame, now: u64) {
        if !self.surfaces.access.connected() {
            return;
        }
        let keys = self.access_keys(now);
        self.surfaces.publish_access(frame.panel);
        // The chart of the keyboard lies on the text as a panel: its lines are the page's, at
        // their own place, and the text under it is not told as the page's.
        let drawn = match self.keyboard.page.spoken_sheet(frame.cell) {
            Some((lines, place)) => self.drawn_text(&lines, frame, Some(place)),
            None => view.and_then(|view| self.drawn_text(view, frame, None)),
        };
        self.surfaces.access.draw(drawn);
        self.surfaces.access.trees += 1;
        let draft = self.access_tree(view, frame, keys);
        let mut access = std::mem::take(&mut self.surfaces.access);
        access.publish(draft, |key| self.surfaces.lives(key));
        self.surfaces.access = access;
        #[cfg(any(windows, target_os = "linux"))]
        self.surfaces.access.tell();
    }

    #[cfg(target_os = "linux")]
    pub(super) fn answer_atspi(&mut self, window: &Arc<winit::window::Window>) {
        let link = self.access_link();
        let x11 = self.backend == xiu_core::linux::Backend::X11;
        self.surfaces.access.teller =
            atspi::Teller::start(link, x11.then(|| Arc::downgrade(window)));
    }

    /// Lets UI Automation ask this window. Nothing is built before it does.
    #[cfg(windows)]
    pub(super) fn answer_uia(&mut self, window: &Arc<winit::window::Window>) {
        let link = self.access_link();
        self.surfaces.access.teller = uia::Teller::hook(window, link);
        if self.surfaces.access.teller.is_none() {
            log::warn!("accessibility: window hook unavailable");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        tab::tests::Harness,
        window::{
            Xiu,
            tests::{recv, ui},
        },
    };
    use winit::event::Ime;
    use xiu_core::{
        grid::{CellSize, Margins},
        scene::Pose,
    };
    use xiu_pty::lifecycle::Kind;
    use xiu_term::select::{Point, SelKind};

    fn present(x: &mut Xiu<()>) {
        let s = &mut x.surfaces;
        s.frame(true, x.focused, 0, &mut (), |_, _, _, _| (), |_, _, _| ());
        let camera = Camera::new((900, 600), Pose::FLAT).unwrap();
        let grid = Grid {
            cell: CellSize {
                width: 8,
                height: 16,
            },
            margins: Margins::even(0),
            cols: 80,
            rows: 24,
        };
        s.publish_access(Some((camera, grid)));
    }

    #[test]
    fn only_the_presented_owner_has_a_model() {
        let a = Harness::new(Kind::Linux);
        let b = Harness::numbered(2, Kind::Linux);
        let mut x = ui(a.tab);
        x.surfaces.tabs.push("shell://", "Shell");
        x.surfaces.attach(b.tab);
        x.select_id(1);
        a.output.send(b"\x1b]2;Demo\x07one".to_vec()).unwrap();
        recv(&a.wakes);
        x.tab_wake(1);
        present(&mut x);
        assert_eq!(x.surfaces.access.builds(), 0);
        x.surfaces.access.connect();
        present(&mut x);
        let r = &mut x.surfaces.access;
        assert_eq!(r.builds(), 1);
        let view = r.snapshot().unwrap();
        assert_eq!(view.title, "Demo");
        assert_eq!(Snapshot::ROLE, "terminal");
        assert!(view.content.text.starts_with("one\n"));
        assert!(matches!(
            &r.take_events()[..],
            [Event::FocusChanged(Some(1))]
        ));

        b.output.send(b"two\x07".to_vec()).unwrap();
        recv(&b.wakes);
        x.tab_wake(2);
        present(&mut x);
        assert!(x.surfaces.access.take_events().is_empty());
        assert!(
            !x.surfaces
                .access
                .snapshot()
                .unwrap()
                .content
                .text
                .contains("two")
        );
        x.select_id(2);
        assert!(x.surfaces.access.snapshot().is_none());
        present(&mut x);
        assert!(matches!(
            &x.surfaces.access.take_events()[..],
            [Event::FocusChanged(Some(2))]
        ));
        assert!(
            x.surfaces
                .access
                .snapshot()
                .unwrap()
                .content
                .text
                .starts_with("two\n")
        );
        x.focus_lost();
        present(&mut x);
        assert!(x.surfaces.access.snapshot().is_none());
        assert!(matches!(
            &x.surfaces.access.take_events()[..],
            [Event::FocusChanged(None)]
        ));
        assert_eq!(x.surfaces.access.builds(), 3);
        x.surfaces.access.disconnect();
        x.focused = true;
        present(&mut x);
        assert_eq!(x.surfaces.access.builds(), 3);
        assert!(x.surfaces.access.snapshot().is_none());
    }

    #[test]
    fn a_missed_or_held_frame_cannot_publish_text() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.surfaces.access.connect();
        present(&mut x);
        x.surfaces.access.take_events();
        let s = &mut x.surfaces;
        s.tabs
            .as_ref()
            .unwrap()
            .state
            .with(|state| state.term.advance(b"late"));
        s.frame(true, true, 0, &mut (), |_, _, _, _| (), |_, _, _| ());
        s.publish_access(None);
        assert!(s.access.snapshot().unwrap().content.text.trim().is_empty());
        s.tabs
            .as_ref()
            .unwrap()
            .state
            .with(|state| state.term.advance(b"\x1b[?2026h"));
        let builds = s.access.builds();
        present(&mut x);
        assert_eq!(x.surfaces.access.builds(), builds);
        assert!(x.surfaces.access.take_events().is_empty());
        x.select_id(ROOT);
        present(&mut x);
        assert!(x.surfaces.access.snapshot().is_none());
        assert_eq!(x.surfaces.access.builds(), builds);
    }

    #[test]
    fn frame_events_use_only_echoed_output() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.surfaces.access.connect();
        present(&mut x);
        x.surfaces.access.take_events();
        x.ime_event(Ime::Commit("answer".into()));
        assert_eq!(recv(&h.writes), b"answer");
        present(&mut x);
        assert!(
            x.surfaces
                .access
                .snapshot()
                .unwrap()
                .content
                .text
                .trim()
                .is_empty()
        );
        assert!(x.surfaces.access.take_events().is_empty());

        for bytes in ["界", "ab\x07\x07", "\x1b[8mhidden\x1b[0m"] {
            h.output.send(bytes.as_bytes().to_vec()).unwrap();
            recv(&h.wakes);
            x.tab_wake(1);
        }
        x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
            s.term
                .select_start(Point { line: 0, col: 0 }, SelKind::Chars)
        });
        present(&mut x);
        assert!(matches!(&x.surfaces.access.take_events()[..],
            [Event::TextInserted{at:0,text},Event::CaretMoved,Event::SelectionChanged,Event::Bell] if text=="界ab"));
        h.output.send(b"\r\x1b[2C\x1b[K".to_vec()).unwrap();
        recv(&h.wakes);
        x.tab_wake(1);
        present(&mut x);
        assert!(matches!(
            &x.surfaces.access.take_events()[..],
            [
                Event::TextRemoved { at: 1, count: 2 },
                Event::CaretMoved,
                Event::SelectionChanged
            ]
        ));
    }
}
