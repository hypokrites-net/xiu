//! Scroll containers' offsets (css-overflow-3 §2-3): kept per element in the session,
//! clamped to each container's scroll range after every layout, set on the fragments
//! before painting, and moved by the wheel and the keyboard with scroll chaining
//! (css-overscroll-1 §3).

use std::collections::HashMap;
use std::sync::Arc;

use lhtml_css::properties::{Display, Float, Overflow, OverscrollBehavior, VisualBox};
use lhtml_dom::NodeId;
use lhtml_layout::{BoxFragment, Edges, Fragment, FragmentKind, FragmentTree, Rect, Scrolled, overflow_sides};

/// How far an arrow key scrolls, in CSS px.
pub(crate) const LINE: f32 = 40.;
/// How much of its scrollport a page key scrolls.
pub(crate) const PAGE: f32 = 0.875;

/// One scroll container on a path from the root: what scrolling it needs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub node: NodeId,
    pub offset: (f32, f32),
    pub range: (f32, f32),
    pub scrolls: (bool, bool),
    pub chains: (bool, bool),
    pub port: (f32, f32),
}

impl Frame {
    fn of(b: &BoxFragment, node: NodeId) -> Frame {
        let range = b.scroll_range();
        let s = &b.style;
        let user = |o: Overflow| o.user_scrollable();
        let chains = |o: OverscrollBehavior| o.chains();
        let port = b.padding_box();
        Frame {
            node,
            offset: b.scroll_offset,
            range: (range.width, range.height),
            scrolls: (user(s.overflow_x), user(s.overflow_y)),
            chains: (chains(s.overscroll_behavior_x), chains(s.overscroll_behavior_y)),
            port: (port.width, port.height),
        }
    }
}

fn clamp(v: f32, range: f32) -> f32 {
    if v.is_finite() { v.clamp(0., range.max(0.)) } else { 0. }
}

/// Physical clip limits in the parent's coordinates, as in the painter. A scroller
/// can inset its content clip but cannot expose content beyond its scrollport.
fn clip_edges(b: &BoxFragment) -> Edges {
    let margin = b.style.overflow_clip_margin;
    let padding = b.padding_box();
    let edge = match margin.edge {
        VisualBox::ContentBox => b.content,
        VisualBox::PaddingBox => padding,
        VisualBox::BorderBox => b.border_box(),
    };
    let axis = |overflow, lo: f32, hi: f32, start: f32, end: f32| {
        let clip = (lo - margin.margin, hi + margin.margin);
        match overflow {
            Overflow::Visible => (f32::NEG_INFINITY, f32::INFINITY),
            Overflow::Clip => clip,
            _ if margin.edge == VisualBox::BorderBox => (start, end),
            _ => (start.max(clip.0), end.min(clip.1)),
        }
    };
    let (left, right) = axis(b.style.overflow_x, edge.x, edge.right(), padding.x, padding.right());
    let (top, bottom) = axis(b.style.overflow_y, edge.y, edge.bottom(), padding.y, padding.bottom());
    Edges {
        left,
        right,
        top,
        bottom,
    }
}

/// The clip a box puts on its children, in its parent's coordinates (an axis it does not
/// clip is wider than any page), or `None`.
pub(crate) fn child_clip(b: &BoxFragment) -> Option<Rect> {
    // a scrolling table's overflow is its wrapper's: it does not clip (as in the painter)
    let table = matches!(b.style.display, Display::Table | Display::InlineTable)
        && (b.style.overflow_x.user_scrollable() || b.style.overflow_y.user_scrollable());
    let clips = b.style.overflow_not_visible()
        && !table
        && (b.scrollable_overflow.is_some() || matches!(b.kind, FragmentKind::Block | FragmentKind::InlineBlock));
    clips.then(|| {
        let e = clip_edges(b);
        let far = |v: f32| v.clamp(-1e7, 1e7);
        let (x, y) = (far(e.left), far(e.top));
        Rect::new(x, y, far(e.right) - x, far(e.bottom) - y)
    })
}

/// Layout records positive border-box overflow. Also measure in-flow margin
/// edges and overflow before the origin, stopping at nested scrollports. Transformed
/// boxes are measured where they are drawn, or left out.
fn flow_bounds(parent: &BoxFragment, transformed: bool) -> Option<Rect> {
    let items = matches!(
        parent.style.display,
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
    );
    parent
        .children
        .iter()
        .filter_map(|f| fragment_bounds(f, items, transformed))
        .reduce(|a, b| a.union(&b))
}

fn fragment_bounds(child: &Fragment, item: bool, transformed: bool) -> Option<Rect> {
    let b = match child {
        Fragment::Box(b) if b.style.position.is_absolute() => return None,
        Fragment::Box(b) => match b.transform_at(0., 0.) {
            None => b,
            Some(_) if !transformed => return None,
            Some(map) => return laid_out_bounds(b, item, true).map(|r| map.bounds(r)),
        },
        Fragment::Line(l) => {
            let content = l.children.iter().filter_map(|f| fragment_bounds(f, true, transformed));
            return Some(content.fold(l.rect, |r, c| r.union(&c.translate(l.rect.x, l.rect.y))));
        }
        Fragment::Text(t) => return Some(t.rect),
    };
    laid_out_bounds(b, item, transformed)
}

/// The bounds of a box and its contents, before its own transform.
fn laid_out_bounds(b: &BoxFragment, item: bool, transformed: bool) -> Option<Rect> {
    // Normal block layout absorbs leftover width into a used horizontal
    // margin. That space does not travel with a relatively positioned block.
    let mut bounds = b.border_box();
    if item {
        bounds = bounds.union(&b.margin_box());
    } else {
        bounds.height += b.margin.bottom.max(0.);
    }
    if b.scrollable_overflow.is_some() {
        return Some(bounds);
    }
    let Some(inner) = flow_bounds(b, transformed) else {
        return Some(bounds);
    };
    let inner = inner.translate(b.content.x, b.content.y);
    if !b.style.overflow_not_visible() {
        return Some(bounds.union(&inner));
    }
    let clip = clip_edges(b);
    let x = inner.x.max(clip.left);
    let y = inner.y.max(clip.top);
    let right = inner.right().min(clip.right);
    let bottom = inner.bottom().min(clip.bottom);
    if right >= x && bottom >= y {
        bounds = bounds.union(&Rect::new(x, y, right - x, bottom - y));
    }
    Some(bounds)
}

/// Display-list offsets are nonnegative. Translate the children and the
/// initial offset together so the first paint keeps layout's alignment.
fn prepare_area(b: &mut BoxFragment, mut area: Rect) -> (f32, f32) {
    // Padding is kept around the contents where they were laid out; layout has counted
    // what transforms draw past the end edges.
    let bounds = flow_bounds(b, false).unwrap_or_default();
    let (across, down) = overflow_sides(&b.style);
    let (mut dx, mut dy) = (0., 0.);
    if across.before || down.before {
        let drawn = flow_bounds(b, true).unwrap_or_default();
        if across.before {
            dx = (-bounds.x).max(-drawn.x - b.padding.left).max(0.);
        }
        if down.before {
            dy = (-bounds.y).max(-drawn.y - b.padding.top).max(0.);
        }
    }
    if across.after {
        area.width = area.width.max(bounds.right() + b.padding.horizontal());
    }
    if down.after {
        area.height = area.height.max(bounds.bottom() + b.padding.vertical());
    }
    area.width += dx;
    area.height += dy;
    b.scrollable_overflow = Some(area);
    b.scroll_origin.0 += dx;
    b.scroll_origin.1 += dy;
    if dx != 0. || dy != 0. {
        for child in Arc::make_mut(&mut b.children) {
            let rect = match child {
                Fragment::Box(c) => &mut c.content,
                Fragment::Line(l) => &mut l.rect,
                Fragment::Text(t) => &mut t.rect,
            };
            *rect = rect.translate(dx, dy);
        }
    }
    (dx, dy)
}

/// How far a box's own in-flow contents reach in its content box, with their margins: what the end
/// padding of a box that does not scroll follows. What overflows its contents is not among them.
fn own_ends(b: &BoxFragment) -> (f32, f32) {
    let items = matches!(
        b.style.display,
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
    );
    let mut ends = (0f32, 0f32);
    for child in b.children.iter() {
        let (right, bottom) = match child {
            Fragment::Box(c) if c.style.position.is_absolute() || c.style.float != Float::None => continue,
            Fragment::Box(c) if c.kind == FragmentKind::AnonymousBlock => {
                let inner = own_ends(c);
                (c.content.x + inner.0, c.content.y + inner.1)
            }
            Fragment::Box(c) => {
                let rect = c.border_box();
                // The used margin of a block takes up what is left of the line.
                let after = if items {
                    c.margin.right
                } else {
                    c.style.margin_right.resolve(Some(b.content.width)).unwrap_or(0.)
                };
                // An automatic height ends below every margin that is inside.
                let below = if b.style.height.is_auto() {
                    c.margin.bottom.min(0.)
                } else {
                    c.margin.bottom
                };
                (rect.right() + after, rect.bottom() + below)
            }
            Fragment::Line(l) => {
                let right = l.children.iter().map(|f| match f {
                    Fragment::Box(c) => c.margin_box().right(),
                    Fragment::Line(l) => l.rect.right(),
                    Fragment::Text(t) => t.rect.right(),
                });
                (l.rect.x + right.fold(0., f32::max), l.rect.bottom())
            }
            Fragment::Text(t) => (t.rect.right(), t.rect.bottom()),
        };
        ends = (ends.0.max(right), ends.1.max(bottom));
    }
    ends
}

/// A box's whole scrollable overflow, a scroll container's as [`apply`] left it.
pub(crate) fn whole_area(b: &BoxFragment) -> Rect {
    if let Some(area) = b.scrollable_overflow {
        return area;
    }
    let mut area = b.overflow_area();
    let (across, down) = overflow_sides(&b.style);
    let (right, bottom) = own_ends(b);
    if across.after {
        area.width = area.width.max(right + b.padding.horizontal());
    }
    if down.after {
        area.height = area.height.max(bottom + b.padding.vertical());
    }
    if across.before || down.before {
        let drawn = flow_bounds(b, true).unwrap_or_default();
        if across.before {
            area.width += (-drawn.x - b.padding.left).max(0.);
        }
        if down.before {
            area.height += (-drawn.y - b.padding.top).max(0.);
        }
    }
    area
}

type Offsets = HashMap<NodeId, (f32, f32)>;

/// Clamp saved positions and discard those whose boxes ceased to be scroll containers. `origins`
/// has every scroll container's origin as this left it: a position is kept as far from there
/// when a layout moves it.
pub(crate) fn apply(tree: &mut FragmentTree, offsets: &mut Offsets, origins: &mut Offsets) {
    fn has_frame(children: &[Fragment]) -> bool {
        children.iter().any(|child| match child {
            Fragment::Box(b) => b.scrollable_overflow.is_some() || has_frame(&b.children),
            Fragment::Line(l) => has_frame(&l.children),
            Fragment::Text(_) => false,
        })
    }
    fn walk(b: &mut BoxFragment, saved: (&Offsets, &Offsets), offsets: &mut Offsets, origins: &mut Offsets) {
        if let Some(area) = b.scrollable_overflow {
            let initial = prepare_area(b, area);
            let range = b.scroll_range();
            let stored = b.node.and_then(|n| {
                let (x, y) = *saved.0.get(&n)?;
                let was = saved.1.get(&n).unwrap_or(&b.scroll_origin);
                Some((x + b.scroll_origin.0 - was.0, y + b.scroll_origin.1 - was.1))
            });
            if let Some(n) = b.node {
                origins.insert(n, b.scroll_origin);
            }
            let wanted = stored.unwrap_or(initial);
            let offset = (clamp(wanted.0, range.width), clamp(wanted.1, range.height));
            if let Some(n) = b.node
                && (stored.is_some() || offset != (0., 0.))
            {
                offsets.insert(n, offset);
            }
            b.scroll_offset = offset;
        }
        if Arc::strong_count(&b.children) > 1 && !has_frame(&b.children) {
            return;
        }
        for child in Arc::make_mut(&mut b.children) {
            match child {
                Fragment::Box(c) => walk(c, saved, offsets, origins),
                Fragment::Line(l) => {
                    for f in &mut l.children {
                        if let Fragment::Box(c) = f {
                            walk(c, saved, offsets, origins);
                        }
                    }
                }
                Fragment::Text(_) => {}
            }
        }
    }
    let saved = (std::mem::take(offsets), std::mem::take(origins));
    if let Some(root) = tree.root.as_mut() {
        walk(root, (&saved.0, &saved.1), offsets, origins);
    }
}

/// The scroll containers under a document point, outermost first: the topmost box's
/// (later boxes paint over earlier ones), each through its ancestors' clips and offsets.
pub(crate) fn frames_at(tree: &FragmentTree, x: f32, y: f32) -> Vec<Frame> {
    fn inside(r: &Rect, x: f32, y: f32) -> bool {
        x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
    }
    fn walk(
        children: &[Fragment],
        (ox, oy): (f32, f32),
        moved: Scrolled,
        (x, y): (f32, f32),
        out: &mut Vec<Frame>,
    ) -> bool {
        for child in children.iter().rev() {
            match child {
                Fragment::Box(b) => {
                    let ((ox, oy), inner) = moved.enter(b, (ox, oy));
                    // the point where the box was laid out, before its transform
                    let (x, y) = match b.transform_at(ox, oy).map(|t| t.inverse()) {
                        None => (x, y),
                        Some(Some(back)) => back.apply(x, y),
                        Some(None) => continue,
                    };
                    let frame = b
                        .scrollable_overflow
                        .is_some()
                        .then(|| b.node.map(|n| Frame::of(b, n)))
                        .flatten();
                    if b.style.overflow_not_visible()
                        && (frame.is_some() || matches!(b.kind, FragmentKind::Block | FragmentKind::InlineBlock))
                    {
                        let clip = clip_edges(b);
                        if x < ox + clip.left || x >= ox + clip.right || y < oy + clip.top || y >= oy + clip.bottom {
                            // An inset clip hides descendants, not the scrollport's own padding.
                            if let Some(f) = frame
                                && inside(&b.padding_box().translate(ox, oy), x, y)
                            {
                                out.push(f);
                                return true;
                            }
                            continue;
                        }
                    }
                    let at = out.len();
                    let (cx, cy) = (
                        ox + b.content.x - b.scroll_offset.0,
                        oy + b.content.y - b.scroll_offset.1,
                    );
                    if walk(&b.children, (cx, cy), inner, (x, y), out) {
                        if let Some(f) = frame {
                            out.insert(at, f);
                        }
                        return true;
                    }
                    if let Some(f) = frame {
                        out.push(f);
                        return true;
                    }
                    if inside(&b.border_box().translate(ox, oy), x, y) {
                        return true;
                    }
                }
                Fragment::Line(l) => {
                    if walk(&l.children, (ox + l.rect.x, oy + l.rect.y), moved, (x, y), out) {
                        return true;
                    }
                }
                Fragment::Text(_) => {}
            }
        }
        false
    }
    let mut out = Vec::new();
    if let Some(root) = &tree.root {
        let (left, top) = tree.page_origin();
        walk(
            &root.children,
            (left + root.content.x, top + root.content.y),
            Scrolled::page(tree),
            (x, y),
            &mut out,
        );
    }
    out
}

/// The scroll containers from the root down to `node`'s (itself included when it is one),
/// outermost first; empty when it has no box.
pub(crate) fn frames_to(tree: &FragmentTree, node: NodeId) -> Vec<Frame> {
    fn walk(children: &[Fragment], node: NodeId, out: &mut Vec<Frame>) -> bool {
        for child in children {
            let found = match child {
                Fragment::Box(b) => {
                    let frame = b
                        .scrollable_overflow
                        .is_some()
                        .then(|| b.node.map(|n| Frame::of(b, n)))
                        .flatten();
                    if let Some(f) = frame {
                        out.push(f);
                    }
                    if b.node == Some(node) {
                        // The fieldset element owns the offset of its anonymous content box.
                        if frame.is_none() && b.style.fieldset_layout {
                            for child in b.children.iter() {
                                if let Fragment::Box(port) = child
                                    && port.node == Some(node)
                                    && port.scrollable_overflow.is_some()
                                {
                                    out.push(Frame::of(port, node));
                                    break;
                                }
                            }
                        }
                        true
                    } else if walk(&b.children, node, out) {
                        true
                    } else {
                        if frame.is_some() {
                            out.pop();
                        }
                        false
                    }
                }
                Fragment::Line(l) => walk(&l.children, node, out),
                Fragment::Text(_) => false,
            };
            if found {
                return true;
            }
        }
        false
    }
    let mut out = Vec::new();
    if let Some(root) = &tree.root {
        walk(&root.children, node, &mut out);
    }
    out
}

/// Scrolls a chain (outermost first) by a delta: each axis goes to the innermost frame
/// that can still move on it, the rest on outwards unless a frame's `overscroll-behavior`
/// stops it. Returns each moved frame with how far it moved, innermost first, and what was
/// left for the document.
/// A scroll container moved, and by how much on each axis.
pub(crate) type Moved = (NodeId, f32, f32);

pub(crate) fn scroll_chain(
    chain: &[Frame],
    offsets: &mut HashMap<NodeId, (f32, f32)>,
    dx: f32,
    dy: f32,
) -> (Vec<Moved>, (f32, f32)) {
    let mut moved: Vec<Moved> = Vec::new();
    let mut left = [dx, dy];
    for (axis, left) in left.iter_mut().enumerate() {
        for f in chain.iter().rev() {
            if *left == 0. {
                break;
            }
            let (scrolls, range, chains) = if axis == 0 {
                (f.scrolls.0, f.range.0, f.chains.0)
            } else {
                (f.scrolls.1, f.range.1, f.chains.1)
            };
            if scrolls {
                let entry = offsets.entry(f.node).or_insert(f.offset);
                let current = if axis == 0 { &mut entry.0 } else { &mut entry.1 };
                let next = clamp(*current + *left, range);
                let delta = next - *current;
                *current = next;
                *left -= delta;
                if delta != 0. {
                    match moved.iter_mut().find(|m| m.0 == f.node) {
                        Some(m) if axis == 0 => m.1 += delta,
                        Some(m) => m.2 += delta,
                        None if axis == 0 => moved.push((f.node, delta, 0.)),
                        None => moved.push((f.node, 0., delta)),
                    }
                }
            }
            if !chains {
                *left = 0.;
            }
        }
    }
    (moved, (left[0], left[1]))
}
