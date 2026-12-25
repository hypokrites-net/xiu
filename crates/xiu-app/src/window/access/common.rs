//! Semantics common to UI Automation and AT-SPI. The platform ids belong
//! to the adapters, as do the names of events and their wire formats.
use super::tree::{Id, Node, Role, Tree};
use crate::tab::access::Event;

pub(super) fn selection_container(tree: &Tree, node: &Node) -> bool {
    node.role == Role::TabList || children(tree, node).any(|n| n.role == Role::Choice)
}

pub(super) fn menu_switch(tree: &Tree, node: &Node) -> bool {
    node.role == Role::Switch && parent(tree, node).is_some_and(|p| p.role == Role::Menu)
}

pub(super) fn has_text(node: &Node) -> bool {
    node.text.is_some() || node.line.is_some()
}

pub(super) fn children<'a>(tree: &'a Tree, node: &'a Node) -> impl Iterator<Item = &'a Node> {
    node.children.iter().filter_map(|id| tree.get(*id))
}

pub(super) fn parent<'a>(tree: &'a Tree, node: &Node) -> Option<&'a Node> {
    tree.get(node.parent?)
}

/// The selected children of a tab list or a page of choices.
pub(super) fn selected(tree: &Tree, node: &Node) -> Vec<Id> {
    children(tree, node)
        .filter(|n| n.state.selected == Some(true))
        .map(|n| n.id)
        .collect()
}

pub(super) fn value(node: &Node) -> Option<&str> {
    match node.role {
        // It says that it is one, and not even that it is empty.
        Role::Field if node.state.password => None,
        Role::Field | Role::Setting => Some(node.value.as_deref().unwrap_or_default()),
        _ => None,
    }
}

/// What was written, to be read out. The one character that a key puts before the caret is not:
/// a reader tells of the keys itself.
pub(super) fn announcements(node: &Node, events: &[Event], mut push: impl FnMut(String, bool)) {
    let caret = node.text.as_ref().and_then(|t| t.content.caret);
    let typed = |at: usize, text: &str| {
        !text.contains('\n')
            && xiu_core::text::cells(text).count() == 1
            && caret == Some(at + text.chars().count())
    };
    let new: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            Event::TextInserted { at, text } if !typed(*at, text) => Some(text.trim()),
            _ => None,
        })
        .filter(|text| !text.is_empty())
        .collect();
    if !new.is_empty() {
        push(new.join("\n"), false);
    }
    for event in events {
        match event {
            Event::MuchOutput(words) => push((*words).into(), true),
            Event::Bell => push("bell".into(), true),
            _ => {}
        }
    }
}
