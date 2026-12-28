use super::*;
use lhtml_css::{
    syntax::parse_component_values,
    values::{LengthContext, Rgba, ValueParser, parse_text_shadow_list},
};

pub(super) fn href(e: &Element) -> Option<&str> {
    e.attr("href").or_else(|| {
        e.attrs
            .iter()
            .find(|a| a.name.ns == Some(Namespace::XLink) && a.name.local == "href")
            .map(|a| a.value.as_str())
    })
}
pub(super) fn property<'a>(e: &'a Element, key: &str) -> Option<&'a str> {
    e.attr("style")
        .and_then(|style| {
            style
                .split(';')
                .rev()
                .filter_map(|d| d.split_once(':'))
                .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
                .map(|(_, v)| v.trim())
        })
        .or_else(|| e.attr(key).map(str::trim))
}
fn color(s: &str, current: Rgba) -> Result<Rgba> {
    let values = parse_component_values(s);
    let mut p = ValueParser::new(&values);
    p.color()
        .filter(|_| p.is_exhausted())
        .map(|c| c.resolve(current))
        .ok_or_else(|| unsupported("color"))
}
fn inherited_color(e: &Element, parent: Rgba) -> Result<Rgba> {
    match property(e, "color") {
        None | Some("inherit") => Ok(parent),
        Some(value) => color(value, parent),
    }
}
fn rgba(c: Rgba, a: f32) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, (c.a as f32 * a).round() as u8)
}

// Resolve the same local URL syntax before choosing a pattern or a gradient.
fn paint_server(scene: &Scene, value: &str) -> Result<Option<NodeId>> {
    let Some(target) = value.strip_prefix("url(") else {
        return Ok(None);
    };
    let name = target
        .strip_suffix(')')
        .map(str::trim)
        .and_then(|s| match s.chars().next()? {
            q @ ('\'' | '"') => s.strip_prefix(q)?.strip_suffix(q).filter(|id| !id.contains(q)),
            _ => (!s.contains(['\'', '"'])).then_some(s),
        })
        .and_then(|s| s.strip_prefix('#'))
        .ok_or_else(|| unsupported("external-paint"))?;
    let id = *scene.ids.get(name).ok_or_else(|| unsupported("paint-server"))?;
    Ok(Some(id))
}

// Dashes restart at each move. Bound curves by their control polygons in user
// space and include closing edges, even when a path retraces the same area.
fn dash_cycles(path: &Path, period: f32) -> f64 {
    let mut start = Point::default();
    let mut current = start;
    let mut cycles = 0.;
    let mut length = 0.;
    let count = |length: f64| (length / f64::from(period)).ceil().max(1.);
    for (index, segment) in path.segments().enumerate() {
        let mut edge = |to: Point| {
            length += (f64::from(to.x) - f64::from(current.x)).hypot(f64::from(to.y) - f64::from(current.y));
            current = to;
        };
        match segment {
            PathSegment::MoveTo(p) => {
                if index != 0 {
                    cycles += count(length);
                }
                start = p;
                current = p;
                length = 0.;
            }
            PathSegment::LineTo(p) => edge(p),
            PathSegment::QuadTo(a, b) => {
                edge(a);
                edge(b);
            }
            PathSegment::CubicTo(a, b, c) => {
                edge(a);
                edge(b);
                edge(c);
            }
            PathSegment::Close => edge(start),
        }
    }
    cycles + count(length)
}

// Bound expansion before tiny-skia builds the dashed path, including offscreen runs.
fn stroke_dash(
    value: &str,
    basis: f32,
    path: &Path,
    renderer: &mut Renderer,
    bounds: IntRect,
) -> Result<Option<StrokeDash>> {
    if value == "none" {
        return Ok(None);
    }
    let mut intervals = Vec::new();
    for group in value.split(',') {
        if group.trim().is_empty() {
            return Err(unsupported("stroke-dasharray"));
        }
        for token in group.split_ascii_whitespace() {
            let n = length(token, basis)?;
            if !n.is_finite() || n < 0. || intervals.len() >= 256 {
                return Err(unsupported("stroke-dasharray"));
            }
            intervals.push(n);
        }
    }
    if intervals.len() % 2 == 1 {
        intervals.extend_from_within(..);
    }
    let period: f32 = intervals.iter().sum();
    if period == 0. {
        return Ok(None);
    }
    let cycles = dash_cycles(path, period);
    let edges = cycles * intervals.len() as f64;
    if !period.is_finite() || !cycles.is_finite() || edges > 16384. {
        return Err(unsupported("dash-limit"));
    }
    renderer.charge(bounds, edges as usize, 1)?;
    StrokeDash::new(intervals, 0.)
        .map(Some)
        .ok_or_else(|| unsupported("stroke-dasharray"))
}
#[derive(Clone, Copy)]
pub(super) struct Context<'a> {
    pub size: [f32; 2],
    pub ts: Transform,
    pub font_size: f32,
    pub root_font_size: f32,
    // Inherited offsets use the font size where the declaration was made.
    text_shadow: Option<(&'a str, f32)>,
    pub family: &'a str,
    pub weight: u16,
    pub anchor: f32,
    fill: &'a str,
    stroke: &'a str,
    dasharray: Option<&'a str>,
    pub(super) current: Rgba,
    fill_alpha: f32,
    stroke_alpha: f32,
    width: f32,
    pub(super) rule: FillRule,
    cap: LineCap,
    join: LineJoin,
    miter: f32,
    /// Inherited `marker-start`, `marker-mid`, `marker-end` (see marker.rs).
    pub(super) markers: [Option<NodeId>; 3],
    /// What a paint taken from a context element brings with it.
    fill_current: Option<Taken>,
    stroke_current: Option<Taken>,
    /// SVG 2 context paint (§13.3.4): the referencing shape's paint inside a
    /// marker, the `use` element's paint inside its instance tree, else none.
    pub(super) paint_context: Option<ContextPaint<'a>>,
}
/// The fill and stroke of a context element, as `context-fill` and `context-stroke` take them.
#[derive(Clone, Copy)]
pub(super) struct ContextPaint<'a> {
    fill: (&'a str, Taken),
    stroke: (&'a str, Taken),
}
/// A context element's paint as its contents take it (SVG 2 §13.3.4): the
/// colour `currentColor` means, the context's fill- or stroke-opacity, and the
/// context shape's bounding box with the transform to device space, against
/// which `objectBoundingBox` paint servers resolve.
#[derive(Clone, Copy)]
pub(super) struct Taken {
    current: Rgba,
    alpha: f32,
    bbox: Option<(Rect, Transform)>,
}
/// One paint pass's shader inputs.
struct Paint<'p> {
    path: &'p Path,
    /// `Some` for a context paint with its box in local space (`None`: no box).
    context_box: Option<Option<(Rect, Transform)>>,
    value: &'p str,
    server: Option<NodeId>,
    alpha: f32,
    current: Rgba,
}
impl Default for Context<'_> {
    fn default() -> Self {
        Self {
            size: [0.; 2],
            ts: Transform::identity(),
            font_size: 16.,
            root_font_size: 16.,
            text_shadow: None,
            family: "Liminal Fixed",
            weight: 400,
            anchor: 0.,
            fill: "black",
            stroke: "none",
            dasharray: None,
            current: Rgba::new(0, 0, 0, 255),
            fill_alpha: 1.,
            stroke_alpha: 1.,
            width: 1.,
            rule: FillRule::Winding,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 4.,
            markers: [None; 3],
            fill_current: None,
            stroke_current: None,
            paint_context: None,
        }
    }
}
fn check(e: &Element, key: &str) -> Result<()> {
    match key {
        "overflow" if matches!(e.name.local.as_str(), "symbol" | "svg") => Ok(()),
        "id"
        | "version"
        | "xmlns"
        | "style"
        | "width"
        | "height"
        | "viewBox"
        | "preserveAspectRatio"
        | "x"
        | "y"
        | "x1"
        | "x2"
        | "y1"
        | "y2"
        | "dx"
        | "dy"
        | "cx"
        | "cy"
        | "r"
        | "rx"
        | "ry"
        | "fx"
        | "fy"
        | "d"
        | "points"
        | "href"
        | "display"
        | "transform"
        | "font-size"
        | "font-family"
        | "font-weight"
        | "text-anchor"
        | "text-shadow"
        | "filter"
        | "fill"
        | "stroke"
        | "color"
        | "opacity"
        | "fill-opacity"
        | "stroke-opacity"
        | "stroke-width"
        | "stroke-dasharray"
        | "fill-rule"
        | "stroke-linecap"
        | "stroke-linejoin"
        | "stroke-miterlimit"
        | "class"
        | "will-change" // Optimization hint only in a static image.
        | "role"
        | "gradientUnits"
        | "gradientTransform"
        | "patternTransform"
        | "spreadMethod"
        | "stop-color"
        | "stop-opacity"
        | "offset" => Ok(()),
        s if s.starts_with("on") || s.starts_with("data-") || s.starts_with("aria-") => Ok(()),
        _ => Err(unsupported(key)),
    }
}
/// Only a solid canvas color is supported. Apply declarations in source
/// order so the background shorthand also resets background-color.
pub(super) fn canvas_color(e: &Element, current: Rgba) -> Result<Option<Color>> {
    let mut background = None;
    for d in e.attr("style").unwrap_or("").split(';') {
        if let Some((k, v)) = d.split_once(':')
            && matches!(k.trim(), "background" | "background-color")
        {
            background = Some(rgba(color(v.trim(), current).map_err(|_| unsupported(k.trim()))?, 1.));
        }
    }
    Ok(background)
}

fn validate(e: &Element) -> Result<()> {
    for a in &e.attrs {
        if a.name.ns.is_none() {
            check(e, &a.name.local)?
        }
    }
    if let Some(style) = e.attr("style") {
        for d in style.split(';').filter(|v| !v.trim().is_empty()) {
            let (key, _) = d.split_once(':').ok_or_else(|| unsupported("style"))?;
            if e.name.local == "svg" && matches!(key.trim(), "background" | "background-color") {
                continue;
            }
            check(e, key.trim())?;
        }
    }
    Ok(())
}
impl<'a> Context<'a> {
    pub(super) fn new(size: [f32; 2]) -> Self {
        Self {
            size,
            ..Default::default()
        }
    }
    pub(super) fn stroke_width(&self) -> f32 {
        self.width
    }
    /// This element's paint as a context element for marker or `use` contents;
    /// `bbox` is its bounding box in its own user space. A paint it took from
    /// its own context keeps that context's box and carries both opacities.
    pub(super) fn as_paint_context(&self, bbox: Option<Rect>) -> ContextPaint<'a> {
        let take = |taken: Option<Taken>, alpha: f32| match taken {
            Some(t) => Taken {
                alpha: t.alpha * alpha,
                ..t
            },
            None => Taken {
                current: self.current,
                alpha,
                bbox: bbox.map(|b| (b, self.ts)),
            },
        };
        ContextPaint {
            fill: (self.fill, take(self.fill_current, self.fill_alpha)),
            stroke: (self.stroke, take(self.stroke_current, self.stroke_alpha)),
        }
    }
    /// A context box mapped into this element's user space.
    fn local_box(&self, taken: Option<Taken>) -> Option<Option<(Rect, Transform)>> {
        let (b, ts) = taken?.bbox?;
        Some(self.ts.invert().map(|inv| (b, inv.pre_concat(ts))))
    }
    /// A declared paint: `context-fill`/`context-stroke` take the context
    /// element's value and its `currentColor`; without a context they are none.
    fn paint(&self, value: &'a str) -> (&'a str, Option<Taken>) {
        let pick = match value {
            "context-fill" => |c: ContextPaint<'a>| c.fill,
            "context-stroke" => |c: ContextPaint<'a>| c.stroke,
            _ => return (value, None),
        };
        match self.paint_context {
            Some(c) => {
                let (value, taken) = pick(c);
                (value, Some(taken))
            }
            None => ("none", None),
        }
    }
    /// Only the font properties text layout reads (size, family, weight, anchor),
    /// leniently: a value it cannot read leaves the inherited one. For hit testing,
    /// where the element may carry attributes the painter refuses.
    pub(super) fn apply_font(&mut self, e: &'a Element) {
        if let Some(v) = property(e, "font-size") {
            let size = match v.strip_suffix("em") {
                Some(scale) => number(scale).ok().map(|n| n * self.font_size),
                None => length(v, self.font_size).ok(),
            };
            if let Some(size) = size.filter(|n| (0.0..=1_000_000.).contains(n)) {
                self.font_size = size;
            }
        }
        if let Some(v) = property(e, "font-family") {
            self.family = v;
        }
        match property(e, "font-weight") {
            Some("normal") => self.weight = 400,
            Some("bold") => self.weight = 700,
            Some(v) => {
                if let Some(w) = v.parse().ok().filter(|w| (1..=1000).contains(w)) {
                    self.weight = w;
                }
            }
            None => {}
        }
        match property(e, "text-anchor") {
            Some("start") => self.anchor = 0.,
            Some("middle") => self.anchor = 0.5,
            Some("end") => self.anchor = 1.,
            _ => {}
        }
    }
    pub(super) fn apply(&mut self, e: &'a Element) -> Result<()> {
        validate(e)?;
        if let Some(v) = property(e, "font-size") {
            self.font_size = match v.strip_suffix("em") {
                Some(scale) => number(scale)? * self.font_size,
                None => length(v, self.font_size)?,
            };
            if !(0.0..=1_000_000.).contains(&self.font_size) {
                return Err(unsupported("font-size"));
            }
        }
        if let Some(v) = property(e, "text-shadow").filter(|v| *v != "inherit") {
            self.text_shadow = (v != "none").then_some((v, self.font_size));
        }
        if let Some(v) = property(e, "font-family") {
            self.family = v;
        }
        if let Some(v) = property(e, "font-weight") {
            self.weight = match v {
                "normal" => 400,
                "bold" => 700,
                _ => v
                    .parse()
                    .ok()
                    .filter(|w| (1..=1000).contains(w))
                    .ok_or_else(|| unsupported("font-weight"))?,
            };
        }
        if let Some(v) = property(e, "text-anchor") {
            self.anchor = match v {
                "start" => 0.,
                "middle" => 0.5,
                "end" => 1.,
                _ => return Err(unsupported("text-anchor")),
            };
        }
        if let Some(t) = property(e, "transform") {
            self.ts = self.ts.pre_concat(transform(t)?)
        }
        if let Some(c) = property(e, "color") {
            self.current = color(c, self.current)?
        }
        if let Some(c) = property(e, "fill") {
            (self.fill, self.fill_current) = self.paint(c)
        }
        if let Some(c) = property(e, "stroke") {
            (self.stroke, self.stroke_current) = self.paint(c)
        }
        if let Some(v) = property(e, "stroke-width") {
            let width = length(v, diagonal(self.size))?;
            if !width.is_finite() || width < 0. {
                return Err(unsupported("stroke-width"));
            }
            self.width = width;
        }
        if let Some(v) = property(e, "stroke-dasharray").filter(|v| *v != "inherit") {
            self.dasharray = Some(v);
        }
        if let Some(v) = property(e, "fill-opacity") {
            self.fill_alpha = unit(v)?
        }
        if let Some(v) = property(e, "stroke-opacity") {
            self.stroke_alpha = unit(v)?
        }
        if let Some(v) = property(e, "stroke-miterlimit") {
            // Bound both the rasterizer and its preflight hull identically.
            self.miter = number(v)?.clamp(1., 1024.)
        }
        if let Some(v) = property(e, "fill-rule") {
            self.rule = match v {
                "evenodd" => FillRule::EvenOdd,
                "nonzero" => FillRule::Winding,
                _ => return Err(unsupported("fill-rule")),
            }
        }
        if let Some(v) = property(e, "stroke-linecap") {
            self.cap = match v {
                "round" => LineCap::Round,
                "square" => LineCap::Square,
                "butt" => LineCap::Butt,
                _ => return Err(unsupported("stroke-linecap")),
            }
        }
        if let Some(v) = property(e, "stroke-linejoin") {
            self.join = match v {
                "round" => LineJoin::Round,
                "bevel" => LineJoin::Bevel,
                "miter" => LineJoin::Miter,
                _ => return Err(unsupported("stroke-linejoin")),
            }
        }
        Ok(())
    }

    /// A sharp shadow uses the same glyph outlines, stroke geometry and paint
    /// alpha as the source. Plan it independently so clipping the source does
    /// not discard a shadow that lands inside the viewport.
    pub(super) fn text_shadows(paths: &[(Self, Path)], budget: &mut usize) -> Result<Vec<(Self, Path, Color)>> {
        let mut layers: Vec<Vec<(Self, Path, Color)>> = Vec::new();
        for (ctx, path) in paths {
            let Some((value, font_size)) = ctx.text_shadow else {
                continue;
            };
            if value.len() > 4096 {
                return Err(unsupported("shadow-limit"));
            }
            *budget = budget
                .checked_sub(value.len())
                .ok_or_else(|| unsupported("instance-limit"))?;
            let values = parse_component_values(value);
            let mut parser = ValueParser::new(&values);
            let shadows = parse_text_shadow_list(&mut parser)
                .filter(|_| parser.is_exhausted())
                .ok_or_else(|| unsupported("text-shadow"))?;
            if shadows.len() > 16 {
                return Err(unsupported("shadow-limit"));
            }
            let lengths = LengthContext {
                font_metrics: &Default::default,
                font_size,
                root_font: Some(lhtml_css::values::RootFont::fallback(ctx.root_font_size)),
                line_height: lhtml_css::values::LineUnit::Px(font_size * 1.2),
                viewport_width: ctx.size[0],
                viewport_height: ctx.size[1],
            };
            // Keep each layer behind all foreground runs, including tspans.
            layers.resize_with(layers.len().max(shadows.len()), Vec::new);
            for (layer, spec) in layers.iter_mut().zip(shadows) {
                let style = spec.compute(&lengths);
                if style.blur > 0. {
                    return Err(unsupported("text-shadow-blur"));
                }
                let tint = style.color.resolve(ctx.current);
                if tint.a == 0 {
                    continue;
                }
                let mut shadow = *ctx;
                // The outline itself moves, so its stroke has the edges of text that stands there.
                // A paint server is placed in user space and moves with that.
                let moves = Transform::from_translate(style.x, style.y);
                let served = [ctx.fill, ctx.stroke].iter().any(|paint| paint.starts_with("url("));
                if served {
                    shadow.ts = ctx.ts.pre_concat(moves);
                }
                // A verb retains at most three points. Charge copies before
                // cloning, even when a later viewport check culls the pass.
                let bytes = size_of::<(Self, Path, Color)>() + path.len() * (1 + 3 * size_of::<Point>());
                *budget = budget.checked_sub(bytes).ok_or_else(|| unsupported("instance-limit"))?;
                let outline = if served {
                    path.clone()
                } else {
                    path.clone()
                        .transform(moves)
                        .ok_or_else(|| unsupported("transform-range"))?
                };
                layer.push((shadow, outline, rgba(tint, 1.)));
            }
        }
        Ok(layers.into_iter().rev().flatten().collect())
    }

    fn bounds(&self, path: &Path, clip: IntRect, stroke: bool) -> Result<Option<IntRect>> {
        // Include square caps and miter joins before mapping the control hull.
        let pad = if stroke {
            let join = if self.join == LineJoin::Miter { self.miter } else { 1. };
            let cap = if self.cap == LineCap::Square {
                std::f32::consts::SQRT_2
            } else {
                1.
            };
            self.width * 0.5 * join.max(cap)
        } else {
            0.
        };
        let bounds = path
            .bounds()
            .outset(pad, pad)
            .and_then(|b| b.transform(self.ts))
            .and_then(|b| b.outset(1., 1.))
            .ok_or_else(|| unsupported("transform-range"))?;
        Ok(bounds.intersect(&clip.to_rect()).and_then(pixel_bounds))
    }

    pub(super) fn prepare(
        &self,
        renderer: &mut Renderer,
        path: &Path,
        clip: IntRect,
        depth: usize,
    ) -> Result<Vec<Pass>> {
        if !self.ts.is_finite() {
            return Err(unsupported("transform-range"));
        }
        let mut passes = Vec::new();
        if !self.ts.is_valid() {
            return Ok(passes);
        }
        let stroke = Stroke {
            width: self.width,
            line_join: self.join,
            line_cap: self.cap,
            miter_limit: self.miter,
            dash: None,
        };
        for (value, own_alpha, taken, mut stroke) in [
            (self.fill, self.fill_alpha, self.fill_current, None),
            (self.stroke, self.stroke_alpha, self.stroke_current, Some(stroke)),
        ] {
            if value == "none" || stroke.is_some() && self.width <= 0. {
                continue;
            }
            // A context paint keeps the context's opacity, times the content's own.
            let alpha = own_alpha * taken.map_or(1., |t| t.alpha);
            let context_box = self.local_box(taken);
            let Some(bounds) = self.bounds(path, clip, stroke.is_some())? else {
                continue;
            };
            if let (Some(s), Some(pattern)) = (&mut stroke, self.dasharray) {
                s.dash = stroke_dash(pattern, diagonal(self.size), path, renderer, bounds)?;
            }
            let server = paint_server(renderer.scene, value)?;
            let pattern = server.filter(|id| {
                renderer
                    .scene
                    .doc
                    .element(*id)
                    .is_some_and(|e| e.name.ns == Namespace::Svg && e.name.local == "pattern")
            });
            let (shader, tile) = if let Some(id) = pattern {
                renderer.charge(bounds, path.len(), 2)?;
                (
                    Shader::SolidColor(Color::TRANSPARENT),
                    renderer.tile(id, *self, path, context_box, alpha, depth)?.map(Box::new),
                )
            } else {
                (
                    self.shader(
                        renderer,
                        Paint {
                            path,
                            context_box,
                            value,
                            server,
                            alpha,
                            current: taken.map_or(self.current, |t| t.current),
                        },
                        bounds,
                    )?,
                    None,
                )
            };
            passes.push(Pass {
                bounds,
                shader,
                stroke,
                tile,
            });
        }
        Ok(passes)
    }

    fn shader(&self, renderer: &mut Renderer, paint: Paint, bounds: IntRect) -> Result<Shader<'static>> {
        let Paint {
            path,
            context_box,
            value,
            server,
            alpha,
            current,
        } = paint;
        let scene = renderer.scene;
        let Some(id) = server else {
            renderer.charge(bounds, path.len(), 1)?;
            return Ok(Shader::SolidColor(rgba(color(value, current)?, alpha)));
        };
        let e = scene
            .doc
            .element(id)
            .filter(|e| {
                e.name.ns == Namespace::Svg && matches!(e.name.local.as_str(), "linearGradient" | "radialGradient")
            })
            .ok_or_else(|| unsupported("paint-server"))?;
        let count = scene
            .doc
            .children(id)
            .filter_map(|id| scene.doc.element(id))
            .take(1025)
            .count();
        if count > 1024 {
            return Err(unsupported("stop-limit"));
        }
        // Allow for implicit gradient endpoints inserted by tiny-skia.
        renderer.charge(bounds, path.len(), count + 2)?;
        renderer.attributes(e)?;
        validate(e)?;
        if href(e).is_some() {
            return Err(unsupported("gradient-href"));
        }
        // Paint servers inherit in the definition tree, independent of the consumer.
        let mut current = Rgba::new(0, 0, 0, 255);
        let ancestors: Vec<_> = scene.doc.ancestors(id).filter_map(|n| scene.doc.element(n)).collect();
        for ancestor in ancestors.into_iter().rev() {
            renderer.attributes(ancestor)?;
            current = inherited_color(ancestor, current)?;
        }
        let current = inherited_color(e, current)?;
        let mut stops = Vec::new();
        // A referenced definition must not multiply an unbounded stop list.
        let mut last = 0f32;
        let mut last_color = Color::TRANSPARENT;
        for child in scene.doc.children(id).filter_map(|id| scene.doc.element(id)) {
            renderer.attributes(child)?;
            if child.name.ns != Namespace::Svg || child.name.local != "stop" {
                return Err(unsupported(&child.name.local));
            }
            validate(child)?;
            last = unit(property(child, "offset").unwrap_or("0"))?.max(last);
            let c = color(
                property(child, "stop-color").unwrap_or("black"),
                inherited_color(child, current)?,
            )?;
            let opacity = unit(property(child, "stop-opacity").unwrap_or("1"))?;
            last_color = rgba(c, opacity * alpha);
            stops.push(GradientStop::new(last, last_color));
        }
        if stops.is_empty() {
            return Ok(Shader::SolidColor(Color::TRANSPARENT));
        }
        let mode = match e.attr("spreadMethod").unwrap_or("pad") {
            "pad" => SpreadMode::Pad,
            "repeat" => SpreadMode::Repeat,
            "reflect" => SpreadMode::Reflect,
            _ => return Err(unsupported("spreadMethod")),
        };
        let (size, mut ts) = match e.attr("gradientUnits").unwrap_or("objectBoundingBox") {
            "userSpaceOnUse" => (self.size, Transform::identity()),
            "objectBoundingBox" => {
                // A context paint resolves against the context shape's box.
                let (b, to_local) = match context_box {
                    Some(Some((b, ts))) => (Some(b), ts),
                    Some(None) => (None, Transform::identity()),
                    None => (path.compute_tight_bounds(), Transform::identity()),
                };
                let Some(bounds) = b.and_then(|r| r.to_non_zero_rect()) else {
                    return Ok(Shader::SolidColor(Color::TRANSPARENT));
                };
                ([1., 1.], to_local.pre_concat(Transform::from_bbox(bounds)))
            }
            _ => return Err(unsupported("gradientUnits")),
        };
        if let Some(v) = e.attr("gradientTransform") {
            ts = ts.pre_concat(transform(v)?)
        }
        let [w, h] = size;
        match e.name.local.as_str() {
            "linearGradient" => {
                let start = Point::from_xy(coord(e, "x1", w)?, coord(e, "y1", h)?);
                let end = Point::from_xy(length(e.attr("x2").unwrap_or("100%"), w)?, coord(e, "y2", h)?);
                // SVG uses the last stop even when repeat or reflect would average the colors.
                if start == end {
                    return Ok(Shader::SolidColor(last_color));
                }
                LinearGradient::new(start, end, stops, mode, ts)
            }
            "radialGradient" => {
                let x = length(e.attr("cx").unwrap_or("50%"), w)?;
                let y = length(e.attr("cy").unwrap_or("50%"), h)?;
                let fx = e.attr("fx").map_or(Ok(x), |v| length(v, w))?;
                let fy = e.attr("fy").map_or(Ok(y), |v| length(v, h))?;
                let r = length(e.attr("r").unwrap_or("50%"), diagonal(size))?;
                if r == 0. {
                    return Ok(Shader::SolidColor(last_color));
                }
                if fx == x && fy == y && r > 0. {
                    // tiny-skia rejects near-zero radii before applying the transform.
                    // Map a unit circle to the requested center and radius instead.
                    let ts = ts.pre_translate(x, y).pre_scale(r, r);
                    RadialGradient::new(Point::default(), Point::default(), 1., stops, mode, ts)
                } else {
                    RadialGradient::new(Point::from_xy(fx, fy), Point::from_xy(x, y), r, stops, mode, ts)
                }
            }
            tag => return Err(unsupported(tag)),
        }
        .ok_or_else(|| unsupported("gradient"))
    }
}
