//! Translate one presented frame. Keep at most two tree references, never
//! an unbounded queue of output while a reader is catching up.
use super::super::{
    Change, Event, common,
    tree::{Id, Node, Tree},
};
use super::{
    map::{self, View},
    wire::Message,
};
use crate::tab::access::{MAX_BYTES, MAX_EVENTS, changes};
use std::sync::{Arc, Mutex};
use xiu_term::access::Text;

pub(super) struct Frame {
    pub tree: Arc<Tree>,
    pub changes: Vec<Change>,
    pub events: Vec<Event>,
    pub origin: Option<(i32, i32)>,
}
#[derive(Default)]
pub(super) struct Pending(Mutex<Option<Frame>>);
impl Pending {
    pub fn post(&self, mut frame: Frame) {
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(older) = slot.take() {
            frame.changes = vec![Change::Everything, Change::Focus(frame.tree.focus)];
            if !older.events.is_empty()
                && frame
                    .tree
                    .document()
                    .is_some_and(|n| older.tree.document().is_some_and(|o| o.id == n.id))
            {
                frame.events = combine(older.events, frame.events);
            }
        }
        *slot = Some(frame)
    }
    pub fn take(&self) -> Option<Frame> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

// Offsets apply in delivery order. Preserve a short burst of edits while
// collapsing duplicate notifications about the final caret and selection.
fn combine(older: Vec<Event>, newer: Vec<Event>) -> Vec<Event> {
    let mut edits = Vec::new();
    let (mut caret, mut selection, mut bell) = (false, false, false);
    let mut bytes = 0;
    for e in older.into_iter().chain(newer) {
        match &e {
            Event::CaretMoved => caret = true,
            Event::SelectionChanged => selection = true,
            Event::Bell => bell = true,
            Event::FocusChanged(_) => (),
            Event::MuchOutput(_) => bytes = MAX_BYTES + 1,
            Event::TextInserted { text, .. } => {
                bytes += text.len();
                edits.push(e);
            }
            Event::TextRemoved { count, .. } => {
                bytes += count * 4;
                edits.push(e);
            }
        }
    }
    if bytes > MAX_BYTES || edits.len() > MAX_EVENTS - 3 {
        edits = vec![Event::MuchOutput("much output")];
    }
    edits.extend(caret.then_some(Event::CaretMoved));
    edits.extend(selection.then_some(Event::SelectionChanged));
    edits.extend(bell.then_some(Event::Bell));
    edits
}

const OBJECT: &str = "org.a11y.atspi.Event.Object";
const CACHE: &str = "org.a11y.atspi.Cache";
enum Data<'a> {
    Empty,
    Words(&'a str),
    Child(&'a str, Id),
}
#[derive(Default)]
struct Batch(Vec<Message>);
impl Batch {
    fn push(&mut self, m: Message) {
        if self.0.len() <= MAX_EVENTS * 8 {
            self.0.push(m)
        }
    }
    fn event(&mut self, id: Id, member: &str, detail: &str, a: i32, b: i32, data: Data<'_>) {
        let mut m = Message::signal(&map::path(id), OBJECT, member, "siiva{sv}");
        let body = &mut m.body;
        body.string(detail);
        body.i(a);
        body.i(b);
        match data {
            Data::Empty => {
                body.sig("i");
                body.i(0)
            }
            Data::Words(s) => {
                body.sig("s");
                body.string(s)
            }
            Data::Child(name, id) => {
                body.sig("(so)");
                body.object(name, &map::path(id))
            }
        }
        body.array(8, |_| {});
        self.push(m)
    }
    fn state(&mut self, id: Id, name: &str, on: bool) {
        self.event(id, "StateChanged", name, on.into(), 0, Data::Empty)
    }
    fn announce(&mut self, id: Id, text: &str) {
        self.event(id, "Announcement", "", 1, 0, Data::Words(text))
    }
    fn edits(&mut self, n: &Node, events: &[Event]) {
        let caret = n
            .line
            .as_ref()
            .map(|l| l.caret)
            .or_else(|| n.text.as_ref()?.content.caret);
        for e in events {
            match e {
                Event::TextRemoved { at, count } => self.event(
                    n.id,
                    "TextChanged",
                    "delete",
                    *at as i32,
                    *count as i32,
                    Data::Words(""),
                ),
                Event::TextInserted { at, text } => self.event(
                    n.id,
                    "TextChanged",
                    "insert",
                    *at as i32,
                    text.chars().count() as i32,
                    Data::Words(text),
                ),
                Event::CaretMoved => self.event(
                    n.id,
                    "TextCaretMoved",
                    "",
                    caret.map_or(-1, |v| v as i32),
                    0,
                    Data::Empty,
                ),
                Event::SelectionChanged => {
                    self.event(n.id, "TextSelectionChanged", "", 0, 0, Data::Empty)
                }
                Event::MuchOutput(_) => {
                    self.event(n.id, "VisibleDataChanged", "", 0, 0, Data::Empty)
                }
                _ => (),
            }
        }
    }
}
fn field(n: &Node) -> Text {
    let mut text = Text::default();
    text.text = n.value.clone().unwrap_or_default();
    if let Some(line) = &n.line {
        text.caret = Some(line.caret);
        if !line.selection.is_empty() {
            text.selection.push(line.selection.clone())
        }
    }
    text
}
impl View<'_> {
    pub fn signals(&self, old: Option<&Tree>, delta: &[Change], events: &[Event]) -> Vec<Message> {
        let t = self.tree;
        let mut out = Batch::default();
        let before = |id| old.and_then(|t| t.get(id));
        let root = t.root().id;
        let mut reset = old.is_none();
        for change in delta {
            match *change {
                Change::Everything => reset = true,
                Change::Order(id) => {
                    out.event(id, "ChildrenChanged", "reorder", -1, 0, Data::Empty)
                }
                Change::Added(id) | Change::Removed(id) => {
                    let add = matches!(change, Change::Added(_));
                    let Some(from) = (if add { Some(t) } else { old }) else {
                        continue;
                    };
                    let Some(n) = from.get(id) else { continue };
                    let Some(parent) = n.parent.filter(|p| t.get(*p).is_some()) else {
                        continue;
                    };
                    if add {
                        let mut m = Message::signal(
                            map::CACHE,
                            CACHE,
                            "AddAccessible",
                            "((so)(so)(so)iiassusau)",
                        );
                        self.item(&mut m.body, n);
                        out.push(m)
                    }
                    out.event(
                        parent,
                        "ChildrenChanged",
                        if add { "add" } else { "remove" },
                        map::index(from, n),
                        0,
                        Data::Child(&self.app.name, id),
                    );
                    if !add {
                        let mut m = Message::signal(map::CACHE, CACHE, "RemoveAccessible", "(so)");
                        m.body.object(&self.app.name, &map::path(id));
                        out.push(m)
                    }
                }
                Change::Name(id)
                | Change::Description(id)
                | Change::Message(id, _)
                | Change::Value(id) => {
                    let Some(n) = t.get(id) else { continue };
                    let (key, value) = match change {
                        Change::Description(_) => ("accessible-description", &*n.description),
                        Change::Value(_) => {
                            ("accessible-value", n.value.as_deref().unwrap_or_default())
                        }
                        _ => ("accessible-name", &*n.name),
                    };
                    let was = before(id);
                    if !matches!(change, Change::Value(_)) || was.is_none_or(|w| w.value != n.value)
                    {
                        out.event(
                            id,
                            "PropertyChange",
                            key,
                            0,
                            0,
                            Data::Words(if value.len() <= MAX_BYTES { value } else { "" }),
                        );
                    }
                    if matches!(change, Change::Message(..)) {
                        out.announce(id, &n.name)
                    }
                    if matches!(change, Change::Value(_))
                        && n.line.is_some()
                        && let Some(w) = was
                    {
                        let mut edits = Vec::new();
                        changes(&field(w), &field(n), &mut edits);
                        out.edits(n, &edits)
                    }
                }
                Change::State(id) => {
                    if let (Some(n), Some(w), Some(old)) = (t.get(id), before(id), old) {
                        for ((_, name, on), (_, _, was)) in
                            map::states(t, n).into_iter().zip(map::states(old, w))
                        {
                            if on != was && name != "focused" && name != "active" {
                                out.state(id, name, on);
                                if name == "selected"
                                    && on
                                    && let Some(parent) = n.parent
                                {
                                    out.event(parent, "SelectionChanged", "", 0, 0, Data::Empty)
                                }
                            }
                        }
                    }
                }
                Change::Focus(_) => (),
            }
        }
        if let Some(n) = t.document() {
            out.edits(n, events);
            common::announcements(n, events, |text, _| out.announce(n.id, &text));
        }
        if out.0.len() > MAX_EVENTS * 8 {
            out.0.clear();
            reset = true
        }
        if reset {
            out.event(root, "VisibleDataChanged", "", 0, 0, Data::Empty)
        }
        let was = old.and_then(|o| o.focus);
        if was.is_some() != t.focus.is_some() {
            out.state(root, "active", t.focus.is_some());
            let mut m = Message::signal(
                &map::path(root),
                "org.a11y.atspi.Event.Window",
                if t.focus.is_some() {
                    "Activate"
                } else {
                    "Deactivate"
                },
                "siiva{sv}",
            );
            m.body.string("");
            m.body.i(0);
            m.body.i(0);
            m.body.sig("i");
            m.body.i(0);
            m.body.array(8, |_| {});
            out.push(m)
        }
        if reset || was != t.focus || delta.iter().any(|c| matches!(c, Change::Focus(_))) {
            if let Some(id) = was.filter(|id| Some(*id) != t.focus) {
                out.state(id, "focused", false)
            }
            if let Some(id) = t.focus {
                out.state(id, "focused", true)
            }
        }
        out.0
    }
}
