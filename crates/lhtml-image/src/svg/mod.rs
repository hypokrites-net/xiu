//! Secure static SVG image documents. No URL resolver or script host.
use super::{DecodeError, DecodedImage};
use lhtml_dom::{Document, Element, Namespace, NodeId, TreeLimits};
use std::collections::HashMap;
use tiny_skia::*;
mod effects;
mod geometry;
mod marker;
mod paint;
mod style;
mod text;
use geometry::*;
use paint::*;
pub use text::text_boxes;

type Result<T> = std::result::Result<T, DecodeError>;
fn unsupported(feature: &str) -> DecodeError {
    DecodeError::Svg(
        feature
            .chars()
            .take(64)
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
            .collect(),
    )
}

/// CSS Images 3: percentages and auto supply no natural dimension.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NaturalSize {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub ratio: Option<f32>,
}
impl NaturalSize {
    /// Default sizing algorithm for an unspecified concrete size.
    pub fn resolve(self, (w, h): (f32, f32)) -> (f32, f32) {
        match (self.width, self.height, self.ratio) {
            (Some(x), Some(y), _) => (x, y),
            (Some(x), None, r) => (x, r.map_or(h, |r| x / r)),
            (None, Some(y), r) => (r.map_or(w, |r| y * r), y),
            (None, None, Some(r)) if w > h * r => (h * r, h),
            (None, None, Some(r)) => (w, w / r),
            _ => (w, h),
        }
    }
}

struct Scene {
    doc: Document,
    root: NodeId,
    ids: HashMap<String, NodeId>,
    clips: HashMap<NodeId, NodeId>,
    markers: marker::Markers,
    view: NodeId,
    size: NaturalSize,
}
impl Metadata {
    /// Read the image with the same XML and resource limits as the rasterizer.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > 2 * 1024 * 1024 {
            return Err(unsupported("byte-limit"));
        }
        let parsed = lhtml_parse::parse(
            bytes,
            "application/xml",
            url::Url::parse("about:blank").unwrap(),
            &lhtml_parse::ParseOptions {
                xml_depth_limit: 48,
                tree_limits: TreeLimits {
                    max_nodes: 8192,
                    max_text_bytes: 2 * 1024 * 1024,
                },
                ..Default::default()
            },
        );
        if parsed.tree_limit == Some(lhtml_parse::TreeLimit::Depth) {
            return Err(unsupported("depth-limit"));
        }
        if parsed.tree_limit.is_some() {
            return Err(unsupported("tree-limit"));
        }
        if parsed.xml_error {
            return Err(unsupported("xml"));
        }
        let doc = parsed.document;
        let root = doc.document_element().ok_or_else(|| unsupported("root"))?;
        let svg = doc.element(root).unwrap();
        if svg.name.local != "svg" || svg.name.ns != Namespace::Svg {
            return Err(unsupported("root"));
        }
        Ok(Self { document: doc, root })
    }
}

impl Scene {
    fn parse(bytes: &[u8], fragment: Option<&str>) -> Result<Self> {
        let Metadata {
            document: mut doc,
            root,
        } = Metadata::parse(bytes)?;
        // Titles belong to the host tree only. In particular they are neither
        // gradient stops nor filter operations, and never contribute glyphs.
        let titles: Vec<_> = doc.descendants(root).filter(|&id| is_title(&doc, id)).collect();
        for title in titles {
            doc.detach(title);
        }
        // The image's own style sheets, before any property is read.
        style::apply(&mut doc, root)?;
        let svg = doc.element(root).unwrap();
        let mut ids = HashMap::new();
        for id in doc.descendants(NodeId::DOCUMENT) {
            if let Some(name) = doc.attr(id, "id") {
                ids.entry(name.to_owned()).or_insert(id);
            }
        }
        let view = match fragment.filter(|s| !s.is_empty()) {
            Some(name) => *ids
                .get(name)
                .filter(|id| doc.element(**id).is_some_and(|e| e.name.local == "view"))
                .ok_or_else(|| unsupported("fragment"))?,
            None => root,
        };
        let dim = |key| match property(svg, key) {
            None | Some("auto") => Ok(None),
            Some(v) if v.ends_with('%') => Ok(None),
            Some(v) => length(v, 0.).map(Some),
        };
        let (width, height) = (dim("width")?, dim("height")?);
        let ratio = match (width, height) {
            // A degenerate dimension pair supplies no ratio. A valid viewBox still can.
            (Some(w), Some(h)) if w > 0. && h > 0. => Some(w / h),
            _ => view_box(doc.element(view).unwrap())?.map(|[_, _, w, h]| w / h),
        }
        .filter(|r| r.is_finite() && *r > 0.);
        // Resolve local clips once and consume the declarations before the
        // inherited paint validator sees them. Clipping belongs to the layer.
        let mut clips = HashMap::new();
        let nodes: Vec<_> = doc
            .descendants(root)
            .filter(|&id| doc.element(id).is_some_and(|e| property(e, "clip-path").is_some()))
            .collect();
        for node in nodes {
            let e = doc.element_mut(node).unwrap();
            if let Some(&target) = property(e, "clip-path")
                .and_then(|s| s.strip_prefix("url(#"))
                .and_then(|s| s.strip_suffix(')'))
                .and_then(|name| ids.get(name))
            {
                clips.insert(node, target);
            }
            e.attrs.retain(|a| a.name.ns.is_some() || a.name.local != "clip-path");
            for attr in &mut e.attrs {
                if attr.name.ns.is_none() && attr.name.local == "style" {
                    attr.value = attr
                        .value
                        .split(';')
                        .filter(|d| {
                            !d.split_once(':')
                                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("clip-path"))
                        })
                        .collect::<Vec<_>>()
                        .join(";");
                }
            }
        }
        // Marker properties and marker geometry are consumed the same way.
        let markers = marker::collect(&mut doc, root, &ids)?;
        Ok(Self {
            clips,
            markers,
            doc,
            root,
            ids,
            view,
            size: NaturalSize { width, height, ratio },
        })
    }
}

pub fn natural_size(bytes: &[u8], fragment: Option<&str>) -> Result<NaturalSize> {
    Ok(Scene::parse(bytes, fragment)?.size)
}

/// An image's element tree, including the geometry that identifies chart points.
/// Node IDs used here belong to this tree, independent of the embedding document.
pub struct Metadata {
    pub document: Document,
    pub root: NodeId,
}

fn is_title(doc: &Document, id: NodeId) -> bool {
    doc.element(id)
        .is_some_and(|e| e.name.ns == Namespace::Svg && e.name.local == "title")
}

impl Metadata {
    pub fn role(&self, node: NodeId) -> Option<&str> {
        self.document.attr(node, "role")
    }

    pub fn aria_label(&self, node: NodeId) -> Option<&str> {
        self.document.attr(node, "aria-label")
    }

    /// Only a direct SVG title describes this element. A group's points have
    /// their own tooltips, even when the group also has an accessible name.
    pub fn tooltip(&self, node: NodeId) -> Option<String> {
        let doc = &self.document;
        let title = doc.children(node).find(|&child| is_title(doc, child))?;
        let text = doc.text_content(title);
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    pub fn accessible_text(&self, node: NodeId) -> Option<String> {
        self.aria_label(node)
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .map(str::to_owned)
            .or_else(|| self.tooltip(node))
    }
}

/// The URL fragment naming how far an inline SVG's raster reaches past its viewport, in
/// whole pixels on each side (left, top, right, bottom): `lhtml-overflow(l,t,r,b)`. The
/// descriptor's size is then the whole raster's, the viewport its middle.
pub fn overflow_fragment([left, top, right, bottom]: [u32; 4]) -> String {
    format!("{OVERFLOW_FRAGMENT}{left},{top},{right},{bottom})")
}

const OVERFLOW_FRAGMENT: &str = "lhtml-overflow(";

/// The four sides an [`overflow_fragment`] names.
pub fn parse_overflow_fragment(fragment: &str) -> Option<[u32; 4]> {
    let sides = fragment.strip_prefix(OVERFLOW_FRAGMENT)?.strip_suffix(')')?;
    let mut parts = sides.split(',').map(|v| v.parse::<u32>().ok());
    let sides = [parts.next()??, parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(sides)
}

pub(super) fn render(
    bytes: &[u8],
    fragment: Option<&str>,
    viewport: Option<(u32, u32)>,
    overflow: [u32; 4],
    limit: u64,
) -> Result<DecodedImage> {
    let scene = Scene::parse(bytes, fragment)?;
    let (w, h) = scene.size.resolve((300., 150.));
    let (inner_w, inner_h) = viewport.unwrap_or((w.round() as u32, h.round() as u32));
    // The raster reaches `overflow` pixels past the viewport on each side (left, top,
    // right, bottom), so content the root lets overflow stays drawn there.
    let [left, top, right, bottom] = overflow;
    let width = u64::from(inner_w) + u64::from(left) + u64::from(right);
    let height = u64::from(inner_h) + u64::from(top) + u64::from(bottom);
    if width * height > limit.min(4096 * 4096) || width.max(height) > 32767 {
        let clamp = |v: u64| v.min(u64::from(u32::MAX)) as u32;
        return Err(DecodeError::TooLarge {
            width: clamp(width),
            height: clamp(height),
        });
    }
    let (width, height) = (width as u32, height as u32);
    let clip = IntRect::from_xywh(0, 0, width, height).ok_or_else(|| unsupported("viewport"))?;
    let plan = Plan::build(
        &scene,
        clip,
        [inner_w as f32, inner_h as f32],
        (left as f32, top as f32),
    )?;
    let mut map = Pixmap::new(width, height).ok_or_else(|| unsupported("viewport"))?;
    plan.draw(&mut map, clip)?;
    for p in map.data_mut().as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a) as u8;
            }
        }
    }
    Ok(DecodedImage {
        width,
        height,
        pixels: map.take(),
    })
}

struct Pass {
    bounds: IntRect,
    shader: Shader<'static>,
    tile: Option<Box<effects::Tile>>,
    stroke: Option<Stroke>,
}

enum Item {
    Canvas(Color),
    Tint(Color),
    Shape(Path, Transform, FillRule, Vec<Pass>, Rect),
    Layer(Plan, IntRect, f32, Vec<Vec<Path>>, Option<effects::Filter>),
}

// Preflight once. No raster buffers or scan conversion until the entire
// expanded document fits, including nested isolation surfaces.
#[derive(Default)]
struct Plan {
    peak_layer_pixels: u64,
    bounds: Option<IntRect>,
    items: Vec<Item>,
}
impl Plan {
    fn build(scene: &Scene, clip: IntRect, size: [f32; 2], (x, y): (f32, f32)) -> Result<Self> {
        let mut renderer = Renderer {
            scene,
            remaining: 16384,
            patterns: Vec::new(),
            expanded_bytes: 8 * 1024 * 1024,
            pixel_allowance: 64 * area(clip),
            work: 256 * 1024 * 1024,
        };
        let mut ctx = Context::new(size);
        ctx.ts = Transform::from_translate(x, y);
        let mut plan = Plan::default();
        renderer.plan(scene.root, &mut plan, ctx, clip.to_rect(), 0, None)?;
        Ok(plan)
    }
    fn include(&mut self, b: IntRect) {
        self.bounds = Some(match self.bounds {
            None => b,
            Some(a) => IntRect::from_ltrb(
                a.left().min(b.left()),
                a.top().min(b.top()),
                a.right().max(b.right()),
                a.bottom().max(b.bottom()),
            )
            .unwrap(),
        });
    }
    fn draw(self, map: &mut Pixmap, frame: IntRect) -> Result<()> {
        let mut scratch = Vec::new();
        for item in self.items {
            match item {
                Item::Canvas(c) => map.fill(c),
                // Tint the accumulated alpha once, even where the stroke and
                // fill overlap or a paint server varies across the glyph.
                Item::Tint(color) => map.fill_rect(
                    Rect::from_xywh(0., 0., frame.width() as f32, frame.height() as f32).unwrap(),
                    &Paint {
                        shader: Shader::SolidColor(color),
                        blend_mode: BlendMode::SourceIn,
                        anti_alias: false,
                        ..Default::default()
                    },
                    Transform::identity(),
                    None,
                ),
                Item::Shape(path, ts, rule, passes, clip) => {
                    for pass in passes {
                        let tile = pass.tile.map(|t| t.render()).transpose()?;
                        let shader = match &tile {
                            Some((map, ts, alpha)) => {
                                Pattern::new(map.as_ref(), SpreadMode::Repeat, FilterQuality::Nearest, *alpha, *ts)
                            }
                            None => pass.shader,
                        };
                        draw_clipped(map, frame, clip, pass.bounds, &mut scratch, |target, b| {
                            let ts = Transform::from_translate(-b.x() as f32, -b.y() as f32).pre_concat(ts);
                            let paint = Paint {
                                shader,
                                ..Default::default()
                            };
                            if let Some(stroke) = pass.stroke {
                                target.stroke_path(&path, &paint, &stroke, ts, None);
                            } else {
                                target.fill_path(&path, &paint, rule, ts, None);
                            }
                        });
                    }
                }
                Item::Layer(plan, b, opacity, masks, filter) => {
                    // The packed rectangle and a child surface never coexist.
                    scratch = Vec::new();
                    let mut layer = Pixmap::new(b.width(), b.height()).ok_or_else(|| unsupported("layer"))?;
                    plan.draw(&mut layer, b)?;
                    if let Some(filter) = filter {
                        layer = filter.apply(layer, b);
                    }
                    // Union siblings within one clipPath, intersect successive masks.
                    for paths in masks {
                        let mut mask = Mask::new(b.width(), b.height()).ok_or_else(|| unsupported("layer"))?;
                        for path in paths {
                            mask.fill_path(
                                &path,
                                FillRule::Winding,
                                true,
                                Transform::from_translate(-b.x() as f32, -b.y() as f32),
                            );
                        }
                        layer.apply_mask(&mask);
                    }
                    map.draw_pixmap(
                        b.x() - frame.x(),
                        b.y() - frame.y(),
                        layer.as_ref(),
                        &PixmapPaint {
                            opacity,
                            ..Default::default()
                        },
                        Transform::identity(),
                        None,
                    );
                }
            }
        }
        Ok(())
    }
}

// tiny-skia's public PixmapMut requires packed rows. Draw directly when
// the clip covers the target. Otherwise pack just the affected rectangle
// with its existing backdrop, sharing one buffer across consecutive draws.
fn draw_clipped(
    map: &mut Pixmap,
    frame: IntRect,
    clip: Rect,
    b: IntRect,
    scratch: &mut Vec<u8>,
    draw: impl FnOnce(&mut PixmapMut<'_>, IntRect),
) {
    if covers(clip, frame) {
        draw(&mut map.as_mut(), frame);
        return;
    }
    let stride = frame.width() as usize * 4;
    let start = (b.y() - frame.y()) as usize * stride + (b.x() - frame.x()) as usize * 4;
    let width = b.width() as usize * 4;
    let data = &mut map.data_mut()[start..];
    let integer = covers(clip, b);
    if integer && width == stride {
        draw(&mut PixmapMut::from_bytes(data, b.width(), b.height()).unwrap(), b);
        return;
    }
    let len = area(b) as usize * 4;
    if scratch.capacity() < len {
        *scratch = Vec::new();
        scratch.reserve_exact(len);
    }
    scratch.resize(len, 0);
    for (dst, src) in scratch.chunks_exact_mut(width).zip(data.chunks(stride)) {
        dst.copy_from_slice(&src[..width]);
    }
    draw(&mut PixmapMut::from_bytes(scratch, b.width(), b.height()).unwrap(), b);
    for (y, (src, dst)) in scratch.chunks_exact(width).zip(data.chunks_mut(stride)).enumerate() {
        if integer {
            dst[..width].copy_from_slice(src);
            continue;
        }
        // Fractional edge pixels receive only their covered fraction.
        let y = b.y() as f32 + y as f32;
        let dy = clip.bottom().min(y + 1.) - clip.top().max(y);
        let src = src.as_chunks::<4>().0;
        let dst = dst[..width].as_chunks_mut::<4>().0;
        // Only the first and last columns can be partial on a full row.
        // Keep the ranges disjoint even for a one-pixel-wide clip.
        let left = usize::from(clip.left() > b.left() as f32);
        let right = src.len() - usize::from(clip.right() < b.right() as f32);
        let interior = if dy == 1. { left..right.max(left) } else { 0..0 };
        dst[interior.clone()].copy_from_slice(&src[interior.clone()]);
        for i in (0..interior.start).chain(interior.end..src.len()) {
            let x = b.x() as f32 + i as f32;
            let coverage = dy * (clip.right().min(x + 1.) - clip.left().max(x));
            for (&s, d) in src[i].iter().zip(&mut dst[i]) {
                *d = (f32::from(*d) + coverage * (f32::from(s) - f32::from(*d))).round() as u8;
            }
        }
    }
}

fn covers(clip: Rect, b: IntRect) -> bool {
    clip.intersect(&b.to_rect()) == Some(b.to_rect())
}

fn allows_overflow(e: &Element) -> bool {
    let visible = |v: &str| v.eq_ignore_ascii_case("visible") || v.eq_ignore_ascii_case("auto");
    // The last important declaration wins over all normal declarations.
    for declaration in e.attr("style").unwrap_or("").split(';').rev() {
        if let Some((key, v)) = declaration.split_once(':')
            && key.trim().eq_ignore_ascii_case("overflow")
            && let Some((keyword, priority)) = v.split_once('!')
            && priority.trim().eq_ignore_ascii_case("important")
        {
            return visible(keyword.trim());
        }
    }
    property(e, "overflow").is_some_and(visible)
}

// Already intersected with the canvas. Round the far edges themselves:
// rounding just the width/height loses the last fractional column or row.
fn pixel_bounds(b: Rect) -> Option<IntRect> {
    IntRect::from_ltrb(
        b.left().floor() as i32,
        b.top().floor() as i32,
        b.right().ceil() as i32,
        b.bottom().ceil() as i32,
    )
}

fn area(b: IntRect) -> u64 {
    u64::from(b.width()) * u64::from(b.height())
}

struct Renderer<'a> {
    patterns: Vec<NodeId>,
    scene: &'a Scene,
    remaining: usize,
    expanded_bytes: usize,
    pixel_allowance: u64,
    work: u64,
}
impl<'a> Renderer<'a> {
    fn charge(&mut self, b: IntRect, edges: usize, steps: usize) -> Result<()> {
        // Charge edge setup and active scanlines even for narrow paths.
        // A minimum per stop also bounds retained shaders on tiny shapes.
        // Only pixel work scales with the viewport. Keep the fixed ceiling
        // for edges and retained gradient setup even on large canvases.
        let pixels = area(b);
        let bonus = self.pixel_allowance.min(pixels * steps as u64);
        self.pixel_allowance -= bonus;
        let cost = pixels.max(256) * steps as u64 - bonus + edges as u64 * (64 + u64::from(b.height()));
        self.work = self.work.checked_sub(cost).ok_or_else(|| unsupported("paint-limit"))?;
        Ok(())
    }
    fn attributes(&mut self, e: &Element) -> Result<()> {
        for attr in &e.attrs {
            self.expanded_bytes = self
                .expanded_bytes
                .checked_sub(attr.value.len() + 1)
                .ok_or_else(|| unsupported("instance-limit"))?;
        }
        Ok(())
    }
    fn clip_paths(&mut self, id: NodeId, mut ctx: Context<'a>) -> Result<Option<Vec<Path>>> {
        let doc = &self.scene.doc;
        let Some(&target) = self.scene.clips.get(&id) else {
            return Ok(None);
        };
        let clip = doc.element(target).unwrap();
        if clip.name.ns != Namespace::Svg || clip.name.local != "clipPath" {
            return Ok(None);
        }
        self.attributes(clip)?;
        if let Some(t) = property(clip, "transform") {
            ctx.ts = ctx.ts.pre_concat(transform(t)?);
        }
        let mut paths = Vec::new();
        for child in doc.children(target) {
            self.remaining = self
                .remaining
                .checked_sub(1)
                .ok_or_else(|| unsupported("instance-limit"))?;
            let Some(e) = doc.element(child) else { continue };
            self.attributes(e)?;
            if e.name.ns != Namespace::Svg || !matches!(e.name.local.as_str(), "rect" | "path") {
                continue;
            }
            let mut ts = ctx.ts;
            if let Some(t) = property(e, "transform") {
                ts = ts.pre_concat(transform(t)?);
            }
            if let Some(path) = shape(e, ctx.size)? {
                paths.push(path.transform(ts).ok_or_else(|| unsupported("transform-range"))?);
            }
        }
        Ok(Some(paths))
    }
    fn plan(
        &mut self,
        id: NodeId,
        plan: &mut Plan,
        ctx: Context<'a>,
        clip: Rect,
        depth: usize,
        instance: Option<&Element>,
    ) -> Result<()> {
        self.plan_node(id, plan, ctx, clip, depth, (instance, &mut Vec::new()))
    }
    fn plan_node(
        &mut self,
        id: NodeId,
        plan: &mut Plan,
        mut ctx: Context<'a>,
        clip: Rect,
        depth: usize,
        (instance, uses): (Option<&Element>, &mut Vec<NodeId>),
    ) -> Result<()> {
        if depth > 48 {
            return Err(unsupported("use-depth"));
        }
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| unsupported("instance-limit"))?;
        let doc = &self.scene.doc;
        let Some(e) = doc.element(id) else { return Ok(()) };
        let tag = e.name.local.as_str();
        if matches!(
            tag,
            "title"
                | "desc"
                | "metadata"
                | "script"
                | "style"
                | "link"
                | "view"
                | "defs"
                | "clipPath"
                | "marker"
                | "filter"
                | "pattern"
                | "linearGradient"
                | "radialGradient"
        ) || tag == "symbol" && instance.is_none()
        {
            return Ok(());
        }
        if e.name.ns != Namespace::Svg {
            return Err(unsupported(tag));
        }
        if property(e, "display") == Some("none") {
            return Ok(());
        }
        if tag == "image" && href(e).is_some_and(|s| !s.starts_with('#') && !s.starts_with("data:")) {
            return Ok(());
        }
        self.attributes(e)?;
        ctx.apply(e)?;
        self.scene.markers.cascade(id, &mut ctx.markers);
        if id == self.scene.root {
            ctx.root_font_size = ctx.font_size;
        }
        let opacity = unit(property(e, "opacity").unwrap_or("1"))?;
        if opacity == 0. {
            return Ok(());
        }
        // The symbol viewport precedes the viewBox transform (including slice).
        // Resolve offsets and both size sources against the parent viewport.
        let mut clip = clip;
        let mut masks = Vec::new();
        // A nested svg establishes a viewport the same way: x/y offset,
        // width/height (default 100%) and a clip unless overflow is visible.
        let nested = tag == "svg" && id != self.scene.root;
        let owner = if tag == "symbol" { instance } else { nested.then_some(e) };
        if let Some(owner) = owner {
            ctx.ts = ctx
                .ts
                .pre_translate(coord(e, "x", ctx.size[0])?, coord(e, "y", ctx.size[1])?);
            for (basis, key) in ctx.size.iter_mut().zip(["width", "height"]) {
                for source in [owner, e] {
                    if let Some(value) = property(source, key).filter(|v| !v.eq_ignore_ascii_case("auto")) {
                        let size = length(value, *basis)?;
                        if size >= 0. {
                            *basis = size;
                            break;
                        }
                    }
                }
            }
            let [w, h] = ctx.size;
            if w <= 0. || h <= 0. {
                return Ok(());
            }
            if !allows_overflow(e) {
                let rect = Rect::from_xywh(0., 0., w, h).ok_or_else(|| unsupported("viewport"))?;
                let path = PathBuilder::from_rect(rect)
                    .transform(ctx.ts)
                    .ok_or_else(|| unsupported("transform-range"))?;
                let Some(bounds) = path.bounds().intersect(&clip) else {
                    return Ok(());
                };
                let aligned = ctx.ts.kx == 0. && ctx.ts.ky == 0. || ctx.ts.sx == 0. && ctx.ts.sy == 0.;
                if opacity == 1. && aligned {
                    clip = bounds;
                } else {
                    masks.push(vec![path]);
                    let Some(bounds) = pixel_bounds(bounds) else {
                        return Ok(());
                    };
                    clip = bounds.to_rect().intersect(&clip).unwrap();
                }
            }
        }
        let Some(pixels) = pixel_bounds(clip) else {
            return Ok(());
        };
        let mut layer = Plan::default();
        let filter = property(e, "filter")
            .filter(|v| *v != "none")
            .map(|v| {
                v.strip_prefix("url(#")
                    .and_then(|s| s.strip_suffix(')'))
                    .ok_or_else(|| unsupported("filter"))
            })
            .transpose()?
            .and_then(|id| self.scene.ids.get(id))
            .copied()
            .filter(|id| {
                doc.element(*id)
                    .is_some_and(|e| e.name.ns == Namespace::Svg && e.name.local == "filter")
            });
        if tag == "use" {
            ctx.ts = ctx
                .ts
                .pre_translate(coord(e, "x", ctx.size[0])?, coord(e, "y", ctx.size[1])?);
        }
        if let Some(paths) = self.clip_paths(id, ctx)? {
            if paths.is_empty() {
                return Ok(());
            }
            masks.push(paths);
        }
        let mut object = None;
        let dest = if filter.is_some() || opacity < 1. || !masks.is_empty() {
            &mut layer
        } else {
            &mut *plan
        };
        if id == self.scene.root
            && let Some(color) = canvas_color(e, ctx.current)?
        {
            dest.include(pixels);
            dest.items.push(Item::Canvas(color));
        }
        match tag {
            "svg" | "symbol" | "g" => {
                if tag != "g" {
                    let view = if id == self.scene.root {
                        doc.element(self.scene.view).unwrap()
                    } else {
                        e
                    };
                    if !ctx.viewport(view, (id == self.scene.root).then_some(self.scene.size))? {
                        return Ok(());
                    }
                }
                for child in doc.children(id) {
                    self.plan_node(child, dest, ctx, clip, depth + 1, (None, uses))?
                }
            }
            "use" => {
                let Some(link) = href(e) else { return Ok(()) };
                let target = link.strip_prefix('#').ok_or_else(|| unsupported("external-use"))?;
                let Some(&node) = self.scene.ids.get(target) else {
                    return Ok(());
                };
                if node == id {
                    return Err(unsupported("use-depth"));
                }
                if uses.contains(&node) {
                    return Ok(());
                }
                uses.push(node);
                // The instance tree's context element is the `use` element.
                let mut ctx = ctx;
                let bbox = self.object_box(node, ctx.size, 0)?;
                ctx.paint_context = Some(ctx.as_paint_context(bbox));
                self.plan_node(node, dest, ctx, clip, depth + 1, (Some(e), uses))?;
                uses.pop();
            }
            _ => {
                let paths = if tag == "text" {
                    let runs = text::outline(doc, id, e, ctx, &mut self.expanded_bytes)?;
                    for (shadow, path, color) in Context::text_shadows(&runs, &mut self.expanded_bytes)? {
                        let mut surface = Plan::default();
                        self.plan_shape(&mut surface, shadow, path, clip, pixels, depth)?;
                        if let Some(bounds) = surface.bounds {
                            self.charge(bounds, 0, 1)?;
                            surface.items.push(Item::Tint(color));
                            self.push_layer(dest, surface, 1., Vec::new(), None)?;
                        }
                    }
                    runs
                } else {
                    shape(e, ctx.size)?.map(|path| (ctx, path)).into_iter().collect()
                };
                let marked = matches!(tag, "path" | "line" | "polyline" | "polygon");
                for (ctx, path) in paths {
                    let markers = marked.then(|| path.clone());
                    if filter.is_some()
                        && let Some(r) = path.compute_tight_bounds().and_then(|r| r.transform(ctx.ts))
                    {
                        object = Some(match object {
                            Some(o) => union(o, r),
                            None => r,
                        });
                    }
                    self.plan_shape(dest, ctx, path, clip, pixels, depth)?;
                    if let Some(path) = markers {
                        self.plan_markers(id, dest, ctx, &path, clip, depth)?;
                    }
                }
            }
        }
        if let Some(mut b) = layer.bounds {
            let filter = if let Some(id) = filter {
                let Some(region) = self.region(id, ctx, object.unwrap_or(b.to_rect()), clip)? else {
                    return Ok(());
                };
                layer.include(region);
                b = layer.bounds.unwrap();
                Some(self.filter(id, ctx, b, region)?)
            } else {
                None
            };
            self.push_layer(plan, layer, opacity, masks, filter)?;
        }
        Ok(())
    }

    fn plan_shape(
        &mut self,
        dest: &mut Plan,
        ctx: Context,
        path: Path,
        clip: Rect,
        pixels: IntRect,
        depth: usize,
    ) -> Result<()> {
        let passes = ctx.prepare(self, &path, pixels, depth)?;
        for tile in passes.iter().filter_map(|p| p.tile.as_ref()) {
            dest.peak_layer_pixels = dest.peak_layer_pixels.max(tile.peak());
        }
        for pass in &passes {
            // Fractional clipping always packs the backdrop and
            // writes it back in addition to the raster pass.
            if !covers(clip, pass.bounds) {
                self.charge(pass.bounds, 0, 2)?;
            }
            dest.include(pass.bounds);
        }
        if !passes.is_empty() {
            dest.items.push(Item::Shape(path, ctx.ts, ctx.rule, passes, clip));
        }
        Ok(())
    }

    fn push_layer(
        &mut self,
        plan: &mut Plan,
        layer: Plan,
        opacity: f32,
        masks: Vec<Vec<Path>>,
        filter: Option<effects::Filter>,
    ) -> Result<()> {
        if let Some(b) = layer.bounds {
            // Children finish before masking. A mask uses one byte per pixel
            // versus four for an isolation surface. Siblings never overlap.
            let mask = if masks.is_empty() { 0 } else { area(b).div_ceil(4) };
            // A partial rectangular clip may need packed rows while its
            // destination is live. Its storage is released before recursion.
            let packed = layer
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Shape(_, _, _, passes, clip) if !covers(*clip, b) => passes
                        .iter()
                        .map(|pass| pass.bounds)
                        .filter(|rect| rect.width() != b.width() || !covers(*clip, *rect))
                        .map(area)
                        .max(),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            let peak = area(b)
                + (layer.peak_layer_pixels + packed)
                    .max(mask)
                    .max(filter.as_ref().map_or(0, |f| f.extra(b)));
            if peak > 32 * 1024 * 1024 {
                return Err(unsupported("layer-limit"));
            }
            plan.peak_layer_pixels = plan.peak_layer_pixels.max(peak);
            self.charge(b, 0, 1)?;
            for paths in &masks {
                self.charge(b, paths.iter().map(Path::len).sum(), paths.len())?;
            }
            plan.include(b);
            plan.items.push(Item::Layer(layer, b, opacity, masks, filter));
        }
        Ok(())
    }
}
impl Renderer<'_> {
    /// An instance tree's bounding box in the referencing `use` element's user
    /// space: its shapes' geometry through their transforms, groups unioned.
    /// Text and nested `use` add nothing.
    fn object_box(&self, id: NodeId, size: [f32; 2], depth: usize) -> Result<Option<Rect>> {
        let doc = &self.scene.doc;
        let Some(e) = doc.element(id) else { return Ok(None) };
        if depth > 32 || e.name.ns != Namespace::Svg || property(e, "display") == Some("none") {
            return Ok(None);
        }
        let own = match property(e, "transform") {
            Some(t) => transform(t)?,
            None => Transform::identity(),
        };
        let inner = match e.name.local.as_str() {
            "g" | "symbol" | "svg" => {
                let mut acc: Option<Rect> = None;
                for child in doc.children(id) {
                    if let Some(r) = self.object_box(child, size, depth + 1)? {
                        acc = Some(acc.map_or(r, |a| union(a, r)));
                    }
                }
                acc
            }
            "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" | "path" => {
                shape(e, size)?.and_then(|p| p.compute_tight_bounds())
            }
            _ => None,
        };
        Ok(inner.and_then(|r| r.transform(own)))
    }
}
fn union(a: Rect, b: Rect) -> Rect {
    Rect::from_ltrb(
        a.left().min(b.left()),
        a.top().min(b.top()),
        a.right().max(b.right()),
        a.bottom().max(b.bottom()),
    )
    .unwrap_or(a)
}

/// One subpath of a shape's outline, flattened to points; `true` when it closes.
pub type Subpath = (Vec<[f32; 2]>, bool);

/// The geometry of a basic shape or `path` element in its own user space (before its
/// `transform`), curves flattened, for hit testing. `size` is the viewport percentages
/// resolve against. `None` for anything that is not a shape or draws nothing.
pub fn outline(e: &Element, size: [f32; 2]) -> Option<Vec<Subpath>> {
    const STEPS: usize = 12;
    let path = geometry::shape(e, size).ok()??;
    let mut out: Vec<Subpath> = Vec::new();
    let mut last = [0f32; 2];
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                last = [p.x, p.y];
                out.push((vec![last], false));
            }
            PathSegment::LineTo(p) => {
                last = [p.x, p.y];
                out.last_mut()?.0.push(last);
            }
            PathSegment::QuadTo(c, p) => {
                let points = &mut out.last_mut()?.0;
                for i in 1..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let u = 1. - t;
                    points.push([
                        u * u * last[0] + 2. * u * t * c.x + t * t * p.x,
                        u * u * last[1] + 2. * u * t * c.y + t * t * p.y,
                    ]);
                }
                last = [p.x, p.y];
            }
            PathSegment::CubicTo(a, b, p) => {
                let points = &mut out.last_mut()?.0;
                for i in 1..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let u = 1. - t;
                    let (w0, w1, w2, w3) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
                    points.push([
                        w0 * last[0] + w1 * a.x + w2 * b.x + w3 * p.x,
                        w0 * last[1] + w1 * a.y + w2 * b.y + w3 * p.y,
                    ]);
                }
                last = [p.x, p.y];
            }
            PathSegment::Close => {
                if let Some(sub) = out.last_mut() {
                    sub.1 = true;
                    last = sub.0[0];
                }
            }
        }
    }
    Some(out)
}

/// How a shape is stroked, as far as its stroke bounding box goes (SVG 2 §8.10: without
/// dashes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StrokeShape {
    pub width: f32,
    pub square_caps: bool,
}

/// The bounding box (left, top, right, bottom) of a basic shape or `path` element in its
/// own user space, before its `transform`: of its fill, or with `stroke` of its stroke too.
/// `size` as in [`outline`]. `None` for anything that is not a shape or draws nothing.
pub fn shape_box(e: &Element, size: [f32; 2], stroke: Option<StrokeShape>) -> Option<[f32; 4]> {
    let path = geometry::shape(e, size).ok()??;
    let mut bounds = path.compute_tight_bounds()?;
    if let Some(stroke) = stroke.filter(|s| s.width > 0.) {
        let stroke = Stroke {
            width: stroke.width,
            line_cap: if stroke.square_caps {
                LineCap::Square
            } else {
                LineCap::Butt
            },
            ..Stroke::default()
        };
        if let Some(outer) = path.stroke(&stroke, 1.).and_then(|p| p.compute_tight_bounds()) {
            bounds = union(bounds, outer);
        }
    }
    Some([bounds.left(), bounds.top(), bounds.right(), bounds.bottom()])
}
