//! CSS written as text, by the rules of CSSOM: identifiers, strings and component values.

use std::fmt::Write;

use crate::syntax::{BlockKind, ComponentValue, Token};

fn escape(out: &mut String, ch: char) {
    if ch == '\0' {
        out.push('\u{fffd}');
    } else {
        write!(out, "\\{:x} ", u32::from(ch)).unwrap();
    }
}

/// CSSOM's "serialize an identifier".
pub fn write_ident(out: &mut String, name: &str) {
    if name == "-" {
        out.push_str("\\-");
        return;
    }
    for (index, ch) in name.chars().enumerate() {
        let digit = ch.is_ascii_digit() && (index == 0 || (index == 1 && name.starts_with('-')));
        if digit || ch.is_ascii_control() {
            escape(out, ch);
            continue;
        }
        if ch.is_ascii() && !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
}

/// CSSOM's "serialize a string".
pub fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            ch if ch.is_ascii_control() => escape(out, ch),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn write_token(out: &mut String, token: &Token, raw: bool) {
    let number = |out: &mut String, value: f64, integer: bool| {
        write!(out, "{value}").unwrap();
        if raw && !integer && value.fract() == 0. {
            out.push_str(".0");
        }
    };
    match token {
        Token::Ident(name) => write_ident(out, name),
        Token::Function(name) => {
            write_ident(out, name);
            out.push('(');
        }
        Token::AtKeyword(name) => {
            out.push('@');
            write_ident(out, name);
        }
        Token::Hash { value, id } => {
            out.push('#');
            if *id {
                write_ident(out, value);
            } else {
                // The name starts with a digit, which needs no escape after the `#`.
                let mut rest = String::new();
                write_ident(&mut rest, &format!("_{value}"));
                out.push_str(&rest[1..]);
            }
        }
        Token::String(text) => write_string(out, text),
        Token::Url(url) => {
            out.push_str("url(");
            write_string(out, url);
            out.push(')');
        }
        Token::Delim(ch) => {
            out.push(*ch);
            if *ch == '\\' {
                out.push('\n');
            }
        }
        Token::Number { value, integer, signed } => {
            if raw && *signed && value.is_sign_positive() {
                out.push('+');
            }
            number(out, *value, *integer);
        }
        Token::Percentage(value) => write!(out, "{value}%").unwrap(),
        Token::Dimension { value, unit, integer } => {
            number(out, *value, *integer);
            // `1e3` would be read as a number
            let mut rest = unit.chars();
            match rest.next() {
                Some(e @ ('e' | 'E')) if rest.clone().next().is_some_and(|c| c.is_ascii_digit() || c == '-') => {
                    escape(out, e);
                    for ch in rest {
                        write_ident(out, &format!("_{ch}")[1..]);
                    }
                }
                _ => write_ident(out, unit),
            }
        }
        Token::Whitespace => out.push(' '),
        Token::Cdo => out.push_str("<!--"),
        Token::Cdc => out.push_str("-->"),
        Token::Colon => out.push(':'),
        Token::Semicolon => out.push(';'),
        Token::Comma => out.push(','),
        Token::LeftBracket => out.push('['),
        Token::RightBracket => out.push(']'),
        Token::LeftParen => out.push('('),
        Token::RightParen => out.push(')'),
        Token::LeftBrace => out.push('{'),
        Token::RightBrace => out.push('}'),
        Token::BadString | Token::BadUrl => {}
    }
}

/// Whether two neighbours would be read as one token without a comment between them.
fn joins(before: &ComponentValue, after: &ComponentValue) -> bool {
    if before.token() == Some(&Token::Delim('/')) {
        return after.token() == Some(&Token::Delim('*'));
    }
    let name = matches!(
        before,
        ComponentValue::Token(
            Token::Ident(_)
                | Token::AtKeyword(_)
                | Token::Hash { .. }
                | Token::Dimension { .. }
                | Token::Number { .. }
                | Token::Delim('#' | '-' | '@')
        )
    );
    if matches!(before.token(), Some(Token::Delim('.' | '+'))) {
        return matches!(
            after.token(),
            Some(Token::Number { .. } | Token::Percentage(_) | Token::Dimension { .. })
        );
    }
    name && match after {
        ComponentValue::Token(token) => matches!(
            token,
            Token::Ident(_)
                | Token::Url(_)
                | Token::Number { .. }
                | Token::Percentage(_)
                | Token::Dimension { .. }
                | Token::Delim('-' | '%')
                | Token::Cdc
        ),
        ComponentValue::Function { .. } => true,
        ComponentValue::Block { kind, .. } => {
            *kind == BlockKind::Paren && matches!(before, ComponentValue::Token(Token::Ident(_)))
        }
    }
}

/// Component values as text that reads back the same. `raw` keeps the white space around commas and inside brackets as it was.
pub fn write_values(out: &mut String, values: &[ComponentValue], raw: bool) {
    let comma = |value: Option<&ComponentValue>| value.is_some_and(|value| value.token() == Some(&Token::Comma));
    for (index, value) in values.iter().enumerate() {
        let before = index.checked_sub(1).map(|index| &values[index]);
        let after = values.get(index + 1);
        if !raw && value.is_whitespace() && (comma(before) || comma(after) || before.is_none() || after.is_none()) {
            continue;
        }
        if before.is_some_and(|before| joins(before, value)) {
            out.push_str("/**/");
        }
        match value {
            ComponentValue::Token(Token::Comma) if !raw => out.push_str(", "),
            ComponentValue::Token(token) => write_token(out, token, raw),
            ComponentValue::Function { name, args } => {
                write_token(out, &Token::Function(name.clone()), raw);
                write_values(out, args, raw);
                out.push(')');
            }
            ComponentValue::Block { kind, contents } => {
                let (open, close) = match kind {
                    BlockKind::Brace => ('{', '}'),
                    BlockKind::Bracket => ('[', ']'),
                    BlockKind::Paren => ('(', ')'),
                };
                out.push(open);
                write_values(out, contents, raw);
                out.push(close);
            }
        }
    }
}
