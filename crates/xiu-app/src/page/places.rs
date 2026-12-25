//! Where things are seen and where the engine has them. The page's scroll position is Xiu's, so
//! the engine has the boxes that do not scroll with the page where they are at its start.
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
    /// What the mouse is over in a fixed box, where the engine finds something else.
    pub(super) pointed: Option<u32>,
}

/// The box that something is in: whether the window holds it, and how far it was moved.
type Holder = Option<(bool, [f32; 2])>;

/// What is seen at a point.
pub(super) struct Place {
    /// Where the engine has it.
    pub at: [f32; 2],
    inside: Holder,
    /// The engine has a box here too, which is seen elsewhere.
    pub behind: bool,
}

impl Place {
    pub(super) fn is_fixed(&self) -> bool {
        self.inside.is_some_and(|(fixed, _)| fixed)
    }
}

/// An open menu is painted over the page, in the part of it that is seen.
fn in_menu(region: &AccessibleRegion) -> bool {
    matches!(region.role.as_str(), "menu" | "menuitem")
}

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

    fn holder(&self, node: u32, place: Rect) -> Holder {
        if self.places.moved.is_empty() {
            return None;
        }
        if self.session.open_menu().is_some()
            && self.regions().iter().any(|r| r.node == node && in_menu(r))
        {
            return None;
        }
        if self.is_fixed(node) {
            return Some((true, self.origin));
        }
        let middle = [place.x + place.width / 2., place.y + place.height / 2.];
        let sticks = |s: &&Stuck| !s.fixed && contains(s.written, middle);
        let found = self.places.moved.iter().rev().find(sticks);
        found.map(|s| (false, s.by))
    }

    pub(super) fn seen(&self, node: u32, mut place: Rect) -> Rect {
        if let Some((_, [x, y])) = self.holder(node, place) {
            place.x += x;
            place.y += y;
        }
        place
    }

    pub(super) fn place(&self, at: [f32; 2]) -> Place {
        let moved = &self.places.moved;
        let menu = |r: &AccessibleRegion| in_menu(r) && contains(r.bounds, at);
        if self.session.open_menu().is_some() && self.regions().iter().any(menu) {
            return Place {
                at,
                inside: None,
                behind: false,
            };
        }
        for s in moved.iter().rev() {
            let written = [at[0] - s.by[0], at[1] - s.by[1]];
            if contains(s.written, written) {
                return Place {
                    at: written,
                    inside: Some((s.fixed, s.by)),
                    behind: false,
                };
            }
        }
        Place {
            at,
            inside: None,
            behind: moved
                .iter()
                .any(|s| s.by != [0.; 2] && contains(s.written, at)),
        }
    }

    pub(super) fn region_at(&self, at: [f32; 2]) -> Option<u32> {
        let place = self.place(at);
        let here = |r: &&AccessibleRegion| {
            contains(r.bounds, place.at) && self.holder(r.node, r.bounds) == place.inside
        };
        self.regions().iter().rev().find(here).map(|r| r.node)
    }

    /// What is seen at a point of a fixed box. The engine looks in the order of the document, and
    /// finds what comes after the box and lies under it.
    pub(super) fn fixed_at(&self, place: &Place) -> Option<u32> {
        let doc = self.session.document();
        let mut found = None;
        for index in 0..doc.len() {
            let Some(node) = doc.node_id(index) else {
                continue;
            };
            if self.is_fixed(index as u32) {
                let boxes = self.session.node_boxes(node);
                let here = |b: &lhtml_engine::NodeBox| {
                    let b = b.seen;
                    contains(Rect::new(b.x, b.y, b.width, b.height), place.at)
                };
                if boxes.iter().any(here) {
                    found = Some(index as u32);
                }
            }
        }
        found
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
