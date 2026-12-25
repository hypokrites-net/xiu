//! The tree written out for tests: the html5lib-tests dump, and HTML.

use crate::document::Document;
use crate::node::{AttrName, Element, Namespace, NodeData, NodeId};

/// Whether an HTML element of this local name is void: it has no end tag and no contents
/// (HTML's "void elements", with the obsolete ones the serializer still knows).
pub fn is_void_element(local: &str) -> bool {
    matches!(
        local,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Whether text inside an HTML element of this local name is written out raw, unescaped.
/// `noscript` is not among them: the page renderer has no scripting, so its contents are
/// markup.
pub fn is_raw_text_parent(local: &str) -> bool {
    matches!(
        local,
        "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext"
    )
}

impl Document {
    /// The document in the html5lib-tests tree format, one node per line, each line
    /// starting `| ` and indented two spaces per level; attributes sorted by name, a
    /// `template`'s contents under a `content` line.
    ///
    /// ```text
    /// | <!DOCTYPE html>
    /// | <html>
    /// |   <head>
    /// |   <body>
    /// |     <p>
    /// |       class="x"
    /// |       "Hello"
    /// ```
    pub fn dump(&self) -> String {
        self.dump_children(NodeId::DOCUMENT)
    }

    /// The children of `id` (a fragment's, or an element's) in the same format.
    ///
    /// The tree is walked with a stack of its own, not by recursion, so a tree of any depth
    /// dumps on any thread (the same holds for [`Document::to_html`]).
    pub fn dump_children(&self, id: NodeId) -> String {
        let mut out = String::new();
        let mut stack: Vec<(NodeId, usize)> = Vec::new();
        self.push_children(id, 0, &mut stack);
        while let Some((node, depth)) = stack.pop() {
            self.dump_node(node, depth, &mut out, &mut stack);
        }
        out
    }

    /// `id`'s children at `depth`, the last pushed first, so the first comes off first.
    fn push_children(&self, id: NodeId, depth: usize, stack: &mut Vec<(NodeId, usize)>) {
        let start = stack.len();
        stack.extend(self.children(id).map(|child| (child, depth)));
        stack[start..].reverse();
    }

    /// One node's lines; what it holds goes on the stack, dumped next.
    fn dump_node(&self, id: NodeId, depth: usize, out: &mut String, stack: &mut Vec<(NodeId, usize)>) {
        let indent = "  ".repeat(depth);
        match self.data(id) {
            NodeData::Document | NodeData::DocumentFragment => self.push_children(id, depth, stack),
            NodeData::Doctype(doctype) => {
                if doctype.public_id.is_empty() && doctype.system_id.is_empty() {
                    out.push_str(&format!("| {indent}<!DOCTYPE {}>\n", doctype.name));
                } else {
                    out.push_str(&format!(
                        "| {indent}<!DOCTYPE {} \"{}\" \"{}\">\n",
                        doctype.name, doctype.public_id, doctype.system_id
                    ));
                }
            }
            NodeData::Element(element) => {
                let prefix = match element.name.ns {
                    Namespace::Svg => "svg ",
                    Namespace::MathMl => "math ",
                    _ => "",
                };
                out.push_str(&format!("| {indent}<{prefix}{}>\n", element.name.local));
                let mut attrs: Vec<(String, &str)> = element
                    .attrs
                    .iter()
                    .map(|a| (dump_attr_name(&a.name), a.value.as_str()))
                    .collect();
                attrs.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
                for (name, value) in attrs {
                    out.push_str(&format!("| {indent}  {name}=\"{value}\"\n"));
                }
                // the element's children come after its template contents: pushed first
                self.push_children(id, depth + 1, stack);
                if let Some(contents) = element.template_contents {
                    out.push_str(&format!("| {indent}  content\n"));
                    self.push_children(contents, depth + 2, stack);
                }
            }
            NodeData::Text(text) => out.push_str(&format!("| {indent}\"{text}\"\n")),
            NodeData::ProcessingInstruction { target, data } => {
                out.push_str(&format!("| {indent}<?{target} {data}?>\n"))
            }
            NodeData::Comment(text) => out.push_str(&format!("| {indent}<!-- {text} -->\n")),
        }
    }

    /// Serialize after checking local HTML delimiters. The parser uses this intermediate
    /// output for its structural round-trip check in `lhtml_parse::CheckedHtml`. Until
    /// that check succeeds, the output is unverified for browser consumption.
    #[doc(hidden)]
    pub fn serialize_for_reparse(&self, id: NodeId) -> Result<String, NodeId> {
        self.serialize_html(HtmlStep::Children(id), Purpose::Check)
    }

    /// Trusted dump of the node's children as HTML (the HTML fragment serialization
    /// algorithm, for an element's or a fragment's contents; the document node's for a
    /// whole page). Unrepresentable public and system identifiers are omitted. An unrepresentable
    /// doctype name becomes `html` when an identifier can be emitted.
    pub fn to_html(&self, id: NodeId) -> String {
        self.serialize_html(HtmlStep::Children(id), Purpose::Dump)
            .expect("trusted dump has no delimiter checks")
    }

    /// What a script reads as `innerHTML`: HTML's fragment serialization in an HTML document, else XML.
    pub fn inner_html(&self, id: NodeId) -> String {
        if self.in_html_document(id) {
            self.serialize_html(HtmlStep::Children(id), Purpose::Script)
                .expect("nothing is checked")
        } else {
            let contents = self.element(id).and_then(|element| element.template_contents);
            self.to_xml(self.children(contents.unwrap_or(id)), Some(id))
        }
    }

    /// What a script reads as `outerHTML`.
    pub fn outer_html(&self, id: NodeId) -> String {
        if self.in_html_document(id) {
            self.serialize_html(HtmlStep::Node(id, false), Purpose::Script)
                .expect("nothing is checked")
        } else {
            self.to_xml(std::iter::once(id), None)
        }
    }

    /// These nodes as XML, where `around` has already declared its namespace. A default namespace is declared where it
    /// changes, and a prefix where no attribute above does.
    fn to_xml(&self, nodes: impl Iterator<Item = NodeId>, around: Option<NodeId>) -> String {
        enum Step {
            /// A node and the default namespace around it.
            Node(NodeId, String),
            End(NodeId),
        }
        let default = around
            .filter(|&id| self.prefix(id).is_none())
            .and_then(|id| self.element(id));
        let default = default.map_or("", |element| element.name.ns.url());
        let mut out = String::new();
        let mut stack: Vec<_> = nodes.map(|id| Step::Node(id, default.into())).collect();
        stack.reverse();
        let name = |id: NodeId, element: &Element| match self.prefix(id) {
            Some(prefix) => format!("{prefix}:{}", element.name.local),
            None => element.name.local.clone(),
        };
        while let Some(step) = stack.pop() {
            let (id, mut default) = match step {
                Step::Node(id, default) => (id, default),
                Step::End(id) => {
                    if let Some(element) = self.element(id) {
                        out.push_str(&format!("</{}>", name(id, element)));
                    }
                    continue;
                }
            };
            let Some(element) = self.element(id) else {
                match self.data(id) {
                    NodeData::Text(text) if self.is_cdata_section(id) => {
                        out.push_str(&format!("<![CDATA[{text}]]>"));
                    }
                    NodeData::Text(text) => escape_into(text, false, &mut out),
                    _ => self.serialize_node(id, false, &mut out, &mut Vec::new()),
                }
                continue;
            };
            out.push('<');
            out.push_str(&name(id, element));
            let ns = element.name.ns.url();
            let declared = |prefix: Option<&str>| {
                element.attrs.iter().any(|attr| {
                    attr.name.ns == Some(Namespace::Xmlns)
                        && attr.name.prefix.as_deref() == prefix.map(|_| "xmlns")
                        && attr.name.local == prefix.unwrap_or("xmlns")
                })
            };
            match self.prefix(id) {
                None if ns != default => {
                    if !declared(None) {
                        out.push_str(" xmlns=\"");
                        escape_into(ns, true, &mut out);
                        out.push('"');
                    }
                    default = ns.into();
                }
                Some(prefix) if !declared(Some(prefix)) => {
                    let above = self.ancestors(id).filter_map(|id| Some((id, self.element(id)?)));
                    let known = Some(id) != around
                        && above
                            .take(64)
                            .any(|(id, element)| self.prefix(id) == Some(prefix) && element.name.ns.url() == ns);
                    if !known {
                        out.push_str(&format!(" xmlns:{prefix}=\""));
                        escape_into(ns, true, &mut out);
                        out.push('"');
                    }
                }
                _ => {}
            }
            for attr in &element.attrs {
                out.push(' ');
                out.push_str(&attr.name.qualified());
                out.push_str("=\"");
                escape_into(&attr.value, true, &mut out);
                out.push('"');
            }
            let parent = element.template_contents.unwrap_or(id);
            if self.first_child(parent).is_none() {
                let html = element.name.ns == Namespace::Html;
                out.push_str(match html {
                    true if is_void_element(&element.name.local) => " />",
                    true => "></",
                    false => "/>",
                });
                if html && !is_void_element(&element.name.local) {
                    out.push_str(&name(id, element));
                    out.push('>');
                }
                continue;
            }
            out.push('>');
            stack.push(Step::End(id));
            let start = stack.len();
            stack.extend(self.children(parent).map(|child| Step::Node(child, default.clone())));
            stack[start..].reverse();
        }
        out
    }

    fn serialize_html(&self, first: HtmlStep, purpose: Purpose) -> Result<String, NodeId> {
        let checked = purpose == Purpose::Check;
        let mut out = String::new();
        let mut stack = vec![first];
        let mut visited = 0;
        while let Some(step) = stack.pop() {
            match step {
                HtmlStep::Children(parent) => {
                    if checked {
                        // Template fragments are separate arena roots. Host-built links
                        // through them must still describe a finite tree.
                        visited += 1;
                    }
                    if checked && (visited > self.len() || self.invalid_text_children(parent)) {
                        return Err(parent);
                    }
                    self.push_html_children(parent, &mut stack);
                }
                HtmlStep::Node(node, raw_parent) => {
                    if checked
                        && match self.data(node) {
                            NodeData::ProcessingInstruction { target, data } => {
                                !target.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                                    || !target
                                        .bytes()
                                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                                    || target.eq_ignore_ascii_case("xml")
                                    || target.eq_ignore_ascii_case("xml-stylesheet")
                                    || data.contains(['>', '\0', '\r'])
                                    || data.starts_with([' ', '\t', '\n', '\x0c'])
                            }
                            NodeData::Comment(text) => {
                                text.starts_with('>')
                                    || text.starts_with("->")
                                    || text.contains("-->")
                                    || text.contains("--!>")
                                    || text.contains(['\0', '\r'])
                            }
                            NodeData::Text(text) => text.contains('\0') || (raw_parent && text.contains('\r')),
                            NodeData::Doctype(d) => {
                                !representable_doctype_name(&d.name)
                                    || !representable_identifier(&d.public_id)
                                    || !representable_identifier(&d.system_id)
                            }
                            _ => false,
                        }
                    {
                        return Err(node);
                    }
                    // The newline that a parser drops again is not what the standard gives a script.
                    let whole = purpose != Purpose::Script;
                    self.serialize_node(node, raw_parent, &mut out, &mut stack);
                    if whole && self.starts_with_newline(node) {
                        out.push('\n');
                    }
                }
                HtmlStep::EndTag(node) => {
                    if checked && self.is_html_element(node, "plaintext") {
                        // EOF closes this element and its ancestors. Any later node would
                        // instead become part of its text.
                        if stack.iter().any(|step| !matches!(step, HtmlStep::EndTag(_))) {
                            return Err(node);
                        }
                        break;
                    }
                    if let Some(element) = self.element(node) {
                        out.push_str("</");
                        out.push_str(&element.name.local);
                        out.push('>');
                    }
                }
            }
        }
        Ok(out)
    }

    /// Whether a parser would drop the first newline of what this element holds.
    fn starts_with_newline(&self, id: NodeId) -> bool {
        ["pre", "listing", "textarea"]
            .iter()
            .any(|name| self.is_html_element(id, name))
            && self
                .first_child(id)
                .and_then(|child| self.text(child))
                .is_some_and(|s| s.starts_with('\n'))
    }

    fn invalid_text_children(&self, parent: NodeId) -> bool {
        let Some(element) = self.element(parent) else {
            return false;
        };
        let name = element.name.local.as_str();
        if element.name.ns != Namespace::Html
            || !(is_raw_text_parent(name) || matches!(name, "noscript" | "title" | "textarea"))
        {
            return false;
        }
        let mut children = self.children(parent);
        let Some(child) = children.next() else { return false };
        let Some(text) = self.text(child) else { return true };
        // Adjacent text nodes coalesce on reparse. Refusing them here also handles
        // delimiters split between nodes without concatenating their contents.
        if children.next().is_some() || (name == "script" && text.contains("<!--")) {
            return true;
        }
        // The plaintext tokenizer reads every character through EOF, including end tags.
        if name == "plaintext" {
            return false;
        }
        // With scripting on, noscript reads even character references literally.
        if name == "noscript" && text.contains(['&', '<', '>', '\u{a0}', '\r']) {
            return true;
        }
        text.as_bytes().windows(name.len() + 3).any(|window| {
            window.starts_with(b"</")
                && window[2..2 + name.len()].eq_ignore_ascii_case(name.as_bytes())
                && matches!(
                    window[2 + name.len()],
                    b' ' | b'\t' | b'\n' | b'\r' | 0x0c | b'/' | b'>'
                )
        })
    }

    /// What `id` holds (a `template`'s contents for a template), to serialize next.
    fn push_html_children(&self, id: NodeId, stack: &mut Vec<HtmlStep>) {
        let raw = self
            .element(id)
            .is_some_and(|e| e.name.ns == Namespace::Html && is_raw_text_parent(&e.name.local));
        let parent = match self.element(id) {
            Some(Element {
                template_contents: Some(contents),
                ..
            }) => *contents,
            _ => id,
        };
        let start = stack.len();
        stack.extend(self.children(parent).map(|child| HtmlStep::Node(child, raw)));
        stack[start..].reverse();
    }

    /// One node: a leaf whole, an element's start tag, with its contents and end tag
    /// pushed to come next.
    fn serialize_node(&self, id: NodeId, raw_parent: bool, out: &mut String, stack: &mut Vec<HtmlStep>) {
        match self.data(id) {
            NodeData::Document | NodeData::DocumentFragment => stack.push(HtmlStep::Children(id)),
            NodeData::Doctype(doctype) => {
                out.push_str("<!DOCTYPE");
                let public = !doctype.public_id.is_empty() && representable_identifier(&doctype.public_id);
                let system = !doctype.system_id.is_empty() && representable_identifier(&doctype.system_id);
                if representable_doctype_name(&doctype.name) {
                    out.push(' ');
                    out.push_str(&doctype.name);
                } else if public || system {
                    out.push_str(" html");
                }
                if public {
                    out.push_str(" PUBLIC");
                    write_identifier(&doctype.public_id, out);
                }
                if system {
                    if !public {
                        out.push_str(" SYSTEM");
                    }
                    write_identifier(&doctype.system_id, out);
                }
                out.push('>');
            }
            NodeData::Text(text) => {
                if raw_parent {
                    out.push_str(text);
                } else {
                    escape_into(text, false, out);
                }
            }
            NodeData::ProcessingInstruction { target, data } => out.push_str(&format!("<?{target} {data}?>")),
            NodeData::Comment(text) => {
                out.push_str("<!--");
                out.push_str(text);
                out.push_str("-->");
            }
            NodeData::Element(element) => {
                let name = &element.name.local;
                out.push('<');
                out.push_str(name);
                for attr in &element.attrs {
                    out.push(' ');
                    out.push_str(&attr.name.qualified());
                    out.push_str("=\"");
                    escape_into(&attr.value, true, out);
                    out.push('"');
                }
                out.push('>');
                if element.name.ns == Namespace::Html && is_void_element(name) {
                    return;
                }
                stack.push(HtmlStep::EndTag(id));
                stack.push(HtmlStep::Children(id));
            }
        }
    }
}

/// What HTML is written for.
#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    Dump,
    /// Refuses what would not parse back to the same tree.
    Check,
    Script,
}

fn representable_doctype_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
}

fn representable_identifier(value: &str) -> bool {
    !(value.contains(['>', '\0', '\r']) || (value.contains('"') && value.contains('\'')))
}

fn write_identifier(value: &str, out: &mut String) {
    let quote = if value.contains('"') { '\'' } else { '"' };
    out.push(' ');
    out.push(quote);
    out.push_str(value);
    out.push(quote);
}

/// A step of [`Document::to_html`]'s walk.
enum HtmlStep {
    Children(NodeId),
    /// A node, and whether its parent's text is raw (`style`, `script`, ...).
    Node(NodeId, bool),
    /// An element's end tag, after everything it holds.
    EndTag(NodeId),
}

/// An attribute's name as html5lib-tests writes it: `xlink href` for an adjusted foreign
/// attribute, the local name otherwise.
fn dump_attr_name(name: &AttrName) -> String {
    match name.ns {
        Some(Namespace::XLink) => format!("xlink {}", name.local),
        Some(Namespace::Xml) => format!("xml {}", name.local),
        Some(Namespace::Xmlns) => format!("xmlns {}", name.local),
        _ => name.local.clone(),
    }
}

/// HTML's "escaping a string": `&` and U+00A0 always, `"` in attribute values; `<` and
/// `>` everywhere (in attribute values too, as the Living Standard now asks).
fn escape_into(text: &str, attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '\r' => out.push_str("&#13;"),
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}
