use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Deref;

use lhtml_dom::{Document, Element, Namespace, NodeId};

use super::is_special;

#[derive(Clone, Copy)]
pub(super) enum Boundary {
    Default,
    Button,
    ListItem,
    Table,
    Special,
    ListStart,
    Html,
}

/// Position lists let a scope query compare the last target with the last boundary,
/// including a target which is itself the boundary. Flattening the DOM never changes
/// these positions. Each push is undone once, even when an end tag pops many elements.
#[derive(Debug, Default)]
pub(super) struct OpenElements {
    nodes: Vec<NodeId>,
    html: HashMap<String, Vec<usize>>,
    foreign: HashMap<String, Vec<usize>>,
    boundaries: [Vec<usize>; 7],
}

impl Deref for OpenElements {
    type Target = [NodeId];
    fn deref(&self) -> &[NodeId] {
        &self.nodes
    }
}

impl OpenElements {
    fn name_index<'a>(&mut self, element: &'a Element) -> (&mut HashMap<String, Vec<usize>>, Cow<'a, str>) {
        if element.name.ns == Namespace::Html {
            (&mut self.html, Cow::Borrowed(&element.name.local))
        } else {
            (&mut self.foreign, Cow::Owned(element.name.local.to_ascii_lowercase()))
        }
    }

    pub(super) fn push(&mut self, id: NodeId, doc: &Document) {
        let Some(element) = doc.element(id) else {
            return;
        };
        let pos = self.nodes.len();
        let (index, key) = self.name_index(element);
        if let Some(positions) = index.get_mut(key.as_ref()) {
            positions.push(pos);
        } else {
            index.insert(key.into_owned(), vec![pos]);
        }
        let local = element.name.local.as_str();
        let html = element.name.ns == Namespace::Html;
        let base = match element.name.ns {
            Namespace::Html => matches!(
                local,
                "applet" | "caption" | "html" | "table" | "td" | "th" | "marquee" | "object" | "template"
            ),
            Namespace::MathMl => matches!(local, "mi" | "mo" | "mn" | "ms" | "mtext" | "annotation-xml"),
            Namespace::Svg => matches!(local, "foreignObject" | "desc" | "title"),
            _ => false,
        };
        let special = is_special(element);
        for (boundary, applies) in [
            (Boundary::Default, base),
            (Boundary::Button, base || (html && local == "button")),
            (Boundary::ListItem, base || (html && matches!(local, "ol" | "ul"))),
            (Boundary::Table, html && matches!(local, "html" | "table" | "template")),
            (Boundary::Special, special),
            (
                Boundary::ListStart,
                special && !(html && matches!(local, "address" | "div" | "p")),
            ),
            (Boundary::Html, html),
        ] {
            if applies {
                self.boundaries[boundary as usize].push(pos);
            }
        }
        self.nodes.push(id);
    }

    pub(super) fn pop(&mut self, doc: &Document) -> Option<NodeId> {
        let id = self.nodes.pop()?;
        let pos = self.nodes.len();
        let (index, key) = self.name_index(doc.element(id).unwrap());
        let positions = index.get_mut(key.as_ref()).unwrap();
        positions.pop();
        if positions.is_empty() {
            index.remove(key.as_ref());
        }
        for positions in &mut self.boundaries {
            if positions.last() == Some(&pos) {
                positions.pop();
            }
        }
        Some(id)
    }

    pub(super) fn truncate(&mut self, len: usize, doc: &Document) {
        while self.len() > len {
            self.pop(doc);
        }
    }

    pub(super) fn remove_temporary_head(&mut self, pos: usize, doc: &Document) {
        if self.get(pos).is_some_and(|&id| doc.is_html_element(id, "head")) {
            self.remove_at(pos, doc);
        }
    }

    pub(super) fn position_of_html(&self, id: NodeId, name: &str) -> Option<usize> {
        self.html
            .get(name)?
            .iter()
            .rev()
            .copied()
            .find(|&pos| self.nodes[pos] == id)
    }

    pub(super) fn remove_at(&mut self, pos: usize, doc: &Document) {
        let Some([_, tail @ ..]) = self.get(pos..) else {
            return;
        };
        // AfterHead can leave one child above the temporary head. Avoid allocating for it.
        if let &[child] = tail {
            self.truncate(pos, doc);
            self.push(child, doc);
            return;
        }
        let tail = tail.to_vec();
        self.truncate(pos, doc);
        for id in tail {
            self.push(id, doc);
        }
    }

    pub(super) fn last_html(&self, name: &str) -> Option<usize> {
        self.html.get(name)?.last().copied()
    }

    pub(super) fn last_foreign(&self, name: &str) -> Option<usize> {
        self.foreign.get(&name.to_ascii_lowercase())?.last().copied()
    }

    pub(super) fn last_boundary(&self, boundary: Boundary) -> Option<usize> {
        self.boundaries[boundary as usize].last().copied()
    }

    pub(super) fn find_html(&self, names: &[&str], boundary: Boundary) -> Option<usize> {
        let last = names.iter().filter_map(|name| self.last_html(name)).max()?;
        (Some(last) >= self.last_boundary(boundary)).then_some(last)
    }
}
