//! A tab's bounded tables, each with its rule for when it is full: clusters, the cells' extras and links
//! (entries nothing on the screen refers to are collected).

use std::collections::HashMap;
use std::sync::Arc;

use crate::cell::Color;

/// At most this many code points in one cell: further marks are dropped and counted.
pub const CLUSTER_MAX: usize = 16;
/// At most this many clusters per tab, and this many bytes.
pub const CLUSTERS_MAX: usize = 65_536;
pub const CLUSTER_BYTES_MAX: usize = 1 << 20;
/// What a cluster costs beside its characters: its place in the table.
const CLUSTER_PLACE: usize = 16;
/// At most this many links per tab, and this many bytes of their addresses and ids.
pub const LINKS_MAX: usize = 4096;
pub const LINK_BYTES_MAX: usize = 1 << 20;
/// The cells' extras: a u16 index, 0 for none.
pub const EXTRAS_MAX: usize = u16::MAX as usize;

/// A free-list of slots: an index stays put while it is used, a freed slot is taken again.
#[derive(Debug)]
struct Slots<T> {
    items: Vec<Option<T>>,
    free: Vec<u32>,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        Slots {
            items: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<T> Slots<T> {
    fn live(&self) -> usize {
        self.items.len() - self.free.len()
    }

    fn held(&self) -> usize {
        self.items.capacity() * std::mem::size_of::<Option<T>>()
            + self.free.capacity() * std::mem::size_of::<u32>()
    }

    fn insert(&mut self, value: T) -> u32 {
        if let Some(i) = self.free.pop() {
            self.items[i as usize] = Some(value);
            i
        } else {
            self.items.push(Some(value));
            (self.items.len() - 1) as u32
        }
    }

    fn get(&self, i: u32) -> Option<&T> {
        self.items.get(i as usize).and_then(|v| v.as_ref())
    }

    fn remove(&mut self, i: u32) -> Option<T> {
        let v = self.items.get_mut(i as usize)?.take();
        if v.is_some() {
            self.free.push(i);
        }
        v
    }
}

/// The clusters of one tab: a character and the marks that joined it.
#[derive(Debug, Default)]
pub struct Clusters {
    slots: Slots<Box<[char]>>,
    bytes: usize,
}

impl Clusters {
    pub fn get(&self, i: u32) -> &[char] {
        self.slots.get(i).map(|b| &b[..]).unwrap_or(&[])
    }

    pub fn is_full(&self, len: usize) -> bool {
        self.slots.live() >= CLUSTERS_MAX
            || self.bytes + CLUSTER_PLACE + len * 4 > CLUSTER_BYTES_MAX
    }

    /// Adds a cluster, or None when the table is full.
    pub fn add(&mut self, chars: Box<[char]>) -> Option<u32> {
        if self.is_full(chars.len()) {
            return None;
        }
        self.bytes += CLUSTER_PLACE + chars.len() * 4;
        Some(self.slots.insert(chars))
    }

    pub fn len(&self) -> usize {
        self.slots.live()
    }

    /// What the table holds in memory: its clusters' characters and all its places, the free ones too.
    pub fn held(&self) -> usize {
        self.bytes - self.len() * CLUSTER_PLACE + self.slots.held()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Frees every cluster `used` does not hold; answers the bytes freed.
    pub fn collect(&mut self, used: &[bool]) -> usize {
        let before = self.bytes;
        for i in 0..self.slots.items.len() {
            if self.slots.items[i].is_some()
                && !used.get(i).copied().unwrap_or(false)
                && let Some(b) = self.slots.remove(i as u32)
            {
                self.bytes -= CLUSTER_PLACE + b.len() * 4;
            }
        }
        before - self.bytes
    }

    pub fn capacity_index(&self) -> usize {
        self.slots.items.len()
    }

    pub fn clear(&mut self) {
        *self = Clusters::default();
    }
}

/// A link a program wrote (OSC 8): its address, and the `id=` that groups its cells, if any.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Link {
    pub id: Option<Arc<str>>,
    pub uri: Arc<str>,
}

impl Link {
    /// The bytes its strings hold, for the caps.
    pub fn bytes(&self) -> usize {
        self.uri.len() + self.id.as_ref().map_or(0, |i| i.len())
    }
}

/// The tab's links, at most [`LINKS_MAX`]. Index 0 is "no link"; the id a cell holds is the slot plus one.
#[derive(Debug, Default)]
pub struct Links {
    slots: Slots<Link>,
    by: HashMap<Link, u16>,
    bytes: usize,
}

impl Links {
    pub fn get(&self, id: u16) -> Option<&Link> {
        id.checked_sub(1).and_then(|i| self.slots.get(i as u32))
    }

    /// The id of `link`, added when new; None when the table is full.
    pub fn intern(&mut self, link: Link) -> Option<u16> {
        if let Some(&id) = self.by.get(&link) {
            return Some(id);
        }
        if self.slots.live() >= LINKS_MAX || self.bytes + link.bytes() > LINK_BYTES_MAX {
            return None;
        }
        self.bytes += link.bytes();
        let id = self.slots.insert(link.clone()) as u16 + 1;
        self.by.insert(link, id);
        Some(id)
    }

    pub fn len(&self) -> usize {
        self.slots.live()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// What the table holds in memory: its links' strings and all its places. The index beside them has as many.
    pub fn held(&self) -> usize {
        self.bytes + self.slots.held()
    }

    /// The bytes its links' strings hold.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Frees every link `used` does not hold; answers how many went.
    pub fn collect(&mut self, used: &[bool]) -> usize {
        let mut freed = 0;
        for i in 0..self.slots.items.len() {
            let id = i + 1;
            if self.slots.items[i].is_some()
                && !used.get(id).copied().unwrap_or(false)
                && let Some(l) = self.slots.remove(i as u32)
            {
                self.bytes -= l.bytes();
                self.by.remove(&l);
                freed += 1;
            }
        }
        freed
    }

    pub fn id_bound(&self) -> usize {
        self.slots.items.len() + 1
    }

    pub fn clear(&mut self) {
        *self = Links::default();
    }
}

/// What few cells carry beyond their colours: an underline colour and a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Extra {
    pub ul: Color,
    pub link: u16,
}

/// The cells' extras. Index 0 is "none".
#[derive(Debug, Default)]
pub struct Extras {
    slots: Slots<Extra>,
    by: HashMap<Extra, u16>,
}

impl Extras {
    pub fn get(&self, i: u16) -> Extra {
        i.checked_sub(1)
            .and_then(|i| self.slots.get(i as u32))
            .copied()
            .unwrap_or(Extra {
                ul: Color::DEFAULT,
                link: 0,
            })
    }

    /// The index of `e` (0 when it is "none"); None when the table is full.
    pub fn intern(&mut self, e: Extra) -> Option<u16> {
        if e.ul == Color::DEFAULT && e.link == 0 {
            return Some(0);
        }
        if let Some(&i) = self.by.get(&e) {
            return Some(i);
        }
        if self.slots.live() >= EXTRAS_MAX - 1 {
            return None;
        }
        let i = self.slots.insert(e) as u16 + 1;
        self.by.insert(e, i);
        Some(i)
    }

    pub fn len(&self) -> usize {
        self.slots.live()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn index_bound(&self) -> usize {
        self.slots.items.len() + 1
    }

    /// Frees the entries `used` does not hold; returns how many went.
    pub fn collect(&mut self, used: &[bool]) -> usize {
        let mut freed = 0;
        for i in 0..self.slots.items.len() {
            if self.slots.items[i].is_some()
                && !used.get(i + 1).copied().unwrap_or(false)
                && let Some(e) = self.slots.remove(i as u32)
            {
                self.by.remove(&e);
                freed += 1;
            }
        }
        freed
    }

    pub fn clear(&mut self) {
        *self = Extras::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_fill_then_refuse_and_collect_frees() {
        let mut l = Links::default();
        for i in 0..LINKS_MAX {
            assert!(
                l.intern(Link {
                    id: None,
                    uri: format!("https://h/{i}").into()
                })
                .is_some()
            );
        }
        assert_eq!(
            l.intern(Link {
                id: None,
                uri: "https://h/new".into()
            }),
            None
        );
        // the same link again needs no slot
        assert_eq!(
            l.intern(Link {
                id: None,
                uri: "https://h/0".into()
            }),
            Some(1)
        );
        let mut used = vec![false; l.id_bound()];
        used[1] = true;
        l.collect(&used);
        assert_eq!(l.len(), 1);
        assert!(
            l.intern(Link {
                id: None,
                uri: "https://h/new".into()
            })
            .is_some()
        );
    }

    #[test]
    fn clusters_bounded_by_count_and_bytes() {
        let mut c = Clusters::default();
        let mut n = 0;
        while c.add(vec!['a'; CLUSTER_MAX].into_boxed_slice()).is_some() {
            n += 1;
        }
        assert_eq!(n, CLUSTER_BYTES_MAX / (16 + CLUSTER_MAX * 4));
        c.collect(&[]);
        assert!(c.is_empty());
    }
}
