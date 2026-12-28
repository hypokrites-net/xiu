//! The SVG document's own `<style>` sheets (CSS cascade for the image's elements).
//!
//! Rules from every `<style>` element whose `type` is absent, empty or `text/css`
//! are read in document order. Plain style rules are matched through lhtml-css's
//! selectors; at-rules (`@media`, `@import`, ...) are ignored. Each element's
//! cascaded declarations are written back into its `style` attribute in rising
//! precedence (sheet normal, inline normal, sheet important, inline important), so
//! [`super::paint::property`] (which takes the last declaration and falls back to
//! the presentation attribute) reads the computed result. Elements cloned by `use`
//! read their referenced element, so they match in the referenced tree (SVG 2).
use super::*;
use lhtml_css::selectors::{DomElement, MatchingContext, Selector, Specificity, matches, parse_selector_list};
use lhtml_css::syntax::{BlockKind, ComponentValue, Rule, Token, declarations, parse_stylesheet};

/// Style text read from all `<style>` elements of one image.
const MAX_STYLE_BYTES: usize = 64 * 1024;
/// Style rules kept from one image.
const MAX_RULES: usize = 256;
/// Selector tests (one selector against one element) for one image.
const MAX_MATCHES: usize = 1 << 18;

struct StyleRule {
    selectors: Vec<Selector>,
    declarations: Vec<(String, String, bool)>,
}

fn is_css(e: &Element) -> bool {
    // SVG 2's secure image modes disable external resource references. An
    // embedded SVG or HTML style element is an internal author sheet.
    matches!(e.name.ns, Namespace::Svg | Namespace::Html)
        && e.name.local == "style"
        && e.attr("type")
            .is_none_or(|t| t.trim().is_empty() || t.trim().eq_ignore_ascii_case("text/css"))
}

fn rules(doc: &Document, root: NodeId) -> Result<Vec<StyleRule>> {
    let mut out = Vec::new();
    let mut bytes = 0;
    for node in doc.descendants(root) {
        if doc.element(node).is_some_and(is_css) {
            let css = doc.text_content(node);
            // Keep the per-sheet newline in the image's byte budget.
            bytes += css.len() + 1;
            if bytes > MAX_STYLE_BYTES {
                return Err(unsupported("style-limit"));
            }
            append_sheet(&css, &mut out)?;
        }
    }
    Ok(out)
}

// CSS error recovery ends at the end of each style element.
fn append_sheet(css: &str, out: &mut Vec<StyleRule>) -> Result<()> {
    for rule in parse_stylesheet(css) {
        // `@media`, `@import` and every other at-rule are ignored.
        let Rule::Qualified(rule) = rule else { continue };
        // A selector list that does not parse drops its rule, as in CSS.
        let Ok(selectors) = parse_selector_list(&rule.prelude) else {
            continue;
        };
        let selectors: Vec<_> = selectors.into_iter().filter(|s| s.pseudo_element().is_none()).collect();
        let declarations: Vec<_> = declarations(&rule.block)
            .into_iter()
            .map(|d| (d.name.to_ascii_lowercase(), serialize(&d.value), d.important))
            .filter(|(_, v, _)| !v.is_empty())
            .collect();
        if selectors.is_empty() || declarations.is_empty() {
            continue;
        }
        if out.len() == MAX_RULES {
            return Err(unsupported("style-limit"));
        }
        out.push(StyleRule {
            selectors,
            declarations,
        });
    }
    Ok(())
}

/// Split a trailing `!important` off an inline declaration value.
fn importance(v: &str) -> (&str, bool) {
    if let Some((value, priority)) = v.rsplit_once('!')
        && priority.trim().eq_ignore_ascii_case("important")
    {
        return (value.trim(), true);
    }
    (v.trim(), false)
}

/// Apply the image's `<style>` sheets to its elements' `style` attributes.
pub(super) fn apply(doc: &mut Document, root: NodeId) -> Result<()> {
    let rules = rules(doc, root)?;
    if rules.is_empty() {
        return Ok(());
    }
    let cx = MatchingContext::default();
    let mut budget = MAX_MATCHES;
    let mut computed = Vec::new();
    for node in std::iter::once(root).chain(doc.descendants(root)) {
        let Some(e) = doc.element(node) else { continue };
        let element = DomElement {
            doc,
            node,
            states: None,
        };
        // (level, specificity, source order, name, value)
        let mut cascade: Vec<(u8, Specificity, usize, &str, &str)> = Vec::new();
        let mut order = 0;
        for rule in &rules {
            budget = budget
                .checked_sub(rule.selectors.len())
                .ok_or_else(|| unsupported("style-limit"))?;
            let Some(specificity) = rule
                .selectors
                .iter()
                .filter(|s| matches(s, element, &cx))
                .map(|s| s.specificity)
                .max()
            else {
                continue;
            };
            for (name, value, important) in &rule.declarations {
                cascade.push((if *important { 2 } else { 0 }, specificity, order, name, value));
                order += 1;
            }
        }
        if cascade.is_empty() {
            continue;
        }
        for d in e.attr("style").unwrap_or("").split(';') {
            if let Some((k, v)) = d.split_once(':') {
                let k = k.trim();
                let (v, important) = importance(v);
                // Only custom properties can have an empty value.
                if v.is_empty() && !k.starts_with("--") {
                    continue;
                }
                cascade.push((if important { 3 } else { 1 }, Specificity(0, 0, 0), order, k, v));
                order += 1;
            } else if !d.trim().is_empty() {
                return Err(unsupported("style"));
            }
        }
        // Stable sort: equal level and specificity keep source order.
        cascade.sort_by_key(|&(level, specificity, order, ..)| (level, specificity, order));
        let style = cascade
            .iter()
            .map(|(.., k, v)| format!("{k}:{v}"))
            .collect::<Vec<_>>()
            .join(";");
        computed.push((node, style));
    }
    for (node, style) in computed {
        doc.set_attribute(node, "style", style);
    }
    Ok(())
}

/// Write component values back as CSS text (enough for the image's property readers).
fn serialize(values: &[ComponentValue]) -> String {
    fn write(out: &mut String, values: &[ComponentValue]) {
        for value in values {
            match value {
                ComponentValue::Token(t) => token(out, t),
                ComponentValue::Function { name, args } => {
                    out.push_str(name);
                    out.push('(');
                    write(out, args);
                    out.push(')');
                }
                ComponentValue::Block { kind, contents } => {
                    let (open, close) = match kind {
                        BlockKind::Brace => ('{', '}'),
                        BlockKind::Bracket => ('[', ']'),
                        BlockKind::Paren => ('(', ')'),
                    };
                    out.push(open);
                    write(out, contents);
                    out.push(close);
                }
            }
        }
    }
    fn token(out: &mut String, t: &Token) {
        use std::fmt::Write;
        let _ = match t {
            Token::Ident(s) => write!(out, "{s}"),
            Token::Function(s) => write!(out, "{s}("),
            Token::AtKeyword(s) => write!(out, "@{s}"),
            Token::Hash { value, .. } => write!(out, "#{value}"),
            Token::String(s) => write!(out, "\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")),
            Token::Url(s) => write!(out, "url({s})"),
            Token::Delim(c) => write!(out, "{c}"),
            Token::Number { value, .. } => write!(out, "{value}"),
            Token::Percentage(value) => write!(out, "{value}%"),
            Token::Dimension { value, unit, .. } => write!(out, "{value}{unit}"),
            Token::Whitespace => write!(out, " "),
            Token::Colon => write!(out, ":"),
            Token::Comma => write!(out, ","),
            Token::LeftBracket => write!(out, "["),
            Token::RightBracket => write!(out, "]"),
            Token::LeftParen => write!(out, "("),
            Token::RightParen => write!(out, ")"),
            Token::LeftBrace => write!(out, "{{"),
            Token::RightBrace => write!(out, "}}"),
            // Never valid in a declaration value the image reads.
            Token::BadString | Token::BadUrl | Token::Cdo | Token::Cdc | Token::Semicolon => Ok(()),
        };
    }
    let mut out = String::new();
    write(&mut out, values);
    out.trim().to_owned()
}
