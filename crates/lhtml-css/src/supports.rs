//! `@supports` conditions (CSS Conditional 3 and 4): declarations the property registry
//! reads, `selector()` the selector parser reads, `not`, `and` and `or`. Anything else in
//! parentheses is `<general-enclosed>` and false; a prelude that does not parse is false.

use lhtml_dom::QuirksMode;

use crate::selectors::parse_selector_list;
use crate::stylesheet::parse_declaration;
use crate::syntax::{BlockKind, ComponentValue, Token};

/// Whether an `@supports` prelude holds.
pub fn evaluate(prelude: &[ComponentValue]) -> bool {
    condition(prelude).unwrap_or(false)
}

fn ident(value: &ComponentValue) -> Option<&str> {
    match value {
        ComponentValue::Token(Token::Ident(name)) => Some(name),
        _ => None,
    }
}

/// `None` when the condition does not parse.
fn condition(values: &[ComponentValue]) -> Option<bool> {
    let parts: Vec<_> = values.iter().filter(|v| !v.is_whitespace()).collect();
    let (first, rest) = parts.split_first()?;
    if ident(first).is_some_and(|n| n.eq_ignore_ascii_case("not")) {
        let [operand] = rest else { return None };
        return in_parens(operand).map(|b| !b);
    }
    let mut result = in_parens(first)?;
    let mut operator: Option<&str> = None;
    let mut rest = rest.iter();
    while let Some(op) = rest.next() {
        let op = ident(op)?;
        let op = if op.eq_ignore_ascii_case("and") {
            "and"
        } else if op.eq_ignore_ascii_case("or") {
            "or"
        } else {
            return None;
        };
        // `and` and `or` do not mix without parentheses
        if operator.is_some_and(|o| o != op) {
            return None;
        }
        operator = Some(op);
        let value = in_parens(rest.next()?)?;
        result = if op == "and" { result && value } else { result || value };
    }
    Some(result)
}

fn in_parens(value: &ComponentValue) -> Option<bool> {
    match value {
        ComponentValue::Block {
            kind: BlockKind::Paren,
            contents,
        } => Some(condition(contents).unwrap_or_else(|| declaration(contents))),
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("selector") => Some(selector(args)),
        // <general-enclosed>
        ComponentValue::Function { .. } => Some(false),
        _ => None,
    }
}

/// `(property: value)`: supported when the registry reads it.
fn declaration(values: &[ComponentValue]) -> bool {
    let mut it = values.iter().skip_while(|v| v.is_whitespace());
    let Some(name) = it.next().and_then(ident) else {
        return false;
    };
    let mut it = it.skip_while(|v| v.is_whitespace());
    if !matches!(it.next(), Some(ComponentValue::Token(Token::Colon))) {
        return false;
    }
    let value: Vec<_> = it.cloned().collect();
    let start = value.iter().position(|v| !v.is_whitespace()).unwrap_or(value.len());
    let end = value.iter().rposition(|v| !v.is_whitespace()).map_or(start, |e| e + 1);
    let value = &value[start..end.max(start)];
    if value.is_empty() && !name.starts_with("--") {
        return false;
    }
    if name.eq_ignore_ascii_case("appearance") {
        crate::stylesheet::Appearance::parse(value).is_some()
    } else {
        parse_declaration(crate::stylesheet::property_name(name), value, QuirksMode::NoQuirks).is_ok()
    }
}

/// `selector(<complex-selector>)`: supported when the selector parser reads it; `&` reads
/// as the nesting selector (`:scope` outside a style rule matches the same way).
fn selector(args: &[ComponentValue]) -> bool {
    let args = crate::stylesheet::replace_nesting(
        args,
        &[
            ComponentValue::Token(Token::Colon),
            ComponentValue::Token(Token::Ident("scope".into())),
        ],
    );
    if args.iter().all(ComponentValue::is_whitespace) {
        return false;
    }
    parse_selector_list(&args).is_ok_and(|list| list.len() == 1)
}
