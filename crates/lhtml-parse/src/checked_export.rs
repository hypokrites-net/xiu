//! Checked HTML serialization uses the same parser as document loading.

use lhtml_dom::{Document, Element, Namespace, NodeData, NodeId};

use crate::{ParseOptions, parse_fragment_in_context, parse_text};

/// HTML export with delimiter checks and a structural reparse of the emitted text.
/// Import this trait to call `document.to_html_checked(id)`.
pub trait CheckedHtml {
    /// Export a document, or an element's contents for parsing in that element's context.
    /// Returns the offending node, or the context if reparsing changes the tree or hits a limit.
    fn to_html_checked(&self, id: NodeId) -> Result<String, NodeId>;
}

impl CheckedHtml for Document {
    fn to_html_checked(&self, id: NodeId) -> Result<String, NodeId> {
        let html = self.serialize_for_reparse(id)?;
        if html.contains('\0') {
            return Err(id);
        }
        let settings = self.tree_builder_options();
        let options = ParseOptions {
            tree_limits: settings.limits,
            iframe_srcdoc: settings.iframe_srcdoc,
            ..Default::default()
        };
        let url = self.url().clone();
        let (other, other_root, source_root) = if id == NodeId::DOCUMENT {
            // Always check HTML syntax, even if this document's URL ends in .xht.
            let parsed = parse_text(&html, url, &options).0;
            if parsed.tree_limit.is_some() || parsed.document.quirks_mode() != self.quirks_mode() {
                return Err(id);
            }
            (parsed.document, NodeId::DOCUMENT, id)
        } else {
            let context = self.element(id).ok_or(id)?;
            if !supported_element(context) {
                return Err(id);
            }
            let mut document = Document::new(url);
            document.set_quirks_mode(self.quirks_mode_of(id));
            let in_form =
                self.is_html_element(id, "form") || self.ancestors(id).any(|a| self.is_html_element(a, "form"));
            let parsed = parse_fragment_in_context(
                context.name.clone(),
                context.attrs.clone(),
                in_form,
                &html,
                document,
                &options,
            );
            if parsed.tree_limit.is_some() || (context.template_contents.is_some() && self.first_child(id).is_some()) {
                return Err(id);
            }
            (parsed.document, parsed.root, context.template_contents.unwrap_or(id))
        };
        compare_children(self, source_root, &other, other_root)?;
        Ok(html)
    }
}

// Compare reachable nodes and template fragments, independently of their arena indices.
// Comparing serialized strings or tree dumps would lose node boundaries.
fn compare_children(left: &Document, root: NodeId, right: &Document, other: NodeId) -> Result<(), NodeId> {
    let mut parents = vec![(root, other)];
    while let Some((parent, other_parent)) = parents.pop() {
        let mut actual = right.children(other_parent);
        for child in left.children(parent) {
            let peer = actual.next().ok_or(child)?;
            if !supported_child(left, parent, child) {
                return Err(child);
            }
            match (left.data(child), right.data(peer)) {
                (NodeData::Element(a), NodeData::Element(b)) => {
                    if a.name != b.name || a.attrs != b.attrs || !supported_element(a) {
                        return Err(child);
                    }
                    // The browser also consults its active formatting list and form pointer.
                    if matches!(a.name.local.as_str(), "a" | "form" | "nobr")
                        && left.ancestors(child).any(|id| left.is_html_element(id, &a.name.local))
                    {
                        return Err(child);
                    }
                    match (a.template_contents, b.template_contents) {
                        (Some(x), Some(y)) => parents.push((x, y)),
                        (None, None) => (),
                        _ => return Err(child),
                    }
                }
                (a, b) if a == b => (),
                _ => return Err(child),
            }
            parents.push((child, peer));
        }
        if actual.next().is_some() {
            return Err(parent);
        }
    }
    Ok(())
}

// These browser modes have rules beyond this parser's tree builder. Accept ordinary
// table structure, but never rely on a local reparse to detect browser foster parenting.
fn supported_child(doc: &Document, parent: NodeId, child: NodeId) -> bool {
    let Some(parent) = doc.element(parent) else { return true };
    let allowed: &[&str] = match parent.name.local.as_str() {
        "table" => &["caption", "colgroup", "thead", "tbody", "tfoot"],
        "colgroup" => &["col"],
        "thead" | "tbody" | "tfoot" => &["tr"],
        "tr" => &["td", "th"],
        "select" => &["option", "optgroup"],
        "optgroup" => &["option"],
        "option" => {
            return matches!(
                doc.data(child),
                NodeData::Text(_) | NodeData::Comment(_) | NodeData::ProcessingInstruction { .. }
            );
        }
        _ => return true,
    };
    match doc.data(child) {
        NodeData::Element(e) => allowed.contains(&e.name.local.as_str()),
        NodeData::Text(s) => s.bytes().all(|b| b.is_ascii_whitespace()),
        NodeData::Comment(_) | NodeData::ProcessingInstruction { .. } => true,
        _ => false,
    }
}

fn supported_element(element: &Element) -> bool {
    let name = element.name.local.as_str();
    // The fragment parser lacks the full foreign-content and frameset modes. A
    // declarative shadow root and a selectedcontent element also depend on browser
    // tree construction that this DOM does not represent.
    element.name.ns == Namespace::Html
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b':' | b'.'))
        && !matches!(name, "frameset" | "frame" | "selectedcontent" | "isindex" | "keygen")
        && !(name == "template" && element.attr("shadowrootmode").is_some())
}
