//! The kinds of node and their names.

/// The address of a node in its document's arena.
///
/// Ids are never reused: a node detached from the tree keeps its id (and its subtree) until
/// the document is dropped, so an id held by a later stage never points at another node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

impl NodeId {
    /// The document node: always the first node of a [`crate::Document`].
    pub const DOCUMENT: NodeId = NodeId(0);

    /// The id's position in the arena (ids are dense, in creation order).
    pub fn index(self) -> usize {
        self.0 as usize
    }

    pub(crate) fn from_index(index: usize) -> NodeId {
        // a document of more than four billion nodes runs out of memory long before this
        NodeId(u32::try_from(index).expect("a document holds at most u32::MAX nodes"))
    }
}

/// Expanded names use the namespace URI. XML can also introduce arbitrary
/// namespaces, shared by all names in the declaration's scope.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Namespace {
    None,
    Other(std::sync::Arc<str>),
    Html,
    Svg,
    MathMl,
    XLink,
    Xml,
    Xmlns,
}

impl Namespace {
    /// The namespace's URL, as the Infra standard names it.
    pub fn url(&self) -> &str {
        match self {
            Namespace::None => "",
            Namespace::Other(uri) => uri,
            Namespace::Html => "http://www.w3.org/1999/xhtml",
            Namespace::Svg => "http://www.w3.org/2000/svg",
            Namespace::MathMl => "http://www.w3.org/1998/Math/MathML",
            Namespace::XLink => "http://www.w3.org/1999/xlink",
            Namespace::Xml => "http://www.w3.org/XML/1998/namespace",
            Namespace::Xmlns => "http://www.w3.org/2000/xmlns/",
        }
    }

    /// A built-in namespace, including the empty default namespace.
    pub fn from_url(url: &str) -> Option<Namespace> {
        [
            Namespace::None,
            Namespace::Html,
            Namespace::Svg,
            Namespace::MathMl,
            Namespace::XLink,
            Namespace::Xml,
            Namespace::Xmlns,
        ]
        .into_iter()
        .find(|ns| ns.url() == url)
    }
}

/// An element's name: its namespace and its local name.
///
/// The HTML tokenizer folds ASCII case. XML preserves the original local name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QualName {
    pub ns: Namespace,
    pub local: String,
}

impl QualName {
    pub fn new(ns: Namespace, local: impl Into<String>) -> QualName {
        QualName {
            ns,
            local: local.into(),
        }
    }

    /// An element in the HTML namespace.
    pub fn html(local: impl Into<String>) -> QualName {
        QualName::new(Namespace::Html, local)
    }
}

/// An attribute's local name, optional namespace and lexical prefix.
/// For example, `xml:lang` has namespace `Xml`, prefix `xml` and local name `lang`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AttrName {
    pub ns: Option<Namespace>,
    pub prefix: Option<String>,
    pub local: String,
}

impl AttrName {
    /// An attribute in no namespace: every attribute an HTML element's start tag gives it.
    pub fn local(local: impl Into<String>) -> AttrName {
        AttrName {
            ns: None,
            prefix: None,
            local: local.into(),
        }
    }

    /// The name as written: `prefix:local`, or the local name alone.
    pub fn qualified(&self) -> String {
        match &self.prefix {
            Some(prefix) => format!("{prefix}:{}", self.local),
            None => self.local.clone(),
        }
    }
}

/// One attribute of an element.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Attribute {
    pub name: AttrName,
    pub value: String,
}

impl Attribute {
    /// An attribute in no namespace.
    pub fn new(local: impl Into<String>, value: impl Into<String>) -> Attribute {
        Attribute {
            name: AttrName::local(local),
            value: value.into(),
        }
    }
}

/// A DOCTYPE node. Identifiers the DOCTYPE did not give are empty strings, as the DOM keeps
/// them; whether one was missing matters only to the parser's quirks-mode choice, which is
/// made before the node exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doctype {
    pub name: String,
    pub public_id: String,
    pub system_id: String,
}

/// An element: its name, its attributes in source order, and for an HTML `template` the
/// fragment that holds its contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub name: QualName,
    pub attrs: Vec<Attribute>,
    /// For an HTML `template` element: the document fragment its contents are parsed into
    /// (they are never the element's children).
    pub template_contents: Option<NodeId>,
}

impl Element {
    /// Keep the first new occurrence of each attribute, in source order, for a merge.
    pub fn retain_missing_attributes(&self, attrs: &mut Vec<Attribute>) {
        if attrs.is_empty() {
            return;
        }
        // The prefix does not tell two attributes apart.
        fn name(attr: &Attribute) -> (&Option<Namespace>, &str) {
            (&attr.name.ns, &attr.name.local)
        }
        let mut seen: std::collections::HashSet<_> = self.attrs.iter().map(name).collect();
        // Decide before moving the attributes so the index can borrow all names.
        let keep: Vec<_> = attrs.iter().map(|a| seen.insert(name(a))).collect();
        let mut keep = keep.into_iter();
        attrs.retain(|_| keep.next().unwrap());
    }

    /// The value of the attribute in no namespace with this local name.
    pub fn attr(&self, local: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|a| a.name.ns.is_none() && a.name.local == local)
            .map(|a| a.value.as_str())
    }

    /// Whether this is the HTML element with this local name.
    pub fn is_html(&self, local: &str) -> bool {
        self.name.ns == Namespace::Html && self.name.local == local
    }

    /// The element's ID (the `id` attribute), if it has a non-empty one.
    pub fn id(&self) -> Option<&str> {
        self.attr("id").filter(|id| !id.is_empty())
    }

    /// The element's classes: the `class` attribute split on ASCII whitespace.
    pub fn classes(&self) -> impl Iterator<Item = &str> {
        self.attr("class")
            .unwrap_or("")
            .split(|c: char| c.is_ascii_whitespace())
            .filter(|class| !class.is_empty())
    }
}

/// What a node is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeData {
    /// The document node, the root of the tree (always [`NodeId::DOCUMENT`]).
    Document,
    /// The root of a detached tree: a `template`'s contents.
    DocumentFragment,
    Doctype(Doctype),
    Element(Element),
    Text(String),
    Comment(String),
    ProcessingInstruction {
        target: String,
        data: String,
    },
}

/// One node: what it is and its links to its neighbours in the tree.
///
/// The links are read here and changed only through [`crate::Document`]'s mutations, which
/// keep them consistent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub parent: Option<NodeId>,
    pub prev_sibling: Option<NodeId>,
    pub next_sibling: Option<NodeId>,
    pub first_child: Option<NodeId>,
    pub last_child: Option<NodeId>,
    pub data: NodeData,
}

impl Node {
    pub(crate) fn new(data: NodeData) -> Node {
        Node {
            parent: None,
            prev_sibling: None,
            next_sibling: None,
            first_child: None,
            last_child: None,
            data,
        }
    }
}

/// The document's mode, chosen by the parser from its DOCTYPE (HTML's "initial" insertion
/// mode): pages written to old DOCTYPEs, or to none, are laid out with the quirks the
/// Quirks Mode standard and CSS keep for them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum QuirksMode {
    /// Standards mode (`<!DOCTYPE html>`, and every document the DOM makes).
    #[default]
    NoQuirks,
    /// Almost-standards mode (XHTML 1.0 Transitional and Frameset, HTML 4.01 Transitional
    /// and Frameset with a system identifier): only the line-height quirk applies.
    LimitedQuirks,
    /// Quirks mode (no DOCTYPE, HTML 2.0 to 3.2, HTML 4.0 Transitional, ...).
    Quirks,
}
