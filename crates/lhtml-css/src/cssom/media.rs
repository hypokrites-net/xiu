//! Media query lists as text (CSSOM §4).

use crate::media::{MediaContext, is_query};
use crate::selectors::trim;
use crate::serialize::write_values;
use crate::syntax::{BlockKind, ComponentValue, Token, parse_component_values};

/// The queries of a list, each in its one form; one that cannot be read is `not all`.
pub fn media_queries(css: &str) -> Vec<String> {
    queries(&parse_component_values(css))
}

/// Whether a media query list holds. An empty one does.
pub fn media_matches(css: &str, media: &MediaContext) -> bool {
    crate::media::evaluate(&parse_component_values(css), media)
}

pub(super) fn queries(values: &[ComponentValue]) -> Vec<String> {
    if trim(values).is_empty() {
        return Vec::new();
    }
    let parts = values.split(|v| v.token() == Some(&Token::Comma)).map(trim);
    parts.map(query).collect()
}

fn query(values: &[ComponentValue]) -> String {
    if !is_query(values) {
        return "not all".into();
    }
    let parts: Vec<String> = values
        .iter()
        .filter(|v| !v.is_whitespace())
        .map(|value| match value {
            ComponentValue::Token(Token::Ident(word)) => word.to_ascii_lowercase(),
            ComponentValue::Block {
                kind: BlockKind::Paren,
                contents,
            } => format!("({})", feature(contents)),
            value => {
                let mut out = String::new();
                write_values(&mut out, std::slice::from_ref(value), false);
                out
            }
        })
        .collect();
    match &parts[..] {
        // Every medium is meant without a word for it.
        [all, and, features @ ..] if all == "all" && and == "and" => features.join(" "),
        parts => parts.join(" "),
    }
}

fn feature(contents: &[ComponentValue]) -> String {
    let mut out = String::new();
    let contents = trim(contents);
    let (name, value) = match contents {
        [ComponentValue::Token(Token::Ident(name)), rest @ ..] => (name.to_ascii_lowercase(), trim(rest)),
        _ => (String::new(), contents),
    };
    out.push_str(&name);
    match value {
        [] => {}
        [ComponentValue::Token(Token::Colon), value @ ..] => {
            out.push_str(": ");
            write_values(&mut out, trim(value), false);
        }
        value => {
            if !name.is_empty() {
                out.push(' ');
            }
            write_values(&mut out, value, false);
        }
    }
    out
}
