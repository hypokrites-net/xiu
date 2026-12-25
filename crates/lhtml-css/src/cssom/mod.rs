//! What CSSOM lets a host read and change, as Rust values. Nothing here knows a script engine or
//! a document: a host keeps the text that comes out where it belongs.

mod block;
mod media;
mod selector;
mod sheet;

pub use block::{Block, Context, is_value, property_names};
pub use media::{media_matches, media_queries};
pub use sheet::{Import, RuleId, RuleKind, Sheet, SheetError, is_keyframe_key};

/// A name as an identifier that reads back as the name (`CSS.escape`).
pub fn escape(name: &str) -> String {
    let mut out = String::new();
    crate::serialize::write_ident(&mut out, name);
    out
}
