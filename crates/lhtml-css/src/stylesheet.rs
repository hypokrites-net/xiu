//! Style sheets: their origin, their rules and the declaration blocks the cascade reads.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use lhtml_dom::QuirksMode;
use url::Url;

use crate::media::{MediaContext, evaluate};
use crate::properties::{
    BackgroundImage, Content, ContentItem, DeclarationError, LonghandId, PropertyDeclaration, contains_var,
};
use crate::selectors::{Namespaces, Selector, parse_namespaced};
use crate::syntax::{
    BlockItem, BlockKind, ComponentValue, Declaration, Rule, Token, block_contents, declarations,
    parse_declaration_list, parse_stylesheet, rules,
};
use crate::values::{Part, ValueParser, image_resolution, parse_gradient, resolve_gradient_tokens};

/// Where a style sheet comes from (CSS Cascade 4's origins).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    /// The user agent's: the HTML standard's Rendering section ([`crate::ua`]).
    UserAgent,
    /// The user's own style sheet.
    User,
    /// The page's: `<style>`, `<link rel=stylesheet>`, `style` attributes, and the
    /// presentational hints of old markup.
    Author,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Importance {
    Normal,
    Important,
}

/// The longhand declarations of one rule (or one `style` attribute), in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeclarationBlock {
    pub declarations: Vec<(PropertyDeclaration, Importance)>,
    pub(crate) appearance: Vec<(Appearance, Importance)>,
    // Positions of longhands that must reparse their whole pair after substitution.
    pub(crate) pending_padding_pairs: HashMap<usize, PaddingAxis>,
    pub(crate) content_images: Vec<Arc<ContentImages>>,
}

/// Images interleaved with the text-producing items of a single content list.
/// Keep the slots shared with the loader, even when the same list wins on many nodes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ContentImages {
    pub items: Arc<[ContentItem]>,
    pub images: Vec<(usize, Arc<OnceLock<usize>>, f32)>,
}

fn mixed_content(values: &[ComponentValue], quirks: QuirksMode, urls: &SheetUrls) -> Option<ContentImages> {
    // Use the longhand parser for each component so only valid content items
    // and images are allowed. A bad component invalidates the whole declaration.
    // Match the bound on plain content lists in the longhand parser.
    const MAX_CONTENT_ITEMS: usize = 1024;
    let mut items = Vec::new();
    let mut images = Vec::new();
    for (i, value) in values.iter().filter(|v| !v.is_whitespace()).enumerate() {
        if i >= MAX_CONTENT_ITEMS {
            return None;
        }
        let parsed = parse_declaration("content", std::slice::from_ref(value), quirks).ok()?;
        match parsed.as_slice() {
            [PropertyDeclaration::Content(Some(Content::Image((BackgroundImage::Url(url), density))))] => {
                if let Some(slot) = urls.seen_images.get(url) {
                    images.push((items.len(), slot.clone(), *density));
                }
            }
            [PropertyDeclaration::Content(Some(Content::Text(text)))] => items.push(ContentItem::Text(text.clone())),
            [PropertyDeclaration::Content(Some(Content::Items(list)))] => items.extend_from_slice(list),
            _ => return None,
        }
    }
    (!images.is_empty()).then(|| ContentImages {
        items: items.into(),
        images,
    })
}

/// The appearance declaration, cascaded before choosing the form-control UA defaults.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Appearance {
    Auto,
    None,
    BaseSelect,
    Inherit,
    Revert,
    RevertLayer,
    Variables(Arc<[ComponentValue]>),
}

impl Appearance {
    pub(crate) fn parse(value: &[ComponentValue]) -> Option<Self> {
        let mut parser = ValueParser::new(value);
        if let Some(name) = parser.ident()
            && parser.is_exhausted()
        {
            return match name.to_ascii_lowercase().as_str() {
                "base-select" => Some(Self::BaseSelect),
                "none" => Some(Self::None),
                "auto" | "initial" | "unset" => Some(Self::Auto),
                "inherit" => Some(Self::Inherit),
                "revert" => Some(Self::Revert),
                "revert-layer" => Some(Self::RevertLayer),
                _ => None,
            };
        }
        contains_var(value).then(|| Self::Variables(Arc::from(value)))
    }
}

/// Use the same single-source grammar for discovery and slot binding.
fn image_url(args: &[ComponentValue]) -> Option<&str> {
    let mut input = ValueParser::new(args);
    let arg = input.next_value()?;
    if !input.is_exhausted() {
        return None;
    }
    match arg {
        ComponentValue::Token(Token::String(url) | Token::Url(url)) => Some(url),
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
            let mut inner = ValueParser::new(args);
            let Token::String(url) = inner.next_token()? else {
                return None;
            };
            inner.is_exhausted().then_some(url)
        }
        _ => None,
    }
}

/// `None` is invalid syntax. A valid set can have no eligible candidate.
fn select_background_image_set(args: &[ComponentValue]) -> Option<Option<(&ComponentValue, f32)>> {
    let mut best = None;
    for candidate in args.split(|v| matches!(v, ComponentValue::Token(Token::Comma))) {
        let mut input = ValueParser::new(candidate);
        let image = input.next_value()?;
        if image_url(std::slice::from_ref(image)).is_none() {
            let ComponentValue::Function { name, .. } = image else {
                return None;
            };
            if !name.to_ascii_lowercase().ends_with("-gradient") {
                return None;
            }
            let mut value = image.clone();
            resolve_gradient_tokens(&mut value, None);
            parse_gradient(&mut ValueParser::new(std::slice::from_ref(&value)))?;
        }
        let mut density = None;
        let mut supported = None;
        while let Some(descriptor) = input.next_value() {
            match descriptor {
                ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("type") => {
                    let mut mime = ValueParser::new(args);
                    let Token::String(value) = mime.next_token()? else {
                        return None;
                    };
                    if supported.is_some() || !mime.is_exhausted() {
                        return None;
                    }
                    supported = Some(matches!(
                        value.to_ascii_lowercase().as_str(),
                        "image/png" | "image/gif" | "image/jpeg" | "image/svg+xml"
                    ));
                }
                _ if density.is_none() => density = Some(image_resolution(descriptor)?),
                _ => return None,
            }
        }
        let density = density.unwrap_or(1.);
        // The renderer uses one device pixel per CSS pixel. At equal densities,
        // the first supported candidate wins.
        if density > 0.
            && supported != Some(false)
            && best.is_none_or(|(_, old)| {
                if old < 1. {
                    density > old
                } else {
                    density >= 1. && density < old
                }
            })
        {
            best = Some((image, density));
        }
    }
    Some(best)
}

fn background_image_set(args: &[ComponentValue]) -> Option<ComponentValue> {
    let Some((image, density)) = select_background_image_set(args)? else {
        return Some(ComponentValue::Token(Token::Ident("none".into())));
    };
    let Some(url) = image_url(std::slice::from_ref(image)) else {
        return Some(image.clone());
    };
    let url = ComponentValue::Token(Token::Url(url.to_owned()));
    if density == 1. {
        return Some(url);
    }
    // Keep the selected URL's intrinsic scale through the existing image parser.
    Some(ComponentValue::Function {
        name: "image-set".into(),
        args: vec![
            url,
            ComponentValue::Token(Token::Dimension {
                value: f64::from(density),
                integer: false,
                unit: "dppx".into(),
            }),
        ],
    })
}

fn is_background_source(name: &str) -> bool {
    name.eq_ignore_ascii_case("background") || name.eq_ignore_ascii_case("background-image")
}

// Store this inherited token list alongside custom properties. The key cannot
// collide with an author variable or be referenced by var(), which requires "--".
pub(crate) const WORD_SPACE_TRANSFORM: &str = "word-space-transform";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WordSpaceTransform {
    pub separator: Option<char>,
}

impl WordSpaceTransform {
    pub(crate) fn parse(value: &[ComponentValue]) -> Option<Self> {
        let mut p = ValueParser::new(value);
        if p.keyword("none") || p.keyword("initial") {
            return p.is_exhausted().then(Self::default);
        }
        // `auto-phrase` asks for phrase detection, which needs a dictionary. The
        // specification lets a user agent without one insert nothing.
        let first = p.keyword("auto-phrase");
        let separator = if p.keyword("space") {
            ' '
        } else if p.keyword("ideographic-space") {
            '\u{3000}'
        } else {
            return None;
        };
        if !first {
            p.keyword("auto-phrase");
        }
        p.is_exhausted().then_some(Self {
            separator: Some(separator),
        })
    }
}

impl crate::ComputedValues {
    pub fn word_space_transform(&self) -> WordSpaceTransform {
        self.custom
            .get(WORD_SPACE_TRANSFORM)
            .and_then(|v| WordSpaceTransform::parse(v))
            .unwrap_or_default()
    }
}

/// A single-source image() is either a URL or a solid image without natural
/// dimensions. A one-stop gradient has the latter's sizing and color semantics,
/// including resolving currentcolor separately for each painted element.
pub(crate) fn parse_declaration(
    name: &str,
    values: &[ComponentValue],
    quirks_mode: QuirksMode,
) -> Result<Vec<PropertyDeclaration>, DeclarationError> {
    if name.eq_ignore_ascii_case(WORD_SPACE_TRANSFORM) {
        let mut p = ValueParser::new(values);
        let wide = (p.keyword("inherit") || p.keyword("unset") || p.keyword("revert") || p.keyword("revert-layer"))
            && p.is_exhausted();
        if !wide && WordSpaceTransform::parse(values).is_none() && !contains_var(values) {
            return Err(DeclarationError::InvalidValue);
        }
        return Ok(vec![PropertyDeclaration::Custom(
            WORD_SPACE_TRANSFORM.into(),
            Arc::new(values.to_vec()),
        )]);
    }
    if let Some(axis) = PaddingAxis::from_name(name) {
        return parse_padding_pair(values, quirks_mode, axis);
    }
    // Unlike align-self, justify-self also accepts physical edge keywords.
    if name.eq_ignore_ascii_case("justify-self") {
        use crate::properties::Alignment as A;
        let mut p = ValueParser::new(values);
        let safe = p.keyword("safe");
        if !safe {
            p.keyword("unsafe");
        }
        let edge = if p.keyword("left") {
            Some(if safe { A::SafeLeft } else { A::Left })
        } else if p.keyword("right") {
            Some(if safe { A::SafeRight } else { A::Right })
        } else {
            None
        };
        if let Some(edge) = edge.filter(|_| p.is_exhausted()) {
            return Ok(vec![PropertyDeclaration::JustifySelf(edge)]);
        }
    }
    crate::properties::parse_declaration(name, &supported(name, values)?, quirks_mode)
}

/// The value with the forms that only this module knows changed to those of the property parsers.
/// Component values keep their places.
fn supported<'a>(
    name: &str,
    values: &'a [ComponentValue],
) -> Result<std::borrow::Cow<'a, [ComponentValue]>, DeclarationError> {
    // A trailing alternative string is not part of the generated visual content.
    let values = if name.eq_ignore_ascii_case("content")
        && !contains_var(values)
        && let Some(slash) = values.iter().position(|v| matches!(v.token(), Some(Token::Delim('/'))))
    {
        let mut alt = ValueParser::new(&values[slash + 1..]);
        if !matches!(alt.next_token(), Some(Token::String(_))) || !alt.is_exhausted() {
            return Err(DeclarationError::InvalidValue);
        }
        &values[..slash]
    } else {
        values
    };
    let mut values = std::borrow::Cow::Borrowed(values);
    if is_background_source(name) {
        for i in 0..values.len() {
            let ComponentValue::Function { name, args } = &values[i] else {
                continue;
            };
            if name.eq_ignore_ascii_case("image-set") {
                if let Some(source) = background_image_set(args) {
                    values.to_mut()[i] = source;
                }
                continue;
            }
            if !name.eq_ignore_ascii_case("image") {
                continue;
            }
            let mut input = ValueParser::new(args);
            let source = if let Some(url) = image_url(args) {
                ComponentValue::Token(Token::Url(url.to_owned()))
            } else if input.color().is_some() && input.is_exhausted() {
                ComponentValue::Function {
                    name: "linear-gradient".into(),
                    args: args.clone(),
                }
            } else {
                continue;
            };
            values.to_mut()[i] = source;
        }
    }
    Ok(values)
}

/// Longhand declarations with where a shorthand has their values.
pub(crate) type Read = (Vec<PropertyDeclaration>, Vec<Part>);

/// What [`parse_declaration`] makes of a value without CSS-wide keywords and `var()`, or nothing when a declaration of
/// it is dropped. A value that only an element can tell gives no longhands.
pub(crate) fn read_declaration(name: &str, values: &[ComponentValue], quirks: QuirksMode) -> Option<Read> {
    if let Ok(known) = supported(name, values)
        && let Ok(read) = crate::properties::parse_parts(name, &known, quirks)
    {
        return Some(read);
    }
    let mixed = || {
        let mut urls = SheetUrls {
            seen_images: HashMap::new(),
            remaining: MAX_SHEET_URL_BYTES,
        };
        collect_image_values(values, false, &mut Vec::new(), &mut urls);
        mixed_content(values, quirks, &urls).is_some()
    };
    let later = deferred_property(name, values).is_some() || name == "content" && mixed();
    later.then(Default::default)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaddingAxis {
    Block,
    Inline,
}

impl PaddingAxis {
    fn from_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("padding-block") {
            Some(Self::Block)
        } else if name.eq_ignore_ascii_case("padding-inline") {
            Some(Self::Inline)
        } else {
            None
        }
    }
}

pub(crate) fn parse_padding_pair(
    values: &[ComponentValue],
    quirks_mode: QuirksMode,
    axis: PaddingAxis,
) -> Result<Vec<PropertyDeclaration>, DeclarationError> {
    let [start, end] = match axis {
        PaddingAxis::Block => ["padding-block-start", "padding-block-end"],
        PaddingAxis::Inline => ["padding-inline-start", "padding-inline-end"],
    };
    if contains_var(values) {
        let value = Arc::new(values.to_vec());
        return Ok([start, end]
            .into_iter()
            .map(|side| PropertyDeclaration::WithVariables {
                id: LonghandId::from_name(side).unwrap(),
                shorthand: None,
                value: value.clone(),
            })
            .collect());
    }
    let mut input = ValueParser::new(values);
    let first = input.next_value().ok_or(DeclarationError::InvalidValue)?;
    let second = input.next_value();
    if !input.is_exhausted() {
        return Err(DeclarationError::InvalidValue);
    }
    let mut declarations = crate::properties::parse_declaration(start, std::slice::from_ref(first), quirks_mode)?;
    declarations.extend(crate::properties::parse_declaration(
        end,
        std::slice::from_ref(second.unwrap_or(first)),
        quirks_mode,
    )?);
    if second.is_some()
        && declarations
            .iter()
            .any(|d| matches!(d, PropertyDeclaration::CssWide(..)))
    {
        return Err(DeclarationError::InvalidValue);
    }
    Ok(declarations)
}

// Aliases share a longhand for cascade order, substitution and feature queries.
// Map overflow axes horizontally, as for block-size and inline-size.
pub(crate) fn property_name(name: &str) -> &str {
    if name.eq_ignore_ascii_case("word-wrap") {
        "overflow-wrap"
    } else if name.eq_ignore_ascii_case("overflow-block") {
        "overflow-y"
    } else if name.eq_ignore_ascii_case("overflow-inline") {
        "overflow-x"
    } else if name
        .get(..17)
        .is_some_and(|start| start.eq_ignore_ascii_case("-webkit-animation"))
    {
        &name[8..]
    } else {
        name
    }
}

impl DeclarationBlock {
    /// The icon accepts only paint and a small set of sizing properties. Keep
    /// its paint tokens in the variable map for cascade and var() substitution.
    /// These keys cannot collide with author custom properties (always --...).
    fn permission_icon(parsed: &[Declaration], quirks: QuirksMode) -> Self {
        let mut block = Self::default();
        for d in parsed {
            let name = d.name.to_ascii_lowercase();
            let importance = if d.important {
                Importance::Important
            } else {
                Importance::Normal
            };
            match name.as_str() {
                "fill" | "stroke" | "fill-rule" => {
                    let mut p = ValueParser::new(&d.value);
                    let valid = if name == "fill-rule" {
                        p.keyword("evenodd") || p.keyword("nonzero")
                    } else {
                        p.keyword("none") || p.color().is_some()
                    };
                    if (valid && p.is_exhausted()) || contains_var(&d.value) {
                        block
                            .declarations
                            .push((PropertyDeclaration::Custom(name, Arc::new(d.value.clone())), importance));
                    }
                }
                "display" | "height" | "min-height" | "max-height" | "margin-inline-end" | "stroke-width" => {
                    if let Ok(values) = parse_declaration(&name, &d.value, quirks) {
                        block.declarations.extend(values.into_iter().map(|v| (v, importance)));
                    }
                }
                _ if name.starts_with("--") => {
                    block.declarations.push((
                        PropertyDeclaration::Custom(d.name.clone(), Arc::new(d.value.clone())),
                        importance,
                    ));
                }
                _ => {}
            }
        }
        block
    }

    /// Interprets parsed declarations, recording the names of properties not in the
    /// registry in `unknown`.
    pub fn from_declarations(
        parsed: &[Declaration],
        quirks_mode: QuirksMode,
        unknown: &mut Vec<String>,
    ) -> DeclarationBlock {
        Self::parse_block(parsed, quirks_mode, unknown, None)
    }

    fn parse_block(
        parsed: &[Declaration],
        quirks_mode: QuirksMode,
        unknown: &mut Vec<String>,
        urls: Option<&SheetUrls>,
    ) -> DeclarationBlock {
        let mut block = DeclarationBlock::default();
        for declaration in parsed {
            let importance = if declaration.important {
                Importance::Important
            } else {
                Importance::Normal
            };
            if declaration.name.eq_ignore_ascii_case("appearance") {
                if let Some(value) = Appearance::parse(&declaration.value) {
                    block.appearance.push((value, importance));
                }
                continue;
            }
            match parse_declaration(property_name(&declaration.name), &declaration.value, quirks_mode) {
                Ok(longhands) => {
                    if let Some(axis) = PaddingAxis::from_name(&declaration.name)
                        && matches!(longhands.first(), Some(PropertyDeclaration::WithVariables { .. }))
                    {
                        let first = block.declarations.len();
                        block.pending_padding_pairs.extend([(first, axis), (first + 1, axis)]);
                    }
                    block
                        .declarations
                        .extend(longhands.into_iter().map(|d| (d, importance)));
                }
                Err(DeclarationError::UnknownProperty) => {
                    let name = declaration.name.to_ascii_lowercase();
                    if unknown.len() < MAX_UNKNOWN_PROPERTIES && !unknown.contains(&name) {
                        unknown.push(name);
                    }
                }
                Err(DeclarationError::InvalidValue) => {
                    if declaration.name.eq_ignore_ascii_case("content")
                        && let Some(urls) = urls
                        && let Some(list) = mixed_content(&declaration.value, quirks_mode, urls)
                    {
                        let content = Content::Items(list.items.clone());
                        block
                            .declarations
                            .push((PropertyDeclaration::Content(Some(content)), importance));
                        block.content_images.push(Arc::new(list));
                    }
                    // Like var(), these functions need the element's own context.
                    if let Some(id) = deferred_property(&declaration.name, &declaration.value) {
                        let decl = PropertyDeclaration::WithVariables {
                            id,
                            shorthand: None,
                            value: Arc::new(declaration.value.clone()),
                        };
                        block.declarations.push((decl, importance));
                    }
                }
            }
        }
        block
    }
}

fn deferred_property(name: &str, value: &[ComponentValue]) -> Option<crate::LonghandId> {
    use crate::LonghandId::*;
    let id = match name.to_ascii_lowercase().as_str() {
        "width" | "inline-size" => Width,
        "height" | "block-size" => Height,
        "min-width" | "min-inline-size" => MinWidth,
        "min-height" | "min-block-size" => MinHeight,
        "max-width" | "max-inline-size" => MaxWidth,
        "max-height" | "max-block-size" => MaxHeight,
        _ => return None,
    };
    fn needs_context(value: &ComponentValue) -> bool {
        if let ComponentValue::Block { contents, .. } = value {
            return contents.iter().any(needs_context);
        }
        let ComponentValue::Function { name, args } = value else {
            return false;
        };
        ["attr", "max", "min"].iter().any(|f| name.eq_ignore_ascii_case(f))
            || (name.eq_ignore_ascii_case("calc") && args.iter().any(needs_context))
    }
    let mut parser = ValueParser::new(value);
    (needs_context(parser.next_value()?) && parser.is_exhausted()).then_some(id)
}

/// A style rule: its selectors and its declarations.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleRule {
    pub selectors: Vec<Selector>,
    pub block: Arc<DeclarationBlock>,
}

/// A rule of a style sheet.
#[derive(Clone, Debug, PartialEq)]
pub enum CssRule {
    Style(StyleRule),
    /// `@media`: its query list and its rules.
    Media {
        query: Vec<ComponentValue>,
        rules: Vec<CssRule>,
    },
    /// `@supports` whose condition holds (one that does not is kept as
    /// [`CssRule::Unsupported`]): its rules.
    Supports {
        rules: Vec<CssRule>,
    },
    /// `@import`: the URL, resolved against the sheet's base URL when it could be. The
    /// engine fetches it through the resource resolver. `layer` puts the imported sheet in
    /// that layer of this sheet (css-cascade-5 §2); a missing name is an anonymous layer.
    Import {
        url: String,
        layer: Option<ImportLayer>,
        /// The media query list after the URL, layer and `supports()`; `None` when the
        /// import names none, so it always applies.
        media: Option<Arc<[ComponentValue]>>,
    },
    /// Family-specific aliases and face settings, ordered by the cascade layer walk.
    FontSettings(Arc<crate::properties::FontRules>),
    /// `@keyframes`: its name and its keyframe blocks in source order.
    Keyframes {
        name: String,
        frames: Vec<Keyframe>,
    },
    /// `@layer name { }` or anonymous `@layer { }`. `name` is the dotted path as written.
    Layer {
        name: Option<Vec<String>>,
        rules: Vec<CssRule>,
    },
    /// `@layer a, b.c;` first mentions, with no style rules of their own.
    LayerStatement {
        names: Vec<Vec<String>>,
    },
    /// An at-rule that adds no rules to the cascade (`@container`, a `@supports` that does not
    /// hold, ...), kept by name for diagnostics.
    Unsupported(String),
}

/// The cascade layer an `@import` assigns the imported sheet (css-cascade-5 §2).
#[derive(Clone, Debug, PartialEq)]
pub enum ImportLayer {
    Anonymous,
    Named(Vec<String>),
}

/// Comma-separated dotted layer names from an `@layer` prelude, which allows no space inside a name. An empty list is
/// an anonymous block's. `None` is invalid.
fn layer_name_list(prelude: &[ComponentValue]) -> Option<Vec<Vec<String>>> {
    if prelude.iter().all(ComponentValue::is_whitespace) {
        return Some(Vec::new());
    }
    prelude
        .split(|value| matches!(value, ComponentValue::Token(Token::Comma)))
        .map(|name| {
            let start = name.iter().position(|value| !value.is_whitespace())?;
            let end = name.iter().rposition(|value| !value.is_whitespace())?;
            name[start..=end]
                .split(|value| matches!(value, ComponentValue::Token(Token::Delim('.'))))
                .map(|part| match part {
                    [ComponentValue::Token(Token::Ident(ident))] => Some(ident.clone()),
                    _ => None,
                })
                .collect()
        })
        .collect()
}

/// `layer` or `layer(name)` after an `@import` URL. `None` is a malformed layer name: the
/// rest is an unknown media query and the import does not apply (css-cascade-5 §2).
fn parse_import_layer(rest: &mut Vec<ComponentValue>) -> Option<Option<ImportLayer>> {
    let Some(i) = rest.iter().position(|v| !v.is_whitespace()) else {
        return Some(None);
    };
    match &rest[i] {
        ComponentValue::Token(Token::Ident(n)) if n.eq_ignore_ascii_case("layer") => {
            rest.drain(..=i);
            Some(Some(ImportLayer::Anonymous))
        }
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("layer") => {
            let names = layer_name_list(args);
            rest.drain(..=i);
            match names.as_deref() {
                Some([name]) if !name.is_empty() => Some(Some(ImportLayer::Named(name.clone()))),
                _ => None,
            }
        }
        _ => Some(None),
    }
}

fn import_supports(args: &[ComponentValue]) -> bool {
    crate::supports::evaluate(&[ComponentValue::Block {
        kind: BlockKind::Paren,
        contents: args.to_vec(),
    }])
}

/// One selector of a keyframe block: `from`, `to` or a percentage as a fraction
/// (`50%` is `0.5`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeyframeSelector {
    From,
    To,
    Percentage(f32),
}

impl KeyframeSelector {
    /// The offset in the animation, from `0.0` to `1.0`.
    pub fn offset(self) -> f32 {
        match self {
            Self::From => 0.0,
            Self::To => 1.0,
            Self::Percentage(p) => p,
        }
    }
}

/// One block inside `@keyframes`: its selectors and its declarations.
#[derive(Clone, Debug, PartialEq)]
pub struct Keyframe {
    pub selectors: Vec<KeyframeSelector>,
    pub block: Arc<DeclarationBlock>,
}

/// The most distinct image references one sheet keeps: a sheet naming more draws the rest
/// without them (a 64 MiB sheet could name three million).
/// The most unknown property names one sheet keeps for diagnostics: the list is
/// searched per declaration, so a cap keeps a sheet of made-up names linear.
pub const MAX_UNKNOWN_PROPERTIES: usize = 256;

pub const MAX_IMAGE_REFERENCES: usize = 1024;

/// The most `@import`s one sheet keeps: no document places more style sheets than this
/// (`lhtml_engine::MAX_STYLE_SHEETS`), so the rest could never load (a 64 MiB sheet could
/// name three million).
pub const MAX_IMPORT_REFERENCES: usize = 256;

/// The most `@keyframes` rules one sheet, `@media` or `@supports` block keeps of its own.
pub const MAX_KEYFRAMES_PER_SHEET: usize = 256;
/// The most keyframe blocks one `@keyframes` rule keeps.
pub const MAX_KEYFRAME_BLOCKS: usize = 256;
/// The most selectors one keyframe block keeps; more drops the block.
pub const MAX_KEYFRAME_SELECTORS: usize = 64;
/// The longest `@keyframes` name kept.
pub const MAX_KEYFRAME_NAME_BYTES: usize = 1024;

/// Maximum UTF-8 bytes in one original or resolved resource URL, including `data:`.
pub const MAX_URL_BYTES: usize = 1024 * 1024;
/// Original import and image references plus expanded import URLs kept by one sheet.
pub const MAX_SHEET_URL_BYTES: u64 = 8 * 1024 * 1024;

struct SheetUrls {
    seen_images: HashMap<String, Arc<OnceLock<usize>>>,
    remaining: u64,
}

impl SheetUrls {
    fn reserve(&mut self, bytes: usize) -> bool {
        let Some(left) = self.remaining.checked_sub(bytes as u64) else {
            return false;
        };
        self.remaining = left;
        true
    }
}

/// The prefix, empty for the default, and the address of an `@namespace` rule.
pub(crate) fn declared_namespace(prelude: &[ComponentValue]) -> Option<(&str, &str)> {
    let values: Vec<_> = prelude.iter().filter(|v| !v.is_whitespace()).collect();
    match values.as_slice() {
        [ComponentValue::Token(Token::Ident(prefix)), value] => Some((prefix, address(value)?)),
        [value] => Some(("", address(value)?)),
        _ => None,
    }
}

/// A string or `url()` as the address it says.
pub(crate) fn address(value: &ComponentValue) -> Option<&str> {
    match value {
        ComponentValue::Token(Token::String(url) | Token::Url(url)) => Some(url),
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
            let mut args = args.iter().filter(|v| !v.is_whitespace());
            match (args.next(), args.next()) {
                (Some(ComponentValue::Token(Token::String(url))), None) => Some(url),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) fn namespace(uri: &str) -> lhtml_dom::Namespace {
    lhtml_dom::Namespace::from_url(uri).unwrap_or_else(|| lhtml_dom::Namespace::Other(uri.into()))
}

/// A parsed style sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct StyleSheet {
    pub origin: Origin,
    /// The URL its relative references resolve against (the sheet's own, or the
    /// document's for a `<style>` element).
    pub base_url: Option<Url>,
    pub rules: Vec<CssRule>,
    /// Top-level family and source URL pairs for font metric requests.
    pub font_sources: Vec<(String, String)>,
    /// Family aliases whose first source is a local face, never a URL.
    pub local_fonts: Vec<(String, Vec<String>)>,
    /// Top-level `@font-face` rules with URL sources: the web fonts the sheet adds.
    pub font_faces: Vec<crate::properties::FontFaceRule>,
    remaining_font_aliases: usize,
    /// Original spellings, before URL normalization, for the host's resource policy: the
    /// first [`MAX_IMPORT_REFERENCES`] top-level `@import`s or until the first byte limit.
    pub import_references: Vec<String>,
    /// Each kept `@import`'s media query list (the prelude after the URL and any
    /// `layer`), in the same order; `None` when it names none.
    pub import_media: Vec<Option<Arc<[ComponentValue]>>>,
    /// How many `@import`s were not kept because of the count or byte limits.
    pub import_references_dropped: usize,
    /// Image references in background and list-style declarations, each once, in the order
    /// first named, at most [`MAX_IMAGE_REFERENCES`].
    pub image_references: Vec<String>,
    /// One shared index per retained spelling, in the same order. The loader
    /// binds these to its bounded image table when it discovers the sheet.
    pub image_slots: Vec<Arc<OnceLock<usize>>>,
    /// Properties the sheet uses that the registry does not have, for diagnostics.
    pub unknown_properties: Vec<String>,
    /// How many style rules were dropped for a selector the engine could not read.
    pub dropped_rules: usize,
}

impl StyleSheet {
    pub fn parse(css: &str, origin: Origin, base_url: Option<Url>, quirks_mode: QuirksMode) -> StyleSheet {
        let mut remaining = MAX_SHEET_URL_BYTES;
        Self::parse_with_url_budget(css, origin, base_url, quirks_mode, &mut remaining)
    }

    /// Also debit retained references from the caller's load budget. The caller
    /// owns the charge for the base URL it supplies.
    pub fn parse_with_url_budget(
        css: &str,
        origin: Origin,
        base_url: Option<Url>,
        quirks_mode: QuirksMode,
        remaining: &mut u64,
    ) -> StyleSheet {
        let allowance = (*remaining).min(MAX_SHEET_URL_BYTES);
        let mut urls = SheetUrls {
            seen_images: HashMap::new(),
            remaining: allowance,
        };
        let mut sheet = StyleSheet {
            origin,
            base_url,
            rules: Vec::new(),
            font_sources: Vec::new(),
            local_fonts: Vec::new(),
            font_faces: Vec::new(),
            remaining_font_aliases: 4096,
            import_references: Vec::new(),
            import_media: Vec::new(),
            import_references_dropped: 0,
            image_references: Vec::new(),
            image_slots: Vec::new(),
            unknown_properties: Vec::new(),
            dropped_rules: 0,
        };
        let parsed = parse_stylesheet(css);
        sheet.rules = sheet.interpret(&parsed, quirks_mode, true, &mut Namespaces::new(), &mut urls);
        sheet.image_slots = sheet
            .image_references
            .iter()
            .map(|url| urls.seen_images[url].clone())
            .collect();
        *remaining -= allowance - urls.remaining;
        sheet
    }

    fn interpret(
        &mut self,
        parsed: &[Rule],
        quirks_mode: QuirksMode,
        top_level: bool,
        namespaces: &mut Namespaces,
        urls: &mut SheetUrls,
    ) -> Vec<CssRule> {
        let mut out = Vec::new();
        for rule in parsed {
            match rule {
                Rule::Qualified(rule) => self.style_rule(
                    &rule.prelude,
                    &rule.block,
                    None,
                    quirks_mode,
                    namespaces,
                    urls,
                    &mut out,
                ),
                Rule::At(at) => {
                    let name = at.name.to_ascii_lowercase();
                    match (name.as_str(), &at.block) {
                        ("layer", None) => {
                            if let Some(names) = layer_name_list(&at.prelude)
                                && !names.is_empty()
                            {
                                out.push(CssRule::LayerStatement { names });
                            }
                        }
                        ("layer", Some(block)) => match layer_name_list(&at.prelude).as_deref() {
                            Some([]) => {
                                let inner = rules(block, false);
                                let nested = self.interpret(&inner, quirks_mode, false, namespaces, urls);
                                out.push(CssRule::Layer {
                                    name: None,
                                    rules: nested,
                                });
                            }
                            Some([name]) => {
                                let inner = rules(block, false);
                                let nested = self.interpret(&inner, quirks_mode, false, namespaces, urls);
                                out.push(CssRule::Layer {
                                    name: Some(name.clone()),
                                    rules: nested,
                                });
                            }
                            _ => {}
                        },
                        ("namespace", None) if top_level && out.iter().all(|r| matches!(r, CssRule::Import { .. })) => {
                            if let Some((prefix, uri)) = declared_namespace(&at.prelude) {
                                namespaces.insert(prefix.into(), namespace(uri));
                            }
                        }
                        ("supports", Some(block)) => {
                            if crate::supports::evaluate(&at.prelude) {
                                let inner = rules(block, false);
                                let rules = self.interpret(&inner, quirks_mode, false, namespaces, urls);
                                out.push(CssRule::Supports { rules });
                            } else {
                                out.push(CssRule::Unsupported(name));
                            }
                        }
                        ("media", Some(block)) => {
                            let inner = rules(block, false);
                            let rules = self.interpret(&inner, quirks_mode, false, namespaces, urls);
                            out.push(CssRule::Media {
                                query: at.prelude.clone(),
                                rules,
                            });
                        }
                        // @import is valid only before every style and @media rule; an
                        // at-rule this sheet drops or does not apply does not end the run
                        ("import", None)
                            if top_level
                                && !out.iter().any(|r| {
                                    matches!(
                                        r,
                                        CssRule::Style(_)
                                            | CssRule::Media { .. }
                                            | CssRule::Supports { .. }
                                            | CssRule::Layer { .. }
                                    )
                                }) =>
                        {
                            let mut prelude = at.prelude.iter().skip_while(|v| v.is_whitespace());
                            let url = prelude.next().and_then(|v| match v {
                                ComponentValue::Token(Token::Url(u) | Token::String(u)) => Some(u.as_str()),
                                ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
                                    args.iter().find_map(|a| match a {
                                        ComponentValue::Token(Token::String(u)) => Some(u.as_str()),
                                        _ => None,
                                    })
                                }
                                _ => None,
                            });
                            // after the URL: an optional layer, an optional supports(), a
                            // media query list. A malformed layer name is an unknown media
                            // query (the import is dropped). supports() is evaluated here.
                            let mut rest: Vec<ComponentValue> = prelude.cloned().collect();
                            let first = |rest: &[ComponentValue]| rest.iter().position(|v| !v.is_whitespace());
                            let Some(layer) = parse_import_layer(&mut rest) else {
                                continue;
                            };
                            if let Some(i) = first(&rest)
                                && matches!(&rest[i], ComponentValue::Function { name, .. } if name.eq_ignore_ascii_case("supports"))
                            {
                                let ComponentValue::Function { args, .. } = rest[i].clone() else {
                                    continue;
                                };
                                rest.drain(..=i);
                                if !import_supports(&args) {
                                    continue;
                                }
                            }
                            let media = first(&rest).map(|_| Arc::from(rest));
                            if let Some(url) = url {
                                // Check before joining. A small import can repeat a long base.
                                if self.import_references_dropped != 0
                                    || self.import_references.len() >= MAX_IMPORT_REFERENCES
                                    || url.len() > MAX_URL_BYTES
                                    || url.len() as u64 > urls.remaining
                                    || self.base_url.as_ref().is_some_and(|b| b.as_str().len() > MAX_URL_BYTES)
                                {
                                    self.import_references_dropped += 1;
                                    continue;
                                }
                                let joined = self.base_url.as_ref().and_then(|b| b.join(url).ok());
                                let resolved = joined.as_ref().map_or(url, Url::as_str);
                                if resolved.len() > MAX_URL_BYTES || !urls.reserve(url.len() + resolved.len()) {
                                    self.import_references_dropped += 1;
                                    continue;
                                }
                                self.import_references.push(url.to_owned());
                                self.import_media.push(media.clone());
                                out.push(CssRule::Import {
                                    url: resolved.to_owned(),
                                    layer,
                                    media,
                                });
                            }
                        }
                        ("font-palette-values", Some(block)) if self.remaining_font_aliases != 0 => {
                            let mut values = crate::properties::FontRules::default();
                            if values
                                .collect_palette(&at.prelude, block, &mut self.remaining_font_aliases)
                                .is_some()
                            {
                                out.push(CssRule::FontSettings(Arc::new(values)));
                            }
                        }
                        ("font-feature-values", Some(block)) if self.remaining_font_aliases != 0 => {
                            let mut values = crate::properties::FontRules::default();
                            let before = self.remaining_font_aliases;
                            values.collect_aliases(&at.prelude, block, &mut self.remaining_font_aliases);
                            if self.remaining_font_aliases < before {
                                out.push(CssRule::FontSettings(Arc::new(values)));
                            }
                        }
                        ("font-face", Some(block)) if top_level => {
                            use crate::properties::FontSource;
                            let decls = declarations(block);
                            let mut rule = CssRule::Unsupported(name);
                            if self.font_faces.len() < 64
                                && let Some(face) = crate::properties::font_face_rule(&decls)
                                && urls.reserve(face.sources.iter().map(String::len).sum::<usize>())
                            {
                                let mut values = crate::properties::FontRules::default();
                                values.add_descriptors(&face, &decls);
                                if !values.descriptors.is_empty() {
                                    rule = CssRule::FontSettings(Arc::new(values));
                                }
                                self.font_faces.push(face);
                            }
                            if self.font_sources.len() + self.local_fonts.len() < 64
                                && let Some((name, source)) = crate::properties::font_source(&decls)
                            {
                                match source {
                                    FontSource::Url(url)
                                        if url.len() <= MAX_URL_BYTES && urls.reserve(name.len() + url.len()) =>
                                    {
                                        self.font_sources.push((name, url))
                                    }
                                    FontSource::Local(local) => self.local_fonts.push((name, local)),
                                    _ => {}
                                }
                            }
                            out.push(rule);
                        }
                        ("keyframes" | "-webkit-keyframes", Some(block)) => {
                            if out.iter().filter(|r| matches!(r, CssRule::Keyframes { .. })).count()
                                >= MAX_KEYFRAMES_PER_SHEET
                            {
                                continue;
                            }
                            let Some(name) = keyframe_name(&at.prelude) else {
                                continue;
                            };
                            let inner = rules(block, false);
                            let mut frames = Vec::new();
                            for rule in inner {
                                if frames.len() >= MAX_KEYFRAME_BLOCKS {
                                    break;
                                }
                                let Rule::Qualified(rule) = rule else {
                                    continue;
                                };
                                let Some(selectors) = parse_keyframe_selectors(&rule.prelude) else {
                                    continue;
                                };
                                let parsed = declarations(&rule.block);
                                for declaration in &parsed {
                                    if matches!(
                                        declaration.name.to_ascii_lowercase().as_str(),
                                        "content"
                                            | "background"
                                            | "background-image"
                                            | "list-style"
                                            | "list-style-image"
                                    ) {
                                        collect_images(declaration, &mut self.image_references, urls);
                                    }
                                }
                                let mut decl_block = DeclarationBlock::from_declarations(
                                    &parsed,
                                    quirks_mode,
                                    &mut self.unknown_properties,
                                );
                                for (declaration, _) in &mut decl_block.declarations {
                                    if let PropertyDeclaration::BackgroundImage((image, _))
                                    | PropertyDeclaration::Content(Some(crate::properties::Content::Image((
                                        image,
                                        _,
                                    ))))
                                    | PropertyDeclaration::ListStyleImage((image, _)) = declaration
                                        && let BackgroundImage::Url(url) = image
                                    {
                                        *image = urls
                                            .seen_images
                                            .get(url)
                                            .map_or(BackgroundImage::None, |slot| BackgroundImage::Slot(slot.clone()));
                                    }
                                }
                                frames.push(Keyframe {
                                    selectors,
                                    block: Arc::new(decl_block),
                                });
                            }
                            if !frames.is_empty() {
                                out.push(CssRule::Keyframes { name, frames });
                            }
                        }
                        _ => out.push(CssRule::Unsupported(name)),
                    }
                }
            }
        }
        out
    }

    /// A declaration block whose image references are bound to the sheet's slots (never a
    /// URL per declaration or per matched node; a spelling the sheet's count or byte limits
    /// refused has no slot).
    fn declaration_block(
        &mut self,
        parsed: &[Declaration],
        quirks_mode: QuirksMode,
        urls: &mut SheetUrls,
    ) -> DeclarationBlock {
        for declaration in parsed {
            if matches!(
                declaration.name.to_ascii_lowercase().as_str(),
                "content" | "background" | "background-image" | "list-style" | "list-style-image"
            ) {
                collect_images(declaration, &mut self.image_references, urls);
            }
        }
        let mut block = DeclarationBlock::parse_block(parsed, quirks_mode, &mut self.unknown_properties, Some(urls));
        for (declaration, _) in &mut block.declarations {
            if let PropertyDeclaration::BackgroundImage((image, _))
            | PropertyDeclaration::Content(Some(crate::properties::Content::Image((image, _))))
            | PropertyDeclaration::ListStyleImage((image, _)) = declaration
                && let BackgroundImage::Url(url) = image
            {
                *image = urls
                    .seen_images
                    .get(url)
                    .map_or(BackgroundImage::None, |slot| BackgroundImage::Slot(slot.clone()));
            }
        }
        block
    }

    /// A style rule and, after it in order, the rules nested in its block (CSS Nesting).
    /// `parent` is the enclosing style rule's selector list with its own `&` already
    /// resolved; `None` at the top level.
    #[allow(clippy::too_many_arguments)]
    fn style_rule(
        &mut self,
        prelude: &[ComponentValue],
        block: &[ComponentValue],
        parent: Option<&[ComponentValue]>,
        quirks_mode: QuirksMode,
        namespaces: &mut Namespaces,
        urls: &mut SheetUrls,
        out: &mut Vec<CssRule>,
    ) {
        let Some(resolved) = nest_selector(prelude, parent) else {
            self.dropped_rules += 1;
            return;
        };
        let Ok(selectors) = parse_namespaced(&resolved, namespaces) else {
            self.dropped_rules += 1;
            return;
        };
        let items = block_contents(block);
        let leading = items
            .iter()
            .position(|item| matches!(item, BlockItem::Rule(_)))
            .unwrap_or(items.len());
        let parsed: Vec<Declaration> = items[..leading]
            .iter()
            .filter_map(|item| match item {
                BlockItem::Declaration(d) => Some(d.clone()),
                BlockItem::Rule(_) => None,
            })
            .collect();
        let pseudo = selectors.iter().any(|s| s.pseudo_element().is_some());
        self.push_style(selectors.clone(), &parsed, quirks_mode, urls, out);
        let nested_declarations = if pseudo { Some(selectors) } else { None };
        self.nested_items(
            &items[leading..],
            &resolved,
            nested_declarations.as_deref(),
            quirks_mode,
            namespaces,
            urls,
            out,
        );
    }

    fn push_style(
        &mut self,
        mut selectors: Vec<Selector>,
        parsed: &[Declaration],
        quirks: QuirksMode,
        urls: &mut SheetUrls,
        out: &mut Vec<CssRule>,
    ) {
        let icon = |s: &Selector| s.pseudo_element() == Some("permission-icon");
        if selectors.iter().any(icon) {
            let (icons, rest) = selectors.into_iter().partition(icon);
            out.push(CssRule::Style(StyleRule {
                selectors: icons,
                block: Arc::new(DeclarationBlock::permission_icon(parsed, quirks)),
            }));
            selectors = rest;
        }
        if !selectors.is_empty() {
            out.push(CssRule::Style(StyleRule {
                selectors,
                block: Arc::new(self.declaration_block(parsed, quirks, urls)),
            }));
        }
    }

    /// The items nested in a style rule (or in a group rule nested in one): each run of
    /// declarations becomes a nested declarations rule matching like `&`, each rule is
    /// resolved against `parent`. `pseudo` holds the parent's own selectors when they name
    /// a pseudo-element, which `&` cannot represent but nested declarations still style.
    #[allow(clippy::too_many_arguments)]
    fn nested_items(
        &mut self,
        items: &[BlockItem],
        parent: &[ComponentValue],
        pseudo: Option<&[Selector]>,
        quirks_mode: QuirksMode,
        namespaces: &mut Namespaces,
        urls: &mut SheetUrls,
        out: &mut Vec<CssRule>,
    ) {
        let mut pending: Vec<Declaration> = Vec::new();
        for item in items.iter().map(Some).chain([None]) {
            match item {
                Some(BlockItem::Declaration(declaration)) => {
                    pending.push(declaration.clone());
                    continue;
                }
                _ if pending.is_empty() => {}
                _ => {
                    let selectors = match pseudo {
                        Some(selectors) => Ok(selectors.to_vec()),
                        None => parse_namespaced(&nesting(parent), namespaces),
                    };
                    if let Ok(selectors) = selectors {
                        self.push_style(selectors, &pending, quirks_mode, urls, out);
                    }
                    pending.clear();
                }
            }
            let Some(BlockItem::Rule(rule)) = item else { continue };
            match rule {
                Rule::Qualified(rule) => self.style_rule(
                    &rule.prelude,
                    &rule.block,
                    Some(parent),
                    quirks_mode,
                    namespaces,
                    urls,
                    out,
                ),
                Rule::At(at) => {
                    let name = at.name.to_ascii_lowercase();
                    if name == "layer" && at.block.is_none() {
                        if let Some(names) = layer_name_list(&at.prelude)
                            && !names.is_empty()
                        {
                            out.push(CssRule::LayerStatement { names });
                        }
                        continue;
                    }
                    let Some(block) = &at.block else { continue };
                    // the conditional group rules nest; the others the engine has no
                    // cascade for yet (@container, @scope, @starting-style) are
                    // kept by name as at the top level; any other at-rule is invalid here
                    match name.as_str() {
                        "media" => {
                            let mut rules = Vec::new();
                            let inner = block_contents(block);
                            self.nested_items(&inner, parent, pseudo, quirks_mode, namespaces, urls, &mut rules);
                            out.push(CssRule::Media {
                                query: at.prelude.clone(),
                                rules,
                            });
                        }
                        "supports" if crate::supports::evaluate(&at.prelude) => {
                            let mut rules = Vec::new();
                            let inner = block_contents(block);
                            self.nested_items(&inner, parent, pseudo, quirks_mode, namespaces, urls, &mut rules);
                            out.push(CssRule::Supports { rules });
                        }
                        "layer" => match layer_name_list(&at.prelude).as_deref() {
                            Some([]) => {
                                let mut nested = Vec::new();
                                let inner = block_contents(block);
                                self.nested_items(&inner, parent, pseudo, quirks_mode, namespaces, urls, &mut nested);
                                out.push(CssRule::Layer {
                                    name: None,
                                    rules: nested,
                                });
                            }
                            Some([layer]) => {
                                let mut nested = Vec::new();
                                let inner = block_contents(block);
                                self.nested_items(&inner, parent, pseudo, quirks_mode, namespaces, urls, &mut nested);
                                out.push(CssRule::Layer {
                                    name: Some(layer.clone()),
                                    rules: nested,
                                });
                            }
                            _ => {}
                        },
                        "supports" | "container" | "scope" | "starting-style" => out.push(CssRule::Unsupported(name)),
                        _ => {}
                    }
                }
            }
        }
    }

    /// The style rules that apply under these media conditions, in order.
    pub fn effective_rules<'a>(&'a self, media: &MediaContext, out: &mut Vec<&'a StyleRule>) {
        fn walk<'a>(rules: &'a [CssRule], media: &MediaContext, out: &mut Vec<&'a StyleRule>) {
            for rule in rules {
                match rule {
                    CssRule::Style(style) => out.push(style),
                    CssRule::Media { query, rules } => {
                        if evaluate(query, media) {
                            walk(rules, media, out);
                        }
                    }
                    CssRule::Supports { rules } | CssRule::Layer { rules, .. } => walk(rules, media, out),
                    CssRule::Import { .. }
                    | CssRule::FontSettings(_)
                    | CssRule::Unsupported(_)
                    | CssRule::Keyframes { .. }
                    | CssRule::LayerStatement { .. } => {}
                }
            }
        }
        walk(&self.rules, media, out);
    }

    /// The URLs the sheet `@import`s, for the engine to fetch.
    pub fn imports(&self) -> Vec<&str> {
        self.rules
            .iter()
            .filter_map(|r| match r {
                CssRule::Import { url, .. } => Some(url.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// The most component values resolving `&`s may add to a nested rule's own selector list:
/// each `&` copies the parent's list, so nested rules could otherwise grow without bound.
const MAX_NESTED_SELECTOR_VALUES: usize = 4096;

fn value_count(values: &[ComponentValue]) -> usize {
    values
        .iter()
        .map(|v| match v {
            ComponentValue::Function { args: inner, .. } | ComponentValue::Block { contents: inner, .. } => {
                1 + value_count(inner)
            }
            ComponentValue::Token(_) => 1,
        })
        .sum()
}

/// `values` with every nesting selector `&` (also inside functional pseudo-classes)
/// replaced by `with`.
pub(crate) fn replace_nesting(values: &[ComponentValue], with: &[ComponentValue]) -> Vec<ComponentValue> {
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        match value {
            ComponentValue::Token(Token::Delim('&')) => out.extend_from_slice(with),
            ComponentValue::Function { name, args } => out.push(ComponentValue::Function {
                name: name.clone(),
                args: replace_nesting(args, with),
            }),
            ComponentValue::Block { kind, contents } => out.push(ComponentValue::Block {
                kind: *kind,
                contents: replace_nesting(contents, with),
            }),
            value => out.push(value.clone()),
        }
    }
    out
}

fn contains_nesting(values: &[ComponentValue]) -> bool {
    values.iter().any(|v| match v {
        ComponentValue::Token(Token::Delim('&')) => true,
        ComponentValue::Function { args: inner, .. } | ComponentValue::Block { contents: inner, .. } => {
            contains_nesting(inner)
        }
        ComponentValue::Token(_) => false,
    })
}

/// `&` for this parent: `:is(parent)`, which matches what the parent matches with the
/// specificity of its most specific selector (CSS Nesting 1).
fn nesting(parent: &[ComponentValue]) -> Vec<ComponentValue> {
    vec![
        ComponentValue::Token(Token::Colon),
        ComponentValue::Function {
            name: "is".into(),
            args: parent.to_vec(),
        },
    ]
}

/// A style rule's selector list with its nesting resolved. At the top level `&` is
/// `:scope` (the root here). Nested, each selector without `&` is relative: `> a` is
/// `& > a`, `a` is `& a`; then every `&` is `:is(parent)`. `None` for an empty selector
/// in the list or a nested list grown past [`MAX_NESTED_SELECTOR_VALUES`].
pub(crate) fn nest_selector(
    prelude: &[ComponentValue],
    parent: Option<&[ComponentValue]>,
) -> Option<Vec<ComponentValue>> {
    let with = match parent {
        Some(parent) => nesting(parent),
        None => vec![
            ComponentValue::Token(Token::Colon),
            ComponentValue::Token(Token::Ident("scope".into())),
        ],
    };
    let mut out = Vec::new();
    for (i, part) in prelude
        .split(|v| matches!(v, ComponentValue::Token(Token::Comma)))
        .enumerate()
    {
        let start = part.iter().position(|v| !v.is_whitespace())?;
        let end = part.iter().rposition(|v| !v.is_whitespace())? + 1;
        let part = &part[start..end];
        if i > 0 {
            out.push(ComponentValue::Token(Token::Comma));
        }
        if parent.is_some() && !contains_nesting(part) {
            out.extend_from_slice(&with);
            out.push(ComponentValue::Token(Token::Whitespace));
        }
        out.extend(replace_nesting(part, &with));
        if parent.is_some() && value_count(&out) > value_count(prelude) + MAX_NESTED_SELECTOR_VALUES {
            return None;
        }
    }
    Some(out)
}

fn collect_images(declaration: &Declaration, out: &mut Vec<String>, urls: &mut SheetUrls) {
    collect_image_values(&declaration.value, is_background_source(&declaration.name), out, urls);
}

fn collect_image_values(values: &[ComponentValue], background: bool, out: &mut Vec<String>, urls: &mut SheetUrls) {
    fn add(url: &str, out: &mut Vec<String>, urls: &mut SheetUrls) {
        if out.len() < MAX_IMAGE_REFERENCES
            && url.len() <= MAX_URL_BYTES
            && !urls.seen_images.contains_key(url)
            && urls.reserve(url.len())
        {
            urls.seen_images.insert(url.to_owned(), Arc::new(OnceLock::new()));
            out.push(url.to_owned())
        }
    }
    for value in values {
        match value {
            ComponentValue::Token(Token::Url(url)) => add(url, out, urls),
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
                let mut tokens = args.iter().filter(|v| !v.is_whitespace());
                if let (Some(ComponentValue::Token(Token::String(url))), None) = (tokens.next(), tokens.next()) {
                    add(url, out, urls);
                }
            }
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("image") => {
                if let Some(url) = image_url(args) {
                    add(url, out, urls);
                }
            }
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("image-set") => {
                let url = if background {
                    select_background_image_set(args)
                        .flatten()
                        .and_then(|(image, _)| image_url(std::slice::from_ref(image)))
                } else {
                    crate::properties::image_set(args).map(|(url, _)| url)
                };
                if let Some(url) = url {
                    add(url, out, urls)
                }
            }
            ComponentValue::Function { args, .. } => collect_image_values(args, background, out, urls),
            _ => {}
        }
    }
}

pub(crate) fn keyframe_name(prelude: &[ComponentValue]) -> Option<String> {
    let mut values = prelude.iter().filter(|v| !v.is_whitespace());
    let first = values.next()?;
    if values.next().is_some() {
        return None;
    }
    match first {
        ComponentValue::Token(Token::Ident(s))
            if s.len() <= MAX_KEYFRAME_NAME_BYTES
                && !s.eq_ignore_ascii_case("none")
                && !s.eq_ignore_ascii_case("initial")
                && !s.eq_ignore_ascii_case("inherit")
                && !s.eq_ignore_ascii_case("unset")
                && !s.eq_ignore_ascii_case("revert")
                && !s.eq_ignore_ascii_case("revert-layer")
                && !s.eq_ignore_ascii_case("revert-rule")
                && !s.eq_ignore_ascii_case("default") =>
        {
            Some(s.clone())
        }
        ComponentValue::Token(Token::String(s)) if (1..=MAX_KEYFRAME_NAME_BYTES).contains(&s.len()) => Some(s.clone()),
        _ => None,
    }
}

pub(crate) fn parse_keyframe_selectors(prelude: &[ComponentValue]) -> Option<Vec<KeyframeSelector>> {
    let mut selectors = Vec::new();
    for part in prelude.split(|v| matches!(v, ComponentValue::Token(Token::Comma))) {
        if selectors.len() >= MAX_KEYFRAME_SELECTORS {
            return None;
        }
        let mut tokens = part.iter().filter(|v| !v.is_whitespace());
        let token = tokens.next()?;
        if tokens.next().is_some() {
            return None;
        }
        selectors.push(match token {
            ComponentValue::Token(Token::Ident(s)) if s.eq_ignore_ascii_case("from") => KeyframeSelector::From,
            ComponentValue::Token(Token::Ident(s)) if s.eq_ignore_ascii_case("to") => KeyframeSelector::To,
            ComponentValue::Token(Token::Percentage(v)) if *v >= 0.0 && *v <= 100.0 => {
                KeyframeSelector::Percentage((*v / 100.0) as f32)
            }
            _ => return None,
        });
    }
    if selectors.is_empty() { None } else { Some(selectors) }
}

/// Parses a `style` attribute's value.
pub fn parse_style_attribute(css: &str, quirks_mode: QuirksMode) -> DeclarationBlock {
    DeclarationBlock::from_declarations(&parse_declaration_list(css), quirks_mode, &mut Vec::new())
}
