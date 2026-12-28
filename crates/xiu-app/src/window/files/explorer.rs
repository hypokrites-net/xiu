//! What somebody does in a folder tab. A place is asked beside the window, so a slow one holds nothing up; what it
//! says comes back through [`Explorer::hear`]. What is to happen outside the tab goes to the window as a [`Wish`].
use super::jobs::{Act, Answer, End, Job, Order};
use super::names::{ending, plain, refused, sort};
use super::places::Place;
use super::source::*;
use super::view::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub(crate) type Poke = Arc<dyn Fn() + Send + Sync>;

/// A larger text is not shown in the tab, and from a server neither is a larger picture.
const TEXT: u64 = 1 << 20;
const PICTURE: u64 = 32 << 20;
const FAR_PICTURE: u64 = 8 << 20;
/// A search ends after so many finds or folders.
const FINDS: usize = 10_000;
const FOLDERS: usize = 200_000;
/// What is typed for a name counts as one word until so long nothing is typed.
const WORD_MS: u64 = 1000;
/// So long after an answer the next question of the same job takes none: a second click was for the one before.
const TWICE: Duration = Duration::from_millis(500);

/// What the window has to do.
#[derive(Clone)]
pub(crate) enum Wish {
    /// A folder in a tab of its own.
    Tab(Link, Vec<u8>),
    /// A page's file of this computer.
    Page(PathBuf),
    /// With the system's own program. Somebody said yes to it.
    Program(PathBuf),
    Terminal(Link, Vec<u8>),
    Clipboard(String),
    /// Another computer, as somebody would type its address.
    Address(String),
    /// The same, in this very tab.
    Again(String),
    /// A folder of another computer as one of this computer.
    Attach(Link, Vec<u8>),
    /// What is held of this address goes.
    TakeOff(String),
}

/// A question or a form over the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    Name(Arc<Item>),
    /// The new name has another ending.
    Ending(Arc<Item>, Vec<u8>),
    /// For good.
    Delete(Vec<Arc<Item>>),
    /// The system opens it.
    Program(Arc<Item>),
    /// It is on another computer and has to come here first.
    Fetch(Arc<Item>),
    Facts(Arc<Item>, Option<(usize, u64, bool)>),
    /// The way as a line to type in.
    Way,
    /// The name and the password for an FTP server.
    Login,
    /// The connection of an SFTP server has ended.
    Again,
    /// New names for many at once.
    Names(Vec<Arc<Item>>),
    /// What to search for beside a name.
    Seek,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Peek {
    Loading,
    Text(String),
    /// As the address of its bytes.
    Picture(String),
    No(String),
}

/// A menu of the page, and where it stands.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Menu {
    pub at: [f32; 2],
    pub items: Vec<(String, String, &'static str)>,
    pub on: usize,
    /// The folder under a secondary click on the path bar, independent of the selection.
    folder: Option<Vec<u8>>,
}

const OPEN_TAB: (&str, &str, &str) = ("open-tab", "Open in a new tab", "");

/// How something that was done is undone.
enum Undo {
    /// Each is there now and was here before.
    Names(Link, Vec<(Vec<u8>, Vec<u8>)>),
    Folder(Link, Vec<u8>),
}

pub(crate) struct Clip {
    pub link: Link,
    pub items: Vec<Vec<u8>>,
    pub act: Act,
}

/// A job in the list of them.
pub(crate) struct Task {
    pub id: u64,
    pub job: Arc<Job>,
    pub title: String,
    told: bool,
    /// When its last question was answered.
    answered: Option<Instant>,
}

/// What all folder tabs of a window share.
#[derive(Default)]
pub(crate) struct Common {
    pub favourites: Vec<Place>,
    pub devices: Vec<Place>,
    pub tasks: Vec<Task>,
    pub clip: Option<Clip>,
    undo: Vec<Undo>,
    /// By the number of the folder, the last one changed last.
    pub(super) manners: Vec<(u64, Manner)>,
    /// Folders in which something was done, in this order.
    touched: Vec<(String, Vec<u8>)>,
    last: u64,
    pub side_hidden: bool,
    pub way_hidden: bool,
    /// Of the columns name, changed, size and kind; 0 is what is left.
    pub widths: [f32; 4],
    /// Those of them that somebody took off.
    pub off: [bool; 4],
    /// The width of a folder where each has a column.
    pub column: f32,
    /// The width of the side list.
    pub side: f32,
    /// No "Today" and "Yesterday".
    pub plain_dates: bool,
    /// The favourites or the look were changed by hand and are to be kept.
    pub changed: bool,
    pub attached: Vec<super::attach::Attached>,
    /// What is known of the chosen thing stands at the right.
    pub info: bool,
    /// Under the name of each icon stands how large it is.
    pub icon_facts: bool,
    /// Where each folder has a column, none says what is known of a file.
    pub no_column_facts: bool,
    /// The strip of the gallery has no names.
    pub bare_strip: bool,
    /// The columns of the rights and of the ending are shown in the list.
    pub more: [bool; 2],
    /// Searches that somebody kept, at the side.
    pub searches: Vec<KeptSearch>,
}

/// A search that is kept: where it begins and what was typed for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeptSearch {
    pub address: String,
    pub path: Vec<u8>,
    pub words: String,
}

/// So many searches are kept, and so long are the words of one.
pub(crate) const SEARCHES: usize = 12;
/// So long a kept search may be with its place and folder, so that all of them have room where they are kept.
const SEARCH_BYTES: usize = 300;
pub(crate) const SEARCH_WORDS: usize = 200;

impl Common {
    pub(crate) fn new(favourites: Vec<Place>) -> Self {
        Self {
            favourites,
            widths: [0., 150., 84., 130.],
            column: super::pointer::COLUMN,
            side: super::pointer::SIDE,
            ..Self::default()
        }
    }

    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    pub(super) fn touch(&mut self, link: &Link, folder: Option<&[u8]>) {
        if let Some(folder) = folder {
            self.touched.push((link.at.address.clone(), folder.into()));
        }
    }

    /// Takes note of what has ended. A job that did all it was to do leaves the list.
    fn settle(&mut self) {
        let mut ended = Vec::new();
        for task in &mut self.tasks {
            let state = task.job.state();
            if state.end.is_some() && !task.told {
                task.told = true;
                ended.push((task.job.clone(), state.made.clone()));
            }
        }
        for (job, made) in ended {
            let order = job.order.lock().unwrap_or_else(|e| e.into_inner());
            for item in &order.items {
                self.touch(&order.from, split(item).map(|(folder, _)| folder));
            }
            if let Some((to, folder)) = &order.to {
                self.touch(to, Some(folder));
                let back: Option<Vec<_>> = made
                    .into_iter()
                    .map(|(now, before)| Some((now, before?)))
                    .collect();
                if let Some(back) = back.filter(|b| !b.is_empty()) {
                    self.undo.push(Undo::Names(to.clone(), back));
                }
            }
        }
        self.tasks.retain(|task| {
            let state = task.job.state();
            !(state.end == Some(End::Done) && state.faults.is_empty())
        });
    }

    pub(crate) fn asks(&self) -> Option<&Task> {
        self.tasks.iter().find(|t| t.job.state().clash.is_some())
    }
}

enum Told {
    Batch(u64, Vec<u8>, u64, Vec<Entry>),
    Listed(u64, Vec<u8>, u64, Done<()>),
    Room(u64, Vec<u8>, Option<u64>),
    Found(u64, u64, Vec<Item>, bool),
    Peek(Vec<u8>, Peek),
    Counted(Vec<u8>, (usize, u64, bool)),
    /// An FTP server let somebody in, or not, and the folder where one is then.
    In(u64, Done<(Link, Vec<u8>)>),
    /// The system has asked who somebody is on a share, and this folder waits for it.
    Signed(u64, Vec<u8>, Done<()>),
    /// Something short was done in this folder, and this is to be chosen there.
    Did(
        Link,
        Vec<Vec<u8>>,
        Option<Vec<u8>>,
        Option<UndoOf>,
        Done<()>,
    ),
}

/// What becomes an [`Undo`] when it has worked.
enum UndoOf {
    Name(Vec<u8>, Vec<u8>),
    Folder(Vec<u8>),
    /// Many names, those that were given before something went wrong, too.
    Names(Vec<(Vec<u8>, Vec<u8>)>),
}

pub(crate) struct Half {
    pub id: u64,
    pub view: View,
}

pub(crate) struct Explorer {
    /// One, or two beside each other.
    pub halves: Vec<Half>,
    pub front: usize,
    pub ask: Option<Ask>,
    /// What is wrong with what was typed for the question.
    pub wrong: Option<String>,
    pub peek: Option<(Arc<Item>, Peek)>,
    /// It is over the page, and not a part of the gallery.
    pub large: bool,
    pub reveals: bool,
    pub menu: Option<Menu>,
    pub wishes: Vec<Wish>,
    pub message: Option<String>,
    pub size: [f32; 2],
    pub light: bool,
    pub contrast: bool,
    pub window_focused: bool,
    /// How far each part is scrolled, by its `id`.
    pub scrolls: HashMap<String, [f32; 2]>,
    /// The parts that the explorer itself has scrolled since the page was drawn.
    pub scrolled: Vec<String>,
    /// What is typed in a field, by its `id`.
    pub fields: HashMap<&'static str, String>,
    pub focus: String,
    /// A server is asked whether it lets somebody in.
    pub knocks: bool,
    pub(super) mouse: super::pointer::Mouse,
    typed: (String, u64),
    seen: usize,
    /// The shares for which the system was asked to sign in, by their computer.
    signed: HashSet<(String, Vec<u8>)>,
    tell: Sender<Told>,
    told: Receiver<Told>,
    poke: Poke,
}

/// The fields of the page.
pub(crate) const FIELDS: [&str; 17] = [
    "filter", "name", "path", "user", "password", "find", "put", "before", "after", "base",
    "words", "kind", "ending", "larger", "smaller", "newer", "older",
];
/// Those of new names for many, and those of a search by conditions.
pub(crate) const NAME_FIELDS: [&str; 5] = ["find", "put", "before", "after", "base"];
pub(crate) const SEEK_FIELDS: [&str; 7] = [
    "words", "kind", "ending", "larger", "smaller", "newer", "older",
];

pub(crate) fn title(view: &View) -> String {
    let there = view.link.at.address.split_once("://");
    match split(&view.path) {
        Some((_, name)) => plain(name),
        // The top of a server has its name.
        None if there.is_some() => plain(there.unwrap_or_default().1.as_bytes()),
        None if view.path.is_empty() => "This computer".into(),
        None => plain(&view.path),
    }
}

/// The way of a folder as a person writes it.
pub(crate) fn address(link: &Link, path: &[u8]) -> String {
    let path = plain(path);
    if link.at.windows() {
        path.replace('/', "\\")
    } else {
        format!("{}{path}", link.at.address)
    }
}

impl Explorer {
    pub(crate) fn new(link: Link, path: Vec<u8>, common: &mut Common, poke: Poke) -> Self {
        let (tell, told) = channel();
        let half = Half {
            id: common.number(),
            view: View::new(link, path),
        };
        let mut new = Self {
            halves: vec![half],
            front: 0,
            ask: None,
            wrong: None,
            peek: None,
            large: false,
            reveals: false,
            menu: None,
            wishes: Vec::new(),
            message: None,
            size: [960., 540.],
            light: false,
            contrast: false,
            window_focused: true,
            scrolls: HashMap::new(),
            scrolled: Vec::new(),
            fields: HashMap::new(),
            focus: String::new(),
            knocks: false,
            mouse: Default::default(),
            typed: Default::default(),
            seen: common.touched.len(),
            signed: HashSet::new(),
            tell,
            told,
            poke,
        };
        // Without an answer to the question for a name there is no connection yet.
        if new.view().link.open() {
            new.arrive(0, common);
        } else {
            new.ask(Ask::Login);
        }
        new
    }

    /// Goes to an FTP server with the name and the password that were typed. The password is forgotten at once.
    fn log_in(&mut self) {
        use xiu_core::session_url::{Launch, resolve};
        let password = self.fields.insert("password", String::new());
        let password = password.unwrap_or_default();
        let user = self.fields.get("user").cloned().unwrap_or_default();
        let user = user.trim().to_owned();
        let Half { id, view } = &self.halves[self.front];
        let (id, path) = (*id, view.path.clone());
        let Ok(Launch::Ftp { host, port, .. }) = resolve(&view.link.at.address) else {
            return;
        };
        if user.is_empty() {
            self.wrong = Some("Type a name. Many servers take anonymous.".into());
            self.focus = "user".into();
            return;
        }
        let anonymous = user == ANONYMOUS;
        let address = ftp_address((!anonymous).then_some(&user), &host, port);
        // It stands in the address of the tab, so a password typed there, too, must not.
        if resolve(&address).is_err() {
            self.wrong = Some("This cannot be a name. The password has its own field.".into());
            self.focus = "user".into();
            return;
        }
        if std::mem::replace(&mut self.knocks, true) {
            return;
        }
        self.wrong = None;
        self.beside(move |tell| {
            let word = match password.is_empty() && anonymous {
                true => "anonymous@",
                false => &password,
            };
            let open = || {
                let mut ftp = super::ftp::Ftp::connect(&host, port)?;
                ftp.login(&user, word)?;
                let path = match path.is_empty() {
                    true => ftp.first()?,
                    false => path,
                };
                Ok((Link::new(Box::new(ftp), &address), path))
            };
            tell(Told::In(id, open()));
        });
    }

    /// A share did not let this account in. The system asks who somebody is, in its own window and once for each
    /// share in a tab: nothing of it is typed into this page or comes here.
    fn sign_in(&mut self, id: u64, folder: Vec<u8>) {
        let Some(view) = self.view_of(id).filter(|view| view.link.at.share()) else {
            return;
        };
        let link = view.link.clone();
        let share: Vec<u8> = folder
            .iter()
            .copied()
            .skip(1)
            .take_while(|b| *b != b'/')
            .collect();
        if !self
            .signed
            .insert((link.at.address.clone(), share.to_ascii_lowercase()))
        {
            return;
        }
        self.beside(move |tell| {
            // The place is free again before the window is answered, which can take as long as a person likes.
            let signer = link.lock().signer(&folder);
            let done = signer.and_then(|sign| sign());
            tell(Told::Signed(id, folder, done));
        });
    }

    /// A connection that has gone is asked for again. What goes on in the list of jobs can go on with the new one.
    fn lost(&mut self, words: &str) {
        if self.ask.is_some() || self.view().link.at.here() {
            return;
        }
        let again = match self.view().link.at.not_secret() {
            true => Ask::Login,
            false => Ask::Again,
        };
        self.ask(again);
        self.wrong = Some(words.into());
    }

    pub(crate) fn view(&self) -> &View {
        &self.halves[self.front].view
    }

    /// The selection remains visible while the keys are in another pane or control.
    pub(super) fn pane_focused(&self, half: usize) -> bool {
        half == self.front
            && self.window_focused
            && (self.focus.is_empty() || self.focus.starts_with("r-"))
            && !self.large
            && self.menu.is_none()
            && self.ask.is_none()
    }

    pub(crate) fn view_mut(&mut self) -> &mut View {
        &mut self.halves[self.front].view
    }

    pub(crate) fn other(&self) -> Option<&View> {
        let other = self.halves.get(1 - self.front.min(1));
        other.filter(|_| self.halves.len() == 2).map(|h| &h.view)
    }

    /// Does `work` beside the window.
    fn beside(&mut self, work: impl FnOnce(&dyn Fn(Told) -> bool) + Send + 'static) {
        let (tell, poke) = (self.tell.clone(), self.poke.clone());
        let thread = std::thread::Builder::new().name("folder".into());
        let done = thread.spawn(move || {
            work(&|told| {
                let there = tell.send(told).is_ok();
                poke();
                there
            });
        });
        if done.is_err() {
            self.message = Some("It could not be started.".into());
        }
    }

    /// A half shows a folder for the first time.
    fn arrive(&mut self, half: usize, common: &mut Common) {
        self.forget_letters();
        let Half { id, view } = &mut self.halves[half];
        let (id, link, path) = (*id, view.link.clone(), view.path.clone());
        let known = common.manner_of(&link.at.address, &path);
        view.how = known.unwrap_or(Manner {
            look: view.how.look,
            ..Manner::default()
        });
        self.unscroll();
        self.fields.insert("filter", String::new());
        self.list(half, path.clone(), common);
        self.beside(move |tell| {
            let room = link.lock().room(&path);
            tell(Told::Room(id, path, room));
        });
    }

    /// Everything but the side list is seen from its start again.
    fn unscroll(&mut self) {
        for (id, at) in &mut self.scrolls {
            if id != "side" {
                *at = [0.; 2];
                self.scrolled.push(id.clone());
            }
        }
    }

    /// Looks at what is in `folder`.
    pub(super) fn list(&mut self, half: usize, folder: Vec<u8>, common: &mut Common) {
        let stamp = common.number();
        let Half { id, view } = &mut self.halves[half];
        view.begin(&folder, stamp);
        let (id, link) = (*id, view.link.clone());
        self.beside(move |tell| {
            let mut count = 0;
            let end = link.lock().list(&folder, &mut |batch| {
                count += batch.len();
                tell(Told::Batch(id, folder.clone(), stamp, batch)) && count < super::jobs::MOST
            });
            tell(Told::Listed(id, folder, stamp, end));
        });
    }

    fn view_of(&mut self, id: u64) -> Option<&mut View> {
        let half = self.halves.iter_mut().find(|half| half.id == id);
        half.map(|half| &mut half.view)
    }

    /// Takes in what was told since the last call. Whether anything was.
    pub(crate) fn hear(&mut self, common: &mut Common) -> bool {
        common.settle();
        let mut changed = Vec::new();
        while let Ok(told) = self.told.try_recv() {
            match told {
                Told::Batch(id, folder, stamp, entries) => {
                    if let Some(view) = self.view_of(id) {
                        // A file named explicitly must be visible to be picked.
                        // Use the spelling from the directory on Windows.
                        if view.link.at.here()
                            && let Some((above, name)) = view.awaited.as_deref().and_then(split)
                            && above == folder
                            && let Some(entry) = entries.iter().find(|e| {
                                e.name == name
                                    || (view.link.at.windows() && e.name.eq_ignore_ascii_case(name))
                            })
                        {
                            view.hidden |= entry.hidden;
                            view.awaited = Some(inside(&folder, &entry.name));
                        }
                        view.add(&folder, stamp, entries);
                        changed.push(id);
                    }
                }
                Told::Listed(id, folder, stamp, end) => {
                    let gone = match &end {
                        Err(fault) if fault.why == Why::Lost => Some(fault.words.clone()),
                        _ => None,
                    };
                    let unknown =
                        matches!(&end, Err(fault) if matches!(fault.why, Why::Login | Why::Denied));
                    if let Some(view) = self.view_of(id) {
                        view.end(&folder, stamp, end);
                        changed.push(id);
                    }
                    let front = self.halves[self.front].id == id;
                    if let Some(words) = gone.filter(|_| front) {
                        self.lost(&words);
                    }
                    if unknown {
                        self.sign_in(id, folder);
                    }
                }
                Told::Signed(id, folder, done) => {
                    let half = self.halves.iter().position(|half| half.id == id);
                    // Whoever said no in the system's window has the folder's own words for it.
                    if let (Ok(()), Some(half)) = (done, half)
                        && self.halves[half].view.knows(&folder)
                    {
                        self.list(half, folder, common);
                    }
                }
                Told::In(id, _) if self.view_of(id).is_none() => {}
                Told::In(id, result) => {
                    self.knocks = false;
                    match result {
                        Ok((link, path)) => {
                            self.ask = None;
                            self.wrong = None;
                            self.focus.clear();
                            let half = self.halves.iter().position(|half| half.id == id);
                            if let Some(half) = half {
                                let new = Half {
                                    id: common.number(),
                                    view: View::new(link, path),
                                };
                                self.halves[half] = new;
                                self.arrive(half, common);
                            }
                        }
                        Err(fault) => {
                            self.focus = "password".into();
                            self.wrong = Some(fault.words);
                        }
                    }
                }
                Told::Room(id, path, room) => {
                    if let Some(view) = self.view_of(id).filter(|v| v.path == path) {
                        view.room = room;
                    }
                }
                Told::Found(id, stamp, items, end) => {
                    if let Some(view) = self.view_of(id) {
                        view.found(stamp, items, end);
                        changed.push(id);
                    }
                }
                Told::Peek(path, peek) => {
                    if let Some((item, shown)) = &mut self.peek
                        && item.path == path
                    {
                        *shown = peek;
                    }
                }
                Told::Counted(path, count) => {
                    if let Some(Ask::Facts(item, counted)) = &mut self.ask
                        && item.path == path
                    {
                        *counted = Some(count);
                    }
                }
                Told::Did(link, folders, choose, undo, result) => match result {
                    Ok(()) => {
                        for folder in &folders {
                            common.touch(&link, Some(folder));
                        }
                        if let Some(UndoOf::Names(names)) = &undo {
                            self.message = Some(format!(
                                "{} have new names. Ctrl+Z gives the old ones back.",
                                names.len()
                            ));
                        }
                        common.undo.extend(undo.map(|undo| match undo {
                            UndoOf::Name(now, before) => {
                                Undo::Names(link.clone(), vec![(now, before)])
                            }
                            UndoOf::Folder(path) => Undo::Folder(link.clone(), path),
                            UndoOf::Names(names) => Undo::Names(link.clone(), names),
                        }));
                        let view = self.view_mut();
                        if view.link.same_place(&link) && choose.is_some() {
                            view.awaited = choose;
                        }
                    }
                    Err(fault) => {
                        // Of many names some were given before it went wrong: they are seen, and can be undone.
                        if let Some(UndoOf::Names(names)) = undo
                            && !names.is_empty()
                        {
                            for folder in &folders {
                                common.touch(&link, Some(folder));
                            }
                            self.message = Some(format!(
                                "{} After {} new names it ended. Ctrl+Z gives the old ones back.",
                                fault.words,
                                names.len()
                            ));
                            common.undo.push(Undo::Names(link, names));
                        } else {
                            self.message = Some(fault.words);
                        }
                    }
                },
            }
        }
        for at in self.seen..common.touched.len() {
            let (address, folder) = common.touched[at].clone();
            for half in 0..self.halves.len() {
                let view = &self.halves[half].view;
                // Several things done in one folder are looked at once.
                let again = common.touched[at + 1..]
                    .iter()
                    .any(|(a, f)| (a, f) == (&address, &folder));
                if view.link.at.address == address && view.knows(&folder) && !again {
                    self.list(half, folder.clone(), common);
                }
            }
        }
        self.seen = common.touched.len();
        let heard = !changed.is_empty();
        for (at, half) in self.halves.iter_mut().enumerate() {
            if changed.contains(&half.id) {
                let waiting = half.view.awaited.is_some();
                half.view.arrange();
                if at == self.front && waiting && half.view.awaited.is_none() {
                    self.reveals = true;
                }
            }
        }
        heard
    }

    /// What stands in the field for a name filters at once.
    pub(crate) fn follow_filter(&mut self) {
        let words = self.fields.get("filter").cloned().unwrap_or_default();
        let view = self.view_mut();
        if view.filter != words {
            view.filter = words;
            view.search = None;
            view.arrange();
            self.scroll_top();
        }
    }

    fn scroll_top(&mut self) {
        let front = self.front;
        for id in [format!("v{front}"), format!("c{front}-0")] {
            if self.scrolls.remove(&id).is_some() {
                self.scrolls.insert(id.clone(), [0.; 2]);
                self.scrolled.push(id);
            }
        }
    }

    pub(crate) fn go(&mut self, path: Vec<u8>, common: &mut Common) {
        let front = self.front;
        self.halves[front].view.go(path);
        self.arrive(front, common);
    }

    /// Another place altogether.
    pub(crate) fn go_to(&mut self, link: &Link, path: Vec<u8>, common: &mut Common) {
        if self.view().link.same_place(link) {
            self.go(path, common);
        } else {
            let front = self.front;
            self.halves[front] = Half {
                id: common.number(),
                view: View::new(link.clone(), path),
            };
            self.arrive(front, common);
        }
    }

    fn keep_manner(&mut self, common: &mut Common, change: impl FnOnce(&mut Manner)) {
        let view = self.view_mut();
        change(&mut view.how);
        common.keep_manner(&view.link.at.address, &view.path, view.how);
        view.arrange();
        self.reveal();
    }

    /// Opens what a double click or the keys are on.
    pub(crate) fn open(&mut self, item: &Arc<Item>, tab: bool, common: &mut Common) {
        use super::names::Sort;
        let link = self.view().link.clone();
        match sort(&item.entry) {
            // Where a link leads is a place like any other. It is only looked at.
            Sort::Folder | Sort::Link if tab => {
                self.wishes.push(Wish::Tab(link, item.path.clone()));
            }
            Sort::Folder | Sort::Link => self.go(item.path.clone(), common),
            Sort::Other => self.message = Some("It is no file.".into()),
            Sort::Page if link.at.here() => match super::local::native(&item.path) {
                Ok(path) => self.wishes.push(Wish::Page(short(path))),
                Err(fault) => self.message = Some(fault.words),
            },
            // On a server a page is a text: its other parts are not here.
            Sort::Text | Sort::Page if item.entry.size.is_some_and(|size| size <= TEXT) => {
                self.large(item);
            }
            Sort::Picture => self.large(item),
            _ if link.at.here() => self.ask(Ask::Program(item.clone())),
            _ => self.ask(Ask::Fetch(item.clone())),
        }
    }

    pub(super) fn ask(&mut self, ask: Ask) {
        self.menu = None;
        self.wrong = None;
        self.focus = match &ask {
            Ask::Name(item) => {
                let name = String::from_utf8_lossy(&item.entry.name).into_owned();
                self.fields.insert("name", name);
                "name".into()
            }
            Ask::Way => {
                let view = self.view();
                let way = address(&view.link, &view.path);
                self.fields.insert("path", way);
                "path".into()
            }
            Ask::Login => {
                use xiu_core::session_url::{Launch, resolve};
                let user = match resolve(&self.view().link.at.address) {
                    Ok(Launch::Ftp { user, .. }) => user,
                    _ => None,
                };
                let known = user.is_some();
                let user = user.unwrap_or(ANONYMOUS.into());
                self.fields.insert("user", user);
                self.fields.insert("password", String::new());
                if known { "password" } else { "user" }.into()
            }
            Ask::Names(_) => {
                for id in NAME_FIELDS {
                    self.fields.insert(id, String::new());
                }
                "find".into()
            }
            Ask::Seek => {
                for id in SEEK_FIELDS {
                    self.fields.insert(id, String::new());
                }
                // What is typed already is where one begins.
                // With the conditions that are typed there, which the search reads in this field as well.
                let typed = self.fields.get("filter").cloned().unwrap_or_default();
                self.fields.insert("words", typed.trim().to_owned());
                "words".into()
            }
            // The answer that changes nothing has the keys.
            _ => "no".into(),
        };
        self.ask = Some(ask);
    }

    /// Over the whole page.
    fn large(&mut self, item: &Arc<Item>) {
        self.large = true;
        self.look(item);
    }

    pub(super) fn look_at_cursor(&mut self) {
        if let Some(item) = self.view().at_cursor().cloned() {
            self.look(&item);
        }
    }

    /// The page scrolls to the row with the cursor when it is written next.
    pub(super) fn reveal(&mut self) {
        self.reveals = true;
    }

    /// Fetches what is shown of it. Nothing of it runs.
    pub(crate) fn look(&mut self, item: &Arc<Item>) {
        use super::names::Sort;
        self.menu = None;
        let link = self.view().link.clone();
        let size = item.entry.size.unwrap_or(u64::MAX);
        let kind = sort(&item.entry);
        let most = match kind {
            Sort::Picture if link.at.here() => PICTURE,
            Sort::Picture => FAR_PICTURE,
            _ => TEXT,
        };
        let words = match kind {
            Sort::Picture | Sort::Text | Sort::Page if size > most => {
                Some("It is too large to be shown here.")
            }
            Sort::Picture | Sort::Text | Sort::Page => None,
            _ => Some(""),
        };
        if let Some(words) = words {
            self.peek = Some((item.clone(), Peek::No(words.into())));
            return;
        }
        self.peek = Some((item.clone(), Peek::Loading));
        self.scrolls.insert("look".into(), [0.; 2]);
        self.scrolled.push("look".into());
        let path = item.path.clone();
        let picture = kind == Sort::Picture;
        let end = ending(&item.entry.name);
        self.beside(move |tell| {
            let peek = match whole(&link, &path, most) {
                Err(fault) => Peek::No(fault.words),
                Ok(bytes) if picture => Peek::Picture(super::page::picture(&end, &bytes)),
                Ok(bytes) if bytes.contains(&0) => Peek::No("It is no text.".into()),
                Ok(bytes) => Peek::Text(String::from_utf8_lossy(&bytes).into_owned()),
            };
            tell(Told::Peek(path, peek));
        });
    }

    /// Copies or moves things into a folder, or takes them away.
    pub(crate) fn carry(
        &mut self,
        act: Act,
        from: &Link,
        items: Vec<Vec<u8>>,
        to: Option<(Link, Vec<u8>)>,
        common: &mut Common,
    ) {
        self.carry_shown(act, from, items, HashSet::new(), to, common);
    }

    /// The same after a question that showed `files` as no folders.
    fn carry_shown(
        &mut self,
        act: Act,
        from: &Link,
        items: Vec<Vec<u8>>,
        files: HashSet<Vec<u8>>,
        to: Option<(Link, Vec<u8>)>,
        common: &mut Common,
    ) {
        if items.is_empty() {
            return;
        }
        if to.as_ref().is_some_and(|(_, folder)| folder.is_empty()) {
            self.message = Some("Nothing can be put beside the drives.".into());
            return;
        }
        let what = match items.as_slice() {
            [one] => plain(split(one).map_or(one, |(_, name)| name)),
            many => format!("{} things", many.len()),
        };
        let title = match act {
            Act::Copy => format!("Copying {what}"),
            Act::Move => format!("Moving {what}"),
            Act::Recycle => format!("Moving {what} to the recycle bin"),
            Act::Delete => format!("Deleting {what}"),
            Act::Zip => format!("Packing {what}"),
            Act::Unzip => format!("Unpacking {what}"),
        };
        let order = Order {
            act,
            from: from.clone(),
            items,
            files,
            to,
        };
        let poke = self.poke.clone();
        let job = Job::new(order, move || poke());
        job.start();
        let id = common.number();
        common.tasks.push(Task {
            id,
            job,
            title,
            told: false,
            answered: None,
        });
    }

    /// Somewhere else on the same disk it moves, and to anywhere else it copies.
    pub(crate) fn usual(from: &Link, items: &[Vec<u8>], to: &Link, folder: &[u8]) -> Act {
        let one = from.same_place(to)
            && (!from.at.here()
                || items
                    .iter()
                    .all(|item| super::local::same_disk(item, folder)));
        if one { Act::Move } else { Act::Copy }
    }

    fn rename(&mut self, item: &Arc<Item>, name: Vec<u8>, sure: bool) {
        if name == item.entry.name {
            self.ask = None;
            return;
        }
        let link = self.view().link.clone();
        if let Some(why) = refused(&name, link.at.windows_names()) {
            let why = why.replacen("its", "The", 1).replacen("it ", "It ", 1);
            self.wrong = Some(format!("{why}."));
            return;
        }
        if !sure && !item.folder() && ending(&name) != ending(&item.entry.name) {
            self.ask(Ask::Ending(item.clone(), name));
            return;
        }
        self.ask = None;
        let Some((folder, _)) = split(&item.path) else {
            self.message = Some("A drive keeps its name.".into());
            return;
        };
        let (folder, from) = (folder.to_vec(), item.path.clone());
        let to = join(&folder, &name);
        self.beside(move |tell| {
            let done = link.lock().rename(&from, &to);
            let undo = UndoOf::Name(to.clone(), from);
            tell(Told::Did(link, vec![folder], Some(to), Some(undo), done));
        });
    }

    fn new_folder(&mut self) {
        let view = self.view();
        let (link, folder) = (view.link.clone(), view.path.clone());
        if folder.is_empty() {
            self.message = Some("Nothing can be put beside the drives.".into());
            return;
        }
        self.beside(move |tell| {
            let mut done = Err(Fault::other("There are too many new folders here."));
            let mut path = Vec::new();
            for number in 1..100 {
                let name = match number {
                    1 => b"New folder".to_vec(),
                    n => format!("New folder {n}").into_bytes(),
                };
                path = join(&folder, &name);
                done = link.lock().make_folder(&path);
                // Some servers do not say why, so it is asked.
                let there = match &done {
                    Err(fault) if fault.why == Why::Exists => true,
                    Err(fault) if fault.why != Why::Lost => link.lock().facts(&path).is_ok(),
                    _ => false,
                };
                if !there {
                    break;
                }
            }
            let undo = UndoOf::Folder(path.clone());
            tell(Told::Did(link, vec![folder], Some(path), Some(undo), done));
        });
    }

    fn undo(&mut self, common: &mut Common) {
        let Some(undo) = common.undo.pop() else {
            self.message = Some("There is nothing to undo.".into());
            return;
        };
        self.beside(move |tell| {
            let above = |path: &[u8]| split(path).map(|(folder, _)| folder.to_vec());
            let (link, folders, done) = match undo {
                Undo::Names(link, names) => {
                    let mut folders = Vec::new();
                    let mut done = Ok(());
                    for (now, before) in names.iter().rev() {
                        // It takes the place of nothing that came there meanwhile.
                        done = done.and(link.lock().rename(now, before));
                        folders.extend(above(now).into_iter().chain(above(before)));
                    }
                    folders.dedup();
                    (link, folders, done)
                }
                // Only while nothing is in it.
                Undo::Folder(link, path) => {
                    let done = link.lock().delete(&path, true);
                    (link, above(&path).into_iter().collect(), done)
                }
            };
            tell(Told::Did(link, folders, None, None, done));
        });
    }

    fn delete(&mut self, common: &mut Common) {
        let picked = self.view().picked();
        if picked.is_empty() {
            return;
        }
        let link = self.view().link.clone();
        if link.at.here() {
            let items = picked.iter().map(|item| item.path.clone()).collect();
            self.carry(Act::Recycle, &link, items, None, common);
        } else {
            self.ask(Ask::Delete(picked));
        }
    }

    fn paste(&mut self, moves: bool, common: &mut Common) {
        let to = (self.view().link.clone(), self.view().path.clone());
        let Some(clip) = &common.clip else {
            self.message = Some("Nothing was copied in a folder.".into());
            return;
        };
        let (from, items) = (clip.link.clone(), clip.items.clone());
        let act = if moves { Act::Move } else { clip.act };
        if act == Act::Move {
            common.clip = None;
        }
        self.carry(act, &from, items, Some(to), common);
    }

    /// New names for all that the question was about, one after the other. What has a new name when something goes
    /// wrong keeps it, and one undo gives all the old ones back.
    fn rename_many(&mut self) {
        let Some(Ask::Names(items)) = self.ask.clone() else {
            return;
        };
        let link = self.view().link.clone();
        let windows = link.at.windows_names();
        let pairs = match new_names(&items, &self.fields, windows) {
            Ok(pairs) => pairs,
            Err(why) => {
                self.wrong = Some(why);
                return;
            }
        };
        // What stands in the folder under such a name is not written over, so nothing begins.
        let fold = |path: &[u8]| match windows {
            true => String::from_utf8_lossy(path).to_lowercase().into_bytes(),
            false => path.to_vec(),
        };
        let going: HashSet<Vec<u8>> = pairs.iter().map(|(from, _)| fold(from)).collect();
        let to: HashSet<Vec<u8>> = pairs.iter().map(|(_, to)| fold(to)).collect();
        let rows = self.view().rows().iter().map(|row| fold(&row.item.path));
        if let Some(there) = rows
            .into_iter()
            .find(|p| to.contains(p) && !going.contains(p))
        {
            let name = split(&there).map_or(there.as_slice(), |(_, name)| name);
            self.wrong = Some(format!("{} is there already.", plain(name)));
            return;
        }
        self.ask = None;
        self.wrong = None;
        self.focus.clear();
        self.beside(move |tell| {
            let (mut done, mut folders) = (Vec::new(), Vec::new());
            let mut result = Ok(());
            for (from, to) in pairs {
                result = link.lock().rename(&from, &to);
                if result.is_err() {
                    break;
                }
                folders.extend(split(&to).map(|(folder, _)| folder.to_vec()));
                done.push((to, from));
            }
            folders.dedup();
            let undo = UndoOf::Names(done);
            tell(Told::Did(link, folders, None, Some(undo), result));
        });
    }

    /// What the form of a search says, as words of the search field. They are looked for at once.
    fn seek_typed(&mut self, common: &mut Common) {
        let typed = |id: &str| {
            let words = self.fields.get(id).cloned().unwrap_or_default();
            words.trim().to_owned()
        };
        let small = |id: &str| typed(id).to_lowercase().replace(' ', "");
        let mut words = vec![typed("words")];
        let mut wrong = None;
        let kind = small("kind");
        if !kind.is_empty() {
            if super::seek::KINDS.iter().any(|(name, _)| *name == kind) {
                words.push(format!("kind:{kind}"));
            } else {
                let kinds: Vec<_> = super::seek::KINDS.iter().map(|(name, _)| *name).collect();
                wrong = Some(("kind", format!("A kind is one of: {}.", kinds.join(", "))));
            }
        }
        let ending = small("ending");
        let ending = ending.trim_start_matches('.');
        if !ending.is_empty() {
            words.push(format!("ending:{ending}"));
        }
        for (id, sign) in [("larger", '>'), ("smaller", '<')] {
            let size = small(id);
            if size.is_empty() {
                continue;
            }
            match super::seek::bytes(&size) {
                Some(_) => words.push(format!("size{sign}{size}")),
                None => wrong = Some((id, "A size is written like 500kb, 10mb or 2gb.".into())),
            }
        }
        for (id, sign) in [("newer", '<'), ("older", '>')] {
            let days = small(id);
            if days.is_empty() {
                continue;
            }
            match days.parse::<u32>().ok().filter(|days| *days <= 100_000) {
                Some(days) => words.push(format!("changed{sign}{days}d")),
                None => wrong = Some((id, "Type a number of days, such as 7.".into())),
            }
        }
        let words = words.join(" ").trim().to_owned();
        if let Some((id, why)) = wrong {
            self.wrong = Some(why);
            self.focus = FIELDS
                .iter()
                .find(|f| **f == id)
                .copied()
                .unwrap_or("words")
                .into();
            return;
        }
        if words.is_empty() {
            self.wrong = Some("Type at least one of them.".into());
            return;
        }
        self.ask = None;
        self.wrong = None;
        self.focus.clear();
        self.fields.insert("filter", words.clone());
        self.view_mut().filter = words;
        self.seek(common);
    }

    /// The search that is on now, as it would be kept. None where nothing is searched.
    fn search_now(&self) -> Option<KeptSearch> {
        let view = self.view();
        let words = view.filter.trim();
        (!words.is_empty()).then(|| KeptSearch {
            address: view.link.at.address.clone(),
            path: view.path.clone(),
            words: words.to_owned(),
        })
    }

    fn keep_search(&mut self, common: &mut Common) {
        let Some(search) = self.search_now() else {
            self.message = Some("Type what to search for first.".into());
            self.focus = "filter".into();
            return;
        };
        self.message = Some(
            if common.searches.contains(&search) {
                "This search is kept already."
            } else if search.words.chars().count() > SEARCH_WORDS
                || search.address.len() + search.path.len() + search.words.len() > SEARCH_BYTES
            {
                "The words or the path of the folder are too long to keep."
            } else if common.searches.len() >= SEARCHES {
                "So many searches are kept already. Forget one of them first."
            } else {
                common.searches.push(search);
                common.changed = true;
                "The search is kept at the side, under Searches."
            }
            .into(),
        );
    }

    /// A kept search is done again, where it was done: in this place, or on this computer.
    fn search_again(&mut self, kept: KeptSearch, common: &mut Common) {
        let link = match () {
            _ if kept.address.is_empty() => here(),
            _ if kept.address == self.view().link.at.address => self.view().link.clone(),
            _ => {
                self.message = Some(format!(
                    "This search is of {}. Open that place, then choose it again.",
                    plain(kept.address.as_bytes())
                ));
                return;
            }
        };
        self.go_to(&link, kept.path, common);
        self.fields.insert("filter", kept.words.clone());
        self.view_mut().filter = kept.words;
        self.seek(common);
    }

    /// Packs what is chosen into an archive beside it, or unpacks the archives that are chosen into folders beside
    /// them. It works wherever files can be read and written, and nothing is written over.
    fn pack(&mut self, act: Act, common: &mut Common) {
        let view = self.view();
        let link = view.link.clone();
        let picked = view.picked();
        let mut items: Vec<Vec<u8>> = picked
            .iter()
            .filter(|item| act == Act::Zip || (!item.folder() && ending(&item.entry.name) == "zip"))
            .map(|item| item.path.clone())
            .collect();
        // What lies in a folder that is packed, too, comes with it and not a second time.
        if act == Act::Zip {
            let all: HashSet<Vec<u8>> = items.iter().cloned().collect();
            items.retain(|item| !below(item, &all));
        }
        let Some(first) = items.first() else {
            self.message = Some(match act {
                Act::Zip => "Choose what to pack first.".into(),
                _ => "Choose a zip archive first.".into(),
            });
            return;
        };
        let Some((into, _)) = split(first) else {
            self.message = Some("A whole drive is not packed.".into());
            return;
        };
        let to = Some((link.clone(), into.to_vec()));
        self.carry(act, &link, items, to, common);
    }

    /// Names in this folder and in all below it, and what else was asked of them.
    fn seek(&mut self, common: &mut Common) {
        let words = self.fields.get("filter").cloned().unwrap_or_default();
        let wanted = self.view().wanted(words.trim());
        if wanted.is_empty() {
            return;
        }
        let stamp = common.number();
        let half = &mut self.halves[self.front];
        let (id, link, top) = (half.id, half.view.link.clone(), half.view.path.clone());
        let hidden = half.view.hidden;
        let stop = half.view.seek(stamp);
        half.view.arrange();
        self.beside(move |tell| {
            let mut left = std::collections::VecDeque::from([(top.clone(), 0usize)]);
            let (mut finds, mut folders) = (0, 0);
            while let Some((folder, deep)) = left.pop_front() {
                folders += 1;
                if stop.load(Ordering::Relaxed) || finds >= FINDS || folders > FOLDERS {
                    break;
                }
                let mut found = Vec::new();
                // What cannot be read is passed by.
                let _ = link.lock().list(&folder, &mut |batch| {
                    for entry in batch {
                        if !super::names::is_step(&entry.name) || (entry.hidden && !hidden) {
                            continue;
                        }
                        let path = inside(&folder, &entry.name);
                        if entry.kind == Kind::Folder && deep < 64 && left.len() < FOLDERS {
                            left.push_back((path.clone(), deep + 1));
                        }
                        if wanted.takes(&entry) {
                            let from = top.len() + usize::from(!top.ends_with(b"/"));
                            let way = path.get(from..).map(<[u8]>::to_vec);
                            found.push(Item { path, entry, way });
                        }
                    }
                    !stop.load(Ordering::Relaxed) && finds + found.len() < FINDS
                });
                finds += found.len();
                if !found.is_empty() && !tell(Told::Found(id, stamp, found, false)) {
                    return;
                }
            }
            tell(Told::Found(id, stamp, Vec::new(), true));
        });
    }

    fn facts(&mut self) {
        let Some(item) = self.view().at_cursor().cloned() else {
            return;
        };
        self.ask(Ask::Facts(item.clone(), None));
        if !item.folder() {
            return;
        }
        let link = self.view().link.clone();
        self.beside(move |tell| {
            let mut left = vec![item.path.clone()];
            let (mut things, mut bytes, mut asked) = (0usize, 0u64, 0);
            while let Some(folder) = left.pop().filter(|_| things < FOLDERS && asked < 5000) {
                asked += 1;
                let _ = link.lock().list(&folder, &mut |batch| {
                    for entry in batch {
                        things += 1;
                        bytes = bytes.saturating_add(entry.size.unwrap_or(0));
                        if entry.kind == Kind::Folder && super::names::is_step(&entry.name) {
                            left.push(inside(&folder, &entry.name));
                        }
                    }
                    things < FOLDERS
                });
            }
            let whole = left.is_empty();
            tell(Told::Counted(item.path.clone(), (things, bytes, whole)));
        });
    }

    /// What was typed as a way: a folder of this place.
    fn way_typed(&mut self, common: &mut Common) {
        let words = self.fields.get("path").cloned().unwrap_or_default();
        let words = words.trim().trim_matches('"');
        let view = self.view();
        let path = words.strip_prefix(&view.link.at.address).unwrap_or(words);
        let mut path = match view.link.at.windows() {
            true => path.replace('\\', "/"),
            false => path.to_owned(),
        };
        if path.len() == 2 && path.ends_with(':') {
            path.push('/');
        }
        let whole = match view.link.at.windows() {
            true => path.is_empty() || path.as_bytes().get(1) == Some(&b':'),
            false => path.starts_with('/'),
        };
        if !whole || path.split('/').any(|step| matches!(step, "." | "..")) {
            self.wrong = Some("Type the whole way of a folder.".into());
            return;
        }
        let trimmed = path.trim_end_matches('/');
        let path = match trimmed.is_empty() || trimmed.ends_with(':') {
            true => path.clone(),
            false => trimmed.to_owned(),
        };
        self.ask = None;
        self.go(path.into_bytes(), common);
    }

    /// The menu for what is chosen, or for the folder where nothing is.
    pub(crate) fn open_menu(&mut self, at: [f32; 2], common: &Common) {
        let view = self.view();
        let picked = view.picked();
        let one = picked.len() == 1;
        let here = view.link.at.here();
        let mut items = Vec::new();
        let mut add = |press: &str, words: &str, key| items.push((press.into(), words.into(), key));
        if picked.is_empty() {
            add("new-folder", "New folder", "Ctrl+Shift+N");
            if common.clip.is_some() {
                add("paste", "Paste", "Ctrl+V");
            }
            add("all", "Choose all", "Ctrl+A");
            add("reload", "Look again", "Ctrl+R");
            add("terminal", "Open a terminal here", "");
            add("favourite", "Keep this folder at the side", "");
            if let Some((press, words)) = attaching(&view.link, common) {
                add(press, words, "");
            }
        } else {
            if one {
                add("open", "Open", "Ctrl+O");
                if picked[0].folder() {
                    add(OPEN_TAB.0, OPEN_TAB.1, OPEN_TAB.2);
                }
                add("look", "Look at it", "Space");
                add("rename", "Rename", "Enter");
            } else {
                add("rename", "New names for all of them …", "Enter");
            }
            add("cut", "Cut", "Ctrl+X");
            add("copy", "Copy", "Ctrl+C");
            add("duplicate", "Duplicate", "Ctrl+D");
            add("zip", "Pack into a zip archive", "");
            let packed = |item: &Arc<Item>| !item.folder() && ending(&item.entry.name) == "zip";
            if picked.iter().any(packed) {
                add("unzip", "Unpack beside it", "");
            }
            if here {
                add("delete", "Move to the recycle bin", "Delete");
            } else {
                add("fetch", "Download", "");
                add("delete", "Delete for good", "Delete");
            }
            if one {
                add("facts", "What is known of it", "Alt+Enter");
                if picked[0].folder() {
                    add("favourite", "Keep it at the side", "");
                }
            }
        }
        self.menu = Some(Menu {
            at,
            items,
            on: 0,
            folder: None,
        });
    }

    /// What can be shown in the list beside the names.
    pub(super) fn heads_menu(&mut self, at: [f32; 2]) {
        self.drop_menu(at, &HEADS);
    }

    fn drop_menu(&mut self, at: [f32; 2], items: &[(&'static str, &str, &'static str)]) {
        let items = items
            .iter()
            .map(|(p, w, k)| ((*p).to_owned(), (*w).to_owned(), *k));
        self.menu = Some(Menu {
            at,
            items: items.collect(),
            on: 0,
            folder: None,
        });
    }

    /// Only the commands that apply to a folder itself make sense on the path bar.
    pub(super) fn share_menu(&mut self, at: [f32; 2], folder: Option<Vec<u8>>, common: &Common) {
        let mut items = vec![("copy-way", "Copy the way as text", "")];
        if folder.is_none() {
            items.push(("copy", "Copy", "Ctrl+C"));
            if self.other().is_some() {
                items.push(("across", "Copy into the other half", ""));
            }
            if !self.view().link.at.here() {
                items.push(("fetch", "Download", ""));
            }
        }
        items.push(OPEN_TAB);
        if folder.is_none() {
            let attaching = attaching(&self.view().link, common);
            items.extend(attaching.map(|(press, words)| (press, words, "")));
        }
        self.drop_menu(at, &items);
        if let Some(menu) = &mut self.menu {
            menu.folder = folder;
        }
    }

    /// What a button, a key or a line of a menu asks for. `at` is where the button is, for a menu under it.
    pub(crate) fn press(&mut self, press: &str, at: [f32; 2], common: &mut Common) {
        self.forget_letters();
        let menu = self.menu.take();
        let menu_folder = menu.as_ref().and_then(|m| m.folder.as_deref());
        self.message = None;
        let (what, rest) = press.split_once(':').unwrap_or((press, ""));
        let numbers: Vec<usize> = rest.split(':').map_while(|n| n.parse().ok()).collect();
        let number = |at: usize| numbers.get(at).copied().unwrap_or(usize::MAX);
        match what {
            "back" | "forward" => {
                let view = self.view_mut();
                let went = match what {
                    "back" => view.go_back(),
                    _ => view.go_forward(),
                };
                if went {
                    self.arrive(self.front, common);
                }
            }
            "above" => {
                if let Some(path) = self.view().above() {
                    self.go(path, common);
                }
            }
            "icons" => self.keep_manner(common, |how| how.look = Look::Icons),
            "list" => self.keep_manner(common, |how| how.look = Look::List),
            "columns" => self.keep_manner(common, |how| how.look = Look::Columns),
            "gallery" => self.keep_manner(common, |how| how.look = Look::Gallery),
            "by-name" | "by-time" | "by-size" | "by-kind" | "by-ending" | "by-rights" => {
                let by = match what {
                    "by-name" => By::Name,
                    "by-time" => By::Time,
                    "by-size" => By::Size,
                    "by-ending" => By::Ending,
                    "by-rights" => By::Rights,
                    _ => By::Kind,
                };
                self.keep_manner(common, |how| {
                    how.down = how.by == by && !how.down;
                    how.by = by;
                });
            }
            "folders-first" => {
                self.keep_manner(common, |how| how.folders_first = !how.folders_first);
            }
            "hidden" => {
                let view = self.view_mut();
                view.hidden = !view.hidden;
                view.arrange();
            }
            "way" => {
                common.way_hidden = !common.way_hidden;
                common.changed = true;
                self.reveal();
            }
            "side" => {
                common.side_hidden = !common.side_hidden;
                common.changed = true;
            }
            "head-time" | "head-size" | "head-kind" => {
                let at = match what {
                    "head-time" => 1,
                    "head-size" => 2,
                    _ => 3,
                };
                common.off[at] = !common.off[at];
                common.changed = true;
            }
            "today" => {
                common.plain_dates = !common.plain_dates;
                common.changed = true;
            }
            "head-rights" | "head-ending" => {
                let at = usize::from(what == "head-ending");
                // A column of what no thing here has would be empty, so there is none.
                let told = |row: &Row| row.item.entry.rights.is_some();
                if at == 0 && !common.more[0] && !self.view().rows().iter().any(told) {
                    self.message = Some("This place tells no rights of what is here.".into());
                } else {
                    common.more[at] = !common.more[at];
                    common.changed = true;
                }
            }
            "group-none" | "group-kind" | "group-time" | "group-size" => {
                let group = match what {
                    "group-kind" => Group::Kind,
                    "group-time" => Group::Time,
                    "group-size" => Group::Size,
                    _ => Group::None,
                };
                self.unscroll();
                // Under headings no folder stands open in the list.
                self.view_mut().open.clear();
                self.keep_manner(common, |how| how.group = group);
            }
            "group-menu" => self.drop_menu(
                at,
                &[
                    ("group-none", "No groups", ""),
                    ("group-kind", "Group by kind", ""),
                    ("group-time", "Group by date changed", ""),
                    ("group-size", "Group by size", ""),
                ],
            ),
            "view-menu" => {
                let mut items = vec![("group-menu", "Groups …", "")];
                match self.view().how.look {
                    Look::List => items.extend(HEADS),
                    Look::Icons => items.extend(ICONS),
                    Look::Columns => items.push((
                        "column-facts",
                        "What is known of a file in the last column, or not",
                        "",
                    )),
                    Look::Gallery => {
                        items.push(("strip-names", "Names under the small pictures, or not", ""));
                    }
                }
                items.extend([
                    ("info", "What is known of it at the right, or not", "Ctrl+I"),
                    ("folders-first", "Folders on top, or among the others", ""),
                    ("hidden", "Show or hide hidden files", "Ctrl+H"),
                ]);
                self.drop_menu(at, &items);
            }
            "info" => match self.no_info().filter(|_| !common.info) {
                Some(why) => self.message = Some(why.into()),
                None => {
                    common.info = !common.info;
                    common.changed = true;
                    self.reveal();
                }
            },
            "icon-facts" => {
                common.icon_facts = !common.icon_facts;
                common.changed = true;
                self.reveal();
            }
            "column-facts" => {
                common.no_column_facts = !common.no_column_facts;
                common.changed = true;
            }
            "strip-names" => {
                common.bare_strip = !common.bare_strip;
                common.changed = true;
            }
            "zip" => self.pack(Act::Zip, common),
            "unzip" => self.pack(Act::Unzip, common),
            "ask-seek" => self.ask(Ask::Seek),
            "seek-go" => self.seek_typed(common),
            "keep-search" => self.keep_search(common),
            "forget-search" => {
                let now = self.search_now();
                let at = match rest.is_empty() {
                    true => common.searches.iter().position(|s| Some(s) == now.as_ref()),
                    false => Some(number(0)).filter(|at| *at < common.searches.len()),
                };
                match at {
                    Some(at) => {
                        common.searches.remove(at);
                        common.changed = true;
                        self.message = Some("The search is kept no longer.".into());
                    }
                    None => self.message = Some("This search is not kept.".into()),
                }
            }
            "sea" => {
                if let Some(kept) = common.searches.get(number(0)).cloned() {
                    self.search_again(kept, common);
                }
            }
            "names-go" => self.rename_many(),
            "small" | "middle" | "large" => {
                let big = match what {
                    "small" => 0,
                    "middle" => 1,
                    _ => 2,
                };
                self.unscroll();
                self.keep_manner(common, |how| how.big = big);
            }
            "divide" => {
                if self.halves.len() == 2 {
                    self.halves.remove(1 - self.front);
                    self.front = 0;
                } else {
                    let view = self.view();
                    let mut new = View::new(view.link.clone(), view.path.clone());
                    new.how = view.how;
                    let id = common.number();
                    self.halves.push(Half { id, view: new });
                    self.arrive(1, common);
                }
                self.unscroll();
            }
            "look-menu" => self.drop_menu(
                at,
                &[
                    ("icons", "Icons", "Alt+1"),
                    ("list", "List", "Alt+2"),
                    ("columns", "Columns", "Alt+3"),
                    ("gallery", "Gallery", "Alt+4"),
                ],
            ),
            "sort-menu" => {
                let mut items = vec![
                    ("by-name", "By name", ""),
                    ("by-time", "By date changed", ""),
                    ("by-size", "By size", ""),
                    ("by-kind", "By kind", ""),
                    ("by-ending", "By ending", ""),
                    ("folders-first", "Folders on top, or among the others", ""),
                    ("group-menu", "Groups …", ""),
                    ("view-menu", "Choices for this view …", "Ctrl+J"),
                ];
                match self.view().how.look {
                    Look::List => items.extend(HEADS),
                    Look::Icons => items.extend(ICONS[..3].iter().copied()),
                    Look::Columns | Look::Gallery => {}
                }
                self.drop_menu(at, &items);
            }
            "more-menu" => {
                let mut items = vec![
                    ("new-folder", "New folder", "Ctrl+Shift+N"),
                    ("paste", "Paste", "Ctrl+V"),
                    ("undo", "Undo", "Ctrl+Z"),
                    ("hidden", "Show or hide hidden files", "Ctrl+H"),
                    (
                        "way",
                        if common.way_hidden {
                            "Show path bar"
                        } else {
                            "Hide path bar"
                        },
                        "",
                    ),
                    ("ask-way", "Type a way", "Ctrl+L"),
                    ("divide", "One folder or two", ""),
                    ("side", "Show or hide the side", "F9"),
                    ("reload", "Look again", "Ctrl+R"),
                    ("terminal", "Open a terminal here", ""),
                    ("view-menu", "Choices for this view …", "Ctrl+J"),
                    ("info", "What is known of it at the right, or not", "Ctrl+I"),
                    ("ask-seek", "Search by kind, size or date …", ""),
                ];
                if self.view().link.at.here() {
                    items.push(("seek-home", "Search from the home folder", ""));
                }
                if let Some(search) = self.search_now() {
                    items.push(match common.searches.contains(&search) {
                        true => ("forget-search", "Keep this search no longer", ""),
                        false => ("keep-search", "Keep this search at the side", ""),
                    });
                }
                self.drop_menu(at, &items);
            }
            "share-menu" => self.share_menu(at, None, common),
            "steps-menu" => {
                let parts = steps(self.view());
                let items: Vec<_> = super::pointer::folded_steps(&parts, self.size[0])
                    .map(|n| (format!("step:{}:{n}", self.front), parts[n].0.clone(), ""))
                    .collect();
                if !items.is_empty() {
                    self.menu = Some(Menu {
                        at,
                        items,
                        on: 0,
                        folder: None,
                    });
                }
            }
            "chosen-menu" => self.open_menu(at, common),
            "close-menu" => {}
            "new-folder" => self.new_folder(),
            "undo" => self.undo(common),
            "all" => {
                let view = self.view_mut();
                view.choose(0..view.rows().len());
            }
            "rename" => match self.view().picked().as_slice() {
                [one] => self.ask(Ask::Name(one.clone())),
                [] => {}
                many if many.len() > RENAMED => {
                    self.message = Some(format!(
                        "At most {RENAMED} get new names at once. Choose fewer."
                    ));
                }
                many => self.ask(Ask::Names(many.to_vec())),
            },
            "delete" => self.delete(common),
            "copy" | "cut" => {
                let view = self.view();
                let items: Vec<_> = view.picked().iter().map(|i| i.path.clone()).collect();
                if !items.is_empty() {
                    let act = if what == "cut" { Act::Move } else { Act::Copy };
                    let link = view.link.clone();
                    self.message = Some(match items.len() {
                        1 => "One thing waits to be pasted.".into(),
                        n => format!("{n} things wait to be pasted."),
                    });
                    common.clip = Some(Clip { link, items, act });
                }
            }
            "paste" => self.paste(false, common),
            "paste-move" => self.paste(true, common),
            "duplicate" => {
                let view = self.view();
                let to = (view.link.clone(), view.path.clone());
                let items = view.picked().iter().map(|i| i.path.clone()).collect();
                self.carry(Act::Copy, &to.0.clone(), items, Some(to), common);
            }
            "across" => {
                let view = self.view();
                let from = view.link.clone();
                let items = view.picked().iter().map(|i| i.path.clone()).collect();
                let to = self.other().map(|o| (o.link.clone(), o.path.clone()));
                if to.is_some() {
                    self.carry(Act::Copy, &from, items, to, common);
                }
            }
            "fetch" => {
                let view = self.view();
                let from = view.link.clone();
                let items = view.picked();
                self.fetch(&from, &items, common);
            }
            "facts" => self.facts(),
            "look" => {
                if let Some(item) = self.view().at_cursor().cloned() {
                    self.large(&item);
                }
            }
            "end-look" => {
                self.large = false;
                self.focus.clear();
                if self.view().how.look != Look::Gallery {
                    self.peek = None;
                }
            }
            "open" | "open-tab" => {
                let item = self
                    .view()
                    .at_cursor()
                    .filter(|_| menu_folder.is_none())
                    .cloned();
                let tab = what == "open-tab";
                match item {
                    Some(item) if !tab || item.folder() => self.open(&item, tab, common),
                    _ if tab => {
                        let view = self.view();
                        let path = menu_folder.unwrap_or(&view.path);
                        let wish = Wish::Tab(view.link.clone(), path.to_vec());
                        self.wishes.push(wish);
                    }
                    _ => {}
                }
            }
            "terminal" => {
                let view = self.view();
                if view.link.at.not_secret() {
                    self.message = Some("An FTP server has no terminal.".into());
                } else if view.link.at.share() {
                    self.message = Some("A share has no terminal.".into());
                } else if view.path.is_empty() {
                    self.message = Some("Go to a drive first.".into());
                } else {
                    let wish = Wish::Terminal(view.link.clone(), view.path.clone());
                    self.wishes.push(wish);
                }
            }
            "attach" => {
                let view = self.view();
                let wish = Wish::Attach(view.link.clone(), view.path.clone());
                self.wishes.push(wish);
            }
            "take-off" => {
                let address = self.view().link.at.address.clone();
                self.wishes.push(Wish::TakeOff(address));
            }
            "copy-way" => {
                let view = self.view();
                let words = if let Some(path) = menu_folder {
                    address(&view.link, path)
                } else if view.chosen.is_empty() {
                    address(&view.link, &view.path)
                } else {
                    view.picked()
                        .iter()
                        .map(|i| address(&view.link, &i.path))
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                self.wishes.push(Wish::Clipboard(words));
            }
            "reload" if !self.view().link.open() => self.ask(Ask::Login),
            "reload" => {
                for folder in self.view().seen() {
                    self.list(self.front, folder, common);
                }
            }
            "seek" => self.seek(common),
            "seek-home" => {
                let words = self.fields.get("filter").cloned().unwrap_or_default();
                if words.trim().is_empty() {
                    self.message = Some("Type what to search for first.".into());
                    self.focus = "filter".into();
                } else if let Some(home) = super::local::home() {
                    self.go(super::local::bytes(&home), common);
                    self.fields.insert("filter", words.clone());
                    self.view_mut().filter = words;
                    self.seek(common);
                }
            }
            "end-seek" => {
                let view = self.view_mut();
                view.search = None;
                view.filter.clear();
                view.arrange();
                self.fields.insert("filter", String::new());
                self.focus.clear();
            }
            "to-filter" => self.focus = "filter".into(),
            "ask-way" => self.ask(Ask::Way),
            "path-go" => self.way_typed(common),
            "to-password" => self.focus = "password".into(),
            "log-in" => self.log_in(),
            "favourite" => {
                let view = self.view();
                let one = view.picked().first().cloned().filter(|item| item.folder());
                let path = one.map_or(view.path.clone(), |item| item.path.clone());
                let link = view.link.clone();
                self.favour(&link, path, common.favourites.len(), common);
            }
            "no-favourite" => {
                if number(0) < common.favourites.len() {
                    common.favourites.remove(number(0));
                    common.changed = true;
                }
            }
            "fav" | "dev" => {
                let places = match what {
                    "fav" => &common.favourites,
                    _ => &common.devices,
                };
                if let Some(place) = places.get(number(0)) {
                    let place = place.clone();
                    self.visit(&place, common);
                }
            }
            "step" => {
                let (half, at) = (number(0), number(1));
                if let Some(target) = self.halves.get(half) {
                    let parts = steps(&target.view);
                    if at < parts.len() - 1 {
                        let path = parts[at].1.to_vec();
                        self.front = half;
                        self.focus.clear();
                        self.go(path, common);
                    }
                }
            }
            "t" => {
                self.front = number(0).min(self.halves.len() - 1);
                self.fold(number(1), common);
            }
            // By a screen reader. The mouse has its own way.
            "n" => {
                self.take_front(number(0), number(1), common);
                self.view_mut().pick(number(2));
                self.column_follows(common);
            }
            "yes" => self.yes(common),
            "no" => {
                self.ask = None;
                self.fields.remove("password");
                if std::mem::take(&mut self.knocks) {
                    // Whatever the server answers now, nobody waits for it.
                    let front = self.front;
                    self.halves[front].id = common.number();
                }
                self.focus.clear();
            }
            "name-go" => {
                if let Some(Ask::Name(item)) = self.ask.clone() {
                    let name = self.fields.get("name").cloned().unwrap_or_default();
                    // What is shown for bytes that are no text would not be what was meant.
                    if name == String::from_utf8_lossy(&item.entry.name) {
                        self.ask = None;
                    } else {
                        self.rename(&item, name.into_bytes(), false);
                    }
                }
            }
            "job" => {
                let what = rest.rsplit(':').next();
                self.job(number(0) as u64, number(1) as u64, what, common);
            }
            _ => log::debug!("no such press: {what}"),
        }
        if menu.is_some() && self.menu.is_none() && self.ask.is_none() {
            self.focus.clear();
        }
    }

    fn yes(&mut self, common: &mut Common) {
        let Some(ask) = self.ask.take() else { return };
        self.focus.clear();
        let link = self.view().link.clone();
        match ask {
            Ask::Ending(item, name) => self.rename(&item, name, true),
            Ask::Delete(items) => {
                let shown = files(&items);
                let items = items.iter().map(|item| item.path.clone()).collect();
                self.carry_shown(Act::Delete, &link, items, shown, None, common);
            }
            Ask::Program(item) => match super::local::native(&item.path) {
                Ok(path) => self.wishes.push(Wish::Program(short(path))),
                Err(fault) => self.message = Some(fault.words),
            },
            Ask::Fetch(item) => self.fetch(&link, &[item], common),
            Ask::Again => {
                let address = visit_address(&link.at.address, &self.view().path);
                // The other half of a divided tab stays where it is.
                self.wishes.push(match self.halves.len() {
                    1 => Wish::Again(address),
                    _ => Wish::Address(address),
                });
            }
            Ask::Name(_) | Ask::Facts(..) | Ask::Way | Ask::Login => {}
            Ask::Names(_) | Ask::Seek => {}
        }
    }

    /// From a server into the folder for downloads of this computer.
    fn fetch(&mut self, from: &Link, items: &[Arc<Item>], common: &mut Common) {
        if from.at.here() {
            return;
        }
        let Some(folder) = super::places::downloads() else {
            self.message =
                Some("This account has no folder for downloads. Copy and paste it.".into());
            return;
        };
        let to = (here(), super::local::bytes(&folder));
        let shown = files(items);
        let items = items.iter().map(|item| item.path.clone()).collect();
        self.carry_shown(Act::Copy, from, items, shown, Some(to), common);
    }

    /// `asked` is the number of the question that is answered, where it is one.
    fn job(&mut self, id: u64, asked: u64, what: Option<&str>, common: &mut Common) {
        let Some(at) = common.tasks.iter().position(|task| task.id == id) else {
            return;
        };
        let task = &mut common.tasks[at];
        let job = task.job.clone();
        let (what, all) = match what {
            Some(what) => what
                .strip_suffix("-all")
                .map_or((what, false), |what| (what, true)),
            None => return,
        };
        match what {
            "stop" => job.stop(),
            "hold" => {
                let held = job.state().held;
                job.hold(!held);
            }
            "on" => {
                task.told = false;
                let link = self.view().link.clone();
                job.go_on(Some(&link));
            }
            "away" => {
                common.tasks.remove(at);
                self.beside(move |_| job.forget());
            }
            _ => {
                let answer = match what {
                    "skip" => Answer::Skip,
                    "both" => Answer::Both,
                    "replace" => Answer::Replace,
                    "merge" => Answer::Merge,
                    "end" => Answer::Stop,
                    _ => return,
                };
                if task.answered.is_none_or(|then| then.elapsed() >= TWICE)
                    && job.answer(asked, answer, all)
                {
                    task.answered = Some(Instant::now());
                }
            }
        }
    }

    pub(crate) fn favour(&mut self, link: &Link, path: Vec<u8>, at: usize, common: &mut Common) {
        let place = Place::folder(&link.at.address, path);
        let old = common
            .favourites
            .iter()
            .position(|p| (&p.address, &p.path) == (&place.address, &place.path));
        let mut at = at.min(common.favourites.len());
        let place = match old {
            Some(old) => {
                at -= usize::from(old < at);
                common.favourites.remove(old)
            }
            None => place,
        };
        common.favourites.insert(at, place);
        common.changed = true;
    }

    fn visit(&mut self, place: &Place, common: &mut Common) {
        if place.address.is_empty() {
            self.go_to(&here(), place.path.clone(), common);
        } else if place.address == self.view().link.at.address {
            self.go(place.path.clone(), common);
        } else {
            let address = visit_address(&place.address, &place.path);
            self.wishes.push(Wish::Address(address));
        }
    }

    /// The triangle of a row is turned.
    pub(super) fn fold(&mut self, at: usize, common: &mut Common) {
        let view = self.view_mut();
        let Some(item) = view.rows().get(at).map(|row| row.item.clone()) else {
            return;
        };
        let grouped = view.how.group != Group::None;
        if !item.folder() || view.search.is_some() || view.how.look != Look::List || grouped {
            return;
        }
        if view.open.remove(&item.path) {
            view.arrange();
        } else {
            view.open.insert(item.path.clone());
            view.arrange();
            self.list(self.front, item.path.clone(), common);
        }
    }

    pub(super) fn take_front(&mut self, half: usize, column: usize, _common: &mut Common) {
        let half = half.min(self.halves.len() - 1);
        if half != self.front {
            let filter = self.halves[half].view.filter.clone();
            self.fields.insert("filter", filter);
            self.front = half;
        }
        let view = self.view_mut();
        let column = column.min(view.columns.len() - 1);
        if column != view.active {
            view.active = column;
            view.chosen.clear();
        }
        if self.ask.is_none() {
            self.focus.clear();
        }
    }

    /// In columns: the folder at the cursor opens to the right.
    pub(super) fn column_follows(&mut self, common: &mut Common) {
        let view = self.view_mut();
        if view.how.look != Look::Columns || view.search.is_some() {
            return;
        }
        let active = view.active;
        let one = view
            .at_cursor()
            .cloned()
            .filter(|i| i.folder() && view.chosen.len() == 1);
        let path = one.map(|item| item.path.clone());
        if path.is_some() && view.trail.get(active) == path.as_ref() {
            view.beside(active + 1, None);
            return;
        }
        view.beside(active, path.clone());
        view.arrange();
        if let Some(path) = path {
            self.list(self.front, path, common);
        }
    }

    pub(super) fn after_move(&mut self, common: &mut Common) {
        self.column_follows(common);
        self.reveal();
        if self.view().how.look == Look::Gallery {
            self.gallery();
        }
    }

    /// The gallery shows what is at the cursor large.
    pub(crate) fn gallery(&mut self) {
        let item = self.view().at_cursor().cloned();
        let shown = self.peek.as_ref().map(|(item, _)| &item.path);
        if let Some(item) = item.filter(|item| Some(&item.path) != shown) {
            self.look(&item);
        }
    }

    pub(super) fn forget_letters(&mut self) {
        self.typed.0.clear();
    }

    /// A blank belongs to an unfinished name. On its own it still opens the preview.
    pub(super) fn letters(&mut self, text: &str, now: u64, common: &mut Common) {
        let (words, at) = &mut self.typed;
        if now.saturating_sub(*at) >= WORD_MS {
            words.clear();
        }
        if text == " " && words.is_empty() {
            self.press("look", [0.; 2], common);
            return;
        }
        let next: String = super::names::folded(text).collect();
        if next.is_empty() {
            return;
        }
        *at = now;
        let cycle = *words == next && text.chars().count() == 1;
        if !cycle {
            words.push_str(&next);
        }
        let view = &mut self.halves[self.front].view;
        if let Some(found) = view.jump(words, cycle) {
            view.pick(found);
            self.after_move(common);
        }
    }
}

/// Those that are no folders.
fn files(items: &[Arc<Item>]) -> HashSet<Vec<u8>> {
    let files = items.iter().filter(|item| !item.folder());
    files.map(|item| item.path.clone()).collect()
}

/// The folders of this computer. Each tab asks for itself, so that a slow drive holds up only its own.
pub(crate) fn here() -> Link {
    Link::new(Box::new(super::local::Local::default()), "")
}

const HEADS: [(&str, &str, &str); 6] = [
    ("head-time", "Show or hide the date", ""),
    ("head-size", "Show or hide the size", ""),
    ("head-kind", "Show or hide the kind", ""),
    ("head-rights", "Show or hide the rights", ""),
    ("head-ending", "Show or hide the ending", ""),
    ("today", "\"Today\", or always the date", ""),
];

const ICONS: [(&str, &str, &str); 4] = [
    ("small", "Small icons", ""),
    ("middle", "Icons of middle size", ""),
    ("large", "Large icons", ""),
    ("icon-facts", "The size under each name, or not", ""),
];

/// So many get new names at once.
const RENAMED: usize = 2000;

/// Whether a folder above `path` is one of `all`.
fn below(path: &[u8], all: &HashSet<Vec<u8>>) -> bool {
    let mut at = path;
    while let Some((folder, _)) = split(at).filter(|(folder, _)| folder.len() < at.len()) {
        if all.contains(folder) {
            return true;
        }
        at = folder;
    }
    false
}

/// The path that a thing has and the one it gets.
pub(crate) type Renamed = (Vec<u8>, Vec<u8>);

/// The new names of many, as the form for them says: each with the name it has and the one it gets, those left out
/// that keep theirs. An error says why none gets a new name.
pub(crate) fn new_names(
    items: &[Arc<Item>],
    fields: &HashMap<&'static str, String>,
    windows: bool,
) -> Result<Vec<Renamed>, String> {
    let typed = |id: &str| fields.get(id).map_or("", String::as_str);
    let (find, put, base) = (typed("find"), typed("put"), typed("base").trim());
    let (before, after) = (typed("before"), typed("after"));
    let fold = |path: &[u8]| match windows {
        true => String::from_utf8_lossy(path).to_lowercase().into_bytes(),
        false => path.to_vec(),
    };
    // A folder that gets a new name takes what is in it along: the path of that would not be there any more.
    let all: HashSet<Vec<u8>> = items.iter().map(|item| item.path.clone()).collect();
    if let Some(item) = items.iter().find(|item| below(&item.path, &all)) {
        return Err(format!(
            "{} is in a folder that is chosen, too. Give them new names one after the other.",
            plain(&item.entry.name)
        ));
    }
    let mut pairs = Vec::new();
    let mut taken = HashSet::new();
    for (at, item) in items.iter().enumerate() {
        let Ok(name) = std::str::from_utf8(&item.entry.name) else {
            let name = plain(&item.entry.name);
            return Err(format!(
                "The name of {name} is no text. Give it a new name alone first."
            ));
        };
        let Some((folder, _)) = split(&item.path) else {
            return Err("A drive keeps its name.".into());
        };
        // The ending says what a file is, and stays.
        let dot = name.rfind('.').filter(|dot| *dot > 0 && !item.folder());
        let (stem, end) = name.split_at(dot.unwrap_or(name.len()));
        let stem = match () {
            _ if !base.is_empty() => format!("{base} {}", at + 1),
            _ if !find.is_empty() => stem.replace(find, put),
            _ => stem.to_owned(),
        };
        let new = format!("{before}{stem}{after}{end}").into_bytes();
        if let Some(why) = refused(&new, windows) {
            let why = why.replacen("its name", "the name", 1);
            return Err(format!("{} cannot be: {why}.", plain(&new)));
        }
        let to = join(folder, &new);
        if !taken.insert(fold(&to)) {
            return Err(format!("Two of them would be called {}.", plain(&new)));
        }
        if new != item.entry.name {
            pairs.push((item.path.clone(), to));
        }
    }
    if pairs.is_empty() {
        return Err(
            "No name would change. Say what to replace, what to add, or a name to number.".into(),
        );
    }
    // A name that another of them still has is free only later, and later is not sure.
    let old: HashSet<Vec<u8>> = pairs.iter().map(|(from, _)| fold(from)).collect();
    let other =
        |(from, to): &&(Vec<u8>, Vec<u8>)| fold(to) != fold(from) && old.contains(&fold(to));
    if let Some((_, to)) = pairs.iter().find(other) {
        let name = split(to).map_or(to.as_slice(), |(_, name)| name);
        return Err(format!(
            "{} is the name of another of them now.",
            plain(name)
        ));
    }
    Ok(pairs)
}

/// The line of a menu that makes a folder over SSH one of this computer, or takes that off again.
fn attaching(link: &Link, common: &Common) -> Option<(&'static str, &'static str)> {
    let held = common.attached.iter().any(|a| a.address == link.at.address);
    match held {
        _ if link.at.here() || link.at.not_secret() || link.at.share() => None,
        true => Some(("take-off", "Take it off this computer")),
        false => Some(("attach", "Attach to this computer")),
    }
}

/// The name with which a server lets everybody in.
const ANONYMOUS: &str = "anonymous";

/// The address of an FTP server without a path. No password is ever in it.
pub(crate) fn ftp_address(user: Option<&String>, host: &str, port: u16) -> String {
    let user = user.map_or(String::new(), |user| format!("{user}@"));
    let host = match host.contains(':') {
        true => format!("[{host}]"),
        false => host.to_owned(),
    };
    match port {
        xiu_core::session_url::FTP_PORT => format!("ftp://{user}{host}"),
        port => format!("ftp://{user}{host}:{port}"),
    }
}

/// The whole address, or that of the computer alone where the path is one that no address can have.
fn visit_address(address: &str, path: &[u8]) -> String {
    let whole = std::str::from_utf8(path).map(|path| format!("{address}{path}"));
    let good = whole
        .ok()
        .filter(|a| xiu_core::session_url::resolve(a).is_ok());
    good.unwrap_or_else(|| address.to_owned())
}

/// Keep each destination as a slice of the original path. Labels may be shortened
/// or escaped, and must never be used to rebuild a path.
pub(super) fn steps(view: &View) -> Vec<(String, &[u8])> {
    let mut steps = Vec::new();
    let mut path = view.current_folder();
    while let Some((above, name)) = split(path) {
        steps.push((plain(name), path));
        path = above;
    }
    let place = &view.link.at;
    let label = if place.here() {
        if place.windows() && !path.is_empty() && path != b"/" {
            steps.push((plain(path).trim_end_matches('/').to_owned(), path));
            path = b"";
        }
        "This computer".into()
    } else {
        let kind = match () {
            _ if place.not_secret() => "FTP",
            _ if place.share() => "shares",
            _ => "SFTP",
        };
        let host = place
            .address
            .split_once("://")
            .map_or(place.address.as_str(), |(_, host)| host);
        let host = host.rsplit('@').next().unwrap_or(host);
        format!("{} ({kind})", plain(host.as_bytes()))
    };
    steps.push((label, path));
    steps.reverse();
    steps
}

/// Without the prefix that other programs do not know.
fn short(path: PathBuf) -> PathBuf {
    let short = path.to_str().and_then(|p| p.strip_prefix(r"\\?\"));
    short.map(PathBuf::from).unwrap_or(path)
}

/// All of a file, and an error where it has more than `most`.
fn whole(link: &Link, path: &[u8], most: u64) -> Done<Vec<u8>> {
    let mut bytes = Vec::new();
    loop {
        let piece = link.lock().read(path, bytes.len() as u64, PIECE);
        let piece = match piece {
            Ok(piece) => piece,
            Err(fault) => {
                let _ = link.lock().close();
                return Err(fault);
            }
        };
        if piece.is_empty() {
            break;
        }
        bytes.extend(piece);
        if bytes.len() as u64 > most {
            let _ = link.lock().close();
            return Err(Fault::other("It is too large to be shown here."));
        }
    }
    link.lock().close()?;
    Ok(bytes)
}

#[cfg(test)]
#[path = "explorer_tests.rs"]
mod tests;
