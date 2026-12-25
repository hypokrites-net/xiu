//! The tree in the terms of UI Automation: control types, properties, patterns and events. Plain
//! data without a system call, so it is built and tested on every system. The numbers are those
//! of Windows; a test there compares them with its headers.
use super::Key;
#[cfg(windows)]
pub(super) use super::common::selected;
use super::common::{self, announcements, children};
pub(super) use super::common::{parent, value};
use super::tree::{Allows, Change, Id, Node, Role, Tree};
use crate::tab::access::Event;
use xiu_core::controls::Symbol;

pub(super) mod id {
    pub const BUTTON: i32 = 50000;
    pub const LINK: i32 = 50005;
    pub const IMAGE: i32 = 50006;
    pub const LIST: i32 = 50008;
    pub const EDIT: i32 = 50004;
    pub const MENU: i32 = 50009;
    pub const MENU_ITEM: i32 = 50011;
    pub const RADIO: i32 = 50013;
    pub const TAB: i32 = 50018;
    pub const TAB_ITEM: i32 = 50019;
    pub const TEXT: i32 = 50020;
    pub const DOCUMENT: i32 = 50030;
    pub const WINDOW: i32 = 50032;
    pub const PANE: i32 = 50033;

    pub const CONTROL_TYPE: i32 = 30003;
    pub const LOCALIZED_TYPE: i32 = 30004;
    pub const NAME: i32 = 30005;
    pub const ACCELERATOR: i32 = 30006;
    pub const HAS_FOCUS: i32 = 30008;
    pub const FOCUSABLE: i32 = 30009;
    pub const ENABLED: i32 = 30010;
    pub const PASSWORD: i32 = 30019;
    pub const OFFSCREEN: i32 = 30022;
    pub const FRAMEWORK: i32 = 30024;
    pub const VALUE: i32 = 30045;
    pub const IS_SELECTED: i32 = 30079;
    pub const TOGGLE_STATE: i32 = 30086;
    pub const VALID: i32 = 30103;
    pub const LIVE: i32 = 30135;
    pub const POSITION: i32 = 30152;
    pub const SET_SIZE: i32 = 30153;
    pub const DESCRIPTION: i32 = 30159;
    pub const DIALOG: i32 = 30174;

    pub const FOCUSED: i32 = 20005;
    pub const ITEM_SELECTED: i32 = 20012;
    pub const TEXT_SELECTION: i32 = 20014;
    pub const TEXT_CHANGED: i32 = 20015;
    pub const LIVE_CHANGED: i32 = 20024;

    pub const INVALIDATED: i32 = 2;
    pub const REORDERED: i32 = 5;

    pub const READ_ONLY: i32 = 40015;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Pattern {
    Selection,
    Value,
    Scroll,
    Invoke,
    Window,
    SelectionItem,
    Text,
    Toggle,
    Text2,
}

impl Pattern {
    pub const ALL: [(i32, Self); 9] = [
        (10000, Self::Invoke),
        (10001, Self::Selection),
        (10002, Self::Value),
        (10004, Self::Scroll),
        (10009, Self::Window),
        (10010, Self::SelectionItem),
        (10014, Self::Text),
        (10015, Self::Toggle),
        (10024, Self::Text2),
    ];

    pub fn of(id: i32) -> Option<Self> {
        Self::ALL.iter().find(|(n, _)| *n == id).map(|(_, p)| *p)
    }
}

/// Whether a node has a pattern. A switched off button still is one: what it may do now is in
/// [`Node::allows`].
pub(super) fn offers(tree: &Tree, node: &Node, pattern: Pattern) -> bool {
    match pattern {
        Pattern::Invoke => matches!(
            node.role,
            Role::Button | Role::Link | Role::MenuItem | Role::Setting
        ),
        Pattern::Toggle => node.role == Role::Switch,
        Pattern::SelectionItem => matches!(node.role, Role::Tab | Role::Choice),
        Pattern::Selection => common::selection_container(tree, node),
        Pattern::Value => value(node).is_some(),
        Pattern::Scroll => node.allows.has(Allows::SCROLL),
        Pattern::Window => matches!(node.role, Role::Window | Role::Dialog),
        Pattern::Text | Pattern::Text2 => common::has_text(node),
    }
}

/// The window's own button for `symbol`.
pub(super) fn control(tree: &Tree, symbol: Symbol) -> Option<&Node> {
    tree.nodes
        .iter()
        .find(|n| matches!(tree.key(n.id), Some((Key::Control(s), _)) if s == symbol))
}

#[derive(Clone, PartialEq)]
pub(super) enum Value {
    Bool(bool),
    Int(i32),
    Text(String),
    /// Words of Windows' own for "there is no such thing here".
    NotSupported,
}

fn control_type(tree: &Tree, node: &Node) -> i32 {
    match node.role {
        // A dialog is a window that says it is one.
        Role::Window | Role::Dialog => id::WINDOW,
        Role::Switch if common::menu_switch(tree, node) => id::MENU_ITEM,
        Role::Button | Role::Switch | Role::Setting => id::BUTTON,
        Role::Link => id::LINK,
        Role::Image => id::IMAGE,
        Role::List => id::LIST,
        Role::TabList => id::TAB,
        Role::Tab => id::TAB_ITEM,
        Role::Document => id::DOCUMENT,
        Role::Field => id::EDIT,
        Role::Menu => id::MENU,
        Role::MenuItem => id::MENU_ITEM,
        Role::Page if node.text.is_some() => id::DOCUMENT,
        Role::Page => id::PANE,
        Role::Choice => id::RADIO,
        Role::Label | Role::Message => id::TEXT,
    }
}

/// What is said of a node, or none where Windows' own answer is right.
pub(super) fn property(tree: &Tree, node: &Node, property: i32) -> Option<Value> {
    let focused = tree.focus == Some(node.id);
    let text = |s: &str| (!s.is_empty()).then(|| Value::Text(s.into()));
    Some(match property {
        id::CONTROL_TYPE => Value::Int(control_type(tree, node)),
        id::LOCALIZED_TYPE => match node.role {
            Role::Document => Value::Text("terminal".into()),
            _ => return None,
        },
        id::NAME => Value::Text(node.name.clone()),
        id::DESCRIPTION => return text(&node.description),
        id::ACCELERATOR => return node.shortcut.and_then(text),
        id::HAS_FOCUS => Value::Bool(focused),
        id::FOCUSABLE => Value::Bool(focused || node.allows.has(Allows::FOCUS)),
        id::ENABLED => Value::Bool(!node.state.disabled),
        id::OFFSCREEN => Value::Bool(node.area.is_none()),
        id::FRAMEWORK => Value::Text("Xiu".into()),
        id::PASSWORD => Value::Bool(node.state.password),
        id::DIALOG => Value::Bool(node.role == Role::Dialog),
        id::VALID if node.role == Role::Field => Value::Bool(!node.state.failed),
        id::LIVE if node.role == Role::Message => Value::Int(1),
        id::POSITION | id::SET_SIZE => {
            let (at, size) = place_in_set(tree, node)?;
            Value::Int(if property == id::POSITION { at } else { size })
        }
        id::VALUE => Value::Text(value(node)?.into()),
        id::IS_SELECTED => Value::Bool(node.state.selected?),
        id::TOGGLE_STATE => Value::Int(node.state.checked?.into()),
        _ => return None,
    })
}

/// Which of how many it is, from one, among tabs, the items of a menu or choices.
fn place_in_set(tree: &Tree, node: &Node) -> Option<(i32, i32)> {
    let of = parent(tree, node)?;
    let alike = |n: &&Node| match of.role {
        Role::Menu | Role::TabList => true,
        _ => node.role == Role::Choice && n.role == Role::Choice,
    };
    let all: Vec<_> = children(tree, of).filter(alike).map(|n| n.id).collect();
    let at = all.iter().position(|id| *id == node.id)?;
    Some((at as i32 + 1, all.len() as i32))
}

/// What is raised after a frame.
pub(super) enum Signal {
    Event(Id, i32),
    Property {
        node: Id,
        property: i32,
        old: Option<Value>,
        new: Option<Value>,
    },
    Structure(Id, i32),
    /// Words to read out that no node has: what a program wrote, or its bell.
    Say {
        node: Id,
        text: String,
        /// Takes the place of one that still waits.
        latest: bool,
    },
}

/// The signals of one frame, each once: first what there is, then what it says, the focus, and
/// last what was written. `old` is the tree that was told of before.
pub(super) fn signals(
    old: Option<&Tree>,
    new: &Tree,
    changes: &[Change],
    events: &[Event],
) -> Vec<Signal> {
    let mut out = Vec::new();
    let structure = |out: &mut Vec<Signal>, node, kind| {
        let told = |s: &Signal| matches!(s, Signal::Structure(n, k) if (*n, *k) == (node, kind));
        if !out.iter().any(told) {
            out.push(Signal::Structure(node, kind));
        }
    };
    let root = new.root().id;
    if old.is_none() {
        structure(&mut out, root, id::INVALIDATED);
    }
    for change in changes {
        match change {
            Change::Everything => structure(&mut out, root, id::INVALIDATED),
            Change::Order(node) => structure(&mut out, *node, id::REORDERED),
            Change::Added(node) | Change::Removed(node) => {
                let tree = if matches!(change, Change::Added(_)) {
                    Some(new)
                } else {
                    old
                };
                let of = tree.and_then(|t| t.get(*node)?.parent);
                // A parent that has gone as well is told of by its own parent.
                if let Some(of) = of.filter(|of| new.get(*of).is_some()) {
                    structure(&mut out, of, id::INVALIDATED);
                }
            }
            _ => {}
        }
    }
    for change in changes {
        let (Change::Name(node)
        | Change::Description(node)
        | Change::Value(node)
        | Change::State(node)) = change
        else {
            continue;
        };
        let Some(now) = new.get(*node) else { continue };
        let was = old.and_then(|t| Some((t, t.get(*node)?)));
        let properties: &[i32] = match change {
            Change::Name(_) => &[id::NAME],
            Change::Description(_) => &[id::DESCRIPTION],
            Change::Value(_) => &[id::VALUE],
            _ => &[id::ENABLED, id::VALID, id::TOGGLE_STATE, id::IS_SELECTED],
        };
        for &which in properties {
            let old = was.and_then(|(tree, was)| property(tree, was, which));
            let new = property(new, now, which);
            if old != new {
                out.push(Signal::Property {
                    node: *node,
                    property: which,
                    old,
                    new,
                });
            }
        }
        let was = was.map(|(_, n)| n);
        if matches!(change, Change::Value(_)) && now.line.is_some() {
            if was.is_none_or(|w| w.value != now.value) {
                out.push(Signal::Event(*node, id::TEXT_CHANGED));
            }
            if was.is_none_or(|w| w.line != now.line) {
                out.push(Signal::Event(*node, id::TEXT_SELECTION));
            }
        }
        if matches!(change, Change::State(_))
            && now.state.selected == Some(true)
            && was.is_none_or(|w| w.state.selected != Some(true))
        {
            out.push(Signal::Event(*node, id::ITEM_SELECTED));
        }
    }
    for change in changes {
        if let Change::Message(node, _) = change
            && new.get(*node).is_some()
        {
            out.push(Signal::Event(*node, id::LIVE_CHANGED));
        }
    }
    let document = new.document().filter(|_| !events.is_empty());
    if let Some(node) = document {
        let any = |f: fn(&Event) -> bool| events.iter().any(f);
        if any(|e| {
            matches!(
                e,
                Event::TextInserted { .. } | Event::TextRemoved { .. } | Event::MuchOutput(_)
            )
        }) {
            out.push(Signal::Event(node.id, id::TEXT_CHANGED));
        }
        if any(|e| matches!(e, Event::CaretMoved | Event::SelectionChanged)) {
            out.push(Signal::Event(node.id, id::TEXT_SELECTION));
        }
    }
    // Who starts to listen has not heard where the keys go.
    let moved = old.is_none() || changes.iter().any(|c| matches!(c, Change::Focus(_)));
    if let Some(node) = new.focus.filter(|_| moved) {
        out.push(Signal::Event(node, id::FOCUSED));
    }
    if let Some(node) = document {
        announcements(node, events, |text, latest| {
            out.push(Signal::Say {
                node: node.id,
                text,
                latest,
            });
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::surface_tests::{NONE, feed, named, press, show, tree};
    use super::super::tree::Draft;
    use super::*;

    /// A signal in words.
    fn word(tree: &Tree, signal: &Signal) -> String {
        let name = |id: &Id| tree.get(*id).map_or("gone", |n| n.name.as_str()).to_owned();
        let value = |v: &Option<Value>| match v {
            Some(Value::Bool(b)) => b.to_string(),
            Some(Value::Int(n)) => n.to_string(),
            Some(Value::Text(s)) => s.clone(),
            Some(Value::NotSupported) | None => "none".into(),
        };
        match signal {
            Signal::Event(node, event) => format!("{} {event}", name(node)),
            Signal::Structure(node, kind) => format!("{} children {kind}", name(node)),
            Signal::Property {
                node,
                property,
                old,
                new,
            } => format!("{} {property} {}>{}", name(node), value(old), value(new)),
            Signal::Say { text, latest, .. } => format!("says {text} {latest}"),
        }
    }

    fn told(old: Option<&Tree>, new: &Tree, changes: &[Change], events: &[Event]) -> Vec<String> {
        let signals = signals(old, new, changes, events);
        signals.iter().map(|s| word(new, s)).collect()
    }

    fn inserted(at: usize, text: &str) -> Event {
        Event::TextInserted {
            at,
            text: text.into(),
        }
    }

    #[test]
    fn a_password_field_says_so_and_has_no_value() {
        let mut draft = Draft::default();
        let mut secret = Node::new(Role::Field, "Key");
        secret.state.password = true;
        let window = draft.add(None, Key::Window, Node::new(Role::Window, "w"));
        draft.add(Some(window), Key::Input, secret);
        draft.add(Some(window), Key::Address, Node::new(Role::Field, "User"));
        let mut next = 0;
        let tree = draft.build(|_| {
            next += 1;
            next
        });
        for (id, password) in [(2, true), (3, false)] {
            let node = tree.get(id).unwrap();
            assert!(property(&tree, node, id::PASSWORD) == Some(Value::Bool(password)));
            assert_eq!(property(&tree, node, id::VALUE).is_none(), password);
            assert_eq!(offers(&tree, node, Pattern::Value), !password);
        }
    }

    #[test]
    fn each_role_is_what_windows_calls_it() {
        let mut draft = Draft::default();
        let all = [
            (Role::Button, id::BUTTON),
            (Role::Switch, id::BUTTON),
            (Role::TabList, id::TAB),
            (Role::Tab, id::TAB_ITEM),
            (Role::Document, id::DOCUMENT),
            (Role::Field, id::EDIT),
            (Role::Menu, id::MENU),
            (Role::MenuItem, id::MENU_ITEM),
            (Role::Dialog, id::WINDOW),
            (Role::Page, id::PANE),
            (Role::Setting, id::BUTTON),
            (Role::Choice, id::RADIO),
            (Role::Label, id::TEXT),
            (Role::Message, id::TEXT),
        ];
        let window = draft.add(None, Key::Window, Node::new(Role::Window, "w"));
        for (role, _) in all {
            draft.add(Some(window), Key::Tabs, Node::new(role, "n"));
        }
        let mut next = 0;
        let tree = draft.build(|_| {
            next += 1;
            next
        });
        let kind = |n: &Node| match property(&tree, n, id::CONTROL_TYPE) {
            Some(Value::Int(kind)) => kind,
            _ => 0,
        };
        assert_eq!(kind(tree.root()), id::WINDOW);
        for (n, (role, wanted)) in tree.nodes[1..].iter().zip(all) {
            assert_eq!(kind(n), wanted, "{role:?}");
        }
        // Among others only the choices count as a set.
        let place = |role| {
            let n = tree.nodes.iter().find(|n| n.role == role).unwrap();
            place_in_set(&tree, n)
        };
        assert_eq!(place(Role::Choice), Some((1, 1)));
        assert_eq!(place(Role::Button), None);
        assert!(offers(&tree, tree.root(), Pattern::Selection));
    }

    #[test]
    fn what_was_written_is_read_out_but_not_what_was_typed() {
        let (mut x, h) = named();
        feed(&h[1], &mut x, "\r\nab界".as_bytes());
        show(&mut x);
        let tree = tree(&x);
        let caret = tree.document().unwrap().text.as_ref().unwrap();
        let caret = caret.content.caret.unwrap();
        let says = |events: &[Event]| {
            let all = told(Some(&tree), &tree, &[], events);
            let said = all.iter().filter_map(|s| s.strip_prefix("says "));
            said.map(str::to_owned).collect::<Vec<_>>()
        };
        assert!(says(&[inserted(caret - 1, "界"), Event::CaretMoved]).is_empty());
        // The same character elsewhere, or more of them, are a program's.
        assert_eq!(says(&[inserted(0, "界")]), ["界 false"]);
        assert_eq!(says(&[inserted(caret - 2, "b界")]), ["b界 false"]);
        assert_eq!(
            says(&[
                inserted(0, " one "),
                inserted(9, " \n "),
                inserted(12, "two")
            ]),
            ["one\ntwo false"]
        );
        assert!(says(&[Event::TextRemoved { at: 0, count: 1 }]).is_empty());
        assert_eq!(
            says(&[Event::MuchOutput("much output"), Event::Bell]),
            ["much output true", "bell true"]
        );
    }

    #[test]
    fn a_change_is_told_where_it_is_and_the_focus_after_it() {
        let (mut x, _h) = named();
        let before = tree(&x);
        // The title in the first line says the name of the tab in front too.
        let find = |tree: &Tree, name: &str| {
            let mut named = tree.nodes.iter().filter(|n| n.name == name);
            named.find(|n| n.role != Role::Label).unwrap().id
        };
        let (one, close) = (find(&before, "one"), find(&before, "Close one"));
        x.surfaces.access.take_changes();
        x.surfaces.remove_tab(1);
        x.open_find();
        press(&mut x, "q", NONE);
        show(&mut x);
        let after = tree(&x);
        let mut changes = x.surfaces.access.take_changes();
        let field = after.focus.unwrap();
        // A parent that has gone as well is no place to tell of.
        changes.insert(0, Change::Removed(close));
        assert!(changes.contains(&Change::Removed(one)));
        let all = told(Some(&before), &after, &changes, &[]);
        let children = |name: &str| format!("{name} children {}", id::INVALIDATED);
        assert_eq!(
            all,
            [
                children("Tabs"),
                children(&after.root().name),
                format!("Find {}", id::FOCUSED)
            ]
        );
        let tabs = after
            .nodes
            .iter()
            .find(|n| n.role == Role::TabList)
            .unwrap();
        let all = told(
            Some(&after),
            &after,
            &[
                Change::Order(tabs.id),
                Change::Everything,
                Change::Focus(Some(field)),
            ],
            &[],
        );
        assert_eq!(
            all,
            [
                format!("Tabs children {}", id::REORDERED),
                children(&after.root().name),
                format!("Find {}", id::FOCUSED)
            ]
        );
        assert!(told(Some(&after), &after, &[], &[]).is_empty());
        // Two under one parent are one signal. What only the tree has says nothing.
        let (one, two) = (find(&before, "one"), find(&before, "two"));
        let all = told(
            Some(&before),
            &before,
            &[Change::Added(one), Change::Added(two), Change::State(one)],
            &[],
        );
        assert_eq!(all, [children("Tabs")]);
        // Who begins to listen is told of everything there is.
        assert_eq!(
            told(None, &after, &[], &[]),
            [
                children(&after.root().name),
                format!("Find {}", id::FOCUSED)
            ]
        );
    }

    #[test]
    fn a_flood_is_a_few_signals() {
        let (x, _h) = named();
        let tree = tree(&x);
        let node = tree.document().unwrap().id;
        let events: Vec<_> = (0..16).map(|i| inserted(i * 9, "row of text")).collect();
        let changes = vec![Change::Message(node, String::new()); 1];
        let all = told(Some(&tree), &tree, &changes, &events);
        assert_eq!(all.len(), 3, "{all:?}");
    }
}
