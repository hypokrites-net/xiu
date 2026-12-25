//! CSS Syntax Level 3, section 5: component values, rules and declarations.

use super::tokenizer::{Token, tokenize};

/// Which bracket a simple block was opened with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Brace,
    Bracket,
    Paren,
}

/// A component value: a token, a function with its arguments, or a simple block.
#[derive(Clone, Debug, PartialEq)]
pub enum ComponentValue {
    Token(Token),
    Function {
        name: String,
        args: Vec<ComponentValue>,
    },
    Block {
        kind: BlockKind,
        contents: Vec<ComponentValue>,
    },
}

impl ComponentValue {
    pub fn is_whitespace(&self) -> bool {
        matches!(self, ComponentValue::Token(Token::Whitespace))
    }

    /// The token, if this is one.
    pub fn token(&self) -> Option<&Token> {
        match self {
            ComponentValue::Token(token) => Some(token),
            _ => None,
        }
    }
}

/// A qualified rule (a style rule's selector and block, before either is interpreted).
#[derive(Clone, Debug, PartialEq)]
pub struct QualifiedRule {
    pub prelude: Vec<ComponentValue>,
    pub block: Vec<ComponentValue>,
}

/// An at-rule: its name, its prelude and its block if it has one.
#[derive(Clone, Debug, PartialEq)]
pub struct AtRule {
    pub name: String,
    pub prelude: Vec<ComponentValue>,
    pub block: Option<Vec<ComponentValue>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Rule {
    Qualified(QualifiedRule),
    At(AtRule),
}

/// A declaration: a property name as written, its value, and whether it was `!important`.
#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    pub name: String,
    pub value: Vec<ComponentValue>,
    pub important: bool,
}

/// The deepest blocks and functions nest in parsed component values. A deeper one is read
/// to its end and kept empty: the parse, and every walk of the values after it (selectors,
/// media queries, `var()`, dropping them), recurse once per level, so a style sheet of a
/// million `(` would otherwise overflow the stack and abort the process. Real style sheets
/// (CSS Nesting, `calc()`, `:is(:not(...))`) stay far below it.
pub const MAX_NESTING: usize = 64;

/// Parses text into component values.
pub fn parse_component_values(css: &str) -> Vec<ComponentValue> {
    let tokens = tokenize(css);
    let mut iter = tokens.into_iter();
    component_values(&mut iter, None, 0)
}

/// Consumes component values until the end, or until `end` closes the block being read;
/// `depth` blocks are open around them.
fn component_values(tokens: &mut impl Iterator<Item = Token>, end: Option<Token>, depth: usize) -> Vec<ComponentValue> {
    let mut out = Vec::new();
    while let Some(token) = tokens.next() {
        if end.as_ref() == Some(&token) {
            return out;
        }
        out.push(match token {
            Token::LeftBrace => ComponentValue::Block {
                kind: BlockKind::Brace,
                contents: nested(tokens, Token::RightBrace, depth),
            },
            Token::LeftBracket => ComponentValue::Block {
                kind: BlockKind::Bracket,
                contents: nested(tokens, Token::RightBracket, depth),
            },
            Token::LeftParen => ComponentValue::Block {
                kind: BlockKind::Paren,
                contents: nested(tokens, Token::RightParen, depth),
            },
            Token::Function(name) => ComponentValue::Function {
                name,
                args: nested(tokens, Token::RightParen, depth),
            },
            token => ComponentValue::Token(token),
        });
    }
    out
}

/// A block's contents, up to its `close`; past [`MAX_NESTING`], read to the end without
/// recursion and dropped.
fn nested(tokens: &mut impl Iterator<Item = Token>, close: Token, depth: usize) -> Vec<ComponentValue> {
    if depth < MAX_NESTING {
        return component_values(tokens, Some(close), depth + 1);
    }
    // the closing tokens expected, innermost last: only the matching one closes a block
    let mut expected = vec![close];
    for token in tokens.by_ref() {
        match token {
            Token::LeftBrace => expected.push(Token::RightBrace),
            Token::LeftBracket => expected.push(Token::RightBracket),
            Token::LeftParen | Token::Function(_) => expected.push(Token::RightParen),
            token if expected.last() == Some(&token) => {
                expected.pop();
                if expected.is_empty() {
                    break;
                }
            }
            _ => {}
        }
    }
    Vec::new()
}

/// Parses a style sheet into its top-level rules ("parse a stylesheet": `<!--` and `-->`
/// are skipped at the top level; a qualified rule without a block is dropped).
pub fn parse_stylesheet(css: &str) -> Vec<Rule> {
    rules(&parse_component_values(css), true)
}

/// The rules in a list of component values (a style sheet, or an at-rule's block).
pub fn rules(values: &[ComponentValue], top_level: bool) -> Vec<Rule> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < values.len() {
        match &values[i] {
            ComponentValue::Token(Token::Whitespace) => i += 1,
            ComponentValue::Token(Token::Cdo | Token::Cdc) if top_level => i += 1,
            ComponentValue::Token(Token::AtKeyword(name)) => {
                let name = name.clone();
                i += 1;
                let mut prelude = Vec::new();
                let mut block = None;
                while i < values.len() {
                    match &values[i] {
                        ComponentValue::Token(Token::Semicolon) => {
                            i += 1;
                            break;
                        }
                        ComponentValue::Block {
                            kind: BlockKind::Brace,
                            contents,
                        } => {
                            block = Some(contents.clone());
                            i += 1;
                            break;
                        }
                        value => prelude.push(value.clone()),
                    }
                    i += 1;
                }
                out.push(Rule::At(AtRule { name, prelude, block }));
            }
            _ => {
                let mut prelude = Vec::new();
                let mut block = None;
                while i < values.len() {
                    if let ComponentValue::Block {
                        kind: BlockKind::Brace,
                        contents,
                    } = &values[i]
                    {
                        block = Some(contents.clone());
                        i += 1;
                        break;
                    }
                    prelude.push(values[i].clone());
                    i += 1;
                }
                if let Some(block) = block {
                    out.push(Rule::Qualified(QualifiedRule { prelude, block }));
                }
            }
        }
    }
    out
}

/// Parses a declaration list (a `style` attribute's value).
pub fn parse_declaration_list(css: &str) -> Vec<Declaration> {
    declarations(&parse_component_values(css))
}

/// The declarations in a block's contents. Delimiters inside functions and
/// blocks are already grouped, so only top-level semicolons split the list.
pub fn declarations(values: &[ComponentValue]) -> Vec<Declaration> {
    values
        .split(|v| matches!(v, ComponentValue::Token(Token::Semicolon)))
        .filter_map(declaration)
        .collect()
}

/// One item of a style rule's block, in source order: a declaration, or a nested rule
/// (CSS Nesting).
#[derive(Clone, Debug, PartialEq)]
pub enum BlockItem {
    Declaration(Declaration),
    Rule(Rule),
}

/// A style rule's block contents (CSS Syntax 3, "consume a block's contents"): declarations
/// and nested rules mixed. Each statement is first read as a declaration up to its `;`; one
/// that is not a declaration (or, outside a custom property, holds a `{}` block in its
/// value) is read again as a nested qualified rule, which ends at its `{}` block. A rule
/// whose prelude meets a `;` first is invalid and dropped through that `;`.
pub fn block_contents(values: &[ComponentValue]) -> Vec<BlockItem> {
    let is_semicolon = |v: &ComponentValue| matches!(v, ComponentValue::Token(Token::Semicolon));
    let is_brace = |v: &ComponentValue| {
        matches!(
            v,
            ComponentValue::Block {
                kind: BlockKind::Brace,
                ..
            }
        )
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < values.len() {
        match &values[i] {
            ComponentValue::Token(Token::Whitespace | Token::Semicolon) => i += 1,
            ComponentValue::Token(Token::AtKeyword(name)) => {
                let name = name.clone();
                i += 1;
                let mut prelude = Vec::new();
                let mut block = None;
                while i < values.len() {
                    let value = &values[i];
                    i += 1;
                    if is_semicolon(value) {
                        break;
                    }
                    if let ComponentValue::Block {
                        kind: BlockKind::Brace,
                        contents,
                    } = value
                    {
                        block = Some(contents.clone());
                        break;
                    }
                    prelude.push(value.clone());
                }
                out.push(BlockItem::Rule(Rule::At(AtRule { name, prelude, block })));
            }
            _ => {
                let end = values[i..]
                    .iter()
                    .position(is_semicolon)
                    .map_or(values.len(), |p| i + p);
                let statement = &values[i..end];
                if let Some(declaration) = nested_declaration(statement) {
                    out.push(BlockItem::Declaration(declaration));
                    i = end + 1;
                    continue;
                }
                match statement.iter().position(is_brace) {
                    Some(p) => {
                        let ComponentValue::Block { contents, .. } = &statement[p] else {
                            unreachable!()
                        };
                        out.push(BlockItem::Rule(Rule::Qualified(QualifiedRule {
                            prelude: statement[..p].to_vec(),
                            block: contents.clone(),
                        })));
                        i += p + 1;
                    }
                    None => i = end + 1,
                }
            }
        }
    }
    out
}

/// A statement of a block's contents read as a declaration: a name, a colon, and a value
/// that holds no top-level `{}` block unless the name is a custom property's.
fn nested_declaration(values: &[ComponentValue]) -> Option<Declaration> {
    let values = trim(values);
    let ComponentValue::Token(Token::Ident(name)) = values.first()? else {
        return None;
    };
    let ComponentValue::Token(Token::Colon) = trim(&values[1..]).first()? else {
        return None;
    };
    if !name.starts_with("--")
        && values.iter().any(|v| {
            matches!(
                v,
                ComponentValue::Block {
                    kind: BlockKind::Brace,
                    ..
                }
            )
        })
    {
        return None;
    }
    declaration(values)
}

/// Unknown at-rules and malformed statements can end at a brace block.
/// A recognized stylesheet rule in a declaration list is misplaced instead:
/// CSS2 discards the malformed declaration through the next semicolon.
fn skip_block_rules(values: &[ComponentValue]) -> &[ComponentValue] {
    const STYLESHEET_RULES: &[&str] = &[
        "charset",
        "import",
        "namespace",
        "media",
        "page",
        "font-face",
        "keyframes",
        "-webkit-keyframes",
    ];
    let mut start = 0;
    for (i, value) in values.iter().enumerate() {
        let ComponentValue::Block {
            kind: BlockKind::Brace, ..
        } = value
        else {
            continue;
        };
        let mut prefix = values[start..i].iter().filter(|v| !v.is_whitespace());
        match prefix.next().and_then(ComponentValue::token) {
            // Blocks in a property value (especially a custom property) belong to it.
            Some(Token::Ident(_)) if matches!(prefix.next(), Some(ComponentValue::Token(Token::Colon))) => break,
            Some(Token::AtKeyword(name)) if STYLESHEET_RULES.iter().any(|rule| name.eq_ignore_ascii_case(rule)) => {
                break;
            }
            _ => start = i + 1,
        }
    }
    &values[start..]
}

fn trim(values: &[ComponentValue]) -> &[ComponentValue] {
    let start = values.iter().position(|v| !v.is_whitespace()).unwrap_or(values.len());
    let end = values.iter().rposition(|v| !v.is_whitespace()).map_or(start, |e| e + 1);
    &values[start..end.max(start)]
}

fn declaration(values: &[ComponentValue]) -> Option<Declaration> {
    let values = trim(skip_block_rules(values));
    let ComponentValue::Token(Token::Ident(name)) = values.first()? else {
        return None;
    };
    let rest = trim(&values[1..]);
    let ComponentValue::Token(Token::Colon) = rest.first()? else {
        return None;
    };
    let mut value = trim(&rest[1..]).to_vec();
    let mut important = false;
    if let Some(ComponentValue::Token(Token::Ident(last))) = value.last()
        && last.eq_ignore_ascii_case("important")
    {
        let before = trim(&value[..value.len() - 1]);
        if let Some(ComponentValue::Token(Token::Delim('!'))) = before.last() {
            important = true;
            let keep = trim(&before[..before.len() - 1]).len();
            value.truncate(keep);
        }
    }
    Some(Declaration {
        name: name.clone(),
        value,
        important,
    })
}
