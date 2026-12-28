//! A file system in memory for the tests. It can stop between any two changes, and it knows which changes a loss
//! of power may undo: those in a folder that was not synced since.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::rc::Rc;

use crate::files::{Files, Kind, half_switch, join, parent};
use crate::windows::registry::{Key, Registry, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    File(Vec<u8>, bool),
    Folder,
    Link(String),
}

type Tree = BTreeMap<String, Node>;

#[derive(Clone, Debug)]
enum Change {
    Put(String, Node),
    Move(String, String),
    Remove(String),
}

#[derive(Clone, Default)]
pub struct Fake {
    pub tree: Tree,
    /// The tree before `log`.
    base: Tree,
    /// Every change, with the folders that still have to be synced for it to last.
    log: Vec<(Change, BTreeSet<String>)>,
    /// What stops everything after a number of changes; several parts of one computer share it.
    pub clock: Option<Clock>,
    /// Files that a program holds.
    pub used: BTreeSet<String>,
    /// Files that went aside.
    pub aside: BTreeSet<String>,
    /// How many changes were asked for.
    pub steps: usize,
}

/// How many more changes happen before everything stops.
#[derive(Clone)]
pub struct Clock(Rc<Cell<Option<usize>>>);

#[derive(PartialEq, Eq)]
enum Tick {
    Goes,
    /// This change is cut short.
    Stops,
    Stopped,
}

impl Clock {
    pub fn new(left: usize) -> Self {
        Self(Rc::new(Cell::new(Some(left))))
    }
    fn tick(clock: &Option<Self>) -> Tick {
        let Some(clock) = clock else {
            return Tick::Goes;
        };
        match clock.0.get() {
            None => Tick::Stopped,
            Some(0) => {
                clock.0.set(None);
                Tick::Stops
            }
            Some(left) => {
                clock.0.set(Some(left - 1));
                Tick::Goes
            }
        }
    }
}

/// What is there after a loss of power.
#[derive(Clone, Copy, Debug)]
pub enum Lost {
    Nothing,
    /// Every change that was not synced.
    All,
    /// All of those but the last one.
    AllButLast,
}

fn error<T>(kind: ErrorKind) -> io::Result<T> {
    Err(kind.into())
}

fn apply(tree: &mut Tree, change: &Change) {
    match change {
        Change::Put(path, node) => {
            tree.insert(path.clone(), node.clone());
        }
        Change::Remove(path) => {
            tree.remove(path);
        }
        Change::Move(from, to) => {
            let below = format!("{from}/");
            let moved: Vec<String> = tree
                .keys()
                .filter(|k| *k == from || k.starts_with(&below))
                .cloned()
                .collect();
            for path in moved {
                let node = tree.remove(&path).unwrap();
                tree.insert(format!("{to}{}", &path[from.len()..]), node);
            }
        }
    }
}

impl Fake {
    /// The file system as the next start finds it.
    pub fn after(&self, lost: Lost) -> Self {
        let mut tree = self.base.clone();
        let last = self.log.len().saturating_sub(1);
        for (i, (change, open)) in self.log.iter().enumerate() {
            let lasts = match lost {
                Lost::Nothing => true,
                Lost::All => open.is_empty(),
                Lost::AllButLast => open.is_empty() || i == last,
            };
            if lasts {
                apply(&mut tree, change);
            }
        }
        // what lost its folder is lost too
        let whole = tree.clone();
        tree.retain(|path, _| {
            crate::files::above(path).all(|f| whole.get(f) == Some(&Node::Folder))
        });
        Self {
            base: tree.clone(),
            tree,
            used: self.used.clone(),
            ..Self::default()
        }
    }

    fn change(&mut self, change: Change, folders: &[&str]) -> io::Result<()> {
        self.steps += 1;
        match Clock::tick(&self.clock) {
            Tick::Goes => {}
            Tick::Stopped => return error(ErrorKind::Interrupted),
            Tick::Stops => {
                // a file has half of its content
                if let Change::Put(path, Node::File(bytes, runs)) = &change {
                    let half = Node::File(bytes[..bytes.len() / 2].to_vec(), *runs);
                    let half = Change::Put(path.clone(), half);
                    apply(&mut self.tree, &half);
                    self.log
                        .push((half, folders.iter().map(|f| f.to_string()).collect()));
                }
                return error(ErrorKind::Interrupted);
            }
        }
        apply(&mut self.tree, &change);
        self.log
            .push((change, folders.iter().map(|f| f.to_string()).collect()));
        Ok(())
    }

    fn free(&self, path: &str) -> io::Result<()> {
        if self.tree.contains_key(path) {
            return error(ErrorKind::AlreadyExists);
        }
        let folder = parent(path);
        if folder.is_empty() || self.tree.get(folder) == Some(&Node::Folder) {
            Ok(())
        } else {
            error(ErrorKind::NotFound)
        }
    }

    /// A file's content through any links on the way, as a program that opens it sees it.
    pub fn open(&self, path: &str) -> Option<Vec<u8>> {
        let mut path = path.to_owned();
        'again: for _ in 0..8 {
            let whole: Vec<String> = crate::files::above(&path)
                .map(str::to_owned)
                .chain([path.clone()])
                .collect();
            for name in whole {
                match self.tree.get(&name)? {
                    Node::Link(to) => {
                        path = format!("{to}{}", &path[name.len()..]);
                        continue 'again;
                    }
                    Node::File(bytes, _) => return Some(bytes.clone()),
                    Node::Folder => {}
                }
            }
            return None;
        }
        None
    }

    /// Puts a file there with its folders, as the user would.
    pub fn put(&mut self, path: &str, bytes: &[u8]) {
        for folder in crate::files::above(path) {
            self.tree.entry(folder.into()).or_insert(Node::Folder);
        }
        self.tree
            .insert(path.into(), Node::File(bytes.into(), false));
        self.settle();
    }

    /// Everything so far lasts.
    pub fn settle(&mut self) {
        self.base = self.tree.clone();
        self.log.clear();
        self.steps = 0;
    }
}

impl Files for Fake {
    fn kind(&self, path: &str) -> io::Result<Option<Kind>> {
        Ok(match self.tree.get(path) {
            None if path.is_empty() => Some(Kind::Folder),
            None => None,
            Some(Node::Folder) => Some(Kind::Folder),
            Some(Node::File(bytes, runs)) => Some(Kind::File {
                len: bytes.len() as u64,
                runs: Some(*runs),
            }),
            // a target that is not below the root
            Some(Node::Link(to)) => Some(Kind::Link((!to.starts_with('/')).then(|| to.clone()))),
        })
    }
    fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        if !folder.is_empty() && self.tree.get(folder) != Some(&Node::Folder) {
            return error(ErrorKind::NotFound);
        }
        let start = join(folder, "");
        let start = if folder.is_empty() { "" } else { &start };
        let names = self.tree.keys().filter_map(|k| k.strip_prefix(start));
        Ok(names
            .filter(|n| !n.is_empty() && !n.contains('/'))
            .map(str::to_owned)
            .collect())
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        match self.tree.get(path) {
            Some(Node::File(bytes, _)) => Ok(bytes.clone()),
            _ => error(ErrorKind::NotFound),
        }
    }
    fn create(&mut self, path: &str, bytes: &[u8], runs: bool) -> io::Result<()> {
        self.free(path)?;
        self.change(
            Change::Put(path.into(), Node::File(bytes.into(), runs)),
            &[parent(path)],
        )
    }
    fn make_folder(&mut self, path: &str) -> io::Result<()> {
        self.free(path)?;
        self.change(Change::Put(path.into(), Node::Folder), &[parent(path)])
    }
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.free(to)?;
        if !self.tree.contains_key(from) {
            return error(ErrorKind::NotFound);
        }
        self.change(
            Change::Move(from.into(), to.into()),
            &[parent(from), parent(to)],
        )
    }
    fn link(&mut self, path: &str, to: &str) -> io::Result<()> {
        self.free(path)?;
        self.change(
            Change::Put(path.into(), Node::Link(to.into())),
            &[parent(path)],
        )
    }
    fn switch(&mut self, path: &str, to: &str) -> io::Result<()> {
        let half = half_switch(path);
        if let Some(Node::Link(_)) = self.tree.get(&half) {
            self.change(Change::Remove(half.clone()), &[parent(path)])?;
        }
        self.link(&half, to)?;
        if !matches!(self.tree.get(path), None | Some(Node::Link(_))) {
            return error(ErrorKind::AlreadyExists);
        }
        self.change(Change::Move(half, path.into()), &[parent(path)])
    }
    fn in_use(&self, path: &str) -> io::Result<bool> {
        Ok(self.used.contains(path))
    }
    fn set_aside(&mut self, path: &str) -> io::Result<String> {
        if !matches!(self.tree.get(path), Some(Node::File(..))) {
            return error(ErrorKind::NotFound);
        }
        self.change(Change::Remove(path.into()), &[parent(path)])?;
        self.aside.insert(path.into());
        Ok("aside.exe".into())
    }
    fn remove_file(&mut self, path: &str) -> io::Result<()> {
        if self.used.contains(path) {
            return error(ErrorKind::PermissionDenied);
        }
        match self.tree.get(path) {
            Some(Node::File(..)) => self.change(Change::Remove(path.into()), &[parent(path)]),
            _ => error(ErrorKind::NotFound),
        }
    }
    fn remove_link(&mut self, path: &str) -> io::Result<()> {
        match self.tree.get(path) {
            Some(Node::Link(_)) => self.change(Change::Remove(path.into()), &[parent(path)]),
            _ => error(ErrorKind::NotFound),
        }
    }
    fn remove_folder(&mut self, path: &str) -> io::Result<()> {
        if self.tree.get(path) != Some(&Node::Folder) {
            return error(ErrorKind::NotFound);
        }
        if !self.list(path)?.is_empty() {
            return error(ErrorKind::DirectoryNotEmpty);
        }
        self.change(Change::Remove(path.into()), &[parent(path)])
    }
    fn sync_folder(&mut self, path: &str) -> io::Result<()> {
        self.steps += 1;
        if Clock::tick(&self.clock) != Tick::Goes {
            return error(ErrorKind::Interrupted);
        }
        for (_, open) in &mut self.log {
            open.remove(path);
        }
        Ok(())
    }
}

/// The user's registry in memory. What was written may be lost with the power, all of it.
#[derive(Clone, Default)]
pub struct FakeRegistry {
    pub keys: BTreeMap<String, BTreeMap<String, Value>>,
    base: BTreeMap<String, BTreeMap<String, Value>>,
    pub clock: Option<Clock>,
    pub steps: usize,
    /// How often other programs were told of a new environment.
    pub told: usize,
}

impl FakeRegistry {
    pub fn settle(&mut self) {
        self.base = self.keys.clone();
        self.steps = 0;
    }
    pub fn after(&self, lost: Lost) -> Self {
        let keys = if matches!(lost, Lost::All) {
            &self.base
        } else {
            &self.keys
        };
        Self {
            keys: keys.clone(),
            base: keys.clone(),
            ..Self::default()
        }
    }
    fn step(&mut self) -> io::Result<()> {
        self.steps += 1;
        if Clock::tick(&self.clock) == Tick::Goes {
            Ok(())
        } else {
            error(ErrorKind::Interrupted)
        }
    }
}

impl Registry for FakeRegistry {
    fn key(&self, key: &str) -> io::Result<Option<Key>> {
        let below = format!("{key}\\");
        let keys = self.keys.keys().filter(|k| k.starts_with(&below)).count();
        Ok(self.keys.get(key).map(|values| Key {
            values: values.clone(),
            keys,
        }))
    }
    fn set(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()> {
        // the key is there before its value
        self.step()?;
        self.keys.entry(key.into()).or_default();
        self.step()?;
        self.keys
            .entry(key.into())
            .or_default()
            .insert(name.into(), value.clone());
        Ok(())
    }
    fn remove_value(&mut self, key: &str, name: &str) -> io::Result<()> {
        self.step()?;
        let removed = self.keys.get_mut(key).and_then(|k| k.remove(name));
        removed
            .map(|_| ())
            .ok_or_else(|| ErrorKind::NotFound.into())
    }
    fn remove_key(&mut self, key: &str) -> io::Result<()> {
        match self.key(key)? {
            None => return error(ErrorKind::NotFound),
            Some(found) if !found.is_empty() => return error(ErrorKind::DirectoryNotEmpty),
            Some(_) => {}
        }
        self.step()?;
        self.keys.remove(key);
        Ok(())
    }
    fn environment_changed(&mut self) {
        self.told += 1;
    }
}
