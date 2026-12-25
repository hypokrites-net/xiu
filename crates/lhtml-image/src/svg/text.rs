//! SVG `<text>` and `<tspan>`: runs laid out along one line per text chunk, anchored per
//! chunk, drawn as glyph outlines of the machine's fonts (Liminal Fixed's solid em squares
//! for that family, or when no system fonts are available).
use super::*;
#[cfg(feature = "system-fonts")]
use lhtml_text::CosmicTextSystem;
use lhtml_text::{Direction, Family, FixedTextSystem, FontQuery, OutlineVerb, ShapeRequest, ShapedRun, TextSystem};

/// The machine's fonts, loaded once per process on first use.
#[cfg(feature = "system-fonts")]
fn system() -> std::sync::MutexGuard<'static, CosmicTextSystem> {
    use std::sync::{Mutex, OnceLock};
    static SYSTEM: OnceLock<Mutex<CosmicTextSystem>> = OnceLock::new();
    SYSTEM
        .get_or_init(|| Mutex::new(CosmicTextSystem::with_system_fonts()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// A run shaped with the machine's fonts, when a listed family is drawn with them.
#[cfg(feature = "system-fonts")]
fn system_run(mut list: Vec<Family>, weight: u16, text: &str, size: f32) -> Option<ShapedRun> {
    // Missing named faces fall through to a proportional font. An explicit
    // Liminal Fixed earlier in the list still selects deterministic squares.
    list.push(Family::SansSerif);
    let mut fonts = system();
    if !uses_system(&list, &fonts) {
        return None;
    }
    let font = FontQuery {
        families: list,
        weight,
        ..Default::default()
    };
    Some(fonts.shape(&request(text, &font, size)))
}
#[cfg(not(feature = "system-fonts"))]
fn system_run(_: Vec<Family>, _: u16, _: &str, _: f32) -> Option<ShapedRun> {
    None
}

#[cfg(feature = "system-fonts")]
fn system_outline(font: lhtml_text::FontId, glyph: u32, size: f32) -> Option<Vec<OutlineVerb>> {
    system().outline(font, glyph, size)
}
#[cfg(not(feature = "system-fonts"))]
fn system_outline(_: lhtml_text::FontId, _: u32, _: f32) -> Option<Vec<OutlineVerb>> {
    None
}

/// A CSS family list, its names unquoted.
fn families(list: &str) -> Vec<Family> {
    list.split(',')
        .map(|f| f.trim().trim_matches(['\'', '"']).trim())
        .filter(|f| !f.is_empty())
        .map(|f| match f.to_ascii_lowercase().as_str() {
            "serif" => Family::Serif,
            "sans-serif" => Family::SansSerif,
            "monospace" => Family::Monospace,
            "cursive" => Family::Cursive,
            "fantasy" => Family::Fantasy,
            "system-ui" => Family::SystemUi,
            _ => Family::Named(f.to_owned()),
        })
        .collect()
}

/// Whether a run is drawn with the machine's fonts: a family before any Liminal Fixed is
/// generic or installed. Otherwise squares, the same on every machine.
#[cfg(feature = "system-fonts")]
fn uses_system(list: &[Family], fonts: &CosmicTextSystem) -> bool {
    for family in list {
        match family {
            Family::Named(n) if n.eq_ignore_ascii_case("Liminal Fixed") => return false,
            Family::Named(n) if !fonts.has_family(n) => continue,
            _ => return fonts.database_len() > 0,
        }
    }
    false
}

fn request<'r>(text: &'r str, font: &'r FontQuery, size: f32) -> ShapeRequest<'r> {
    ShapeRequest {
        text,
        font,
        size,
        direction: Direction::Ltr,
        script: None,
        language: None,
        features: &[],
        letter_spacing: 0.,
        context: [""; 2],
        size_adjust: None,
    }
}

/// One shaped piece of a text element, the context it is painted with, and its pen.
struct Piece<'a> {
    ctx: Context<'a>,
    run: ShapedRun,
    system: bool,
    x: f32,
    y: f32,
    chunk: usize,
    /// The `text` or `tspan` whose character data this piece is.
    node: NodeId,
}

struct Layout<'a> {
    pieces: Vec<Piece<'a>>,
    /// Each chunk's anchor, start and end along x.
    chunks: Vec<(f32, f32, f32)>,
    pen: (f32, f32),
    space: bool,
    start: bool,
}

/// The first value of a length list (`x='1 2 3'` positions the first character only here).
fn first(e: &Element, key: &str, basis: f32, font_size: f32) -> Result<Option<f32>> {
    let Some(v) = e.attr(key).and_then(|v| v.split([' ', ',']).find(|s| !s.is_empty())) else {
        return Ok(None);
    };
    let value = match v.strip_suffix("em") {
        Some(scale) => number(scale)? * font_size,
        None => length(v, basis)?,
    };
    Ok(Some(value))
}

impl<'a> Layout<'a> {
    fn position(&mut self, e: &Element, ctx: &Context<'a>) -> Result<()> {
        let x = first(e, "x", ctx.size[0], ctx.font_size)?;
        if let Some(x) = x {
            self.pen.0 = x;
        }
        if let Some(y) = first(e, "y", ctx.size[1], ctx.font_size)? {
            self.pen.1 = y;
        }
        self.pen.0 += first(e, "dx", ctx.size[0], ctx.font_size)?.unwrap_or(0.);
        self.pen.1 += first(e, "dy", ctx.size[1], ctx.font_size)?.unwrap_or(0.);
        if x.is_some() || self.chunks.is_empty() {
            self.chunks.push((ctx.anchor, self.pen.0, self.pen.0));
            self.space = false;
        }
        Ok(())
    }

    fn element(&mut self, doc: &'a Document, id: NodeId, ctx: Context<'a>, depth: usize) -> Result<()> {
        if depth > 16 {
            return Err(unsupported("tspan-depth"));
        }
        for child in doc.children(id) {
            if let Some(data) = doc.text(child) {
                self.data(data, ctx, id);
            } else if let Some(e) = doc.element(child)
                && e.name.ns == Namespace::Svg
                && e.name.local == "tspan"
                && property(e, "display") != Some("none")
            {
                let mut inner = ctx;
                inner.apply(e)?;
                self.position(e, &inner)?;
                self.element(doc, child, inner, depth + 1)?;
            }
            // `title`, `desc` and anything else inside text draw nothing.
        }
        Ok(())
    }

    /// XML whitespace collapses to one space between words, none at a chunk's start or at
    /// the element's end.
    fn data(&mut self, data: &str, ctx: Context<'a>, node: NodeId) {
        let mut text = String::new();
        if data.starts_with(|c: char| c.is_ascii_whitespace()) {
            self.space = true;
        }
        for (n, word) in data.split_ascii_whitespace().enumerate() {
            if (self.space || n > 0) && !self.start {
                text.push(' ');
            }
            text.push_str(word);
            self.space = false;
            self.start = false;
        }
        if data.ends_with(|c: char| c.is_ascii_whitespace()) {
            self.space = true;
        }
        if text.is_empty() {
            return;
        }
        let shaped = system_run(families(ctx.family), ctx.weight, &text, ctx.font_size);
        let system = shaped.is_some();
        let run = if let Some(run) = shaped {
            run
        } else {
            let font = FontQuery {
                families: vec![Family::Named(ctx.family.to_owned())],
                weight: ctx.weight,
                ..Default::default()
            };
            FixedTextSystem::new().shape(&request(&text, &font, ctx.font_size))
        };
        let chunk = self.chunks.len() - 1;
        let (x, y) = self.pen;
        self.pen.0 += run.width;
        self.chunks[chunk].2 = self.pen.0;
        self.pieces.push(Piece {
            ctx,
            run,
            system,
            x,
            y,
            chunk,
            node,
        });
    }
}

/// Bound shaping: the text's bytes, refused past the limit.
fn text_bytes(doc: &Document, id: NodeId) -> Result<usize> {
    let mut bytes = 0usize;
    for node in doc.descendants(id) {
        if let Some(part) = doc.text(node) {
            bytes += part.len();
            if bytes > 16384 {
                return Err(unsupported("text-limit"));
            }
        }
    }
    Ok(bytes)
}

fn lay_out<'a>(doc: &'a Document, id: NodeId, e: &'a Element, ctx: Context<'a>) -> Result<Layout<'a>> {
    let mut layout = Layout {
        pieces: Vec::new(),
        chunks: Vec::new(),
        pen: (0., 0.),
        space: false,
        start: true,
    };
    layout.position(e, &ctx)?;
    layout.element(doc, id, ctx, 0)?;
    Ok(layout)
}

/// The boxes a `text` element's runs occupy in its own user space (before its
/// `transform`), for hit testing: each piece's anchored advance from its ascent to
/// its descent, named by the `text` or `tspan` the characters belong to.
/// `inherited` lists the elements from the outermost `svg` down to the text's parent
/// whose font properties it inherits; `size` is the viewport percentages resolve
/// against. Empty for anything that draws no text or is not supported.
pub fn text_boxes(doc: &Document, inherited: &[NodeId], id: NodeId, size: [f32; 2]) -> Vec<(NodeId, [f32; 4])> {
    let boxes = || -> Result<Vec<(NodeId, [f32; 4])>> {
        let e = doc.element(id).ok_or_else(|| unsupported("text"))?;
        text_bytes(doc, id)?;
        let mut ctx = Context::new(size);
        for &n in inherited.iter().chain([&id]) {
            if let Some(a) = doc.element(n) {
                ctx.apply_font(a);
            }
        }
        let layout = lay_out(doc, id, e, ctx)?;
        Ok(layout
            .pieces
            .iter()
            .filter(|p| p.run.width > 0.)
            .map(|p| {
                let (anchor, start, end) = layout.chunks[p.chunk];
                let x = p.x - anchor * (end - start);
                let (ascent, descent) = if p.system {
                    (p.run.ascent, p.run.descent.abs())
                } else {
                    // Liminal Fixed paints em squares from its ascent down
                    (p.run.ascent, p.ctx.font_size - p.run.ascent)
                };
                (p.node, [x, p.y - ascent, x + p.run.width, p.y + descent])
            })
            .collect())
    };
    boxes().unwrap_or_default()
}

/// A text element's pieces as paths in user units, each with the context it paints with.
pub(super) fn outline<'a>(
    doc: &'a Document,
    id: NodeId,
    e: &'a Element,
    ctx: Context<'a>,
    budget: &mut usize,
) -> Result<Vec<(Context<'a>, Path)>> {
    // Bound shaping before allocating clusters. Each input byte can produce
    // one glyph outline, including in repeated uses.
    let bytes = text_bytes(doc, id)?;
    *budget = budget
        .checked_sub(ctx.family.len() + bytes * 64)
        .ok_or_else(|| unsupported("instance-limit"))?;
    let layout = lay_out(doc, id, e, ctx)?;
    let mut out = Vec::new();
    for piece in layout.pieces {
        let (anchor, start, end) = layout.chunks[piece.chunk];
        let x = piece.x - anchor * (end - start);
        let size = piece.ctx.font_size;
        let mut path = PathBuilder::new();
        for glyph in &piece.run.glyphs {
            let (gx, gy) = (x + glyph.x, piece.y + glyph.y);
            if !piece.system {
                // Liminal Fixed has solid em-square outlines, its ascent above the baseline.
                if glyph.advance == 0. || char::from_u32(glyph.glyph_id).is_some_and(char::is_whitespace) {
                    continue;
                }
                let rect = Rect::from_xywh(gx, gy - piece.run.ascent, glyph.advance, size)
                    .ok_or_else(|| unsupported("text-range"))?;
                path.push_rect(rect);
                continue;
            }
            let verbs = system_outline(glyph.font, glyph.glyph_id, size);
            for verb in verbs.into_iter().flatten() {
                match verb {
                    OutlineVerb::MoveTo(a, b) => path.move_to(gx + a, gy + b),
                    OutlineVerb::LineTo(a, b) => path.line_to(gx + a, gy + b),
                    OutlineVerb::QuadTo(a, b, c, d) => path.quad_to(gx + a, gy + b, gx + c, gy + d),
                    OutlineVerb::CurveTo(a, b, c, d, f, g) => {
                        path.cubic_to(gx + a, gy + b, gx + c, gy + d, gx + f, gy + g)
                    }
                    OutlineVerb::Close => path.close(),
                }
            }
        }
        if let Some(path) = path.finish() {
            out.push((piece.ctx, path));
        }
    }
    Ok(out)
}
