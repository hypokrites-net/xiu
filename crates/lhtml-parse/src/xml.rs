//! Non-validating XML 1.0 + Namespaces in XML document reader.
//! Every node goes directly into the shared arena. No HTML error recovery,
//! tokenization of raw text, implicit elements or quirks-mode selection.

mod names;
mod syntax;
mod values;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use lhtml_dom::{Document, Namespace, NodeId, QualName, TreeBuilderOptions};
use url::Url;

use super::{
    Confidence, MAX_TREE_DEPTH, ParseError, ParseErrorCode, ParseOptions, Parsed, ParsedFragment, SourcePosition,
    TreeLimit,
};
use names::Names;
use syntax::{Cursor, character};
use values::{MAX_REFERENCES, Values};

use crate::{MAX_ATTRIBUTES_PER_TAG, MIN_TOKEN_BUFFER_BYTES, input};
const MAX_ATTRIBUTES: usize = 262_144;

enum Error {
    Syntax,
    Limit(TreeLimit),
}

impl From<TreeLimit> for Error {
    fn from(limit: TreeLimit) -> Self {
        Self::Limit(limit)
    }
}

type Result<T> = std::result::Result<T, Error>;

/// Decode an XML entity without HTML's meta prescan or replacement characters.
fn encoding(bytes: &[u8], media: &str, options: &ParseOptions) -> Result<(&'static Encoding, usize)> {
    if let Some(pair) = Encoding::for_bom(bytes) {
        return Ok(pair);
    }
    if let Some(enc) = options.override_encoding {
        return Ok((enc, 0));
    }
    if let Some(label) = super::encoding::charset_from_content_type(media) {
        return Ok((
            Encoding::for_label_no_replacement(label.as_bytes()).ok_or(Error::Syntax)?,
            0,
        ));
    }
    if bytes.starts_with(b"\0<\0?") {
        return Ok((UTF_16BE, 0));
    }
    if bytes.starts_with(b"<\0?\0") {
        return Ok((UTF_16LE, 0));
    }
    // For ASCII-compatible encodings the declaration is itself ASCII.
    if bytes.starts_with(b"<?xml")
        && let Some(end) = bytes.iter().position(|&b| b == b'>')
    {
        let prefix = std::str::from_utf8(&bytes[..=end]).map_err(|_| Error::Syntax)?;
        if let Some(label) = Cursor(prefix).declaration()? {
            return Ok((
                Encoding::for_label_no_replacement(label.as_bytes()).ok_or(Error::Syntax)?,
                0,
            ));
        }
    }
    Ok((UTF_8, 0))
}

// Inspect only the document element's own binding. Namespace strings in
// comments, scripts and descendants do not count.
fn xhtml_root(mut input: Cursor<'_>, html_media: bool) -> Result<bool> {
    input.declaration()?;
    loop {
        input.skip();
        if input.take("<?") {
            input.instruction()?;
        } else if input.take("<!--") {
            input.comment()?;
        } else if input.take("<!DOCTYPE") {
            input.doctype()?;
        } else {
            break;
        }
    }
    input.expect("<")?;
    let root = input.name()?;
    let prefix = root.split_once(':').map(|(p, _)| p);
    let html_root = html_media && root.eq_ignore_ascii_case("html");
    let mut binding = None;
    while input.skip() && !input.0.starts_with(['>', '/']) {
        let key = input.name()?;
        let value = input.value()?;
        if prefix.map_or(key == "xmlns", |p| key.strip_prefix("xmlns:") == Some(p)) {
            binding = Some(value);
            if !html_root {
                break;
            }
        }
    }
    // HTML §13.1.2, §13.2: xmlns is inert on an HTML start tag served
    // as text/html. Preserve the XML probe for XML-only root syntax
    // (e.g. a qualified name or an empty-element tag) and untyped input.
    if html_root && input.0.starts_with('>') {
        return Ok(false);
    }
    let Some(value) = binding else { return Ok(false) };
    let mut probe = Values {
        remaining: Namespace::Html.url().len(),
        references: MAX_REFERENCES,
        xhtml: false,
    };
    Ok(probe.decode(value, true)? == Namespace::Html.url())
}

/// Parse the pseudo-attributes of an xml-stylesheet PI without expanding DTD entities.
pub fn xml_stylesheet(data: &str) -> Option<std::collections::BTreeMap<&str, String>> {
    let mut fields = std::collections::BTreeMap::new();
    let mut input = Cursor(data);
    let mut values = Values {
        remaining: data.len(),
        references: MAX_REFERENCES,
        xhtml: false,
    };
    input.skip();
    while !input.0.is_empty() {
        let name = input.name().ok()?;
        let value = values.decode(input.value().ok()?, true).ok()?;
        if fields.len() >= MAX_ATTRIBUTES_PER_TAG
            || fields.insert(name, value).is_some()
            || (!input.skip() && !input.0.is_empty())
        {
            return None;
        }
    }
    Some(fields)
}

fn generic_path(url: &Url) -> bool {
    url.path()
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("xml"))
}
fn xhtml_path(url: &Url) -> bool {
    url.path()
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("xht") || ext.eq_ignore_ascii_case("xhtml"))
}

pub(super) fn try_parse_str(text: &str, url: &Url, options: &ParseOptions) -> Option<Parsed> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if generic_path(url) {
        return Some(parse_decoded(text, "application/xml", url, options, None, false));
    }
    if !(xhtml_path(url) || (text.contains("xmlns") && xhtml_root(Cursor(text), false).unwrap_or(false))) {
        return None;
    }
    Some(parse_decoded(text, "application/xhtml+xml", url, options, None, false))
}

pub(super) fn try_parse(bytes: &[u8], media: &str, url: &Url, options: &ParseOptions) -> Option<Parsed> {
    try_parse_with(bytes, media, url, options, input::decode_without_bom)
}

fn try_parse_with(
    bytes: &[u8],
    media: &str,
    url: &Url,
    options: &ParseOptions,
    decode_body: impl FnOnce(&[u8], &'static Encoding) -> (String, bool),
) -> Option<Parsed> {
    let essence = media.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let by_type = matches!(
        essence.as_str(),
        "application/xhtml+xml" | "application/xml" | "text/xml"
    );
    let explicit = by_type || generic_path(url) || xhtml_path(url);
    // The 'x' in xmlns is present even in UTF-16. Looking for the whole
    // ASCII token would skip BOM-less UTF-16 selected by transport or signature.
    if !explicit && !bytes.contains(&b'x') {
        return None;
    }
    let decision = encoding(bytes, media, options);
    let media = if by_type {
        &essence
    } else if generic_path(url) {
        "application/xml"
    } else {
        "application/xhtml+xml"
    };
    let (enc, skip) = decision.as_ref().copied().unwrap_or((UTF_8, 0));
    let (decoded, malformed) = decode_body(&bytes[skip..], enc);
    if !explicit && !xhtml_root(Cursor(&decoded), essence == "text/html").unwrap_or(false) {
        return None;
    }
    Some(parse_decoded(
        &decoded,
        media,
        url,
        options,
        Some(enc),
        malformed || decision.is_err(),
    ))
}

/// Text inside an element of an XML document, with the namespaces declared around it.
pub(super) fn parse_contents(
    document: &Document,
    context: NodeId,
    text: &str,
    url: &Url,
    options: &ParseOptions,
) -> Option<ParsedFragment> {
    let mut declared = std::collections::BTreeMap::new();
    for id in std::iter::once(context).chain(document.ancestors(context)) {
        let Some(element) = document.element(id) else { break };
        let own = (document.prefix(id).unwrap_or("").to_owned(), element.name.ns.url());
        let attrs = element
            .attrs
            .iter()
            .filter(|attr| attr.name.ns == Some(Namespace::Xmlns));
        let others = attrs.map(|attr| match attr.name.prefix {
            Some(_) => (attr.name.local.clone(), &*attr.value),
            None => (String::new(), &*attr.value),
        });
        for (prefix, ns) in std::iter::once(own).chain(others) {
            declared.entry(prefix).or_insert(ns);
        }
    }
    let mut source = String::from("<x");
    for (prefix, ns) in declared {
        if matches!(&*prefix, "xml" | "xmlns") || (!prefix.is_empty() && ns.is_empty()) {
            continue;
        }
        source.push_str(if prefix.is_empty() { " xmlns" } else { " xmlns:" });
        source.push_str(&prefix);
        source.push_str("=\"");
        for ch in ns.chars() {
            match ch {
                '&' => source.push_str("&amp;"),
                '<' => source.push_str("&lt;"),
                '"' => source.push_str("&quot;"),
                '\t' => source.push_str("&#9;"),
                '\n' => source.push_str("&#10;"),
                '\r' => source.push_str("&#13;"),
                ch => source.push(ch),
            }
        }
        source.push('"');
    }
    source.push('>');
    source.push_str(text);
    source.push_str("</x>");
    let parsed = parse_decoded(&source, document.content_type_of(context), url, options, None, false);
    let root = parsed.document.document_element();
    if parsed.xml_error && parsed.tree_limit.is_none() {
        return None;
    }
    Some(ParsedFragment {
        root: root.unwrap_or(NodeId::DOCUMENT),
        document: parsed.document,
        errors: parsed.errors,
        errors_dropped: parsed.errors_dropped,
        tree_limit: parsed.tree_limit,
    })
}

fn parse_decoded(
    decoded: &str,
    media: &str,
    url: &Url,
    options: &ParseOptions,
    enc: Option<&'static Encoding>,
    malformed: bool,
) -> Parsed {
    let text = input::normalized(decoded);
    let mut reader = Reader {
        input: Cursor(&text),
        doc: Document::new(url.clone()),
        open: Vec::new(),
        names: Names::default(),
        values: Values {
            remaining: options.tree_limits.max_text_bytes,
            references: MAX_REFERENCES,
            xhtml: false,
        },
        nodes: options.tree_limits.max_nodes.saturating_sub(1),
        attributes: MAX_ATTRIBUTES,
        name_bytes: options.tree_limits.max_text_bytes.max(MIN_TOKEN_BUFFER_BYTES),
        depth_limit: options.xml_depth_limit.min(MAX_TREE_DEPTH),
    };
    let outcome = if malformed {
        Err(Error::Syntax)
    } else if let Some(offset) = text.find(|c: char| !character(c)) {
        reader.input = Cursor(&text[offset..]);
        Err(Error::Syntax)
    } else {
        reader.read(enc)
    };
    let xml_error = outcome.is_err();
    let mut errors = Vec::new();
    let mut tree_limit = None;
    let mut doc = match outcome {
        Ok(()) => reader.doc,
        Err(err) => {
            let consumed = &text[..text.len() - reader.input.0.len()];
            let message = match err {
                Error::Syntax => "XML parsing error",
                Error::Limit(limit) => {
                    tree_limit = Some(limit);
                    "XML parser limit reached"
                }
            };
            if options.max_errors > 0 {
                let line = consumed.bytes().filter(|&b| b == b'\n').count() + 1;
                let column = consumed.rsplit('\n').next().unwrap().chars().count() + 1;
                errors.push(ParseError {
                    position: SourcePosition {
                        line: line as u32,
                        column: column as u32,
                    },
                    code: ParseErrorCode::TreeConstruction(message.into()),
                });
            }
            error_document(url, options)
        }
    };
    let encoding = enc.unwrap_or(UTF_8);
    doc.set_encoding(encoding.name());
    doc.set_content_type(media);
    doc.set_tree_builder_options(TreeBuilderOptions {
        limits: options.tree_limits,
        iframe_srcdoc: options.iframe_srcdoc,
    });
    Parsed {
        document: doc,
        xml_error,
        errors,
        errors_dropped: usize::from(xml_error && options.max_errors == 0),
        tree_limit,
        encoding,
        confidence: if enc.is_some() {
            Confidence::Certain
        } else {
            Confidence::Irrelevant
        },
    }
}

// Never expose an authored prefix, base URL or stylesheet on failure. Even
// the fixed replacement observes the caller's arena capacity.
fn error_document(url: &Url, options: &ParseOptions) -> Document {
    const MESSAGE: &str = "XML parsing error";
    let mut doc = Document::new(url.clone());
    if options.tree_limits.max_nodes >= 4 && options.tree_limits.max_text_bytes >= MESSAGE.len() {
        let root = doc.create_element(QualName::html("html"), vec![]);
        let body = doc.create_element(QualName::html("body"), vec![]);
        doc.append_child(NodeId::DOCUMENT, root);
        doc.append_child(root, body);
        doc.append_text(body, MESSAGE);
    }
    doc
}

struct Open<'a> {
    name: &'a str,
    parent: NodeId,
    mark: usize,
}

struct Reader<'a> {
    input: Cursor<'a>,
    doc: Document,
    open: Vec<Open<'a>>,
    names: Names<'a>,
    values: Values,
    nodes: usize,
    attributes: usize,
    // Element names have their own budget so short names do not consume the
    // caller's existing allowance for text and attribute values.
    name_bytes: usize,
    depth_limit: usize,
}

impl<'a> Reader<'a> {
    fn parent(&self) -> NodeId {
        self.open.last().map_or(NodeId::DOCUMENT, |o| o.parent)
    }

    fn reserve(&mut self, count: usize) -> Result<()> {
        self.nodes = self.nodes.checked_sub(count).ok_or(TreeLimit::Nodes)?;
        Ok(())
    }

    fn text(&mut self, data: &str) -> Result<()> {
        if !data.is_empty() {
            let parent = self.parent();
            if self.doc.last_child(parent).and_then(|n| self.doc.text(n)).is_none() {
                self.reserve(1)?;
            }
            self.doc.append_text(parent, data);
        }
        Ok(())
    }

    fn read(&mut self, enc: Option<&Encoding>) -> Result<()> {
        if let (Some(label), Some(enc)) = (self.input.declaration()?, enc) {
            let declared = Encoding::for_label_no_replacement(label.as_bytes()).ok_or(Error::Syntax)?;
            if declared != enc && !(label.eq_ignore_ascii_case("UTF-16") && enc == UTF_16BE) {
                return Err(Error::Syntax);
            }
        }
        let mut doctype = false;
        let mut root = false;
        while !self.input.0.is_empty() {
            let outside = self.open.is_empty();
            if self.input.take("<!--") {
                let data = self.input.comment()?;
                self.reserve(1)?;
                self.values.charge(data.len())?;
                let id = self.doc.create_comment(data);
                self.doc.append_child(self.parent(), id);
            } else if self.input.take("<?") {
                let (target, data) = self.input.instruction()?;
                self.reserve(1)?;
                self.values.charge(target.len() + data.len())?;
                let id = self.doc.create_processing_instruction(target.into(), data.into());
                self.doc.append_child(self.parent(), id);
            } else if self.input.take("<!DOCTYPE") {
                if root || doctype {
                    return Err(Error::Syntax);
                }
                doctype = true;
                self.reserve(1)?;
                let d = self.input.doctype()?;
                self.values
                    .charge(d.name.len() + d.public_id.len() + d.system_id.len())?;
                self.values.xhtml = values::local_subset(d.public_id);
                let id = self.doc.create_doctype(lhtml_dom::Doctype {
                    name: d.name.into(),
                    public_id: d.public_id.into(),
                    system_id: d.system_id.into(),
                });
                self.doc.append_child(NodeId::DOCUMENT, id);
            } else if self.input.take("<![CDATA[") {
                if outside {
                    return Err(Error::Syntax);
                }
                let data = self.input.until("]]>")?;
                self.values.charge(data.len())?;
                self.text(data)?;
            } else if self.input.take("</") {
                let open = self.open.pop().ok_or(Error::Syntax)?;
                if open.name != self.input.name()? {
                    return Err(Error::Syntax);
                }
                self.input.skip();
                self.input.expect(">")?;
                self.names.restore(open.mark);
            } else if self.input.take("<") {
                if outside && root {
                    return Err(Error::Syntax);
                }
                self.start()?;
                root = true;
            } else if outside {
                if !self.input.skip() {
                    return Err(Error::Syntax);
                }
            } else {
                let rest = self.input.0;
                let n = rest.find('<').unwrap_or(rest.len());
                let value = self.values.decode(&rest[..n], false)?;
                self.input.0 = &rest[n..];
                self.text(&value)?;
            }
        }
        if !root || !self.open.is_empty() {
            return Err(Error::Syntax);
        }
        // Traverse the connected tree only. Bases in template contents are inert.
        if let Some(href) = self
            .doc
            .descendants(NodeId::DOCUMENT)
            .filter(|&id| self.doc.is_html_element(id, "base"))
            .find_map(|id| self.doc.attr(id, "href"))
            && let Ok(base) = self.doc.url().join(href)
            && !matches!(base.scheme(), "data" | "javascript")
        {
            self.doc.set_base_url(base);
        }
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        if self.open.len() >= self.depth_limit {
            return Err(TreeLimit::Depth.into());
        }
        self.reserve(1)?;
        let name = self.input.name()?;
        self.name_bytes = self.name_bytes.checked_sub(name.len()).ok_or(TreeLimit::TextBytes)?;
        let mark = self.names.mark();
        let mut raw = Vec::new();
        let empty = loop {
            let separated = self.input.skip();
            if self.input.take("/>") {
                break true;
            }
            if self.input.take(">") {
                break false;
            }
            if !separated {
                return Err(Error::Syntax);
            }
            if raw.len() >= MAX_ATTRIBUTES_PER_TAG {
                return Err(TreeLimit::Attributes.into());
            }
            self.attributes = self.attributes.checked_sub(1).ok_or(TreeLimit::Attributes)?;
            let key = self.input.name()?;
            self.values.charge(key.len())?;
            let value = self.values.decode(self.input.value()?, true)?;
            raw.push((key, value));
        };
        let (expanded, attrs) = self.names.expand(name, raw)?;
        if expanded.ns == Namespace::Html && expanded.local == "template" {
            self.reserve(1)?;
        }
        let id = self.doc.create_element(expanded, attrs);
        if let Some((prefix, _)) = name.split_once(':') {
            self.doc.set_prefix(id, prefix);
        }
        self.doc.append_child(self.parent(), id);
        if empty {
            self.names.restore(mark);
        } else {
            let parent = self.doc.element(id).unwrap().template_contents.unwrap_or(id);
            self.open.push(Open { name, parent, mark });
        }
        Ok(())
    }
}
