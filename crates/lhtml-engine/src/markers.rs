//! The active scroll markers (css-overflow-5 §3.3): which `::scroll-marker`, which
//! `scroll-target-group` anchor and which `::column::scroll-marker` match
//! `:target-current`, chosen from layout's positions and the scroll offsets. Styling
//! cannot know them before a layout: the engine lays out, asks here, and lays out
//! once more when the answer changed.

use std::collections::HashMap;

use lhtml_css::properties::{Display, ScrollMarkerGroup, WritingMode};
use lhtml_css::{ScrollStates, StyleMap};
use lhtml_dom::{Document, NodeId};
use lhtml_layout::{BoxFragment, Fragment, FragmentKind, FragmentTree, Rect};

/// A scroll container's scrollport (its padding box, in document coordinates) and offset.
#[derive(Clone, Copy, Default)]
struct Port {
    origin: (f32, f32),
    offset: (f32, f32),
}

#[derive(Default)]
struct Geometry {
    rects: HashMap<NodeId, Rect>,
    ports: HashMap<NodeId, Port>,
}

impl Geometry {
    fn of(tree: &FragmentTree) -> Geometry {
        fn walk(list: &[Fragment], ox: f32, oy: f32, g: &mut Geometry) {
            for f in list {
                match f {
                    Fragment::Box(b) => in_box(b, ox, oy, g),
                    Fragment::Line(l) => walk(&l.children, ox + l.rect.x, oy + l.rect.y, g),
                    Fragment::Text(_) => {}
                }
            }
        }
        fn in_box(b: &BoxFragment, ox: f32, oy: f32, g: &mut Geometry) {
            if let Some(node) = b.node
                && !matches!(b.kind, FragmentKind::Placeholder(_))
            {
                g.rects.entry(node).or_insert_with(|| b.border_box().translate(ox, oy));
                if b.scrollable_overflow.is_some() {
                    let p = b.padding_box();
                    g.ports.entry(node).or_insert(Port {
                        origin: (ox + p.x, oy + p.y),
                        offset: b.scroll_offset,
                    });
                }
            }
            walk(&b.children, ox + b.content.x, oy + b.content.y, g);
        }
        let mut g = Geometry::default();
        if let Some(root) = &tree.root {
            in_box(root, 0., 0., &mut g);
        }
        g
    }

    /// The scrollport of `scroller`: the viewport's (at the origin, unscrolled) for the root.
    fn port(&self, scroller: NodeId) -> Port {
        self.ports.get(&scroller).copied().unwrap_or_default()
    }
}

/// css-overflow-5 §3.3, at a scroll position: in the block axis, then the inline axis,
/// the targets whose start is the last at or before the position (the first ones when
/// none is), then the first in tree order.
fn select<K: Copy>(targets: &[(K, Rect)], port: Port, vertical: bool) -> Option<K> {
    const EPSILON: f32 = 0.5;
    let start = |r: &Rect, block: bool| {
        if block != vertical {
            (r.y - port.origin.1, port.offset.1)
        } else {
            (r.x - port.origin.0, port.offset.0)
        }
    };
    let mut left: Vec<&(K, Rect)> = targets.iter().collect();
    for block in [true, false] {
        let reached: Vec<f32> = left
            .iter()
            .map(|t| start(&t.1, block))
            .filter(|(s, pos)| *s <= pos + EPSILON)
            .map(|(s, _)| s)
            .collect();
        let pick = if reached.is_empty() {
            left.iter().map(|t| start(&t.1, block).0).fold(f32::INFINITY, f32::min)
        } else {
            reached.into_iter().fold(f32::NEG_INFINITY, f32::max)
        };
        left.retain(|t| (start(&t.1, block).0 - pick).abs() <= EPSILON);
    }
    left.first().map(|t| t.0)
}

fn vertical(styles: &StyleMap, node: NodeId) -> bool {
    styles
        .get(node)
        .is_some_and(|s| s.writing_mode != WritingMode::HorizontalTb)
}

/// What layout says matches `:target-current`; empty (the default) when the page has no
/// scroll markers, so such a page is laid out once.
pub(crate) fn scroll_states(doc: &Document, styles: &StyleMap, tree: &FragmentTree) -> ScrollStates {
    let mut states = ScrollStates::default();
    let elements: Vec<NodeId> = doc
        .descendants(NodeId::DOCUMENT)
        .filter(|&n| doc.is_element(n) && styles.get(n).is_some())
        .collect();
    let groups = elements.iter().any(|&n| styles.scroll_marker_group(n).is_some());
    let target_groups = elements
        .iter()
        .any(|&n| styles.get(n).is_some_and(|s| s.scroll_target_group));
    let columns = !tree.columns.is_empty() && elements.iter().any(|&n| styles.column_markers(n).is_some());
    if !groups && !target_groups && !columns {
        return states;
    }
    let geometry = Geometry::of(tree);
    let scroller = |n: NodeId| styles.get(n).is_some_and(|s| s.is_scroll_container());
    if groups {
        for &group in &elements {
            let style = &styles.get(group).unwrap();
            let root = doc.parent(group) == Some(NodeId::DOCUMENT);
            if styles.scroll_marker_group(group).is_none()
                || style.scroll_marker_group == ScrollMarkerGroup::None
                || !(root || style.is_scroll_container())
            {
                continue;
            }
            // The markers of the elements it scrolls, not those of a nested scroller's.
            let mut targets = Vec::new();
            let mut stack: Vec<NodeId> = doc.children(group).collect();
            stack.reverse();
            while let Some(n) = stack.pop() {
                let Some(s) = styles.get(n) else { continue };
                if s.display == Display::None {
                    continue;
                }
                if styles.scroll_marker(n).is_some()
                    && let Some(r) = geometry.rects.get(&n)
                {
                    targets.push((n, *r));
                }
                if !s.is_scroll_container() {
                    let at = stack.len();
                    stack.extend(doc.children(n));
                    stack[at..].reverse();
                }
            }
            if let Some(n) = select(&targets, geometry.port(group), vertical(styles, group)) {
                states.current_markers.push(n);
            }
        }
    }
    if target_groups {
        for &group in &elements {
            if !styles.get(group).is_some_and(|s| s.scroll_target_group) {
                continue;
            }
            // Its anchors to an element of the page, by the first target's scroller.
            let mut targets = Vec::new();
            let mut port = None;
            for anchor in doc.descendants(group) {
                if !(doc.is_html_element(anchor, "a") || doc.is_html_element(anchor, "area")) {
                    continue;
                }
                let Some(fragment) = doc.attr(anchor, "href").and_then(|h| h.strip_prefix('#')) else {
                    continue;
                };
                let Some(target) = crate::states::fragment_target(doc, fragment) else {
                    continue;
                };
                let Some(rect) = geometry.rects.get(&target) else {
                    continue;
                };
                let owner = doc.ancestors(target).find(|&a| scroller(a));
                if *port.get_or_insert(owner) != owner {
                    continue;
                }
                targets.push((anchor, *rect));
            }
            let owner = port.flatten();
            let vertical = owner.is_some_and(|o| vertical(styles, o));
            let port = owner.map(|o| geometry.port(o)).unwrap_or_default();
            if let Some(anchor) = select(&targets, port, vertical) {
                states.current_anchors.push(anchor);
            }
        }
    }
    if columns {
        for &(node, count, pitch) in &tree.columns {
            if styles.column_markers(node).is_none() {
                continue;
            }
            let offset = geometry.port(node).offset.0;
            let current = if pitch > 0. {
                ((offset + 0.5) / pitch).floor().max(0.) as usize
            } else {
                0
            };
            states.columns.push((node, count, current.min(count.saturating_sub(1))));
        }
    }
    states.current_markers.sort();
    states.current_anchors.sort();
    states
}
