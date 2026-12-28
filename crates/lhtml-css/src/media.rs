//! Media queries: the parts pages use most (Media Queries 4): media types, `not`, `only`,
//! `and`, commas, `min-`/`max-` and range forms of width and height, `aspect-ratio`,
//! `orientation`, `resolution` in dppx, `prefers-color-scheme`, `prefers-reduced-motion`, and the interaction features `hover`,
//! `any-hover`, `pointer` and `any-pointer` (§7.1-7.4). A query the engine cannot read is false, as the standard says.

use crate::syntax::{BlockKind, ComponentValue, Token};
use crate::values::LengthUnit;

/// The user's colour scheme preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorScheme {
    #[default]
    Light,
    Dark,
}

/// The accuracy of a pointing device (Media Queries 4 §7.1-7.2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Pointer {
    None,
    /// A touch screen or other imprecise device.
    Coarse,
    /// A mouse, touchpad or stylus.
    #[default]
    Fine,
}

impl Pointer {
    fn keyword(self) -> &'static str {
        match self {
            Pointer::None => "none",
            Pointer::Coarse => "coarse",
            Pointer::Fine => "fine",
        }
    }
}

/// The host's input devices: the primary one and all of them (`any-*` features).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InputDevices {
    pub pointer: Pointer,
    /// Whether the primary pointer can hover.
    pub hover: bool,
    /// The union over every device: whether any is coarse, any is fine, any hovers.
    pub any_coarse: bool,
    pub any_fine: bool,
    pub any_hover: bool,
}

impl Default for InputDevices {
    /// A mouse: fine, hovering.
    fn default() -> InputDevices {
        InputDevices {
            pointer: Pointer::Fine,
            hover: true,
            any_coarse: false,
            any_fine: true,
            any_hover: true,
        }
    }
}

impl InputDevices {
    /// A touch screen alone: coarse and unable to hover.
    pub fn touch() -> InputDevices {
        InputDevices {
            pointer: Pointer::Coarse,
            hover: false,
            any_coarse: true,
            any_fine: false,
            any_hover: false,
        }
    }
}

/// What media queries are evaluated against: the viewport (in CSS px) and preferences.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MediaContext {
    pub width: f32,
    pub height: f32,
    pub color_scheme: ColorScheme,
    /// Device pixels per CSS pixel (Xiu's scale factor).
    pub device_pixel_ratio: f32,
    /// The pointing devices, set by the host (default: a mouse).
    pub input: InputDevices,
    /// `prefers-reduced-motion: reduce`.
    pub reduced_motion: bool,
}

impl MediaContext {
    /// A screen of this size in CSS px, light scheme, scale 1.
    pub fn screen(width: f32, height: f32) -> MediaContext {
        MediaContext {
            width,
            height,
            color_scheme: ColorScheme::Light,
            device_pixel_ratio: 1.0,
            input: InputDevices::default(),
            reduced_motion: false,
        }
    }
}

fn ident(value: &ComponentValue) -> Option<String> {
    match value {
        ComponentValue::Token(Token::Ident(name)) => Some(name.to_ascii_lowercase()),
        _ => None,
    }
}

/// Whether one query of a list can be read: words and conditions, joined by `and` or `or`. It may name
/// a feature that nobody knows, which then matches nothing.
pub(crate) fn is_query(query: &[ComponentValue]) -> bool {
    let parts: Vec<Option<String>> = query.iter().filter(|v| !v.is_whitespace()).map(ident).collect();
    let word = |part: &Option<String>, words: &[&str]| part.as_deref().is_some_and(|word| words.contains(&word));
    let mut rest = &parts[..];
    if let [first, after @ ..] = rest
        && word(first, &["not", "only"])
    {
        rest = after;
        if !rest.first().is_some_and(Option::is_some) && (word(first, &["only"]) || rest.len() != 1) {
            return false;
        }
    }
    let conditions = query
        .iter()
        .filter(|v| !v.is_whitespace())
        .skip(parts.len() - rest.len());
    let conditions: Vec<bool> = conditions
        .map(|v| {
            let block = matches!(v, ComponentValue::Block { kind: BlockKind::Paren, contents } if !contents.is_empty());
            block || matches!(v, ComponentValue::Function { .. })
        })
        .collect();
    // After a media type, "and not" takes exactly one condition.
    if let [medium, join, negation, _] = rest {
        return medium.is_some()
            && !word(medium, &["and", "or", "not", "only", "layer"])
            && word(join, &["and"])
            && word(negation, &["not"])
            && conditions[3];
    }
    let joiners: Vec<&Option<String>> = rest
        .iter()
        .enumerate()
        .filter(|(at, _)| at % 2 == 1)
        .map(|(_, p)| p)
        .collect();
    let uses_and = joiners.iter().any(|part| word(part, &["and"]));
    let uses_or = joiners.iter().any(|part| word(part, &["or"]));
    !rest.is_empty()
        && rest.len() % 2 == 1
        && !(uses_and && uses_or)
        && rest
            .iter()
            .zip(conditions)
            .enumerate()
            .all(|(at, (part, condition))| match at % 2 {
                1 => word(part, &["and"]) || word(part, &["or"]) && rest[0].is_none(),
                _ => condition || at == 0 && part.is_some() && !word(part, &["and", "or", "not", "only", "layer"]),
            })
}

/// Whether a media query list (an `@media` prelude, or a `media` attribute's value)
/// matches. An empty list matches.
pub fn evaluate(prelude: &[ComponentValue], cx: &MediaContext) -> bool {
    let significant: Vec<&ComponentValue> = prelude.iter().filter(|v| !v.is_whitespace()).collect();
    if significant.is_empty() {
        return true;
    }
    significant
        .split(|v| matches!(v, ComponentValue::Token(Token::Comma)))
        .any(|query| query_matches(query, cx) == Ok(Some(true)))
}

/// True, false or unknown (Media Queries 4 §3.1). A feature or a value that nobody knows is unknown and
/// stays so under `not`; a query that comes out unknown does not match.
type Truth = Option<bool>;

/// Not a query at all, unlike one with an unknown feature in it.
#[derive(Debug, PartialEq, Eq)]
struct Malformed;

fn and(a: Truth, b: Truth) -> Truth {
    match (a, b) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}

fn not(a: Truth) -> Truth {
    a.map(|a| !a)
}

fn query_matches(query: &[&ComponentValue], cx: &MediaContext) -> Result<Truth, Malformed> {
    let modifier = query.first().and_then(|v| ident(v));
    let rest = match modifier.as_deref() {
        Some("not" | "only") => &query[1..],
        _ => query,
    };
    let Some(media_type) = rest.first().and_then(|v| ident(v)) else {
        // Unlike `not`, `only` requires a media type.
        return match modifier.as_deref() {
            Some("only") => Err(Malformed),
            _ => media_condition(query, cx, true),
        };
    };
    let of_type = match media_type.as_str() {
        "all" | "screen" => true,
        "only" | "not" | "and" | "or" => return Err(Malformed),
        _ => false,
    };
    let result = match &rest[1..] {
        [] => Some(of_type),
        [join, condition @ ..] if ident(join).as_deref() == Some("and") => {
            and(Some(of_type), media_condition(condition, cx, false)?)
        }
        _ => return Err(Malformed),
    };
    Ok(if modifier.as_deref() == Some("not") {
        not(result)
    } else {
        result
    })
}

/// Conditions in parentheses: one after `not`, or a row of them joined by `and` or by `or`, never by both.
fn media_condition(parts: &[&ComponentValue], cx: &MediaContext, allow_or: bool) -> Result<Truth, Malformed> {
    let (first, rest) = parts.split_first().ok_or(Malformed)?;
    if ident(first).as_deref() == Some("not") {
        let [operand] = rest else {
            return Err(Malformed);
        };
        return in_parens(operand, cx).map(not);
    }
    let mut result = in_parens(first, cx)?;
    let any = rest.first().and_then(|v| ident(v)).as_deref() == Some("or");
    if any && !allow_or {
        return Err(Malformed);
    }
    for pair in rest.chunks(2) {
        let [join, condition] = pair else {
            return Err(Malformed);
        };
        if ident(join).as_deref() != Some(if any { "or" } else { "and" }) {
            return Err(Malformed);
        }
        let value = in_parens(condition, cx)?;
        result = if any {
            not(and(not(result), not(value)))
        } else {
            and(result, value)
        };
    }
    Ok(result)
}

fn in_parens(value: &ComponentValue, cx: &MediaContext) -> Result<Truth, Malformed> {
    match value {
        ComponentValue::Block {
            kind: BlockKind::Paren,
            contents,
        } => {
            let inner: Vec<&ComponentValue> = contents.iter().filter(|v| !v.is_whitespace()).collect();
            Ok(media_condition(&inner, cx, true).unwrap_or_else(|_| feature_matches(contents, cx)))
        }
        // A function is syntax for later levels.
        ComponentValue::Function { .. } => Ok(None),
        _ => Err(Malformed),
    }
}

/// A length in a media feature, in CSS px (`em` and `rem` are the initial font size).
fn length(v: &Token) -> Option<f32> {
    match v {
        Token::Number { value, .. } if *value == 0.0 => Some(0.0),
        Token::Dimension { value, unit, .. } => {
            let value = *value as f32;
            Some(match LengthUnit::from_name(unit)? {
                LengthUnit::Px => value,
                LengthUnit::Em | LengthUnit::Rem => value * 16.0,
                LengthUnit::In => value * 96.0,
                LengthUnit::Cm => value * 96.0 / 2.54,
                LengthUnit::Mm => value * 96.0 / 25.4,
                LengthUnit::Pt => value * 96.0 / 72.0,
                LengthUnit::Pc => value * 16.0,
                _ => return None,
            })
        }
        _ => None,
    }
}

fn cmp_op(tokens: &[&Token]) -> Option<(usize, &'static str)> {
    match tokens {
        [Token::Delim('<'), Token::Delim('='), ..] => Some((2, "<=")),
        [Token::Delim('>'), Token::Delim('='), ..] => Some((2, ">=")),
        [Token::Delim('<'), ..] => Some((1, "<")),
        [Token::Delim('>'), ..] => Some((1, ">")),
        [Token::Delim('='), ..] => Some((1, "=")),
        _ => None,
    }
}

fn cmp(op: &str, left: f32, right: f32) -> bool {
    match op {
        "<" => left < right,
        "<=" => left <= right,
        ">" => left > right,
        ">=" => left >= right,
        "=" => left == right,
        _ => false,
    }
}

fn same_direction(left: &str, right: &str) -> bool {
    (left.starts_with('<') && right.starts_with('<')) || (left.starts_with('>') && right.starts_with('>'))
}

/// Range context: `width >= 600px`, `600px < width`, `400px < width <= 800px`.
fn range_matches(tokens: &[&Token], measurement: impl Fn(&str, &Token) -> Option<(f32, f32)>) -> Option<bool> {
    let ident_at = tokens.iter().position(|token| matches!(token, Token::Ident(_)))?;
    let Token::Ident(name) = tokens[ident_at] else {
        return None;
    };
    let name = name.to_ascii_lowercase();
    if ident_at == 0 {
        let rest = &tokens[1..];
        let (n, op) = cmp_op(rest)?;
        let [value] = rest.get(n..)? else {
            return None;
        };
        let (feature, bound) = measurement(&name, value)?;
        return Some(cmp(op, feature, bound));
    }
    if ident_at == tokens.len() - 1 {
        let left = &tokens[..ident_at];
        let (value, op_tokens) = left.split_first()?;
        let (n, op) = cmp_op(op_tokens)?;
        if n != op_tokens.len() {
            return None;
        }
        let (feature, bound) = measurement(&name, value)?;
        return Some(cmp(op, bound, feature));
    }
    let left = &tokens[..ident_at];
    let right = &tokens[ident_at + 1..];
    let (value1, op1_tokens) = left.split_first()?;
    let (n1, op1) = cmp_op(op1_tokens)?;
    if n1 != op1_tokens.len() {
        return None;
    }
    let (n2, op2) = cmp_op(right)?;
    if !same_direction(op1, op2) {
        return None;
    }
    let [value2] = right.get(n2..)? else {
        return None;
    };
    let (feature, bound1) = measurement(&name, value1)?;
    let (_, bound2) = measurement(&name, value2)?;
    Some(cmp(op1, bound1, feature) && cmp(op2, feature, bound2))
}

/// A ratio in a media feature: a number, or `number/number` (Media Queries 4).
fn ratio(tokens: &[&Token]) -> Option<f32> {
    match tokens {
        [Token::Number { value, .. }] if *value >= 0.0 => Some(*value as f32),
        [
            Token::Number { value: a, .. },
            Token::Delim('/'),
            Token::Number { value: b, .. },
        ] => (*a >= 0.0 && *b > 0.0).then_some((*a as f32) / (*b as f32)),
        _ => None,
    }
}

fn feature_matches(contents: &[ComponentValue], cx: &MediaContext) -> Truth {
    let tokens: Vec<&Token> = contents
        .iter()
        .filter(|v| !v.is_whitespace())
        .map(ComponentValue::token)
        .collect::<Option<_>>()?;
    // Pair each range feature with a value in the same units.
    let measurement = |name: &str, token: &Token| match name {
        "width" => Some((cx.width, length(token)?)),
        "height" => Some((cx.height, length(token)?)),
        "resolution" => match token {
            Token::Dimension { value, unit, .. } if unit.eq_ignore_ascii_case("dppx") => {
                Some((cx.device_pixel_ratio, *value as f32))
            }
            _ => None,
        },
        _ => None,
    };
    let aspect = |name: &str| match name {
        "aspect-ratio" if cx.height > 0.0 => Some(cx.width / cx.height),
        _ => None,
    };
    match tokens.as_slice() {
        [Token::Ident(name)] => Some(match name.to_ascii_lowercase().as_str() {
            "width" => cx.width > 0.0,
            "height" => cx.height > 0.0,
            "resolution" => cx.device_pixel_ratio > 0.0,
            "aspect-ratio" => cx.width > 0.0 && cx.height > 0.0,
            "color" | "orientation" | "prefers-color-scheme" => true,
            "hover" => cx.input.hover,
            "any-hover" => cx.input.any_hover,
            "pointer" => cx.input.pointer != Pointer::None,
            "any-pointer" => cx.input.any_coarse || cx.input.any_fine,
            "prefers-reduced-motion" => cx.reduced_motion,
            // Known, and none of them on in this engine.
            "monochrome" | "grid" | "inverted-colors" | "forced-colors" | "prefers-contrast" => false,
            _ => return None,
        }),
        [Token::Ident(name), Token::Colon, rest @ ..] => {
            let name = name.to_ascii_lowercase();
            if let Some(feature) = name.strip_prefix("min-").and_then(aspect) {
                return Some(feature >= ratio(rest)?);
            }
            if let Some(feature) = name.strip_prefix("max-").and_then(aspect) {
                return Some(feature <= ratio(rest)?);
            }
            if let Some(feature) = aspect(&name) {
                return Some(feature == ratio(rest)?);
            }
            // the remaining features take a single value
            let [value] = rest else {
                return None;
            };
            let value = *value;
            if let Some(name) = name.strip_prefix("min-") {
                let (actual, min) = measurement(name, value)?;
                return Some(actual >= min);
            }
            if let Some(name) = name.strip_prefix("max-") {
                let (actual, max) = measurement(name, value)?;
                return Some(actual <= max);
            }
            if let Some((actual, expected)) = measurement(&name, value) {
                return Some(actual == expected);
            }
            let Token::Ident(value) = value else {
                return None;
            };
            let value = value.to_ascii_lowercase();
            match name.as_str() {
                "orientation" => Some(match value.as_str() {
                    "portrait" => cx.height >= cx.width,
                    "landscape" => cx.width > cx.height,
                    _ => return None,
                }),
                "prefers-color-scheme" => Some(match value.as_str() {
                    "light" => cx.color_scheme == ColorScheme::Light,
                    "dark" => cx.color_scheme == ColorScheme::Dark,
                    _ => return None,
                }),
                "prefers-reduced-motion" => Some(match value.as_str() {
                    "reduce" => cx.reduced_motion,
                    "no-preference" => !cx.reduced_motion,
                    _ => return None,
                }),
                "hover" | "any-hover" => {
                    let hovers = if name == "hover" {
                        cx.input.hover
                    } else {
                        cx.input.any_hover
                    };
                    Some(match value.as_str() {
                        "hover" => hovers,
                        "none" => !hovers,
                        _ => return None,
                    })
                }
                "pointer" => match value.as_str() {
                    "none" | "coarse" | "fine" => Some(cx.input.pointer.keyword() == value),
                    _ => None,
                },
                "any-pointer" => {
                    let i = cx.input;
                    Some(match value.as_str() {
                        "coarse" => i.any_coarse,
                        "fine" => i.any_fine,
                        "none" => !i.any_coarse && !i.any_fine,
                        _ => return None,
                    })
                }
                _ => None,
            }
        }
        tokens => {
            // Media Queries 4 §3: the two delimiters in <= or >= must be adjacent.
            for (i, value) in contents.iter().enumerate() {
                if matches!(value.token(), Some(Token::Delim('<' | '>')))
                    && contents.get(i + 1).is_some_and(|v| v.is_whitespace())
                    && contents[i + 2..].iter().find(|v| !v.is_whitespace())?.token() == Some(&Token::Delim('='))
                {
                    return None;
                }
            }
            range_matches(tokens, measurement)
        }
    }
}
