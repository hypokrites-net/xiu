//! Host-driven resource discovery. Sheet positions are assigned at discovery, before a
//! reply can arrive. Sorting the positions places imports before their importing sheet.
//!
//! What a page can make a load keep, and ask for, is bounded:
//! - requests: at most [`MAX_STYLE_SHEETS`] style sheets, one request per distinct `img`
//!   URL (at most [`MAX_IMAGES`]) and one per distinct image URL the style sheets name,
//!   whichever and however many sheets name it (at most [`MAX_STYLE_IMAGES`]); a sheet keeps
//!   at most [`lhtml_css::MAX_IMPORT_REFERENCES`] `@import`s, and none is discovered once the
//!   sheets are all placed;
//! - bytes: URL expansion, retained metadata and every reply count against [`MAX_LOAD_BYTES`],
//!   kept or refused. Once spent, outstanding and later requests are refused without a fetch.
//!   [`Engine::load`], and a host that fetches one request at a time (or keeps a byte bound
//!   on what is in flight) and checks [`Loading::is_pending`] before each fetch, reads at
//!   most the budget and the one reply that crossed it;
//! - memory: an image named only by a style sheet keeps no target, a sheet's image
//!   references are discovered once per sheet, and the diagnostics keep the first
//!   [`MAX_MISSING`] things not used and count the rest;
//! - frames: a `frame`'s document is a load of its own inside the page's, begun when the page
//!   has its replies and its layout, spending the page's byte, node and frame budgets
//!   (`frames.rs`); the host sees one list of requests;
//! - bookkeeping: supplying a reply is O(log n) in the requests outstanding.
use super::*;
use crate::frames::{FrameDocument, MAX_FRAME_DEPTH, MAX_FRAMES, Nest};
use crate::sheets::SheetOwner;
use crate::svg_transform::SvgTransforms;
use resource::{Decision, ResourceError, ResourcePolicy};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

impl DocumentSession {
    /// Read once per display-list image URL and keep the tree for hover queries.
    pub fn svg_metadata(&self, url: &str) -> Option<lhtml_image::svg::Metadata> {
        let image = self.image(url)?;
        lhtml_image::svg::Metadata::parse(&image.bytes).ok()
    }
}

/// Project the supported foreign DOM into a self-contained static image. Only
/// listed shapes, groups and local paint and filter definitions participate.
fn inline_svg(doc: &Document, page: &mut SvgSheet<'_>, root: NodeId, default_family: &str) -> Option<Vec<u8>> {
    let sheet = page.rules_for(doc, root);
    project_svg(doc, root, default_family, &StyleMap::default(), &sheet, None)
}

/// The parts of a `font` shorthand that the image decoder reads, in the units it reads
/// (css-fonts-4 §6.1: the shorthand sets every one of them).
fn font_longhands(value: &str) -> Vec<(String, String)> {
    let block = lhtml_css::cssom::Block::parse(&format!("font: {value}"), lhtml_dom::QuirksMode::NoQuirks);
    ["font-size", "font-family", "font-weight"]
        .into_iter()
        .map(|name| (name, block.value(name)))
        .filter(|(name, value)| match *name {
            "font-size" => ["px", "em"]
                .iter()
                .any(|unit| value.strip_suffix(unit).is_some_and(|n| n.parse::<f32>().is_ok())),
            "font-weight" => matches!(value.as_str(), "normal" | "bold") || value.parse::<u16>().is_ok(),
            _ => !value.is_empty(),
        })
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// Whether a `text-shadow` is one the image decoder draws: up to 16 layers, none blurred. A picture
/// with another one would be refused whole.
fn sharp_shadows(value: &str) -> bool {
    use lhtml_css::values::{LengthContext, ValueParser, parse_text_shadow_list};
    if value == "inherit" {
        return true;
    }
    let values = lhtml_css::syntax::parse_component_values(value);
    let mut parser = ValueParser::new(&values);
    let lengths = LengthContext {
        font_metrics: &Default::default,
        font_size: 16.,
        root_font: Some(lhtml_css::values::RootFont::fallback(16.)),
        line_height: lhtml_css::values::LineUnit::Px(16.),
        viewport_width: 16.,
        viewport_height: 16.,
    };
    parse_text_shadow_list(&mut parser).is_some_and(|layers| {
        parser.is_exhausted()
            && value.len() <= 4096
            && layers.len() <= 16
            && layers.iter().all(|layer| layer.compute(&lengths).blur == 0.)
    })
}

/// Whether a `stroke-dasharray` is `none` or a list of numbers, pixels and percentages.
fn dashes(value: &str) -> bool {
    let length = |token: &str| {
        let number = token.trim_end_matches("px").trim_end_matches('%');
        number.parse::<f32>().is_ok_and(|n| n.is_finite() && n >= 0.)
    };
    matches!(value, "none" | "inherit")
        || value.split(',').all(|group| {
            let mut tokens = group.split_ascii_whitespace().peekable();
            tokens.peek().is_some() && tokens.all(length)
        })
}

/// Whether a `preserveAspectRatio` value is an alignment and an optional `meet` or `slice`.
fn aspect_ratio(value: &str) -> bool {
    let mut parts = value.split_ascii_whitespace();
    let align = parts.next().unwrap_or_default();
    let known = align == "none"
        || align
            .strip_prefix('x')
            .and_then(|a| a.split_once('Y'))
            .is_some_and(|(x, y)| [x, y].iter().all(|a| matches!(*a, "Min" | "Mid" | "Max")));
    known && parts.next().is_none_or(|p| matches!(p, "meet" | "slice")) && parts.next().is_none()
}

/// The size of an inline SVG's viewport in user units without a `viewBox`: its natural
/// size, else a length the page gives its box, else 300 by 150.
fn viewport_size(natural: lhtml_image::svg::NaturalSize, style: Option<&Arc<lhtml_css::ComputedValues>>) -> [f32; 2] {
    use lhtml_css::values::{ComputedLength, ComputedLengthOrAuto};
    let length = |value: Option<ComputedLengthOrAuto>| match value {
        Some(ComputedLengthOrAuto::Length(ComputedLength::Px(px))) => Some(px),
        _ => None,
    };
    let (width, height) = lhtml_image::svg::NaturalSize {
        width: natural.width.or(length(style.map(|s| s.width))),
        height: natural.height.or(length(style.map(|s| s.height))),
        ..natural
    }
    .resolve((300., 150.));
    [width, height]
}

pub(super) fn project_images(session: &mut DocumentSession) {
    // The unfiltered projection was charged to the load budget at discovery.
    // Drop the prior snapshots before rebuilding, including shared images.
    session.elements.svg_regions.clear();
    for &(node, _, _) in &session.svg_nodes {
        if let Some(info) = session.images.0.remove(&node) {
            session.image_resources.remove(&info.url);
        }
    }
    if session.svg_nodes.is_empty() {
        session.rendered.diagnostics.images = session.images.0.len();
        return;
    }
    let rules = page_style_rules(&session.document);
    let mut page = SvgSheet::new(&rules, Some(&session.states));
    for &(node, size, family) in &session.svg_nodes {
        let (doc, styles) = (&session.document, &session.styles);
        let sheet = page.rules_for(doc, node);
        let viewport = viewport_size(size, styles.get(node));
        let transforms = SvgTransforms::new(doc, node, styles, &sheet, viewport);
        let Some(bytes) = project_svg(doc, node, family, styles, &sheet, Some(&transforms)) else {
            continue;
        };
        let (width, height) = size.resolve((300., 150.));
        let regions = svg_regions(doc, node, styles, [width, height], &sheet, &transforms);
        session.elements.svg_regions.insert(node, regions);
        let hash = lhtml_display_list::Fingerprint::of(&bytes);
        let resource = Resource {
            url: Url::parse(&format!("urn:sha256:{}", hash.to_hex())).unwrap(),
            media_type: Some(ImageFormat::Svg.media_type().into()),
            bytes,
        };
        let url = resource.url.to_string();
        session.images.0.insert(
            node,
            ImageInfo {
                url: url.clone(),
                width,
                height,
                svg: Some(size),
                embedded_svg: false,
                inline_svg: true,
                orientation: 1,
                media_type: resource.media_type.clone(),
                fingerprint: Some(hash.0),
            },
        );
        session.image_resources.insert(url, resource);
    }
    session.rendered.diagnostics.images = session.images.0.len();
}

fn project_svg(
    doc: &Document,
    root: NodeId,
    default_family: &str,
    styles: &StyleMap,
    sheet: &SvgRules<'_>,
    transforms: Option<&SvgTransforms<'_>>,
) -> Option<Vec<u8>> {
    const LIMIT: usize = 2 * 1024 * 1024;
    // The picture knows nothing of the page: `currentColor` needs the colours the cascade gave.
    // One that names none stays the same picture wherever it stands.
    let current = styles.get(root).filter(|_| names_current_color(doc, root, sheet));
    let color_of = |node: NodeId| styles.get(node).map(|s| s.color);
    let mut xml = String::from("<svg xmlns='http://www.w3.org/2000/svg'");
    fn valid_id(id: &str) -> bool {
        !id.is_empty() && !id.contains(['<', '&', '\'', '"', '(', ')']) && !id.contains(char::is_whitespace)
    }
    let mut servers = std::collections::HashMap::new();
    let attributes =
        |xml: &mut String, node, keys: &[&str], ids: &std::collections::HashMap<&str, &str>| -> Option<()> {
            for key in keys {
                if *key == "color" {
                    let Some(base) = current else { continue };
                    let around = if node == root {
                        Some(lhtml_css::values::Rgba::BLACK)
                    } else if doc
                        .element(node)
                        .is_some_and(|e| matches!(e.name.local.as_str(), "stop" | "pattern"))
                    {
                        // what these inherit from is not in the picture
                        Some(base.color)
                    } else {
                        doc.parent(node).and_then(color_of)
                    };
                    if let Some(c) = color_of(node).filter(|c| Some(*c) != around) {
                        xml.push_str(&format!(" color='#{:02x}{:02x}{:02x}{:02x}'", c.r, c.g, c.b, c.a));
                    }
                    continue;
                }
                // The cascade has read the attribute, at its lowest specificity.
                if let Some(transforms) = transforms
                    && matches!(*key, "transform" | "gradientTransform" | "patternTransform")
                {
                    if let Some(matrix) = transforms.matrix(node).filter(|m| *m != [1., 0., 0., 1., 0., 0.]) {
                        let [a, b, c, d, e, f] = matrix.map(|v| if v.abs() < 1e-12 { 0. } else { v as f32 });
                        xml.push_str(&format!(" {key}='matrix({a} {b} {c} {d} {e} {f})'"));
                    }
                    continue;
                }
                // Author declarations override the engine default.
                let mut value = doc
                    .attr(node, key)
                    .or((node == root && *key == "font-family").then_some(default_family));
                if *key == "href" && value.is_none() {
                    value = doc.element(node)?.attrs.iter().find_map(|a| {
                        (a.name.ns == Some(lhtml_dom::Namespace::XLink) && a.name.local == "href")
                            .then_some(a.value.as_str())
                    });
                }
                // The SVG's own `<style>` rules beat presentation attributes.
                if let Some(v) = sheet.value(node, key) {
                    value = Some(v);
                }
                // An element's own `style` beats every sheet; the root takes only its
                // paint and font from it (its box is laid out by the page).
                let own;
                if (*key == "clip-path" || node != root || PAINT.contains(key) || FONT.contains(key))
                    && let Some(style) = doc.attr(node, "style")
                {
                    own = style
                        .split(';')
                        .rev()
                        .filter_map(|d| d.split_once(':'))
                        .find_map(|(k, v)| {
                            let (k, v) = (k.trim(), v.trim());
                            if k.eq_ignore_ascii_case(key) {
                                Some(Cow::Borrowed(v))
                            } else if k.eq_ignore_ascii_case("font") && FONT.contains(key) {
                                let mut parts = font_longhands(v).into_iter();
                                parts.find(|(part, _)| part == key).map(|(_, v)| Cow::Owned(v))
                            } else {
                                None
                            }
                        });
                    value = own.as_deref().or(value);
                }
                // One the decoder cannot read would refuse the image: the default stands.
                if *key == "preserveAspectRatio" && !value.is_some_and(aspect_ratio)
                    || *key == "text-shadow" && !value.is_some_and(sharp_shadows)
                    || *key == "stroke-dasharray" && !value.is_some_and(dashes)
                {
                    continue;
                }
                if let Some(value) = value {
                    // A missing server would invalidate the entire decoded image.
                    let value = if *key == "filter"
                        || matches!(*key, "fill" | "stroke")
                            && value.trim().get(..4).is_some_and(|s| s.eq_ignore_ascii_case("url("))
                    {
                        let paint = value.trim();
                        match paint.strip_prefix("url(#").and_then(|s| s.strip_suffix(')')) {
                            Some(id) if ids.get(id) == Some(&if *key == "filter" { "filter" } else { "paint" }) => {
                                paint
                            }
                            _ => "none",
                        }
                    } else if *key == "href" {
                        if !value
                            .trim()
                            .strip_prefix('#')
                            .is_some_and(|id| matches!(ids.get(id).copied(), Some("g" | "text")))
                        {
                            continue;
                        }
                        value.trim()
                    } else {
                        value
                    };
                    if *key != "font-family" && value.contains(['<', '&', '\'', '"']) {
                        continue;
                    }
                    if xml.len().saturating_add(value.len()) > LIMIT {
                        return None;
                    }
                    xml.push(' ');
                    xml.push_str(key);
                    xml.push_str("='");
                    if *key == "font-family" {
                        escaped(xml, value)?;
                    } else {
                        xml.push_str(value);
                    }
                    xml.push('\'');
                }
            }
            Some(())
        };
    fn escaped(xml: &mut String, data: &str) -> Option<()> {
        for ch in data.chars() {
            match ch {
                '&' => xml.push_str("&amp;"),
                '<' => xml.push_str("&lt;"),
                '>' => xml.push_str("&gt;"),
                '\'' => xml.push_str("&apos;"),
                _ => xml.push(ch),
            }
            if xml.len() > LIMIT {
                return None;
            }
        }
        Some(())
    }
    // Keep descriptions separate from painted text. A leaf can still use the
    // compact empty tag when it has no title.
    fn describe(doc: &Document, node: NodeId, xml: &mut String, leaf: Option<&str>) -> Option<()> {
        for key in ["role", "aria-label"] {
            if let Some(value) = doc.attr(node, key) {
                xml.push(' ');
                xml.push_str(key);
                xml.push_str("='");
                escaped(xml, value)?;
                xml.push('\'');
            }
        }
        let title = doc.children(node).find(|&child| {
            doc.element(child)
                .is_some_and(|e| e.name.ns == lhtml_dom::Namespace::Svg && e.name.local == "title")
        });
        if let Some(title) = title {
            xml.push_str("><title>");
            for child in doc.descendants(title) {
                if let Some(data) = doc.text(child) {
                    escaped(xml, data)?;
                }
            }
            xml.push_str("</title>");
            if let Some(tag) = leaf {
                xml.push_str("</");
                xml.push_str(tag);
                xml.push('>');
            }
        } else if leaf.is_some() {
            xml.push_str("/>");
        } else {
            xml.push('>');
        }
        (xml.len() <= LIMIT).then_some(())
    }
    attributes(
        &mut xml,
        root,
        &["width", "height", "viewBox", "preserveAspectRatio"],
        &servers,
    )?;
    const FONT: [&str; 5] = ["font-size", "font-family", "font-weight", "text-anchor", "text-shadow"];
    // Collect definitions before projecting paint, including forward references.
    const MAX_DEPTH: usize = 32;
    let children = |parent| {
        doc.children(parent).filter_map(|node| {
            let e = doc.element(node).filter(|e| e.name.ns == lhtml_dom::Namespace::Svg)?;
            Some((node, e.name.local.as_str()))
        })
    };
    let mut groups = vec![children(root)];
    let mut definitions = Vec::new();
    while let Some(group) = groups.last_mut() {
        let Some((node, tag)) = group.next() else {
            groups.pop();
            continue;
        };
        if tag == "g" && groups.len() <= MAX_DEPTH {
            groups.push(children(node));
        }
        if tag != "defs" {
            continue;
        }
        for (definition, kind) in children(node) {
            let keys: &[&str] = match kind {
                "g" | "clipPath" => &["id", "transform"],
                "text" => &["id", "x", "y", "dx", "dy", "transform"],
                "filter" => &["id", "x", "y", "width", "height", "filterUnits"],
                "pattern" => &["id", "width", "height", "patternUnits", "patternTransform", "color"],
                "linearGradient" => &["id", "x1", "y1", "x2", "y2", "gradientUnits", "gradientTransform"],
                "radialGradient" => &["id", "cx", "cy", "r", "gradientTransform"],
                _ => continue,
            };
            let Some(id) = doc.attr(definition, "id").filter(|id| valid_id(id)) else {
                continue;
            };
            if servers.contains_key(id) {
                continue;
            }
            servers.insert(
                id,
                match kind {
                    "g" | "text" | "clipPath" | "filter" => kind,
                    _ => "paint",
                },
            );
            // The image decoder also limits the complete tree to 8192 nodes.
            if servers.len() > 8192 {
                return None;
            }
            definitions.push((definition, kind, keys));
        }
    }
    attributes(&mut xml, root, &PAINT, &servers)?;
    attributes(&mut xml, root, &FONT, &servers)?;
    describe(doc, root, &mut xml, None)?;
    if !definitions.is_empty() {
        xml.push_str("<defs>");
        for (definition, kind, keys) in definitions {
            xml.push('<');
            xml.push_str(kind);
            attributes(&mut xml, definition, keys, &servers)?;
            if matches!(kind, "g" | "text") {
                attributes(&mut xml, definition, &PAINT, &servers)?;
                attributes(&mut xml, definition, &FONT, &servers)?;
            }
            describe(doc, definition, &mut xml, None)?;
            if kind == "filter" {
                for (primitive, name) in children(definition) {
                    match name {
                        "feGaussianBlur" => {
                            xml.push_str("<feGaussianBlur");
                            attributes(&mut xml, primitive, &["in", "stdDeviation", "result"], &servers)?;
                            describe(doc, primitive, &mut xml, Some(name))?;
                        }
                        "feMerge" => {
                            xml.push_str("<feMerge");
                            attributes(&mut xml, primitive, &["result"], &servers)?;
                            describe(doc, primitive, &mut xml, None)?;
                            for (input, _) in children(primitive).filter(|(_, n)| *n == "feMergeNode") {
                                xml.push_str("<feMergeNode");
                                attributes(&mut xml, input, &["in"], &servers)?;
                                describe(doc, input, &mut xml, Some("feMergeNode"))?;
                                if xml.len() > LIMIT {
                                    return None;
                                }
                            }
                            xml.push_str("</feMerge>");
                        }
                        _ => continue,
                    }
                    if xml.len() > LIMIT {
                        return None;
                    }
                }
            } else if kind == "text" {
                text(doc, definition, 0, &mut xml, &|xml, node, keys| {
                    attributes(xml, node, keys, &servers)
                })?;
            } else if matches!(kind, "pattern" | "g" | "clipPath") {
                walk(
                    doc,
                    definition,
                    0,
                    &mut xml,
                    &|xml, node, keys| attributes(xml, node, keys, &servers),
                    &StyleMap::default(),
                )?;
            } else {
                for (stop, _) in children(definition).filter(|(_, tag)| *tag == "stop") {
                    xml.push_str("<stop");
                    attributes(
                        &mut xml,
                        stop,
                        &["offset", "color", "stop-color", "stop-opacity"],
                        &servers,
                    )?;
                    describe(doc, stop, &mut xml, Some("stop"))?;
                    if xml.len() > LIMIT {
                        return None;
                    }
                }
            }
            xml.push_str("</");
            xml.push_str(kind);
            xml.push('>');
        }
        xml.push_str("</defs>");
        if xml.len() > LIMIT {
            return None;
        }
    }
    let attributes = |xml: &mut String, node, keys: &[&str]| attributes(xml, node, keys, &servers);
    const PAINT: [&str; 10] = [
        "color",
        "clip-path",
        "filter",
        "fill",
        "fill-opacity",
        "stroke",
        "stroke-width",
        "stroke-opacity",
        "stroke-dasharray",
        "opacity",
    ];
    const SHAPES: [(&str, &[&str]); 9] = [
        ("use", &["href", "x", "y"]),
        ("rect", &["x", "y", "width", "height", "rx"]),
        ("circle", &["cx", "cy", "r"]),
        ("ellipse", &["cx", "cy", "rx", "ry"]),
        ("line", &["x1", "y1", "x2", "y2"]),
        ("path", &["d", "fill-rule", "stroke-linecap"]),
        ("polyline", &["points"]),
        ("polygon", &["points"]),
        ("text", &["x", "y", "dx", "dy"]),
    ];
    // `g` nests: its paint, opacity and transform reach the shapes inside it.
    // Deeper than MAX_DEPTH groups are skipped whole, never partly emitted.
    type Attributes<'a> = dyn Fn(&mut String, NodeId, &[&str]) -> Option<()> + 'a;
    // SVG 2 §§12.2, 12.4: foreignObject establishes a containing block in local
    // user units. Project solid backgrounds of simple in-flow HTML blocks
    // into a clipped viewport. The enclosing transform (including animation)
    // and the outer SVG's zoom then apply to the whole viewport once.
    fn foreign_blocks(
        doc: &Document,
        node: NodeId,
        xml: &mut String,
        attributes: &Attributes<'_>,
        styles: &StyleMap,
    ) -> Option<()> {
        use lhtml_css::properties::{Display, Float, Position, Visibility};
        let [_, _, width, height] = nested_viewport(doc, node, [0., 0.]);
        if width <= 0. || height <= 0. || styles.get(node).is_none() {
            return Some(());
        }
        xml.push_str("<svg");
        attributes(
            xml,
            node,
            &["x", "y", "width", "height", "transform", "opacity", "clip-path"],
        )?;
        xml.push_str(" overflow='hidden'>");
        let mut y = 0.;
        for child in doc.children(node) {
            let Some(s) = styles.get(child) else { continue };
            if !doc
                .element(child)
                .is_some_and(|e| e.name.ns == lhtml_dom::Namespace::Html)
                || !matches!(s.display, Display::Block | Display::FlowRoot)
                || s.position != Position::Static
                || s.float != Float::None
            {
                continue;
            }
            let Some(h) = s.height.resolve(Some(height)) else {
                continue;
            };
            let x = s.margin_left.resolve(Some(width)).unwrap_or_default();
            let right = s.margin_right.resolve(Some(width)).unwrap_or_default();
            let w = s.width.resolve(Some(width)).unwrap_or(width - x - right);
            y += s.margin_top.resolve(Some(width)).unwrap_or_default();
            let c = s.background_color.resolve(s.color);
            if s.visibility == Visibility::Visible && w > 0. && h > 0. && c.a != 0 {
                let alpha = f32::from(c.a) / 255. * s.opacity;
                xml.push_str(&format!(
                    "<rect x='{x}' y='{y}' width='{w}' height='{h}' stroke='none' \
                     fill='#{:02x}{:02x}{:02x}' fill-opacity='{alpha}'/>",
                    c.r, c.g, c.b
                ));
                if xml.len() > LIMIT {
                    return None;
                }
            }
            y += h + s.margin_bottom.resolve(Some(width)).unwrap_or_default();
        }
        xml.push_str("</svg>");
        Some(())
    }

    fn walk(
        doc: &Document,
        parent: NodeId,
        depth: usize,
        xml: &mut String,
        attributes: &Attributes<'_>,
        styles: &StyleMap,
    ) -> Option<()> {
        for node in doc.children(parent) {
            if styles
                .get(node)
                .is_some_and(|s| s.display == lhtml_css::properties::Display::None)
            {
                continue;
            }
            let Some(e) = doc.element(node).filter(|e| e.name.ns == lhtml_dom::Namespace::Svg) else {
                continue;
            };
            if e.name.local == "g" {
                if depth >= MAX_DEPTH {
                    continue;
                }
                xml.push_str("<g");
                attributes(xml, node, &PAINT)?;
                attributes(xml, node, &["transform"])?;
                attributes(xml, node, &FONT)?;
                describe(doc, node, xml, None)?;
                walk(doc, node, depth + 1, xml, attributes, styles)?;
                xml.push_str("</g>");
            } else if e.name.local == "foreignObject" && depth < MAX_DEPTH {
                foreign_blocks(doc, node, xml, attributes, styles)?;
            } else if e.name.local == "svg" {
                // A nested viewport: its own offset, size and viewBox.
                if depth >= MAX_DEPTH {
                    continue;
                }
                xml.push_str("<svg");
                attributes(
                    xml,
                    node,
                    &[
                        "x",
                        "y",
                        "width",
                        "height",
                        "viewBox",
                        "preserveAspectRatio",
                        "overflow",
                    ],
                )?;
                attributes(xml, node, &["transform"])?;
                attributes(xml, node, &PAINT)?;
                attributes(xml, node, &FONT)?;
                describe(doc, node, xml, None)?;
                walk(doc, node, depth + 1, xml, attributes, styles)?;
                xml.push_str("</svg>");
            } else if let Some(&(tag, keys)) = SHAPES.iter().find(|(tag, _)| e.name.local == *tag) {
                xml.push('<');
                xml.push_str(tag);
                attributes(xml, node, keys)?;
                attributes(xml, node, &["transform"])?;
                attributes(xml, node, &PAINT)?;
                if tag == "text" {
                    attributes(xml, node, &FONT)?;
                    describe(doc, node, xml, None)?;
                    text(doc, node, 0, xml, attributes)?;
                    xml.push_str("</text>");
                } else {
                    describe(doc, node, xml, Some(tag))?;
                }
            } else {
                continue;
            }
            if xml.len() > LIMIT {
                return None;
            }
        }
        Some(())
    }
    // Character data and `tspan`s, nested; `title` and the rest draw nothing. Charge
    // expanded XML as we go.
    fn text(doc: &Document, parent: NodeId, depth: usize, xml: &mut String, attributes: &Attributes<'_>) -> Option<()> {
        for node in doc.children(parent) {
            if let Some(data) = doc.text(node) {
                escaped(xml, data)?;
            } else if depth < MAX_DEPTH
                && doc
                    .element(node)
                    .is_some_and(|e| e.name.ns == lhtml_dom::Namespace::Svg && e.name.local == "tspan")
            {
                xml.push_str("<tspan");
                attributes(xml, node, &["x", "y", "dx", "dy"])?;
                attributes(xml, node, &PAINT)?;
                attributes(xml, node, &FONT)?;
                describe(doc, node, xml, None)?;
                text(doc, node, depth + 1, xml, attributes)?;
                xml.push_str("</tspan>");
            }
            if xml.len() > LIMIT {
                return None;
            }
        }
        Some(())
    }
    walk(doc, root, 0, &mut xml, &attributes, styles)?;
    xml.push_str("</svg>");
    (xml.len() <= LIMIT).then(|| xml.into_bytes())
}

/// One painted element of an inline SVG, for pointer hit testing: its outline mapped
/// into the SVG box's own pixels (viewBox and every transform applied), what of it
/// takes the pointer, and the element a hit names (a `use` instance names the `use`).
#[derive(Clone, Debug)]
pub(crate) struct SvgRegion {
    node: NodeId,
    subpaths: Vec<lhtml_image::svg::Subpath>,
    fill: bool,
    evenodd: bool,
    /// Half the stroke width in box pixels; zero when the stroke takes no pointer.
    stroke: f32,
    /// The clip of the nested `svg` viewports around it, in box pixels
    /// (left, top, right, bottom).
    clip: Option<[f32; 4]>,
    /// The `clip-path`s around it, each the shapes that show, in box pixels.
    clip_paths: Vec<ClipShapes>,
}

type ClipShapes = std::sync::Arc<Vec<Vec<lhtml_image::svg::Subpath>>>;

/// Whether a filled outline has a point inside.
fn fills(subpaths: &[lhtml_image::svg::Subpath], evenodd: bool, x: f32, y: f32) -> bool {
    let mut winding = 0i32;
    let mut crossings = 0u32;
    for (points, _) in subpaths {
        // filling closes every subpath
        for (i, a) in points.iter().enumerate() {
            let b = points[(i + 1) % points.len()];
            if (a[1] <= y) != (b[1] <= y) {
                let t = (y - a[1]) / (b[1] - a[1]);
                if x < a[0] + t * (b[0] - a[0]) {
                    crossings += 1;
                    winding += if b[1] > a[1] { 1 } else { -1 };
                }
            }
        }
    }
    if evenodd { crossings % 2 == 1 } else { winding != 0 }
}

impl SvgRegion {
    fn contains(&self, x: f32, y: f32) -> bool {
        if self.clip.is_some_and(|[l, t, r, b]| x < l || x >= r || y < t || y >= b)
            || !self
                .clip_paths
                .iter()
                .all(|shapes| shapes.iter().any(|s| fills(s, false, x, y)))
        {
            return false;
        }
        if self.fill && fills(&self.subpaths, self.evenodd, x, y) {
            return true;
        }
        self.stroke > 0.
            && self.subpaths.iter().any(|(points, closed)| {
                let n = points.len();
                let edges = if *closed { n } else { n.saturating_sub(1) };
                (0..edges.max(1)).any(|i| {
                    let (a, b) = (points[i], points[(i + 1) % n]);
                    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                    let len = dx * dx + dy * dy;
                    let t = if len > 0. {
                        (((x - a[0]) * dx + (y - a[1]) * dy) / len).clamp(0., 1.)
                    } else {
                        0.
                    };
                    (x - a[0] - t * dx).hypot(y - a[1] - t * dy) <= self.stroke
                })
            })
    }
}

/// The topmost painted element of an inline SVG at a point of its box, if any.
pub(crate) fn svg_hit(regions: &[SvgRegion], x: f32, y: f32) -> Option<NodeId> {
    regions.iter().rev().find(|r| r.contains(x, y)).map(|r| r.node)
}

/// What an element inherits for hit testing.
#[derive(Clone, Copy)]
struct HitPaint {
    fill: bool,
    stroke: bool,
    width: f32,
    evenodd: bool,
    hidden: bool,
    events: lhtml_css::properties::PointerEvents,
}

type Matrix = [f32; 6];

fn concat(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

const MAX_REGIONS: usize = 4096;
const MAX_REGION_POINTS: usize = 1 << 18;
const MAX_REGION_VISITS: usize = 1 << 15;

/// The painted regions of an inline SVG in paint order, with the paint and
/// `pointer-events` the session's states give each element.
fn svg_regions(
    doc: &Document,
    root: NodeId,
    styles: &StyleMap,
    [width, height]: [f32; 2],
    sheet: &SvgRules<'_>,
    transforms: &SvgTransforms<'_>,
) -> Vec<SvgRegion> {
    use lhtml_css::properties::{PointerEvents, Visibility};
    // an element's own value: its `style` beats the sheets, which beat the attribute
    let written = |node: NodeId, key: &str| -> Option<String> {
        doc.attr(node, "style")
            .and_then(|style| {
                style
                    .split(';')
                    .rev()
                    .filter_map(|d| d.split_once(':'))
                    .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
                    .map(|(_, v)| v.trim())
            })
            .or_else(|| sheet.value(node, key))
            .or_else(|| doc.attr(node, key))
            .map(|v| v.trim().trim_end_matches("!important").trim().to_owned())
    };
    let own = |node: NodeId, key: &str| written(node, key).map(|v| v.to_ascii_lowercase());
    let merge = |node: NodeId, p: HitPaint| -> HitPaint {
        let mut p = p;
        if let Some(v) = own(node, "fill") {
            p.fill = v != "none";
        }
        if let Some(v) = own(node, "stroke") {
            p.stroke = v != "none";
        }
        if let Some(w) = own(node, "stroke-width").and_then(|v| v.trim_end_matches("px").parse::<f32>().ok()) {
            p.width = w.max(0.);
        }
        if let Some(v) = own(node, "fill-rule") {
            p.evenodd = v == "evenodd";
        }
        match own(node, "visibility").as_deref() {
            Some("hidden" | "collapse") => p.hidden = true,
            Some("visible") => p.hidden = false,
            _ => {}
        }
        if styles.get(node).is_some_and(|s| s.visibility != Visibility::Visible) {
            p.hidden = true;
        }
        if let Some(v) = own(node, "pointer-events") {
            p.events = match v.as_str() {
                "none" => PointerEvents::None,
                "visible" => PointerEvents::Visible,
                "visiblepainted" => PointerEvents::VisiblePainted,
                "visiblefill" => PointerEvents::VisibleFill,
                "visiblestroke" => PointerEvents::VisibleStroke,
                "painted" => PointerEvents::Painted,
                "fill" => PointerEvents::Fill,
                "stroke" => PointerEvents::Stroke,
                "all" => PointerEvents::All,
                _ => p.events,
            };
        } else if let Some(s) = styles.get(node)
            && s.pointer_events != PointerEvents::Auto
        {
            p.events = s.pointer_events;
        }
        p
    };
    let transform = |node: NodeId| {
        transforms
            .matrix(node)
            .map_or([1., 0., 0., 1., 0., 0.], |m| m.map(|v| v as f32))
    };
    let (base, size) = view_map(doc, root, [width, height]);
    let start = HitPaint {
        fill: true,
        stroke: false,
        width: 1.,
        evenodd: false,
        hidden: false,
        events: PointerEvents::Auto,
    };
    type Merge<'a> = dyn Fn(NodeId, HitPaint) -> HitPaint + 'a;
    type Transform<'a> = dyn Fn(NodeId) -> Matrix + 'a;
    type Own<'a> = dyn Fn(NodeId, &str) -> Option<String> + 'a;
    type Target<'a> = dyn Fn(NodeId) -> Option<NodeId> + 'a;
    struct Walk<'a> {
        merge: &'a Merge<'a>,
        own: &'a Own<'a>,
        transform: &'a Transform<'a>,
        doc: &'a Document,
        root: NodeId,
        styles: &'a StyleMap,
        size: [f32; 2],
        clip: Option<[f32; 4]>,
        clip_paths: Vec<ClipShapes>,
        out: Vec<SvgRegion>,
        points: usize,
        /// Elements walked: groups of `use`s that name each other would multiply.
        visits: usize,
        target: &'a Target<'a>,
        /// The `clipPath` element that an element names.
        clipper: &'a Target<'a>,
    }
    /// Goes inside an element's `clip-path`, with the shapes the SVG renderer knows in one: how
    /// many were around it.
    fn enter_clip(w: &mut Walk<'_>, node: NodeId, ts: Matrix) -> usize {
        let around = w.clip_paths.len();
        if let Some(clipper) = (w.clipper)(node) {
            let ts = concat(ts, (w.transform)(clipper));
            let mut shapes = Vec::new();
            for child in w.doc.children(clipper) {
                w.visits += 1;
                let Some(e) = w.doc.element(child).filter(|e| {
                    e.name.ns == lhtml_dom::Namespace::Svg && matches!(e.name.local.as_str(), "rect" | "path")
                }) else {
                    continue;
                };
                if w.visits > MAX_REGION_VISITS || w.points > MAX_REGION_POINTS {
                    break;
                }
                if let Some(outline) = lhtml_image::svg::outline(e, w.size) {
                    w.points += outline.iter().map(|(p, _)| p.len()).sum::<usize>();
                    shapes.push(mapped(outline, concat(ts, (w.transform)(child))));
                }
            }
            w.clip_paths.push(shapes.into());
        }
        around
    }
    fn mapped(subpaths: Vec<lhtml_image::svg::Subpath>, ts: Matrix) -> Vec<lhtml_image::svg::Subpath> {
        let map = |[x, y]: [f32; 2]| [ts[0] * x + ts[2] * y + ts[4], ts[1] * x + ts[3] * y + ts[5]];
        subpaths
            .into_iter()
            .filter(|(p, _)| !p.is_empty())
            .map(|(p, closed)| (p.into_iter().map(map).collect(), closed))
            .collect()
    }
    /// What of an element takes the pointer: its fill area, its stroke.
    fn takes(p: HitPaint) -> (bool, bool) {
        let visible = !p.hidden;
        match p.events {
            PointerEvents::None => (false, false),
            PointerEvents::Auto | PointerEvents::VisiblePainted => (visible && p.fill, visible && p.stroke),
            PointerEvents::VisibleFill => (visible, false),
            PointerEvents::VisibleStroke => (false, visible),
            PointerEvents::Visible => (visible, visible),
            PointerEvents::Painted => (p.fill, p.stroke),
            PointerEvents::Fill => (true, false),
            PointerEvents::Stroke => (false, true),
            PointerEvents::All => (true, true),
        }
    }
    fn add(w: &mut Walk<'_>, node: NodeId, shape: NodeId, ts: Matrix, p: HitPaint) {
        let (fill, stroke) = takes(p);
        if !fill && !stroke || w.out.len() >= MAX_REGIONS {
            return;
        }
        let Some(subpaths) = w.doc.element(shape).and_then(|e| lhtml_image::svg::outline(e, w.size)) else {
            return;
        };
        push(w, node, subpaths, ts, p, (fill, stroke));
    }
    /// A `text` element's runs, each a box named by its `text` or `tspan` (or the
    /// `use` instance); a run takes the pointer over its whole box when its fill or
    /// stroke does.
    fn add_text(w: &mut Walk<'_>, owner: Option<NodeId>, text: NodeId, ts: Matrix, p: HitPaint) {
        let (fill, stroke) = takes(p);
        if !fill && !stroke {
            return;
        }
        let mut inherited: Vec<NodeId> = w.doc.ancestors(text).take_while(|&n| n != w.root).collect();
        inherited.push(w.root);
        inherited.reverse();
        for (node, [l, t, r, b]) in lhtml_image::svg::text_boxes(w.doc, &inherited, text, w.size) {
            if w.out.len() >= MAX_REGIONS {
                return;
            }
            let rect = vec![(vec![[l, t], [r, t], [r, b], [l, b]], true)];
            push(w, owner.unwrap_or(node), rect, ts, p, (true, false));
        }
    }
    fn push(
        w: &mut Walk<'_>,
        node: NodeId,
        subpaths: Vec<lhtml_image::svg::Subpath>,
        ts: Matrix,
        p: HitPaint,
        (fill, stroke): (bool, bool),
    ) {
        w.points += subpaths.iter().map(|(p, _)| p.len()).sum::<usize>();
        if w.points > MAX_REGION_POINTS {
            return;
        }
        let subpaths = mapped(subpaths, ts);
        let scale = (ts[0] * ts[3] - ts[1] * ts[2]).abs().sqrt();
        w.out.push(SvgRegion {
            node,
            subpaths,
            fill,
            evenodd: p.evenodd,
            stroke: if stroke { (p.width * scale / 2.).max(0.5) } else { 0. },
            clip: w.clip,
            clip_paths: w.clip_paths.clone(),
        });
    }
    fn walk(w: &mut Walk<'_>, parent: NodeId, ts: Matrix, p: HitPaint, owner: Option<NodeId>, depth: usize) {
        if depth > 32 {
            return;
        }
        for node in w.doc.children(parent) {
            w.visits += 1;
            if w.visits > MAX_REGION_VISITS {
                return;
            }
            let Some(e) = w.doc.element(node).filter(|e| e.name.ns == lhtml_dom::Namespace::Svg) else {
                continue;
            };
            if w.styles
                .get(node)
                .is_some_and(|s| s.display == lhtml_css::properties::Display::None)
            {
                continue;
            }
            let tag = e.name.local.as_str();
            let q = (w.merge)(node, p);
            let t = concat(ts, (w.transform)(node));
            match tag {
                "g" => {
                    let around = enter_clip(w, node, t);
                    walk(w, node, t, q, owner, depth + 1);
                    w.clip_paths.truncate(around);
                }
                "text" => {
                    let around = enter_clip(w, node, t);
                    add_text(w, owner, node, t, q);
                    w.clip_paths.truncate(around);
                }
                "svg" => {
                    // a nested svg: its own viewport at x/y, clipped unless overflow shows
                    let [x, y, width, height] = nested_viewport(w.doc, node, w.size);
                    if width <= 0. || height <= 0. {
                        continue;
                    }
                    let at = concat(t, [1., 0., 0., 1., x, y]);
                    let (map, size) = view_map(w.doc, node, [width, height]);
                    let saved = (w.size, w.clip);
                    let shows = matches!((w.own)(node, "overflow").as_deref(), Some("visible" | "auto"));
                    if !shows {
                        let corners = [[0., 0.], [width, 0.], [width, height], [0., height]]
                            .map(|[a, b]| [at[0] * a + at[2] * b + at[4], at[1] * a + at[3] * b + at[5]]);
                        let (mut l, mut tp, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                        for [cx, cy] in corners {
                            (l, tp, r, b) = (l.min(cx), tp.min(cy), r.max(cx), b.max(cy));
                        }
                        w.clip = Some(match w.clip {
                            Some([l0, t0, r0, b0]) => [l.max(l0), tp.max(t0), r.min(r0), b.min(b0)],
                            None => [l, tp, r, b],
                        });
                    }
                    w.size = [width, height];
                    let around = enter_clip(w, node, at);
                    w.size = size;
                    walk(w, node, concat(at, map), q, owner, depth + 1);
                    (w.size, w.clip) = saved;
                    w.clip_paths.truncate(around);
                }
                "use" => {
                    let Some(target) = (w.target)(node) else {
                        continue;
                    };
                    let num = |k| {
                        w.doc
                            .attr(node, k)
                            .and_then(|v| v.trim().parse::<f32>().ok())
                            .unwrap_or(0.)
                    };
                    let t = concat(t, [1., 0., 0., 1., num("x"), num("y")]);
                    let instance = owner.unwrap_or(node);
                    let r = (w.merge)(target, q);
                    let rt = concat(t, (w.transform)(target));
                    let around = enter_clip(w, node, t);
                    enter_clip(w, target, rt);
                    match w.doc.element(target).map(|e| e.name.local.as_str()) {
                        Some("g") => walk(w, target, rt, r, Some(instance), depth + 1),
                        Some("rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path") => {
                            add(w, instance, target, rt, r)
                        }
                        _ => {}
                    }
                    w.clip_paths.truncate(around);
                }
                "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path" => {
                    let around = enter_clip(w, node, t);
                    add(w, owner.unwrap_or(node), node, t, q);
                    w.clip_paths.truncate(around);
                }
                _ => {}
            }
        }
    }
    let mut w = Walk {
        merge: &merge,
        own: &own,
        transform: &transform,
        doc,
        root,
        styles,
        size,
        clip: None,
        clip_paths: Vec::new(),
        out: Vec::new(),
        points: 0,
        visits: 0,
        target: &|node| transforms.use_target(node),
        clipper: &|node| {
            let value = written(node, "clip-path")?;
            let clipper = transforms.by_id(value.strip_prefix("url(#")?.strip_suffix(')')?)?;
            // the picture knows only those in `defs`
            let is = |node, tag| {
                doc.element(node)
                    .is_some_and(|e| e.name.ns == lhtml_dom::Namespace::Svg && e.name.local == tag)
            };
            (is(clipper, "clipPath") && is(doc.parent(clipper)?, "defs")).then_some(clipper)
        },
    };
    let p = merge(root, start);
    walk(&mut w, root, base, p, None, 0);
    w.out
}

/// A nested `svg` element's viewport (x, y, width, height) in the user space around it,
/// whose viewport is `[vw, vh]`.
pub(crate) fn nested_viewport(doc: &Document, svg: NodeId, [vw, vh]: [f32; 2]) -> [f32; 4] {
    let len = |k: &str, basis: f32, default: f32| {
        doc.attr(svg, k)
            .and_then(|v| {
                let v = v.trim();
                match v.strip_suffix('%') {
                    Some(n) => n.trim().parse::<f32>().ok().map(|n| n * basis / 100.),
                    None => v.trim_end_matches("px").parse::<f32>().ok(),
                }
            })
            .filter(|n| n.is_finite())
            .unwrap_or(default)
    };
    [
        len("x", vw, 0.),
        len("y", vh, 0.),
        len("width", vw, vw),
        len("height", vh, vh),
    ]
}

/// The mapping of an `svg` element's viewBox into its viewport of `[width, height]`
/// pixels by its preserveAspectRatio (default xMidYMid meet), and the user size
/// percentages then resolve against; without a usable viewBox, the identity.
pub(crate) fn view_map(doc: &Document, svg: NodeId, [width, height]: [f32; 2]) -> (Matrix, [f32; 2]) {
    let view = doc.attr(svg, "viewBox").and_then(|v| {
        let n: Vec<f32> = v
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse().ok())
            .collect();
        (n.len() == 4 && n[2] > 0. && n[3] > 0.).then(|| [n[0], n[1], n[2], n[3]])
    });
    let Some([vx, vy, vw, vh]) = view else {
        return ([1., 0., 0., 1., 0., 0.], [width, height]);
    };
    let (mut sx, mut sy) = (width / vw, height / vh);
    let aspect = doc.attr(svg, "preserveAspectRatio").unwrap_or("xMidYMid");
    let mut parts = aspect.split_whitespace();
    let align = parts.next().unwrap_or("xMidYMid");
    let (mut dx, mut dy) = (0., 0.);
    if align != "none" {
        let s = if parts.next() == Some("slice") {
            sx.max(sy)
        } else {
            sx.min(sy)
        };
        let offset = |a: &str, extra: f32| match a {
            "Min" => 0.,
            "Max" => extra,
            _ => extra / 2.,
        };
        let (ax, ay) = align
            .strip_prefix('x')
            .and_then(|a| a.split_once('Y'))
            .unwrap_or(("Mid", "Mid"));
        (dx, dy) = (offset(ax, width - vw * s), offset(ay, height - vh * s));
        (sx, sy) = (s, s);
    }
    ([sx, 0., 0., sy, dx - vx * sx, dy - vy * sy], [vw, vh])
}

/// One rule of an inline SVG's `<style>`: its selectors and its declarations,
/// values kept as written. Order is source order.
pub(crate) struct SvgStyleRule {
    selectors: Vec<lhtml_css::selectors::Selector>,
    declarations: Vec<(String, String)>,
}

const MAX_SVG_STYLE_RULES: usize = 256;
/// Matches of a rule with an element that are kept for one inline SVG; the elements after them
/// are drawn without the rules.
const MAX_SVG_RULE_MATCHES: usize = 1 << 18;

/// The style rules that match the elements of one inline SVG, each element's from the weakest to
/// the strongest: by specificity, then by their order.
#[derive(Default)]
pub(crate) struct SvgRules<'a>(HashMap<NodeId, Vec<(lhtml_css::selectors::Specificity, &'a SvgStyleRule)>>);

impl<'a> SvgRules<'a> {
    /// The winning `<style>` value of `key` for `node`.
    pub(crate) fn value(&self, node: NodeId, key: &str) -> Option<&'a str> {
        self.0.get(&node)?.iter().rev().find_map(|(_, rule)| {
            let own = rule.declarations.iter().rev().find(|(k, _)| k == key);
            own.map(|(_, value)| value.as_str())
        })
    }
}

/// Whether anything in an inline SVG is painted with `currentColor`: it names the word, or has a
/// `text-shadow`, which takes that colour when it names none.
fn names_current_color(doc: &Document, root: NodeId, sheet: &SvgRules<'_>) -> bool {
    let has = |value: &str, word: &str| {
        let mut parts = value.as_bytes().windows(word.len());
        parts.any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
    };
    let names = |value: &str| has(value, "currentcolor");
    let mut rules = sheet.0.values().flatten().flat_map(|(_, rule)| &rule.declarations);
    rules.any(|(key, value)| key == "text-shadow" || names(value))
        || std::iter::once(root).chain(doc.descendants(root)).any(|node| {
            ["fill", "stroke", "stop-color", "style"]
                .iter()
                .any(|key| doc.attr(node, key).is_some_and(names))
                || doc.attr(node, "text-shadow").is_some()
                || doc.attr(node, "style").is_some_and(|v| has(v, "text-shadow"))
        })
}

/// The plain style rules of a page's `<style>` elements (see [`page_style_rules`]), sorted once
/// for all its inline SVGs. Matching reads the session's hover, active and focus when given (a
/// projection at discovery has none, so interaction rules do not apply there).
struct SvgSheet<'a> {
    rules: &'a [SvgStyleRule],
    index: lhtml_css::selectors::SelectorIndex<'a>,
    cx: lhtml_css::selectors::MatchingContext,
}

impl<'a> SvgSheet<'a> {
    fn new(rules: &'a [SvgStyleRule], states: Option<&lhtml_css::ElementStates>) -> Self {
        let selectors: Vec<_> = rules.iter().map(|r| &r.selectors[..]).collect();
        SvgSheet {
            rules,
            index: lhtml_css::selectors::SelectorIndex::new(&selectors, false),
            cx: lhtml_css::selectors::MatchingContext {
                states: states.cloned().unwrap_or_default(),
                ..Default::default()
            },
        }
    }

    /// The rules for each element of the SVG `root`.
    fn rules_for(&mut self, doc: &Document, root: NodeId) -> SvgRules<'a> {
        let mut rules = SvgRules::default();
        let mut found = Vec::new();
        let mut kept = 0;
        for node in std::iter::once(root)
            .chain(doc.descendants(root))
            .filter(|&n| doc.is_element(n))
            .take(MAX_REGION_VISITS)
        {
            if kept >= MAX_SVG_RULE_MATCHES {
                break;
            }
            let element = lhtml_css::selectors::DomElement {
                doc,
                node,
                states: None,
            };
            self.index.candidates(element, &mut found);
            let mut own: Vec<(_, &SvgStyleRule)> = Vec::new();
            for one in found.chunk_by(|a, b| a.0 == b.0) {
                let rule = &self.rules[one[0].0];
                let matching = one
                    .iter()
                    .map(|&(_, place)| &rule.selectors[place])
                    .filter(|s| lhtml_css::selectors::matches(s, element, &self.cx));
                if let Some(specificity) = matching.map(|s| s.specificity).max() {
                    own.push((specificity, rule));
                }
                if own.len() >= MAX_SVG_STYLE_RULES {
                    break;
                }
            }
            if !own.is_empty() {
                // a stable sort: of equal ones the later rule stays the stronger
                own.sort_by_key(|(specificity, _)| *specificity);
                kept += own.len();
                rules.0.insert(node, own);
            }
        }
        rules
    }
}

/// Collect the plain style rules that can reach an inline SVG: those of every `<style>`
/// element of the document, HTML or SVG, in document order (a page's sheet styles
/// SVG content as much as the SVG's own). At-rules (and their blocks) are skipped; a
/// selector list that does not parse drops its rule, as in CSS.
fn page_style_rules(doc: &Document) -> Vec<SvgStyleRule> {
    const MAX_CSS: usize = 256 * 1024;
    let mut css = String::new();
    let Some(top) = doc.document_element() else {
        return Vec::new();
    };
    for node in std::iter::once(top).chain(doc.descendants(top)) {
        if doc.element(node).is_some_and(|e| {
            matches!(e.name.ns, lhtml_dom::Namespace::Svg | lhtml_dom::Namespace::Html) && e.name.local == "style"
        }) {
            let text = match doc.sheet_text(node) {
                Some(sheet) => sheet.css.to_string(),
                None => doc.text_content(node),
            };
            if css.len() + text.len() > MAX_CSS {
                break;
            }
            css.push_str(&text);
            css.push('\n');
        }
    }
    // Strip comments.
    let mut text = String::with_capacity(css.len());
    let mut rest = css.as_str();
    while let Some(start) = rest.find("/*") {
        text.push_str(&rest[..start]);
        rest = rest[start + 2..]
            .find("*/")
            .map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    text.push_str(rest);
    let mut rules = Vec::new();
    let mut rest = text.as_str();
    while let Some(open) = rest.find('{') {
        let prelude = rest[..open].trim();
        // Find the matching close, so nested at-rule blocks are skipped whole.
        let mut depth = 0usize;
        let mut close = None;
        for (i, ch) in rest[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(open + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let close = close.unwrap_or(rest.len());
        let body = rest.get(open + 1..close).unwrap_or("");
        rest = rest.get(close + 1..).unwrap_or("");
        if prelude.starts_with('@') || body.contains('{') {
            continue;
        }
        let Ok(selectors) =
            lhtml_css::selectors::parse_selector_list(&lhtml_css::syntax::parse_component_values(prelude))
        else {
            continue;
        };
        let declarations = body
            .split(';')
            .filter_map(|d| d.split_once(':'))
            .flat_map(|(k, v)| {
                let v = v.trim();
                let v = v.strip_suffix("!important").map_or(v, str::trim_end);
                let k = k.trim().to_ascii_lowercase();
                if k == "font" {
                    font_longhands(v)
                } else {
                    vec![(k, v.to_string())]
                }
            })
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            .collect();
        rules.push(SvgStyleRule {
            selectors,
            declarations,
        });
    }
    rules
}

fn over_budget() -> String {
    format!("the page's resources exceed {} MiB", MAX_LOAD_BYTES / (1024 * 1024))
}

/// Only request untyped embedded resources with a static image hint.
/// The sniffed response must still match before it replaces fallback.
fn image_reference_format(value: &str) -> Option<ImageFormat> {
    if value.len() > MAX_URL_BYTES {
        return None;
    }
    let value = value.trim();
    if value.get(..5).is_some_and(|s| s.eq_ignore_ascii_case("data:")) {
        let (media, _) = value[5..].split_once(',')?;
        return ImageFormat::from_media_type(media);
    }
    let path = value.split(['?', '#']).next()?;
    let (_, extension) = path.rsplit_once('.')?;
    ImageFormat::from_media_type(resource::media_type_for_extension(extension)?)
}

/// Reserve before policy, deduplication or insertion, including denied requests.
/// At peak an image has the URL in the distinct set, cache key and value, resource
/// key and value, and the node's ImageInfo. Allow four more for a request
/// snapshot, layout box, fragment and display list. The same allowance covers
/// pending indexes, diagnostics and sheet bases. Count an initiator in the
/// shared request and one in a snapshot. CSS bindings share the initiator
/// with their sheet. Never refund on refusal or completion.
fn request_bytes(url: &Url, initiator: &Url) -> u64 {
    10 * url.as_str().len() as u64 + 2 * initiator.as_str().len() as u64
}

/// The synchronous caller's resolver makes its own policy decision inside fetch.
pub(super) struct ResolverPolicy;
impl ResourcePolicy for ResolverPolicy {
    fn decide(&self, _: &ResourceRequest) -> Decision {
        Decision::Allow
    }
}

pub enum Step {
    /// Outstanding requests, including any still in flight. Supply each exactly once.
    ///
    /// Fetch one request at a time, or keep a byte bound on what is in flight, and check
    /// [`Loading::is_pending`] before each fetch. A snapshot can name every outstanding image
    /// at once. The claim that a load reads at most the budget and the one reply that crossed
    /// it covers such a host and [`Engine::load`] only.
    More(Vec<ResourceRequest>),
    Done(Box<DocumentSession>),
    /// The caller already took the completed session.
    Finished,
}

#[derive(Clone)]
struct SheetSlot {
    shadow_host: Option<NodeId>,
    encoding: SheetEncoding,
    path: Vec<usize>,
    ancestors: Vec<Arc<Url>>,
    /// Every media query list on the way to the sheet (the element's or processing
    /// instruction's, then each `@import`'s): all must match.
    media: Vec<Arc<[ComponentValue]>>,
}

// Read only the two scalar fields needed for ex-height. Unsupported containers,
// old OS/2 tables and malformed offsets leave the renderer's own metrics intact.
fn sfnt_x_height(bytes: &[u8]) -> Option<f32> {
    fn word(data: &[u8], offset: usize) -> Option<u16> {
        Some(u16::from_be_bytes(data.get(offset..offset + 2)?.try_into().ok()?))
    }
    if !matches!(bytes.get(..4)?, b"OTTO" | b"\0\x01\0\0") {
        return None;
    }
    let count = usize::from(word(bytes, 4)?);
    let records = bytes.get(12..12 + count * 16)?;
    let table = |tag: &[u8]| {
        let entry = records.as_chunks::<16>().0.iter().find(|entry| &entry[..4] == tag)?;
        let offset = u32::from_be_bytes(entry[8..12].try_into().ok()?) as usize;
        let len = u32::from_be_bytes(entry[12..].try_into().ok()?) as usize;
        bytes.get(offset..)?.get(..len)
    };
    let em = word(table(b"head")?, 18)?;
    let os2 = table(b"OS/2")?;
    let height = word(os2, 86)? as i16;
    (word(os2, 0)? >= 2 && (16..=16384).contains(&em) && height > 0).then(|| f32::from(height) / f32::from(em))
}

/// One `@font-face` rule being loaded: its sources and which one is being tried.
struct FaceLoad {
    order: usize,
    rule: Arc<lhtml_css::properties::FontFaceRule>,
    source: usize,
    base: Arc<Url>,
    initiator: Arc<Url>,
}

enum Target {
    FontHeight(String),
    WebFont(FaceLoad),
    Sheet(SheetSlot),
    Image(NodeId, Option<ImageFormat>, f32),
    /// This binding is filled at discovery and never kept as a pending target.
    StyleImage(Arc<std::sync::OnceLock<usize>>),
    /// A frame's document.
    Frame(NodeId),
}

#[derive(Clone, Debug)]
pub(crate) enum Asset {
    /// A successful fetch that cannot be used as a stylesheet.
    IgnoredSheet,
    Document(Arc<DocumentInput>),
    /// A font file's bytes, as fetched.
    Font(Arc<Vec<u8>>),
    /// With its text when it names images: a parsed sheet holds their positions in one load.
    Sheet(Arc<StyleSheet>, SheetEncoding, Option<Arc<str>>),
    Image(ImageInfo),
}

/// What a finished load leaves with its session for an update: the sheets, the images' sizes and the failures, each
/// with the bytes it cost. The images' own bytes are in the session.
pub(crate) type Loaded = HashMap<ResourceRequest, (Result<Asset, String>, u64)>;

/// What a new load of a session's changed document takes over.
#[derive(Default)]
pub(crate) struct Kept {
    assets: Loaded,
    images: HashMap<String, Resource>,
}

impl Kept {
    pub(crate) fn take(session: &mut DocumentSession) -> Self {
        Self {
            assets: std::mem::take(&mut session.loaded),
            images: std::mem::take(&mut session.image_resources),
        }
    }
}

pub struct Loading<'p> {
    /// What an earlier load of this session fetched and this one has not asked for yet.
    kept: Kept,
    /// The bytes each reply in `cache` cost.
    costs: HashMap<ResourceRequest, u64>,
    session: Option<DocumentSession>,
    policy: &'p (dyn ResourcePolicy + Sync),
    /// Outstanding requests in the order they were discovered, by sequence number.
    pending: BTreeMap<u64, Arc<ResourceRequest>>,
    /// Each outstanding request's sequence number and what its reply goes to.
    targets: HashMap<Arc<ResourceRequest>, (u64, Vec<Target>)>,
    /// The sequence numbers of the outstanding requests for each URL ([`Loading::supply`]).
    pending_by_url: HashMap<Url, Vec<u64>>,
    /// How many outstanding requests are for style sheets ([`Loading::styles_ready`]).
    pending_styles: usize,
    requested_heights: bool,
    next_request: u64,
    /// A host supplies a policy at discovery. In a synchronous load only
    /// the resolver can authorize a fetch, including a data URL.
    host_policy: bool,
    cache: HashMap<ResourceRequest, Result<Asset, String>>,
    sheets: BTreeMap<Vec<usize>, SheetEntry>,
    sheet_count: usize,
    inline_svgs: Vec<NodeId>,
    image_urls: HashSet<Url>,
    /// Count even refused URLs. Bind only after approval.
    style_image_urls: HashMap<Url, Option<(usize, Arc<Url>)>>,
    /// Bind only the approved request's reply. A different initiator may
    /// have its own request for the same URL with a different policy result.
    style_replies: HashMap<u64, usize>,
    /// The sheets whose image references were discovered, by their address (each is held by
    /// `cache` or `sheets` for the load's life, so an address is never reused).
    sheets_with_images: HashSet<usize>,
    /// Bytes left for reply payloads and URL metadata.
    budget: u64,
    /// Stop expanding references after the first reservation that cannot fit.
    /// Already approved requests may still use the remaining reply bytes.
    urls_full: bool,
    /// The most bytes one reply may bring ([`resource::MAX_FILE_BYTES`]).
    max_resource: u64,
    dirty: bool,
    /// The documents around this one, then this one, their fragments left out.
    path: Vec<Url>,
    /// How many more frame documents and nodes the page may load.
    frames_left: usize,
    nodes_left: usize,
    /// Frame documents that arrived and whose loads have not begun.
    frame_inputs: Vec<(NodeId, Arc<DocumentInput>)>,
    /// The frame documents being loaded.
    frames: Vec<(NodeId, Loading<'p>)>,
}

impl<'p> Loading<'p> {
    pub(super) fn new(
        session: DocumentSession,
        policy: &'p (dyn ResourcePolicy + Sync),
        document_bytes: u64,
        decode_data: bool,
        nest: Nest,
        kept: Kept,
    ) -> Self {
        let mut path = nest.ancestors;
        path.push(without_fragment(session.document.url()));
        let nodes_left = nest.nodes.saturating_sub(session.document.len());
        let mut load = Self {
            style_image_urls: HashMap::new(),
            kept,
            costs: HashMap::new(),
            session: Some(session),
            policy,
            pending: BTreeMap::new(),
            targets: HashMap::new(),
            pending_by_url: HashMap::new(),
            pending_styles: 0,
            requested_heights: false,
            next_request: 0,
            host_policy: decode_data,
            cache: HashMap::new(),
            sheets: BTreeMap::new(),
            sheet_count: 0,
            inline_svgs: Vec::new(),
            image_urls: HashSet::new(),
            style_replies: HashMap::new(),
            sheets_with_images: HashSet::new(),
            budget: nest.budget.saturating_sub(document_bytes),
            urls_full: false,
            max_resource: resource::MAX_FILE_BYTES,
            dirty: true,
            path,
            frames_left: nest.frames,
            nodes_left,
            frame_inputs: Vec::new(),
            frames: Vec::new(),
        };
        let doc = &load.session.as_ref().unwrap().document;
        let document_encoding = encoding_label(&load.session.as_ref().unwrap().rendered.diagnostics.encoding)
            .unwrap_or(encoding_rs::UTF_8)
            .output_encoding();
        let base = doc.base_url().clone();
        let initiator = Arc::new(doc.url().clone());
        let nodes: Vec<_> = doc.shadow_including_descendants(NodeId::DOCUMENT).collect();
        let mut preferred = None;
        let mut prolog = doc.content_type() != "text/html";
        for (index, node) in nodes.into_iter().enumerate() {
            let doc = &load.session.as_ref().unwrap().document;
            if let Some(css) = doc.attr(node, "style") {
                use lhtml_css::properties::PropertyDeclaration;
                let block = lhtml_css::stylesheet::parse_style_attribute(css, doc.quirks_mode());
                for (decl, _) in block.declarations {
                    let image = match decl {
                        PropertyDeclaration::BackgroundImage((image, _))
                        | PropertyDeclaration::ListStyleImage((image, _))
                        | PropertyDeclaration::Content(Some(lhtml_css::properties::Content::Image((image, _)))) => {
                            image
                        }
                        _ => continue,
                    };
                    for url in image.urls() {
                        if load.session.as_ref().unwrap().inline_images.len() < MAX_IMAGES
                            && !load.session.as_ref().unwrap().inline_images.contains_key(url)
                        {
                            let slot = Arc::new(std::sync::OnceLock::new());
                            load.discover(&base, url, Target::StyleImage(slot.clone()), &initiator);
                            if let Some(&index) = slot.get() {
                                Arc::make_mut(&mut load.session.as_mut().unwrap().inline_images)
                                    .insert(url.clone(), index);
                            }
                        }
                    }
                }
            }
            let doc = &load.session.as_ref().unwrap().document;
            let slot = || SheetSlot {
                shadow_host: doc.shadow_host(node),
                encoding: document_encoding,
                path: vec![index],
                ancestors: Vec::new(),
                media: doc
                    .sheet_text(node)
                    .map(|sheet| &*sheet.media)
                    .or_else(|| doc.attr(node, "media"))
                    .map(|s| parse_component_values(s).into())
                    .into_iter()
                    .collect(),
            };
            if prolog
                && let lhtml_dom::NodeData::ProcessingInstruction { target, data } = doc.data(node)
                && target == "xml-stylesheet"
            {
                let Some(fields) = lhtml_parse::xml_stylesheet(data) else {
                    continue;
                };
                let Some(href) = fields.get("href") else { continue };
                if href.len() > MAX_URL_BYTES
                    || fields.get("type").is_some_and(|t| {
                        !t.split(';')
                            .next()
                            .unwrap_or_default()
                            .trim()
                            .eq_ignore_ascii_case("text/css")
                    })
                {
                    continue;
                }
                let title = fields.get("title").filter(|t| !t.is_empty());
                match fields.get("alternate").map(String::as_str) {
                    Some("yes") if title.is_some() && title == preferred.as_ref() => {}
                    None | Some("no") => {
                        if let Some(title) = title
                            && preferred.get_or_insert_with(|| title.clone()) != title
                        {
                            continue;
                        }
                    }
                    _ => continue,
                }
                let mut sheet = slot();
                sheet.media = fields
                    .get("media")
                    .map(|s| parse_component_values(s).into())
                    .into_iter()
                    .collect();
                let href = href.clone();
                drop(fields);
                load.discover(&initiator, &href, Target::Sheet(sheet), &initiator);
                continue;
            }
            prolog &= !doc.is_element(node);
            if doc
                .element(node)
                .is_some_and(|e| e.name.ns == lhtml_dom::Namespace::Svg && e.name.local == "svg")
                && doc
                    .parent(node)
                    .and_then(|p| doc.element(p))
                    .is_some_and(|p| p.name.ns == lhtml_dom::Namespace::Html)
            {
                // The engine's text system is available at first paint.
                if load.inline_svgs.len() < MAX_IMAGES {
                    load.inline_svgs.push(node);
                }
            } else if doc.is_html_element(node, "style") || doc.sheet_text(node).is_some() {
                if crate::sheets::sheet_owner(doc, node).is_some() {
                    if load.sheet_count == MAX_STYLE_SHEETS {
                        if load.reserve_urls(base.as_str().len() as u64) {
                            load.missing(base.as_str(), "too many style sheets");
                        }
                        continue;
                    }
                    let slot = slot();
                    let changed = doc.sheet_text(node).cloned();
                    let base = changed.as_ref().map_or(&base, |sheet| &sheet.base_url);
                    // A changed linked sheet asks for its imports as the sheet that was fetched did.
                    let initiator = match doc.is_html_element(node, "link") {
                        true => Arc::new(base.clone()),
                        false => initiator.clone(),
                    };
                    // Inline sheet base plus the two possible import diagnostics.
                    if !load.reserve_urls(3 * base.as_str().len() as u64) {
                        continue;
                    }
                    let doc = &load.session.as_ref().unwrap().document;
                    let css = changed
                        .as_ref()
                        .map_or_else(|| doc.text_content(node).into(), |sheet| sheet.css.clone());
                    let sheet = StyleSheet::parse_with_url_budget(
                        &css,
                        Origin::Author,
                        Some(base.clone()),
                        doc.quirks_mode(),
                        &mut load.budget,
                    );
                    load.sheet_count += 1;
                    load.add_sheet(slot, Arc::new(sheet), &initiator);
                }
            } else {
                let (reference, target) = if doc.is_html_element(node, "link") {
                    let Some(SheetOwner::Link(href)) = crate::sheets::sheet_owner(doc, node) else {
                        continue;
                    };
                    let mut sheet = slot();
                    if let Some(label) = doc.attr(node, "charset").and_then(encoding_label) {
                        sheet.encoding = label;
                    }
                    (Some(href), Target::Sheet(sheet))
                } else if doc.is_html_element(node, "img") {
                    // A single density candidate needs no viewport selection.
                    let candidate = doc.attr(node, "srcset").filter(|v| !v.contains(',')).and_then(|v| {
                        let mut parts = v.split_ascii_whitespace();
                        let url = parts.next()?;
                        let density = parts.next()?.strip_suffix('x')?.parse::<f32>().ok()?;
                        (density.is_finite() && density > 0. && parts.next().is_none()).then_some((url, density))
                    });
                    let src = doc.attr(node, "src").filter(|s| !s.trim().is_empty());
                    match candidate {
                        Some((url, d)) if src.is_none() || d == 1. => (Some(url), Target::Image(node, None, d)),
                        _ => (src, Target::Image(node, None, 1.)),
                    }
                } else if doc.is_html_element(node, "input")
                    && doc
                        .attr(node, "type")
                        .is_some_and(|ty| ty.eq_ignore_ascii_case("image"))
                {
                    let src = doc.attr(node, "src").filter(|s| !s.trim().is_empty());
                    (src, Target::Image(node, None, 1.))
                } else if doc.is_html_element(node, "frame") {
                    // a frame without an address, or about:blank's, stays empty
                    let src = doc.attr(node, "src").map(str::trim).filter(|s| {
                        !s.is_empty() && !s.get(..6).is_some_and(|scheme| scheme.eq_ignore_ascii_case("about:"))
                    });
                    (src, Target::Frame(node))
                } else if doc.is_html_element(node, "video") {
                    let poster = doc.attr(node, "poster").filter(|s| !s.trim().is_empty());
                    (poster, Target::Image(node, poster.and_then(image_reference_format), 1.))
                } else if doc.is_html_element(node, "object") || doc.is_html_element(node, "embed") {
                    // Static images only. Never navigate a document or instantiate a plug-in.
                    let key = if doc.is_html_element(node, "object") {
                        "data"
                    } else {
                        "src"
                    };
                    let Some(source) = doc.attr(node, key).filter(|s| !s.trim().is_empty()) else {
                        continue;
                    };
                    let format = match doc.attr(node, "type").map(str::trim) {
                        None | Some("") => image_reference_format(source),
                        Some(media) => ImageFormat::from_media_type(media),
                    };
                    let Some(format) = format else { continue };
                    (Some(source), Target::Image(node, Some(format), 1.))
                } else {
                    continue;
                };
                if let Some(reference) = reference {
                    if reference.len() > MAX_URL_BYTES {
                        load.missing("", "resource reference too long");
                        continue;
                    }
                    let reference = reference.to_owned();
                    load.discover(&base, &reference, target, &initiator);
                }
            }
        }
        if load.budget == 0 {
            load.refuse_pending();
        }
        load
    }

    fn reserve_urls(&mut self, bytes: u64) -> bool {
        if self.urls_full || bytes > self.budget {
            self.urls_full = true;
            self.missing("", &over_budget());
            return false;
        }
        self.budget -= bytes;
        true
    }

    fn missing(&mut self, url: &str, reason: &str) {
        missing(&mut self.session.as_mut().unwrap().rendered.diagnostics, url, reason);
    }

    pub fn document(&self) -> Option<&Document> {
        self.session.as_ref().map(|s| &s.document)
    }

    /// Install host data (including the remembered theme) before the first paint.
    pub fn set_element_data(&mut self, node: NodeId, data: crate::elements::ElementData) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        let changed = session.elements.set(&mut session.document, node, data);
        self.dirty |= changed;
        changed
    }

    fn discover(&mut self, base: &Url, reference: &str, target: Target, initiator: &Arc<Url>) {
        // Even a refused or normalized-short address can require copying the base.
        if !self.reserve_urls(base.as_str().len() as u64) {
            return;
        }
        let url = match resource::resolve_reference(base, reference) {
            Ok(url) => url,
            Err(e) => {
                // A local refusal may embed the expanded address in its reason.
                if e.len() > MAX_URL_BYTES {
                    self.missing("", "resolved URL too long");
                } else if self.reserve_urls(reference.len() as u64 + e.len() as u64) {
                    self.missing(reference, &e);
                }
                return;
            }
        };
        if url.as_str().len() > MAX_URL_BYTES {
            self.missing("", "resolved URL too long");
            return;
        }
        if !self.reserve_urls(request_bytes(&url, initiator)) {
            return;
        }
        let destination = match &target {
            Target::FontHeight(_) | Target::WebFont(_) => Destination::Font,
            Target::Sheet(slot) => {
                if slot.ancestors.iter().any(|u| **u == url) {
                    return;
                }
                if self.sheet_count >= MAX_STYLE_SHEETS || slot.path.len() > MAX_IMPORT_DEPTH + 1 {
                    self.missing(url.as_str(), "too many style sheets, or @imports nested too deep");
                    return;
                }
                self.sheet_count += 1;
                Destination::Style
            }
            Target::Image(..) => {
                if self.image_urls.len() >= MAX_IMAGES && !self.image_urls.contains(&url) {
                    self.missing(url.as_str(), "too many images");
                    return;
                }
                self.image_urls.insert(url.clone());
                Destination::Image
            }
            Target::StyleImage(_) => {
                if self.style_image_urls.len() >= MAX_STYLE_IMAGES && !self.style_image_urls.contains_key(&url) {
                    self.missing(url.as_str(), "too many images");
                    return;
                }
                self.style_image_urls.entry(url.clone()).or_default();
                Destination::Image
            }
            Target::Frame(_) => {
                // HTML §4.8.5: a document around the frame is not loaded in it again
                if self.path.contains(&without_fragment(&url)) {
                    return;
                }
                if url.scheme() == "javascript" {
                    self.missing(url.as_str(), "a frame runs no script");
                    return;
                }
                if self.path.len() > MAX_FRAME_DEPTH {
                    self.missing(url.as_str(), &format!("frames nested more than {MAX_FRAME_DEPTH} deep"));
                    return;
                }
                if self.frames_left == 0 {
                    self.missing(url.as_str(), &format!("more than {MAX_FRAMES} frames"));
                    return;
                }
                self.frames_left -= 1;
                Destination::Document
            }
        };
        let request = ResourceRequest {
            url,
            destination,
            initiator: Some(initiator.as_ref().clone()),
        };
        if let Decision::Deny(reason) = self.policy.decide(&request) {
            self.missing(request.url.as_str(), &format!("denied: {reason}"));
            return;
        }
        if let Target::StyleImage(binding) = &target {
            let entry = self.style_image_urls.get_mut(&request.url).unwrap();
            if let Some((index, source)) = entry {
                // A resolver's earlier approval covers only the same initiator.
                // Leave other aliases unbound without scheduling another fetch.
                if self.host_policy || source == initiator {
                    let _ = binding.set(*index);
                }
                return;
            }
            let images = &mut self.session.as_mut().unwrap().backgrounds;
            let index = images.len();
            images.push(None);
            let address = request.url.to_string();
            self.session.as_mut().unwrap().background_urls.push(address);
            *entry = Some((index, initiator.clone()));
            let _ = binding.set(index);
        }
        if let Some(asset) = self.cache.get(&request).cloned() {
            self.apply(&request, target, &asset);
        } else if let Some((seq, targets)) = self.targets.get_mut(&request) {
            match target {
                Target::StyleImage(binding) => {
                    self.style_replies.insert(*seq, *binding.get().unwrap());
                }
                target => targets.push(target),
            }
        } else if self.budget == 0 {
            self.missing(request.url.as_str(), &over_budget());
        } else {
            let seq = self.next_request;
            self.next_request += 1;
            let targets = match target {
                Target::StyleImage(binding) => {
                    self.style_replies.insert(seq, *binding.get().unwrap());
                    Vec::new()
                }
                target => vec![target],
            };
            let request = Arc::new(request);
            self.targets.insert(request.clone(), (seq, targets));
            self.pending_by_url.entry(request.url.clone()).or_default().push(seq);
            self.pending_styles += usize::from(request.destination == Destination::Style);
            self.pending.insert(seq, request.clone());
            // a `data:` URL is its own reply: decoded here, never sent to the host
            if self.host_policy && request.url.scheme() == "data" {
                let reply = resource::decode_data_url_limited(&request.url, self.reply_limit());
                self.supply_request(&request, reply);
            }
        }
    }

    /// Answers `request` with what an earlier load of this session fetched for it, at the cost that had.
    fn supply_kept(&mut self, request: &ResourceRequest) -> bool {
        if !self.targets.contains_key(request) {
            return false;
        }
        let Some((mut asset, cost)) = self.kept.assets.remove(request) else {
            return false;
        };
        if cost > self.budget {
            return false;
        }
        let session = self.session.as_mut().unwrap();
        match &mut asset {
            Ok(Asset::Image(info)) if !session.image_resources.contains_key(&info.url) => {
                let Some(resource) = self.kept.images.remove(&info.url) else {
                    return false;
                };
                session.image_resources.insert(info.url.clone(), resource);
            }
            Ok(Asset::Sheet(sheet, _, Some(text))) => {
                *sheet = Arc::new(StyleSheet::parse_with_url_budget(
                    text,
                    Origin::Author,
                    Some(request.url.clone()),
                    session.document.quirks_mode(),
                    &mut self.budget.clone(),
                ));
            }
            _ => {}
        }
        self.answer(request, asset, cost);
        true
    }

    /// Takes `request` off the outstanding ones: its sequence number and targets, or `None`
    /// when it is not outstanding.
    fn take_pending(&mut self, request: &ResourceRequest) -> Option<Vec<Target>> {
        let (seq, targets) = self.targets.remove(request)?;
        self.pending.remove(&seq);
        self.pending_styles -= usize::from(request.destination == Destination::Style);
        if let Some(seqs) = self.pending_by_url.get_mut(&request.url) {
            seqs.retain(|&s| s != seq);
            if seqs.is_empty() {
                self.pending_by_url.remove(&request.url);
            }
        }
        Some(targets)
    }

    pub(super) fn fetch_pending(&mut self, resolver: &dyn ResourceResolver) {
        for request in self.requests() {
            if self.is_pending(&request) && !self.supply_kept(&request) {
                let reply = resolver.fetch_with_limit(&request, self.reply_limit());
                self.supply_request(&request, reply);
            }
        }
    }

    /// Maximum payload for the next reply. Pass this to `ResourceResolver::fetch_with_limit`
    /// immediately before fetching each pending request in a host-driven load.
    ///
    /// ```
    /// # use lhtml_engine::{Loading, resource::ResourceResolver};
    /// fn fetch_pending(load: &mut Loading<'_>, provider: &dyn ResourceResolver) {
    ///     for request in load.requests() {
    ///         if load.is_pending(&request) {
    ///             let reply = provider.fetch_with_limit(&request, load.reply_limit());
    ///             load.supply_request(&request, reply);
    ///         }
    ///     }
    /// }
    /// ```
    pub fn reply_limit(&self) -> u64 {
        self.budget.min(self.max_resource)
    }

    /// Whether `request` still waits for its reply (false once the budget is spent: the
    /// synchronous load asks its resolver only for these).
    pub fn is_pending(&self, request: &ResourceRequest) -> bool {
        self.targets.contains_key(request) || self.frames.iter().any(|(_, f)| f.is_pending(request))
    }

    /// The budget is spent: every outstanding request is refused, in discovery order.
    fn refuse_pending(&mut self) {
        self.style_replies.clear();
        let refused: Result<Asset, String> = Err(over_budget());
        let requests: Vec<_> = std::mem::take(&mut self.pending).into_values().collect();
        for request in requests {
            let targets = self.take_pending(&request).unwrap_or_default();
            self.cache.insert(request.as_ref().clone(), refused.clone());
            if targets.is_empty() {
                self.missing(request.url.as_str(), &over_budget());
            }
            for target in targets {
                self.apply(&request, target, &refused);
            }
        }
        for (_, frame) in &mut self.frames {
            frame.budget = 0;
            frame.refuse_pending();
        }
    }

    /// Runs `work` on a frame document's load with what is left of the page's budgets.
    fn in_frame<R>(&mut self, index: usize, work: impl FnOnce(&mut Loading<'p>) -> R) -> R {
        let frame = &mut self.frames[index].1;
        frame.budget = self.budget;
        frame.frames_left = self.frames_left;
        frame.nodes_left = self.nodes_left;
        frame.max_resource = self.max_resource;
        let result = work(frame);
        self.budget = frame.budget;
        self.frames_left = frame.frames_left;
        self.nodes_left = frame.nodes_left;
        if self.budget == 0 {
            self.refuse_pending();
        }
        result
    }

    /// Begins the loads of the frame documents that arrived.
    fn begin_frames<T: TextSystem + Send>(&mut self, engine: &Engine<T>) {
        let mut inputs = std::mem::take(&mut self.frame_inputs);
        if inputs.is_empty() {
            return;
        }
        inputs.sort_by_key(|(node, _)| *node);
        let nodes: Vec<_> = inputs.iter().map(|(node, _)| *node).collect();
        let viewports = crate::frames::viewports(self.session.as_mut().unwrap(), &nodes);
        for ((node, input), viewport) in inputs.into_iter().zip(viewports) {
            let url = input.base_url.as_str();
            // each frame parses its document, also one another frame shows
            if input.bytes.len() as u64 > self.budget {
                self.missing(url, &over_budget());
                continue;
            }
            if self.nodes_left == 0 {
                self.missing(url, "the page and its frames have too many nodes");
                continue;
            }
            let nest = Nest {
                ancestors: self.path.clone(),
                budget: self.budget,
                frames: self.frames_left,
                nodes: self.nodes_left,
                margins: crate::frames::margins(&self.session.as_ref().unwrap().document, node),
            };
            match engine.begin_loading(&input, viewport, self.policy, self.host_policy, nest) {
                Ok(frame) => {
                    self.budget = frame.budget;
                    self.frames_left = frame.frames_left;
                    self.nodes_left = frame.nodes_left;
                    self.frames.push((node, frame));
                }
                Err(e) => self.missing(url, &e.to_string()),
            }
        }
        if self.budget == 0 {
            self.refuse_pending();
        }
    }

    /// Takes every frame document's load as far as its replies allow; the finished ones
    /// join the session. True while one still waits.
    fn step_frames<T: TextSystem + Send>(&mut self, engine: &mut Engine<T>) -> bool {
        let mut index = 0;
        while index < self.frames.len() {
            match self.in_frame(index, |frame| frame.step(engine)) {
                Step::More(_) => index += 1,
                Step::Done(document) => {
                    let (node, _) = self.frames.remove(index);
                    let session = self.session.as_mut().unwrap();
                    let own = &document.rendered.diagnostics;
                    let page = &mut session.rendered.diagnostics;
                    page.missing_dropped += own.missing_dropped;
                    for m in &own.missing {
                        missing(page, m.url.as_str(), m.reason.as_str());
                    }
                    if own.tree_limit.is_some() {
                        missing(
                            page,
                            document.document.url().as_str(),
                            "the frame's document was cut short",
                        );
                    }
                    let at = session.frames.partition_point(|f| f.node < node);
                    session.frames.insert(
                        at,
                        FrameDocument {
                            node,
                            session: *document,
                        },
                    );
                    self.dirty = true;
                }
                Step::Finished => {
                    self.frames.remove(index);
                }
            }
        }
        !self.frames.is_empty()
    }

    fn add_sheet(&mut self, mut slot: SheetSlot, sheet: Arc<StyleSheet>, initiator: &Arc<Url>) {
        let base = sheet.base_url.as_ref().unwrap();
        for (index, reference) in sheet.import_references.iter().enumerate() {
            if self.sheet_count >= MAX_STYLE_SHEETS {
                // every slot is taken: the rest are counted once, not discovered
                let rest = sheet.import_references.len() - index;
                self.missing(
                    base.as_str(),
                    &format!("{rest} @imports not loaded: too many style sheets"),
                );
                break;
            }
            let mut child = slot.clone();
            child.path.push(index);
            if let Some(Some(media)) = sheet.import_media.get(index) {
                child.media.push(media.clone());
            }
            self.discover(base, reference, Target::Sheet(child), initiator);
        }
        // a sheet linked many times names its images once
        if self.sheets_with_images.insert(Arc::as_ptr(&sheet) as usize) {
            if sheet.import_references_dropped > 0 {
                let dropped = sheet.import_references_dropped;
                let reason = if sheet.import_references.len() == lhtml_css::MAX_IMPORT_REFERENCES {
                    format!(
                        "{dropped} @imports past the first {} not loaded",
                        lhtml_css::MAX_IMPORT_REFERENCES
                    )
                } else {
                    format!("{dropped} @imports not loaded: URL limit")
                };
                self.missing(base.as_str(), &reason);
            }
            for (reference, slot) in sheet.image_references.iter().zip(&sheet.image_slots) {
                self.discover(base, reference, Target::StyleImage(slot.clone()), initiator);
            }
        }
        let path = slot.path.clone();
        slot.path.push(usize::MAX);
        self.sheets.insert(
            slot.path,
            SheetEntry {
                shadow_host: slot.shadow_host,
                initiator: initiator.clone(),
                sheet,
                path,
                media: slot.media,
            },
        );
    }

    /// A snapshot of unfulfilled, policy-approved requests, stylesheets first.
    pub fn requests(&self) -> Vec<ResourceRequest> {
        let mut requests: Vec<_> = self.pending.values().map(|r| r.as_ref().clone()).collect();
        requests.sort_by_key(|request| request.destination != Destination::Style);
        if !self.frames.is_empty() {
            // one reply serves every frame that asks for the same thing
            let mut known: HashSet<_> = requests.iter().cloned().collect();
            for (_, frame) in &self.frames {
                for request in frame.requests() {
                    if known.insert(request.clone()) {
                        requests.push(request);
                    }
                }
            }
        }
        requests
    }

    /// Whether every style sheet requested so far has its reply. A host that paints before
    /// this paints the page unstyled (a browser waits for the head's sheets); images may still
    /// be outstanding.
    pub fn styles_ready(&self) -> bool {
        self.pending_styles == 0
    }

    /// Supply by URL when it identifies a single request. Use supply_request when one
    /// URL has multiple destinations or initiators. Stale and unsolicited replies return false.
    pub fn supply(&mut self, url: &Url, reply: Result<Resource, ResourceError>) -> bool {
        if !self.frames.is_empty() {
            let mut requests = self.requests();
            requests.retain(|r| r.url == *url);
            return match requests.as_slice() {
                [request] => self.supply_request(request, reply),
                _ => false,
            };
        }
        let request = match self.pending_by_url.get(url).map(Vec::as_slice) {
            Some(&[seq]) => self.pending[&seq].clone(),
            _ => return false,
        };
        self.supply_request(&request, reply)
    }

    pub fn supply_request(&mut self, request: &ResourceRequest, reply: Result<Resource, ResourceError>) -> bool {
        let mut taken = false;
        for index in 0..self.frames.len() {
            if self.frames[index].1.is_pending(request) {
                taken |= self.in_frame(index, |frame| frame.supply_request(request, reply.clone()));
            }
        }
        if !self.targets.contains_key(request) {
            return taken;
        }
        let (max_resource, budget) = (self.max_resource, self.budget);
        let session = self.session.as_mut().unwrap();
        // A metadata refusal reads no payload. A bounded read can consume one
        // lookahead byte even though the provider does not return its buffer.
        let mut spent = match &reply {
            Err(ResourceError::TooLarge { bytes_read, .. }) => (*bytes_read).min(budget),
            _ => 0,
        };
        let asset = reply.map_err(|e| e.to_string()).and_then(|resource| {
            let size = resource.bytes.len() as u64;
            // the bytes were read whether they are kept or not
            spent = size.min(budget);
            // a host may drop the fragment before it fetches
            if !same_resource(&resource.url, &request.url) {
                return Err("unexpected resource URL".into());
            }
            if size > max_resource {
                return Err(format!("resource exceeds {} MiB", max_resource / (1024 * 1024)));
            }
            if size > budget {
                return Err(over_budget());
            }
            if request.destination == Destination::Document {
                if resource.media_type.is_none()
                    && let Some(format) = sniff(&resource.bytes)
                {
                    return Err(format!("an image ({}), not a document", format.media_type()));
                }
                return Ok(Asset::Document(Arc::new(DocumentInput {
                    bytes: resource.bytes,
                    media_type: resource.media_type.unwrap_or_else(|| "text/html".into()),
                    base_url: request.url.clone(),
                })));
            }
            if request.destination == Destination::Font {
                return Ok(Asset::Font(Arc::new(resource.bytes)));
            }
            if request.destination == Destination::Style {
                if !crate::sheets::accepts_sheet(&session.document, &resource) {
                    return Ok(Asset::IgnoredSheet);
                }
                let mut remaining = budget - spent;
                let named = self.targets[request].1.iter().find_map(|target| match target {
                    Target::Sheet(slot) => Some(slot.encoding),
                    _ => None,
                });
                let (text, encoding) = crate::sheets::decode(&resource, named);
                let sheet = StyleSheet::parse_with_url_budget(
                    &text,
                    Origin::Author,
                    Some(request.url.clone()),
                    session.document.quirks_mode(),
                    &mut remaining,
                );
                spent = budget - remaining;
                let source = (!sheet.image_slots.is_empty()).then(|| Arc::from(&*text));
                return Ok(Asset::Sheet(Arc::new(sheet), encoding, source));
            }
            let svg = if sniff(&resource.bytes) == Some(ImageFormat::Svg) {
                Some(
                    lhtml_image::svg::natural_size(&resource.bytes, request.url.fragment())
                        .map_err(|e| e.to_string())?,
                )
            } else {
                None
            };
            let (width, height) = if let Some(size) = svg {
                size.resolve((300., 150.))
            } else {
                let size = intrinsic_size(&resource.bytes).ok_or_else(|| match sniff(&resource.bytes) {
                    Some(format) => format!("a {} image whose size could not be read", format.media_type()),
                    None => "not an image format this engine reads".to_string(),
                })?;
                (size.width as f32, size.height as f32)
            };
            if session
                .image_resources
                .get(request.url.as_str())
                .is_some_and(|old| old.bytes != resource.bytes)
            {
                return Err("conflicting image bytes for one session URL".into());
            }
            let info = ImageInfo {
                url: request.url.to_string(),
                width,
                height,
                svg,
                embedded_svg: false,
                inline_svg: false,
                orientation: lhtml_image::jpeg_orientation(&resource.bytes).unwrap_or(1),
                media_type: sniff(&resource.bytes)
                    .map(|f: ImageFormat| f.media_type().to_string())
                    .or_else(|| resource.media_type.clone()),
                fingerprint: Some(lhtml_display_list::Fingerprint::of(&resource.bytes).0),
            };
            session.image_resources.insert(info.url.clone(), resource);
            Ok(Asset::Image(info))
        });
        self.answer(request, asset, spent);
        true
    }

    /// Gives an outstanding request's targets what came for it.
    fn answer(&mut self, request: &ResourceRequest, asset: Result<Asset, String>, spent: u64) {
        let slot = self
            .targets
            .get(request)
            .and_then(|(seq, _)| self.style_replies.remove(seq));
        let targets = self.take_pending(request).unwrap_or_default();
        self.budget -= spent;
        if let Some(index) = slot
            && let Ok(Asset::Image(info)) = &asset
        {
            self.session.as_mut().unwrap().backgrounds[index] = Some(info.clone());
        }
        self.costs.insert(request.clone(), spent);
        self.cache.insert(request.clone(), asset.clone());
        if let Err(reason) = &asset
            && targets.is_empty()
        {
            // a style sheet's image: reported once, here
            self.missing(request.url.as_str(), reason);
        }
        for target in targets {
            self.apply(request, target, &asset);
        }
        if self.budget == 0 {
            self.refuse_pending();
        }
        self.dirty = true;
    }

    fn apply(&mut self, request: &ResourceRequest, target: Target, asset: &Result<Asset, String>) {
        match (target, asset) {
            (Target::FontHeight(name), Ok(Asset::Font(bytes))) => {
                if let Some(height) = sfnt_x_height(bytes) {
                    Arc::make_mut(&mut self.session.as_mut().unwrap().source_heights).insert(name, height);
                }
            }
            (Target::WebFont(load), asset) => {
                // a face that does not load or decode falls back to its next source, then to
                // the next family; it is not a missing resource of the page
                let decoded = match asset {
                    Ok(Asset::Font(bytes)) => lhtml_text::webfont::decode_font(bytes).ok(),
                    _ => None,
                };
                match decoded {
                    Some(data) => {
                        let rule = &load.rule;
                        let font = lhtml_text::WebFont {
                            overrides: lhtml_text::MetricOverrides {
                                ascent: rule.ascent_override,
                                descent: rule.descent_override,
                                line_gap: rule.line_gap_override,
                                scale: rule.size_adjust,
                            },
                            family: rule.family.clone(),
                            data: Arc::new(data),
                            weight: rule.weight,
                            style: match rule.style {
                                lhtml_css::properties::FaceStyle::Normal => lhtml_text::FontStyle::Normal,
                                lhtml_css::properties::FaceStyle::Italic => lhtml_text::FontStyle::Italic,
                                lhtml_css::properties::FaceStyle::Oblique => lhtml_text::FontStyle::Oblique,
                            },
                            stretch: rule.stretch,
                            unicode_range: rule.unicode_range.clone(),
                        };
                        Arc::make_mut(&mut self.session.as_mut().unwrap().web_fonts).insert(load.order, font);
                    }
                    None if load.source + 1 < load.rule.sources.len() => {
                        let next = FaceLoad {
                            source: load.source + 1,
                            ..load
                        };
                        let (base, initiator) = (next.base.clone(), next.initiator.clone());
                        let reference = next.rule.sources[next.source].clone();
                        self.discover(&base, &reference, Target::WebFont(next), &initiator);
                    }
                    None => {}
                }
            }
            (_, Err(reason)) => self.missing(request.url.as_str(), reason),
            (Target::Sheet(mut slot), Ok(Asset::Sheet(sheet, encoding, _))) => {
                slot.encoding = encoding.output_encoding();
                let initiator = Arc::new(request.url.clone());
                slot.ancestors.push(initiator.clone());
                self.add_sheet(slot, sheet.clone(), &initiator);
            }
            (Target::Image(node, expected, density), Ok(Asset::Image(info))) => {
                if expected.is_none() || expected == info.media_type.as_deref().and_then(ImageFormat::from_media_type) {
                    let mut image = info.clone();
                    image.width /= density;
                    image.height /= density;
                    if image.width.is_finite() && image.height.is_finite() {
                        self.session.as_mut().unwrap().images.0.insert(node, image);
                    }
                }
            }
            (Target::StyleImage(binding), Ok(Asset::Image(info))) => {
                self.session.as_mut().unwrap().backgrounds[*binding.get().unwrap()] = Some(info.clone());
            }
            (Target::Frame(node), Ok(Asset::Document(input))) => self.frame_inputs.push((node, input.clone())),
            _ => {}
        }
    }

    fn prepare_inline_svgs(&mut self, text: &mut impl TextSystem) {
        if self.inline_svgs.is_empty() {
            return;
        }
        let family = if text
            .match_font(&lhtml_text::FontQuery::default())
            .and_then(|id| text.face(id))
            .is_some_and(|face| face.family != FixedTextSystem::FAMILY)
        {
            "sans-serif"
        } else {
            FixedTextSystem::FAMILY
        };
        let rules = page_style_rules(&self.session.as_ref().unwrap().document);
        let mut page = SvgSheet::new(&rules, None);
        for node in std::mem::take(&mut self.inline_svgs) {
            let doc = &self.session.as_ref().unwrap().document;
            if let Some(bytes) = inline_svg(doc, &mut page, node, family)
                && self.reserve_urls(bytes.len() as u64)
                && let Ok(size) = lhtml_image::svg::natural_size(&bytes, None)
            {
                self.session.as_mut().unwrap().svg_nodes.push((node, size, family));
            }
        }
    }

    /// Paint using every reply received so far, even while requests remain in flight. Before
    /// [`Loading::styles_ready`] the page is drawn without the sheets still to come.
    pub fn paint<T: TextSystem + Send>(&mut self, engine: &mut Engine<T>) -> Option<&Rendered> {
        self.prepare_inline_svgs(&mut engine.text);
        let session = self.session.as_mut()?;
        let framed = self.path.len() > 1;
        if self.dirty {
            session.sheets = self.sheets.values().cloned().collect();
            let diagnostics = &mut session.rendered.diagnostics;
            diagnostics.style_sheets = session.sheets.len();
            diagnostics.images = session.images.0.len();
            diagnostics.unknown_properties.clear();
            for entry in &session.sheets {
                for name in &entry.sheet.unknown_properties {
                    if diagnostics.unknown_properties.len() < lhtml_css::stylesheet::MAX_UNKNOWN_PROPERTIES
                        && !diagnostics.unknown_properties.contains(name)
                    {
                        diagnostics.unknown_properties.push(name.clone())
                    }
                }
            }
            on_engine_stack(|| {
                let first = !session.laid_out;
                engine.restyle_and_render(session);
                // no key reaches a control inside a frame yet, so none takes the focus
                if first && !framed && crate::states::autofocus(session) {
                    engine.restyle_and_render(session);
                }
            });
            self.dirty = false;
        }
        Some(&session.rendered)
    }

    // Only request metrics for families actually used with an ex-height target.
    // Multiple sources need face selection, so leave those to the text backend.
    fn request_heights(&mut self) {
        use lhtml_css::properties::{FontFamily, FontSizeAdjust};
        let Some(session) = &self.session else { return };
        if !session
            .sheets
            .iter()
            .any(|entry| !entry.sheet.font_sources.is_empty() || !entry.sheet.font_faces.is_empty())
        {
            return;
        }
        let mut needed = HashSet::new();
        for node in session.document.descendants(NodeId::DOCUMENT) {
            if let Some(style) = session.styles.get(node)
                && matches!(
                    style.font_size_adjust,
                    FontSizeAdjust::FromFont(lhtml_css::properties::FontSizeAdjustMetric::ExHeight)
                        | FontSizeAdjust::FromFontInherited(lhtml_css::properties::FontSizeAdjustMetric::ExHeight)
                ) | matches!(style.font_size_adjust, FontSizeAdjust::ExHeight(n) if n > 0.)
                && let Some(FontFamily::Named(name)) = style.font_family.first()
                && name.len() <= 256
            {
                needed.insert(name.to_ascii_lowercase());
                if needed.len() == 32 {
                    break;
                }
            }
        }
        // every family an element names may be a web font's
        let mut families = HashSet::new();
        for node in session.document.descendants(NodeId::DOCUMENT) {
            if let Some(style) = session.styles.get(node) {
                for family in style.font_family.iter() {
                    if let FontFamily::Named(name) = family
                        && name.len() <= 256
                        && families.len() < 64
                    {
                        families.insert(name.to_ascii_lowercase());
                    }
                }
            }
        }
        let mut faces = Vec::new();
        let media = session.viewport.media();
        for entry in session.sheets.iter().filter(|entry| applies(entry, &media)) {
            for rule in &entry.sheet.font_faces {
                if families.contains(&rule.family) && faces.len() < 64 {
                    faces.push((Arc::new(rule.clone()), entry.sheet.clone(), entry.initiator.clone()));
                }
            }
        }
        let mut sources = BTreeMap::new();
        for entry in session.sheets.iter().filter(|entry| applies(entry, &media)) {
            for (name, url) in &entry.sheet.font_sources {
                // A raw OS/2 x-height would bypass size-adjust. Let the
                // matched instance provide its scaled aspect in that case.
                if needed.contains(name)
                    && !entry
                        .sheet
                        .font_faces
                        .iter()
                        .any(|f| f.family == *name && f.size_adjust != 1.)
                {
                    sources
                        .entry(name.clone())
                        .and_modify(|value| *value = None)
                        .or_insert_with(|| Some((entry.sheet.clone(), url.clone(), entry.initiator.clone())));
                }
            }
        }
        for (order, (rule, sheet, initiator)) in faces.into_iter().enumerate() {
            let Some(base) = sheet.base_url.clone() else {
                continue;
            };
            let base = Arc::new(base);
            let reference = rule.sources[0].clone();
            let load = FaceLoad {
                order,
                rule,
                source: 0,
                base: base.clone(),
                initiator: initiator.clone(),
            };
            self.discover(&base, &reference, Target::WebFont(load), &initiator);
        }
        for (name, source) in sources {
            if let Some((sheet, url, initiator)) = source {
                self.discover(
                    sheet.base_url.as_ref().unwrap(),
                    &url,
                    Target::FontHeight(name),
                    &initiator,
                );
            }
        }
    }

    pub fn step<T: TextSystem + Send>(&mut self, engine: &mut Engine<T>) -> Step {
        if !self.pending.is_empty() {
            return Step::More(self.requests());
        }
        self.paint(engine);
        if !self.requested_heights {
            self.requested_heights = true;
            self.request_heights();
            if !self.pending.is_empty() {
                return Step::More(self.requests());
            }
            self.paint(engine);
        }
        // the frames' sizes are known now
        self.begin_frames(engine);
        if self.step_frames(engine) {
            return Step::More(self.requests());
        }
        self.paint(engine);
        let Some(mut session) = self.session.take() else {
            return Step::Finished;
        };
        // A font or a frame's document is fetched again: the session keeps no second copy of its bytes.
        session.loaded = std::mem::take(&mut self.cache)
            .into_iter()
            .filter(|(_, asset)| !matches!(asset, Ok(Asset::Font(_) | Asset::Document(_))))
            .map(|(request, asset)| {
                let cost = self.costs.remove(&request).unwrap_or(0);
                (request, (asset, cost))
            })
            .collect();
        Step::Done(Box::new(session))
    }
}

fn without_fragment(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

fn same_resource(a: &Url, b: &Url) -> bool {
    a.as_str().split('#').next() == b.as_str().split('#').next()
}
