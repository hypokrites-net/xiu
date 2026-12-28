//! The arena, its mutations and its traversal.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use url::Url;

use crate::QuirksMode;
use crate::mutation::OtherDocument;
use crate::node::{Attribute, Doctype, Element, Namespace, Node, NodeData, NodeId, QualName};

/// Parser arena limits. The document node occupies the first slot.
#[derive(Clone, Copy, Debug)]
pub struct TreeLimits {
    /// All arena nodes, including the document (the minimum effective limit is one).
    pub max_nodes: usize,
    /// UTF-8 bytes in text, comments, processing instruction targets and data,
    /// attribute qualified names and attribute values.
    pub max_text_bytes: usize,
}

impl Default for TreeLimits {
    fn default() -> Self {
        Self {
            max_nodes: 262_144,
            max_text_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Settings retained for subsequent HTML fragment parsing and checked export.
#[derive(Clone, Copy, Debug, Default)]
pub struct TreeBuilderOptions {
    /// An iframe srcdoc document is never in quirks mode.
    pub iframe_srcdoc: bool,
    pub limits: TreeLimits,
}

#[derive(Clone, Debug, Default)]
struct ShadowTrees {
    roots: HashMap<NodeId, NodeId>,
    hosts: HashMap<NodeId, NodeId>,
    assigned: HashMap<NodeId, NodeId>,
    first: HashMap<NodeId, NodeId>,
    next: HashMap<NodeId, NodeId>,
}

fn can_host_shadow_tree(element: &Element) -> bool {
    const HOSTS: &[&str] = &[
        "article",
        "aside",
        "blockquote",
        "body",
        "div",
        "footer",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "header",
        "main",
        "nav",
        "p",
        "section",
        "span",
    ];
    /// The names with a hyphen that HTML's "valid custom element name" leaves out.
    const RESERVED: &[&str] = &[
        "annotation-xml",
        "color-profile",
        "font-face",
        "font-face-src",
        "font-face-uri",
        "font-face-format",
        "font-face-name",
        "missing-glyph",
    ];
    let name = element.name.local.as_str();
    element.name.ns == Namespace::Html && (HOSTS.contains(&name) || (name.contains('-') && !RESERVED.contains(&name)))
}

/// One document: every node in an arena, the document node first, with what the parser
/// learned about the document as a whole.
#[derive(Clone, Debug)]
pub struct Document {
    nodes: Vec<Node>,
    url: Url,
    base_url: Option<Url>,
    quirks_mode: QuirksMode,
    tree_builder_options: TreeBuilderOptions,
    content_type: String,
    encoding: String,
    /// The `details` elements a session opened or closed (HTML 4.11.1): presentation state
    /// kept beside the tree, so the `open` attribute and the tree stay as parsed.
    open_states: std::collections::BTreeMap<NodeId, bool>,
    shadow: ShadowTrees,
    /// The further documents in the arena, by their document nodes.
    pub(crate) others: HashMap<NodeId, OtherDocument>,
    /// The document of each node that belongs to one of them.
    pub(crate) owners: HashMap<NodeId, NodeId>,
    /// The text nodes that are CDATA sections.
    pub(crate) cdata: HashSet<NodeId>,
    pub(crate) prefixes: HashMap<NodeId, Box<str>>,
    /// The `template` each contents fragment is of.
    pub(crate) content_hosts: HashMap<NodeId, NodeId>,
    sheet_texts: HashMap<NodeId, SheetText>,
}

/// A style sheet that a host changed, as text. It counts instead of the one its element holds or names, while
/// the tree stays as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetText {
    pub css: Arc<str>,
    /// What the sheet's relative addresses are resolved against.
    pub base_url: Url,
    /// Its media queries, instead of the element's `media`.
    pub media: String,
}

impl Document {
    /// An empty document at `url`: the document node alone, in no-quirks mode, typed
    /// `text/html` and encoded as UTF-8 until the parser says otherwise.
    pub fn new(url: Url) -> Document {
        Document {
            nodes: vec![Node::new(NodeData::Document)],
            url,
            base_url: None,
            quirks_mode: QuirksMode::NoQuirks,
            tree_builder_options: TreeBuilderOptions::default(),
            content_type: "text/html".to_string(),
            encoding: "UTF-8".to_string(),
            open_states: std::collections::BTreeMap::new(),
            shadow: ShadowTrees::default(),
            others: HashMap::new(),
            owners: HashMap::new(),
            cdata: HashSet::new(),
            prefixes: HashMap::new(),
            content_hosts: HashMap::new(),
            sheet_texts: HashMap::new(),
        }
    }

    // ---- the document as a whole ----

    /// The document's address.
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// The URL relative references resolve against: the frozen base URL of the first
    /// `<base href>`, or the document's own URL.
    pub fn base_url(&self) -> &Url {
        self.base_url.as_ref().unwrap_or(&self.url)
    }

    /// Sets the frozen base URL (the parser's `<base href>`, the first one only).
    pub fn set_base_url(&mut self, base: Url) {
        self.base_url = Some(base);
    }

    pub fn tree_builder_options(&self) -> TreeBuilderOptions {
        self.tree_builder_options
    }

    pub fn set_tree_builder_options(&mut self, options: TreeBuilderOptions) {
        self.tree_builder_options = options;
    }

    pub fn quirks_mode(&self) -> QuirksMode {
        self.quirks_mode
    }

    pub fn set_quirks_mode(&mut self, mode: QuirksMode) {
        self.quirks_mode = mode;
    }

    /// The document's media type, without parameters.
    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    pub fn set_content_type(&mut self, content_type: impl Into<String>) {
        self.content_type = content_type.into();
    }

    /// The name of the encoding the document's bytes were decoded with (`UTF-8`,
    /// `windows-1252`, ...).
    pub fn encoding(&self) -> &str {
        &self.encoding
    }

    pub fn set_encoding(&mut self, encoding: impl Into<String>) {
        self.encoding = encoding.into();
    }

    /// How many nodes the arena holds, detached ones included.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether the arena holds the document node alone.
    pub fn is_empty(&self) -> bool {
        self.nodes.len() == 1
    }

    pub fn node_id(&self, index: usize) -> Option<NodeId> {
        (index < self.nodes.len()).then(|| NodeId::from_index(index))
    }

    // ---- reading nodes ----

    /// The node with this id. Ids come from this document, so a foreign id is a bug and
    /// panics.
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.index()]
    }

    pub fn data(&self, id: NodeId) -> &NodeData {
        &self.nodes[id.index()].data
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id.index()].parent
    }

    pub fn first_child(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id.index()].first_child
    }

    pub fn last_child(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id.index()].last_child
    }

    pub fn next_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id.index()].next_sibling
    }

    pub fn prev_sibling(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id.index()].prev_sibling
    }

    /// The element at `id`, if the node is one.
    pub fn element(&self, id: NodeId) -> Option<&Element> {
        match &self.nodes[id.index()].data {
            NodeData::Element(element) => Some(element),
            _ => None,
        }
    }

    /// The element at `id` to change in place (its attributes), if the node is one.
    pub fn element_mut(&mut self, id: NodeId) -> Option<&mut Element> {
        match &mut self.nodes[id.index()].data {
            NodeData::Element(element) => Some(element),
            _ => None,
        }
    }

    /// The text of a text node.
    pub fn text(&self, id: NodeId) -> Option<&str> {
        match &self.nodes[id.index()].data {
            NodeData::Text(text) => Some(text),
            _ => None,
        }
    }

    /// Replaces the data of a text node, a comment or a processing instruction. The node keeps its ID.
    pub fn set_text(&mut self, id: NodeId, value: String) {
        if let NodeData::Text(s) | NodeData::Comment(s) | NodeData::ProcessingInstruction { data: s, .. } =
            &mut self.nodes[id.index()].data
        {
            *s = value;
        }
    }

    /// The changed style sheet of an element; see [`Document::set_sheet_text`].
    pub fn sheet_text(&self, id: NodeId) -> Option<&SheetText> {
        self.sheet_texts.get(&id)
    }

    /// Puts a changed style sheet in place of the one that a `style` or `link` element has, or with `None` the
    /// element's own again.
    pub fn set_sheet_text(&mut self, id: NodeId, sheet: Option<SheetText>) {
        match sheet {
            Some(sheet) => self.sheet_texts.insert(id, sheet),
            None => self.sheet_texts.remove(&id),
        };
    }

    pub fn is_element(&self, id: NodeId) -> bool {
        matches!(self.nodes[id.index()].data, NodeData::Element(_))
    }

    /// Whether the node is the HTML element with this local name.
    pub fn is_html_element(&self, id: NodeId, local: &str) -> bool {
        self.element(id).is_some_and(|e| e.is_html(local))
    }

    /// An element's local name.
    pub fn local_name(&self, id: NodeId) -> Option<&str> {
        self.element(id).map(|e| e.name.local.as_str())
    }

    /// The value of an element's attribute in no namespace.
    pub fn attr(&self, id: NodeId, local: &str) -> Option<&str> {
        self.element(id).and_then(|e| e.attr(local))
    }

    /// Whether a `details` or `dialog` element is open: the session's state for a `details`
    /// when it has one ([`Document::set_open_state`]), else the `open` attribute.
    pub fn is_open(&self, id: NodeId) -> bool {
        let Some(element) = self.element(id) else { return false };
        if element.is_html("details") {
            return self
                .open_states
                .get(&id)
                .copied()
                .unwrap_or(element.attr("open").is_some());
        }
        element.is_html("dialog") && element.attr("open").is_some()
    }

    /// Opens or closes a `details` element for this session without touching its `open`
    /// attribute. Other nodes are ignored.
    pub fn set_open_state(&mut self, id: NodeId, open: bool) {
        if self.is_html_element(id, "details") {
            self.open_states.insert(id, open);
        }
    }

    /// The summary of a `details` element (HTML 4.11.1): its first `summary` element child.
    pub fn details_summary(&self, id: NodeId) -> Option<NodeId> {
        if !self.is_html_element(id, "details") {
            return None;
        }
        self.children(id).find(|&c| self.is_html_element(c, "summary"))
    }

    /// The document node's first element child (`html` for HTML documents).
    pub fn document_element(&self) -> Option<NodeId> {
        self.children(NodeId::DOCUMENT).find(|&c| self.is_element(c))
    }

    /// The document element if it is an HTML `html` element (HTML's "the html element").
    fn html_root(&self) -> Option<NodeId> {
        self.document_element().filter(|&id| self.is_html_element(id, "html"))
    }

    /// The `head` element: the `html` element's first child that is an HTML `head`.
    pub fn head(&self) -> Option<NodeId> {
        let html = self.html_root()?;
        self.children(html).find(|&c| self.is_html_element(c, "head"))
    }

    /// The body element: the `html` element's first child that is an HTML `body` or
    /// `frameset` (HTML's "the body element").
    pub fn body(&self) -> Option<NodeId> {
        let html = self.html_root()?;
        self.children(html)
            .find(|&c| self.is_html_element(c, "body") || self.is_html_element(c, "frameset"))
    }

    /// The text of every text node in the subtree, in tree order (the DOM's
    /// `textContent` of an element).
    pub fn text_content(&self, id: NodeId) -> String {
        let mut out = String::new();
        if let NodeData::Text(text) = &self.nodes[id.index()].data {
            out.push_str(text);
        }
        for d in self.descendants(id) {
            if let NodeData::Text(text) = &self.nodes[d.index()].data {
                out.push_str(text);
            }
        }
        out
    }

    // ---- traversal ----

    /// A node's children, first to last.
    pub fn children(&self, id: NodeId) -> Children<'_> {
        Children {
            doc: self,
            next: self.nodes[id.index()].first_child,
        }
    }

    /// A node's descendants in tree order (pre-order), the node itself left out.
    pub fn descendants(&self, id: NodeId) -> Descendants<'_> {
        Descendants {
            doc: self,
            root: id,
            next: self.nodes[id.index()].first_child,
        }
    }

    /// Activate declarative roots once, after HTML parsing. Keep the fragment and
    /// light children separate so ordinary DOM traversal never crosses a root.
    pub fn attach_declarative_roots(&mut self) {
        if self.content_type() != "text/html" || !self.shadow.roots.is_empty() {
            return;
        }
        let mut roots = HashMap::new();
        let mut pending = vec![NodeId::DOCUMENT];
        let mut templates = Vec::new();
        while let Some(root) = pending.pop() {
            for node in self.descendants(root) {
                if let Some(contents) = self.element(node).and_then(|e| e.template_contents)
                    && self
                        .attr(node, "shadowrootmode")
                        .is_some_and(|mode| mode.eq_ignore_ascii_case("open") || mode.eq_ignore_ascii_case("closed"))
                    && let Some(parent) = self.parent(node)
                    && self.element(parent).is_some_and(can_host_shadow_tree)
                    && let std::collections::hash_map::Entry::Vacant(entry) = roots.entry(parent)
                {
                    entry.insert(contents);
                    templates.push(node);
                    pending.push(contents);
                }
            }
        }
        for template in templates {
            let (before, after) = (self.prev_sibling(template), self.next_sibling(template));
            self.detach(template);
            // The parser put the template in the host, where it kept apart what is one text.
            if let (Some(before), Some(after)) = (before, after)
                && let (Some(start), Some(end)) = (self.text(before), self.text(after))
            {
                let joined = [start, end].concat();
                self.set_text(before, joined);
                self.detach(after);
            }
            // The contents are the shadow root's now.
            if let Some(contents) = self.element_mut(template).and_then(|e| e.template_contents.take()) {
                self.content_hosts.remove(&contents);
            }
        }
        self.shadow.roots = roots;
        self.refresh_shadow_trees();
    }

    /// Whether any element has a shadow tree.
    pub fn has_shadow_trees(&self) -> bool {
        !self.shadow.roots.is_empty()
    }

    /// Finds again what each shadow tree holds and which slot each light child goes in. The slots do not follow a
    /// change of the tree by themselves.
    pub fn refresh_shadow_trees(&mut self) {
        let mut trees = ShadowTrees {
            roots: std::mem::take(&mut self.shadow.roots),
            ..ShadowTrees::default()
        };
        for (&host, &root) in &trees.roots {
            trees.hosts.insert(root, host);
            let mut slots = HashMap::new();
            for node in self.descendants(root) {
                trees.hosts.insert(node, host);
                if self.is_html_element(node, "slot") {
                    slots.entry(self.attr(node, "name").unwrap_or("")).or_insert(node);
                }
            }
            let mut last = HashMap::new();
            for child in self.children(host) {
                if !self.is_element(child) && self.text(child).is_none() {
                    continue;
                }
                if let Some(&slot) = slots.get(self.attr(child, "slot").unwrap_or("")) {
                    trees.assigned.insert(child, slot);
                    if let Some(prev) = last.insert(slot, child) {
                        trees.next.insert(prev, child);
                    } else {
                        trees.first.insert(slot, child);
                    }
                }
            }
        }
        self.shadow = trees;
    }

    /// The host whose shadow tree contains this node, if any.
    pub fn shadow_host(&self, node: NodeId) -> Option<NodeId> {
        self.shadow.hosts.get(&node).copied()
    }

    pub fn shadow_root(&self, host: NodeId) -> Option<NodeId> {
        self.shadow.roots.get(&host).copied()
    }

    /// Visit each shadow tree before the corresponding light children, including
    /// unassigned children and fallback content for style and resource discovery.
    pub fn shadow_including_descendants(&self, root: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let mut current = self.descendants(root);
        let mut stack = Vec::new();
        let mut next_root = self.shadow_root(root);
        std::iter::from_fn(move || {
            loop {
                if let Some(fragment) = next_root.take() {
                    stack.push(current.clone());
                    current = self.descendants(fragment);
                }
                if let Some(node) = current.next() {
                    next_root = self.shadow_root(node);
                    return Some(node);
                }
                current = stack.pop()?;
            }
        })
    }

    pub fn inheritance_parent(&self, node: NodeId) -> Option<NodeId> {
        if let Some(&slot) = self.shadow.assigned.get(&node) {
            return Some(slot);
        }
        let parent = self.parent(node)?;
        Some(if self.is_element(parent) {
            parent
        } else {
            self.shadow_host(parent).unwrap_or(parent)
        })
    }

    pub fn composed_first_child(&self, node: NodeId) -> Option<NodeId> {
        self.shadow
            .first
            .get(&node)
            .copied()
            .or_else(|| self.first_child(self.shadow_root(node).unwrap_or(node)))
    }

    pub fn composed_next_sibling(&self, node: NodeId) -> Option<NodeId> {
        if self.shadow.assigned.contains_key(&node) {
            self.shadow.next.get(&node).copied()
        } else {
            self.next_sibling(node)
        }
    }

    /// A node's ancestors, its parent first.
    pub fn ancestors(&self, id: NodeId) -> Ancestors<'_> {
        Ancestors {
            doc: self,
            next: self.nodes[id.index()].parent,
        }
    }

    /// Whether `ancestor` is `node` or one of its ancestors.
    pub fn is_inclusive_ancestor(&self, ancestor: NodeId, node: NodeId) -> bool {
        ancestor == node || self.ancestors(node).any(|a| a == ancestor)
    }

    // ---- creating nodes (each starts detached) ----

    pub(crate) fn push(&mut self, data: NodeData) -> NodeId {
        let id = NodeId::from_index(self.nodes.len());
        self.nodes.push(Node::new(data));
        id
    }

    /// A new element. An HTML `template` is given the document fragment its contents go
    /// in.
    pub fn create_element(&mut self, name: QualName, attrs: Vec<Attribute>) -> NodeId {
        let template_contents = if name.ns == Namespace::Html && name.local == "template" {
            Some(self.create_fragment())
        } else {
            None
        };
        let id = self.push(NodeData::Element(Element {
            name,
            attrs,
            template_contents,
        }));
        if let Some(contents) = template_contents {
            self.content_hosts.insert(contents, id);
        }
        id
    }

    pub fn create_text(&mut self, text: impl Into<String>) -> NodeId {
        self.push(NodeData::Text(text.into()))
    }

    pub fn create_comment(&mut self, text: impl Into<String>) -> NodeId {
        self.push(NodeData::Comment(text.into()))
    }

    pub fn create_processing_instruction(&mut self, target: String, data: String) -> NodeId {
        self.push(NodeData::ProcessingInstruction { target, data })
    }

    pub fn create_doctype(&mut self, doctype: Doctype) -> NodeId {
        self.push(NodeData::Doctype(doctype))
    }

    /// A new document fragment: the root of a detached tree.
    pub fn create_fragment(&mut self) -> NodeId {
        self.push(NodeData::DocumentFragment)
    }

    // ---- changing the tree ----

    /// Appends `child` as `parent`'s last child, detaching it from where it was first.
    /// Returns false, changing nothing, when `child` is `parent` or one of its ancestors.
    pub fn append_child(&mut self, parent: NodeId, child: NodeId) -> bool {
        self.insert_before(parent, child, None)
    }

    /// Inserts `child` into `parent` before `reference` (at the end when `reference` is
    /// `None` or not one of `parent`'s children), detaching it from where it was first.
    /// Returns false, changing nothing, when the insertion would make a cycle.
    pub fn insert_before(&mut self, parent: NodeId, child: NodeId, reference: Option<NodeId>) -> bool {
        // A leaf cannot be an ancestor. Fresh nodes take this path even when
        // their parent is deep in the tree.
        if child == NodeId::DOCUMENT
            || child == parent
            || (self.nodes[child.index()].first_child.is_some() && self.is_inclusive_ancestor(child, parent))
        {
            return false;
        }
        // Before itself is before what follows it.
        let reference = if reference == Some(child) {
            self.next_sibling(child)
        } else {
            reference
        };
        let reference = reference.filter(|&r| self.nodes[r.index()].parent == Some(parent));
        self.detach(child);
        let (prev, next) = match reference {
            Some(r) => (self.nodes[r.index()].prev_sibling, Some(r)),
            None => (self.nodes[parent.index()].last_child, None),
        };
        {
            let node = &mut self.nodes[child.index()];
            node.parent = Some(parent);
            node.prev_sibling = prev;
            node.next_sibling = next;
        }
        match prev {
            Some(p) => self.nodes[p.index()].next_sibling = Some(child),
            None => self.nodes[parent.index()].first_child = Some(child),
        }
        match next {
            Some(n) => self.nodes[n.index()].prev_sibling = Some(child),
            None => self.nodes[parent.index()].last_child = Some(child),
        }
        true
    }

    /// Takes a node (and its subtree) out of the tree. It keeps its id and can be inserted
    /// again.
    pub fn detach(&mut self, id: NodeId) {
        let (parent, prev, next) = {
            let node = &self.nodes[id.index()];
            (node.parent, node.prev_sibling, node.next_sibling)
        };
        let Some(parent) = parent else {
            return;
        };
        match prev {
            Some(p) => self.nodes[p.index()].next_sibling = next,
            None => self.nodes[parent.index()].first_child = next,
        }
        match next {
            Some(n) => self.nodes[n.index()].prev_sibling = prev,
            None => self.nodes[parent.index()].last_child = prev,
        }
        let node = &mut self.nodes[id.index()];
        node.parent = None;
        node.prev_sibling = None;
        node.next_sibling = None;
    }

    /// Moves every child of `from` to the end of `to`'s children, in order (the tree
    /// builder's adoption agency and `template` handling).
    pub fn move_children(&mut self, from: NodeId, to: NodeId) {
        if from == to {
            return;
        }
        while let Some(child) = self.nodes[from.index()].first_child {
            if !self.append_child(to, child) {
                // `to` is inside `from`: leave the rest where it is rather than make a cycle
                break;
            }
        }
    }

    /// Appends text to `parent`, joining it to the last child when that is a text node
    /// (the tree builder's "insert a character").
    pub fn append_text(&mut self, parent: NodeId, text: &str) {
        if let Some(last) = self.nodes[parent.index()].last_child
            && !self.is_cdata_section(last)
            && let NodeData::Text(existing) = &mut self.nodes[last.index()].data
        {
            existing.push_str(text);
            return;
        }
        let node = self.create_text(text);
        self.append_child(parent, node);
    }

    /// Inserts text into `parent` before `reference`, joining it to the text node just
    /// before that position if there is one (foster parenting's "insert a character").
    pub fn insert_text_before(&mut self, parent: NodeId, text: &str, reference: Option<NodeId>) {
        let Some(reference) = reference.filter(|&r| self.nodes[r.index()].parent == Some(parent)) else {
            self.append_text(parent, text);
            return;
        };
        if let Some(prev) = self.nodes[reference.index()].prev_sibling
            && !self.is_cdata_section(prev)
            && let NodeData::Text(existing) = &mut self.nodes[prev.index()].data
        {
            existing.push_str(text);
            return;
        }
        let node = self.create_text(text);
        self.insert_before(parent, node, Some(reference));
    }

    /// Gives an element each attribute it does not already have (a second `<html>` or
    /// `<body>` start tag in the body).
    pub fn add_missing_attributes(&mut self, id: NodeId, mut attrs: Vec<Attribute>) {
        if let Some(element) = self.element_mut(id) {
            element.retain_missing_attributes(&mut attrs);
            element.attrs.extend(attrs);
        }
    }

    /// Sets an attribute in no namespace, replacing its value if the element has it.
    pub fn set_attribute(&mut self, id: NodeId, local: &str, value: impl Into<String>) {
        if let Some(element) = self.element_mut(id) {
            let value = value.into();
            match element
                .attrs
                .iter_mut()
                .find(|a| a.name.ns.is_none() && a.name.local == local)
            {
                Some(attr) => attr.value = value,
                None => element.attrs.push(Attribute::new(local, value)),
            }
        }
    }
}

/// A node's children; see [`Document::children`].
#[derive(Clone, Debug)]
pub struct Children<'a> {
    doc: &'a Document,
    next: Option<NodeId>,
}

impl Iterator for Children<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        let id = self.next?;
        self.next = self.doc.nodes[id.index()].next_sibling;
        Some(id)
    }
}

/// A node's descendants in tree order; see [`Document::descendants`].
#[derive(Clone, Debug)]
pub struct Descendants<'a> {
    doc: &'a Document,
    root: NodeId,
    next: Option<NodeId>,
}

impl Iterator for Descendants<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        let id = self.next?;
        let nodes = &self.doc.nodes;
        self.next = match nodes[id.index()].first_child {
            Some(child) => Some(child),
            None => {
                let mut current = id;
                loop {
                    if current == self.root {
                        break None;
                    }
                    if let Some(sibling) = nodes[current.index()].next_sibling {
                        break Some(sibling);
                    }
                    match nodes[current.index()].parent {
                        Some(parent) => current = parent,
                        None => break None,
                    }
                }
            }
        };
        Some(id)
    }
}

/// A node's ancestors; see [`Document::ancestors`].
#[derive(Clone, Debug)]
pub struct Ancestors<'a> {
    doc: &'a Document,
    next: Option<NodeId>,
}

impl Iterator for Ancestors<'_> {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        let id = self.next?;
        self.next = self.doc.nodes[id.index()].parent;
        Some(id)
    }
}
