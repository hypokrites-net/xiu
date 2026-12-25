//! Where the shell's glyphs come from. Every cell of the grid is drawn as a box the size of the cell (two cells for a wide character) in which a
//! [`GlyphSource`] draws the grapheme, centred across and on the line's baseline. So each
//! character lands exactly on the grid whatever font it came from, CJK and Latin alike, and the
//! cursor's column is always where the character is drawn.
//!
//! They come from a [`Layered`] source: the grid's font first, drawn by cosmic-text and
//! swash (`fonts.rs`) on the same baseline for every glyph, and a fallback for what it lacks. The
//! font is the system's grid font, with cosmic-text's own fallback for other scripts, and the
//! fallback is Xiu's missing box ([`MissingBoxes`]).

use xiu_draw::outline::Outline;
use xiu_glyphs::{Bitmap, Glyph, GlyphKey, Kind, RasterVersion, Strike, face_hash};

use crate::builtin;
use xiu_core::grid::{CellSize, Console, ConsoleStyle};

/// Version of terminal bitmaps in the shared glyph cache. Bump for changes to
/// font selection, face identity digests, rasterization, placement or procedural symbols.
pub const TERMINAL_RASTER_VERSION: u32 = 5;

/// The face requested by the terminal pen. A source with no matching face draws Regular.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum Face {
    #[default]
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

/// What draws one grapheme into a cell's box.
pub trait GlyphSource {
    /// The size of one cell at the current scale, in physical pixels.
    fn cell(&self) -> CellSize;
    /// Sets the monitor's scale factor (the text's size follows it).
    fn set_scale(&mut self, scale: f64);
    /// Measure the active console at the given scale. Fixed test sources need
    /// only support changes of scale.
    fn set_console(&mut self, _console: &Console, scale: f64) {
        self.set_scale(scale);
    }
    /// Draws `grapheme` into a box of `width` x `height` pixels: one coverage byte per pixel,
    /// row by row (`width * height` bytes; what is not drawn is 0).
    fn rasterize(&mut self, grapheme: &str, width: u16, height: u16) -> Vec<u8>;
    fn rasterize_for(&mut self, grapheme: &str, width: u16, height: u16, _face: Face) -> Vec<u8> {
        self.rasterize(grapheme, width, height)
    }
    /// The current terminal sources provide masks. An RGBA source overrides this
    /// and draw_bitmap together, so lookup also selects the right atlas on a hit.
    fn kind(&self, _grapheme: &str) -> Kind {
        Kind::Mask
    }

    fn draw_bitmap(&mut self, grapheme: &str, width: u16, height: u16) -> Bitmap {
        let data = self.rasterize(grapheme, width, height);
        mask_bitmap(data, width, height)
    }
    fn draw_bitmap_for(&mut self, grapheme: &str, width: u16, height: u16, _face: Face) -> Bitmap {
        self.draw_bitmap(grapheme, width, height)
    }

    /// The grapheme's outline in the same box, where it has one that fills the box as its bitmap
    /// does: x to the right, y down, in the box's pixels. None for what is drawn from its bitmap
    /// at every size (a colour emoji, a letter of a bitmap font, a hollow box).
    fn outline_for(
        &mut self,
        _grapheme: &str,
        _width: u16,
        _height: u16,
        _face: Face,
    ) -> Option<Outline> {
        None
    }

    /// Budget source decisions for the visible grid before a changed frame.
    fn prepare_cells(&mut self, _cells: usize) {}

    /// Stable identity of the grid, including the collection face index.
    fn grid_face(&self) -> ([u8; 32], u32) {
        (face_hash(std::any::type_name::<Self>().as_bytes()), 0)
    }
    /// Identity of the sources selected for this grapheme at the current scale.
    fn source(&mut self, grapheme: &str) -> [u8; 32] {
        builtin_digest(grapheme).unwrap_or_else(|| self.grid_face().0)
    }
    fn source_for(&mut self, grapheme: &str, _face: Face) -> [u8; 32] {
        self.source(grapheme)
    }
    /// The fonts it draws with, for the log.
    fn describe(&self) -> String;
}

/// A font that may lack a grapheme: the grid's font drawn by cosmic-text (`fonts.rs`).
pub trait FontSource {
    /// The size of one cell at the current scale, in physical pixels.
    fn cell(&self) -> CellSize;
    /// Sets the monitor's scale factor.
    fn set_scale(&mut self, scale: f64);
    fn set_console(&mut self, _console: &Console, scale: f64) {
        self.set_scale(scale);
    }
    fn grid_face(&self) -> ([u8; 32], u32);
    fn source(&mut self, grapheme: &str) -> Option<[u8; 32]>;
    fn source_for(&mut self, grapheme: &str, _face: Face) -> Option<[u8; 32]> {
        self.source(grapheme)
    }
    /// The grid font's baseline from the top of a cell, in pixels: every glyph sits on it.
    fn baseline(&self) -> i32;
    /// `grapheme` drawn into a box of `width` x `height` pixels, or None when no font it holds
    /// has it (a blank grapheme is drawn: as nothing).
    fn draw(&mut self, grapheme: &str, width: u16, height: u16) -> Option<Vec<u8>>;
    fn draw_for(
        &mut self,
        grapheme: &str,
        width: u16,
        height: u16,
        _face: Face,
    ) -> Option<Vec<u8>> {
        self.draw(grapheme, width, height)
    }
    /// The outline of what [`FontSource::draw_for`] draws, where the font gives one: see
    /// [`GlyphSource::outline_for`].
    fn outline_for(
        &mut self,
        _grapheme: &str,
        _width: u16,
        _height: u16,
        _face: Face,
    ) -> Option<Outline> {
        None
    }
    fn describe(&self) -> String;
}

/// What draws the graphemes a [`FontSource`] lacks, on the font's baseline when there is one.
pub trait Fallback: GlyphSource {
    /// The baseline to draw on (the font's), or None for the fallback's own.
    fn set_baseline(&mut self, baseline: Option<i32>);
}

/// The grid's font where it has the grapheme, the fallback for the rest (and for everything when
/// there is no font). The cell is the font's when there is
/// one, and the fallback draws on the font's baseline.
pub struct Layered<F, B> {
    font: Option<F>,
    fallback: B,
    /// Bounded memo of shaping decisions. Warm validation and frame preparation use the same decision.
    resolved: SourceMemo,
}

type Decisions = std::collections::HashMap<Box<[u8]>, [u8; 32]>;

struct SourceMemo {
    recent: Decisions,
    previous: Decisions,
    cells: usize,
}

impl Default for SourceMemo {
    fn default() -> Self {
        Self {
            recent: Decisions::new(),
            previous: Decisions::new(),
            cells: 128,
        }
    }
}

impl SourceMemo {
    fn resolve(
        &mut self,
        grapheme: &str,
        face: Face,
        shape: impl FnOnce() -> [u8; 32],
    ) -> [u8; 32] {
        // Keep a borrowed UTF-8 slice for the regular face. 0xff cannot begin UTF-8,
        // so tagged labels and bounded long-label digests stay disjoint from regular keys.
        let mut tagged = [0; 258];
        tagged[0] = 0xff;
        tagged[1] = face as u8;
        let key = if grapheme.len() > 256 {
            tagged[1] |= 0x80;
            tagged[2..34].copy_from_slice(&face_hash(grapheme.as_bytes()));
            &tagged[..34]
        } else if face == Face::Regular {
            grapheme.as_bytes()
        } else {
            tagged[2..2 + grapheme.len()].copy_from_slice(grapheme.as_bytes());
            &tagged[..2 + grapheme.len()]
        };
        if let Some(&source) = self.recent.get(key) {
            return source;
        }
        let previous = self.previous.remove_entry(key);
        if self.recent.len() >= self.cells {
            self.previous.clear();
            std::mem::swap(&mut self.recent, &mut self.previous);
        }
        let (label, source) = previous.unwrap_or_else(|| (key.into(), shape()));
        self.recent.insert(label, source);
        source
    }

    fn prepare_cells(&mut self, cells: usize) {
        // Keep the preceding prepare (including warm validation) available as
        // the new grid is walked. Decisions unused for two prepares fall out.
        // Clear and swap instead of taking so both maps keep their backing allocations.
        self.previous.clear();
        std::mem::swap(&mut self.recent, &mut self.previous);
        self.cells = cells.max(1);
    }
}

impl<F: FontSource, B: Fallback> Layered<F, B> {
    pub fn new(font: Option<F>, mut fallback: B) -> Self {
        fallback.set_baseline(font.as_ref().map(FontSource::baseline));
        Layered {
            font,
            fallback,
            resolved: Default::default(),
        }
    }

    /// Whether the grid's font is there (or only the fallback).
    pub fn has_font(&self) -> bool {
        self.font.is_some()
    }

    /// The grid's font, when there is one.
    pub fn font(&self) -> Option<&F> {
        self.font.as_ref()
    }

    pub fn font_mut(&mut self) -> Option<&mut F> {
        self.resolved = SourceMemo::default();
        self.font.as_mut()
    }
}

impl<F: FontSource, B: Fallback> GlyphSource for Layered<F, B> {
    fn grid_face(&self) -> ([u8; 32], u32) {
        self.font
            .as_ref()
            .map_or_else(|| self.fallback.grid_face(), FontSource::grid_face)
    }
    fn source(&mut self, grapheme: &str) -> [u8; 32] {
        // Native warm-pack validation asks for the regular source before the painter exists.
        builtin_digest(grapheme).unwrap_or_else(|| self.source_for(grapheme, Face::Regular))
    }
    fn source_for(&mut self, grapheme: &str, face: Face) -> [u8; 32] {
        self.resolved.resolve(grapheme, face, || {
            self.font
                .as_mut()
                .and_then(|f| f.source_for(grapheme, face))
                .unwrap_or_else(|| self.fallback.source_for(grapheme, face))
        })
    }

    fn prepare_cells(&mut self, cells: usize) {
        self.resolved.prepare_cells(cells);
    }
    fn cell(&self) -> CellSize {
        match &self.font {
            Some(font) => font.cell(),
            None => self.fallback.cell(),
        }
    }

    fn set_scale(&mut self, scale: f64) {
        self.set_console(&Console::default(), scale);
    }

    fn set_console(&mut self, console: &Console, scale: f64) {
        self.resolved = SourceMemo::default();
        if let Some(font) = &mut self.font {
            font.set_console(console, scale);
        }
        self.fallback.set_console(console, scale);
        self.fallback
            .set_baseline(self.font.as_ref().map(FontSource::baseline));
    }

    fn rasterize(&mut self, grapheme: &str, width: u16, height: u16) -> Vec<u8> {
        self.rasterize_for(grapheme, width, height, Face::Regular)
    }
    fn rasterize_for(&mut self, grapheme: &str, width: u16, height: u16, face: Face) -> Vec<u8> {
        if let Some(font) = &mut self.font
            && let Some(coverage) = font.draw_for(grapheme, width, height, face)
        {
            return coverage;
        }
        self.fallback.rasterize_for(grapheme, width, height, face)
    }
    fn draw_bitmap_for(&mut self, grapheme: &str, width: u16, height: u16, face: Face) -> Bitmap {
        mask_bitmap(
            self.rasterize_for(grapheme, width, height, face),
            width,
            height,
        )
    }
    fn outline_for(
        &mut self,
        grapheme: &str,
        width: u16,
        height: u16,
        face: Face,
    ) -> Option<Outline> {
        // only the font has outlines: what the fallback draws is a bitmap
        self.font
            .as_mut()?
            .outline_for(grapheme, width, height, face)
    }

    fn describe(&self) -> String {
        match &self.font {
            Some(font) => format!(
                "{}; for what it lacks, {}",
                font.describe(),
                self.fallback.describe()
            ),
            None => self.fallback.describe(),
        }
    }
}

/// The fallback: Xiu's missing box for a grapheme no font has (a blank one is nothing).
#[derive(Debug)]
pub struct MissingBoxes {
    font_px: f32,
    cell: CellSize,
}

impl MissingBoxes {
    pub fn new(scale: f64) -> Self {
        let mut boxes = MissingBoxes {
            font_px: 0.0,
            cell: CellSize {
                width: 1,
                height: 1,
            },
        };
        boxes.set_scale(scale);
        boxes
    }
}

impl GlyphSource for MissingBoxes {
    fn cell(&self) -> CellSize {
        self.cell
    }

    fn set_scale(&mut self, scale: f64) {
        self.set_console(&Console::default(), scale);
    }

    fn set_console(&mut self, console: &Console, scale: f64) {
        self.font_px = console.font_px(scale);
        self.cell = console.cell(scale, self.font_px * 0.6);
    }

    fn rasterize(&mut self, grapheme: &str, width: u16, height: u16) -> Vec<u8> {
        if grapheme.trim().is_empty() {
            return vec![0; usize::from(width) * usize::from(height)];
        }
        if let Some(mask) = powerline(grapheme, width, height) {
            return mask;
        }
        log::debug!("no font draws {grapheme:?}: a hollow box instead");
        missing_box(width, height, missing_line(self.font_px))
    }

    fn describe(&self) -> String {
        "a hollow box".into()
    }
}

impl Fallback for MissingBoxes {
    fn set_baseline(&mut self, _baseline: Option<i32>) {}
}

/// The missing box's line at a text size of `font_px`: a 14th of it, at least one pixel.
pub fn missing_line(font_px: f32) -> u16 {
    (font_px / 14.0).round().max(1.0) as u16
}

pub(crate) fn strike(source: &dyn GlyphSource, scale: f64) -> Strike {
    console_strike(source, scale, &Console::default())
}

pub fn console_strike(source: &dyn GlyphSource, scale: f64, console: &Console) -> Strike {
    let (mut hash, face_index) = source.grid_face();
    // Two line heights can round to the same display box yet give different
    // baselines when the scene is rasterized at higher resolution. Keep the
    // default warm-pack identity. The terminal key already includes box width.
    if console.style.line_height != ConsoleStyle::default().line_height {
        let mut tagged = [0; 34];
        tagged[..32].copy_from_slice(&hash);
        tagged[32..].copy_from_slice(&console.style.line_height.to_le_bytes());
        hash = face_hash(&tagged);
    }
    Strike {
        raster_version: RasterVersion::Terminal(TERMINAL_RASTER_VERSION),
        face_hash: hash,
        face_index,
        pixel_size_bits: console.font_px(scale).to_bits(),
        scale_bits: scale.to_bits(),
    }
}

pub(crate) fn terminal_key(
    strike: Strike,
    grapheme: &str,
    cell: [u16; 2],
    source: [u8; 32],
) -> GlyphKey {
    // Very long combining sequences still draw exactly. Keep their atlas keys bounded.
    // An empty label denotes a digest-only key and cannot be selected for preload.
    let (label, source) = if grapheme.len() > 256 {
        let mut signature = [0; 64];
        signature[..32].copy_from_slice(&source);
        signature[32..].copy_from_slice(&face_hash(grapheme.as_bytes()));
        ("", face_hash(&signature))
    } else {
        (grapheme, source)
    };
    GlyphKey {
        strike,
        glyph: Glyph::Terminal {
            grapheme: label.into(),
            cell,
            source,
        },
        kind: Kind::Mask,
        subpixel_x: 0,
        subpixel_y: 0,
        variations: Box::default(),
        synthetic_bold: false,
        oblique_degrees_bits: 0,
    }
}

fn builtin_digest(grapheme: &str) -> Option<[u8; 32]> {
    static DIGEST: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    builtin::character(grapheme).map(|_| *DIGEST.get_or_init(|| face_hash(b"xiu-builtin-v1")))
}

/// Select the atlas kind and bitmap identity before consulting any font or fallback.
pub fn key_for(
    source: &mut dyn GlyphSource,
    strike: Strike,
    grapheme: &str,
    cell: [u16; 2],
    face: Face,
) -> GlyphKey {
    if let Some(digest) = builtin_digest(grapheme) {
        return terminal_key(strike, grapheme, cell, digest);
    }
    let mut key = terminal_key(strike, grapheme, cell, source.source_for(grapheme, face));
    key.kind = source.kind(grapheme);
    key
}

#[cfg(all(test, feature = "page"))]
pub(crate) fn bitmap(
    source: &mut dyn GlyphSource,
    grapheme: &str,
    key: &GlyphKey,
) -> Option<Bitmap> {
    bitmap_for(source, grapheme, key, Face::Regular)
}

pub fn bitmap_for(
    source: &mut dyn GlyphSource,
    grapheme: &str,
    key: &GlyphKey,
    face: Face,
) -> Option<Bitmap> {
    let Glyph::Terminal {
        cell: [width, height],
        ..
    } = &key.glyph
    else {
        return None;
    };
    let (width, height) = (*width, *height);
    if let Some(ch) = builtin::character(grapheme) {
        let scale = f64::from_bits(key.strike.scale_bits);
        return Some(mask_bitmap(
            builtin::coverage(ch, width, height, scale)?,
            width,
            height,
        ));
    }
    Some(source.draw_bitmap_for(grapheme, width, height, face))
}

/// The outline of the letter [`bitmap_for`] draws in a cell of `cell` pixels, where it has one.
/// The signs Xiu draws itself (lines, blocks, the Powerline arrows) have none: they are made to
/// fill their boxes to the pixel, and their bitmaps join at every size.
pub fn outline_for(
    source: &mut dyn GlyphSource,
    grapheme: &str,
    [width, height]: [u16; 2],
    face: Face,
) -> Option<Outline> {
    if builtin::character(grapheme).is_some() {
        return None;
    }
    source.outline_for(grapheme, width, height, face)
}

fn mask_bitmap(data: Vec<u8>, width: u16, height: u16) -> Bitmap {
    Bitmap {
        width,
        height,
        left: 0,
        top: 0,
        pixels: fit_coverage(data, width, height).into(),
    }
}

/// A box with every pixel covered.
pub fn solid(width: u16, height: u16) -> Vec<u8> {
    vec![255; usize::from(width) * usize::from(height)]
}

pub(crate) fn is_powerline(text: &str) -> bool {
    matches!(text, "\u{e0a0}" | "\u{e0a1}" | "\u{e0a2}")
}

/// Branch, line number and lock pictograms.
/// Called only after the available fonts have missed the grapheme.
pub fn powerline(grapheme: &str, width: u16, height: u16) -> Option<Vec<u8>> {
    // Each byte describes one row of an original eight-pixel pictogram.
    let rows: [u8; 8] = match grapheme {
        "\u{e0a0}" => [0x60, 0x60, 0x26, 0x26, 0x2c, 0x38, 0x60, 0x60],
        "\u{e0a1}" => [0, 0x88, 0x88, 0x8e, 0x8a, 0xea, 0, 0],
        "\u{e0a2}" => [0x18, 0x24, 0x24, 0x7e, 0x7e, 0x66, 0x7e, 0],
        _ => return None,
    };
    let (w, h) = (usize::from(width), usize::from(height));
    let mut pixels = vec![0; w * h];
    for y in 0..h {
        for x in 0..w {
            if rows[y * 8 / h] & (0x80 >> (x * 8 / w)) != 0 {
                pixels[y * w + x] = 255;
            }
        }
    }
    Some(pixels)
}

/// What is drawn for a character no font has: a hollow box inset in the cell, its lines `line`
/// pixels thick, so a missing glyph is seen as missing rather than as a blank.
pub fn missing_box(width: u16, height: u16, line: u16) -> Vec<u8> {
    let (w, h) = (usize::from(width), usize::from(height));
    let mut out = vec![0; w * h];
    let line = usize::from(line.max(1));
    // inset by a sixth of the box across and a fifth down
    let (x0, y0) = (w / 6, h / 5);
    let (x1, y1) = (w.saturating_sub(w / 6), h.saturating_sub(h / 5));
    if x1 <= x0 + 2 * line || y1 <= y0 + 2 * line {
        return out;
    }
    for y in y0..y1 {
        for x in x0..x1 {
            let edge = x < x0 + line || x >= x1 - line || y < y0 + line || y >= y1 - line;
            if edge {
                out[y * w + x] = 255;
            }
        }
    }
    out
}

/// `data` made exactly `width * height` bytes (a source that gave too few or too many).
pub fn fit_coverage(mut data: Vec<u8>, width: u16, height: u16) -> Vec<u8> {
    data.resize(usize::from(width) * usize::from(height), 0);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regular_terminal_keys_differ_from_version_four_only_by_raster_version() {
        let mut source = Layered::new(Some(StubFont::default()), MissingBoxes::new(1.));
        let old_strike = Strike {
            raster_version: RasterVersion::Terminal(4),
            face_hash: [0; 32],
            face_index: 0,
            pixel_size_bits: xiu_core::grid::font_px(1.).to_bits(),
            scale_bits: 1f64.to_bits(),
        };
        let long = "a".to_owned() + &"\u{301}".repeat(150);
        for (g, cell) in [
            ("a", [8, 16]),
            ("a\u{301}", [8, 16]),
            ("修", [16, 16]),
            ("\u{e0a0}", [8, 16]),
            ("\u{e0a1}", [8, 16]),
            ("\u{e0a2}", [8, 16]),
            (&long, [8, 16]),
        ] {
            let base_source = [0u8; 32]; // StubFont::source, before terminal faces.
            let (label, digest) = if g.len() > 256 {
                let mut bytes = [0; 64];
                bytes[..32].copy_from_slice(&base_source);
                bytes[32..].copy_from_slice(&face_hash(g.as_bytes()));
                ("", face_hash(&bytes))
            } else {
                (g, base_source)
            };
            let mut old = GlyphKey {
                strike: old_strike,
                glyph: Glyph::Terminal {
                    grapheme: label.into(),
                    cell,
                    source: digest,
                },
                kind: Kind::Mask,
                subpixel_x: 0,
                subpixel_y: 0,
                variations: Box::default(),
                synthetic_bold: false,
                oblique_degrees_bits: 0,
            };
            let strike = strike(&source, 1.);
            let current = key_for(&mut source, strike, g, cell, Face::Regular);
            assert_ne!(current, old);
            old.strike.raster_version = strike.raster_version;
            assert_eq!(current, old);
        }
    }

    #[test]
    fn requested_face_reaches_the_bitmap_and_key_only_when_supplied() {
        let key = |s: &mut dyn GlyphSource, f| {
            terminal_key(strike(s, 1.), "a", [2; 2], s.source_for("a", f))
        };
        let mut plain = MissingBoxes::new(1.);
        assert_eq!(key(&mut plain, Face::Bold), key(&mut plain, Face::Regular));
        let mut supplied = Layered::new(
            Some(StubFont {
                bold: true,
                has: &["a"],
                ..Default::default()
            }),
            MissingBoxes::new(1.),
        );
        let regular = key(&mut supplied, Face::Regular);
        let bold = key(&mut supplied, Face::Bold);
        assert_ne!(bold, regular);
        assert_eq!(key(&mut supplied, Face::Italic), regular);
        for (face, key, ink) in [(Face::Bold, bold, 255), (Face::Regular, regular, b'a')] {
            let image = bitmap_for(&mut supplied, "a", &key, face).unwrap();
            assert_eq!(image.pixels.as_ref(), &[ink; 4]);
        }
    }

    #[test]
    fn grapheme_keys_keep_the_text_after_65535_distinct_cells() {
        let s = strike(&MissingBoxes::new(1.), 1.);
        let key = |text: &str| terminal_key(s, text, [8, 16], [0; 32]);
        for i in 0..70_000 {
            let text = i.to_string();
            assert!(
                matches!(key(&text).glyph, Glyph::Terminal {grapheme, ..} if *grapheme == text)
            );
        }
        assert_ne!(key("修"), key("�"));
        let long = "a".to_owned() + &"\u{301}".repeat(200);
        assert_ne!(key(&long), key(&(long + "\u{302}")));
    }

    #[test]
    fn a_missing_glyph_is_a_hollow_box() {
        let b = missing_box(12, 20, 1);
        assert_eq!(b.len(), 240);
        let at = |x: usize, y: usize| b[y * 12 + x];
        // the box runs from (2, 4) to (9, 15): its corners and sides drawn, its middle and outside empty
        for (x, y) in [(2, 4), (9, 15), (5, 4), (5, 15), (2, 10), (9, 10)] {
            assert_eq!(at(x, y), 255, "{x}, {y}");
        }
        assert_eq!(at(5, 10), 0);
        assert_eq!(at(0, 0), 0);
        assert_eq!(at(11, 19), 0);
        // too small for a box: nothing, never a panic
        assert!(missing_box(2, 2, 1).iter().all(|&c| c == 0));
        assert!(missing_box(0, 0, 1).is_empty());
    }

    #[test]
    fn powerline_pictograms_defer_to_an_installed_glyph() {
        let icons = ["\u{e0a0}", "\u{e0a1}", "\u{e0a2}"].map(|s| powerline(s, 8, 8).unwrap());
        assert_eq!(
            icons.iter().collect::<std::collections::HashSet<_>>().len(),
            3
        );
        assert!(
            icons
                .iter()
                .all(|image| image.contains(&255) && image.contains(&0))
        );
        let mut source = Layered::new(
            Some(StubFont {
                has: &["\u{e0a0}"],
                scale: 1.0,
                ..Default::default()
            }),
            MissingBoxes::new(1.0),
        );
        assert_eq!(source.rasterize("\u{e0a0}", 5, 5), vec![0xee; 25]);
        for (g, icon) in [("\u{e0a1}", &icons[1]), ("\u{e0a2}", &icons[2])] {
            assert_eq!(&source.rasterize(g, 8, 8), icon);
        }
    }

    #[test]
    fn builtin_key_and_bitmap_bypass_fonts_and_fallback() {
        let mut native = Layered::new(Some(StubFont::default()), MissingBoxes::new(1.));
        let mut fallback = StubFallback::default();
        for source in [&mut native as &mut dyn GlyphSource, &mut fallback] {
            let strike = strike(source, 1.5);
            for (start, end) in [(0x2500, 0x259f), (0x2800, 0x28ff), (0xe0b0, 0xe0bf)] {
                for code in start..=end {
                    let ch = char::from_u32(code).unwrap();
                    let g = ch.to_string();
                    let key = key_for(source, strike, &g, [11, 19], Face::Bold);
                    assert_eq!(
                        key,
                        terminal_key(strike, &g, [11, 19], face_hash(b"xiu-builtin-v1"))
                    );
                    assert_eq!(
                        bitmap_for(source, &g, &key, Face::Bold)
                            .unwrap()
                            .pixels
                            .as_ref(),
                        &builtin::coverage(ch, 11, 19, 1.5).unwrap()[..]
                    );
                    // The native warm validator must recognize exactly this source on restart.
                    assert_eq!(source.source(&g), face_hash(b"xiu-builtin-v1"));
                }
            }
        }
        assert_eq!(native.font().unwrap().shapes, 0);
        assert!(fallback.drew.is_empty());
        assert_eq!(fallback.kinds.get(), 0);
        let strike = strike(&native, 1.);
        for g in ["\u{e0a0}", "\u{e0a1}", "\u{e0a2}", "─\u{301}"] {
            let key = key_for(&mut native, strike, g, [11, 19], Face::Regular);
            assert_eq!(key, terminal_key(strike, g, [11, 19], [0; 32]));
        }
        assert_eq!(native.font().unwrap().shapes, 4);
    }

    /// A font with the graphemes `has`, each drawn as its first byte everywhere; its baseline 20.
    #[derive(Default)]
    struct StubFont {
        shapes: usize,
        has: &'static [&'static str],
        scale: f64,
        bold: bool,
    }

    impl FontSource for StubFont {
        fn grid_face(&self) -> ([u8; 32], u32) {
            ([0; 32], 0)
        }
        fn source(&mut self, _: &str) -> Option<[u8; 32]> {
            self.shapes += 1;
            Some([0; 32])
        }
        fn source_for(&mut self, g: &str, face: Face) -> Option<[u8; 32]> {
            if self.bold && face == Face::Bold {
                Some([1; 32])
            } else {
                self.source(g)
            }
        }
        fn cell(&self) -> CellSize {
            CellSize {
                width: (10.0 * self.scale) as u32,
                height: 26,
            }
        }
        fn set_scale(&mut self, scale: f64) {
            self.scale = scale;
        }
        fn baseline(&self) -> i32 {
            (16.0 * self.scale) as i32
        }
        fn draw(&mut self, grapheme: &str, width: u16, height: u16) -> Option<Vec<u8>> {
            self.has
                .contains(&grapheme)
                .then(|| vec![grapheme.as_bytes()[0]; usize::from(width) * usize::from(height)])
        }
        fn draw_for(
            &mut self,
            grapheme: &str,
            width: u16,
            height: u16,
            face: Face,
        ) -> Option<Vec<u8>> {
            if self.bold && face == Face::Bold {
                Some(vec![255; usize::from(width) * usize::from(height)])
            } else {
                self.draw(grapheme, width, height)
            }
        }
        fn describe(&self) -> String {
            "the stub font".into()
        }
    }

    #[test]
    fn two_prepares_of_a_large_grid_resolve_each_source_once() {
        let mut glyphs = Layered::new(Some(StubFont::default()), MissingBoxes::new(2.));
        let mut grid: Vec<_> = (0x4e00..0x5400)
            .map(|n| char::from_u32(n).unwrap().to_string())
            .collect();
        grid.push("a".to_owned() + &"\u{301}".repeat(200));
        for _ in 0..2 {
            glyphs.prepare_cells(grid.len() * 2);
            for g in &grid {
                glyphs.source(g);
            }
        }
        assert_eq!(glyphs.font().unwrap().shapes, grid.len());
    }

    #[test]
    fn prepare_cells_reuses_memo_backing_allocation() {
        // The memo itself: the stub font's grid covers ASCII, so `Layered::source`
        // would never reach it.
        let mut memo = SourceMemo::default();
        let chars: Vec<String> = (b'!'..=b'~').map(|b| char::from(b).to_string()).collect();
        let mut shapes = 0;
        for _ in 0..2 {
            memo.prepare_cells(chars.len());
            for g in &chars {
                memo.resolve(g, Face::Regular, || {
                    shapes += 1;
                    [0; 32]
                });
            }
        }
        assert_eq!(
            shapes,
            chars.len(),
            "the second walk is served from the memo"
        );
        // After two walks, `previous` held the first walk's entries and was emptied
        // by the second; its allocation must come back as the new `recent` (with
        // `std::mem::take` the new `recent` starts at capacity 0).
        let recent_cap = memo.recent.capacity();
        memo.prepare_cells(chars.len());
        assert!(memo.recent.is_empty());
        // Removals leave tombstones that `capacity()` counts against, so only
        // "kept an allocation" is asserted: `take` would leave capacity 0.
        assert!(memo.recent.capacity() > 0);
        assert_eq!(memo.previous.capacity(), recent_cap);
        assert_eq!(memo.previous.len(), chars.len());
    }

    /// A fallback as the selection sees it: 7 everywhere, and the baseline it was given.
    #[derive(Default)]
    struct StubFallback {
        baseline: Option<Option<i32>>,
        drew: Vec<String>,
        kinds: std::cell::Cell<usize>,
    }

    impl GlyphSource for StubFallback {
        fn kind(&self, _: &str) -> Kind {
            self.kinds.set(self.kinds.get() + 1);
            Kind::Mask
        }
        fn cell(&self) -> CellSize {
            CellSize {
                width: 11,
                height: 25,
            }
        }
        fn set_scale(&mut self, _scale: f64) {}
        fn rasterize(&mut self, grapheme: &str, width: u16, height: u16) -> Vec<u8> {
            self.drew.push(grapheme.into());
            vec![7; usize::from(width) * usize::from(height)]
        }
        fn describe(&self) -> String {
            "the stub fallback".into()
        }
    }

    impl Fallback for StubFallback {
        fn set_baseline(&mut self, baseline: Option<i32>) {
            self.baseline = Some(baseline);
        }
    }

    #[test]
    fn the_font_draws_what_it_has_and_the_fallback_the_rest_on_its_baseline() {
        let font = StubFont {
            has: &["a", "0", " "],
            scale: 1.25,
            ..Default::default()
        };
        let mut glyphs = Layered::new(Some(font), StubFallback::default());
        assert!(glyphs.has_font());
        // the font's cell, and its baseline handed to the fallback
        assert_eq!(
            glyphs.cell(),
            CellSize {
                width: 12,
                height: 26
            }
        );
        assert_eq!(glyphs.fallback.baseline, Some(Some(20)));
        assert_eq!(glyphs.rasterize("a", 2, 2), vec![b'a'; 4]);
        // 修, an emoji, an unassigned code point: not in the font, so the fallback's
        assert_eq!(glyphs.rasterize("修", 2, 2), vec![7; 4]);
        assert_eq!(glyphs.rasterize("🙂", 2, 2), vec![7; 4]);
        assert_eq!(glyphs.rasterize("\u{0378}", 2, 2), vec![7; 4]);
        assert_eq!(glyphs.fallback.drew, ["修", "🙂", "\u{0378}"]);
        // a new scale: the font's new baseline goes to the fallback too
        glyphs.set_scale(2.0);
        assert_eq!(
            glyphs.cell(),
            CellSize {
                width: 20,
                height: 26
            }
        );
        assert_eq!(glyphs.fallback.baseline, Some(Some(32)));
        assert!(
            glyphs
                .describe()
                .starts_with("the stub font; for what it lacks")
        );
    }

    #[test]
    fn without_a_font_the_fallback_draws_everything_on_its_own_baseline() {
        let mut glyphs: Layered<StubFont, StubFallback> =
            Layered::new(None, StubFallback::default());
        assert!(!glyphs.has_font());
        assert_eq!(
            glyphs.cell(),
            CellSize {
                width: 11,
                height: 25
            }
        );
        assert_eq!(glyphs.fallback.baseline, Some(None));
        assert_eq!(glyphs.rasterize("a", 1, 1), vec![7]);
        glyphs.set_scale(2.0);
        assert_eq!(glyphs.fallback.baseline, Some(None));
        assert_eq!(glyphs.describe(), "the stub fallback");
    }

    #[test]
    fn natively_what_no_font_has_is_the_missing_box_and_a_blank_is_nothing() {
        let font = StubFont {
            has: &["a"],
            scale: 1.0,
            ..Default::default()
        };
        let mut glyphs = Layered::new(Some(font), MissingBoxes::new(1.25));
        assert_eq!(glyphs.rasterize("a", 12, 20), vec![b'a'; 240]);
        assert_eq!(glyphs.rasterize("\u{0378}", 12, 20), missing_box(12, 20, 1));
        assert_eq!(glyphs.rasterize(" ", 12, 20), vec![0; 240]);
        // its line: a 14th of the text's size
        assert_eq!(missing_line(20.0), 1);
        assert_eq!(missing_line(32.0), 2);
        assert_eq!(missing_line(5.0), 1);
    }

    #[test]
    fn coverage_is_always_the_box_s_size() {
        assert_eq!(fit_coverage(vec![1, 2, 3], 2, 2), vec![1, 2, 3, 0]);
        assert_eq!(fit_coverage(vec![1; 9], 2, 2), vec![1; 4]);
        assert_eq!(solid(3, 2), vec![255; 6]);
    }
}
