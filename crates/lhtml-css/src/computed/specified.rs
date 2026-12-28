//! Specified values as text, as CSSOM serialises them: what a declaration says, in one form for all the ways to say it.
//!
//! A longhand whose value is words, whole numbers or names is written as its computed value is.
//! One with lengths, colours or times keeps its units and names, so it is written from the
//! component values it was read from.

use super::*;
use crate::values::{is_math, number_function};
use lhtml_dom::QuirksMode;

/// Longhands that the table has as words although their values have lengths.
const WITH_LENGTHS: [L; 9] = [
    L::GridTemplateColumns,
    L::GridTemplateRows,
    L::GridAutoColumns,
    L::GridAutoRows,
    L::Translate,
    L::Rotate,
    L::Scale,
    L::ClipPath,
    L::BorderShape,
];

/// Longhands with a form of their own whose specified value has nothing the computed one loses.
const AS_COMPUTED: [L; 22] = [
    L::Cursor,
    L::TextOverflow,
    L::TextFit,
    L::HyphenateLimitChars,
    L::MaxLines,
    L::BlockEllipsis,
    L::GridTemplateAreas,
    L::BackgroundOrigin,
    L::BackgroundClip,
    L::BackgroundBlendMode,
    L::BackgroundAttachment,
    L::BackgroundRepeat,
    L::AnimationName,
    L::AnimationTimingFunction,
    L::AnimationIterationCount,
    L::AnimationDirection,
    L::AnimationPlayState,
    L::AnimationFillMode,
    L::TransitionProperty,
    L::Quotes,
    L::AspectRatio,
    L::TextEmphasisStyle,
];

/// Functions whose arguments may be a length without its unit when it is zero.
const TAKES_LENGTHS: [&str; 18] = [
    "translate",
    "translatex",
    "translatey",
    "translatez",
    "translate3d",
    "perspective",
    "blur",
    "drop-shadow",
    "inset",
    "rect",
    "xywh",
    "circle",
    "ellipse",
    "polygon",
    "minmax",
    "fit-content",
    "stretch",
    "repeat",
];

fn word_token(name: &str) -> ComponentValue {
    ComponentValue::Token(Token::Ident(name.into()))
}

fn space() -> ComponentValue {
    ComponentValue::Token(Token::Whitespace)
}

fn is_word(value: &ComponentValue, word: &str) -> bool {
    matches!(value.token(), Some(Token::Ident(name)) if name == word)
}

fn dimension(value: f64, unit: &str) -> ComponentValue {
    ComponentValue::Token(match unit {
        "" => return numeric(value),
        "%" => Token::Percentage(rounded(value)),
        _ => Token::Dimension {
            value: rounded(value),
            unit: unit.into(),
            integer: false,
        },
    })
}

/// A sum of numbers and units, by unit: numbers have none, and percentages have `%`.
type Sum = Vec<(String, f64)>;

fn add(sum: &mut Sum, unit: String, value: f64) {
    match sum.iter_mut().find(|(known, _)| *known == unit) {
        Some((_, total)) => *total += value,
        None => sum.push((unit, value)),
    }
}

/// The value of one operand of a calculation, when it is a sum.
fn operand(value: &ComponentValue) -> Option<Sum> {
    Some(match value {
        ComponentValue::Token(Token::Number { value, .. }) => vec![(String::new(), *value)],
        ComponentValue::Token(Token::Percentage(value)) => vec![("%".into(), *value)],
        ComponentValue::Token(Token::Dimension { value, unit, .. }) => {
            let unit = unit.to_ascii_lowercase();
            // The absolute units have fixed ratios.
            let (scale, unit) = match unit.as_str() {
                "in" => (96., "px"),
                "cm" => (96. / 2.54, "px"),
                "mm" => (96. / 25.4, "px"),
                "q" => (96. / 101.6, "px"),
                "pt" => (96. / 72., "px"),
                "pc" => (16., "px"),
                "ms" => (0.001, "s"),
                other => match angle_unit(other) {
                    Some(scale) => (scale, "deg"),
                    None => (1., other),
                },
            };
            vec![(unit.into(), value * scale)]
        }
        ComponentValue::Block {
            kind: BlockKind::Paren,
            contents,
        } => sum(contents)?,
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("calc") => sum(args)?,
        _ => return None,
    })
}

/// A calculation done as far as units allow. `None` for one that is more than a sum of
/// multiples, such as with a function in it.
fn sum(values: &[ComponentValue]) -> Option<Sum> {
    let mut parts = values.iter().filter(|v| !v.is_whitespace());
    let mut total = Sum::new();
    let mut sign = 1.;
    loop {
        let mut product = operand(parts.next()?)?;
        let next = loop {
            let Some(operator) = parts.next() else { break None };
            let Some(Token::Delim(operator @ ('*' | '/' | '+' | '-'))) = operator.token() else {
                return None;
            };
            if matches!(operator, '+' | '-') {
                break Some(*operator);
            }
            let factor = operand(parts.next()?)?;
            let plain = |sum: &Sum| match sum.as_slice() {
                [(unit, value)] if unit.is_empty() => Some(*value),
                _ => None,
            };
            let by = match (operator, plain(&factor), plain(&product)) {
                ('*', Some(by), _) => by,
                ('*', None, Some(by)) => {
                    product = factor;
                    by
                }
                ('/', Some(by), _) => 1. / by,
                _ => return None,
            };
            product.iter_mut().for_each(|(_, value)| *value *= by);
        };
        for (unit, value) in product {
            add(&mut total, unit, sign * value);
        }
        sign = match next {
            None => break,
            Some('-') => -1.,
            Some(_) => 1.,
        };
    }
    if total.iter().any(|(_, value)| !value.is_finite()) {
        return None;
    }
    // Numbers, then percentages, then units by name (css-values-4 §10.13).
    total.sort_by_key(|(unit, _)| (!unit.is_empty(), unit != "%", unit.clone()));
    Some(total)
}

fn write_sum(total: &Sum) -> Vec<ComponentValue> {
    let mut out = Vec::new();
    for (index, (unit, value)) in total.iter().enumerate() {
        let mut value = *value;
        if index > 0 {
            let sign = if value < 0. { '-' } else { '+' };
            value = value.abs();
            out.extend([space(), ComponentValue::Token(Token::Delim(sign)), space()]);
        }
        out.push(dimension(value, unit));
    }
    out
}

/// `calc()` and its like in one form: what can be added up is.
fn math(name: &str, args: &[ComponentValue]) -> ComponentValue {
    let calc = |args| ComponentValue::Function {
        name: "calc".into(),
        args,
    };
    if let Some(value) = number_function(name, args, 0).filter(|v| v.is_finite()) {
        return calc(vec![dimension(value, "")]);
    }
    let list = args.split(|v| v.token() == Some(&Token::Comma));
    let parts: Vec<_> = list
        .map(|part| match sum(part) {
            Some(total) => write_sum(&total),
            None => part
                .iter()
                .map(|value| match value {
                    ComponentValue::Function { name, args } => math(name, args),
                    ComponentValue::Block { kind, contents } => ComponentValue::Block {
                        kind: *kind,
                        contents: said(contents, false, false, false),
                    },
                    value => value.clone(),
                })
                .collect(),
        })
        .collect();
    ComponentValue::Function {
        name: name.to_ascii_lowercase(),
        args: parts.join(&ComponentValue::Token(Token::Comma)),
    }
}

/// A shorthand's specified value from those of its longhands, or nothing when no value of the shorthand gives them.
pub(crate) fn said_shorthand(id: ShorthandId, get: &dyn Fn(LonghandId) -> String) -> String {
    joined(id, get, true)
}

/// Component values as they were said, in lower case, with units kept, colours other than names
/// as `rgb()`, and a zero without a unit in px where only a length can stand (`lengths`).
pub(crate) fn said(values: &[ComponentValue], case: bool, lengths: bool, gradient: bool) -> Vec<ComponentValue> {
    let mut out = Vec::with_capacity(values.len());
    for v in values {
        match v {
            ComponentValue::Token(Token::Number { value, .. }) if lengths => out.push(dimension(*value, "px")),
            ComponentValue::Token(Token::Dimension { value, unit, .. }) => {
                out.push(dimension(*value, &unit.to_ascii_lowercase()));
            }
            ComponentValue::Token(Token::Hash { .. }) => match ValueParser::new(std::slice::from_ref(v)).color() {
                Some(Color::Rgba(value)) => out.extend(parsed(|text| color(value, text))),
                _ => out.push(v.clone()),
            },
            ComponentValue::Function { name, args } => {
                let name = name.to_ascii_lowercase();
                let own = match name.as_str() {
                    "rgb" | "rgba" | "hsl" | "hsla" | "hwb" => ValueParser::new(std::slice::from_ref(v)).color(),
                    _ => None,
                };
                match (name.as_str(), own) {
                    (name, _) if is_math(name) => out.push(math(name, args)),
                    (_, Some(Color::Rgba(value))) => out.extend(parsed(|text| color(value, text))),
                    _ => {
                        let gradient = gradient || name.ends_with("-gradient");
                        let lengths = !gradient && TAKES_LENGTHS.contains(&name.as_str());
                        let mut args = said(args, case, false, gradient);
                        if lengths {
                            for v in &mut args {
                                if matches!(v.token(), Some(Token::Number { value: 0., .. })) {
                                    *v = dimension(0., "px");
                                }
                            }
                        }
                        out.push(ComponentValue::Function { name, args });
                    }
                }
            }
            ComponentValue::Block { kind, contents } if *kind != BlockKind::Bracket => {
                out.push(ComponentValue::Block {
                    kind: *kind,
                    contents: said(contents, case, false, gradient),
                });
            }
            v => out.extend(settled(std::slice::from_ref(v), case, false)),
        }
    }
    out
}

fn trimmed(values: &[ComponentValue]) -> &[ComponentValue] {
    let start = values.iter().take_while(|v| v.is_whitespace()).count();
    let end = values
        .iter()
        .rposition(|v| !v.is_whitespace())
        .map_or(start, |at| at + 1);
    &values[start..end]
}

/// Two values where the second one says the same as leaving it out.
fn once(values: Vec<ComponentValue>) -> Vec<ComponentValue> {
    let parts: Vec<_> = values.iter().filter(|v| !v.is_whitespace()).collect();
    match parts.as_slice() {
        [a, b] if a == b => vec![(*a).clone()],
        _ => values,
    }
}

/// A position with both its axes, the horizontal one first.
fn position(values: Vec<ComponentValue>) -> Vec<ComponentValue> {
    let mut parts: Vec<Vec<ComponentValue>> = Vec::new();
    let side = |v: &ComponentValue| ["left", "right", "top", "bottom"].iter().any(|word| is_word(v, word));
    let count = values.iter().filter(|v| !v.is_whitespace()).count();
    for v in values.into_iter().filter(|v| !v.is_whitespace()) {
        let word = matches!(v.token(), Some(Token::Ident(_)));
        match parts.last_mut() {
            // Only among more than two values is an offset from the side before it.
            Some(last) if count > 2 && !word && side(&last[0]) => last.extend([space(), v]),
            _ => parts.push(vec![v]),
        }
    }
    let vertical = |part: &[ComponentValue]| is_word(&part[0], "top") || is_word(&part[0], "bottom");
    let horizontal = |part: &[ComponentValue]| is_word(&part[0], "left") || is_word(&part[0], "right");
    if parts.is_empty() {
        return Vec::new();
    }
    if parts.len() == 1 {
        parts.push(vec![word_token("center")]);
    }
    if vertical(&parts[0]) || horizontal(&parts[1]) {
        parts.swap(0, 1);
    }
    parts.join(&space())
}

/// A shadow: its colour, its lengths, `inset`.
fn shadow(values: Vec<ComponentValue>) -> Vec<ComponentValue> {
    let (mut colors, mut lengths, mut inset) = (Vec::new(), Vec::new(), Vec::new());
    for v in values.into_iter().filter(|v| !v.is_whitespace()) {
        if is_word(&v, "inset") {
            inset.push(v);
        } else if is_word(&v, "none") || ValueParser::new(std::slice::from_ref(&v)).color().is_none() {
            lengths.push(v);
        } else {
            colors.push(v);
        }
    }
    spaced(colors.into_iter().chain(lengths).chain(inset))
}

fn spaced(parts: impl IntoIterator<Item = ComponentValue>) -> Vec<ComponentValue> {
    let mut out = Vec::new();
    for v in parts {
        if !out.is_empty() {
            out.push(space());
        }
        out.push(v);
    }
    out
}

/// Whether a number at the top of the value can only be a length without its unit.
fn takes_length(id: L) -> bool {
    match id {
        L::LineHeight | L::StrokeWidth | L::Rotate | L::Scale | L::ClipPath | L::BorderShape | L::ObjectViewBox => {
            false
        }
        L::BorderSpacing
        | L::BackgroundPosition
        | L::BackgroundPositionX
        | L::BackgroundPositionY
        | L::BackgroundSize
        | L::TransformOrigin
        | L::TextIndent
        | L::TextDecorationInset
        | L::TextDecorationThickness
        | L::OverflowClipMargin
        | L::FitTolerance
        | L::VerticalAlign => true,
        id => {
            WITH_LENGTHS.contains(&id)
                || matches!(
                    KINDS[id.index()].1,
                    Kind::Px(_)
                        | Kind::PxOr(..)
                        | Kind::Length(_)
                        | Kind::LengthOr(..)
                        | Kind::MaxLength(_)
                        | Kind::Pair(_)
                        | Kind::Radius(_)
                        | Kind::Shadows(..)
                )
        }
    }
}

/// Whether the computed value says all that the specified one does.
fn as_computed(id: L, value: &[ComponentValue]) -> bool {
    let own = match KINDS[id.index()].1 {
        Kind::Word(_) => !WITH_LENGTHS.contains(&id),
        Kind::Words(..)
        | Kind::IntegerOr(..)
        | Kind::GridLine(_)
        | Kind::Counters(_)
        | Kind::TextOr(..)
        | Kind::Easings(_) => true,
        _ => AS_COMPUTED.contains(&id),
    };
    let math = |v: &ComponentValue| matches!(v, ComponentValue::Function { name, .. } if is_math(name));
    // `open` alone gets its shape only when it is computed.
    let word = id == L::TextEmphasisStyle && value.len() == 1;
    own && !word && !value.iter().any(math)
}

/// A longhand's value from its declaration alone, as it is for an element without a context.
/// Relative units and the names of colours are lost here.
pub(crate) fn declared(declaration: &PropertyDeclaration) -> String {
    if matches!(
        declaration.typed(),
        PropertyDeclaration::TextAlign(TextAlign::MatchParent)
            | PropertyDeclaration::TextAlignLast(Some(TextAlign::MatchParent))
    ) {
        return "match-parent".into();
    }
    let Some(id) = declaration.id() else {
        return String::new();
    };
    let metrics = FontUnitMetrics::default;
    let parent = ComputedValues::initial();
    let cx = ComputeContext {
        parent: &parent,
        lengths: LengthContext {
            font_metrics: &metrics,
            font_size: MEDIUM_FONT_SIZE,
            root_font: Some(crate::values::RootFont::fallback(MEDIUM_FONT_SIZE)),
            line_height: crate::values::LineUnit::Px(0.),
            viewport_width: 0.,
            viewport_height: 0.,
        },
        quirks_mode: QuirksMode::NoQuirks,
        color_scheme: crate::media::ColorScheme::Light,
    };
    let mut style = ComputedValues::initial();
    style.apply(declaration, &cx);
    let text = style.text(id, &Links::NONE);
    if text == parent.text(id, &Links::NONE) {
        return initial(id);
    }
    text
}

/// The initial value of a longhand as it would be said in a declaration.
pub fn initial(id: L) -> String {
    match id {
        L::Color => "canvastext",
        L::BackgroundColor => "transparent",
        L::FontSize
        | L::OutlineWidth
        | L::ColumnRuleWidth
        | L::RowRuleWidth
        | L::BorderTopWidth
        | L::BorderRightWidth
        | L::BorderBottomWidth
        | L::BorderLeftWidth => "medium",
        L::FontWeight | L::FontStretch | L::WordSpacing => "normal",
        L::OutlineColor => "auto",
        L::BackgroundPosition => "0% 0%",
        L::BackgroundPositionX | L::BackgroundPositionY => "0%",
        _ if matches!(KINDS[id.index()].1, Kind::Color(_)) => "currentcolor",
        _ => return ComputedValues::initial().text(id, &Links::NONE),
    }
    .into()
}

/// The specified value of a longhand from the component values that the parser accepted for it.
/// `declaration` is what the parser made of them.
pub(crate) fn specified(id: L, value: &[ComponentValue], declaration: Option<&PropertyDeclaration>) -> String {
    let value = trimmed(value);
    if as_computed(id, value)
        && let Some(declaration) = declaration
    {
        return declared(declaration);
    }
    let each = |one: fn(Vec<ComponentValue>) -> Vec<ComponentValue>, value: Vec<ComponentValue>| {
        let layers = value.split(|v| v.token() == Some(&Token::Comma));
        let layers: Vec<_> = layers.map(|layer| one(trimmed(layer).to_vec())).collect();
        layers.join(&ComponentValue::Token(Token::Comma))
    };
    // The names in these are the author's.
    let line = matches!(KINDS[id.index()].1, Kind::GridLine(_));
    let own_names = line || matches!(id, L::Content | L::FontFamily);
    let mut value = said(value, own_names, takes_length(id), false);
    match id {
        L::BorderSpacing
        | L::BorderTopLeftRadius
        | L::BorderTopRightRadius
        | L::BorderBottomRightRadius
        | L::BorderBottomLeftRadius
        | L::TextDecorationInset => value = once(value),
        L::BackgroundPosition | L::ObjectPosition => value = each(position, value),
        L::TransformOrigin => {
            // The third value is a depth, not an offset.
            let mut parts: Vec<_> = value.into_iter().filter(|v| !v.is_whitespace()).collect();
            let depth = parts.split_off(parts.len().min(2));
            value = spaced(position(parts).into_iter().filter(|v| !v.is_whitespace()).chain(depth));
        }
        L::BackgroundSize => {
            value = each(
                |mut size| {
                    let count = size.iter().filter(|v| !v.is_whitespace()).count();
                    let word = |v: &ComponentValue| ["auto", "contain", "cover"].iter().any(|word| is_word(v, word));
                    if count == 1 && !word(&size[0]) {
                        size.extend([space(), word_token("auto")]);
                    } else if count == 2 && size.iter().all(|v| v.is_whitespace() || is_word(v, "auto")) {
                        size.truncate(1);
                    }
                    size
                },
                value,
            );
        }
        L::BoxShadow | L::TextShadow => value = each(shadow, value),
        L::TextIndent | L::OverflowClipMargin => {
            // The word goes last in the one, and first in the other.
            let last = id == L::TextIndent;
            let mut parts: Vec<_> = value.into_iter().filter(|v| !v.is_whitespace()).collect();
            parts.sort_by_key(|v| {
                (
                    matches!(v.token(), Some(Token::Ident(_))) == last,
                    is_word(v, "each-line"),
                )
            });
            value = spaced(parts);
        }
        L::FontSizeAdjust => {
            if let [metric, rest @ ..] = value.as_slice()
                && is_word(metric, "ex-height")
            {
                value = trimmed(rest).to_vec();
            }
        }
        L::FontStyle => {
            let still = |v: &ComponentValue| matches!(v.token(), Some(Token::Dimension { value: 0., .. }));
            if value.iter().any(still) {
                value = vec![word_token("normal")];
            }
        }
        L::FontFamily => value = each(family_name, value),
        L::Opacity => {
            for v in &mut value {
                if let ComponentValue::Token(Token::Percentage(p)) = v {
                    *v = numeric(*p / 100.);
                }
            }
        }
        L::Scale => {
            let style = ComputedValues::initial();
            return style.written_text(id, &value);
        }
        L::GridTemplateColumns | L::GridTemplateRows => value = joined_names(value),
        _ if line => {
            let span =
                |v: &&mut ComponentValue| matches!(v.token(), Some(Token::Ident(w)) if w.eq_ignore_ascii_case("span"));
            for v in value.iter_mut().filter(span) {
                *v = word_token("span");
            }
        }
        _ => {}
    }
    let mut out = String::new();
    write_values(&mut out, &value, false);
    out
}

/// A font's name in the author's letters, without quotes when it reads the same, or a generic
/// family's name in small ones.
fn family_name(mut name: Vec<ComponentValue>) -> Vec<ComponentValue> {
    const GENERIC: [&str; 11] = [
        "serif",
        "sans-serif",
        "monospace",
        "cursive",
        "fantasy",
        "system-ui",
        "math",
        "ui-serif",
        "ui-sans-serif",
        "ui-monospace",
        "ui-rounded",
    ];
    let generic = |word: &str| GENERIC.iter().any(|generic| word.eq_ignore_ascii_case(generic));
    if let [ComponentValue::Token(Token::Ident(word))] = &mut name[..]
        && generic(word)
    {
        *word = word.to_ascii_lowercase();
    } else if let [ComponentValue::Token(Token::String(text))] = &name[..] {
        let words = parse_component_values(text);
        let plain = words
            .iter()
            .all(|v| matches!(v.token(), Some(Token::Ident(_) | Token::Whitespace)));
        let mut bare = String::new();
        write_values(&mut bare, &words, false);
        const RESERVED: [&str; 7] = [
            "initial",
            "inherit",
            "unset",
            "revert",
            "revert-layer",
            "revert-rule",
            "default",
        ];
        let reserved = generic(text) || RESERVED.iter().any(|word| text.eq_ignore_ascii_case(word));
        if !text.is_empty() && plain && !reserved && bare == *text {
            return words;
        }
    }
    name
}

/// Line names that name nothing say nothing, and two lists side by side, as beside a row of
/// areas, are one. In a subgrid each list stands for a line.
fn joined_names(values: Vec<ComponentValue>) -> Vec<ComponentValue> {
    if values.first().is_some_and(|v| is_word(v, "subgrid")) {
        return values;
    }
    let empty = |v: &ComponentValue| matches!(v, ComponentValue::Block { kind: BlockKind::Bracket, contents } if contents.iter().all(ComponentValue::is_whitespace));
    let mut out: Vec<ComponentValue> = Vec::new();
    for v in values {
        let v = match v {
            v if empty(&v) => continue,
            ComponentValue::Function { name, args } if name == "repeat" => ComponentValue::Function {
                name,
                args: joined_names(args),
            },
            v => v,
        };
        if let ComponentValue::Block {
            kind: BlockKind::Bracket,
            contents: more,
        } = &v
        {
            let before = out.iter_mut().rev().find(|v| !v.is_whitespace());
            if let Some(ComponentValue::Block {
                kind: BlockKind::Bracket,
                contents,
            }) = before
            {
                contents.push(space());
                contents.extend(more.iter().cloned());
                continue;
            }
        }
        if v.is_whitespace() && out.last().is_none_or(ComponentValue::is_whitespace) {
            continue;
        }
        out.push(v);
    }
    while out.last().is_some_and(ComponentValue::is_whitespace) {
        out.pop();
    }
    out
}
