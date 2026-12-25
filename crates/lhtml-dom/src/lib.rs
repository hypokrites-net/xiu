//! The document tree that every other part of the page renderer reads.
//!
//! # What this crate owns
//!
//! - The nodes of one document, kept in an arena ([`Document`]) and addressed by [`NodeId`]:
//!   the document node, its DOCTYPE, elements (a namespace, a local name and attributes),
//!   text, comments, processing instructions and the fragments that hold a `template`'s contents.
//! - The document's [`QuirksMode`] (the parser chooses it from the DOCTYPE), its URL, its base URL
//!   (the first `<base href>`), its content type and its encoding's name.
//! - The mutations the tree builder needs ([`Document::append_child`],
//!   [`Document::insert_before`], [`Document::detach`], [`Document::move_children`],
//!   [`Document::append_text`], [`Document::add_missing_attributes`]) and traversal
//!   ([`Document::children`], [`Document::descendants`], [`Document::ancestors`]).
//! - The DOM standard's own changes with their checks ([`Document::insert_node`],
//!   [`Document::replace_node`], [`Document::adopt`], [`Document::clone_node`],
//!   [`Document::normalize`]) and further documents in the same arena
//!   ([`Document::create_document`]), for a host that changes the page.
//! - Two serializations for tests: the html5lib-tests tree dump ([`Document::dump`]) and
//!   HTML ([`Document::to_html`]).
//!
//! # What it must not do
//!
//! - Parse, style, lay out, paint or fetch: those are `lhtml-parse`, `lhtml-css`,
//!   `lhtml-layout`, `lhtml-paint` and `lhtml-resource`.
//! - Run script or keep anything for one: the page renderer has no JavaScript engine, so
//!   there are no event listeners, live collections or mutation observers here.
//! - Know how it will be drawn: the same tree can be laid out for a window or read for something
//!   else.

#![forbid(unsafe_code)]

mod document;
mod mutation;
mod node;
mod serialize;

pub use document::{Ancestors, Children, Descendants, Document, SheetText, TreeBuilderOptions, TreeLimits};
pub use mutation::TreeError;
pub use node::{AttrName, Attribute, Doctype, Element, Namespace, Node, NodeData, NodeId, QualName, QuirksMode};
pub use serialize::{is_raw_text_parent, is_void_element};
