//! Selectors as text (CSSOM §3): one form for all the ways to write the same.

use crate::selectors::{Namespaces, parse_an_plus_b, parse_namespaced, trim};
use crate::serialize::{write_ident, write_string, write_values};
use crate::syntax::{BlockKind, ComponentValue, Token};
use ComponentValue::Token as T;

/// A selector list that was found valid.
pub(super) fn selector_list(values: &[ComponentValue], names: &Namespaces) -> String {
    list(values, names, false)
}

/// `forgiving` lists keep what is not valid as it was said.
fn list(values: &[ComponentValue], names: &Namespaces, forgiving: bool) -> String {
    let parts = values.split(|v| v.token() == Some(&Token::Comma)).map(trim);
    let parts: Vec<String> = parts
        .map(|part| {
            if forgiving && parse_namespaced(part, names).is_err() {
                let mut out = String::new();
                write_values(&mut out, part, false);
                return out;
            }
            complex(part, names)
        })
        .collect();
    parts.join(", ")
}

fn complex(values: &[ComponentValue], names: &Namespaces) -> String {
    let combinator = |v: &ComponentValue| match v.token() {
        Some(Token::Delim(c @ ('>' | '+' | '~'))) => Some(*c),
        _ => None,
    };
    let ends = |v: &ComponentValue| v.is_whitespace() || combinator(v).is_some();
    let mut out = String::new();
    let mut rest = trim(values);
    while !rest.is_empty() {
        let gap = rest.iter().take_while(|v| ends(v)).count();
        match rest[..gap].iter().find_map(combinator) {
            Some(sign) => {
                let before = if out.is_empty() { "" } else { " " };
                out.extend(before.chars().chain([sign, ' ']));
            }
            None if gap > 0 => out.push(' '),
            None => {}
        }
        rest = &rest[gap..];
        let end = rest.iter().position(ends).unwrap_or(rest.len());
        compound(&rest[..end], names, &mut out);
        rest = &rest[end..];
    }
    out
}

/// A type or attribute name's namespace prefix, `*` for any, and how many values it takes.
fn prefix(values: &[ComponentValue]) -> (Option<&str>, usize) {
    let named = |v: &ComponentValue| matches!(v.token(), Some(Token::Ident(_) | Token::Delim('*')));
    match values {
        [T(Token::Delim('|')), name, ..] if named(name) => (Some(""), 1),
        [T(Token::Delim('*')), T(Token::Delim('|')), name, ..] if named(name) => (Some("*"), 2),
        [T(Token::Ident(prefix)), T(Token::Delim('|')), name, ..] if named(name) => (Some(prefix), 2),
        _ => (None, 0),
    }
}

fn write_prefix(out: &mut String, prefix: &str) {
    match prefix {
        "*" => out.push('*'),
        prefix => write_ident(out, prefix),
    }
    out.push('|');
}

fn compound(values: &[ComponentValue], names: &Namespaces, out: &mut String) {
    let (space, skip) = prefix(values);
    // A prefix that says what no prefix does is left out.
    let default = names.get("");
    let space = space.filter(|&prefix| match prefix {
        "" => true,
        "*" => default.is_some(),
        prefix => default.is_none() || names.get(prefix) != default,
    });
    let mut rest = values;
    match values.get(skip).and_then(ComponentValue::token) {
        Some(Token::Ident(name)) => {
            if let Some(space) = space {
                write_prefix(out, space);
            }
            write_ident(out, name);
            rest = &values[skip + 1..];
        }
        Some(Token::Delim('*')) => {
            rest = &values[skip + 1..];
            if let Some(space) = space {
                write_prefix(out, space);
            }
            if space.is_some() || rest.is_empty() {
                out.push('*');
            }
        }
        _ => {}
    }
    while let [first, after @ ..] = rest {
        rest = after;
        match first {
            T(Token::Delim('.')) => out.push('.'),
            T(Token::Ident(name)) => write_ident(out, name),
            T(Token::Colon) => {
                let double = matches!(rest, [T(Token::Colon), ..]);
                rest = &rest[usize::from(double)..];
                let [name, after @ ..] = rest else { break };
                rest = after;
                pseudo(name, double, names, out);
            }
            ComponentValue::Block {
                kind: BlockKind::Bracket,
                contents,
            } => attribute(contents, out),
            other => write_values(out, std::slice::from_ref(other), false),
        }
    }
}

fn pseudo(value: &ComponentValue, double: bool, names: &Namespaces, out: &mut String) {
    let (name, args) = match value {
        ComponentValue::Function { name, args } => (name, Some(trim(args))),
        ComponentValue::Token(Token::Ident(name)) => (name, None),
        _ => return,
    };
    let name = name.to_ascii_lowercase();
    let legacy = args.is_none() && ["before", "after", "first-line", "first-letter"].contains(&name.as_str());
    out.push_str(if double || legacy { "::" } else { ":" });
    write_ident(out, &name);
    let Some(args) = args else { return };
    out.push('(');
    match name.as_str() {
        "is" | "where" => out.push_str(&list(args, names, true)),
        "not" | "has" | "host" | "host-context" | "slotted" => out.push_str(&list(args, names, false)),
        "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
            let of =
                |v: &ComponentValue| matches!(v.token(), Some(Token::Ident(word)) if word.eq_ignore_ascii_case("of"));
            let end = args.iter().position(of).unwrap_or(args.len());
            if let Some((a, b)) = parse_an_plus_b(trim(&args[..end])) {
                an_plus_b(a, b, out);
            }
            if end < args.len() {
                out.push_str(" of ");
                out.push_str(&list(&args[end + 1..], names, false));
            }
        }
        _ => write_values(out, args, false),
    }
    out.push(')');
}

fn an_plus_b(a: i32, b: i32, out: &mut String) {
    let step = match a {
        0 => return out.push_str(&b.to_string()),
        1 => "n".to_owned(),
        -1 => "-n".to_owned(),
        a => format!("{a}n"),
    };
    out.push_str(&step);
    if b != 0 {
        out.push_str(&format!("{b:+}"));
    }
}

fn attribute(contents: &[ComponentValue], out: &mut String) {
    out.push('[');
    let contents = trim(contents);
    let (space, skip) = prefix(contents);
    if let Some(space) = space.filter(|space| !space.is_empty()) {
        write_prefix(out, space);
    }
    let mut parts = contents[skip..].iter().filter(|v| !v.is_whitespace());
    if let Some(T(Token::Ident(name))) = parts.next() {
        write_ident(out, name);
    }
    let mut valued = false;
    for part in parts {
        match part {
            T(Token::Delim(sign)) => out.push(*sign),
            T(Token::Ident(flag)) if valued => {
                out.push(' ');
                write_ident(out, &flag.to_ascii_lowercase());
            }
            T(Token::Ident(value) | Token::String(value)) => {
                write_string(out, value);
                valued = true;
            }
            _ => {}
        }
    }
    out.push(']');
}
