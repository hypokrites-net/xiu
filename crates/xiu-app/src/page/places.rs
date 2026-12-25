//! Where things are seen and where the engine has them. The page's scroll position is Xiu's, so
//! the display list and the regions have the boxes that do not scroll with the page where they are
//! at its start. The engine knows how far Xiu scrolled, and finds what is under a point itself.
use super::input::{Interactive, contains};
use super::*;
use lhtml_engine::display_list::{AccessibleRegion, DisplayItem, MAX_ITEMS, Rect};
use std::collections::HashSet;
use xiu_render::page::{Stuck, stuck};

#[derive(Default)]
pub(super) struct Places {
    /// The elements that the window holds.
    fixed: HashSet<u32>,
    /// The boxes that the window holds and those that scrolling moved, in painting order.
    pub(super) moved: Vec<Stuck>,
}

/// An open menu is painted over the page, in the part of it that is seen.
pub(super) fn in_menu(region: &AccessibleRegion) -> bool {
    matches!(region.role.as_str(), "menu" | "menuitem")
}

/// What a label can be for.
const FIELDS: [&str; 7] = [
    "button", "input", "meter", "output", "progress", "select", "textarea",
];

impl<T: TextSystem + GlyphRasterizer + Send> LocalPage<T> {
    /// After each drawing. The list tells the boxes and not whose they are.
    pub(super) fn find_fixed(&mut self) {
        self.places.fixed.clear();
        let items = &self.session.rendered().display_list.items;
        let boxes: Vec<Rect> = items
            .iter()
            .filter_map(|item| match item {
                DisplayItem::PushFixed { rect } => Some(*rect),
                _ => None,
            })
            .collect();
        if boxes.is_empty() {
            return;
        }
        for index in 0..self.session.document().len() {
            let Some(node) = self.session.document().node_id(index) else {
                continue;
            };
            let same = self.session.node_boxes(node).first().is_some_and(|own| {
                let own = own.border;
                boxes.iter().any(|b| {
                    let off = [
                        own.x - b.x,
                        own.y - b.y,
                        own.width - b.width,
                        own.height - b.height,
                    ];
                    off.iter().all(|v| v.abs() < 0.01)
                })
            });
            let engine = &mut self.fonts.engine;
            if same
                && self.session.document().is_element(node)
                && engine.resolved_value(&mut self.session, node, None, "position") == "fixed"
            {
                self.places.fixed.insert(index as u32);
            }
        }
    }

    pub(super) fn find_moved(&mut self) {
        self.places.moved = stuck(&self.session.rendered().display_list, self.origin);
    }

    pub(super) fn is_fixed(&self, node: u32) -> bool {
        let doc = self.session.document();
        !self.places.fixed.is_empty()
            && doc.node_id(node as usize).is_some_and(|n| {
                std::iter::once(n)
                    .chain(doc.ancestors(n))
                    .any(|a| self.places.fixed.contains(&(a.index() as u32)))
            })
    }

    /// How far the box that something is in was moved.
    fn moved_by(&self, node: u32, place: Rect) -> Option<[f32; 2]> {
        if self.places.moved.is_empty() {
            return None;
        }
        if self.session.open_menu().is_some()
            && self.regions().iter().any(|r| r.node == node && in_menu(r))
        {
            return None;
        }
        if self.is_fixed(node) {
            return Some(self.origin);
        }
        let middle = [place.x + place.width / 2., place.y + place.height / 2.];
        let sticks = |s: &&Stuck| !s.fixed && contains(s.written, middle);
        self.places.moved.iter().rev().find(sticks).map(|s| s.by)
    }

    pub(super) fn seen(&self, node: u32, mut place: Rect) -> Rect {
        if let Some([x, y]) = self.moved_by(node, place) {
            place.x += x;
            place.y += y;
        }
        place
    }

    /// The region of what is painted topmost at a point where it is seen. A page may paint a field's
    /// label over the field, to give it another look: there it is the field.
    pub(super) fn region_at(&self, at: [f32; 2]) -> Option<u32> {
        let doc = self.session.document();
        let node = self.session.element_at(at[0], at[1])?;
        let around = || std::iter::once(node).chain(doc.ancestors(node));
        let region = |index: usize| self.regions().iter().find(|r| r.node as usize == index);
        if let Some(own) = around().find_map(|n| region(n.index())) {
            return Some(own.node);
        }
        let label = around().find(|&n| doc.is_html_element(n, "label"))?;
        // the element that its `for` names, or else its first field
        let field = if let Some(id) = doc.attr(label, "for") {
            let page = doc.ancestors(label).last()?;
            doc.descendants(page)
                .find(|&n| doc.attr(n, "id") == Some(id))
        } else {
            doc.descendants(label).find(|&n| {
                let kind = doc.attr(n, "type").unwrap_or_default();
                FIELDS.iter().any(|f| doc.is_html_element(n, f))
                    && !kind.trim().eq_ignore_ascii_case("hidden")
            })
        };
        region(field?.index())
            .filter(|r| contains(self.seen(r.node, r.bounds), at))
            .map(|r| r.node)
    }

    /// The engine paints the outline of what has the focus, and the caret before it, over the
    /// whole page. For something fixed they are to stay in the window with it.
    pub(super) fn hold_outline(&mut self) {
        let Some(focus) = self.regions().iter().find(|r| r.focused) else {
            return;
        };
        let (bounds, field) = (focus.bounds, focus.role == "textbox");
        if !self.is_fixed(focus.node) {
            return;
        }
        let list = &self.session.rendered().display_list;
        let list = self.painted.as_ref().unwrap_or(list);
        let end = list.items.len();
        let outline =
            matches!(list.items.last(), Some(DisplayItem::Border { rect, .. }) if *rect == bounds);
        if !outline || end + 2 > MAX_ITEMS {
            return;
        }
        let caret = field
            && matches!(list.items.get(end.wrapping_sub(2)),
                Some(DisplayItem::Rect { rect, .. }) if rect.width == 1.);
        let mut list = list.clone();
        let start = end - 1 - usize::from(caret);
        list.items
            .insert(start, DisplayItem::PushFixed { rect: bounds });
        list.items.push(DisplayItem::PopFixed);
        self.painted = Some(list);
    }
}
