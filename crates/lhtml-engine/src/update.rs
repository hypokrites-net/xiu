//! Changing a loaded document in place: [`Engine::update`].
//!
//! A host hands over the changed tree and the nodes it changed. When what the document loads is the same as before, only
//! styles, boxes and fragments are made again, for the changed branches where nothing else can depend on them. When a
//! sheet, an image, a frame or another thing the load looks for differs, the load's discovery runs again over the tree,
//! without parsing it, and takes from the session what was already fetched. Either way the page is the one a fresh load
//! of that tree gives, and it keeps what the reader did: focus, typed values, scroll offsets and open details.

use std::collections::HashSet;
use std::fmt;

use lhtml_dom::{Document, Namespace, NodeData, NodeId};
use lhtml_parse::MAX_TREE_DEPTH;
use lhtml_resource::ResourceResolver;
use lhtml_text::TextSystem;

use crate::loading::{Kept, ResolverPolicy};
use crate::{DocumentSession, Engine, Step, elements, on_engine_stack, states};

/// What an update did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Update {
    /// Nothing that shows changed: the page was not drawn again.
    Unchanged,
    /// The page was styled again with the resources it had, and not yet laid out.
    Styles,
    /// The page was styled and laid out again with the resources it had.
    Layout,
    /// The document's resources were discovered again.
    Resources,
}

/// Why a changed tree cannot be shown. The session is as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateError {
    /// Its elements nest deeper than a parser lets them ([`MAX_TREE_DEPTH`]).
    TooDeep,
    /// It has more nodes, or more text, than the engine's tree limits.
    TooLarge,
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooDeep => "the changed document nests too deep",
            Self::TooLarge => "the changed document is too large",
        })
    }
}

impl std::error::Error for UpdateError {}

/// The nodes in the page's tree, shadow trees included, by index.
pub(crate) fn connected(doc: &Document) -> Vec<bool> {
    let mut connected = vec![false; doc.len()];
    connected[NodeId::DOCUMENT.index()] = true;
    for id in doc.shadow_including_descendants(NodeId::DOCUMENT) {
        connected[id.index()] = true;
        // The walk visits a shadow root's children but skips the fragment itself.
        if let Some(root) = doc.shadow_root(id) {
            connected[root.index()] = true;
        }
    }
    connected
}

/// The attributes that say what an element loads, or that the document as a whole is set by.
const LOADED: [&str; 14] = [
    "charset",
    "content",
    "data",
    "href",
    "http-equiv",
    "marginheight",
    "marginwidth",
    "media",
    "name",
    "poster",
    "rel",
    "src",
    "srcset",
    "type",
];

/// Everything `Loading::new` and the first paint read from the tree beyond styles: equal lists load the same things in
/// the same order.
fn references(doc: &Document) -> Vec<(NodeId, String)> {
    let mut found = Vec::new();
    let root = doc.document_element();
    for id in doc.shadow_including_descendants(NodeId::DOCUMENT) {
        let element = match doc.data(id) {
            NodeData::Element(element) => element,
            NodeData::ProcessingInstruction { target, data } if target == "xml-stylesheet" => {
                found.push((id, data.clone()));
                continue;
            }
            _ => continue,
        };
        // An instruction loads a sheet only before the root.
        let mut says = String::new();
        let mut matters = Some(id) == root || element.attr("autofocus").is_some();
        if let Some(css) = element.attr("style").filter(|css| css.contains(['(', '\\'])) {
            says.push_str(css);
            matters = true;
        }
        if element.name.ns == Namespace::Svg {
            let inline = element.name.local == "svg"
                && doc
                    .parent(id)
                    .and_then(|parent| doc.element(parent))
                    .is_some_and(|parent| parent.name.ns == Namespace::Html);
            if inline {
                says.push_str(&doc.to_html(id));
                says.extend(
                    element
                        .attrs
                        .iter()
                        .map(|attr| format!("\0{}\0{}", attr.name.qualified(), attr.value)),
                );
                matters = true;
            }
        } else if element.name.ns == Namespace::Html
            && matches!(
                &*element.name.local,
                "base" | "embed" | "frame" | "img" | "input" | "link" | "meta" | "object" | "style" | "video"
            )
        {
            for name in LOADED {
                if let Some(value) = element.attr(name) {
                    says.extend(["\0", name, "\0", value]);
                }
            }
            if element.name.local == "style" {
                says.push('\0');
                says.push_str(&doc.text_content(id));
            }
            matters = true;
        }
        if let Some(sheet) = doc.sheet_text(id) {
            says.push_str(&format!("\0{}\0{}\0{}", sheet.base_url, sheet.media, sheet.css));
            matters = true;
        }
        if matters {
            if let Some(host) = doc.shadow_host(id) {
                says.push_str(&format!("\0{}", host.index()));
            }
            found.push((id, says));
        }
    }
    found
}

/// Whether a change in one place can restyle an element elsewhere for a reason no selector shows: a direction found
/// from the text inside, or a slot.
fn reaches_out(doc: &Document) -> bool {
    doc.has_shadow_trees()
        || doc.descendants(NodeId::DOCUMENT).any(|id| {
            doc.is_html_element(id, "bdi") || doc.attr(id, "dir").is_some_and(|dir| dir.eq_ignore_ascii_case("auto"))
        })
}

/// The changed elements that are in the tree, without those inside another one. `None` for the whole document.
fn branches(doc: &Document, changed: &[NodeId], connected: &[bool]) -> Option<Vec<NodeId>> {
    let mut roots = HashSet::new();
    for &id in changed {
        if !connected.get(id.index()).is_some_and(|&connected| connected) {
            continue;
        }
        let element = std::iter::successors(Some(id), |&id| doc.parent(id)).find(|&id| doc.is_element(id));
        roots.insert(element?);
    }
    // The viewport takes values from these two that a branch's boxes do not show.
    if [doc.document_element(), doc.body()]
        .iter()
        .flatten()
        .any(|id| roots.contains(id))
    {
        return None;
    }
    let mut branches: Vec<_> = roots
        .iter()
        .copied()
        .filter(|&id| !doc.ancestors(id).any(|id| roots.contains(&id)))
        .collect();
    branches.sort_unstable();
    Some(branches)
}

/// The base URL the first `base` with an address gives, as the parser finds it.
fn freeze_base(doc: &mut Document) {
    let href = doc
        .descendants(NodeId::DOCUMENT)
        .filter(|&id| doc.is_html_element(id, "base"))
        .find_map(|id| doc.attr(id, "href"));
    let base = href
        .and_then(|href| doc.url().join(href.trim()).ok())
        .filter(|url| !matches!(url.scheme(), "data" | "javascript"));
    let base = base.unwrap_or_else(|| doc.url().clone());
    doc.set_base_url(base);
}

impl<T: TextSystem + Send> Engine<T> {
    /// Whether [`Engine::update`] can show this tree.
    pub fn check_update(&self, doc: &Document) -> Result<(), UpdateError> {
        let limits = self.tree_limits;
        // TreeLimits covers the whole arena, including the document and detached subtrees.
        if doc.len() > limits.max_nodes.max(1) {
            return Err(UpdateError::TooLarge);
        }
        let mut bytes = 0;
        for id in (0..doc.len()).filter_map(|index| doc.node_id(index)) {
            bytes += match doc.data(id) {
                NodeData::Text(text) | NodeData::Comment(text) => text.len(),
                NodeData::ProcessingInstruction { target, data } => target.len() + data.len(),
                NodeData::Element(element) => element
                    .attrs
                    .iter()
                    .map(|attr| {
                        let prefix = attr.name.prefix.as_ref().map_or(0, |p| p.len() + 1);
                        prefix + attr.name.local.len() + attr.value.len()
                    })
                    .sum(),
                _ => 0,
            };
            if bytes > limits.max_text_bytes {
                return Err(UpdateError::TooLarge);
            }
        }
        // Only nodes in the page contribute to its depth.
        let mut depths = vec![0u32; doc.len()];
        for id in doc.shadow_including_descendants(NodeId::DOCUMENT) {
            let around = doc.parent(id).and_then(|parent| match doc.data(parent) {
                NodeData::DocumentFragment => doc.shadow_host(parent),
                _ => Some(parent),
            });
            let depth = around.map_or(0, |around| depths[around.index()]) + u32::from(doc.is_element(id));
            depths[id.index()] = depth;
            if depth as usize > MAX_TREE_DEPTH + 1 {
                return Err(UpdateError::TooDeep);
            }
        }
        Ok(())
    }

    /// Shows `document`, a changed copy of the session's document, in the session. `changed` names every element whose
    /// attributes or children differ and every text node whose text does. For changes to a shadow root's children,
    /// name the root. For the document's own children, use [`NodeId::DOCUMENT`]. New resources come from `resolver`.
    /// Those the session has are not asked for again, except fonts and frame documents.
    pub fn update(
        &mut self,
        session: &mut DocumentSession,
        document: Document,
        changed: &[NodeId],
        resolver: &dyn ResourceResolver,
    ) -> Result<Update, UpdateError> {
        let done = self.update_styles(session, document, changed, resolver)?;
        if session.unlaid.is_none() {
            return Ok(done);
        }
        self.finish_layout(session);
        Ok(Update::Layout)
    }

    /// As [`Engine::update`], and stops before layout where it can. The session then has the
    /// changed document and its styles, which [`Engine::resolved_value`] reads, but the boxes and
    /// the drawing of the page before; [`Engine::finish`] makes the new ones. Do that before any
    /// other use of the session. More changes can be made first.
    pub fn update_styles(
        &mut self,
        session: &mut DocumentSession,
        mut document: Document,
        changed: &[NodeId],
        resolver: &dyn ResourceResolver,
    ) -> Result<Update, UpdateError> {
        self.check_update(&document)?;
        if document.has_shadow_trees() {
            document.refresh_shadow_trees();
        }
        let connected = connected(&document);
        let mut branches = branches(&document, changed, &connected);
        if branches.as_ref().is_some_and(Vec::is_empty) {
            session.document = document;
            return Ok(Update::Unchanged);
        }
        // A web font loads when a style first names it, which only a styled document tells.
        let fonts = session
            .sheets
            .iter()
            .any(|entry| !entry.sheet.font_sources.is_empty() || !entry.sheet.font_faces.is_empty());
        if fonts || references(&session.document) != references(&document) {
            self.rediscover(session, document, &connected, resolver);
            return Ok(Update::Resources);
        }
        let controls = !session.elements.is_empty();
        session.elements.rediscover(&mut document, &connected);
        let target = session.states.target;
        // Which marker is current is known only after layout, and decides styles.
        let marked = session.states.scroll != Default::default();
        keep_states(session, &document, &connected);
        if controls || !session.elements.is_empty() || session.states.target != target || reaches_out(&document) {
            branches = None;
        }
        session.document = document;
        let branches = branches.unwrap_or_default();
        for (index, connected) in connected.iter().enumerate() {
            if !connected && let Some(id) = session.document.node_id(index) {
                session.styles.forget(id);
            }
        }
        session.restyled = 0;
        session.measurements = Default::default();
        if marked {
            on_engine_stack(|| self.update_layout(session, &branches));
            return Ok(Update::Layout);
        }
        let styled = on_engine_stack(|| self.style(session, &branches));
        // Boxes that already wait are not only those of these branches.
        let unlaid = if session.unlaid.is_some() { Vec::new() } else { styled };
        session.unlaid = Some(unlaid);
        Ok(Update::Styles)
    }

    /// Lays out and draws what [`Engine::update_styles`] left. Whether there was anything.
    pub fn finish(&mut self, session: &mut DocumentSession) -> bool {
        let waits = session.unlaid.is_some();
        self.finish_layout(session);
        waits
    }

    /// Loads the changed document again from its tree and what the session holds.
    fn rediscover(
        &mut self,
        session: &mut DocumentSession,
        mut document: Document,
        connected: &[bool],
        resolver: &dyn ResourceResolver,
    ) {
        freeze_base(&mut document);
        let mut elements = std::mem::take(&mut session.elements);
        elements.rediscover(&mut document, connected);
        let mut diagnostics = session.rendered.diagnostics.clone();
        diagnostics.missing.clear();
        diagnostics.missing_dropped = 0;
        let nest = self.page();
        let bytes = document.url().as_str().len() as u64;
        let (mut next, bytes) =
            DocumentSession::open(document, elements, session.host_viewport, diagnostics, bytes, &nest);
        next.states = session.states.clone();
        next.scroll_offsets = std::mem::take(&mut session.scroll_offsets);
        next.scroll_origins = std::mem::take(&mut session.scroll_origins);
        next.page_scroll = session.page_scroll;
        next.scroll_focus = session.scroll_focus;
        next.animation_ms = session.animation_ms;
        next.fade = session.fade;
        let document = std::mem::replace(&mut next.document, Document::new(session.document.url().clone()));
        keep_states(&mut next, &document, connected);
        next.document = document;
        let mut loading = crate::Loading::new(next, &ResolverPolicy, bytes, false, nest, Kept::take(session));
        *session = loop {
            loading.fetch_pending(resolver);
            if let Step::Done(done) = loading.step(self) {
                break *done;
            }
        };
        if session.animation_ms != crate::STILL {
            for frame in &mut session.frames {
                let now = session.animation_ms;
                self.set_animation_time(&mut frame.session, now);
            }
            on_engine_stack(|| self.paint_session(session));
        }
    }
}

/// Drops what the reader did to elements that are gone, and finds the address's target again when there is none.
fn keep_states(session: &mut DocumentSession, doc: &Document, connected: &[bool]) {
    let here = |id: &NodeId| connected.get(id.index()).copied().unwrap_or(false);
    let states = &mut session.states;
    // Which markers are current is found from the start, as a load does.
    states.scroll = Default::default();
    states.hover = states.hover.filter(here);
    states.active = states.active.filter(here);
    states.focus = states.focus.filter(here);
    states.focus_visible &= states.focus.is_some();
    states.target = states
        .target
        .filter(here)
        .or_else(|| states::fragment_target(doc, doc.url().fragment()?));
    session.scroll_offsets.retain(|id, _| here(id));
    session.scroll_focus = session.scroll_focus.filter(here);
    session.fade = session.fade.filter(|fade| here(&fade.node));
}

impl elements::Elements {
    /// Finds the controls again in a changed document. The kit's own widgets that are still there stay as they are,
    /// with the nodes they made, and a form control keeps what the reader gave it.
    pub(crate) fn rediscover(&mut self, doc: &mut Document, connected: &[bool]) {
        let known = std::mem::take(self);
        *self = Self::discover_after(doc, known, |id| connected.get(id.index()).copied().unwrap_or(false));
    }
}
