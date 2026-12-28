//! Pin resident page strikes before any consumer allocates. Prepare the remaining bitmaps
//! only after the entire display list has been pinned.
use lhtml_display_list::{FontDescriptor, FontSource, TextRun};
use xiu_glyphs::{
    Bitmap, CacheError, Glyph, GlyphCache, GlyphKey, Kind, PAGE_RASTER_VERSION, Placement,
    RasterVersion, Strike,
};

use crate::text::PageQuad;

/// A real face can exist but have no ink for a particular glyph.
pub enum PageGlyph {
    MissingFace,
    Empty,
    /// Mask coverage or straight RGBA, with bearings relative to the baseline.
    Bitmap(Kind, Bitmap),
}

/// Supplies page bitmaps for faces identified by the display list's file digest and index.
pub trait PageRasterizer {
    /// The same faces in the same order may now live in a prepared copy.
    fn bind_faces(&mut self, _faces: &[FontDescriptor]) {}

    /// Normalize user axis values into font axis order before looking up an instance.
    /// Implement this for variable fonts. Returning `None` skips an unavailable instance.
    fn normalized_variations(&mut self, face: &FontDescriptor) -> Option<Box<[i16]>> {
        face.variations.is_empty().then(Box::default)
    }

    /// The key carries the physical size (at most 256 px), synthesis and one of four
    /// horizontal subpixel bins.
    /// Its initial kind is Mask. Return the actual kind discovered while rasterizing.
    fn rasterize(&mut self, face: &FontDescriptor, key: &GlyphKey) -> PageGlyph;
}

/// Use the built-in fixed face alone.
impl PageRasterizer for () {
    fn normalized_variations(&mut self, _: &FontDescriptor) -> Option<Box<[i16]>> {
        None
    }

    fn rasterize(&mut self, _: &FontDescriptor, _: &GlyphKey) -> PageGlyph {
        PageGlyph::MissingFace
    }
}

#[derive(Default)]
pub(crate) struct GlyphStats {
    pub atlas_misses: usize,
    pub missing_face: usize,
    pub atlas_full: usize,
    pub glyph_too_large: usize,
}

struct PinnedGlyph {
    id: u32,
    bin: u8,
    origin: [f32; 2],
    placement: Option<Placement>,
}

pub(crate) struct PinnedRun {
    fixed: bool,
    missing_face: bool,
    template: GlyphKey,
    matrix: [f32; 4],
    tint: [f32; 4],
    glyphs: Vec<PinnedGlyph>,
}

const FIXED_FACE_ID: &[u8] = b"liminal fixed face: 1em squares, ascent 0.8em, version 1";

fn fixed_ink(id: u32) -> bool {
    char::from_u32(id).is_some_and(|c| {
        !c.is_whitespace()
            && !c.is_control()
            && !matches!(id, 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064 | 0x2066..=0x2069 | 0xfeff)
    })
}

/// Mask is probed first because shaping alone cannot predict the bitmap kind.
fn probe(
    cache: &mut GlyphCache,
    device: &wgpu::Device,
    key: &mut GlyphKey,
) -> Result<Option<Placement>, CacheError> {
    for kind in [Kind::Mask, Kind::Colour] {
        key.kind = kind;
        if let Some(p) = cache.lookup(device, key)? {
            return Ok(Some(p));
        }
    }
    key.kind = Kind::Mask;
    Ok(None)
}

pub(crate) fn raster_scale([a, b, c, d, _, _]: [f32; 6]) -> f32 {
    (a * d - b * c).abs().sqrt()
}

pub(crate) fn page_strike(
    face: &FontDescriptor,
    run: &TextRun,
    transform: [f32; 6],
    scale: f32,
) -> Strike {
    Strike {
        raster_version: RasterVersion::Page(PAGE_RASTER_VERSION),
        face_hash: face.fingerprint.0,
        face_index: face.face_index,
        pixel_size_bits: (run.size * raster_scale(transform)).to_bits(),
        scale_bits: f64::from(scale).to_bits(),
    }
}

pub(crate) fn resolve_face(
    rasterizer: &mut dyn PageRasterizer,
    face: &FontDescriptor,
) -> (bool, Option<Box<[i16]>>) {
    // A newer lhtml-display-list can have one more source.
    #[allow(unreachable_patterns)]
    match &face.source {
        FontSource::Builtin(name)
            if name == "fixed" && face.fingerprint.0 == xiu_glyphs::face_hash(FIXED_FACE_ID) =>
        {
            (true, Some(Box::default()))
        }
        FontSource::Local | FontSource::Data => (false, rasterizer.normalized_variations(face)),
        _ => (false, None),
    }
}

pub(crate) fn pin_run(
    cache: &mut GlyphCache,
    device: &wgpu::Device,
    rasterizer: &mut dyn PageRasterizer,
    face: &FontDescriptor,
    run: &TextRun,
    transform: [f32; 6],
    scale: f32,
) -> Result<PinnedRun, CacheError> {
    let (fixed, coords) = resolve_face(rasterizer, face);
    let [a, b, c, d, e, f] = transform;
    let strike = page_strike(face, run, transform, scale);
    let size = f32::from_bits(strike.pixel_size_bits);
    let mut pinned = PinnedRun {
        fixed,
        missing_face: coords.is_none(),
        matrix: [a, b, c, d],
        template: GlyphKey {
            strike,
            glyph: Glyph::Font(0),
            subpixel_x: 0,
            subpixel_y: 0,
            variations: coords.unwrap_or_default(),
            synthetic_bold: face.synthesis.bold,
            oblique_degrees_bits: face.synthesis.oblique_degrees.to_bits(),
            kind: Kind::Mask,
        },
        tint: [run.color.r, run.color.g, run.color.b, run.color.a].map(|v| f32::from(v) / 255.),
        glyphs: Vec::new(),
    };
    if pinned.missing_face || !size.is_finite() || size <= 0. || (fixed && size.round() == 0.) {
        return Ok(pinned);
    }
    // The strike already includes the uniform scale. Apply only the remaining
    // linear transform to the bitmap and its bearings about the baseline.
    let factor = raster_scale(transform);
    pinned.matrix = pinned.matrix.map(|v| v / factor);
    let upright = pinned.matrix == [1., 0., 0., 1.];
    for glyph in &run.glyphs {
        if fixed && !fixed_ink(glyph.id) {
            continue;
        }
        let (x, y) = (run.origin.x + glyph.x, run.origin.y + glyph.y);
        let (dx, dy) = (a * x + c * y + e, b * x + d * y + f);
        if !dx.is_finite() || !dy.is_finite() {
            continue;
        }
        // The rasterizer's X offset is along the *glyph's* horizontal axis.
        // For transformed quads keep fractional placement in device space.
        let bin = if fixed || !upright {
            0
        } else {
            // Very small negative positions can round their fraction up to 1.0.
            (((dx - dx.floor()) * 4.) as u8).min(3)
        };
        pinned.template.glyph = Glyph::Font(glyph.id);
        pinned.template.subpixel_x = bin;
        pinned.glyphs.push(PinnedGlyph {
            id: glyph.id,
            bin,
            origin: if upright {
                [dx.floor(), dy.round()]
            } else {
                [dx, dy]
            },
            placement: probe(cache, device, &mut pinned.template)?,
        });
    }
    Ok(pinned)
}

// The renderer's shared 512-square atlas dedicates its lower half to page glyphs.
pub(crate) const PAGE_WIDTH: u16 = 512;
pub(crate) const PAGE_HEIGHT: u16 = PAGE_WIDTH / 2;

pub(crate) fn prepare_run(
    mut run: PinnedRun,
    cache: &mut GlyphCache,
    device: &wgpu::Device,
    rasterizer: &mut dyn PageRasterizer,
    face: &FontDescriptor,
    stats: &mut GlyphStats,
) -> Result<Vec<PageQuad>, CacheError> {
    let mut quads = Vec::new();
    let key = &mut run.template;
    let size = f32::from_bits(key.strike.pixel_size_bits);
    // Only the fixed face rounds its strike before allocating a bitmap.
    let raster_size = if run.fixed { size.round() } else { size };
    for glyph in run.glyphs {
        key.glyph = Glyph::Font(glyph.id);
        key.subpixel_x = glyph.bin;
        let placement = match glyph.placement {
            Some(p) => Some(p),
            // An earlier glyph in this frame may have filled the miss.
            None => probe(cache, device, key)?,
        };
        let p = if let Some(p) = placement {
            p
        } else {
            if run.missing_face {
                continue;
            }
            stats.atlas_misses += 1;
            // A rasterizer may allocate an em square before returning any dimensions.
            if raster_size > f32::from(PAGE_HEIGHT) {
                stats.glyph_too_large += 1;
                continue;
            }
            let (kind, image) = if run.fixed {
                let side = raster_size as u16;
                (
                    Kind::Mask,
                    Bitmap {
                        width: side,
                        height: side,
                        left: 0,
                        top: (0.8 * size).round() as i32,
                        pixels: vec![255; usize::from(side).pow(2)].into(),
                    },
                )
            } else {
                match rasterizer.rasterize(face, key) {
                    PageGlyph::Bitmap(kind, image) => (kind, image),
                    PageGlyph::Empty => continue,
                    PageGlyph::MissingFace => {
                        run.missing_face = true;
                        continue;
                    }
                }
            };
            if image.width > PAGE_WIDTH || image.height > PAGE_HEIGHT {
                stats.glyph_too_large += 1;
                continue;
            }
            key.kind = kind;
            let mut image = Some(image);
            match cache.get(device, key, &mut |_: &GlyphKey| image.take()) {
                Ok(p) => p,
                Err(CacheError::Full) => {
                    stats.atlas_full += 1;
                    continue;
                }
                Err(error) => return Err(error),
            }
        };
        let [a, b, c, d] = run.matrix;
        let [w, h] = p.size.map(f32::from);
        let (left, top) = (p.left as f32, p.top as f32);
        quads.push(PageQuad {
            origin: [
                glyph.origin[0] + a * left - c * top,
                glyph.origin[1] + b * left - d * top,
            ],
            matrix: [a * w, b * w, c * h, d * h],
            tint: run.tint,
            placement: p,
        });
    }
    stats.missing_face += usize::from(run.missing_face);
    Ok(quads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_ignores_blank_control_and_invalid_ids() {
        for id in [
            0, 9, 0xa0, 0x200b, 0x202e, 0x2064, 0x2069, 0xfeff, 0xd800, 0x110000,
        ] {
            assert!(!fixed_ink(id), "{id:x}");
        }
        assert!(fixed_ink('A' as u32));
        assert!(fixed_ink(0x2065));
    }
}
