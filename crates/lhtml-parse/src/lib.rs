//! The HTML tree builder and a separate non-fetching XML document parser.
//!
//! # What this crate owns
//!
//! - Turning a document's bytes, its media type and its URL into an `lhtml-dom`
//!   [`Document`]: the encoding sniffing algorithm ([`encoding`]: BOM, the transport
//!   layer's `charset`, the `<meta>` prescan, a default), decoding with `encoding_rs`,
//!   input preprocessing ([`input`]), the tokenizer ([`tokenizer`]) and tree construction
//!   ([`tree_builder`]).
//! - The document's quirks mode, chosen from its DOCTYPE ([`quirks`]): there is no parser
//!   per HTML version, so a page written to HTML 3.2 and one written to the Living Standard
//!   go through the same code, and the DOCTYPE picks quirks, limited-quirks or no-quirks.
//! - Parse errors, collected and returned with the document ([`ParseError`]). HTML recovers
//!   from errors. A malformed XML input yields a replacement document.
//!
//! # What it must not do
//!
//! - Run or keep script: there is no script engine, so the scripting flag is always off
//!   ([`SCRIPTING`]): `<script>` contents are kept as text and never run, and `<noscript>` contents
//!   are parsed as markup, as in a browser with scripting turned off.
//! - Fetch anything (that is the engine's, through `lhtml-resource`), or style, lay out or
//!   paint.
//!
//! # Parser coverage
//!
//! Documents and fragments share the tokenizer and tree builder. They support the named
//! character reference table, script data escapes, table insertion modes, template contents
//! and active formatting reconstruction.

#![forbid(unsafe_code)]

mod checked_export;
pub use checked_export::CheckedHtml;

pub mod encoding;
mod entities;
mod errors;
pub mod input;
pub mod quirks;
pub mod tokenizer;
pub mod tree_builder;
mod xml;
pub use xml::xml_stylesheet;

pub use encoding::{Confidence, EncodingDecision, EncodingSniffer, EncodingSource, WhatwgSniffer};
pub use errors::{ParseError, ParseErrorCode, SourcePosition};
pub use lhtml_dom::{Document, NodeId, QualName, QuirksMode, TreeLimits};
pub use tree_builder::MAX_TREE_DEPTH;

use encoding_rs::Encoding;
use url::Url;

use crate::tokenizer::{Token, Tokenizer};
use crate::tree_builder::{TreeBuilder, TreeBuilderOptions, fragment_tokenizer_state};

/// The parser's scripting flag. The page renderer has no script engine, so it is always
/// off: `<noscript>` is parsed as markup and rendered, `<script>` is kept as text.
pub const SCRIPTING: bool = false;

/// How to parse.
#[derive(Clone, Debug)]
pub struct ParseOptions {
    /// The encoding used when neither a BOM, the transport layer nor the `<meta>` prescan
    /// names one: HTML's "implementation-defined or user-specified default". windows-1252
    /// (the standard's suggestion for most locales, and what pages from HTML's first
    /// versions were mostly written in) unless the caller knows better.
    pub default_encoding: &'static Encoding,
    /// An encoding the user chose, used whatever the document says (a BOM still wins, as
    /// the standard has it).
    pub override_encoding: Option<&'static Encoding>,
    /// Whether the document is an `iframe` `srcdoc` document, which is never in quirks mode.
    pub iframe_srcdoc: bool,
    /// The most parse errors kept; the rest are only counted ([`Parsed::errors_dropped`]).
    pub max_errors: usize,
    /// Arena limits enforced during tree construction.
    pub tree_limits: TreeLimits,
    /// Optional tighter nesting bound for XML image consumers.
    pub xml_depth_limit: usize,
}

/// The first insertion the parser could not fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeLimit {
    Nodes,
    TextBytes,
    Depth,
    Attributes,
    References,
}

// Bound per-element scans independently of the aggregate arena limits.
const MAX_ATTRIBUTES_PER_TAG: usize = 4096;
// Leave room for syntax the tree may discard even when the arena's text quota is small.
const MIN_TOKEN_BUFFER_BYTES: usize = 4096;

impl Default for ParseOptions {
    fn default() -> Self {
        ParseOptions {
            default_encoding: encoding_rs::WINDOWS_1252,
            override_encoding: None,
            iframe_srcdoc: false,
            max_errors: 1000,
            tree_limits: TreeLimits::default(),
            xml_depth_limit: MAX_TREE_DEPTH,
        }
    }
}

/// A parsed document and what the parse learned on the way.
#[derive(Clone, Debug)]
pub struct Parsed {
    pub document: Document,
    /// XML parsing failed and the entire input was replaced by an error document.
    pub xml_error: bool,
    /// The parse errors, in the order they were found (at most
    /// [`ParseOptions::max_errors`]).
    pub errors: Vec<ParseError>,
    /// How many more parse errors were found than were kept.
    pub errors_dropped: usize,
    /// Why tree construction stopped early, independent of the parse error retention limit.
    pub tree_limit: Option<TreeLimit>,
    /// The encoding the bytes were decoded with.
    pub encoding: &'static Encoding,
    /// How sure the parser was of it.
    pub confidence: Confidence,
}

/// Parses a document's bytes, given its media type (`text/html; charset=utf-8`; the
/// `charset` parameter is the transport layer's encoding) and its URL, which is its base URL
/// until a `<base href>` says otherwise. Parse errors are dropped; [`parse`] keeps them.
pub fn parse_document(bytes: &[u8], content_type: &str, base_url: Url) -> Document {
    parse(bytes, content_type, base_url, &ParseOptions::default()).document
}

/// Select XML by media type, XHTML extension or root namespace. Keep the
/// encoding decision and diagnostics from the selected parser.
pub fn parse(bytes: &[u8], content_type: &str, base_url: Url, options: &ParseOptions) -> Parsed {
    if let Some(parsed) = xml::try_parse(bytes, content_type, &base_url, options) {
        return parsed;
    }
    parse_html(bytes, content_type, base_url, options)
}

/// Force the HTML syntax, even for a URL that would normally select XML.
/// When the encoding was a guess (the prescan's or the default: a tentative confidence) and
/// a `<meta>` the prescan did not reach names another, the standard's "change the encoding"
/// applies: the bytes are parsed again with that encoding, now certain.
pub fn parse_html(bytes: &[u8], content_type: &str, base_url: Url, options: &ParseOptions) -> Parsed {
    let transport = encoding::charset_from_content_type(content_type);
    let sniffer = WhatwgSniffer {
        default: options.default_encoding,
        override_encoding: options.override_encoding,
    };
    let decision = sniffer.sniff(bytes, transport.as_deref());
    let text = input::decode(bytes, decision.encoding);
    let (mut parsed, request) = parse_text(&text, base_url.clone(), options);
    parsed.encoding = decision.encoding;
    parsed.confidence = decision.confidence;
    let utf16 = decision.encoding == encoding_rs::UTF_16BE || decision.encoding == encoding_rs::UTF_16LE;
    if decision.confidence == Confidence::Tentative && !utf16 {
        match request {
            Some(new) if new != decision.encoding => {
                let text = input::decode(bytes, new);
                parsed = parse_text(&text, base_url, options).0;
                parsed.encoding = new;
                parsed.confidence = Confidence::Certain;
            }
            // the same encoding: now certain
            Some(_) => parsed.confidence = Confidence::Certain,
            None => {}
        }
    }
    let name = parsed.encoding.name();
    parsed.document.set_encoding(name);
    parsed
}

/// Parses already decoded text, selecting XML by extension or root binding.
/// The encoding declaration does not cause a second decode.
pub fn parse_str(text: &str, base_url: Url, options: &ParseOptions) -> Parsed {
    xml::try_parse_str(text, &base_url, options).unwrap_or_else(|| parse_text(text, base_url, options).0)
}

/// A parsed fragment ([`parse_fragment`]).
#[derive(Clone, Debug)]
pub struct ParsedFragment {
    /// The document the fragment was parsed into: its root `html` element holds the
    /// fragment.
    pub document: Document,
    /// The fragment's parent (the fragment is its children). If its scaffold exceeds the
    /// node limit, this is the empty document node.
    pub root: NodeId,
    pub errors: Vec<ParseError>,
    pub errors_dropped: usize,
    /// Why tree construction stopped early, independent of the parse error retention limit.
    pub tree_limit: Option<TreeLimit>,
}

/// Parses text as the contents of a `context` element (the HTML fragment parsing
/// algorithm, 13.4; html5lib-tests' `#document-fragment` cases): the tokenizer starts in
/// the context's state (RCDATA in `title`, RAWTEXT in `style`, ...), the insertion mode is
/// reset from it (running the table and template modes in fragments), and the result is the
/// root element's children. The context is a detached element in no-quirks mode; a `form`
/// context sets the parser's form pointer, while any other context is parsed outside any
/// `form`.
pub fn parse_fragment(context: QualName, text: &str, base_url: Url, options: &ParseOptions) -> ParsedFragment {
    parse_fragment_in_context(context, Vec::new(), false, text, Document::new(base_url), options)
}

/// Parses `text` as what an element of `document` is to hold (`innerHTML`): in an HTML document the HTML fragment
/// parsing algorithm with this context, its attributes, its document's quirks mode and the form around it; in an XML
/// document an XML parser that knows the namespaces declared around the context. `None` when the XML is malformed.
/// A `context` that is no element parses as inside a `body`.
pub fn parse_contents(
    document: &Document,
    context: NodeId,
    text: &str,
    options: &ParseOptions,
) -> Option<ParsedFragment> {
    let base = document.base_url_of(context).clone();
    if !document.in_html_document(context) {
        return xml::parse_contents(document, context, text, &base, options);
    }
    let is_form = |id| document.is_html_element(id, "form");
    let in_form = is_form(context) || document.ancestors(context).any(is_form);
    let (name, attrs) = match document.element(context) {
        Some(element) => (element.name.clone(), element.attrs.clone()),
        None => (QualName::html("body"), Vec::new()),
    };
    let mut parsed = Document::new(base);
    parsed.set_quirks_mode(document.quirks_mode_of(context));
    Some(parse_fragment_in_context(name, attrs, in_form, text, parsed, options))
}

fn parse_fragment_in_context(
    context: QualName,
    attrs: Vec<lhtml_dom::Attribute>,
    in_form: bool,
    text: &str,
    document: Document,
    options: &ParseOptions,
) -> ParsedFragment {
    let state = fragment_tokenizer_state(&context);
    let builder_options = TreeBuilderOptions {
        iframe_srcdoc: options.iframe_srcdoc,
        limits: options.tree_limits,
    };
    let builder = TreeBuilder::fragment_in_context(document, builder_options, context, attrs, in_form);
    let root = builder.fragment_root().unwrap_or(NodeId::DOCUMENT);
    let (parsed, _) = run(builder, text, state, options);
    ParsedFragment {
        document: parsed.document,
        root,
        errors: parsed.errors,
        errors_dropped: parsed.errors_dropped,
        tree_limit: parsed.tree_limit,
    }
}

/// A document from text, and the encoding a `<meta>` asked for.
fn parse_text(text: &str, base_url: Url, options: &ParseOptions) -> (Parsed, Option<&'static Encoding>) {
    let builder_options = TreeBuilderOptions {
        iframe_srcdoc: options.iframe_srcdoc,
        limits: options.tree_limits,
    };
    let builder = TreeBuilder::new(Document::new(base_url), builder_options);
    run(builder, text, tokenizer::TokenizerState::Data, options)
}

/// The tokenizer feeding the tree builder, one token at a time, each answer (a state, the
/// CDATA hook) applied before the next token is read.
fn run(
    mut builder: TreeBuilder,
    text: &str,
    state: tokenizer::TokenizerState,
    options: &ParseOptions,
) -> (Parsed, Option<&'static Encoding>) {
    let preprocessed = input::normalized(text);
    let mut tokenizer = Tokenizer::borrowed(
        &preprocessed,
        options.tree_limits.max_text_bytes.max(MIN_TOKEN_BUFFER_BYTES),
    );
    tokenizer.set_state(state);
    tokenizer.errors.set_limit(options.max_errors);
    builder.errors.set_limit(options.max_errors);
    while builder.limit_reached().is_none() {
        tokenizer.set_cdata_allowed(builder.adjusted_current_node_is_foreign());
        let Some(token) = tokenizer.next_token_with_attribute_budget(builder.remaining_text_bytes()) else {
            builder.attribute_budget_exhausted(tokenizer.position());
            break;
        };
        let at_end = token == Token::Eof;
        if let Some(state) = builder.process(token, tokenizer.position()) {
            tokenizer.set_state(state);
        }
        if at_end {
            break;
        }
    }
    let request = builder.encoding_request();
    let tree_limit = builder.limit_reached();
    let dropped = tokenizer.errors.dropped + builder.errors.dropped;
    let (document, mut errors) = builder.finish();
    let mut all = tokenizer.take_errors();
    all.append(&mut errors);
    all.sort_by_key(|e| e.position);
    let errors_dropped = dropped + all.len().saturating_sub(options.max_errors);
    all.truncate(options.max_errors);
    let parsed = Parsed {
        document,
        xml_error: false,
        errors: all,
        errors_dropped,
        tree_limit,
        encoding: encoding_rs::UTF_8,
        confidence: Confidence::Irrelevant,
    };
    (parsed, request)
}
