//! Presentational hints: old presentational markup (`bgcolor`, `<font>`, `align`, `width`
//! and `height` attributes, body margins) turned into CSS declarations, as the HTML
//! standard's Rendering section maps them, so that everything draws through one cascade. The hook
//! is a trait, so a host can turn them off.

use lhtml_dom::{Document, Element, Namespace, NodeId};

use crate::properties::{BorderStyle, FontFamily, FontSize, GenericFamily, PropertyDeclaration, TextAlign};
use crate::values::{
    Color, Length, LengthPercentage, LengthPercentageOrAuto, LengthUnit, Rgba, hex_color, named_color,
};

/// The hook for presentational hints.
pub trait PresentationalHints: Send + Sync {
    /// Appends the declarations `element`'s attributes ask for. The cascade applies them at
    /// the author level with specificity zero, before every author style sheet (CSS Cascade
    /// 4, 6.1.3).
    fn hints(&self, doc: &Document, element: NodeId, out: &mut Vec<PropertyDeclaration>);
}

/// No hints at all.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHints;

impl PresentationalHints for NoHints {
    fn hints(&self, _doc: &Document, _element: NodeId, _out: &mut Vec<PropertyDeclaration>) {}
}

/// The HTML standard's mapping (15.3 and 15.4), for the properties the registry has.
#[derive(Clone, Copy, Debug, Default)]
pub struct HtmlPresentationalHints;

impl PresentationalHints for HtmlPresentationalHints {
    fn hints(&self, doc: &Document, element: NodeId, out: &mut Vec<PropertyDeclaration>) {
        use PropertyDeclaration as D;
        let Some(e) = doc.element(element) else {
            return;
        };
        if e.name.ns == Namespace::Svg {
            svg_hints(e, out);
        }
        if e.name.ns != Namespace::Html {
            return;
        }
        let local = e.name.local.as_str();
        if matches!(
            local,
            "body" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th" | "marquee"
        ) && let Some(color) = e.attr("bgcolor").and_then(parse_legacy_color)
        {
            out.push(D::BackgroundColor(Color::Rgba(color)));
        }
        match local {
            "body" => body_hints(e, out),
            "font" => font_hints(e, out),
            "hr" => hr_hints(e, out),
            // HTML §15.3.10: br[clear] maps to the clear property
            "br" => {
                use crate::properties::Clear;
                let clear = match e.attr("clear").map(str::to_ascii_lowercase).as_deref() {
                    Some("left") => Some(Clear::Left),
                    Some("right") => Some(Clear::Right),
                    Some("all" | "both") => Some(Clear::Both),
                    _ => None,
                };
                if let Some(clear) = clear {
                    out.push(D::Clear(clear));
                }
            }
            "thead" | "tbody" | "tfoot" | "tr" => {
                if let Some(height) = e.attr("height").and_then(parse_dimension) {
                    out.push(D::Height(LengthPercentageOrAuto::LengthPercentage(height)));
                }
            }
            "table" => table_hints(e, false, out),
            "td" | "th" => {
                if let Some(table) = doc
                    .ancestors(element)
                    .filter_map(|id| doc.element(id))
                    .find(|a| a.name.ns == Namespace::Html && a.name.local.as_str() == "table")
                {
                    table_hints(table, true, out);
                }
            }
            "ol" | "li" | "ul" => {
                use crate::properties::ListStyleType as T;
                if let Some(kind) = match e.attr("type") {
                    Some(v) if local != "ol" && v.eq_ignore_ascii_case("disc") => Some(T::Disc),
                    Some(v) if local != "ol" && v.eq_ignore_ascii_case("circle") => Some(T::Circle),
                    Some(v) if local != "ol" && v.eq_ignore_ascii_case("square") => Some(T::Square),
                    Some(v) if local != "ol" && v.eq_ignore_ascii_case("none") => Some(T::None),
                    _ if local == "ul" => None,
                    Some("a") => Some(T::LowerAlpha),
                    Some("A") => Some(T::UpperAlpha),
                    Some("i") => Some(T::LowerRoman),
                    Some("I") => Some(T::UpperRoman),
                    Some("1") => Some(T::Decimal),
                    _ => None,
                } {
                    out.push(D::ListStyleType(kind));
                }
            }
            _ => {}
        }
        if matches!(
            local,
            "div"
                | "p"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "caption"
                | "thead"
                | "tbody"
                | "tfoot"
                | "tr"
                | "td"
                | "th"
                | "legend"
        ) && let Some(align) = e.attr("align").map(str::trim).and_then(legacy_align)
        {
            out.push(D::TextAlign(align));
        }
        if matches!(local, "thead" | "tbody" | "tfoot" | "tr" | "td" | "th")
            && let Some(value) = e.attr("valign")
        {
            use crate::properties::VerticalAlign;
            if let Some(align) = [
                ("top", VerticalAlign::Top),
                ("middle", VerticalAlign::Middle),
                ("bottom", VerticalAlign::Bottom),
                ("baseline", VerticalAlign::Baseline),
            ]
            .into_iter()
            .find_map(|(name, align)| value.eq_ignore_ascii_case(name).then_some(align))
            {
                out.push(D::VerticalAlign(align));
            }
        }
        // A div's legacy alignment also positions child blocks. Express it with
        // auto margins on ordinary blocks without UA side margins. The child's
        // own align still controls its text, and author margins win per side.
        const BLOCKS: &[&str] = &[
            "address", "article", "aside", "center", "details", "div", "dl", "footer", "form", "h1", "h2", "h3", "h4",
            "h5", "h6", "header", "hgroup", "main", "menu", "nav", "ol", "p", "pre", "search", "section", "table",
            "ul",
        ];
        if let Some(parent) = doc.parent(element)
            && doc.is_html_element(parent, "div")
            && let Some(align) = doc.attr(parent, "align").and_then(legacy_align)
            && BLOCKS.contains(&local)
        {
            if matches!(align, TextAlign::Center | TextAlign::Right) {
                out.push(D::MarginLeft(LengthPercentageOrAuto::Auto));
            }
            if matches!(align, TextAlign::Center | TextAlign::Left) {
                out.push(D::MarginRight(LengthPercentageOrAuto::Auto));
            }
        }
        if matches!(
            local,
            "img" | "table" | "td" | "th" | "col" | "iframe" | "embed" | "object" | "video" | "hr"
        ) {
            if let Some(width) = e.attr("width").and_then(parse_dimension)
                && !(matches!(local, "table" | "td" | "th")
                    && matches!(
                        width,
                        LengthPercentage::Length(Length { value: 0., .. }) | LengthPercentage::Percentage(0.)
                    ))
            {
                out.push(D::Width(LengthPercentageOrAuto::LengthPercentage(width)));
            }
            if local != "hr"
                && let Some(height) = e.attr("height").and_then(parse_dimension)
            {
                out.push(D::Height(LengthPercentageOrAuto::LengthPercentage(height)));
            }
        }
        let image_button = local == "input" && e.attr("type").is_some_and(|t| t.trim().eq_ignore_ascii_case("image"));
        // Embedded borders map to pixel lengths, even with a trailing percent sign.
        if (matches!(local, "img" | "object") || image_button)
            && let Some(width) = e.attr("border").and_then(legacy_pixels)
            && width.value > 0.
        {
            border_hints(width, BorderStyle::Solid, out);
        }
        // Tables and embedded elements align their box, not their text.
        if (matches!(local, "img" | "iframe" | "embed" | "object" | "table") || image_button)
            && let Some(align) = e.attr("align")
        {
            match align.trim().to_ascii_lowercase().as_str() {
                "left" => out.push(D::Float(crate::properties::Float::Left)),
                "right" => out.push(D::Float(crate::properties::Float::Right)),
                "center" if local == "table" => out.extend([
                    D::MarginLeft(LengthPercentageOrAuto::Auto),
                    D::MarginRight(LengthPercentageOrAuto::Auto),
                ]),
                _ => {}
            }
        }
        if matches!(local, "img" | "embed" | "object" | "iframe" | "video") {
            let margin = |attr: &str| {
                e.attr(attr)
                    .and_then(parse_dimension)
                    .map(LengthPercentageOrAuto::LengthPercentage)
            };
            if let Some(h) = margin("hspace") {
                out.extend([D::MarginLeft(h), D::MarginRight(h)]);
            }
            if let Some(v) = margin("vspace") {
                out.extend([D::MarginTop(v), D::MarginBottom(v)]);
            }
        }
    }
}

fn legacy_align(value: &str) -> Option<TextAlign> {
    [
        ("left", TextAlign::Left),
        ("right", TextAlign::Right),
        ("center", TextAlign::Center),
        ("middle", TextAlign::Center),
        ("justify", TextAlign::Justify),
    ]
    .into_iter()
    .find_map(|(name, align)| value.eq_ignore_ascii_case(name).then_some(align))
}

/// HTML non-negative integer attributes consume a leading digit run, even with
/// trailing units. Bound the resulting lengths like other legacy size hints.
fn legacy_pixels(input: &str) -> Option<Length> {
    let input = input.trim_start_matches(|c: char| c.is_ascii_whitespace());
    // Check the sign after parsing since negative zero is still zero.
    let sign = usize::from(input.starts_with(['+', '-']));
    let digits = input[sign..].bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let value = input[sign..sign + digits].parse::<u32>().unwrap_or(u32::MAX);
    (value == 0 || !input.starts_with('-')).then(|| Length::px(value.min(10_000) as f32))
}

/// Flat rules get their thickness from the two borders. Inset rules use an
/// outer height, dropping the lower border for a single pixel.
/// The presentation attributes of an SVG element that stand for CSS properties the boxes of
/// the page use: `width` and `height` of an `svg` element (SVG 2 §6.6, §7) and the transform
/// properties (css-transforms-1 §6, §7), where a gradient and a pattern name `transform`
/// their own way. A value that does not parse is ignored.
fn svg_hints(e: &Element, out: &mut Vec<PropertyDeclaration>) {
    use crate::transform::{parse_svg_transform, parse_transform_origin};
    use crate::values::ValueParser;
    if e.name.local == "svg" {
        for name in ["width", "height"] {
            // a number is a length in user units (SVG 2 §6.6), as in quirks mode
            let declarations = e.attr(name).and_then(|value| {
                let value = crate::syntax::parse_component_values(value);
                crate::properties::parse_declaration(name, &value, lhtml_dom::QuirksMode::Quirks).ok()
            });
            out.extend(declarations.into_iter().flatten());
        }
    }
    // what `currentColor` is inside a picture
    if let Some(value) = e.attr("color") {
        let value = crate::syntax::parse_component_values(value);
        let color = crate::properties::parse_declaration("color", &value, lhtml_dom::QuirksMode::NoQuirks);
        out.extend(color.into_iter().flatten());
    }
    let transform = match e.name.local.as_str() {
        "linearGradient" | "radialGradient" => "gradientTransform",
        "pattern" => "patternTransform",
        _ => "transform",
    };
    if let Some(functions) = e.attr(transform).and_then(parse_svg_transform) {
        out.push(PropertyDeclaration::Transform(functions));
    }
    if let Some(value) = e.attr("transform-origin") {
        let values = crate::syntax::parse_component_values(value);
        let mut input = ValueParser::new(&values);
        // a number is a length in user units (SVG 2 §6.6)
        input.unitless_lengths = true;
        if let Some(origin) = parse_transform_origin(&mut input).filter(|_| input.is_exhausted()) {
            out.push(PropertyDeclaration::TransformOrigin(origin));
        }
    }
}

fn hr_hints(e: &Element, out: &mut Vec<PropertyDeclaration>) {
    use crate::properties::{BoxSizing, PropertyDeclaration as D};
    let zero = LengthPercentageOrAuto::LengthPercentage(LengthPercentage::zero());
    match e.attr("align").and_then(legacy_align) {
        Some(TextAlign::Left) => out.push(D::MarginLeft(zero)),
        Some(TextAlign::Right) => out.push(D::MarginRight(zero)),
        _ => {}
    }
    if let Some(color) = e.attr("color").and_then(parse_legacy_color) {
        out.push(D::Color(Color::Rgba(color)));
    }
    let Some(size) = e.attr("size").and_then(legacy_pixels) else {
        return;
    };
    if e.attr("color").is_some() || e.attr("noshade").is_some() {
        let width = Length::px(size.value / 2.);
        out.extend([
            D::BorderTopWidth(width),
            D::BorderRightWidth(width),
            D::BorderBottomWidth(width),
            D::BorderLeftWidth(width),
        ]);
    } else {
        out.push(D::BoxSizing(BoxSizing::BorderBox));
        if size.value <= 1. {
            out.push(D::BorderBottomWidth(Length::px(0.)));
        } else {
            out.push(D::Height(LengthPercentageOrAuto::LengthPercentage(
                LengthPercentage::Length(size),
            )));
        }
    }
}

/// HTML Rendering, tables. Cell hints come from the nearest table, independently
/// of its computed style, so author declarations can override each side.
fn table_hints(table: &Element, cell: bool, out: &mut Vec<PropertyDeclaration>) {
    use PropertyDeclaration as D;
    if cell {
        if let Some(px) = table.attr("cellpadding").and_then(legacy_pixels) {
            let p = LengthPercentage::Length(px);
            out.extend([
                D::PaddingTop(p),
                D::PaddingRight(p),
                D::PaddingBottom(p),
                D::PaddingLeft(p),
            ]);
        }
        // Valid rules replace the default inset borders from the border attribute.
        if table.attr("rules").is_some_and(|rules| {
            ["none", "groups", "rows", "cols", "all"]
                .iter()
                .any(|v| rules.eq_ignore_ascii_case(v))
        }) {
            return;
        }
    } else {
        if let Some(px) = table.attr("cellspacing").and_then(legacy_pixels) {
            out.push(D::BorderSpacing([px; 2]));
        }
        if let Some(color) = table.attr("bordercolor").and_then(parse_legacy_color) {
            let color = Color::Rgba(color);
            out.extend([
                D::BorderTopColor(color),
                D::BorderRightColor(color),
                D::BorderBottomColor(color),
                D::BorderLeftColor(color),
            ]);
        }
    }
    let Some(border) = table.attr("border") else { return };
    // An empty or invalid border attribute is equivalent to border="1".
    let width = legacy_pixels(border).unwrap_or(Length::px(1.));
    if width.value == 0. {
        return;
    }
    if cell {
        border_hints(Length::px(1.), BorderStyle::Inset, out);
    } else {
        border_hints(width, BorderStyle::Outset, out);
    }
}

fn border_hints(width: Length, style: BorderStyle, out: &mut Vec<PropertyDeclaration>) {
    use PropertyDeclaration as D;
    out.extend([
        D::BorderTopWidth(width),
        D::BorderRightWidth(width),
        D::BorderBottomWidth(width),
        D::BorderLeftWidth(width),
        D::BorderTopStyle(style),
        D::BorderRightStyle(style),
        D::BorderBottomStyle(style),
        D::BorderLeftStyle(style),
    ]);
}

/// HTML §15.5. The character count gives a text control its intrinsic
/// width. Keep CSS width automatic so flex and grid can still stretch it.
pub(crate) fn text_control_width(e: &Element) -> Option<Length> {
    let attr = match e.name.local.as_str() {
        "input" if is_text_field(e.attr("type")) => "size",
        "textarea" => "cols",
        _ => return None,
    };
    let value = e
        .attr(attr)
        .and_then(legacy_pixels)
        .map(|length| length.value)
        .filter(|v| *v > 0.)
        .or_else(|| if attr == "size" { number_columns(e) } else { None })
        .unwrap_or(20.);
    Some(Length {
        value,
        unit: LengthUnit::Ch,
    })
}

/// Reserve enough columns for either bound at the precision of the step grid.
fn number_columns(e: &Element) -> Option<f32> {
    if !e.attr("type")?.trim().eq_ignore_ascii_case("number") {
        return None;
    }
    let number = |name| e.attr(name)?.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    let (min, max) = (number("min")?, number("max")?);
    if max < min || e.attr("step").is_some_and(|s| s.trim().eq_ignore_ascii_case("any")) {
        return None;
    }
    let step = number("step").filter(|s| *s > 0.).unwrap_or(1.);
    let parts = |n: f64| {
        let text = n.to_string();
        text.split_once('.')
            .map_or((text.len(), 0), |(i, f)| (i.len(), f.len() + 1))
    };
    let (lo, a) = parts(min);
    let (hi, b) = parts(max);
    Some((lo.max(hi) + a.max(b).max(parts(step).1)) as f32)
}

/// Whether an `input` of this `type` is a one-line text field (text, search, email,
/// password, number, url, tel; a missing or unknown type is text, §4.10.5).
pub fn is_text_field(kind: Option<&str>) -> bool {
    let kind = kind.unwrap_or("text").trim().to_ascii_lowercase();
    !matches!(
        kind.as_str(),
        "hidden"
            | "checkbox"
            | "radio"
            | "range"
            | "color"
            | "submit"
            | "reset"
            | "button"
            | "image"
            | "file"
            | "date"
            | "month"
            | "week"
            | "time"
            | "datetime-local"
    )
}

fn body_hints(body: &Element, out: &mut Vec<PropertyDeclaration>) {
    use PropertyDeclaration as D;
    if let Some(color) = body.attr("text").and_then(parse_legacy_color) {
        out.push(D::Color(Color::Rgba(color)));
    }
    // 15.3.2: the body's margins from its old attributes, the first one present winning
    let margin = |names: &[&str]| {
        names
            .iter()
            .find_map(|n| body.attr(n).and_then(parse_dimension))
            .map(LengthPercentageOrAuto::LengthPercentage)
    };
    if let Some(m) = margin(&["marginheight", "topmargin"]) {
        out.push(D::MarginTop(m));
    }
    if let Some(m) = margin(&["marginheight", "bottommargin"]) {
        out.push(D::MarginBottom(m));
    }
    if let Some(m) = margin(&["marginwidth", "leftmargin"]) {
        out.push(D::MarginLeft(m));
    }
    if let Some(m) = margin(&["marginwidth", "rightmargin"]) {
        out.push(D::MarginRight(m));
    }
}

fn font_hints(font: &Element, out: &mut Vec<PropertyDeclaration>) {
    use PropertyDeclaration as D;
    if let Some(color) = font.attr("color").and_then(parse_legacy_color) {
        out.push(D::Color(Color::Rgba(color)));
    }
    if let Some(face) = font.attr("face") {
        let families: Vec<FontFamily> = face
            .split(',')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(|f| match f.to_ascii_lowercase().as_str() {
                "serif" => FontFamily::Generic(GenericFamily::Serif),
                "sans-serif" => FontFamily::Generic(GenericFamily::SansSerif),
                "monospace" => FontFamily::Generic(GenericFamily::Monospace),
                _ => FontFamily::Named(f.to_string()),
            })
            .collect();
        if !families.is_empty() {
            out.push(D::FontFamily(families));
        }
    }
    if let Some(size) = font.attr("size").and_then(parse_legacy_font_size) {
        out.push(D::FontSize(size));
    }
}

/// HTML's "rules for parsing a legacy colour value" (2.3.6): what `bgcolor="chucknorris"`
/// means, as browsers have always read it.
pub fn parse_legacy_color(input: &str) -> Option<Rgba> {
    let input = input.trim_matches(|c: char| c.is_ascii_whitespace());
    if input.is_empty() || input.eq_ignore_ascii_case("transparent") {
        return None;
    }
    if let Some(color) = named_color(input) {
        return Some(color);
    }
    if input.len() == 4
        && let Some(hex) = input.strip_prefix('#')
        && let Some(color) = hex_color(hex)
    {
        return Some(color);
    }
    // code points beyond the BMP count as "00"
    let mut text: String = input
        .chars()
        .map(|c| {
            if (c as u32) > 0xffff {
                "00".to_string()
            } else {
                c.to_string()
            }
        })
        .collect();
    if text.chars().count() > 128 {
        text = text.chars().take(128).collect();
    }
    if let Some(rest) = text.strip_prefix('#') {
        text = rest.to_string();
    }

    let mut digits: Vec<char> = text
        .chars()
        .map(|c| if c.is_ascii_hexdigit() { c } else { '0' })
        .collect();
    while digits.is_empty() || !digits.len().is_multiple_of(3) {
        digits.push('0');
    }
    let length = digits.len() / 3;
    let mut parts: Vec<Vec<char>> = digits.chunks(length).map(<[char]>::to_vec).collect();
    if length > 8 {
        for part in &mut parts {
            part.drain(..length - 8);
        }
    }
    while parts[0].len() > 2 && parts.iter().all(|p| p[0] == '0') {
        for part in &mut parts {
            part.remove(0);
        }
    }
    for part in &mut parts {
        part.truncate(2);
    }
    let channel = |p: &Vec<char>| u8::from_str_radix(&p.iter().collect::<String>(), 16).ok();
    Some(Rgba::new(
        channel(&parts[0])?,
        channel(&parts[1])?,
        channel(&parts[2])?,
        255,
    ))
}

/// HTML's "rules for parsing dimension values" (2.3.4.4): `50%` or `120` (px).
pub fn parse_dimension(input: &str) -> Option<LengthPercentage> {
    let input = input.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let digits = input.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let mut end = digits;
    let rest = &input[digits..];
    if let Some(fraction) = rest.strip_prefix('.') {
        let more = fraction.chars().take_while(char::is_ascii_digit).count();
        if more > 0 {
            end += 1 + more;
        }
    }
    let value: f32 = input[..end].parse().ok()?;
    if input[end..].starts_with('%') {
        Some(LengthPercentage::Percentage(value / 100.0))
    } else {
        Some(LengthPercentage::Length(Length::px(value)))
    }
}

/// HTML's "rules for parsing a legacy font size" (`<font size="+1">`), as the absolute-size
/// keyword it maps to (15.3.4).
pub fn parse_legacy_font_size(input: &str) -> Option<FontSize> {
    let input = input.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let (sign, rest) = match input.chars().next()? {
        '+' => (1, &input[1..]),
        '-' => (-1, &input[1..]),
        _ => (0, input),
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let value = rest[..digits].parse().unwrap_or(i64::MAX);
    let size = match sign {
        1 => 3i64.saturating_add(value),
        -1 => 3i64.saturating_sub(value),
        _ => value,
    }
    .clamp(1, 7);
    let factor = match size {
        1 => 3.0 / 4.0,
        2 => 8.0 / 9.0,
        3 => 1.0,
        4 => 6.0 / 5.0,
        5 => 3.0 / 2.0,
        6 => 2.0,
        _ => 3.0,
    };
    Some(FontSize::Keyword(factor))
}
