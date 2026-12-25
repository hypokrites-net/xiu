//! Device-local glyph storage shared by terminal and page painters. Rasterization,
//! shaping and font selection belong to the caller. It holds bitmaps for one size;
//! text that is scaled or turned is drawn from outlines instead (`xiu_draw::outline`).
mod atlas;
pub use atlas::*;
pub mod disk;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Revision of the page rasterizer used by Xiu’s display-list drawer.
/// Raise it when a key's meaning changes, or a kept glyph is taken for another one. The axes in a
/// key are normalized.
pub const PAGE_RASTER_VERSION: u32 = 2;

/// SHA-256 of the complete font file, including all faces of a collection.
pub fn face_hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub enum RasterVersion {
    Terminal(u32),
    Page(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub struct Strike {
    /// Owned by the caller. Bump when its rasterized pixels or placement change.
    pub raster_version: RasterVersion,
    pub face_hash: [u8; 32],
    pub face_index: u32,
    /// Exact IEEE-754 bits of the positive, finite raster size and scale.
    pub pixel_size_bits: u32,
    pub scale_bits: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub enum Glyph {
    Font(u32),
    Terminal {
        grapheme: Box<str>,
        cell: [u16; 2],
        /// Digest of the resolved faces (file hashes and collection indices) or fallback source.
        source: [u8; 32],
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub enum Kind {
    Mask,
    /// Straight-alpha RGBA8, colour channels in the painter's colour space.
    Colour,
}

impl Kind {
    fn channels(self) -> usize {
        match self {
            Self::Mask => 1,
            Self::Colour => 4,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub struct GlyphKey {
    pub strike: Strike,
    pub glyph: Glyph,
    pub subpixel_x: u8,
    pub subpixel_y: u8,
    /// Normalized swash coordinates in the font's axis order.
    pub variations: Box<[i16]>,
    pub synthetic_bold: bool,
    pub oblique_degrees_bits: u32,
    pub kind: Kind,
}

impl GlyphKey {
    fn valid(&self) -> bool {
        let size = f32::from_bits(self.strike.pixel_size_bits);
        let scale = f64::from_bits(self.strike.scale_bits);
        size.is_finite()
            && size > 0.0
            && scale.is_finite()
            && scale > 0.0
            && f32::from_bits(self.oblique_degrees_bits).is_finite()
            && self.variations.len() <= 64
            && match (&self.glyph, self.strike.raster_version) {
                (Glyph::Terminal { grapheme, cell, .. }, RasterVersion::Terminal(_)) => {
                    grapheme.len() <= 256 && !cell.contains(&0)
                }
                (Glyph::Font(_), RasterVersion::Page(_)) => true,
                _ => false,
            }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u16,
    pub height: u16,
    pub left: i32,
    /// Distance up from the baseline.
    pub top: i32,
    pub pixels: Box<[u8]>,
}

impl Bitmap {
    pub fn valid(&self, key: &GlyphKey) -> bool {
        self.width != 0
            && self.height != 0
            && (usize::from(self.width) * usize::from(self.height)).checked_mul(key.kind.channels())
                == Some(self.pixels.len())
            && match key.glyph {
                Glyph::Terminal { cell, .. } => cell == [self.width, self.height],
                Glyph::Font(_) => true,
            }
    }
}

pub trait Rasterizer {
    /// `None` means there is no image (including empty outlines).
    fn rasterize(&mut self, key: &GlyphKey) -> Option<Bitmap>;
}

impl<F: FnMut(&GlyphKey) -> Option<Bitmap>> Rasterizer for F {
    fn rasterize(&mut self, key: &GlyphKey) -> Option<Bitmap> {
        self(key)
    }
}

#[cfg(test)]
mod tests;
