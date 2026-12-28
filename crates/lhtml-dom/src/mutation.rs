//! The DOM standard's changes to a tree, with the checks it makes first, and further documents in one arena.
//!
//! A further document is a [`NodeData::Document`] node that is the root of its own tree. It shares the arena, so a
//! node keeps its id when it is adopted. Stages after the parser walk from [`NodeId::DOCUMENT`] and never meet one.

use std::fmt;

use url::Url;

use crate::QuirksMode;
use crate::document::Document;
use crate::node::{Attribute, Doctype, NodeData, NodeId, QualName};

/// Why the standard refuses a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    /// `HierarchyRequestError`
    Hierarchy(&'static str),
    /// `NotFoundError`
    NotFound(&'static str),
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Hierarchy(reason) | Self::NotFound(reason)) = self;
        f.write_str(reason)
    }
}

impl std::error::Error for TreeError {}

/// What the arena keeps of a further document.
#[derive(Clone, Debug)]
pub(crate) struct OtherDocument {
    url: Url,
    /// The base URL of the document it is a copy of, contents included.
    base_url: Option<Url>,
    content_type: String,
    quirks_mode: QuirksMode,
}

impl Document {
    // ---- further documents ----

    /// A further document in this arena, empty, at `about:blank` and in no-quirks mode.
    pub fn create_document(&mut self, content_type: impl Into<String>) -> NodeId {
        let id = self.push(NodeData::Document);
        self.others.insert(
            id,
            OtherDocument {
                url: Url::parse("about:blank").expect("a valid URL"),
                base_url: None,
                content_type: content_type.into(),
                quirks_mode: QuirksMode::NoQuirks,
            },
        );
        id
    }

    /// The document a node belongs to, also while it is outside every tree. A document belongs to itself.
    pub fn node_document(&self, id: NodeId) -> NodeId {
        if self.others.contains_key(&id) {
            return id;
        }
        self.owners.get(&id).copied().unwrap_or(NodeId::DOCUMENT)
    }

    fn set_node_document(&mut self, id: NodeId, document: NodeId) {
        if document == NodeId::DOCUMENT {
            self.owners.remove(&id);
        } else {
            self.owners.insert(id, document);
        }
    }

    /// The media type of the document `id` belongs to.
    pub fn content_type_of(&self, id: NodeId) -> &str {
        match self.others.get(&self.node_document(id)) {
            Some(other) => &other.content_type,
            None => self.content_type(),
        }
    }

    pub fn quirks_mode_of(&self, id: NodeId) -> QuirksMode {
        match self.others.get(&self.node_document(id)) {
            Some(other) => other.quirks_mode,
            None => self.quirks_mode(),
        }
    }

    /// The address of the document `id` belongs to.
    pub fn url_of(&self, id: NodeId) -> &Url {
        match self.others.get(&self.node_document(id)) {
            Some(other) => &other.url,
            None => self.url(),
        }
    }

    /// What relative URLs of the document `id` belongs to resolve against.
    pub fn base_url_of(&self, id: NodeId) -> &Url {
        match self.others.get(&self.node_document(id)) {
            Some(other) => other.base_url.as_ref().unwrap_or(&other.url),
            None => self.base_url(),
        }
    }

    /// Whether `id` belongs to an HTML document, where names of HTML elements ignore case.
    pub fn in_html_document(&self, id: NodeId) -> bool {
        self.content_type_of(id) == "text/html"
    }

    // ---- creating nodes for a document ----

    /// Makes a fresh node belong to `document`.
    pub fn create_in(&mut self, document: NodeId, create: impl FnOnce(&mut Self) -> NodeId) -> NodeId {
        let id = create(self);
        self.adopt(id, document);
        id
    }

    /// An element's namespace prefix, which [`QualName`] leaves out: no style or layout depends on it.
    pub fn prefix(&self, id: NodeId) -> Option<&str> {
        self.prefixes.get(&id).map(|prefix| &**prefix)
    }

    pub fn set_prefix(&mut self, id: NodeId, prefix: &str) {
        self.prefixes.insert(id, prefix.into());
    }

    /// A new CDATA section: a text node that writes itself out unescaped and is not joined to others.
    pub fn create_cdata_section(&mut self, text: impl Into<String>) -> NodeId {
        let id = self.create_text(text);
        self.cdata.insert(id);
        id
    }

    pub fn is_cdata_section(&self, id: NodeId) -> bool {
        self.cdata.contains(&id)
    }

    // ---- changing the tree as scripts do ----

    fn is_parent(&self, id: NodeId) -> bool {
        matches!(
            self.data(id),
            NodeData::Document | NodeData::DocumentFragment | NodeData::Element(_)
        )
    }

    /// DOM's "host-including inclusive ancestor": also through a shadow root and a template's contents.
    fn hosts_or_contains(&self, node: NodeId, inside: NodeId) -> bool {
        let leaf = self.first_child(node).is_none()
            && self.shadow_root(node).is_none()
            && self
                .element(node)
                .is_none_or(|element| element.template_contents.is_none());
        if leaf {
            return node == inside;
        }
        let up = |&id: &NodeId| {
            self.parent(id).or_else(|| match self.data(id) {
                NodeData::DocumentFragment => self.shadow_host(id).or_else(|| self.content_hosts.get(&id).copied()),
                _ => None,
            })
        };
        std::iter::successors(Some(inside), up).any(|id| id == node)
    }

    fn check_place(&self, parent: NodeId, node: NodeId, child: Option<NodeId>) -> Result<(), TreeError> {
        if !self.is_parent(parent) {
            return Err(TreeError::Hierarchy("The parent cannot have children"));
        }
        if self.hosts_or_contains(node, parent) {
            return Err(TreeError::Hierarchy("The node contains the parent"));
        }
        if child.is_some_and(|child| self.parent(child) != Some(parent)) {
            return Err(TreeError::NotFound("The reference is not a child of the parent"));
        }
        let document = matches!(self.data(parent), NodeData::Document);
        match self.data(node) {
            NodeData::Document => Err(TreeError::Hierarchy("A document cannot be inserted")),
            NodeData::Text(_) if document => Err(TreeError::Hierarchy("A document cannot hold text")),
            NodeData::Doctype(_) if !document => Err(TreeError::Hierarchy("Only a document holds a doctype")),
            _ => Ok(()),
        }
    }

    /// The order a document keeps: at most one doctype, then at most one element. What `leaves` is on its way out.
    fn check_document(
        &self,
        parent: NodeId,
        node: NodeId,
        child: Option<NodeId>,
        leaves: impl Fn(NodeId) -> bool,
    ) -> Result<(), TreeError> {
        if !matches!(self.data(parent), NodeData::Document) {
            return Ok(());
        }
        let is_doctype = |id: NodeId| matches!(self.data(id), NodeData::Doctype(_));
        let elements = match self.data(node) {
            NodeData::DocumentFragment => {
                if self.children(node).any(|id| self.text(id).is_some()) {
                    return Err(TreeError::Hierarchy("A document cannot hold text"));
                }
                self.children(node).filter(|&id| self.is_element(id)).count()
            }
            NodeData::Element(_) => 1,
            _ => 0,
        };
        let others = |test: &dyn Fn(NodeId) -> bool| self.children(parent).any(|id| !leaves(id) && test(id));
        if elements > 1 || (elements == 1 && others(&|id| self.is_element(id))) {
            return Err(TreeError::Hierarchy("A document holds one element"));
        }
        let from = |id| std::iter::successors(Some(id), |&id| self.next_sibling(id));
        if elements == 1
            && let Some(child) = child
            && from(child).any(|id| !leaves(id) && is_doctype(id))
        {
            return Err(TreeError::Hierarchy("The element would come before the doctype"));
        }
        if is_doctype(node) {
            if others(&is_doctype) {
                return Err(TreeError::Hierarchy("A document holds one doctype"));
            }
            let before = child.map_or(self.last_child(parent), |child| self.prev_sibling(child));
            if std::iter::successors(before, |&id| self.prev_sibling(id)).any(|id| !leaves(id) && self.is_element(id)) {
                return Err(TreeError::Hierarchy("The doctype would come after the element"));
            }
        }
        Ok(())
    }

    /// DOM's "ensure pre-insertion validity".
    pub fn check_insertion(&self, parent: NodeId, node: NodeId, child: Option<NodeId>) -> Result<(), TreeError> {
        self.check_place(parent, node, child)?;
        self.check_document(parent, node, child, |_| false)
    }

    /// DOM's "pre-insert": checks, adopts and inserts `node` before `child`, or a fragment's children in its place.
    pub fn insert_node(&mut self, parent: NodeId, node: NodeId, child: Option<NodeId>) -> Result<(), TreeError> {
        self.check_insertion(parent, node, child)?;
        let reference = if child == Some(node) {
            self.next_sibling(node)
        } else {
            child
        };
        self.place(parent, node, reference);
        Ok(())
    }

    fn place(&mut self, parent: NodeId, node: NodeId, reference: Option<NodeId>) {
        let document = self.node_document(parent);
        if matches!(self.data(node), NodeData::DocumentFragment) {
            while let Some(child) = self.first_child(node) {
                self.adopt(child, document);
                self.insert_before(parent, child, reference);
            }
        } else {
            self.adopt(node, document);
            self.insert_before(parent, node, reference);
        }
    }

    /// DOM's "move": `node` goes to another place in the same tree without leaving it on the way.
    pub fn move_node(&mut self, parent: NodeId, node: NodeId, child: Option<NodeId>) -> Result<(), TreeError> {
        let top = |id: NodeId| {
            let root = |id| self.ancestors(id).last().unwrap_or(id);
            let mut top = root(id);
            // Only from a shadow root: a node taken out of a shadow tree still has its host until the next refresh.
            while matches!(self.data(top), NodeData::DocumentFragment)
                && let Some(host) = self.shadow_host(top)
            {
                top = root(host);
            }
            top
        };
        if self.is_parent(parent) && top(parent) != top(node) {
            return Err(TreeError::Hierarchy("The node is in another tree"));
        }
        self.check_place(parent, node, child)?;
        if matches!(self.data(node), NodeData::Doctype(_) | NodeData::DocumentFragment) {
            return Err(TreeError::Hierarchy("Only elements and text can be moved"));
        }
        self.insert_node(parent, node, child)
    }

    /// DOM's "replace a child".
    pub fn replace_node(&mut self, parent: NodeId, node: NodeId, child: NodeId) -> Result<(), TreeError> {
        self.check_place(parent, node, Some(child))?;
        self.check_document(parent, node, Some(child), |id| id == child)?;
        let mut reference = self.next_sibling(child);
        if reference == Some(node) {
            reference = self.next_sibling(node);
        }
        self.detach(child);
        self.place(parent, node, reference);
        Ok(())
    }

    /// DOM's "replace all" after its check: `node` or nothing becomes the parent's only content. What a document
    /// holds does not count against `node`, as it leaves first (whatwg/dom issue 1045).
    pub fn replace_children(&mut self, parent: NodeId, node: Option<NodeId>) -> Result<(), TreeError> {
        if let Some(node) = node {
            self.check_place(parent, node, None)?;
            self.check_document(parent, node, None, |_| true)?;
        }
        while let Some(child) = self.first_child(parent) {
            self.detach(child);
        }
        if let Some(node) = node {
            self.place(parent, node, None);
        }
        Ok(())
    }

    /// DOM's "adopt": takes the node out of its tree and makes it, and all it holds, belong to `document`.
    pub fn adopt(&mut self, node: NodeId, document: NodeId) {
        self.detach(node);
        if self.node_document(node) == document || matches!(self.data(node), NodeData::Document) {
            return;
        }
        let mut roots = vec![node];
        while let Some(root) = roots.pop() {
            let inside: Vec<_> = std::iter::once(root).chain(self.descendants(root)).collect();
            for id in inside {
                self.set_node_document(id, document);
                roots.extend(self.shadow_root(id));
                roots.extend(self.element(id).and_then(|element| element.template_contents));
            }
        }
    }

    /// The nodes of a subtree, a template's contents included, and the bytes of their names, values and text.
    pub fn subtree_size(&self, id: NodeId) -> (usize, usize) {
        let (mut nodes, mut bytes) = (0, 0);
        let mut roots = vec![id];
        while let Some(root) = roots.pop() {
            for id in std::iter::once(root).chain(self.descendants(root)) {
                nodes += 1;
                bytes += match self.data(id) {
                    NodeData::Text(text) | NodeData::Comment(text) => text.len(),
                    NodeData::ProcessingInstruction { target, data } => target.len() + data.len(),
                    NodeData::Element(element) => {
                        roots.extend(element.template_contents);
                        let attrs = element.attrs.iter();
                        attrs.map(|attr| 64 + attr.name.local.len() + attr.value.len()).sum()
                    }
                    _ => 0,
                };
            }
        }
        (nodes, bytes)
    }

    /// DOM's "clone a node": a copy outside every tree that belongs to `document`. A document's copy is a further
    /// document and its nodes belong to that.
    pub fn clone_node(&mut self, id: NodeId, deep: bool, document: NodeId) -> NodeId {
        self.copy(None, id, deep, document)
    }

    /// A copy of another arena's subtree, outside every tree, that belongs to `document`.
    pub fn import_node(&mut self, from: &Document, id: NodeId, document: NodeId) -> NodeId {
        self.copy(Some(from), id, true, document)
    }

    fn copy(&mut self, from: Option<&Document>, id: NodeId, deep: bool, mut document: NodeId) -> NodeId {
        let mut copied = None;
        let mut waiting = vec![(id, None)];
        while let Some((id, parent)) = waiting.pop() {
            let source = from.unwrap_or(self);
            let data = source.data(id).clone();
            let prefix = source.prefix(id).map(str::to_owned);
            let cdata = source.is_cdata_section(id);
            let children: Vec<_> = if deep {
                source.children(id).collect()
            } else {
                Vec::new()
            };
            let mut contents = None;
            let copy = match data {
                NodeData::Document => {
                    let (url, content_type) = (source.url_of(id).clone(), source.content_type_of(id).to_owned());
                    let quirks_mode = source.quirks_mode_of(id);
                    let base_url = deep.then(|| source.base_url_of(id).clone());
                    document = self.create_document(content_type);
                    let other = self.others.get_mut(&document).expect("made above");
                    (other.url, other.base_url, other.quirks_mode) = (url, base_url, quirks_mode);
                    document
                }
                NodeData::Element(element) => {
                    contents = element.template_contents.filter(|_| deep);
                    let copy = self.create_element(element.name, element.attrs);
                    if let Some(prefix) = prefix {
                        self.set_prefix(copy, &prefix);
                    }
                    copy
                }
                data => self.push(data),
            };
            if cdata {
                self.cdata.insert(copy);
            }
            if copy != document {
                self.adopt(copy, document);
            }
            if let Some(parent) = parent {
                self.append_child(parent, copy);
            }
            copied.get_or_insert(copy);
            waiting.extend(children.into_iter().rev().map(|child| (child, Some(copy))));
            if let Some(contents) = contents {
                let into = self.element(copy).and_then(|element| element.template_contents);
                let source = from.unwrap_or(self);
                let children: Vec<_> = source.children(contents).collect();
                waiting.extend(children.into_iter().rev().map(|child| (child, into)));
            }
        }
        copied.expect("the first node is always copied")
    }

    /// DOM's "normalize": joins neighbouring text nodes inside `id` and removes empty ones.
    pub fn normalize(&mut self, id: NodeId) {
        let texts: Vec<_> = self
            .descendants(id)
            .filter(|&id| self.text(id).is_some() && !self.is_cdata_section(id))
            .collect();
        let mut joined: Option<(NodeId, String)> = None;
        for text in texts {
            let data = self.text(text).unwrap_or_default().to_owned();
            if let Some((first, all)) = &mut joined
                && self.prev_sibling(text) == Some(*first)
            {
                all.push_str(&data);
                self.detach(text);
                continue;
            }
            if let Some((first, all)) = joined.take() {
                self.set_text(first, all);
            }
            if data.is_empty() {
                self.detach(text);
            } else {
                joined = Some((text, data));
            }
        }
        if let Some((first, all)) = joined {
            self.set_text(first, all);
        }
    }

    /// DOM's "equals": the same kinds, names, attributes in any order, text and children.
    pub fn is_equal_node(&self, left: NodeId, right: NodeId) -> bool {
        let mut pairs = vec![(left, right)];
        while let Some((left, right)) = pairs.pop() {
            let same = match (self.data(left), self.data(right)) {
                (NodeData::Element(a), NodeData::Element(b)) => {
                    let same = |a: &Attribute, b: &Attribute| {
                        a.name.ns == b.name.ns && a.name.local == b.name.local && a.value == b.value
                    };
                    a.name == b.name
                        && self.prefix(left) == self.prefix(right)
                        && a.attrs.len() == b.attrs.len()
                        && a.attrs.iter().all(|a| b.attrs.iter().any(|b| same(a, b)))
                }
                (a, b) => a == b && self.is_cdata_section(left) == self.is_cdata_section(right),
            };
            if !same {
                return false;
            }
            let (mut a, mut b) = (self.children(left), self.children(right));
            loop {
                match (a.next(), b.next()) {
                    (Some(a), Some(b)) => pairs.push((a, b)),
                    (None, None) => break,
                    _ => return false,
                }
            }
        }
        true
    }

    /// The document of `document.implementation.createHTMLDocument`.
    pub fn create_html_document(&mut self, title: Option<&str>) -> NodeId {
        let document = self.create_document("text/html");
        let doctype = self.create_doctype(Doctype {
            name: "html".into(),
            public_id: String::new(),
            system_id: String::new(),
        });
        self.adopt(doctype, document);
        self.append_child(document, doctype);
        let html = self.create_element(QualName::html("html"), Vec::new());
        let head = self.create_element(QualName::html("head"), Vec::new());
        self.append_child(html, head);
        if let Some(title) = title {
            let node = self.create_element(QualName::html("title"), Vec::new());
            let text = self.create_text(title);
            self.append_child(node, text);
            self.append_child(head, node);
        }
        let body = self.create_element(QualName::html("body"), Vec::new());
        self.append_child(html, body);
        self.adopt(html, document);
        self.append_child(document, html);
        document
    }
}
