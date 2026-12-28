//! A made-up place for the tests: a tree in memory, by itself or behind a made-up server.
use super::source::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Node {
    Folder,
    File(Vec<u8>),
    Link,
}

#[derive(Default)]
pub(crate) struct Inside {
    pub nodes: BTreeMap<Vec<u8>, Node>,
    /// What the list of each folder has beside what is there.
    pub lies: Vec<Entry>,
    /// The connection goes when so many bytes were written.
    pub breaks: Option<usize>,
    pub broken: bool,
    /// The bytes that were written, and what was asked in words.
    pub written: usize,
    pub asked: Vec<String>,
    /// Reading ends here, whatever the size says.
    pub short: Option<u64>,
    /// Another disk begins at this folder.
    pub disk: Option<Vec<u8>>,
    pub time: i64,
    /// Nobody is let in until the system has asked who it is. `Some(false)` when its question is answered with no.
    pub wants_name: Option<bool>,
    /// What goes on while the window of the system is open.
    pub window: Option<Box<dyn FnOnce() + Send>>,
}

#[derive(Clone, Default)]
pub(crate) struct Tree(Arc<Mutex<Inside>>);

impl Tree {
    /// A path that ends in `/` is a folder, `a -> ` a link, and any other a file with its own path in it.
    pub(crate) fn new(paths: &[&str]) -> Self {
        let tree = Self::default();
        let mut inside = tree.get();
        inside.nodes.insert(b"/".to_vec(), Node::Folder);
        for path in paths {
            let (path, node) = match (path.strip_suffix('/'), path.strip_suffix(" -> ")) {
                (Some(path), _) => (path, Node::Folder),
                (_, Some(path)) => (path, Node::Link),
                _ => (*path, Node::File(path.as_bytes().to_vec())),
            };
            inside.nodes.insert(path.into(), node);
        }
        drop(inside);
        tree
    }

    pub(crate) fn get(&self) -> MutexGuard<'_, Inside> {
        self.0.lock().unwrap()
    }

    pub(crate) fn link(&self, address: &str) -> Link {
        Link::new(Box::new(self.clone()), address)
    }

    pub(crate) fn put(&self, path: &str, bytes: &[u8]) {
        let node = Node::File(bytes.to_vec());
        self.get().nodes.insert(path.into(), node);
    }

    pub(crate) fn file(&self, path: &str) -> Option<Vec<u8>> {
        match self.get().nodes.get(path.as_bytes()) {
            Some(Node::File(bytes)) => Some(bytes.clone()),
            _ => None,
        }
    }

    /// Everything but the top, in order.
    pub(crate) fn paths(&self) -> Vec<String> {
        let inside = self.get();
        let paths = inside.nodes.keys().skip(1);
        paths
            .map(|p| String::from_utf8_lossy(p).into_owned())
            .collect()
    }

    fn ask(&self, what: &str, path: &[u8]) -> Done<MutexGuard<'_, Inside>> {
        let mut inside = self.get();
        if inside.broken {
            return Err(Fault::lost());
        }
        let path = String::from_utf8_lossy(path).into_owned();
        inside.asked.push(format!("{what} {path}"));
        Ok(inside)
    }
}

fn missing() -> Fault {
    std::io::Error::from(std::io::ErrorKind::NotFound).into()
}

fn exists() -> Fault {
    std::io::Error::from(std::io::ErrorKind::AlreadyExists).into()
}

fn entry(name: &[u8], node: &Node, time: i64) -> Entry {
    Entry {
        name: name.to_vec(),
        kind: match node {
            Node::Folder => Kind::Folder,
            Node::File(_) => Kind::File,
            Node::Link => Kind::Link,
        },
        size: match node {
            Node::File(bytes) => Some(bytes.len() as u64),
            _ => None,
        },
        time: Some(time),
        rights: Some(0o644),
        hidden: name.starts_with(b"."),
    }
}

impl Source for Tree {
    fn first(&mut self) -> Done<Vec<u8>> {
        Ok(b"/".to_vec())
    }

    fn list(&mut self, path: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        let inside = self.ask("list", path)?;
        if inside.wants_name.is_some() {
            return Err(Fault::new(Why::Login, "Who are you?"));
        }
        if inside.nodes.get(path) != Some(&Node::Folder) {
            return Err(missing());
        }
        let own = |(at, node): (&Vec<u8>, &Node)| {
            let (folder, name) = split(at)?;
            (folder == path).then(|| entry(name, node, inside.time))
        };
        let mut all: Vec<_> = inside.nodes.iter().filter_map(own).collect();
        all.extend(inside.lies.clone());
        drop(inside);
        each(all);
        Ok(())
    }

    fn facts(&mut self, path: &[u8]) -> Done<Entry> {
        let inside = self.ask("facts", path)?;
        let node = inside.nodes.get(path).ok_or_else(missing)?;
        let name = split(path).map_or(path, |(_, name)| name);
        Ok(entry(name, node, inside.time))
    }

    fn read(&mut self, path: &[u8], at: u64, most: usize) -> Done<Vec<u8>> {
        let inside = self.ask("read", path)?;
        let Some(Node::File(bytes)) = inside.nodes.get(path) else {
            return Err(missing());
        };
        let end = inside.short.unwrap_or(u64::MAX).min(bytes.len() as u64) as usize;
        let from = (at as usize).min(end);
        Ok(bytes[from..end.min(from + most)].to_vec())
    }

    fn make_file(&mut self, path: &[u8]) -> Done<()> {
        let mut inside = self.ask("make", path)?;
        if inside.nodes.contains_key(path) {
            return Err(exists());
        }
        inside.nodes.insert(path.to_vec(), Node::File(Vec::new()));
        Ok(())
    }

    fn write(&mut self, path: &[u8], at: u64, bytes: &[u8]) -> Done<()> {
        let mut inside = self.ask("write", path)?;
        if inside.breaks.is_some_and(|most| inside.written >= most) {
            inside.broken = true;
            return Err(Fault::lost());
        }
        inside.written += bytes.len();
        let Some(Node::File(whole)) = inside.nodes.get_mut(path) else {
            return Err(missing());
        };
        whole.resize((at as usize + bytes.len()).max(whole.len()), 0);
        whole[at as usize..at as usize + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    fn close(&mut self) -> Done<()> {
        Ok(())
    }

    fn make_folder(&mut self, path: &[u8]) -> Done<()> {
        let mut inside = self.ask("folder", path)?;
        if inside.nodes.contains_key(path) {
            return Err(exists());
        }
        inside.nodes.insert(path.to_vec(), Node::Folder);
        Ok(())
    }

    fn rename(&mut self, from: &[u8], to: &[u8]) -> Done<()> {
        let mut inside = self.ask("rename", from)?;
        if inside.nodes.contains_key(to) {
            return Err(exists());
        }
        if let Some(disk) = &inside.disk
            && within(from, disk, false) != within(to, disk, false)
        {
            return Err(std::io::Error::from(std::io::ErrorKind::CrossesDevices).into());
        }
        let node = inside.nodes.remove(from).ok_or_else(missing)?;
        inside.nodes.insert(to.to_vec(), node);
        let inner: Vec<_> = inside
            .nodes
            .keys()
            .filter(|p| within(p, from, false))
            .cloned()
            .collect();
        for path in inner {
            let node = inside.nodes.remove(&path).unwrap();
            inside
                .nodes
                .insert([to, &path[from.len()..]].concat(), node);
        }
        Ok(())
    }

    fn delete(&mut self, path: &[u8], folder: bool) -> Done<()> {
        let mut inside = self.ask("delete", path)?;
        let node = inside.nodes.get(path).ok_or_else(missing)?;
        if folder != (*node == Node::Folder) {
            return Err(Fault::other("wrong kind"));
        }
        if inside
            .nodes
            .keys()
            .any(|p| p != path && within(p, path, false))
        {
            return Err(Fault::other("The folder is not empty."));
        }
        inside.nodes.remove(path);
        Ok(())
    }

    fn room(&mut self, _: &[u8]) -> Option<u64> {
        Some(5_000_000_000)
    }

    fn signer(&mut self, path: &[u8]) -> Done<Signer> {
        drop(self.ask("sign", path)?);
        let tree = self.clone();
        Ok(Box::new(move || {
            let open = tree.get().window.take();
            if let Some(open) = open {
                open();
            }
            let mut inside = tree.get();
            match inside.wants_name {
                Some(true) => {
                    inside.wants_name = None;
                    Ok(())
                }
                _ => Err(Fault::other("Nobody answered.")),
            }
        }))
    }
}
