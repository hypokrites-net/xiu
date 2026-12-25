//! The window as a screen reader is told of it: one tree of plain nodes, the same on every
//! system. A frame's tree never changes once it is published, so a provider may read it from any
//! thread. Nothing here has a Debug form: a tree holds what is on the screen.
use crate::tab::{
    access::{MAX_EVENTS, Snapshot},
    scroll::Motion,
};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use xiu_core::scene::Point;

use super::Key;

/// Names a node for as long as what it stands for lives. Never used again after that.
pub(crate) type Id = u64;
/// The upper left corner, and the lower right one, which is outside. Physical window pixels.
pub(crate) type Area = (Point, Point);

/// The longest name or description, in characters.
pub(crate) const MAX_NAME: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Window,
    Button,
    #[cfg_attr(
        not(feature = "page"),
        allow(dead_code, reason = "only pages have one")
    )]
    Link,
    #[cfg_attr(
        not(feature = "page"),
        allow(dead_code, reason = "only pages have one")
    )]
    Image,
    #[cfg_attr(
        not(feature = "page"),
        allow(dead_code, reason = "only pages have one")
    )]
    List,
    /// Is on or off.
    Switch,
    TabList,
    Tab,
    /// The text of a terminal, of Root or of a page.
    Document,
    /// One line that is edited.
    Field,
    Menu,
    MenuItem,
    /// A question or a notice that waits for an answer.
    Dialog,
    /// The preferences and the keyboard page, in place of the terminal.
    Page,
    /// Has a name and a value, and opens or changes when pressed.
    Setting,
    /// One of several that exclude each other.
    Choice,
    Label,
    /// To be read out when it comes or changes.
    Message,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct State {
    pub disabled: bool,
    pub selected: Option<bool>,
    pub checked: Option<bool>,
    pub busy: bool,
    pub ended: bool,
    pub failed: bool,
    /// Nothing behind it takes keys.
    pub modal: bool,
    /// A field that shows dots. Its value is never in the tree.
    pub password: bool,
    /// Opens a menu.
    pub expands: bool,
    pub expanded: Option<bool>,
}

/// What may be asked of a node. See [`Action`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Allows(u8);

impl Allows {
    pub const NONE: Self = Self(0);
    pub const PRESS: Self = Self(1);
    pub const SELECT: Self = Self(2);
    pub const FOCUS: Self = Self(4);
    pub const SET_VALUE: Self = Self(8);
    pub const SCROLL: Self = Self(16);
    pub const RANGE: Self = Self(32);

    pub fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn when(self, on: bool) -> Self {
        if on { self } else { Self::NONE }
    }
}

impl std::ops::BitOr for Allows {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

#[allow(dead_code, reason = "the native adapters ask")]
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Action {
    Press,
    Select,
    Focus,
    SetValue(String),
    /// Positive lines are up, as for a terminal's own keys.
    Scroll(Motion),
    TextRange(TextRange),
}

impl Action {
    pub fn kind(&self) -> Allows {
        match self {
            Self::Press => Allows::PRESS,
            Self::Select => Allows::SELECT,
            Self::Focus => Allows::FOCUS,
            Self::SetValue(_) => Allows::SET_VALUE,
            Self::Scroll(_) => Allows::SCROLL,
            Self::TextRange(_) => Allows::RANGE,
        }
    }
}

/// A range always travels with the text it addressed. Never format this for a log.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct TextRange {
    pub at: Range<usize>,
    pub source: Source,
    pub op: RangeOp,
}

#[derive(Clone)]
pub(crate) enum Source {
    Field(Arc<str>),
    Screen(Arc<Snapshot>),
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Field(a), Self::Field(b)) => a == b,
            (Self::Screen(a), Self::Screen(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}
impl Eq for Source {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RangeOp {
    Select,
    Add,
    #[cfg_attr(
        not(target_os = "linux"),
        allow(dead_code, reason = "AT-SPI SetSelection")
    )]
    Replace,
    Remove,
    Reveal {
        top: bool,
    },
}

/// The caret and the selection in a field's value, in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub caret: usize,
    pub selection: Range<usize>,
}

#[derive(Clone)]
pub(crate) struct Node {
    pub id: Id,
    pub role: Role,
    pub name: String,
    pub value: Option<String>,
    pub description: String,
    pub shortcut: Option<&'static str>,
    pub state: State,
    /// None while it is not in sight, though it is there.
    pub area: Option<Area>,
    pub parent: Option<Id>,
    /// In reading order.
    pub children: Vec<Id>,
    pub allows: Allows,
    /// Of a field.
    pub line: Option<Line>,
    pub glyphs: Vec<(Range<usize>, Area)>,
    /// Of a document or a page: the text with its geometry.
    pub text: Option<Arc<Snapshot>>,
}

impl Node {
    pub fn new(role: Role, name: &str) -> Self {
        Self {
            id: 0,
            role,
            name: clip(name),
            value: None,
            description: String::new(),
            shortcut: None,
            state: State::default(),
            area: None,
            parent: None,
            children: Vec::new(),
            allows: Allows::NONE,
            line: None,
            glyphs: Vec::new(),
            text: None,
        }
    }

    pub fn describe(&mut self, text: &str) {
        self.description = clip(text);
    }
}

fn clip(text: &str) -> String {
    let end = text
        .char_indices()
        .nth(MAX_NAME)
        .map_or(text.len(), |(i, _)| i);
    text[..end].into()
}

/// The nodes of a frame before they have ids, each after its parent.
#[derive(Default)]
pub(super) struct Draft {
    nodes: Vec<(Key, Option<usize>, Node)>,
    pub focus: Option<Key>,
}

impl Draft {
    pub fn add(&mut self, parent: Option<usize>, key: Key, node: Node) -> usize {
        self.nodes.push((key, parent, node));
        self.nodes.len() - 1
    }

    pub fn build(self, mut id: impl FnMut(Key) -> Id) -> Tree {
        let ids: Vec<_> = self.nodes.iter().map(|(key, ..)| id(*key)).collect();
        let mut tree = Tree {
            focus: self
                .focus
                .and_then(|key| self.nodes.iter().position(|(k, ..)| *k == key))
                .map(|i| ids[i]),
            at: ids.iter().enumerate().map(|(i, id)| (*id, i)).collect(),
            nodes: Vec::with_capacity(ids.len()),
            keys: Vec::with_capacity(ids.len()),
        };
        for (i, (key, parent, mut node)) in self.nodes.into_iter().enumerate() {
            node.id = ids[i];
            node.parent = parent.map(|p| ids[p]);
            if let Some(p) = parent {
                tree.nodes[p].children.push(ids[i]);
            }
            tree.nodes.push(node);
            tree.keys.push(key);
        }
        tree
    }
}

#[derive(Clone)]
pub(crate) struct Tree {
    /// The window first, and each node before its children.
    pub nodes: Vec<Node>,
    /// The node that gets the keys. None while another window does.
    pub focus: Option<Id>,
    keys: Vec<Key>,
    /// Where each node is. A page has thousands.
    at: HashMap<Id, usize>,
}

#[allow(dead_code, reason = "adapter query surface")]
impl Tree {
    pub fn get(&self, id: Id) -> Option<&Node> {
        self.at.get(&id).map(|&i| &self.nodes[i])
    }

    pub fn root(&self) -> &Node {
        &self.nodes[0]
    }

    pub(super) fn key(&self, id: Id) -> Option<(Key, &Node)> {
        let i = *self.at.get(&id)?;
        Some((self.keys[i], &self.nodes[i]))
    }

    /// The front node at a point: panels are after what they cover, and children after their
    /// parent. A tab's close button has no place of its own, so its point is the tab's.
    pub fn hit(&self, (x, y): Point) -> Option<Id> {
        self.nodes
            .iter()
            .zip(&self.keys)
            .rev()
            .filter(|(_, key)| !matches!(key, Key::CloseTab(_)))
            .find(|(n, _)| {
                n.area.is_some_and(|((left, top), (right, bottom))| {
                    left <= x && x < right && top <= y && y < bottom
                })
            })
            .map(|(n, _)| n.id)
    }

    /// The node whose text the text events are about.
    pub fn document(&self) -> Option<&Node> {
        self.nodes.iter().find(|n| n.text.is_some())
    }

    /// The whole tree in words, for tests and for comparing what a provider makes of it.
    pub fn as_text(&self) -> String {
        let mut out = String::new();
        let mut depth = HashMap::new();
        for n in &self.nodes {
            let d = n.parent.map_or(0, |p| depth[&p] + 1);
            depth.insert(n.id, d);
            out.push_str(&"  ".repeat(d));
            if self.focus == Some(n.id) {
                out.push('>');
            }
            out.push_str(&format!("{:?} {:?}", n.role, n.name));
            if let Some(value) = &n.value {
                out.push_str(&format!(" = {value:?}"));
            }
            if let Some(line) = &n.line {
                out.push_str(&format!(" at {}", line.caret));
                if !line.selection.is_empty() {
                    out.push_str(&format!(" selected {:?}", line.selection));
                }
            }
            if !n.description.is_empty() {
                out.push_str(&format!(" ({})", n.description));
            }
            if let Some(keys) = n.shortcut {
                out.push_str(&format!(" <{keys}>"));
            }
            let s = n.state;
            for (on, word) in [
                (s.disabled, "disabled"),
                (s.selected == Some(true), "selected"),
                (s.checked == Some(true), "on"),
                (s.checked == Some(false), "off"),
                (s.busy, "busy"),
                (s.ended, "ended"),
                (s.failed, "failed"),
                (s.modal, "modal"),
                (s.password, "password"),
                (s.expands, "opens"),
                (s.expanded == Some(true), "expanded"),
                (n.area.is_none(), "unseen"),
                (n.allows.has(Allows::PRESS), "+press"),
                (n.allows.has(Allows::SELECT), "+select"),
                (n.allows.has(Allows::FOCUS), "+focus"),
                (n.allows.has(Allows::SET_VALUE), "+set"),
                (n.allows.has(Allows::SCROLL), "+scroll"),
            ] {
                if on {
                    out.push(' ');
                    out.push_str(word);
                }
            }
            if let Some(text) = &n.text {
                if let Some(r) = text.reach {
                    out.push_str(&format!(
                        " rows {}..{} of {}",
                        r.first,
                        r.first + r.shown,
                        r.total
                    ));
                }
                out.push_str(&format!(" text {:?}", text.content.text.trim_end()));
            }
            out.push('\n');
        }
        out
    }

    /// Root draws selection markers in its document. When only the line's
    /// selection moves, report the field event once, without reading the
    /// marked copy back as new program output.
    pub(super) fn input_selection_changed(&self, old: &Tree) -> bool {
        let Some(input) = self
            .keys
            .iter()
            .position(|k| *k == Key::Input)
            .map(|i| &self.nodes[i])
        else {
            return false;
        };
        old.get(input.id)
            .is_some_and(|was| was.value == input.value && was.line != input.line)
    }

    /// The tree without text of a terminal, and without a focus: what is left of a frame once
    /// its tab or its window is no longer in front.
    pub(super) fn withdrawn(&self) -> Self {
        let mut tree = self.clone();
        tree.focus = None;
        for n in &mut tree.nodes {
            n.text = None;
            n.allows.0 &= !Allows::RANGE.0;
        }
        tree
    }
}

/// What a reader is to be told after a frame. Text events are apart, in
/// [`crate::tab::access::Event`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    /// The node, with everything under it.
    Added(Id),
    /// The node, with everything under it. It is not in the tree any more.
    Removed(Id),
    /// The children of the node stand in another order.
    Order(Id),
    Name(Id),
    Description(Id),
    Value(Id),
    State(Id),
    /// Words to read out at once.
    Message(Id, String),
    Focus(Option<Id>),
    /// Too much at once: read the tree again.
    Everything,
}

/// Adds what is new since `old` to `out`, which a reader may not have taken yet. The last change
/// of the focus stands at the end, and there are never more than [`MAX_EVENTS`].
pub(super) fn changes(old: &Tree, new: &Tree, out: &mut Vec<Change>) {
    let before: HashMap<Id, &Node> = old.nodes.iter().map(|n| (n.id, n)).collect();
    let after: HashMap<Id, &Node> = new.nodes.iter().map(|n| (n.id, n)).collect();
    let refocused = (old.focus != new.focus || out.iter().any(|c| matches!(c, Change::Focus(_))))
        .then_some(Change::Focus(new.focus));
    out.retain(|c| !matches!(c, Change::Focus(_)));
    let mut push = |change| {
        if out.first() == Some(&Change::Everything) || out.contains(&change) {
            return;
        }
        if out.len() + 1 >= MAX_EVENTS {
            out.clear();
            out.push(Change::Everything);
        } else {
            out.push(change);
        }
    };
    for n in &old.nodes {
        if !after.contains_key(&n.id) && n.parent.is_none_or(|p| after.contains_key(&p)) {
            push(Change::Removed(n.id));
        }
    }
    for n in &new.nodes {
        let message = || Change::Message(n.id, n.name.clone());
        let Some(was) = before.get(&n.id) else {
            if n.parent.is_none_or(|p| before.contains_key(&p)) {
                push(Change::Added(n.id));
            }
            if n.role == Role::Message {
                push(message());
            }
            continue;
        };
        if was.name != n.name {
            push(if n.role == Role::Message {
                message()
            } else {
                Change::Name(n.id)
            });
        }
        if was.description != n.description {
            push(Change::Description(n.id));
        }
        if was.value != n.value || was.line != n.line {
            push(Change::Value(n.id));
        }
        if was.state != n.state {
            push(Change::State(n.id));
        }
        if was.children != n.children {
            let kept = |children: &[Id], other: &HashMap<Id, &Node>| -> Vec<Id> {
                let still = |id: &Id| other.contains_key(id);
                children.iter().copied().filter(still).collect()
            };
            if kept(&was.children, &after) != kept(&n.children, &before) {
                push(Change::Order(n.id));
            }
        }
    }
    out.extend(refocused);
}
