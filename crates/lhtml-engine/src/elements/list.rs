//! A list box's scrolling (HTML §15.5.15): the bar over its end edge, the options a page
//! key passes and the option brought into view.
use super::{Elements, Input, forms::Forms};
use lhtml_css::properties::{Direction, ScrollbarWidth};
use lhtml_dom::{Document, NodeId};
use lhtml_layout::{BoxFragment, Fragment, FragmentTree, Rect};
use std::collections::HashMap;
use std::sync::Arc;

/// The bar's thickness and its thumb's least length, in CSS px.
const BAR: f32 = 8.;
const MIN_THUMB: f32 = 16.;

/// The overlay scroll bar of a list box with more rows than it shows.
#[derive(Clone, Copy, Debug)]
pub(super) struct Bar {
    node: NodeId,
    /// The scrollport where it was laid out, before what moves the box.
    port: Rect,
    left: bool,
    offset: f32,
    range: f32,
}

/// A primary press that started on a bar: its click picks no option.
#[derive(Clone, Copy, Debug)]
pub(super) struct Press {
    node: NodeId,
    /// How far down the thumb it was taken, while the button is down.
    grab: Option<f32>,
}

impl Bar {
    /// The bar of a box that scrolls. One with `scrollbar-width: none` still scrolls, without a
    /// bar (css-scrollbars-1 §4).
    pub(super) fn of(b: &BoxFragment, node: NodeId, x: f32, y: f32) -> Option<Bar> {
        let range = b.scroll_range().height;
        let shown = b.style.overflow_y.user_scrollable() && b.style.scrollbar_width != ScrollbarWidth::None;
        (range >= 1. && b.scrollable_overflow.is_some() && shown).then(|| Bar {
            node,
            port: b.padding_box().translate(x, y),
            left: b.style.direction == Direction::Rtl,
            offset: b.scroll_offset.1,
            range,
        })
    }

    fn thumb(&self) -> Rect {
        let Rect { x, y, width, height } = self.port;
        let bar = BAR.min(width);
        let length = (height * height / (height + self.range)).max(MIN_THUMB.min(height));
        let along = (height - length) * self.offset / self.range;
        let x = if self.left { x } else { x + width - bar };
        Rect::new(x, y + along, bar, length)
    }

    /// How far the scroll position moves for the thumb to start at `top`.
    fn dragged(&self, top: f32) -> f32 {
        let room = self.port.height - self.thumb().height;
        if room <= 0. {
            return 0.;
        }
        ((top - self.port.y) / room) * self.range - self.offset
    }
}

impl Elements {
    fn bar(&self, node: NodeId) -> Option<&Bar> {
        self.bars.iter().find(|b| b.node == node)
    }

    /// The bar under a point, and the point in its coordinates.
    pub(super) fn bar_at(&self, doc: &Document, x: f32, y: f32) -> Option<(&Bar, f32)> {
        let hit = self.hit(x, y)?;
        let node = std::iter::once(hit)
            .chain(doc.ancestors(hit))
            .find(|&n| self.forms.list_box(n))?;
        let bar = self.bar(node)?;
        let (x, y) = self.hits.local(node, (x, y), self.scroll)?;
        let thumb = bar.thumb();
        (x >= thumb.x && x < thumb.right()).then_some((bar, y))
    }

    /// The list box a pointer input scrolls by its bar, and how far: a drag moves the thumb,
    /// a press beside it a page.
    pub(crate) fn bar_scroll(&mut self, doc: &Document, input: &Input) -> Option<(NodeId, f32)> {
        if !input.finite() {
            return None;
        }
        let (x, y, down) = match *input {
            Input::PointerDown { x, y } => {
                self.bar_press = None;
                (x, y, true)
            }
            // a host may send the click alone; after a press the bar has moved already
            Input::Pointer { x, y, secondary: false } if self.bar_press.is_none() => (x, y, false),
            Input::PointerMove { x, y } => {
                let press = self.bar_press?;
                let bar = self.bar(press.node)?;
                let (_, y) = self.hits.local(press.node, (x, y), self.scroll)?;
                return Some((press.node, bar.dragged(y - press.grab?)));
            }
            Input::PointerUp { .. } | Input::Blur => {
                if let Some(press) = &mut self.bar_press {
                    press.grab = None;
                }
                return None;
            }
            _ => return None,
        };
        let (&bar, y) = self.bar_at(doc, x, y)?;
        let thumb = bar.thumb();
        let on_thumb = y >= thumb.y && y < thumb.bottom();
        if down {
            self.bar_press = Some(Press {
                node: bar.node,
                grab: on_thumb.then_some(y - thumb.y),
            });
        }
        let page = bar.port.height * crate::scroll::PAGE;
        Some((
            bar.node,
            if on_thumb {
                0.
            } else if y < thumb.y {
                -page
            } else {
                page
            },
        ))
    }

    /// Gives each list box's fragment its bar's thumb, for painting.
    pub(super) fn place_bars(&self, tree: &mut FragmentTree, styles: &lhtml_css::StyleMap) {
        fn holds(children: &[Fragment], forms: &Forms) -> bool {
            children.iter().any(|child| match child {
                Fragment::Box(b) => b.node.is_some_and(|n| forms.list_box(n)) || holds(&b.children, forms),
                Fragment::Line(l) => holds(&l.children, forms),
                Fragment::Text(_) => false,
            })
        }
        fn walk(children: &mut Vec<Fragment>, forms: &Forms, styles: &lhtml_css::StyleMap) {
            for child in children {
                match child {
                    Fragment::Box(b) => {
                        if let Some(n) = b.node.filter(|&n| forms.list_box(n) && !styles.in_base_list(n)) {
                            let thumb = Bar::of(b, n, 0., 0.).map(|bar| bar.thumb());
                            b.scroll_thumb = thumb.map(|t| Box::new(t.translate(-b.content.x, -b.content.y)));
                        } else if holds(&b.children, forms) {
                            walk(Arc::make_mut(&mut b.children), forms, styles);
                        }
                    }
                    Fragment::Line(l) => walk(&mut l.children, forms, styles),
                    Fragment::Text(_) => {}
                }
            }
        }
        if self.forms.order.iter().any(|&n| self.forms.list_box(n))
            && let Some(root) = &mut tree.root
        {
            walk(Arc::make_mut(&mut root.children), &self.forms, styles);
        }
    }

    /// Tells the forms how far a page key moves the focused list box's active option: to
    /// the last option a scrollport's height away.
    pub(crate) fn measure_page(&mut self, doc: &Document, tree: &FragmentTree) {
        self.forms.page = None;
        let Some(n) = self.focus.filter(|&n| self.forms.list_box(n)) else {
            return;
        };
        let (Some(active), Some(b)) = (self.forms.active_option(n), find(tree, n)) else {
            return;
        };
        let rows = self.rows(doc, b, n);
        let Some((top, bottom)) = rows[active] else { return };
        let height = b.padding_box().height;
        let near = |i: &usize| rows[*i].is_some_and(|r| r.1 <= top + height + 0.5 && r.0 >= bottom - height - 0.5);
        let first = (0..=active).find(near).unwrap_or(active);
        let last = (active..rows.len()).rev().find(near).unwrap_or(active);
        self.forms.page = Some((first, last));
    }

    /// Each option's block extent in the list box `b`, from its content box's top as laid
    /// out; `None` for one that shows nothing.
    fn rows(&self, doc: &Document, b: &BoxFragment, n: NodeId) -> Vec<Option<(f32, f32)>> {
        fn walk(
            doc: &Document,
            children: &[Fragment],
            y: f32,
            index: &HashMap<NodeId, usize>,
            rows: &mut [Option<(f32, f32)>],
        ) {
            let add = |rows: &mut [Option<(f32, f32)>], i: usize, r: Rect| {
                let (top, bottom) = rows[i].unwrap_or((f32::INFINITY, f32::NEG_INFINITY));
                rows[i] = Some((top.min(y + r.y), bottom.max(y + r.bottom())));
            };
            for child in children {
                match child {
                    Fragment::Box(b) => match b.node.and_then(|n| index.get(&n)) {
                        Some(&i) => add(rows, i, b.border_box()),
                        None => walk(doc, &b.children, y + b.content.y, index, rows),
                    },
                    Fragment::Line(l) => walk(doc, &l.children, y + l.rect.y, index, rows),
                    // the text of an option without a box (`display: contents`)
                    Fragment::Text(t) => {
                        let option = t.node.and_then(|n| {
                            std::iter::once(n)
                                .chain(doc.ancestors(n))
                                .find_map(|a| index.get(&a).copied())
                        });
                        if let Some(i) = option {
                            add(rows, i, t.rect);
                        }
                    }
                }
            }
        }
        let options = &self.forms.controls[&n].options;
        let index = options.iter().enumerate().map(|(i, o)| (o.0, i)).collect();
        let mut rows = vec![None; options.len()];
        walk(doc, &b.children, 0., &index, &mut rows);
        rows
    }

    /// Scrolls the list boxes whose selection changed as little as shows the active option.
    pub(crate) fn reveal(&self, doc: &Document, tree: &FragmentTree, offsets: &mut HashMap<NodeId, (f32, f32)>) {
        for &n in &self.forms.reveal {
            let (Some(active), Some(b)) = (self.forms.active_option(n), find(tree, n)) else {
                continue;
            };
            let Some((top, bottom)) = self.rows(doc, b, n)[active] else {
                continue;
            };
            let (x, y) = offsets.get(&n).copied().unwrap_or(b.scroll_offset);
            let to = y.max(bottom - b.content.height).min(top);
            if b.scrollable_overflow.is_some() && to != y {
                offsets.insert(n, (x, to));
            }
        }
    }
}

/// The laid out box of `node`.
fn find(tree: &FragmentTree, node: NodeId) -> Option<&BoxFragment> {
    fn walk(children: &[Fragment], node: NodeId) -> Option<&BoxFragment> {
        children.iter().find_map(|child| match child {
            Fragment::Box(b) if b.node == Some(node) => Some(b),
            Fragment::Box(b) => walk(&b.children, node),
            Fragment::Line(l) => walk(&l.children, node),
            Fragment::Text(_) => None,
        })
    }
    walk(&tree.root.as_ref()?.children, node)
}
