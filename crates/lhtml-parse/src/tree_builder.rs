//! Tree construction (HTML 13.2.6): tokens in, the `lhtml-dom` tree out.
//!
//! The interface is the standard's: [`InsertionMode`] with all of its modes, and a builder
//! that takes one token at a time and tells the tokenizer when to switch state; its hooks
//! for the tokenizer (the adjusted current node, for CDATA sections) and for the parser
//! ("change the encoding", for a `<meta>` past the prescan's 1,024 bytes); and the fragment
//! case ([`TreeBuilder::new_fragment`], HTML 13.4, html5lib-tests' `#document-fragment`).
//!
//! Documents and fragments share the insertion modes, active formatting list, adoption agency,
//! foster parenting and foreign-content rules. A fragment supplies a detached context element
//! for its initial mode and adjusted current node.

mod foreign;
mod formatting;
mod fragment;
mod frameset;
mod open_elements;
mod selectedcontent;
pub use lhtml_dom::TreeBuilderOptions;
use open_elements::{Boundary, OpenElements};

use lhtml_dom::{Attribute, Doctype, Document, Element, Namespace, NodeId, QualName};

use crate::errors::{ParseError, ParseErrorCode, ParseErrors, SourcePosition};
use crate::quirks::{DoctypeInfo, quirks_mode_for_doctype, quirks_mode_without_doctype};
use crate::tokenizer::{Tag, Token, TokenizerState};

/// Every insertion mode of the Living Standard (13.2.4.1): 21, since it removed "in select"
/// and "in select in table" (a `select`'s contents are parsed "in body").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InsertionMode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    InHeadNoscript,
    AfterHead,
    InBody,
    Text,
    InTable,
    InTableText,
    InCaption,
    InColumnGroup,
    InTableBody,
    InRow,
    InCell,
    InTemplate,
    AfterBody,
    InFrameset,
    AfterFrameset,
    AfterAfterBody,
    AfterAfterFrameset,
}

/// The tokenizer's first state for a fragment parsed in this context (HTML 13.4: RCDATA in
/// `title` and `textarea`, RAWTEXT in `style`, `xmp`, `iframe`, `noembed` and `noframes`,
/// script data in `script`, PLAINTEXT in `plaintext`, data elsewhere; `noscript` is data,
/// since the scripting flag is off).
pub fn fragment_tokenizer_state(context: &QualName) -> TokenizerState {
    if context.ns != Namespace::Html {
        return TokenizerState::Data;
    }
    match context.local.as_str() {
        "title" | "textarea" => TokenizerState::RcData,
        "style" | "xmp" | "iframe" | "noembed" | "noframes" => TokenizerState::RawText,
        "script" => TokenizerState::ScriptData,
        "plaintext" => TokenizerState::PlainText,
        _ => TokenizerState::Data,
    }
}

/// Open-element threshold for depth limiting. At exactly 512 open elements, a new node can
/// nest one further level. Above the threshold ordinary nodes become siblings of the
/// current node. Template hosts leave room for their contents at the boundary.
/// Every stage after the parser walks the tree, and
/// a tree this shallow fits the stack they run on (`lhtml-engine`'s `ENGINE_STACK_SIZE`); the
/// box tree builder flattens deeper trees that do not come from the parser.
pub const MAX_TREE_DEPTH: usize = 512;

/// What became of a token in one mode.
enum Step {
    Done,
    Reprocess(Token),
    /// Reprocessed by the insertion mode's rules, not foreign content's (after a start tag
    /// broke out of foreign content: in the fragment case the adjusted current node can
    /// still be foreign).
    ReprocessHtml(Token),
}

fn is_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{c}' | '\r' | ' ')
}

fn html_integration_point(element: &Element) -> bool {
    match (&element.name.ns, element.name.local.as_str()) {
        (Namespace::Svg, "foreignObject" | "desc" | "title") => true,
        (Namespace::MathMl, "annotation-xml") => element.attr("encoding").is_some_and(|encoding| {
            encoding.eq_ignore_ascii_case("text/html") || encoding.eq_ignore_ascii_case("application/xhtml+xml")
        }),
        _ => false,
    }
}

/// Splits a character token into its leading whitespace and the rest.
fn split_leading_space(text: &str) -> (&str, &str) {
    let end = text.find(|c: char| !is_space(c)).unwrap_or(text.len());
    text.split_at(end)
}

const BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "header",
    "hgroup",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "search",
    "section",
    "summary",
    "ul",
];

const HEADINGS: &[&str] = &["h1", "h2", "h3", "h4", "h5", "h6"];

const IMPLIED_END: &[&str] = &["dd", "dt", "li", "optgroup", "option", "p", "rb", "rp", "rt", "rtc"];

const FORMATTING: &[&str] = &[
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

const TABLE_PARTS: &[&str] = &[
    "caption", "col", "colgroup", "tbody", "td", "tfoot", "th", "thead", "tr",
];

/// HTML elements that are "special" (13.2.4.2).
fn is_special(element: &Element) -> bool {
    let local = element.name.local.as_str();
    match element.name.ns {
        Namespace::Html => matches!(
            local,
            "address"
                | "applet"
                | "area"
                | "article"
                | "aside"
                | "base"
                | "basefont"
                | "bgsound"
                | "blockquote"
                | "body"
                | "br"
                | "button"
                | "caption"
                | "center"
                | "col"
                | "colgroup"
                | "dd"
                | "details"
                | "dir"
                | "div"
                | "dl"
                | "dt"
                | "embed"
                | "fieldset"
                | "figcaption"
                | "figure"
                | "footer"
                | "form"
                | "frame"
                | "frameset"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "head"
                | "header"
                | "hgroup"
                | "hr"
                | "html"
                | "iframe"
                | "img"
                | "input"
                | "keygen"
                | "li"
                | "link"
                | "listing"
                | "main"
                | "marquee"
                | "menu"
                | "meta"
                | "nav"
                | "noembed"
                | "noframes"
                | "noscript"
                | "object"
                | "ol"
                | "p"
                | "param"
                | "plaintext"
                | "pre"
                | "script"
                | "search"
                | "section"
                | "select"
                | "source"
                | "style"
                | "summary"
                | "table"
                | "tbody"
                | "td"
                | "template"
                | "textarea"
                | "tfoot"
                | "th"
                | "thead"
                | "title"
                | "tr"
                | "track"
                | "ul"
                | "wbr"
                | "xmp"
        ),
        Namespace::MathMl => matches!(local, "mi" | "mo" | "mn" | "ms" | "mtext" | "annotation-xml"),
        Namespace::Svg => matches!(local, "foreignObject" | "desc" | "title"),
        _ => false,
    }
}

/// SVG element names the tokenizer lowercased, given back their case (13.2.6.5).
fn adjust_svg_tag_name(name: &str) -> &str {
    const NAMES: &[&str] = &[
        "altGlyph",
        "altGlyphDef",
        "altGlyphItem",
        "animateColor",
        "animateMotion",
        "animateTransform",
        "clipPath",
        "feBlend",
        "feColorMatrix",
        "feComponentTransfer",
        "feComposite",
        "feConvolveMatrix",
        "feDiffuseLighting",
        "feDisplacementMap",
        "feDistantLight",
        "feDropShadow",
        "feFlood",
        "feFuncA",
        "feFuncB",
        "feFuncG",
        "feFuncR",
        "feGaussianBlur",
        "feImage",
        "feMerge",
        "feMergeNode",
        "feMorphology",
        "feOffset",
        "fePointLight",
        "feSpecularLighting",
        "feSpotLight",
        "feTile",
        "feTurbulence",
        "foreignObject",
        "glyphRef",
        "linearGradient",
        "radialGradient",
        "textPath",
    ];
    NAMES
        .iter()
        .find(|n| n.eq_ignore_ascii_case(name))
        .copied()
        .unwrap_or(name)
}

/// Start tags that leave foreign content for HTML (13.2.6.5).
fn breaks_out_of_foreign_content(tag: &Tag) -> bool {
    matches!(
        tag.name.as_str(),
        "b" | "big"
            | "blockquote"
            | "body"
            | "br"
            | "center"
            | "code"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "em"
            | "embed"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "hr"
            | "i"
            | "img"
            | "li"
            | "listing"
            | "menu"
            | "meta"
            | "nobr"
            | "ol"
            | "p"
            | "pre"
            | "ruby"
            | "s"
            | "small"
            | "span"
            | "strong"
            | "strike"
            | "sub"
            | "sup"
            | "table"
            | "tt"
            | "u"
            | "ul"
            | "var"
    ) || (tag.name == "font" && ["color", "face", "size"].iter().any(|a| tag.attr(a).is_some()))
}

/// The tree builder: one document, built a token at a time.
#[derive(Debug)]
pub struct TreeBuilder {
    doc: Document,
    options: TreeBuilderOptions,
    text_bytes: usize,
    limit_reached: Option<crate::TreeLimit>,
    mode: InsertionMode,
    original_mode: InsertionMode,
    open: OpenElements,
    formatting: Vec<Option<NodeId>>,
    formatting_counts: std::collections::HashMap<u64, usize>,
    head: Option<NodeId>,
    form: Option<FormPointer>,
    // Upper bound on DOM ancestors removed from the middle of the stack by form end tags.
    removed_ancestor_forms: usize,
    /// Each template's active insertion mode and the mode to resume when it closes.
    template_modes: Vec<TemplateMode>,
    // Contents fragments have no DOM parent. Index their hosts for bounded depth walks.
    template_hosts: std::collections::HashMap<NodeId, NodeId>,
    frameset_ok: bool,
    has_selectedcontent: bool,
    base_seen: bool,
    ignore_lf: bool,
    self_closing_pending: bool,
    foster: bool,
    pending_table_text: String,
    pub(crate) errors: ParseErrors,
    position: SourcePosition,
    /// The fragment case's context element (made in the document, never inserted).
    context: Option<NodeId>,
    // The synthetic root outlives the stack of open elements at EOF.
    fragment_root: Option<NodeId>,
    /// The first encoding a `<meta>` asked for.
    encoding_request: Option<&'static encoding_rs::Encoding>,
    head_template_seen: bool,
}

#[derive(Debug, PartialEq)]
enum FormPointer {
    FragmentAncestor,
    Element(NodeId),
}

#[derive(Debug)]
struct TemplateMode {
    active: InsertionMode,
    resume: InsertionMode,
}

impl TemplateMode {
    fn new(resume: InsertionMode) -> Self {
        Self {
            active: InsertionMode::InTemplate,
            resume,
        }
    }
}

// An HTML template owns a second arena node for its contents.
fn element_slots(name: &QualName) -> usize {
    1 + usize::from(name.ns == Namespace::Html && name.local == "template")
}

fn attribute_bytes(attrs: &[Attribute]) -> usize {
    attrs
        .iter()
        .map(|a| {
            let prefix = a.name.prefix.as_ref().map_or(0, |p| p.len() + 1);
            prefix + a.name.local.len() + a.value.len()
        })
        .sum()
}

impl TreeBuilder {
    pub fn new(mut doc: Document, options: TreeBuilderOptions) -> TreeBuilder {
        doc.set_tree_builder_options(options);
        let mut text_bytes = 0;
        let mut largest = 0;
        let mut template_hosts = std::collections::HashMap::new();
        for id in (0..doc.len()).filter_map(|i| doc.node_id(i)) {
            match doc.data(id) {
                lhtml_dom::NodeData::ProcessingInstruction { target, data } => text_bytes += target.len() + data.len(),
                lhtml_dom::NodeData::Text(text) | lhtml_dom::NodeData::Comment(text) => text_bytes += text.len(),
                lhtml_dom::NodeData::Element(element) => {
                    largest = largest.max(element.attrs.len());
                    text_bytes += attribute_bytes(&element.attrs);
                    if let Some(contents) = element.template_contents {
                        template_hosts.insert(contents, id);
                    }
                }
                _ => {}
            }
        }
        let mut builder = TreeBuilder {
            doc,
            text_bytes,
            limit_reached: None,
            options,
            mode: InsertionMode::Initial,
            original_mode: InsertionMode::Initial,
            open: OpenElements::default(),
            formatting: Vec::new(),
            formatting_counts: Default::default(),
            head: None,
            form: None,
            removed_ancestor_forms: 0,
            template_modes: Vec::new(),
            template_hosts,
            frameset_ok: true,
            has_selectedcontent: false,
            base_seen: false,
            ignore_lf: false,
            self_closing_pending: false,
            foster: false,
            pending_table_text: String::new(),
            errors: ParseErrors::default(),
            position: SourcePosition::default(),
            context: None,
            fragment_root: None,
            encoding_request: None,
            head_template_seen: false,
        };
        builder.fits_attributes(largest);
        builder.fits(0, 0);
        builder
    }

    /// The fragment case (HTML 13.4, the fragment parsing algorithm's steps for the tree
    /// builder): an `html` element as the document's root, the context element known but not
    /// inserted, and the insertion mode reset from it. The fragment is the root's children
    /// ([`TreeBuilder::fragment_root`]). The tokenizer's first state is the caller's
    /// ([`fragment_tokenizer_state`]).
    pub fn new_fragment(doc: Document, options: TreeBuilderOptions, context: QualName) -> TreeBuilder {
        Self::fragment_in_context(doc, options, context, Vec::new(), false)
    }

    pub(super) fn fragment_in_context(
        doc: Document,
        options: TreeBuilderOptions,
        context: QualName,
        attrs: Vec<Attribute>,
        in_form: bool,
    ) -> TreeBuilder {
        let mut builder = TreeBuilder::new(doc, options);
        if !builder.fits_attributes(attrs.len()) || !builder.fits(element_slots(&context) + 1, attribute_bytes(&attrs))
        {
            return builder;
        }
        if in_form || (context.ns == Namespace::Html && context.local == "form") {
            builder.form = Some(FormPointer::FragmentAncestor);
        }
        let context = builder.doc.create_element(context, attrs);
        let root = builder.doc.create_element(QualName::html("html"), Vec::new());
        builder.doc.append_child(NodeId::DOCUMENT, root);
        builder.open.push(root, &builder.doc);
        builder.context = Some(context);
        builder.fragment_root = Some(root);
        if builder.doc.is_html_element(context, "template") {
            builder.template_modes.push(TemplateMode::new(InsertionMode::InBody));
        }
        builder.reset_fragment_mode();
        builder
    }

    /// The fragment's parent: the root `html` element, in the fragment case.
    pub fn fragment_root(&self) -> Option<NodeId> {
        self.fragment_root
    }

    /// The adjusted current node: the context element in the fragment case while only the
    /// root is open, the current node otherwise.
    fn adjusted_current(&self) -> Option<NodeId> {
        match self.context {
            Some(context) if self.open.len() == 1 => Some(context),
            _ => self.current(),
        }
    }

    /// The tokenizer's CDATA hook (13.2.5.42): whether there is an adjusted current node and
    /// it is not an element in the HTML namespace.
    pub fn adjusted_current_node_is_foreign(&self) -> bool {
        self.adjusted_current()
            .and_then(|node| self.doc.element(node))
            .is_some_and(|e| e.name.ns != Namespace::Html)
    }

    /// The first encoding a `<meta>` asked for ("change the encoding", 13.2.6.4.4): the
    /// parser changes to it while its confidence is tentative.
    pub fn encoding_request(&self) -> Option<&'static encoding_rs::Encoding> {
        self.encoding_request
    }

    /// The current insertion mode.
    pub fn mode(&self) -> InsertionMode {
        self.mode
    }

    /// The document so far.
    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// Processes one token found at `position`; returns the state the tokenizer must switch
    /// to, if the token asks for one.
    pub fn process(&mut self, token: Token, position: SourcePosition) -> Option<TokenizerState> {
        self.position = position;
        let update_selections = self.has_selectedcontent && token == Token::Eof;
        self.self_closing_pending = matches!(&token, Token::StartTag(tag) if tag.self_closing);
        let mut token = token;
        if std::mem::take(&mut self.ignore_lf)
            && let Token::Characters(text) = &mut token
            && text.starts_with('\n')
        {
            text.remove(0);
            if text.is_empty() {
                return None;
            }
        }
        let mut switch = None;
        let mut next = Some((token, false));
        // a token is reprocessed a handful of times at most; the bound keeps a stub's
        // mistake from hanging a page
        for _ in 0..32 {
            if self.limit_reached.is_some() {
                break;
            }
            let Some((token, html)) = next.take() else {
                break;
            };
            let step = if html {
                self.by_mode(token, &mut switch)
            } else {
                self.dispatch(token, &mut switch)
            };
            next = match step {
                Step::Done => None,
                Step::Reprocess(token) => Some((token, false)),
                Step::ReprocessHtml(token) => Some((token, true)),
            };
        }
        if self.self_closing_pending && self.limit_reached.is_none() {
            self.errors.record(self.position, || {
                ParseErrorCode::NonVoidHtmlElementStartTagWithTrailingSolidus
            });
        }
        if update_selections && self.limit_reached.is_none() {
            self.has_selectedcontent = false;
            self.update_selectedcontent();
        }
        switch
    }

    /// The document and the tree construction errors.
    pub fn finish(self) -> (Document, Vec<ParseError>) {
        (self.doc, self.errors.kept)
    }

    // ---- the dispatcher ----

    fn dispatch(&mut self, token: Token, switch: &mut Option<TokenizerState>) -> Step {
        if self.use_foreign_rules(&token) {
            return self.foreign_content(token);
        }
        self.by_mode(token, switch)
    }

    /// The current insertion mode's rules.
    fn by_mode(&mut self, token: Token, switch: &mut Option<TokenizerState>) -> Step {
        match self.mode {
            InsertionMode::InTable
            | InsertionMode::InColumnGroup
            | InsertionMode::InTableBody
            | InsertionMode::InRow
            | InsertionMode::InCell
            | InsertionMode::InCaption
            | InsertionMode::InTableText
            | InsertionMode::InTemplate => self.fragment_table_mode(token, switch),
            InsertionMode::Initial => self.initial(token),
            InsertionMode::BeforeHtml => self.before_html(token),
            InsertionMode::BeforeHead => self.before_head(token),
            InsertionMode::InHead => self.in_head(token, switch),
            InsertionMode::InHeadNoscript => self.in_head_noscript(token, switch),
            InsertionMode::AfterHead => self.after_head(token, switch),
            InsertionMode::Text => self.text(token),
            InsertionMode::AfterBody => self.after_body(token, switch),
            InsertionMode::AfterAfterBody => self.after_after_body(token, switch),
            InsertionMode::InFrameset | InsertionMode::AfterFrameset | InsertionMode::AfterAfterFrameset => {
                self.frameset_mode(token, switch)
            }
            InsertionMode::InBody => self.in_body(token, switch),
        }
    }

    fn use_foreign_rules(&self, token: &Token) -> bool {
        let Some(element) = self.adjusted_current().and_then(|c| self.doc.element(c)) else {
            return false;
        };
        let local = element.name.local.as_str();
        match element.name.ns {
            Namespace::Html => false,
            _ if html_integration_point(element) => {
                !matches!(token, Token::StartTag(_) | Token::Characters(_) | Token::Eof)
            }
            Namespace::MathMl if matches!(local, "mi" | "mo" | "mn" | "ms" | "mtext") => match token {
                Token::StartTag(tag) => matches!(tag.name.as_str(), "mglyph" | "malignmark"),
                Token::Characters(_) | Token::Eof => false,
                _ => true,
            },
            Namespace::MathMl if local == "annotation-xml" => match token {
                Token::StartTag(tag) => tag.name != "svg",
                Token::Eof => false,
                _ => true,
            },
            _ => !matches!(token, Token::Eof),
        }
    }

    // ---- inserting nodes ----

    fn current(&self) -> Option<NodeId> {
        self.open.last().copied()
    }

    fn error(&mut self, what: &str) {
        self.errors
            .record(self.position, || ParseErrorCode::TreeConstruction(what.to_owned()));
    }

    /// The usual insertion parent, including template contents and depth flattening.
    fn insertion_parent(&self) -> NodeId {
        let Some(node) = self.current() else {
            return NodeId::DOCUMENT;
        };
        if let Some(contents) = self.doc.element(node).and_then(|e| e.template_contents) {
            return contents;
        }
        if self.open.len() > MAX_TREE_DEPTH
            || (self.removed_ancestor_forms > 0
                && self.open.len().saturating_add(self.removed_ancestor_forms) > MAX_TREE_DEPTH
                && self.logical_depth(node).is_none_or(|depth| depth > MAX_TREE_DEPTH))
        {
            return self.doc.parent(node).unwrap_or(node);
        }
        node
    }

    /// HTML 13.2.6.1: prefer the innermost template over the last table.
    fn insertion_location(&self, target: Option<NodeId>) -> (NodeId, Option<NodeId>) {
        let node = target.or_else(|| self.current());
        if self.foster
            && node.and_then(|n| self.doc.element(n)).is_some_and(|e| {
                e.name.ns == Namespace::Html
                    && matches!(e.name.local.as_str(), "table" | "tbody" | "tfoot" | "thead" | "tr")
            })
        {
            let table = self.open.last_html("table");
            if let Some(template) = self.open.last_html("template")
                && Some(template) > table
            {
                return (
                    self.doc
                        .element(self.open[template])
                        .unwrap()
                        .template_contents
                        .unwrap(),
                    None,
                );
            }
            if let Some(pos) = table {
                let table = self.open[pos];
                if let Some(parent) = self.doc.parent(table) {
                    return (parent, Some(table));
                }
                return (self.open[pos - 1], None);
            }
            return (self.open[0], None);
        }
        let parent = target
            .map(|n| self.doc.element(n).unwrap().template_contents.unwrap_or(n))
            .unwrap_or_else(|| self.insertion_parent());
        (parent, None)
    }

    /// Leave one level for a template's children. A host in the document tree also
    /// leaves room for a nested host, so even flattened nested hosts stay inert.
    fn insert_template(
        &mut self,
        host: NodeId,
        contents: NodeId,
        mut parent: NodeId,
        mut before: Option<NodeId>,
        mut parent_depth: usize,
    ) -> usize {
        if parent_depth > MAX_TREE_DEPTH - 2 {
            let root = self.doc.ancestors(parent).last().unwrap_or(parent);
            let max_parent_depth = MAX_TREE_DEPTH - 2 + usize::from(self.template_hosts.contains_key(&root));
            while parent_depth > max_parent_depth {
                let ancestor = self.template_hosts.get(&parent).copied().unwrap_or(parent);
                if before.is_some() {
                    before = self.doc.next_sibling(ancestor);
                }
                parent = self.doc.parent(ancestor).unwrap();
                parent_depth -= 1;
            }
        }
        self.doc.insert_before(parent, host, before);
        self.template_hosts.insert(contents, host);
        parent_depth + 1
    }

    pub fn limit_reached(&self) -> Option<crate::TreeLimit> {
        self.limit_reached
    }

    pub(crate) fn remaining_text_bytes(&self) -> usize {
        self.options.limits.max_text_bytes.saturating_sub(self.text_bytes)
    }

    pub(crate) fn attribute_budget_exhausted(&mut self, position: SourcePosition) {
        self.position = position;
        if self.mode == InsertionMode::InTableText {
            self.flush_table_text(&mut None);
        }
        if self.limit_reached.is_none() {
            self.stop_for_text_limit();
        }
    }

    fn stop_for_text_limit(&mut self) {
        self.limit_reached = Some(crate::TreeLimit::TextBytes);
        self.error("tree text byte limit reached");
    }

    fn can_fit(&mut self, nodes: usize, bytes: usize) -> bool {
        if self.limit_reached.is_some() {
            return false;
        }
        let limits = self.options.limits;
        if self.doc.len().saturating_add(nodes) > limits.max_nodes.max(1) {
            self.limit_reached = Some(crate::TreeLimit::Nodes);
            self.error("tree node limit reached");
        } else if self.text_bytes.saturating_add(bytes) > limits.max_text_bytes {
            self.stop_for_text_limit();
        } else {
            return true;
        }
        false
    }

    /// Charge before committing the insertion. A rejected insertion leaves the prefix intact.
    fn fits(&mut self, nodes: usize, bytes: usize) -> bool {
        if !self.can_fit(nodes, bytes) {
            return false;
        }
        self.text_bytes += bytes;
        true
    }

    fn fits_attributes(&mut self, count: usize) -> bool {
        if count > crate::MAX_ATTRIBUTES_PER_TAG {
            self.limit_reached = Some(crate::TreeLimit::Attributes);
            return false;
        }
        true
    }

    fn merge_attributes(&mut self, id: NodeId, mut attrs: Vec<Attribute>) {
        self.doc.element(id).unwrap().retain_missing_attributes(&mut attrs);
        if self.fits_attributes(self.doc.element(id).unwrap().attrs.len() + attrs.len())
            && self.fits(0, attribute_bytes(&attrs))
        {
            self.doc.element_mut(id).unwrap().attrs.extend(attrs);
        }
    }

    fn insert_element(&mut self, name: QualName, mut attrs: Vec<Attribute>) -> Option<NodeId> {
        if matches!(name.ns, Namespace::MathMl | Namespace::Svg) {
            foreign::adjust_attributes(name.ns.clone(), &mut attrs);
        }
        if !self.fits_attributes(attrs.len()) || !self.fits(element_slots(&name), attribute_bytes(&attrs)) {
            return None;
        }
        let (parent, before) = self.insertion_location(None);
        let id = self.doc.create_element(name, attrs);
        if let Some(contents) = self.doc.element(id).and_then(|e| e.template_contents) {
            let depth = self.logical_depth(parent).unwrap_or_default();
            self.insert_template(id, contents, parent, before, depth);
        } else {
            self.doc.insert_before(parent, id, before);
        }
        self.open.push(id, &self.doc);
        Some(id)
    }

    fn insert_html(&mut self, tag: Tag) -> Option<NodeId> {
        let id = self.insert_element(QualName::html(tag.name), tag.attrs)?;
        match self.doc.local_name(id) {
            Some("base") => self.set_base_url(id),
            Some("selectedcontent") => self.has_selectedcontent = true,
            _ => (),
        }
        Some(id)
    }

    /// A void element: inserted, then popped at once.
    fn insert_void(&mut self, tag: Tag) {
        self.self_closing_pending = false;
        if self.insert_html(tag).is_some() {
            self.open.pop(&self.doc);
        }
    }

    fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let (parent, before) = self.insertion_location(None);
        if parent == NodeId::DOCUMENT {
            return;
        }
        let prev = match before {
            Some(reference) => self.doc.prev_sibling(reference),
            None => self.doc.last_child(parent),
        };
        let merges = prev.is_some_and(|id| self.doc.text(id).is_some());
        if self.fits(usize::from(!merges), text.len()) {
            self.doc.insert_text_before(parent, text, before);
        }
    }

    fn insert_comment_or_pi(&mut self, token: Token, parent: Option<NodeId>) {
        let parent = parent.unwrap_or_else(|| self.insertion_parent());
        let id = match token {
            Token::Comment(text) if self.fits(1, text.len()) => self.doc.create_comment(text),
            Token::ProcessingInstruction { target, data } if self.fits(1, target.len() + data.len()) => {
                self.doc.create_processing_instruction(target, data)
            }
            _ => return,
        };
        self.doc.append_child(parent, id);
    }

    /// The first `<base href>` freezes the document's base URL (`data:` and `javascript:`
    /// ones are refused, as the standard says).
    fn set_base_url(&mut self, base: NodeId) {
        if self.base_seen || self.parsing_template_contents() {
            return;
        }
        let Some(href) = self.doc.attr(base, "href").map(str::to_string) else {
            return;
        };
        self.base_seen = true;
        if let Ok(url) = self.doc.url().join(&href)
            && url.scheme() != "data"
            && url.scheme() != "javascript"
        {
            self.doc.set_base_url(url);
        }
    }

    /// The generic raw text and RCDATA element parsing algorithms.
    fn raw_text_element(&mut self, tag: Tag, state: TokenizerState, switch: &mut Option<TokenizerState>) {
        self.insert_html(tag);
        *switch = Some(state);
        self.original_mode = self.mode;
        self.mode = InsertionMode::Text;
    }

    // ---- the stack of open elements ----

    fn in_scope(&self, names: &[&str], scope: Boundary) -> bool {
        self.open.find_html(names, scope).is_some()
    }

    fn current_is(&self, names: &[&str]) -> bool {
        self.current()
            .and_then(|c| self.doc.element(c))
            .is_some_and(|e| e.name.ns == Namespace::Html && names.contains(&e.name.local.as_str()))
    }

    fn generate_implied_end_tags(&mut self, except: Option<&str>) {
        while let Some(element) = self.current().and_then(|c| self.doc.element(c)) {
            let local = element.name.local.as_str();
            if element.name.ns != Namespace::Html || !IMPLIED_END.contains(&local) || Some(local) == except {
                break;
            }
            self.open.pop(&self.doc);
        }
    }

    /// Pops elements until an HTML element named one of `names` has been popped.
    fn pop_until(&mut self, names: &[&str]) {
        while let Some(node) = self.open.pop(&self.doc) {
            if self
                .doc
                .element(node)
                .is_some_and(|e| e.name.ns == Namespace::Html && names.contains(&e.name.local.as_str()))
            {
                break;
            }
        }
    }

    /// Pops elements while the current node is not one of `names`.
    fn pop_to(&mut self, names: &[&str]) {
        while !self.current_is(names) && self.open.len() > 1 {
            self.open.pop(&self.doc);
        }
    }

    /// Scope is checked before generating implied end tags. Anything still between
    /// the current node and the requested end tag is a separate parse error.
    fn expect_current(&mut self, name: &str) {
        if !self.current_is(&[name]) {
            self.error("end tag closes elements left open");
        }
    }

    fn close_p(&mut self) {
        if self.in_scope(&["p"], Boundary::Button) {
            self.generate_implied_end_tags(Some("p"));
            if !self.current_is(&["p"]) {
                self.error("paragraph end closes elements left open");
            }
            self.pop_until(&["p"]);
        }
    }

    /// The end tag of an element that is not special: the nearest open element of that name
    /// is closed, unless a special element is in the way (13.2.6.4.7, "any other end tag").
    fn any_other_end_tag(&mut self, name: &str) {
        if let Some(i) = self.open.find_html(&[name], Boundary::Special) {
            self.generate_implied_end_tags(Some(name));
            if self.open.len() != i + 1 {
                self.error("end tag closes elements left open");
            }
            self.open.truncate(i, &self.doc);
        } else if self.open.last_boundary(Boundary::Special).is_some() {
            self.error("end tag with no matching open element");
        }
    }

    // Includes a template fragment context, which is absent from the open stack.
    fn parsing_template_contents(&self) -> bool {
        !self.template_modes.is_empty()
    }

    fn template_on_stack(&self) -> bool {
        self.open.last_html("template").is_some()
    }

    // ---- the modes ----

    fn initial(&mut self, token: Token) -> Step {
        match token {
            Token::Characters(text) => {
                let (_, rest) = split_leading_space(&text);
                if rest.is_empty() {
                    return Step::Done;
                }
                self.initial_anything_else(Token::Characters(rest.to_string()))
            }
            Token::Comment(_) | Token::ProcessingInstruction { .. } => {
                self.insert_comment_or_pi(token, Some(NodeId::DOCUMENT));
                Step::Done
            }
            Token::Doctype(doctype) => {
                let info = DoctypeInfo {
                    name: doctype.name.as_deref(),
                    public_id: doctype.public_id.as_deref(),
                    system_id: doctype.system_id.as_deref(),
                    force_quirks: doctype.force_quirks,
                };
                if info.name != Some("html")
                    || info.public_id.is_some()
                    || info.system_id.is_some_and(|id| id != "about:legacy-compat")
                {
                    self.error("nonconforming DOCTYPE");
                }
                let mode = quirks_mode_for_doctype(&info, self.options.iframe_srcdoc);
                if !self.fits(1, 0) {
                    return Step::Done;
                }
                let node = self.doc.create_doctype(Doctype {
                    name: doctype.name.unwrap_or_default(),
                    public_id: doctype.public_id.unwrap_or_default(),
                    system_id: doctype.system_id.unwrap_or_default(),
                });
                self.doc.append_child(NodeId::DOCUMENT, node);
                self.doc.set_quirks_mode(mode);
                self.mode = InsertionMode::BeforeHtml;
                Step::Done
            }
            token => self.initial_anything_else(token),
        }
    }

    fn initial_anything_else(&mut self, token: Token) -> Step {
        if !self.options.iframe_srcdoc {
            self.error("missing DOCTYPE");
        }
        self.doc
            .set_quirks_mode(quirks_mode_without_doctype(self.options.iframe_srcdoc));
        self.mode = InsertionMode::BeforeHtml;
        Step::Reprocess(token)
    }

    fn before_html(&mut self, token: Token) -> Step {
        match token {
            Token::Doctype(_) => self.error("unexpected DOCTYPE"),
            Token::Comment(_) | Token::ProcessingInstruction { .. } => {
                self.insert_comment_or_pi(token, Some(NodeId::DOCUMENT))
            }
            Token::Characters(text) => {
                let (_, rest) = split_leading_space(&text);
                if !rest.is_empty() {
                    return self.implied_html(Token::Characters(rest.to_string()));
                }
            }
            Token::StartTag(tag) if tag.name == "html" => {
                self.insert_element(QualName::html("html"), tag.attrs);
                self.mode = InsertionMode::BeforeHead;
            }
            Token::EndTag(tag) if !matches!(tag.name.as_str(), "head" | "body" | "html" | "br") => {
                self.error("unexpected end tag before html");
            }
            token => return self.implied_html(token),
        }
        Step::Done
    }

    fn implied_html(&mut self, token: Token) -> Step {
        self.insert_element(QualName::html("html"), Vec::new());
        self.mode = InsertionMode::BeforeHead;
        Step::Reprocess(token)
    }

    fn before_head(&mut self, token: Token) -> Step {
        match token {
            Token::Characters(text) => {
                let (_, rest) = split_leading_space(&text);
                if !rest.is_empty() {
                    return self.implied_head(Token::Characters(rest.to_string()));
                }
            }
            Token::Comment(_) | Token::ProcessingInstruction { .. } => self.insert_comment_or_pi(token, None),
            Token::Doctype(_) => self.error("unexpected DOCTYPE"),
            Token::StartTag(tag) if tag.name == "html" => {
                return self.in_body(Token::StartTag(tag), &mut None);
            }
            Token::StartTag(tag) if tag.name == "head" => {
                self.head = self.insert_html(tag);
                self.mode = InsertionMode::InHead;
            }
            Token::EndTag(tag) if !matches!(tag.name.as_str(), "head" | "body" | "html" | "br") => {
                self.error("unexpected end tag before head");
            }
            token => return self.implied_head(token),
        }
        Step::Done
    }

    fn implied_head(&mut self, token: Token) -> Step {
        self.head = self.insert_element(QualName::html("head"), Vec::new());
        self.mode = InsertionMode::InHead;
        Step::Reprocess(token)
    }

    fn in_head(&mut self, token: Token, switch: &mut Option<TokenizerState>) -> Step {
        match token {
            Token::Characters(text) => {
                let (space, rest) = split_leading_space(&text);
                self.insert_text(space);
                if !rest.is_empty() {
                    return self.leave_head(Token::Characters(rest.to_string()));
                }
            }
            Token::Comment(_) | Token::ProcessingInstruction { .. } => self.insert_comment_or_pi(token, None),
            Token::Doctype(_) => self.error("unexpected DOCTYPE"),
            Token::StartTag(tag) => match tag.name.as_str() {
                "html" => return self.in_body(Token::StartTag(tag), switch),
                "base" | "basefont" | "bgsound" | "link" => self.insert_void(tag),
                "meta" => {
                    // Other insertion modes also dispatch meta here. Beyond the
                    // byte prescan, only the initial head can request a reparse.
                    if self.encoding_request.is_none()
                        && matches!(self.mode, InsertionMode::InHead | InsertionMode::InHeadNoscript)
                        && !self.head_template_seen
                    {
                        self.encoding_request = crate::encoding::meta_element_encoding(
                            tag.attr("charset"),
                            tag.attr("http-equiv"),
                            tag.attr("content"),
                        );
                    }
                    self.insert_void(tag);
                }
                "title" => self.raw_text_element(tag, TokenizerState::RcData, switch),
                "noscript" => {
                    // the scripting flag is off (crate::SCRIPTING): its contents are markup
                    self.insert_html(tag);
                    self.mode = InsertionMode::InHeadNoscript;
                }
                "noframes" | "style" => self.raw_text_element(tag, TokenizerState::RawText, switch),
                "script" => self.raw_text_element(tag, TokenizerState::ScriptData, switch),
                "template" => {
                    self.head_template_seen = true;
                    self.insert_html(tag);
                    self.frameset_ok = false;
                    self.formatting.push(None);
                    self.template_modes.push(TemplateMode::new(self.mode));
                    self.mode = InsertionMode::InTemplate;
                }
                "head" => self.error("a second head"),
                _ => return self.leave_head(Token::StartTag(tag)),
            },
            Token::EndTag(tag) => match tag.name.as_str() {
                "head" => {
                    self.open.pop(&self.doc);
                    self.mode = InsertionMode::AfterHead;
                }
                "template" => {
                    if self.template_on_stack() {
                        while self.current_is(IMPLIED_END) || self.current_is(TABLE_PARTS) {
                            self.open.pop(&self.doc);
                        }
                        if !self.current_is(&["template"]) {
                            self.error("elements left open in template");
                        }
                        self.pop_until(&["template"]);
                        self.clear_formatting();
                        self.mode = self.template_modes.pop().map_or(InsertionMode::InBody, |t| t.resume);
                    } else {
                        self.error("template end tag without a template");
                    }
                }
                "body" | "html" | "br" => return self.leave_head(Token::EndTag(tag)),
                _ => self.error("unexpected end tag in head"),
            },
            Token::Eof => return self.leave_head(Token::Eof),
        }
        Step::Done
    }

    fn leave_head(&mut self, token: Token) -> Step {
        if self.current_is(&["head"]) {
            self.open.pop(&self.doc);
        }
        self.mode = InsertionMode::AfterHead;
        Step::Reprocess(token)
    }

    fn in_head_noscript(&mut self, mut token: Token, switch: &mut Option<TokenizerState>) -> Step {
        if let Token::Characters(text) = &mut token {
            let (space, rest) = split_leading_space(text);
            self.insert_text(space);
            if rest.is_empty() {
                return Step::Done;
            }
            text.drain(..space.len());
        }
        match &token {
            Token::Doctype(_) => self.error("unexpected DOCTYPE"),
            Token::StartTag(tag) if tag.name == "html" => return self.in_body(token, switch),
            Token::EndTag(tag) if tag.name == "noscript" => {
                self.open.pop(&self.doc);
                self.mode = InsertionMode::InHead;
            }
            Token::Comment(_) | Token::ProcessingInstruction { .. } => return self.in_head(token, switch),
            Token::StartTag(tag)
                if matches!(
                    tag.name.as_str(),
                    "basefont" | "bgsound" | "link" | "meta" | "noframes" | "style"
                ) =>
            {
                return self.in_head(token, switch);
            }
            Token::StartTag(tag) if matches!(tag.name.as_str(), "head" | "noscript") => {
                self.error("unexpected start tag in noscript");
            }
            Token::EndTag(tag) if tag.name != "br" => self.error("unexpected end tag in noscript"),
            _ => {
                self.error("unexpected token in noscript in head");
                self.open.pop(&self.doc);
                self.mode = InsertionMode::InHead;
                return Step::Reprocess(token);
            }
        }
        Step::Done
    }

    fn after_head(&mut self, token: Token, switch: &mut Option<TokenizerState>) -> Step {
        match token {
            Token::Characters(text) => {
                let (space, rest) = split_leading_space(&text);
                self.insert_text(space);
                if !rest.is_empty() {
                    return self.implied_body(Token::Characters(rest.to_string()));
                }
            }
            Token::Comment(_) | Token::ProcessingInstruction { .. } => self.insert_comment_or_pi(token, None),
            Token::Doctype(_) => self.error("unexpected DOCTYPE"),
            Token::StartTag(tag) => match tag.name.as_str() {
                "html" => return self.in_body(Token::StartTag(tag), switch),
                "body" => {
                    self.insert_html(tag);
                    self.frameset_ok = false;
                    self.mode = InsertionMode::InBody;
                }
                "frameset" => {
                    self.insert_html(tag);
                    self.mode = InsertionMode::InFrameset;
                }
                "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style" | "template"
                | "title" => {
                    self.error("head element after head");
                    let Some(head) = self.head else {
                        return self.implied_body(Token::StartTag(tag));
                    };
                    let head_index = self.open.len();
                    self.open.push(head, &self.doc);
                    let step = self.in_head(Token::StartTag(tag), switch);
                    self.open.remove_temporary_head(head_index, &self.doc);
                    return step;
                }
                "head" => self.error("a second head"),
                _ => return self.implied_body(Token::StartTag(tag)),
            },
            Token::EndTag(tag) => match tag.name.as_str() {
                "template" => return self.in_head(Token::EndTag(tag), switch),
                "body" | "html" | "br" => return self.implied_body(Token::EndTag(tag)),
                _ => self.error("unexpected end tag after head"),
            },
            Token::Eof => return self.implied_body(Token::Eof),
        }
        Step::Done
    }

    fn implied_body(&mut self, token: Token) -> Step {
        self.insert_element(QualName::html("body"), Vec::new());
        self.frameset_ok = true;
        self.mode = InsertionMode::InBody;
        Step::Reprocess(token)
    }

    fn text(&mut self, token: Token) -> Step {
        match token {
            Token::Characters(text) => {
                self.insert_text(&text);
                Step::Done
            }
            Token::Eof => {
                self.error("end of file in text");
                self.open.pop(&self.doc);
                self.mode = self.original_mode;
                Step::Reprocess(Token::Eof)
            }
            Token::EndTag(_) => {
                self.open.pop(&self.doc);
                self.mode = self.original_mode;
                Step::Done
            }
            token => {
                self.open.pop(&self.doc);
                self.mode = self.original_mode;
                Step::Reprocess(token)
            }
        }
    }

    fn after_body(&mut self, token: Token, switch: &mut Option<TokenizerState>) -> Step {
        match token {
            Token::Characters(text) if text.chars().all(is_space) => self.in_body(Token::Characters(text), switch),
            Token::Comment(_) | Token::ProcessingInstruction { .. } => {
                let html = self.open.first().copied();
                self.insert_comment_or_pi(token, html);
                Step::Done
            }
            Token::Doctype(_) => {
                self.error("unexpected DOCTYPE");
                Step::Done
            }
            Token::StartTag(tag) if tag.name == "html" => self.in_body(Token::StartTag(tag), switch),
            Token::EndTag(tag) if tag.name == "html" => {
                if self.context.is_some() {
                    self.error("html end tag after body in fragment");
                } else {
                    self.mode = InsertionMode::AfterAfterBody;
                }
                Step::Done
            }
            Token::Eof => Step::Done,
            token => {
                self.error("content after the body");
                self.mode = InsertionMode::InBody;
                Step::Reprocess(token)
            }
        }
    }

    fn after_after_body(&mut self, token: Token, switch: &mut Option<TokenizerState>) -> Step {
        match token {
            Token::Comment(_) | Token::ProcessingInstruction { .. } => {
                self.insert_comment_or_pi(token, Some(NodeId::DOCUMENT));
                Step::Done
            }
            Token::Doctype(_) => self.in_body(token, switch),
            Token::Characters(text) if text.chars().all(is_space) => self.in_body(Token::Characters(text), switch),
            Token::StartTag(tag) if tag.name == "html" => self.in_body(Token::StartTag(tag), switch),
            Token::Eof => Step::Done,
            token => {
                self.error("content after the document");
                self.mode = InsertionMode::InBody;
                Step::Reprocess(token)
            }
        }
    }

    fn check_open_body_elements(&mut self) {
        if self.open.iter().any(|&id| {
            let name = &self.doc.element(id).unwrap().name;
            let local = name.local.as_str();
            name.ns != Namespace::Html
                || !(IMPLIED_END.contains(&local)
                    || matches!(
                        local,
                        "tbody" | "td" | "tfoot" | "th" | "thead" | "tr" | "body" | "html"
                    ))
        }) {
            self.error("elements left open in body");
        }
    }

    fn in_body(&mut self, token: Token, switch: &mut Option<TokenizerState>) -> Step {
        match token {
            Token::Characters(text) => {
                // U+0000 is a parse error and ignored here (the tokenizer emitted it)
                for _ in text.matches('\0') {
                    self.error("U+0000 in body");
                }
                let text = text.replace('\0', "");
                if !text.chars().all(is_space) {
                    self.frameset_ok = false;
                }
                if !text.is_empty() {
                    self.reconstruct_formatting();
                    self.insert_text(&text);
                }
            }
            Token::Comment(_) | Token::ProcessingInstruction { .. } => self.insert_comment_or_pi(token, None),
            Token::Doctype(_) => self.error("unexpected DOCTYPE"),
            Token::StartTag(tag) => return self.in_body_start(tag, switch),
            Token::EndTag(tag) => return self.in_body_end(tag, switch),
            Token::Eof if self.template_on_stack() => {
                // EOF closes each real template before it can complete its containing document.
                while self.template_on_stack() {
                    self.error("end of file in template");
                    self.pop_until(&["template"]);
                    self.clear_formatting();
                    self.mode = self.template_modes.pop().unwrap().resume;
                }
                return Step::Reprocess(Token::Eof);
            }
            Token::Eof => {
                self.check_open_body_elements();
                self.open = OpenElements::default();
            }
        }
        Step::Done
    }

    fn in_body_start(&mut self, tag: Tag, switch: &mut Option<TokenizerState>) -> Step {
        let name = tag.name.clone();
        match name.as_str() {
            "html" => {
                self.error("a second html");
                if !self.template_on_stack()
                    && let Some(&html) = self.open.first()
                {
                    self.merge_attributes(html, tag.attrs);
                }
            }
            "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style" | "template"
            | "title" => return self.in_head(Token::StartTag(tag), switch),
            "body" => {
                self.error("a second body");
                if !self.template_on_stack()
                    && let Some(&body) = self.open.get(1)
                    && self.doc.is_html_element(body, "body")
                {
                    self.frameset_ok = false;
                    self.merge_attributes(body, tag.attrs);
                }
            }
            "frameset" => self.frameset_in_body(tag),
            n if BLOCKS.contains(&n) => {
                self.close_p();
                self.insert_html(tag);
            }
            n if HEADINGS.contains(&n) => {
                self.close_p();
                if self.current_is(HEADINGS) {
                    self.error("nested heading");
                    self.open.pop(&self.doc);
                }
                self.insert_html(tag);
            }
            "pre" | "listing" => {
                self.close_p();
                self.insert_html(tag);
                self.ignore_lf = true;
                self.frameset_ok = false;
            }
            "form" => {
                let in_template = self.parsing_template_contents();
                if self.form.is_some() && !in_template {
                    self.error("nested form");
                } else {
                    self.close_p();
                    let form = self.insert_html(tag);
                    if !in_template {
                        self.form = form.map(FormPointer::Element);
                    }
                }
            }
            "li" | "dd" | "dt" => {
                self.frameset_ok = false;
                let closes: &[&str] = if name == "li" { &["li"] } else { &["dd", "dt"] };
                // from the current node down: the nearest open item is closed, unless a
                // special element other than address, div and p comes first
                if let Some(i) = self.open.find_html(closes, Boundary::ListStart) {
                    let item = self.doc.element(self.open[i]).unwrap().name.local.clone();
                    self.generate_implied_end_tags(Some(&item));
                    self.expect_current(&item);
                    self.pop_until(&[item.as_str()]);
                }
                self.close_p();
                self.insert_html(tag);
            }
            "plaintext" => {
                self.close_p();
                self.insert_html(tag);
                *switch = Some(TokenizerState::PlainText);
            }
            "button" => {
                if self.in_scope(&["button"], Boundary::Default) {
                    self.error("nested button");
                    self.generate_implied_end_tags(None);
                    self.pop_until(&["button"]);
                }
                self.reconstruct_formatting();
                self.insert_html(tag);
                self.frameset_ok = false;
            }
            n if FORMATTING.contains(&n) => self.start_formatting(tag),
            "applet" | "marquee" | "object" => {
                self.reconstruct_formatting();
                self.insert_html(tag);
                self.formatting.push(None);
                self.frameset_ok = false;
            }
            "table" => {
                if self.doc.quirks_mode() != lhtml_dom::QuirksMode::Quirks {
                    self.close_p();
                }
                self.insert_html(tag);
                self.mode = InsertionMode::InTable;
                self.frameset_ok = false;
            }
            "area" | "br" | "embed" | "img" | "keygen" | "wbr" => {
                self.reconstruct_formatting();
                self.insert_void(tag);
                self.frameset_ok = false;
            }
            "input" => {
                if self.context.is_some_and(|id| self.doc.is_html_element(id, "select")) {
                    self.error("input in select fragment");
                    return Step::Done;
                }
                if self.in_scope(&["select"], Boundary::Default) {
                    self.error("input closes select");
                    self.pop_until(&["select"]);
                }
                self.reconstruct_formatting();
                if !tag.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")) {
                    self.frameset_ok = false;
                }
                self.insert_void(tag);
            }
            "param" | "source" | "track" => self.insert_void(tag),
            "hr" => {
                self.close_p();
                if self.in_scope(&["select"], Boundary::Default) {
                    self.generate_implied_end_tags(None);
                }
                self.insert_void(tag);
                self.frameset_ok = false;
            }
            "image" => {
                self.error("image is img");
                let mut tag = tag;
                tag.name = "img".to_string();
                return Step::Reprocess(Token::StartTag(tag));
            }
            "textarea" => {
                self.ignore_lf = true;
                self.frameset_ok = false;
                self.raw_text_element(tag, TokenizerState::RcData, switch);
            }
            "xmp" => {
                self.close_p();
                self.reconstruct_formatting();
                self.frameset_ok = false;
                self.raw_text_element(tag, TokenizerState::RawText, switch);
            }
            "iframe" => {
                self.frameset_ok = false;
                self.raw_text_element(tag, TokenizerState::RawText, switch);
            }
            "noembed" => self.raw_text_element(tag, TokenizerState::RawText, switch),
            "select" => {
                if self.in_scope(&["select"], Boundary::Default) {
                    self.error("nested select");
                    self.pop_until(&["select"]);
                    return Step::Done;
                }
                if self.context.is_some_and(|id| self.doc.is_html_element(id, "select")) {
                    self.error("nested select in fragment");
                    return Step::Done;
                }
                self.reconstruct_formatting();
                self.insert_html(tag);
                self.frameset_ok = false;
            }
            "optgroup" | "option" => {
                if self.in_scope(&["select"], Boundary::Default) {
                    let except = (name == "option").then_some("optgroup");
                    self.generate_implied_end_tags(except);
                } else if self.current_is(&["option"]) {
                    self.open.pop(&self.doc);
                }
                self.reconstruct_formatting();
                self.insert_html(tag);
            }
            "rb" | "rtc" | "rp" | "rt" => {
                if self.in_scope(&["ruby"], Boundary::Default) {
                    let except = if matches!(name.as_str(), "rp" | "rt") {
                        Some("rtc")
                    } else {
                        None
                    };
                    self.generate_implied_end_tags(except);
                    if !self.current_is(&["ruby"]) && !(except.is_some() && self.current_is(&["rtc"])) {
                        self.error("unexpected parent for ruby annotation");
                    }
                }
                self.insert_html(tag);
            }
            "math" | "svg" => {
                self.reconstruct_formatting();
                let ns = if name == "math" {
                    Namespace::MathMl
                } else {
                    Namespace::Svg
                };
                if self
                    .insert_element(QualName::new(ns, name.as_str()), tag.attrs)
                    .is_some()
                    && tag.self_closing
                {
                    self.self_closing_pending = false;
                    self.open.pop(&self.doc);
                }
            }
            n if TABLE_PARTS.contains(&n) || n == "head" || n == "frame" => self.table_part_start(tag),
            _ => {
                self.reconstruct_formatting();
                self.insert_html(tag);
            }
        }
        Step::Done
    }

    /// Handle table-related start tags delegated to the body rules.
    fn table_part_start(&mut self, tag: Tag) {
        if !self.in_scope(&["table"], Boundary::Table) || matches!(tag.name.as_str(), "head" | "frame") {
            self.error("table part outside a table");
            return;
        }
        if matches!(tag.name.as_str(), "td" | "th" | "caption") {
            self.formatting.push(None);
        }
        match tag.name.as_str() {
            "caption" | "colgroup" | "tbody" | "thead" | "tfoot" => {
                self.pop_to(&["table", "template", "html"]);
                self.insert_html(tag);
            }
            "col" => {
                self.pop_to(&["table", "template", "html", "colgroup"]);
                if !self.current_is(&["colgroup"]) {
                    self.insert_element(QualName::html("colgroup"), Vec::new());
                }
                self.insert_void(tag);
            }
            "tr" => {
                self.pop_to(&["tbody", "thead", "tfoot", "table", "template", "html"]);
                if self.current_is(&["table"]) {
                    self.insert_element(QualName::html("tbody"), Vec::new());
                }
                self.insert_html(tag);
            }
            _ => {
                // td, th
                self.pop_to(&["tr", "tbody", "thead", "tfoot", "table", "template", "html"]);
                if self.current_is(&["table"]) {
                    self.insert_element(QualName::html("tbody"), Vec::new());
                }
                if !self.current_is(&["tr"]) {
                    self.insert_element(QualName::html("tr"), Vec::new());
                }
                self.insert_html(tag);
            }
        }
    }

    fn in_body_end(&mut self, tag: Tag, switch: &mut Option<TokenizerState>) -> Step {
        let name = tag.name.clone();
        match name.as_str() {
            "template" => return self.in_head(Token::EndTag(tag), switch),
            "select" => {
                if !self.in_scope(&["select"], Boundary::Default) {
                    self.error("select end tag without a select");
                } else {
                    self.generate_implied_end_tags(None);
                    if !self.current_is(&["select"]) {
                        self.error("elements left open in select");
                    }
                    self.pop_until(&["select"]);
                }
            }
            "body" | "html" => {
                if !self.in_scope(&["body"], Boundary::Default) {
                    self.error("body end tag without a body");
                    return Step::Done;
                }
                self.check_open_body_elements();
                self.mode = InsertionMode::AfterBody;
                if name == "html" {
                    return Step::Reprocess(Token::EndTag(tag));
                }
            }
            n if (BLOCKS.contains(&n) && n != "p") || matches!(n, "pre" | "listing" | "button") => {
                if !self.in_scope(&[n], Boundary::Default) {
                    self.error("end tag without an open element");
                    return Step::Done;
                }
                self.generate_implied_end_tags(None);
                self.expect_current(n);
                self.pop_until(&[n]);
            }
            "form" => {
                let in_template = self.parsing_template_contents();
                let pointer = if in_template { None } else { self.form.take() };
                let Some(pos) = self.open.find_html(&["form"], Boundary::Default) else {
                    self.error("form end tag without a form");
                    return Step::Done;
                };
                if !in_template && pointer != Some(FormPointer::Element(self.open[pos])) {
                    self.error("form end tag without its form in scope");
                    return Step::Done;
                }
                self.generate_implied_end_tags(None);
                if pos + 1 != self.open.len() {
                    self.error("form end tag with elements left open");
                }
                if in_template {
                    self.open.truncate(pos, &self.doc);
                } else {
                    if pos + 1 < self.open.len() {
                        self.removed_ancestor_forms += 1;
                    }
                    self.open.remove_at(pos, &self.doc);
                }
            }
            "p" => {
                if !self.in_scope(&["p"], Boundary::Button) {
                    self.error("p end tag without a p");
                    self.insert_element(QualName::html("p"), Vec::new());
                }
                self.close_p();
            }
            "li" | "dd" | "dt" => {
                let scope = if name == "li" {
                    Boundary::ListItem
                } else {
                    Boundary::Default
                };
                if !self.in_scope(&[name.as_str()], scope) {
                    self.error("end tag without an open element");
                    return Step::Done;
                }
                self.generate_implied_end_tags(Some(&name));
                self.expect_current(&name);
                self.pop_until(&[name.as_str()]);
            }
            n if HEADINGS.contains(&n) => {
                if !self.in_scope(HEADINGS, Boundary::Default) {
                    self.error("heading end tag without a heading");
                    return Step::Done;
                }
                self.generate_implied_end_tags(None);
                self.expect_current(&name);
                self.pop_until(HEADINGS);
            }
            n if FORMATTING.contains(&n) => self.adopt_formatting(n),
            "applet" | "marquee" | "object" => {
                if self.in_scope(&[name.as_str()], Boundary::Default) {
                    self.generate_implied_end_tags(None);
                    self.expect_current(&name);
                    self.pop_until(&[name.as_str()]);
                    self.clear_formatting();
                } else {
                    self.error("object end tag without an open element");
                }
            }
            "br" => {
                self.error("br end tag");
                self.reconstruct_formatting();
                self.insert_void(Tag {
                    name: "br".to_string(),
                    ..Tag::default()
                });
                self.frameset_ok = false;
            }
            n if n == "table" || TABLE_PARTS.contains(&n) => {
                if self.in_scope(&[n], Boundary::Table) {
                    self.pop_until(&[n]);
                    if matches!(n, "td" | "th" | "caption") {
                        self.clear_formatting();
                    }
                } else {
                    self.error("table end tag without an open element");
                }
            }
            n => self.any_other_end_tag(n),
        }
        Step::Done
    }

    fn foreign_content(&mut self, token: Token) -> Step {
        match token {
            Token::Characters(text) => {
                for _ in text.matches('\0') {
                    self.error("U+0000 in foreign content");
                }
                if self.frameset_ok && text.chars().any(|c| c != '\0' && !is_space(c)) {
                    self.frameset_ok = false;
                }
                self.insert_text(&text.replace('\0', "\u{fffd}"));
            }
            Token::Comment(_) | Token::ProcessingInstruction { .. } => self.insert_comment_or_pi(token, None),
            Token::Doctype(_) => self.error("unexpected DOCTYPE"),
            ref tag
                if matches!(tag, Token::StartTag(tag) if breaks_out_of_foreign_content(tag))
                    || matches!(tag, Token::EndTag(tag) if matches!(tag.name.as_str(), "p" | "br")) =>
            {
                self.error("HTML tag in foreign content");
                while let Some(element) = self.current().and_then(|c| self.doc.element(c)) {
                    let integration = html_integration_point(element)
                        || matches!(
                            (&element.name.ns, element.name.local.as_str()),
                            (Namespace::MathMl, "mi" | "mo" | "mn" | "ms" | "mtext")
                        );
                    if element.name.ns == Namespace::Html || integration {
                        break;
                    }
                    self.open.pop(&self.doc);
                }
                return Step::ReprocessHtml(token);
            }
            Token::StartTag(tag) => {
                let ns = self
                    .adjusted_current()
                    .and_then(|c| self.doc.element(c))
                    .map_or(Namespace::Html, |e| e.name.ns.clone());
                let local = if ns == Namespace::Svg {
                    adjust_svg_tag_name(&tag.name).to_string()
                } else {
                    tag.name.clone()
                };
                if self.insert_element(QualName::new(ns, local), tag.attrs).is_some() && tag.self_closing {
                    self.self_closing_pending = false;
                    self.open.pop(&self.doc);
                }
            }
            Token::EndTag(tag) => {
                let foreign = self.open.last_foreign(&tag.name);
                let html = self.open.last_boundary(Boundary::Html);
                let current = self.current().and_then(|node| self.doc.element(node));
                if current.is_some_and(|element| !element.name.local.eq_ignore_ascii_case(&tag.name)) {
                    self.error("foreign end tag does not match the current node");
                }
                if foreign > html {
                    self.open.truncate(foreign.unwrap(), &self.doc);
                } else if html.is_some_and(|pos| pos != 0 || self.context.is_none()) {
                    // A real HTML ancestor hands the token to the current mode. The
                    // synthetic fragment root merely terminates the walk.
                    return Step::ReprocessHtml(Token::EndTag(tag));
                }
            }
            Token::Eof => return self.by_mode(token, &mut None),
        }
        Step::Done
    }
}
