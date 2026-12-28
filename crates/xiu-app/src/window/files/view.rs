//! One folder as somebody looks at it: what is in it, in which order, what is chosen, and where one was before.
use super::names::{folded, is_step};
use super::source::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Look {
    Icons,
    #[default]
    List,
    Columns,
    Gallery,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum By {
    #[default]
    Name,
    Time,
    Size,
    Kind,
    Ending,
    Rights,
}

/// Under which headings the things of a folder stand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Group {
    #[default]
    None,
    Kind,
    Time,
    Size,
}

/// How a folder is looked at. It is kept for each folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Manner {
    pub look: Look,
    pub by: By,
    /// The last first.
    pub down: bool,
    pub folders_first: bool,
    /// The size of the icons and their text: small, middle or large.
    pub big: u8,
    pub group: Group,
}

impl Default for Manner {
    fn default() -> Self {
        Self {
            look: Look::List,
            by: By::Name,
            down: false,
            folders_first: true,
            big: 1,
            group: Group::None,
        }
    }
}

/// The heading of a group, and the first row under it.
pub(crate) type Head = (usize, &'static str);

/// A thing and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub path: Vec<u8>,
    pub entry: Entry,
    /// Of something that was found below: its way from the folder.
    pub way: Option<Vec<u8>>,
}

impl Item {
    pub(crate) fn name(&self) -> &[u8] {
        self.way.as_deref().unwrap_or(&self.entry.name)
    }

    pub(crate) fn folder(&self) -> bool {
        self.entry.kind == Kind::Folder
    }
}

/// The path of what is called `name` in `folder`. A drive in the list of them keeps its `/`.
pub(crate) fn inside(folder: &[u8], name: &[u8]) -> Vec<u8> {
    let mut path = join(folder, name);
    if folder.is_empty() {
        path.push(b'/');
    }
    path
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Loading,
    Ready,
    Failed(String),
}

pub(crate) struct Folder {
    items: Vec<Arc<Item>>,
    /// What a new look at the folder has found so far. What was there before is shown until that is whole.
    fresh: Vec<Arc<Item>>,
    pub state: State,
    /// The look that is going on. What an older one still tells is not taken.
    pub stamp: u64,
    sorted: Option<(By, bool, bool, Group, i64)>,
    /// So many there were when they were sorted.
    counted: usize,
}

/// Small letters, and numbers in it by their size: `a2` before `a10`.
fn key(name: &[u8]) -> String {
    let text: String = folded(&String::from_utf8_lossy(name)).collect();
    let mut out = String::with_capacity(text.len() + 4);
    let mut rest = text.as_str();
    while let Some(c) = rest.chars().next() {
        if c.is_ascii_digit() {
            let end = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            let digits = rest[..end].trim_start_matches('0');
            out.push('0');
            out.push(char::from_u32(0x30 + digits.len() as u32).unwrap_or('~'));
            out.push_str(digits);
            rest = &rest[end..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

impl Folder {
    fn new(stamp: u64) -> Self {
        Self {
            items: Vec::new(),
            fresh: Vec::new(),
            state: State::Loading,
            stamp,
            sorted: None,
            counted: 0,
        }
    }

    /// Something was added. While more comes it is sorted anew only when it has grown by a part, so that a large folder
    /// is not sorted at every step of it.
    fn grown(&mut self) {
        if self.items.len() > self.counted + self.counted / 4 {
            self.sorted = None;
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    /// `clock` is the day it is and what the place is before the time of a thing: the groups by date go by them.
    fn sort(&mut self, how: Manner, clock: (i64, Option<i64>)) {
        let today = match how.group {
            Group::Time => clock.0,
            _ => 0,
        };
        let by = (how.by, how.down, how.folders_first, how.group, today);
        if self.sorted == Some(by) {
            return;
        }
        self.sorted = Some(by);
        self.counted = self.items.len();
        let items = &mut self.items;
        match how.by {
            By::Name => items.sort_by_cached_key(|i| key(i.name())),
            By::Time => items.sort_by_cached_key(|i| (i.entry.time, key(i.name()))),
            By::Size => items.sort_by_cached_key(|i| (i.entry.size, key(i.name()))),
            By::Kind => {
                items.sort_by_cached_key(|i| (super::names::sort_words(&i.entry), key(i.name())));
            }
            By::Ending => items.sort_by_cached_key(|i| {
                let end = match i.folder() {
                    true => String::new(),
                    false => super::names::ending(&i.entry.name),
                };
                (end, key(i.name()))
            }),
            By::Rights => items.sort_by_cached_key(|i| (i.entry.rights, key(i.name()))),
        }
        if how.down {
            items.reverse();
        }
        if how.folders_first {
            items.sort_by_key(|i| !i.folder());
        }
        // The groups stand in their own order, and each keeps the order that was chosen.
        if how.group != Group::None {
            items.sort_by_cached_key(|i| group_of(&i.entry, how.group, clock).0);
        }
    }
}

fn group_of(entry: &Entry, group: Group, clock: (i64, Option<i64>)) -> Head {
    let offset = |time| {
        clock
            .1
            .unwrap_or_else(|| i64::from(xiu_core::stamp::local_offset(time)))
    };
    let (rank, words) = super::seek::group_of(entry, group, clock.0, offset);
    (usize::from(rank), words)
}

/// One line of the list, or one thing of another look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub item: Arc<Item>,
    /// How many opened folders it is in.
    pub deep: u8,
}

/// Names that have the typed words, in this folder and below.
pub(crate) struct Search {
    pub found: Folder,
    pub stop: Arc<AtomicBool>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub(crate) struct View {
    pub link: Link,
    pub path: Vec<u8>,
    back: Vec<Vec<u8>>,
    forward: Vec<Vec<u8>>,
    folders: HashMap<Vec<u8>, Folder>,
    /// Folders whose triangle is down.
    pub open: HashSet<Vec<u8>>,
    /// In columns: the folders to the right of the first.
    pub trail: Vec<Vec<u8>>,
    /// What each column shows. Every other look has one.
    pub columns: Vec<Vec<Row>>,
    /// The column that has the keys.
    pub active: usize,
    pub cursor: usize,
    anchor: usize,
    pub chosen: HashSet<Vec<u8>>,
    pub how: Manner,
    pub hidden: bool,
    pub filter: String,
    pub search: Option<Search>,
    pub room: Option<u64>,
    /// What is to be chosen when it is there.
    pub awaited: Option<Vec<u8>>,
    /// The headings of the groups of each column. None where nothing is grouped.
    pub heads: Vec<Vec<Head>>,
    /// The time it is, in seconds since 1970: what "today" and "seven days ago" mean.
    pub now: i64,
    /// The seconds that this place is before that time. None asks the system, for each time.
    pub offset: Option<i64>,
}

impl View {
    pub(crate) fn new(link: Link, path: Vec<u8>) -> Self {
        Self {
            link,
            path,
            back: Vec::new(),
            forward: Vec::new(),
            folders: HashMap::new(),
            open: HashSet::new(),
            trail: Vec::new(),
            columns: vec![Vec::new()],
            active: 0,
            cursor: 0,
            anchor: 0,
            chosen: HashSet::new(),
            how: Manner::default(),
            hidden: false,
            filter: String::new(),
            search: None,
            room: None,
            awaited: None,
            heads: vec![Vec::new()],
            now: {
                let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                since.map_or(0, |d| d.as_secs() as i64)
            },
            offset: None,
        }
    }

    /// The number of this day at this place, and what the place is before a time.
    fn clock(&self) -> (i64, Option<i64>) {
        let offset = self
            .offset
            .unwrap_or_else(|| i64::from(xiu_core::stamp::local_offset(self.now)));
        (
            self.now.saturating_add(offset).div_euclid(86_400),
            self.offset,
        )
    }

    /// What the words of the search ask for.
    pub(crate) fn wanted(&self, words: &str) -> super::seek::Wanted {
        let offset = self
            .offset
            .unwrap_or_else(|| i64::from(xiu_core::stamp::local_offset(self.now)));
        super::seek::Wanted::new(words, self.now, offset)
    }

    pub(crate) fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub(crate) fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// The folder above. Above a drive are the drives.
    pub(crate) fn above(&self) -> Option<Vec<u8>> {
        match split(&self.path) {
            Some((above, _)) => Some(above.to_vec()),
            None => (self.link.at.windows() && !self.path.is_empty()).then(Vec::new),
        }
    }

    /// Goes to `path`. What is there is looked at by who calls.
    pub(crate) fn go(&mut self, path: Vec<u8>) {
        if path != self.path {
            let old = std::mem::replace(&mut self.path, path);
            // One comes back to what one came from.
            self.awaited = split(&old)
                .is_none_or(|(above, _)| above == self.path)
                .then(|| old.clone());
            self.back.push(old);
            self.forward.clear();
        }
        self.arrive();
    }

    pub(crate) fn go_back(&mut self) -> bool {
        let Some(path) = self.back.pop() else {
            return false;
        };
        let old = std::mem::replace(&mut self.path, path);
        self.awaited = Some(old.clone());
        self.forward.push(old);
        self.arrive();
        true
    }

    pub(crate) fn go_forward(&mut self) -> bool {
        let Some(path) = self.forward.pop() else {
            return false;
        };
        self.back.push(std::mem::replace(&mut self.path, path));
        self.arrive();
        true
    }

    fn arrive(&mut self) {
        self.folders.clear();
        self.open.clear();
        self.trail.clear();
        self.chosen.clear();
        self.columns = vec![Vec::new()];
        self.heads = vec![Vec::new()];
        (self.active, self.cursor, self.anchor) = (0, 0, 0);
        self.filter.clear();
        self.search = None;
        self.room = None;
    }

    /// A look at `folder` begins, the one with this number.
    pub(crate) fn begin(&mut self, folder: &[u8], stamp: u64) {
        match self.folders.get_mut(folder) {
            Some(known) => {
                known.stamp = stamp;
                known.fresh.clear();
                if !matches!(known.state, State::Ready) {
                    known.state = State::Loading;
                    known.items.clear();
                }
            }
            None => {
                self.folders.insert(folder.into(), Folder::new(stamp));
            }
        }
    }

    fn listing(&mut self, folder: &[u8], stamp: u64) -> Option<&mut Folder> {
        self.folders.get_mut(folder).filter(|f| f.stamp == stamp)
    }

    /// Some of what is in `folder`. A name that is no step of a path is not taken: it would lead somewhere else.
    pub(crate) fn add(&mut self, folder: &[u8], stamp: u64, entries: Vec<Entry>) {
        let Some(known) = self.listing(folder, stamp) else {
            return;
        };
        let items = entries
            .into_iter()
            .filter(|e| is_step(&e.name))
            .map(|entry| {
                Arc::new(Item {
                    path: inside(folder, &entry.name),
                    entry,
                    way: None,
                })
            });
        if known.state == State::Loading {
            known.items.extend(items);
            known.grown();
        } else {
            known.fresh.extend(items);
        }
    }

    pub(crate) fn end(&mut self, folder: &[u8], stamp: u64, end: Done<()>) {
        let Some(known) = self.listing(folder, stamp) else {
            return;
        };
        if known.state == State::Ready {
            known.items = std::mem::take(&mut known.fresh);
        }
        known.sorted = None;
        known.state = match end {
            Ok(()) => State::Ready,
            Err(fault) => State::Failed(fault.words),
        };
    }

    pub(crate) fn seek(&mut self, stamp: u64) -> Arc<AtomicBool> {
        let stop = Arc::new(AtomicBool::new(false));
        self.search = Some(Search {
            found: Folder::new(stamp),
            stop: stop.clone(),
        });
        self.trail.clear();
        self.chosen.clear();
        (self.active, self.cursor, self.anchor) = (0, 0, 0);
        stop
    }

    pub(crate) fn found(&mut self, stamp: u64, items: Vec<Item>, end: bool) {
        if let Some(search) = self.search.as_mut().filter(|s| s.found.stamp == stamp) {
            search.found.items.extend(items.into_iter().map(Arc::new));
            search.found.grown();
            if end {
                search.found.sorted = None;
                search.found.state = State::Ready;
            }
        }
    }

    pub(crate) fn state(&self, folder: &[u8]) -> Option<&State> {
        match &self.search {
            Some(search) if folder == self.path => Some(&search.found.state),
            _ => self.folders.get(folder).map(|f| &f.state),
        }
    }

    /// Every folder that is looked at now.
    pub(crate) fn seen(&self) -> Vec<Vec<u8>> {
        self.folders.keys().cloned().collect()
    }

    pub(crate) fn knows(&self, folder: &[u8]) -> bool {
        self.folders.contains_key(folder)
    }

    /// How many things the folder has, those that are not shown, too.
    pub(crate) fn whole(&self) -> usize {
        self.folders.get(&self.path).map_or(0, Folder::len)
    }

    /// Makes the rows anew, after anything that they come from has changed.
    pub(crate) fn arrange(&mut self) {
        let at = self.at_cursor().map(|item| item.path.clone());
        if self.how.look != Look::Columns {
            self.trail.clear();
            self.active = 0;
        }
        let mut columns = Vec::new();
        let clock = match self.how.group {
            Group::None => (0, self.offset),
            _ => self.clock(),
        };
        if let Some(search) = &mut self.search {
            search.found.sort(self.how, clock);
            let rows = search.found.items.iter().cloned();
            columns.push(rows.map(|item| Row { item, deep: 0 }).collect());
        } else {
            let folders = std::iter::once(&self.path).chain(&self.trail);
            for folder in folders.cloned().collect::<Vec<_>>() {
                let mut rows = Vec::new();
                self.gather(&folder, 0, clock, &mut rows);
                columns.push(rows);
            }
        }
        // One walk over what is shown, and only where somebody asked for groups.
        let group = self.how.group;
        let heads = columns.iter().map(|rows: &Vec<Row>| {
            let mut heads: Vec<Head> = Vec::new();
            if group != Group::None {
                for (at, row) in rows.iter().enumerate() {
                    let (_, words) = group_of(&row.item.entry, group, clock);
                    if heads.last().is_none_or(|(_, last)| *last != words) {
                        heads.push((at, words));
                    }
                }
            }
            heads
        });
        self.heads = heads.collect();
        self.columns = columns;
        self.active = self.active.min(self.columns.len() - 1);
        let awaited = self.awaited.clone();
        let wanted = awaited.as_ref().or(at.as_ref());
        let rows = &self.columns[self.active];
        let found = wanted.and_then(|path| rows.iter().position(|row| row.item.path == *path));
        if let Some(found) = found {
            self.cursor = found;
            if awaited.is_some() {
                self.awaited = None;
                self.pick(found);
            }
        }
        let last = self.rows().len().saturating_sub(1);
        self.cursor = self.cursor.min(last);
        self.anchor = self.anchor.min(last);
        // What has gone, or is not shown any more, is not chosen either: nothing happens to what nobody sees.
        if !self.chosen.is_empty() {
            let there: HashSet<&[u8]> = self.columns[self.active]
                .iter()
                .map(|row| row.item.path.as_slice())
                .collect();
            let chosen = &mut self.chosen;
            chosen.retain(|path| there.contains(path.as_slice()));
        }
    }

    fn gather(&mut self, folder: &[u8], deep: u8, clock: (i64, Option<i64>), out: &mut Vec<Row>) {
        let how = self.how;
        let wanted = match self.filter.is_empty() {
            true => super::seek::Wanted::default(),
            false => self.wanted(&self.filter),
        };
        let Some(known) = self.folders.get_mut(folder) else {
            return;
        };
        known.sort(how, clock);
        let filters = deep == 0 && !wanted.is_empty();
        // Under headings nothing is opened in its place: a folder stands in one group, what is in it in others.
        let nests = how.look == Look::List && how.group == Group::None;
        let mut opened = Vec::new();
        for item in &known.items {
            if (item.entry.hidden && !self.hidden) || (filters && !wanted.takes(&item.entry)) {
                continue;
            }
            let item = item.clone();
            if nests && self.open.contains(&item.path) {
                opened.push((out.len() + 1, item.path.clone()));
            }
            out.push(Row { item, deep });
        }
        // From the last on, so that the places before it stay.
        for (at, path) in opened.into_iter().rev() {
            let mut inner = Vec::new();
            if deep < 40 {
                self.gather(&path, deep + 1, clock, &mut inner);
            }
            out.splice(at..at, inner);
        }
    }

    pub(crate) fn rows(&self) -> &[Row] {
        &self.columns[self.active]
    }

    /// The sidebar and the path bar follow the same column.
    pub(super) fn current_folder(&self) -> &[u8] {
        std::iter::once(&self.path)
            .chain(&self.trail)
            .nth(self.active)
            .unwrap_or(&self.path)
    }

    pub(crate) fn at_cursor(&self) -> Option<&Arc<Item>> {
        self.rows().get(self.cursor).map(|row| &row.item)
    }

    /// What is chosen, in the order in which it is seen.
    pub(crate) fn picked(&self) -> Vec<Arc<Item>> {
        let rows = self.rows().iter().map(|row| &row.item);
        let mut picked: Vec<_> = rows
            .filter(|item| self.chosen.contains(&item.path))
            .cloned()
            .collect();
        // A folder brings what is in it.
        if !self.open.is_empty() {
            let folders: Vec<_> = picked
                .iter()
                .filter(|i| i.folder())
                .map(|i| i.path.clone())
                .collect();
            picked.retain(|item| {
                !folders
                    .iter()
                    .any(|f| *f != item.path && within(&item.path, f, false))
            });
        }
        picked
    }

    /// This one alone.
    pub(crate) fn pick(&mut self, at: usize) {
        self.chosen.clear();
        if let Some(row) = self.rows().get(at) {
            let path = row.item.path.clone();
            self.chosen.insert(path);
            (self.cursor, self.anchor) = (at, at);
        }
    }

    /// This one beside the others, or no longer.
    pub(crate) fn turn(&mut self, at: usize) {
        if let Some(row) = self.rows().get(at) {
            let path = row.item.path.clone();
            if !self.chosen.remove(&path) {
                self.chosen.insert(path);
            }
            (self.cursor, self.anchor) = (at, at);
        }
    }

    /// All from the one that was chosen first to this one.
    pub(crate) fn stretch(&mut self, at: usize) {
        let at = at.min(self.rows().len().saturating_sub(1));
        self.cursor = at;
        self.choose(self.anchor.min(at)..self.anchor.max(at) + 1);
    }

    pub(crate) fn choose(&mut self, which: impl IntoIterator<Item = usize>) {
        let rows = self.rows();
        let paths = which.into_iter().filter_map(|at| rows.get(at));
        self.chosen = paths.map(|row| row.item.path.clone()).collect();
    }

    /// Opens the folder `path` in the column to the right of `column`, and nothing else is right of it.
    pub(crate) fn beside(&mut self, column: usize, path: Option<Vec<u8>>) {
        self.trail.truncate(column);
        self.trail.extend(path);
        self.columns.truncate(self.trail.len() + 1);
        self.heads.truncate(self.columns.len());
    }

    /// The headings of a column. None where nothing is grouped.
    pub(crate) fn heads_of(&self, column: usize) -> &[Head] {
        self.heads.get(column).map_or(&[], Vec::as_slice)
    }

    /// Search the visible rows in display order. Only a repeated letter starts after the cursor.
    pub(crate) fn jump(&self, words: &str, cycle: bool) -> Option<usize> {
        let rows = self.rows();
        let start = if cycle { self.cursor + 1 } else { 0 };
        let begins = |at: &usize| {
            let name = String::from_utf8_lossy(rows[*at].item.name());
            let mut letters = folded(&name);
            words.chars().all(|c| letters.next() == Some(c))
        };
        (start..rows.len())
            .chain(0..start.min(rows.len()))
            .find(begins)
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::Tree;
    use super::*;

    fn entry(name: &str, kind: Kind, size: u64, time: i64) -> Entry {
        Entry {
            name: name.into(),
            kind,
            size: Some(size),
            time: Some(time),
            rights: None,
            hidden: name.starts_with('.'),
        }
    }

    fn view(entries: Vec<Entry>) -> View {
        let mut view = View::new(Tree::new(&[]).link(""), b"/a".to_vec());
        view.begin(b"/a", 1);
        view.add(b"/a", 1, entries);
        view.end(b"/a", 1, Ok(()));
        view.arrange();
        view
    }

    fn names(view: &View) -> Vec<String> {
        let rows = view.rows().iter();
        rows.map(|r| String::from_utf8_lossy(r.item.name()).into_owned())
            .collect()
    }

    #[test]
    fn the_order_is_the_chosen_one_with_folders_on_top_or_not() {
        let mut v = view(vec![
            entry("b10", Kind::File, 1, 5),
            entry("B2", Kind::File, 9, 4),
            entry("z", Kind::Folder, 0, 3),
            entry(".x", Kind::File, 0, 0),
        ]);
        assert_eq!(names(&v), ["z", "B2", "b10"]);
        for (by, down, first, order) in [
            (By::Name, true, true, ["z", "b10", "B2"]),
            (By::Name, false, false, ["B2", "b10", "z"]),
            (By::Size, false, false, ["z", "b10", "B2"]),
            (By::Time, true, false, ["b10", "B2", "z"]),
            (By::Kind, true, false, ["b10", "B2", "z"]),
        ] {
            v.how = Manner {
                by,
                down,
                folders_first: first,
                ..Manner::default()
            };
            v.arrange();
            assert_eq!(names(&v), order, "{by:?}");
        }
        v.hidden = true;
        v.arrange();
        assert_eq!(names(&v).len(), 4);
    }

    #[test]
    fn a_name_that_leads_out_is_not_there_and_an_old_look_tells_nothing() {
        let mut v = view(vec![
            entry("..", Kind::Folder, 0, 0),
            entry("a/b", Kind::File, 0, 0),
            entry("c", Kind::File, 0, 0),
        ]);
        assert_eq!(names(&v), ["c"]);
        v.begin(b"/a", 2);
        v.add(b"/a", 1, vec![entry("old", Kind::File, 0, 0)]);
        v.add(b"/a", 2, vec![entry("new", Kind::File, 0, 0)]);
        v.arrange();
        assert_eq!(names(&v), ["c"], "until the new look is whole");
        v.end(b"/a", 2, Ok(()));
        v.arrange();
        assert_eq!(names(&v), ["new"]);
    }

    #[test]
    fn what_is_not_seen_any_more_is_not_chosen() {
        let mut v = view(vec![
            entry("a", Kind::File, 0, 0),
            entry("b", Kind::File, 0, 0),
            entry("c", Kind::File, 0, 0),
        ]);
        v.pick(0);
        v.stretch(2);
        assert_eq!(v.picked().len(), 3);
        v.turn(1);
        assert_eq!(v.picked().len(), 2);
        v.filter = "C".into();
        v.arrange();
        assert_eq!((names(&v), v.picked().len()), (vec!["c".into()], 1));
        v.filter.clear();
        v.arrange();
        assert_eq!(v.picked().len(), 1);
    }

    #[test]
    fn an_opened_folder_stands_under_its_name() {
        let mut v = view(vec![
            entry("d", Kind::Folder, 0, 0),
            entry("e", Kind::File, 0, 0),
        ]);
        v.open.insert(b"/a/d".to_vec());
        v.begin(b"/a/d", 3);
        v.add(b"/a/d", 3, vec![entry("in", Kind::File, 0, 0)]);
        v.arrange();
        assert_eq!(names(&v), ["d", "in", "e"]);
        assert_eq!(v.rows()[1].deep, 1);
        v.choose(0..3);
        let picked = v.picked();
        assert_eq!(picked.len(), 2, "what is in a chosen folder goes with it");
    }

    #[test]
    fn one_comes_back_to_what_one_came_from() {
        let mut v = view(vec![
            entry("c", Kind::Folder, 0, 0),
            entry("d", Kind::Folder, 0, 0),
        ]);
        v.go(b"/a/d".to_vec());
        assert!(v.can_back() && !v.can_forward());
        assert_eq!(v.above(), Some(b"/a".to_vec()));
        assert!(v.go_back() && v.can_forward());
        v.begin(b"/a", 4);
        let both = vec![
            entry("c", Kind::Folder, 0, 0),
            entry("d", Kind::Folder, 0, 0),
        ];
        v.add(b"/a", 4, both);
        v.arrange();
        assert_eq!(v.at_cursor().unwrap().path, b"/a/d");
        assert!(v.go_forward() && v.path == b"/a/d");
    }
}
