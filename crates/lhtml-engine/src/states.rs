//! Hover, active and focus (selectors-4 §9-10): what the session's input sets, and which
//! elements a change can restyle. The session owns the state; matching reads it through
//! [`ElementStates`].

use lhtml_css::properties::{Display, Visibility};
use lhtml_css::{ElementStates, StateUse, StyleMap};
use lhtml_dom::{Document, NodeId};
use lhtml_layout::{BoxFragment, Clips, Fragment, FragmentTree, Scrolled};
use lhtml_text::TextSystem;

use crate::DocumentSession;
use crate::elements::{Input, Key};

/// The node of the last box or text painted at a document point (text counts for its
/// parent element; hidden boxes are not hit), with the point relative to its box's content
/// origin. Follows transforms, scroll offsets and clips, as the page is drawn.
fn hit_box(tree: &FragmentTree, text: &dyn TextSystem, x: f32, y: f32) -> Option<(NodeId, f32, f32)> {
    type Found = Option<(NodeId, f32, f32)>;
    fn inside(r: lhtml_layout::Rect, x: f32, y: f32) -> bool {
        x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
    }
    // `shown`: whether the point is inside the clips
    fn walk_box(
        b: &BoxFragment,
        text: &dyn TextSystem,
        at: (f32, f32),
        moved: Scrolled,
        (x, y): (f32, f32),
        shown: Clips<bool>,
        found: &mut Found,
    ) {
        let ((ox, oy), moved) = moved.enter(b, at);
        let (x, y) = match b.transform_at(ox, oy).map(|t| t.inverse()) {
            None => (x, y),
            Some(Some(back)) => back.apply(x, y),
            Some(None) => return,
        };
        let mut inner = shown.around(b);
        if let Some(n) = b.node
            && inner
            && b.style.visibility == Visibility::Visible
            && inside(b.border_box().translate(ox, oy), x, y)
        {
            *found = Some((n, x - ox - b.content.x, y - oy - b.content.y));
        }
        inner &= crate::scroll::child_clip(b).is_none_or(|clip| inside(clip.translate(ox, oy), x, y));
        let (sx, sy) = b.scroll_offset;
        let origin = (ox + b.content.x - sx, oy + b.content.y - sy);
        walk(&b.children, text, origin, moved, (x, y), shown.inside(b, inner), found);
    }
    fn walk(
        children: &[Fragment],
        text: &dyn TextSystem,
        (ox, oy): (f32, f32),
        moved: Scrolled,
        (x, y): (f32, f32),
        shown: Clips<bool>,
        found: &mut Found,
    ) {
        for f in children {
            match f {
                Fragment::Box(b) => walk_box(b, text, (ox, oy), moved, (x, y), shown, found),
                Fragment::Line(l) => walk(
                    &l.children,
                    text,
                    (ox + l.rect.x, oy + l.rect.y),
                    moved,
                    (x, y),
                    shown,
                    found,
                ),
                Fragment::Text(t) => {
                    if let Some(n) = t.node
                        && shown.flow()
                        && t.style.visibility == Visibility::Visible
                        && t.hit_regions(text, (ox, oy)).any(|(r, placed)| {
                            placed.inverse().is_some_and(|back| {
                                let (x, y) = back.apply(x, y);
                                inside(r, x, y)
                            })
                        })
                    {
                        *found = Some((n, x - ox, y - oy));
                    }
                }
            }
        }
    }
    let mut found = None;
    if let Some(root) = &tree.root {
        walk_box(
            root,
            text,
            tree.page_origin(),
            Scrolled::page(tree),
            (x, y),
            Clips::new(true),
            &mut found,
        );
    }
    found
}

fn element_of(doc: &Document, node: Option<NodeId>) -> Option<NodeId> {
    let n = node?;
    std::iter::once(n).chain(doc.ancestors(n)).find(|&a| doc.is_element(a))
}

fn rendered(doc: &Document, styles: &StyleMap, n: NodeId) -> bool {
    let Some(style) = styles.get(n) else { return false };
    style.visibility == Visibility::Visible
        && std::iter::once(n)
            .chain(doc.ancestors(n))
            .all(|a| styles.get(a).is_none_or(|s| s.display != Display::None))
}

fn tabindex(doc: &Document, n: NodeId) -> Option<i32> {
    doc.attr(n, "tabindex")?.trim().parse().ok()
}

/// Whether an element takes focus (HTML's focusable areas, the common ones): links,
/// buttons, form controls, a details element's summary, anything with a tabindex.
/// `sequential`: whether Tab stops on it (a negative tabindex does not).
fn focusable(doc: &Document, styles: &StyleMap, n: NodeId, sequential: bool) -> bool {
    let html = |tag| doc.is_html_element(n, tag);
    let control = ["button", "input", "select", "textarea"].into_iter().any(html);
    if control && crate::elements::forms::disabled(doc, n) {
        return false;
    }
    if html("input") && doc.attr(n, "type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")) {
        return false;
    }
    if !rendered(doc, styles, n) {
        return false;
    }
    if let Some(index) = tabindex(doc, n) {
        return !sequential || index >= 0;
    }
    control
        || ((html("a") || html("area")) && doc.attr(n, "href").is_some())
        || (html("summary") && doc.parent(n).is_some_and(|p| doc.is_html_element(p, "details")))
}

/// Process autofocus once, after styles establish which elements are visible.
pub(crate) fn autofocus(session: &mut DocumentSession) -> bool {
    if session.states.target.is_some() || session.states.focus.is_some() {
        return false;
    }
    let Some(node) = session
        .document
        .shadow_including_descendants(NodeId::DOCUMENT)
        .find(|&n| {
            session.document.attr(n, "autofocus").is_some() && focusable(&session.document, &session.styles, n, false)
        })
    else {
        return false;
    };
    session.elements.focus = session.elements.actionable(node).then_some(node);
    session.states.focus = Some(node);
    session.states.focus_visible = true;
    true
}

/// Tab's order: positive tabindex ascending, then the rest in tree order (HTML §6.6.3).
pub(crate) fn tab_order(doc: &Document, styles: &StyleMap) -> Vec<NodeId> {
    let mut stops: Vec<(i32, NodeId)> = doc
        .descendants(NodeId::DOCUMENT)
        .filter(|&n| doc.is_element(n) && focusable(doc, styles, n, true))
        .map(|n| (tabindex(doc, n).filter(|&i| i > 0).unwrap_or(i32::MAX), n))
        .collect();
    stops.sort_by_key(|&(index, _)| index);
    stops.into_iter().map(|(_, n)| n).collect()
}

/// A control that takes typed text: pointer focus shows a ring on it too (§9.4).
fn takes_text(doc: &Document, n: NodeId) -> bool {
    if doc.is_html_element(n, "textarea") || doc.attr(n, "contenteditable").is_some() {
        return true;
    }
    doc.is_html_element(n, "input")
        && !matches!(
            doc.attr(n, "type").map(str::to_ascii_lowercase).as_deref(),
            Some(
                "button" | "submit" | "reset" | "checkbox" | "radio" | "range" | "color" | "file" | "image" | "hidden"
            )
        )
}

fn point_hit(session: &DocumentSession, text: &dyn TextSystem, x: f32, y: f32) -> Option<NodeId> {
    if !session.elements.has_widgets() {
        let (node, x, y) = hit_box(&session.fragments, text, x, y)?;
        // inside an inline SVG, the topmost painted element; the svg itself elsewhere
        if let Some(regions) = session.svg_regions.get(&node) {
            return crate::loading::svg_hit(regions, x, y).or(Some(node));
        }
        element_of(&session.document, Some(node))
    } else {
        element_of(&session.document, session.elements.hit(x, y))
    }
}

/// A pointer press focuses the nearest focusable element at or above the hit, and
/// clears focus when there is none (§9.4: shown only for text controls).
fn pointer_focus(session: &mut DocumentSession, text: &dyn TextSystem, x: f32, y: f32) {
    let (doc, styles) = (&session.document, &session.styles);
    let target = point_hit(session, text, x, y).and_then(|n| {
        std::iter::once(n)
            .chain(doc.ancestors(n))
            .find(|&a| doc.is_element(a) && focusable(doc, styles, a, false))
    });
    session.states.focus = target;
    session.states.focus_visible = target.is_some_and(|n| takes_text(doc, n));
}

/// Updates hover, active and focus for one input. `kit_focus` is the lm-* controls' own
/// focus before the input: on a page with them, they own Tab and clicks, and the state
/// follows their focus.
pub(crate) fn track(session: &mut DocumentSession, text: &dyn TextSystem, input: Input, kit_focus: Option<NodeId>) {
    // the kit's own widgets (menus, tabs) keep their focus model; form controls and
    // summaries follow the document's tab order
    let kit = session.elements.has_widgets();
    match input {
        Input::PointerMove { x, y } => session.states.hover = point_hit(session, text, x, y),
        Input::PointerLeave => session.states.hover = None,
        Input::PointerDown { x, y } => {
            session.states.active = point_hit(session, text, x, y);
            if !kit {
                pointer_focus(session, text, x, y);
            }
        }
        Input::PointerUp { .. } => session.states.active = None,
        Input::Pointer { x, y, secondary: false } if !kit => pointer_focus(session, text, x, y),
        // a touch has no hover; the finger only activates
        Input::TouchStart { x, y, .. } => session.states.active = point_hit(session, text, x, y),
        Input::TouchEnd { .. } | Input::TouchCancel => session.states.active = None,
        Input::Key(key @ (Key::Tab | Key::BackTab)) if !kit => {
            let order = tab_order(&session.document, &session.styles);
            let current = session.states.focus.and_then(|f| order.iter().position(|&n| n == f));
            let next = match (key, current) {
                (_, _) if order.is_empty() => None,
                (Key::Tab, Some(i)) => Some((i + 1) % order.len()),
                (Key::Tab, None) => Some(0),
                (_, Some(i)) => Some((i + order.len() - 1) % order.len()),
                (_, None) => Some(order.len() - 1),
            };
            session.states.focus = next.map(|i| order[i]);
            session.states.focus_visible = true;
            // typing goes to the kit's focus: it follows a focused form control
            session.elements.focus = session.states.focus.filter(|&n| session.elements.actionable(n));
            return;
        }
        // Keyboard use can reveal the focus ring without moving focus (§9.4).
        Input::Key(_) if session.states.focus.is_some() => session.states.focus_visible = true,
        _ => {}
    }
    if session.elements.focus != kit_focus {
        session.states.focus = session.elements.focus;
        session.states.focus_visible =
            matches!(input, Input::Key(_)) || session.elements.focus.is_some_and(|n| takes_text(&session.document, n));
    }
}

/// The element a URL fragment names (HTML "find a potential indicated element"): the
/// first element in tree order whose id is the fragment, else the first `a` whose name is;
/// the raw fragment first, then percent-decoded. An empty fragment names nothing.
pub(crate) fn fragment_target(doc: &Document, fragment: &str) -> Option<NodeId> {
    let decoded = percent_decode(fragment);
    [fragment, decoded.as_str()]
        .into_iter()
        .filter(|f| !f.is_empty())
        .find_map(|f| {
            let mut elements = doc.descendants(NodeId::DOCUMENT).filter(|&n| doc.is_element(n));
            let by_id = elements.find(|&n| doc.attr(n, "id") == Some(f));
            by_id.or_else(|| {
                doc.descendants(NodeId::DOCUMENT)
                    .find(|&n| doc.is_html_element(n, "a") && doc.attr(n, "name") == Some(f))
            })
        })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The inclusive ancestors of one chain and not the other.
fn chain_difference(doc: &Document, a: Option<NodeId>, b: Option<NodeId>, out: &mut Vec<NodeId>) {
    let chain = |n: Option<NodeId>| -> Vec<NodeId> {
        n.map(|n| {
            std::iter::once(n)
                .chain(doc.ancestors(n))
                .filter(|&a| doc.is_element(a))
                .collect()
        })
        .unwrap_or_default()
    };
    let (a, b) = (chain(a), chain(b));
    out.extend(a.iter().filter(|n| !b.contains(n)));
    out.extend(b.iter().filter(|n| !a.contains(n)));
}

/// The elements whose state pseudo-classes match differently between two states, for
/// the pseudo-classes the rules use, each with no ancestor also in the list (restyling a
/// branch covers its descendants).
pub(crate) fn dirty(doc: &Document, used: StateUse, before: &ElementStates, after: &ElementStates) -> Vec<NodeId> {
    let mut out = Vec::new();
    if used.hover && before.hover != after.hover {
        chain_difference(doc, before.hover, after.hover, &mut out);
    }
    if used.active && before.active != after.active {
        chain_difference(doc, before.active, after.active, &mut out);
    }
    if used.focus && before.focus != after.focus {
        out.extend(before.focus.iter().chain(after.focus.iter()));
        chain_difference(doc, before.focus, after.focus, &mut out);
    }
    if used.focus_visible {
        let visible = |s: &ElementStates| s.focus.filter(|_| s.focus_visible);
        if visible(before) != visible(after) {
            out.extend(visible(before));
            out.extend(visible(after));
        }
    }
    if used.target && before.target != after.target {
        out.extend(before.target.iter().chain(after.target.iter()));
    }
    out.sort_unstable();
    out.dedup();
    let all = out.clone();
    out.retain(|&n| !doc.ancestors(n).any(|a| all.contains(&a)));
    out
}

/// How long a `data-transition="fade"` state switch takes, in ms of the host clock.
pub(crate) const FADE_MS: f32 = 300.0;

/// A state switch fading in: the element shown and the clock time the switch happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fade {
    pub(crate) node: NodeId,
    pub(crate) start_ms: f32,
}

/// The fade a switch to `target` starts at `now_ms`: the target or its nearest ancestor
/// carrying `data-transition` says `fade` (ASCII case-insensitive, trimmed). None without
/// a target, with another or no value, on a page that is a still, or when the user asks for
/// reduced motion (the switch then shows at once).
pub(crate) fn fade_for(doc: &Document, target: Option<NodeId>, reduced_motion: bool, now_ms: f32) -> Option<Fade> {
    let node = target?;
    if reduced_motion || now_ms == crate::STILL {
        return None;
    }
    let value = std::iter::once(node)
        .chain(doc.ancestors(node))
        .find_map(|n| doc.attr(n, "data-transition"))?;
    value
        .trim()
        .eq_ignore_ascii_case("fade")
        .then_some(Fade { node, start_ms: now_ms })
}

/// The fading element's opacity factor at `now_ms`: from 0 at the switch, linearly to 1
/// after [`FADE_MS`]. None once the fade has finished (or before it started).
pub(crate) fn fade_alpha(fade: Fade, now_ms: f32) -> Option<f32> {
    let t = (now_ms - fade.start_ms) / FADE_MS;
    (0.0..1.0).contains(&t).then_some(t)
}

/// Multiplies the opacity of every box fragment `node` generated by `alpha`.
pub(crate) fn apply_fade(tree: &mut FragmentTree, node: NodeId, alpha: f32) {
    fn boxed(b: &mut BoxFragment, node: NodeId, alpha: f32) {
        if b.node == Some(node) {
            let mut style = (*b.style).clone();
            style.opacity *= alpha;
            b.style = std::sync::Arc::new(style);
            return;
        }
        list(std::sync::Arc::make_mut(&mut b.children).as_mut_slice(), node, alpha);
    }
    fn list(children: &mut [Fragment], node: NodeId, alpha: f32) {
        for f in children {
            match f {
                Fragment::Box(b) => boxed(b, node, alpha),
                Fragment::Line(l) => list(&mut l.children, node, alpha),
                Fragment::Text(_) => {}
            }
        }
    }
    if let Some(root) = tree.root.as_mut() {
        boxed(root, node, alpha);
    }
}
