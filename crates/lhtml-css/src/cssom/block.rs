//! Declaration blocks (CSSOM §6): the longhands of a `style` attribute or of a rule with their
//! specified values, in order.

use std::sync::{Arc, OnceLock};

use lhtml_dom::QuirksMode;

use crate::computed::{custom, declared, initial, said, said_shorthand, specified};
use crate::properties::{PropertyDeclaration, canonical_name, contains_var};
use crate::serialize::{write_ident, write_values};
use crate::stylesheet::{Appearance, WORD_SPACE_TRANSFORM, WordSpaceTransform, property_name, read_declaration};
use crate::syntax::{ComponentValue, Declaration, Token, parse_component_values, parse_declaration_list};
use crate::values::{Said, ValueParser};
use crate::{LonghandId, ShorthandId};
use LonghandId as L;

/// Properties that follow the writing mode, which the engine keeps as the physical ones here.
const FLOW: [(&str, LonghandId); 2] = [("overflow-block", L::OverflowY), ("overflow-inline", L::OverflowX)];

/// Names that only stand for a newer one.
const OLDER: [&str; 16] = [
    "word-wrap",
    "grid-gap",
    "grid-row-gap",
    "grid-column-gap",
    "-webkit-align-content",
    "-webkit-align-items",
    "-webkit-align-self",
    "-webkit-flex",
    "-webkit-flex-basis",
    "-webkit-flex-direction",
    "-webkit-flex-flow",
    "-webkit-flex-grow",
    "-webkit-flex-shrink",
    "-webkit-flex-wrap",
    "-webkit-justify-content",
    "-webkit-order",
];

/// What a declaration in a block is of. Shorthands are split.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Property {
    Longhand(LonghandId),
    /// One of [`FLOW`], by its place there.
    Flow(usize),
    /// A custom property, or one that the registry of longhands does not have.
    Named(String),
}

impl Property {
    fn name(&self) -> &str {
        match self {
            Property::Longhand(id) => id.name(),
            Property::Flow(at) => FLOW[*at].0,
            Property::Named(name) => name,
        }
    }

    /// The physical and the flow-relative properties that share a value, and which of the two this is.
    fn group(&self) -> Option<(u8, bool)> {
        let (id, flow) = match self {
            Property::Longhand(id) => (*id, false),
            Property::Flow(at) => (FLOW[*at].1, true),
            Property::Named(_) => return None,
        };
        Some(match id {
            L::MarginInlineStart | L::MarginInlineEnd | L::MarginBlockStart | L::MarginBlockEnd => (0, true),
            L::MarginTop | L::MarginRight | L::MarginBottom | L::MarginLeft => (0, flow),
            L::PaddingInlineStart | L::PaddingInlineEnd | L::PaddingBlockStart | L::PaddingBlockEnd => (1, true),
            L::PaddingTop | L::PaddingRight | L::PaddingBottom | L::PaddingLeft => (1, flow),
            L::InlineSize | L::BlockSize => (2, true),
            L::Width | L::Height => (2, flow),
            L::MinInlineSize | L::MinBlockSize => (3, true),
            L::MinWidth | L::MinHeight => (3, flow),
            L::MaxInlineSize | L::MaxBlockSize => (4, true),
            L::MaxWidth | L::MaxHeight => (4, flow),
            L::BorderTopWidth | L::BorderRightWidth | L::BorderBottomWidth | L::BorderLeftWidth => (7, flow),
            L::BorderInlineStartWidth | L::BorderInlineEndWidth | L::BorderBlockStartWidth | L::BorderBlockEndWidth => {
                (7, true)
            }
            L::BorderTopStyle | L::BorderRightStyle | L::BorderBottomStyle | L::BorderLeftStyle => (8, flow),
            L::BorderInlineStartStyle | L::BorderInlineEndStyle | L::BorderBlockStartStyle | L::BorderBlockEndStyle => {
                (8, true)
            }
            L::BorderTopColor | L::BorderRightColor | L::BorderBottomColor | L::BorderLeftColor => (9, flow),
            L::BorderInlineStartColor | L::BorderInlineEndColor | L::BorderBlockStartColor | L::BorderBlockEndColor => {
                (9, true)
            }
            L::OverflowX | L::OverflowY => (5, flow),
            L::ContainIntrinsicInlineSize | L::ContainIntrinsicBlockSize => (6, true),
            L::ContainIntrinsicWidth | L::ContainIntrinsicHeight => (6, flow),
            _ => return None,
        })
    }

    /// Whether both can set the same, seen from different sides, so that their order counts.
    fn rivals(&self, other: &Property) -> bool {
        matches!((self.group(), other.group()), (Some((a, x)), Some((b, y))) if a == b && x != y)
    }
}

/// A property that stands for others in a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shorthand {
    Of(ShorthandId),
    PaddingBlock,
    PaddingInline,
}

impl Shorthand {
    fn from_name(name: &str) -> Option<Shorthand> {
        match name {
            "padding-block" => Some(Shorthand::PaddingBlock),
            "padding-inline" => Some(Shorthand::PaddingInline),
            _ => ShorthandId::from_name(name).map(Shorthand::Of),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Shorthand::Of(id) => id.name(),
            Shorthand::PaddingBlock => "padding-block",
            Shorthand::PaddingInline => "padding-inline",
        }
    }

    fn longhands(self) -> Vec<Property> {
        let ids: &[LonghandId] = match self {
            Shorthand::Of(id) => id.longhands(),
            Shorthand::PaddingBlock => &[L::PaddingBlockStart, L::PaddingBlockEnd],
            Shorthand::PaddingInline => &[L::PaddingInlineStart, L::PaddingInlineEnd],
        };
        ids.iter().copied().map(Property::Longhand).collect()
    }

    /// Every shorthand with its longhands, in the order in which CSSOM prefers them.
    fn all() -> &'static [(Shorthand, Vec<Property>)] {
        static ALL: OnceLock<Vec<(Shorthand, Vec<Property>)>> = OnceLock::new();
        ALL.get_or_init(|| {
            let ids = ShorthandId::ALL.iter().copied().map(Shorthand::Of);
            let own = [Shorthand::PaddingBlock, Shorthand::PaddingInline];
            let mut all: Vec<_> = ids.chain(own).map(|short| (short, short.longhands())).collect();
            all.sort_by_key(|(short, parts)| (std::cmp::Reverse(parts.len()), short.name().starts_with('-')));
            all
        })
    }
}

const WIDE_KEYWORDS: [&str; 5] = ["initial", "inherit", "unset", "revert", "revert-layer"];

/// The CSS-wide keyword that the value is.
fn wide_keyword(value: &[ComponentValue]) -> Option<String> {
    let mut input = ValueParser::new(value);
    let word = input.ident().filter(|_| input.is_exhausted())?;
    WIDE_KEYWORDS.contains(&word.as_str()).then_some(word)
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Text(String),
    /// A value with `var()` in it.
    Later(String),
    /// Part of a shorthand with `var()` in it, whose text says nothing about one longhand.
    Part(Shorthand, Arc<str>),
}

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    property: Property,
    value: Value,
    important: bool,
}

enum Named {
    One(Property),
    Several(Shorthand),
}

/// What a name says, by its own name: an older one is another name for it.
fn named(name: &str) -> Option<Named> {
    if name.starts_with("--") {
        return (name.len() > 2).then(|| Named::One(Property::Named(name.to_owned())));
    }
    let name = name.to_ascii_lowercase();
    if name == "appearance" || name == WORD_SPACE_TRANSFORM {
        return Some(Named::One(Property::Named(name)));
    }
    if let Some(at) = FLOW.iter().position(|(flow, _)| *flow == name) {
        return Some(Named::One(Property::Flow(at)));
    }
    let name = canonical_name(property_name(&name));
    match LonghandId::from_name(name) {
        Some(id) => Some(Named::One(Property::Longhand(id))),
        None => Shorthand::from_name(name).map(Named::Several),
    }
}

/// Every name that [`Block`] knows, older ones too.
pub fn property_names() -> impl Iterator<Item = &'static str> {
    let own = ["appearance", WORD_SPACE_TRANSFORM, "padding-block", "padding-inline"];
    let longhands = LonghandId::ALL.iter().map(|id| id.name());
    let shorthands = ShorthandId::ALL.iter().map(|id| id.name());
    longhands
        .chain(shorthands)
        .chain(FLOW.map(|(name, _)| name))
        .chain(own)
        .chain(OLDER)
}

/// CSS Syntax's `<declaration-value>`: no `;` or `!` outside a block, and no broken token anywhere.
pub fn is_value(values: &[ComponentValue]) -> bool {
    fn sound(values: &[ComponentValue]) -> bool {
        values.iter().all(|value| match value {
            ComponentValue::Token(token) => !matches!(
                token,
                Token::BadString | Token::BadUrl | Token::RightBrace | Token::RightBracket | Token::RightParen
            ),
            ComponentValue::Function { args, .. } => sound(args),
            ComponentValue::Block { contents, .. } => sound(contents),
        })
    }
    let ends = |value: &ComponentValue| matches!(value.token(), Some(Token::Semicolon | Token::Delim('!')));
    sound(values) && !values.iter().any(ends)
}

fn trim(values: &[ComponentValue]) -> &[ComponentValue] {
    let start = values.iter().take_while(|v| v.is_whitespace()).count();
    let end = values
        .iter()
        .rposition(|v| !v.is_whitespace())
        .map_or(start, |at| at + 1);
    &values[start..end]
}

fn text(values: &[ComponentValue]) -> String {
    let mut out = String::new();
    write_values(&mut out, values, false);
    out
}

/// Where a block stands, which decides what can be declared in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Context {
    /// A style rule or a `style` attribute.
    #[default]
    Style,
    /// A block of `@keyframes`: no animation of the animation, and nothing important.
    Keyframe,
    /// `@page`: the properties of a page's box and its text.
    Page,
    /// `@font-face`: its descriptors.
    FontFace,
}

/// The descriptors of `@font-face`.
const DESCRIPTORS: [&str; 15] = [
    "font-family",
    "src",
    "font-style",
    "font-weight",
    "font-stretch",
    "font-width",
    "font-display",
    "font-feature-settings",
    "font-language-override",
    "font-named-instance",
    "font-variation-settings",
    "unicode-range",
    "ascent-override",
    "descent-override",
    "line-gap-override",
];

/// What the declaration sets in a block that stands there.
fn read_in(context: Context, name: &str, value: &[ComponentValue], quirks: QuirksMode) -> Vec<(Property, Value)> {
    if context == Context::FontFace {
        let name = name.to_ascii_lowercase();
        let known = DESCRIPTORS.contains(&name.as_str()) || name == "size-adjust";
        let value = trim(value);
        if !known || value.is_empty() || !is_value(value) {
            return Vec::new();
        }
        let least = matches!(value, [ComponentValue::Token(Token::Percentage(p))] if *p >= 0.);
        let valid = match name.as_str() {
            "ascent-override" | "descent-override" | "line-gap-override" => {
                least
                    || matches!(value, [ComponentValue::Token(Token::Ident(word))] if word.eq_ignore_ascii_case("normal"))
            }
            "size-adjust" => least,
            _ => true,
        };
        let value = Value::Text(text(&said(value, true, false, false)));
        return if valid {
            vec![(Property::Named(name), value)]
        } else {
            Vec::new()
        };
    }
    let mut out = read(name, value, quirks).unwrap_or_default();
    out.retain(|(property, _)| {
        let name = property.name();
        match context {
            Context::Keyframe => !name.starts_with("animation-") || name == "animation-timing-function",
            Context::Page => PAGE.iter().any(|part| name.starts_with(part)),
            _ => true,
        }
    });
    out
}

/// How the names of the properties begin that apply to a page (css-page-3, appendix A).
const PAGE: [&str; 24] = [
    "--",
    "background",
    "border",
    "color",
    "counter-",
    "direction",
    "font",
    "height",
    "letter-spacing",
    "line-height",
    "margin",
    "max-",
    "min-",
    "outline",
    "overflow",
    "padding",
    "quotes",
    "text-",
    "unicode-bidi",
    "vertical-align",
    "visibility",
    "white-space",
    "width",
    "word-spacing",
];

/// The longhands that a declaration sets, with their values; nothing when it is invalid.
fn read(name: &str, value: &[ComponentValue], quirks: QuirksMode) -> Option<Vec<(Property, Value)>> {
    let name = named(name)?;
    if !is_value(value) || !crate::properties::valid_vars(value) {
        return None;
    }
    if let Named::One(Property::Named(own)) = &name
        && own.starts_with("--")
    {
        let value = Value::Text(custom(value));
        return Some(vec![(Property::Named(own.clone()), value)]);
    }
    let value = trim(value);
    let all = |value: Value| match &name {
        Named::One(property) => vec![(property.clone(), value)],
        Named::Several(short) => short.longhands().into_iter().map(|id| (id, value.clone())).collect(),
    };
    if let Some(word) = wide_keyword(value) {
        return Some(all(Value::Text(word)));
    }
    if contains_var(value) {
        let mut text = String::new();
        write_values(&mut text, value, true);
        return Some(all(match &name {
            Named::One(_) => Value::Later(text),
            Named::Several(short) => Value::Part(*short, text.into()),
        }));
    }
    let short = match &name {
        Named::One(Property::Named(own)) => {
            let valid = match own.as_str() {
                "appearance" => Appearance::parse(value).is_some(),
                _ => WordSpaceTransform::parse(value).is_some(),
            };
            return valid.then(|| all(Value::Text(text(&said(value, false, false, false)))));
        }
        Named::One(property) => {
            let id = match property {
                Property::Longhand(id) => *id,
                Property::Flow(at) => FLOW[*at].1,
                Property::Named(_) => unreachable!("above"),
            };
            let (declarations, _) = read_declaration(id.name(), value, quirks)?;
            return Some(all(Value::Text(specified(id, value, declarations.first()))));
        }
        Named::Several(short) => *short,
    };
    let Shorthand::Of(id) = short else {
        // One value, or one for each side.
        let sides: Vec<_> = value.iter().filter(|v| !v.is_whitespace()).collect();
        let (first, second) = match sides.as_slice() {
            [one] => (one, one),
            [first, second] => (first, second),
            _ => return None,
        };
        if sides.len() == 2
            && sides
                .iter()
                .any(|side| wide_keyword(std::slice::from_ref(*side)).is_some())
        {
            return None;
        }
        let mut out = Vec::new();
        for (property, side) in short.longhands().into_iter().zip([first, second]) {
            out.append(&mut read(property.name(), std::slice::from_ref(*side), quirks)?);
        }
        return Some(out);
    };
    let (declarations, parts) = read_declaration(id.name(), value, quirks)?;
    let texts = id.longhands().iter().map(|&longhand| {
        let own: Vec<_> = parts.iter().filter(|part| part.id == longhand).collect();
        let declaration = declarations.iter().find(|d| d.id() == Some(longhand));
        // The declaration of a list is that of all its layers.
        let single = declaration.filter(|_| own.len() == 1);
        let layers: Vec<String> = own
            .into_iter()
            .map(|part| match &part.said {
                Said::Here(range) => specified(longhand, &value[range.clone()], single),
                Said::Made(values) => specified(longhand, values, single),
                Said::Omitted => initial(longhand),
            })
            .collect();
        let text = match declaration {
            _ if !layers.is_empty() => layers.join(", "),
            None | Some(PropertyDeclaration::CssWide(..)) => initial(longhand),
            Some(declaration) => declared(declaration),
        };
        Value::Text(text)
    });
    Some(short.longhands().into_iter().zip(texts).collect())
}

/// A CSS declaration block. Shorthands are split, invalid declarations are not in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    entries: Vec<Entry>,
    context: Context,
}

impl Block {
    /// The block that the text between a rule's braces, or a `style` attribute, says.
    pub fn parse(css: &str, quirks: QuirksMode) -> Block {
        Block::from_declarations(&parse_declaration_list(css), quirks, Context::Style)
    }

    pub fn from_declarations(declarations: &[Declaration], quirks: QuirksMode, context: Context) -> Block {
        let mut block = Block {
            entries: Vec::new(),
            context,
        };
        for Declaration { name, value, important } in declarations {
            if *important && context == Context::Keyframe {
                continue;
            }
            for (property, value) in read_in(context, name, value, quirks) {
                if let Some(at) = block.position(&property) {
                    if block.entries[at].important && !important {
                        continue;
                    }
                    block.entries.remove(at);
                }
                block.entries.push(Entry {
                    property,
                    value,
                    important: *important,
                });
            }
        }
        block
    }

    /// Says all of the block anew. The place it stands in stays.
    pub fn set_text(&mut self, css: &str, quirks: QuirksMode) {
        *self = Block::from_declarations(&parse_declaration_list(css), quirks, self.context);
    }

    /// How many longhands are declared.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The name of a declared longhand, by its place.
    pub fn name(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(|entry| entry.property.name())
    }

    fn named(&self, name: &str) -> Option<Named> {
        if self.context == Context::FontFace {
            return Some(Named::One(Property::Named(name.to_ascii_lowercase())));
        }
        named(name)
    }

    fn position(&self, property: &Property) -> Option<usize> {
        self.entries.iter().position(|entry| entry.property == *property)
    }

    /// The declarations of all the properties, or nothing when one is missing.
    fn all_of(&self, properties: &[Property]) -> Option<Vec<&Entry>> {
        properties
            .iter()
            .map(|property| Some(&self.entries[self.position(property)?]))
            .collect()
    }

    /// The specified value of a longhand or shorthand; empty when there is none.
    pub fn value(&self, name: &str) -> String {
        match self.named(name) {
            None => String::new(),
            Some(Named::One(property)) => match self.position(&property).map(|at| &self.entries[at].value) {
                Some(Value::Text(text) | Value::Later(text)) => text.clone(),
                None | Some(Value::Part(..)) => String::new(),
            },
            Some(Named::Several(short)) => self
                .all_of(&short.longhands())
                .map_or_else(String::new, |entries| together(short, &entries)),
        }
    }

    /// Whether the property is declared `!important`; a shorthand is when all its longhands are.
    pub fn is_important(&self, name: &str) -> bool {
        let entries = match self.named(name) {
            None => None,
            Some(Named::One(property)) => self.all_of(&[property]),
            Some(Named::Several(short)) => self.all_of(&short.longhands()),
        };
        entries.is_some_and(|entries| entries.iter().all(|entry| entry.important))
    }

    /// Declares a property, and says whether that changed the block. An empty value removes the
    /// property; an unknown property and an invalid value do nothing.
    pub fn set(&mut self, name: &str, value: &str, important: bool) -> bool {
        if value.is_empty() {
            return self.remove(name);
        }
        if important && self.context == Context::Keyframe {
            return false;
        }
        let new = read_in(self.context, name, &parse_component_values(value), QuirksMode::NoQuirks);
        let mut changed = false;
        for (property, value) in new {
            let entry = Entry {
                property,
                value,
                important,
            };
            match self.position(&entry.property) {
                // Its place matters only to a later declaration that can set the same.
                Some(at)
                    if !self.entries[at + 1..]
                        .iter()
                        .any(|later| later.property.rivals(&entry.property)) =>
                {
                    changed |= self.entries[at] != entry;
                    self.entries[at] = entry;
                }
                at => {
                    if let Some(at) = at {
                        self.entries.remove(at);
                    }
                    self.entries.push(entry);
                    changed = true;
                }
            }
        }
        changed
    }

    /// Removes a longhand or all those of a shorthand, and says whether there was one.
    pub fn remove(&mut self, name: &str) -> bool {
        let gone = match self.named(name) {
            None => return false,
            Some(Named::One(property)) => vec![property],
            Some(Named::Several(short)) => short.longhands(),
        };
        let count = self.entries.len();
        self.entries.retain(|entry| !gone.contains(&entry.property));
        self.entries.len() != count
    }

    /// The block as text, with shorthands where they say the same.
    pub fn text(&self) -> String {
        let mut out = String::new();
        let mut left: Vec<bool> = vec![true; self.entries.len()];
        for (at, entry) in self.entries.iter().enumerate() {
            if !left[at] {
                continue;
            }
            for (short, properties) in Shorthand::all() {
                if !left[at] || !properties.contains(&entry.property) {
                    continue;
                }
                let places: Option<Vec<usize>> = properties.iter().map(|property| self.position(property)).collect();
                let Some(places) = places.filter(|places| places.iter().all(|&place| left[place])) else {
                    continue;
                };
                // Joining would move a value past others of its group.
                let last = *places.iter().max().expect("a shorthand has longhands");
                let group = |place: usize| self.entries[place].property.group().map(|(group, _)| group);
                let crosses = |between: usize| {
                    !places.contains(&between)
                        && group(between).is_some()
                        && places.iter().any(|&place| group(place) == group(between))
                };
                if (at..last).any(crosses) {
                    continue;
                }
                let entries: Vec<&Entry> = places.iter().map(|&place| &self.entries[place]).collect();
                let value = together(*short, &entries);
                if value.is_empty() {
                    continue;
                }
                write_declaration(&mut out, short.name(), &value, entry.important);
                places.iter().for_each(|&place| left[place] = false);
            }
            if left[at] {
                let value = match &entry.value {
                    Value::Text(text) | Value::Later(text) => text,
                    Value::Part(..) => "",
                };
                write_declaration(&mut out, entry.property.name(), value, entry.important);
                left[at] = false;
            }
        }
        out
    }
}

fn write_declaration(out: &mut String, name: &str, value: &str, important: bool) {
    if !out.is_empty() {
        out.push(' ');
    }
    write_ident(out, name);
    out.push(':');
    if !value.is_empty() {
        out.push(' ');
        out.push_str(value);
    }
    out.push_str(if important { " !important;" } else { ";" });
}

/// A shorthand's value from the declarations of its longhands, in its order; empty when it
/// cannot say them.
fn together(short: Shorthand, entries: &[&Entry]) -> String {
    let first = entries[0];
    if entries.iter().any(|entry| entry.important != first.important) {
        return String::new();
    }
    if let Value::Part(whole, text) = &first.value
        && *whole == short
        && entries.iter().all(|entry| entry.value == first.value)
    {
        return text.to_string();
    }
    let mut texts = Vec::new();
    for entry in entries {
        match &entry.value {
            Value::Text(text) => texts.push(text.as_str()),
            Value::Later(_) | Value::Part(..) => return String::new(),
        }
    }
    let same = texts.iter().all(|text| *text == texts[0]);
    if texts.iter().any(|text| WIDE_KEYWORDS.contains(text)) {
        return if same { texts[0].to_owned() } else { String::new() };
    }
    match short {
        Shorthand::Of(id) => {
            let at = |longhand| id.longhands().iter().position(|&known| known == longhand);
            said_shorthand(id, &|longhand| {
                at(longhand).map_or_else(String::new, |at| texts[at].to_owned())
            })
        }
        _ if same => texts[0].to_owned(),
        _ => texts.join(" "),
    }
}
