//! Which elements have a style sheet, and its source, for a host that lets scripts change sheets
//! ([`lhtml_css::cssom::Sheet`]). The changed text goes into the document
//! ([`Document::set_sheet_text`]), and the next update shows it.

use lhtml_dom::{Document, NodeId};
use lhtml_resource::{Destination, MAX_FILE_BYTES, Resource, ResourceRequest, ResourceResolver, resolve_reference};
use url::{Position, Url};

use crate::{MAX_URL_BYTES, SheetEncoding, css_charset, encoding_label};

/// An element with a style sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetOwner<'a> {
    /// `<style>`: its text.
    Style,
    /// `<link rel=stylesheet>`, with the address it says.
    Link(&'a str),
}

/// Whether an element of the page has a style sheet, and where from.
pub fn sheet_owner(doc: &Document, node: NodeId) -> Option<SheetOwner<'_>> {
    let kind = doc.attr(node, "type").unwrap_or("").trim();
    if doc.is_html_element(node, "style") {
        return (kind.is_empty() || kind.eq_ignore_ascii_case("text/css")).then_some(SheetOwner::Style);
    }
    let essence = kind.split(';').next().unwrap_or_default().trim_ascii();
    let mut rel = doc.attr(node, "rel").unwrap_or("").split_ascii_whitespace();
    if !doc.is_html_element(node, "link")
        || !(kind.is_empty() || essence.eq_ignore_ascii_case("text/css"))
        || !rel.clone().any(|word| word.eq_ignore_ascii_case("stylesheet"))
        || rel.any(|word| word.eq_ignore_ascii_case("alternate"))
    {
        return None;
    }
    let href = doc.attr(node, "href").filter(|href| !href.trim_ascii().is_empty())?;
    Some(SheetOwner::Link(href))
}

/// A style sheet as its author wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetSource {
    pub css: String,
    /// The sheet's own address, or the document's base for a `<style>` element.
    pub base_url: Url,
}

/// The source of an element's style sheet. A linked one is asked of `resolver` again, since a
/// session keeps no text. Nothing for an element without a sheet, or when it cannot be had.
pub fn sheet_source(doc: &Document, node: NodeId, resolver: &dyn ResourceResolver) -> Option<SheetSource> {
    let href = match sheet_owner(doc, node)? {
        SheetOwner::Style => {
            return Some(SheetSource {
                css: doc.text_content(node),
                base_url: doc.base_url().clone(),
            });
        }
        SheetOwner::Link(href) => href,
    };
    if href.len() > MAX_URL_BYTES {
        return None;
    }
    let url = resolve_reference(doc.base_url(), href).ok()?;
    if url.as_str().len() > MAX_URL_BYTES {
        return None;
    }
    let request = ResourceRequest {
        url: url.clone(),
        destination: Destination::Style,
        initiator: Some(doc.url().clone()),
    };
    let resource = resolver.fetch_with_limit(&request, MAX_FILE_BYTES).ok()?;
    // As in Loading::supply_request, a provider may ignore the limit or drop the fragment.
    if resource.bytes.len() as u64 > MAX_FILE_BYTES
        || resource.url[..Position::AfterQuery] != url[..Position::AfterQuery]
        || !accepts_sheet(doc, &resource)
    {
        return None;
    }
    let named = doc.attr(node, "charset").and_then(encoding_label);
    let document = encoding_label(doc.encoding()).map(|encoding| encoding.output_encoding());
    let (css, _) = decode(&resource, named.or(document));
    Some(SheetSource {
        css: css.into_owned(),
        base_url: url,
    })
}

/// CSSOM §6.3.1: a response labelled with another MIME type is not CSS,
/// except for CORS-same-origin sheets in quirks mode. Fetch §4.1 gives
/// data URLs a basic response even though their URL origin is opaque.
/// Local providers can also supply bytes without transport metadata.
pub(crate) fn accepts_sheet(doc: &Document, resource: &Resource) -> bool {
    resource.media_type.as_deref().is_none_or(|mime| {
        let essence = mime.split(';').next().unwrap_or_default().trim_ascii();
        essence.eq_ignore_ascii_case("text/css")
            || (doc.quirks_mode() == lhtml_dom::QuirksMode::Quirks
                && (resource.url.scheme() == "data" || resource.url.origin() == doc.url().origin()))
    })
}

/// The text of a fetched sheet. `named` is the encoding of what asked for it.
pub(crate) fn decode(resource: &Resource, named: Option<SheetEncoding>) -> (std::borrow::Cow<'_, str>, SheetEncoding) {
    let fallback = resource
        .media_type
        .as_deref()
        .and_then(lhtml_parse::encoding::charset_from_content_type)
        .as_deref()
        .and_then(encoding_label)
        .or_else(|| css_charset(&resource.bytes))
        .or(named)
        .unwrap_or(encoding_rs::UTF_8);
    // decode honors a BOM before any fallback, including a transport label.
    let (text, encoding, _) = fallback.decode(&resource.bytes);
    (text, encoding)
}
