//! The grid's glyphs drawn from a font file with cosmic-text and swash.
//!
//! The fonts are this computer's own: the grid's font is the first monospace family the
//! system has from one preference list per OS ([`monospace_preferences`]: Cascadia Mono or
//! Consolas on Windows; DejaVu Sans Mono, Noto Sans Mono or Liberation Mono on Linux); a
//! character it lacks comes from cosmic-text's fallback for its script. Multi-scalar cells
//! are shaped in one face, including any combining marks. A cluster no font can draw gets
//! one hollow box ([`system_glyphs`]).
//! A profile can select another family by matching a name in the same database.
//! An unavailable name keeps the platform default.
//!
//! The grid baseline is measured once per scale ([`FontSource::baseline`]). Fallback ink
//! that would be clipped is fitted as a unit, moving off that baseline only if necessary.

use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, SwashContent};
use cosmic_text::{fontdb, harfrust, skrifa};
use xiu_core::grid::{CellSize, Console, FONT_PX};
use xiu_draw::outline::{Outline, Path};

use crate::glyphs::{Face, FontSource};
use crate::glyphs::{Layered, MissingBoxes};

/// The OS whose fonts are asked for: the one Xiu runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontOs {
    Windows,
    /// Linux, and any other OS.
    Unix,
}

impl FontOs {
    /// The OS this build runs on.
    pub fn native() -> Self {
        if cfg!(windows) {
            FontOs::Windows
        } else {
            FontOs::Unix
        }
    }
}

/// The monospace families the grid's font is picked from, in order, on `os`.
pub fn monospace_preferences(os: FontOs) -> &'static [&'static str] {
    match os {
        FontOs::Windows => &["Cascadia Mono", "Consolas", "Lucida Console", "Courier New"],
        FontOs::Unix => &[
            "DejaVu Sans Mono",
            "Noto Sans Mono",
            "Liberation Mono",
            "Ubuntu Mono",
        ],
    }
}

/// The first of `preferences` among the `available` family names (compared without case).
pub fn pick_family<'a>(
    preferences: &[&'a str],
    available: impl IntoIterator<Item = String>,
) -> Option<&'a str> {
    let available: Vec<String> = available
        .into_iter()
        .map(|f| f.to_ascii_lowercase())
        .collect();
    preferences
        .iter()
        .copied()
        .find(|p| available.iter().any(|a| *a == p.to_ascii_lowercase()))
}

/// Only real members of the requested style qualify. Prefer the nominal weight and
/// an italic face over an oblique face of the same weight.
fn face_score(face: Face, weight: fontdb::Weight, style: fontdb::Style) -> Option<(u16, bool)> {
    let bold = matches!(face, Face::Bold | Face::BoldItalic);
    let italic = matches!(face, Face::Italic | Face::BoldItalic);
    (bold == (weight.0 >= 600) && italic == (style != fontdb::Style::Normal)).then_some((
        weight.0.abs_diff(if bold { 700 } else { 400 }),
        style == fontdb::Style::Oblique,
    ))
}

/// Multi-scalar grid cells are shaped with one face at a time. Keep the
/// positions in font units so the same choice can serve any cell width.
struct Cluster {
    id: fontdb::ID,
    face: Face,
    weight: fontdb::Weight,
    units: f32,
    glyphs: Box<[(u16, harfrust::GlyphPosition)]>,
}

const CLUSTERS_PER_FACE: usize = 256;
type ClusterCache = HashMap<Box<str>, Option<Arc<Cluster>>>;

fn needs_ligature(text: &str) -> bool {
    let mut chars = text.chars();
    let flag = matches!(
        (chars.next(), chars.next()),
        (
            Some('\u{1f1e6}'..='\u{1f1ff}'),
            Some('\u{1f1e6}'..='\u{1f1ff}')
        )
    );
    // ZWJ is also used for joining letters in non-emoji scripts.
    let pictographs = text.contains('\u{200d}')
        && text
            .chars()
            .any(|c| matches!(c, '\u{2600}'..='\u{27bf}' | '\u{1f000}'..='\u{1faff}'));
    flag || pictographs
        || text
            .chars()
            .any(|c| matches!(c, '\u{20e3}' | '\u{1f3fb}'..='\u{1f3ff}'))
}

impl Cluster {
    fn shape(
        font: &cosmic_text::Font,
        face: Face,
        weight: fontdb::Weight,
        text: &str,
        single: bool,
    ) -> Option<Self> {
        let mut buffer = harfrust::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        // Unconsumed joiners and selectors must never become extra spaces.
        buffer.set_flags(harfrust::BufferFlags::REMOVE_DEFAULT_IGNORABLES);
        let shaped = font.shaper().shape(buffer, &[]);
        if shaped.is_empty()
            || shaped.glyph_infos().iter().any(|g| g.glyph_id == 0)
            || (single && shaped.len() != 1)
        {
            return None;
        }
        let glyphs = shaped
            .glyph_infos()
            .iter()
            .zip(shaped.glyph_positions())
            .map(|(g, p)| (g.glyph_id as u16, *p))
            .collect();
        Some(Self {
            id: font.id(),
            face,
            weight,
            units: font.shaper().units_per_em().max(1) as f32,
            glyphs,
        })
    }
}

/// The grid's font drawn by cosmic-text and swash, and the grid's metrics at the current scale.
pub struct FontGlyphs {
    fonts: FontSystem,
    swash: SwashCache,
    /// Reusable one-line shaping buffer, resized when `font_px` changes and shared between
    /// `source` and `draw` so a cache miss shapes only once.
    shape_buffer: Buffer,
    /// Last text, requested face and actual face (a script fallback can use Regular).
    last_shaped: Option<(String, Face, Face)>,
    clusters: [ClusterCache; 4],
    default_family: Option<String>,
    console: Console,
    family: Option<String>,
    grid: Option<fontdb::ID>,
    /// Installed family members indexed by terminal face. Regular is always the metrics face.
    grid_faces: [Option<fontdb::ID>; 4],
    grid_face: ([u8; 32], u32),
    faces: HashMap<fontdb::ID, ([u8; 32], u32)>,
    powerline_faces: Vec<fontdb::ID>,
    font_px: f32,
    cell: CellSize,
    baseline: i32,
    what: &'static str,
    /// Whether each font a glyph came from has a COLR table, read once per font.
    colr: HashMap<fontdb::ID, bool>,
    /// Whether each font an outline was asked of fills its outlines and nothing else (no table
    /// of colours, of colour bitmaps or of drawings), read once per font.
    plain: HashMap<fontdb::ID, bool>,
    /// Number of `Buffer` shaping passes run (used by tests to verify single-pass shaping and
    /// the ASCII charmap fast path).
    #[cfg(test)]
    buffer_shapes: usize,
}

impl FontGlyphs {
    /// Draws with `fonts` in `family` (or its generic monospace) at `scale`; `what` names the
    /// fonts for the log.
    pub fn new(
        mut fonts: FontSystem,
        family: Option<String>,
        scale: f64,
        what: &'static str,
    ) -> Self {
        let console = Console::default();
        let px = console.font_px(scale);
        let mut shape_buffer = Buffer::new(
            &mut fonts,
            Metrics::new(px, console.cell(scale, 0.).height as f32),
        );
        shape_buffer.set_size(None, None);
        let mut glyphs = FontGlyphs {
            fonts,
            swash: SwashCache::new(),
            shape_buffer,
            last_shaped: None,
            clusters: Default::default(),
            default_family: family.clone(),
            console,
            family,
            grid: None,
            grid_faces: [None; 4],
            grid_face: (xiu_glyphs::face_hash(b"no grid face"), 0),
            faces: HashMap::new(),
            powerline_faces: Vec::new(),
            font_px: px,
            cell: CellSize {
                width: 1,
                height: 1,
            },
            baseline: 0,
            what,
            colr: HashMap::new(),
            plain: HashMap::new(),
            #[cfg(test)]
            buffer_shapes: 0,
        };
        glyphs.set_scale(scale);
        let mut mono: Vec<_> = glyphs
            .fonts
            .db()
            .faces()
            .filter(|f| {
                f.monospaced
                    && f.families.iter().any(|(name, _)| {
                        let name = name.to_ascii_lowercase();
                        !name.contains("propo")
                            && (name.contains("nerd font")
                                || name.contains("powerline")
                                || name.ends_with(" nf")
                                || name.ends_with(" pl")
                                || name.ends_with(" nfm"))
                    })
            })
            .map(|f| {
                (
                    f.style != fontdb::Style::Normal,
                    f.weight.0.abs_diff(400),
                    f.post_script_name.clone(),
                    f.id,
                )
            })
            .collect();
        mono.sort();
        glyphs.powerline_faces = mono.into_iter().map(|(_, _, _, id)| id).collect();
        glyphs
    }

    /// The font file `bytes` (a font or a collection) alone, in the family of the preference lists
    /// it holds, or else its first face's own; None when it holds no face cosmic-text can read.
    #[cfg(test)]
    pub fn from_bytes(bytes: Vec<u8>, scale: f64) -> Option<Self> {
        let mut db = fontdb::Database::new();
        db.load_font_data(bytes);
        let faces: Vec<String> = db
            .faces()
            .flat_map(|f| f.families.iter().map(|(name, _)| name.clone()))
            .collect();
        let listed = [FontOs::Windows, FontOs::Unix].map(monospace_preferences);
        let family = pick_family(&listed.concat(), faces.iter().cloned())
            .map(str::to_string)
            .or_else(|| faces.first().cloned())?;
        // the locale only steers cosmic-text's fallback, and a database of one file has none
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        Some(FontGlyphs::new(
            fonts,
            Some(family),
            scale,
            "one font alone",
        ))
    }

    /// The grid's resolved family, or None for the generic monospace fallback.
    pub fn family(&self) -> Option<&str> {
        self.family.as_deref()
    }

    /// Family names eligible for a profile, from this renderer's database.
    pub fn families(&self) -> impl Iterator<Item = &str> {
        self.fonts
            .db()
            .faces()
            .flat_map(|face| &face.families)
            .map(|(name, _)| name.as_str())
    }

    /// File of the face cosmic-text shaped for the grid's zero, for the log.
    pub fn grid_file(&self) -> Option<String> {
        let id = self.grid?;
        match &self.fonts.db().face(id)?.source {
            fontdb::Source::File(path) => Some(path.display().to_string()),
            fontdb::Source::SharedFile(path, _) => Some(path.display().to_string()),
            fontdb::Source::Binary(_) => Some("bytes in memory".into()),
        }
    }

    fn find_grid_faces(&self) -> [Option<fontdb::ID>; 4] {
        let db = self.fonts.db();
        let Some(grid) = self.grid.and_then(|id| db.face(id)) else {
            return [None; 4];
        };
        let member = |face| {
            db.faces()
                .filter(|f| {
                    f.families
                        .iter()
                        .any(|(name, _)| grid.families.iter().any(|(family, _)| family == name))
                })
                .filter_map(|f| Some((face_score(face, f.weight, f.style)?, f)))
                .min_by_key(|(score, f)| (*score, f.stretch != grid.stretch))
                .map(|(_, f)| f.id)
                .filter(|&id| id != grid.id)
        };
        [
            self.grid,
            member(Face::Bold),
            member(Face::Italic),
            member(Face::BoldItalic),
        ]
    }

    fn available_face(&self, requested: Face) -> Face {
        if self.grid_faces[requested as usize].is_some() {
            requested
        } else {
            Face::Regular
        }
    }

    fn weight(&self, face: Face) -> fontdb::Weight {
        if face != Face::Regular
            && let Some(info) =
                self.grid_faces[face as usize].and_then(|id| self.fonts.db().face(id))
        {
            return info.weight;
        }
        fontdb::Weight::NORMAL
    }

    /// Keep the resolved face with the shaped text so source validation and drawing share a pass.
    fn shape(&mut self, text: &str, face: Face) -> Face {
        if let Some((label, requested, actual)) = &self.last_shaped
            && label == text
            && *requested == face
        {
            return *actual;
        }
        let mut actual = self.available_face(face);
        self.shape_with(text, actual);
        // A script fallback may have only a regular member. Ask for its regular shape too,
        // so cosmic-text cannot synthesize a slant and the regular atlas entry is reusable.
        if actual != Face::Regular
            && self
                .shape_buffer
                .layout_runs()
                .flat_map(|run| run.glyphs)
                .any(|g| {
                    g.glyph_id == 0
                        || self.fonts.db().face(g.font_id).is_none_or(|info| {
                            face_score(actual, info.weight, info.style).is_none()
                        })
                })
        {
            actual = Face::Regular;
            self.shape_with(text, actual);
        }
        let (label, requested, resolved) = self
            .last_shaped
            .get_or_insert_with(|| (String::new(), face, actual));
        label.clear();
        label.push_str(text);
        *requested = face;
        *resolved = actual;
        actual
    }

    fn shape_with(&mut self, text: &str, face: Face) {
        let _shape = xiu_perf::span("cosmic.shape");
        let attrs = if face == Face::Regular {
            Attrs::new().family(
                self.family
                    .as_deref()
                    .map_or(Family::Monospace, Family::Name),
            )
        } else {
            let info = self
                .fonts
                .db()
                .face(self.grid_faces[face as usize].expect("installed face"))
                .expect("installed face");
            Attrs::new()
                .family(Family::Name(&info.families[0].0))
                .weight(info.weight)
                .style(info.style)
                .stretch(info.stretch)
        };
        self.shape_buffer
            .set_text(text, &attrs, Shaping::Advanced, None);
        self.shape_buffer.shape_until_scroll(&mut self.fonts, false);
        #[cfg(test)]
        {
            self.buffer_shapes += 1;
        }
    }

    fn cluster(&mut self, text: &str, face: Face) -> Option<Arc<Cluster>> {
        if let Some(found) = self.clusters[face as usize].get(text) {
            return found.clone();
        }
        let found = self.resolve_cluster(text, face).map(Arc::new);
        // Bound both keys and shaped data, including negative results. Longer
        // labels from outside the terminal still render without being cached.
        if text.len() <= 256 && found.as_ref().is_none_or(|c| c.glyphs.len() <= 64) {
            let cache = &mut self.clusters[face as usize];
            if cache.len() >= CLUSTERS_PER_FACE {
                cache.clear();
            }
            cache.insert(text.into(), found.clone());
        }
        found
    }

    fn resolve_cluster(&mut self, text: &str, face: Face) -> Option<Cluster> {
        use skrifa::MetadataProvider;
        let mut chars = text.chars();
        let base = chars.next()?;
        let selector = chars
            .next()
            .filter(|c| matches!(c, '\u{fe0e}' | '\u{fe0f}'));
        let joined = needs_ligature(text);
        let single = joined || (selector.is_some() && chars.next().is_none());
        let grid = self.grid_faces[face as usize];
        if selector.is_none()
            && let Some(id) = grid
            && let Some(font) = self.fonts.get_font(id, self.weight(face))
            && let Some(cluster) = Cluster::shape(&font, face, self.weight(face), text, single)
        {
            return Some(cluster);
        }
        // Keep the normal script preference (including composed accents).
        // Only accept its result after shaping the entire cell in that face.
        let preferred = if joined || selector.is_some() {
            grid
        } else {
            self.shape(text, face);
            self.shape_buffer
                .layout_runs()
                .next()?
                .glyphs
                .first()
                .map(|g| g.font_id)
        };
        let mut candidates = Vec::new();
        for info in self.fonts.db().faces() {
            if selector.is_none() && Some(info.id) == grid {
                continue;
            }
            let Some((actual, style)) = [face, Face::Regular]
                .into_iter()
                .find_map(|f| Some((f, face_score(f, info.weight, info.style)?)))
            else {
                continue;
            };
            let first = Some(info.id) == preferred;
            let emoji = info.post_script_name.contains("Emoji");
            candidates.push((
                (actual != face, !first, joined && !emoji, style),
                info.id,
                actual,
                info.weight,
                emoji,
            ));
        }
        candidates.sort_by_key(|c| c.0);
        let mut best = None;
        let mut best_rank = u8::MAX;
        for (_, id, actual, weight, emoji) in candidates {
            // Check coverage before loading a shaper for every installed font.
            // An explicit UVS mapping beats a font that just ignores the selector.
            let rank = self
                .fonts
                .db()
                .with_face_data(id, |data, index| {
                    let font = skrifa::FontRef::from_index(data, index).ok()?;
                    let map = font.charmap();
                    if let Some(vs) = selector
                        && map.map_variant(base, vs).is_some()
                    {
                        return Some(0);
                    }
                    if Some(id) != preferred && map.map(base).is_none() {
                        return None;
                    }
                    if let Some(vs) = selector
                        && !joined
                    {
                        let emoji_face = emoji
                            || [*b"COLR", *b"CBDT", *b"sbix"]
                                .iter()
                                .any(|&tag| has_table(data, index, tag));
                        return Some(if emoji_face == (vs == '\u{fe0f}') {
                            1
                        } else {
                            2
                        });
                    }
                    Some(0)
                })
                .flatten();
            let Some(rank) = rank.filter(|&r| r < best_rank) else {
                continue;
            };
            let Some(font) = self.fonts.get_font(id, weight) else {
                continue;
            };
            let Some(cluster) = Cluster::shape(&font, actual, weight, text, single) else {
                continue;
            };
            best = Some(cluster);
            if rank == 0 {
                break;
            }
            best_rank = rank;
        }
        best
    }

    /// Fast path for a single printable ASCII character present in the grid font's charmap,
    /// returning `(grid_font_id, glyph_id, advance_px)` without invoking `cosmic_text::Buffer`
    /// or HarfBuzz shaping.
    fn ascii_grid_glyph(&mut self, grapheme: &str, face: Face) -> Option<(fontdb::ID, u16, f32)> {
        let &[b @ b' '..=b'~'] = grapheme.as_bytes() else {
            return None;
        };
        let grid_id = self.grid_faces[face as usize]?;
        let font = self.fonts.get_font(grid_id, self.weight(face))?;
        let swash_font = font.as_swash();
        let glyph_id = swash_font.charmap().map(char::from(b));
        if glyph_id == 0 {
            return None;
        }
        let advance = swash_font
            .glyph_metrics(&[])
            .scale(self.font_px)
            .advance_width(glyph_id);
        Some((grid_id, glyph_id, advance))
    }

    /// Populate face identities for the banner's fallback faces before the first frame.
    pub fn prefetch_banner_faces(&mut self) {
        self.shape(xiu_core::title::APP_TITLE, Face::Regular);
        let ids: Vec<fontdb::ID> = self
            .shape_buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter().map(|g| g.font_id))
            .collect();
        for id in ids {
            self.face(id);
        }
    }

    fn face(&mut self, id: fontdb::ID) -> ([u8; 32], u32) {
        *self.faces.entry(id).or_insert_with(|| {
            let info = self.fonts.db().face(id).expect("resolved face");
            let index = info.index;
            let font = self.fonts.get_font(id, info.weight).expect("resolved face");
            (face_identity(font.data(), index), index)
        })
    }

    fn single_face_signature(&mut self, id: fontdb::ID) -> [u8; 32] {
        let (hash, index) = self.face(id);
        let mut signature = [0u8; 36];
        signature[..32].copy_from_slice(&hash);
        signature[32..].copy_from_slice(&index.to_le_bytes());
        xiu_glyphs::face_hash(&signature)
    }

    fn draw_shaped(
        &mut self,
        grapheme: &str,
        w: i32,
        h: i32,
        mut out: Vec<u8>,
        face: Face,
    ) -> Option<Vec<u8>> {
        self.shape(grapheme, face);
        // A single scalar may also decompose into several glyphs.
        let has_missing = self
            .shape_buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter())
            .any(|g| g.glyph_id == 0);
        if has_missing {
            return grapheme.trim().is_empty().then_some(out);
        }
        // every glyph is found: what they draw is the grapheme, a blank too (U+2800 is an empty
        // glyph in Cascadia Mono, and in DejaVu Sans, which cosmic-text falls back to for it where
        // the grid font is DejaVu Sans Mono), unless swash cannot render one of them or one from a
        // colour font comes out without ink ([`inkless_counts_as_missing`])
        let FontGlyphs {
            fonts,
            swash,
            shape_buffer,
            colr,
            baseline,
            ..
        } = self;
        let mut target = RasterTarget {
            out: &mut out,
            width: w,
            height: h,
            baseline: *baseline,
        };
        let mut rendered = true;
        for run in shape_buffer.layout_runs() {
            if run.glyphs.is_empty() {
                continue;
            }
            // centred across its box: a glyph from a font wider or narrower than the grid's
            // (修 from a CJK font in two cells) stays inside its own cells
            let x0 = ((w as f32 - run.line_w) / 2.0).round().max(0.0);
            let glyphs = run.glyphs.iter().map(|glyph| {
                let physical = glyph.physical((x0, 0.0), 1.0);
                let cluster = grapheme.get(glyph.start..glyph.end).unwrap_or(grapheme);
                BlitGlyph {
                    cache_key: physical.cache_key,
                    x: physical.x,
                    y: physical.y,
                    cluster,
                }
            });
            rendered &= target
                .blit(fonts, swash, colr, &self.grid_faces, glyphs)
                .is_some();
        }
        (rendered || grapheme.trim().is_empty()).then_some(out)
    }

    fn powerline_glyph(&mut self, ch: char, face: Face) -> Option<(fontdb::ID, u16, Face)> {
        if face != Face::Regular
            && let Some(id) = self.grid_faces[face as usize]
            && let Some(font) = self.fonts.get_font(id, self.weight(face))
        {
            let glyph = font.as_swash().charmap().map(ch);
            if glyph != 0 {
                return Some((id, glyph, face));
            }
        }
        self.grid
            .into_iter()
            .chain(self.powerline_faces.iter().copied())
            .find_map(|id| {
                let font = self.fonts.get_font(id, cosmic_text::Weight::NORMAL)?;
                let glyph = font.as_swash().charmap().map(ch);
                (glyph != 0).then_some((id, glyph, Face::Regular))
            })
    }

    fn draw_powerline(&mut self, ch: char, width: u16, height: u16, face: Face) -> Option<Vec<u8>> {
        let (id, glyph, actual) = self.powerline_glyph(ch, face)?;
        let (key, _, _) = cosmic_text::CacheKey::new(
            id,
            glyph,
            self.font_px,
            (0., 0.),
            self.weight(actual),
            cosmic_text::CacheKeyFlags::empty(),
        );
        let image = &self.swash.get_image_uncached(&mut self.fonts, key)?;
        let p = image.placement;
        let (sw, sh) = (p.width as usize, p.height as usize);
        let (w, h) = (usize::from(width), usize::from(height));
        let mut out = vec![0; w * h];
        let mut bounds = (sw, sh, 0, 0);
        for y in 0..sh {
            for x in 0..sw {
                if coverage(image, y * sw + x) > 0 {
                    bounds = (
                        bounds.0.min(x),
                        bounds.1.min(y),
                        bounds.2.max(x + 1),
                        bounds.3.max(y + 1),
                    );
                }
            }
        }
        let (left, top, right, bottom) = bounds;
        if right == 0 {
            return None;
        }
        let x0 = (w as i32 - sw as i32) / 2;
        let y0 = self.baseline - p.top;
        for y in top..bottom {
            for x in left..right {
                let (tx, ty) = (x0 + x as i32, y0 + y as i32);
                if (0..w as i32).contains(&tx) && (0..h as i32).contains(&ty) {
                    out[ty as usize * w + tx as usize] = coverage(image, y * sw + x);
                }
            }
        }
        Some(out)
    }
}

fn coverage(image: &cosmic_text::SwashImage, i: usize) -> u8 {
    match image.content {
        SwashContent::Mask => image.data[i],
        SwashContent::Color => image.data[i * 4 + 3],
        SwashContent::SubpixelMask => {
            let px = &image.data[i * 4..i * 4 + 3];
            ((u16::from(px[0]) + u16::from(px[1]) + u16::from(px[2])) / 3) as u8
        }
    }
}

struct BlitGlyph<'a> {
    cache_key: cosmic_text::CacheKey,
    x: i32,
    y: i32,
    cluster: &'a str,
}

struct RasterTarget<'a> {
    out: &'a mut [u8],
    width: i32,
    height: i32,
    baseline: i32,
}

/// Keep the entire raster until we know where the ink falls, including negative bearings.
fn raster(
    fonts: &mut FontSystem,
    swash: &mut SwashCache,
    colr_cache: &mut HashMap<fontdb::ID, bool>,
    glyph: &BlitGlyph<'_>,
) -> Option<cosmic_text::SwashImage> {
    let id = glyph.cache_key.font_id;
    let colr = *colr_cache.entry(id).or_insert_with(|| {
        fonts
            .db()
            .with_face_data(id, |data, index| has_table(data, index, *b"COLR"))
            .unwrap_or(false)
    });
    // The caller keeps the finished bitmap in its bounded atlas. swash's own cache would hold a second
    // copy of every glyph ever drawn, with no limit.
    let image = swash.get_image_uncached(fonts, glyph.cache_key)?;
    let p = image.placement;
    let inked = p.width > 0
        && p.height > 0
        && match image.content {
            SwashContent::Mask => image.data.iter().any(|&c| c > 0),
            // a colour pixel shows by its alpha; a subpixel mask by any channel
            SwashContent::Color => image.data.chunks(4).any(|px| px[3] > 0),
            SwashContent::SubpixelMask => image
                .data
                .chunks(4)
                .any(|px| px[..3].iter().any(|&c| c > 0)),
        };
    (!inkless_counts_as_missing(inked, colr, glyph.cluster)).then_some(image)
}

impl BlitGlyph<'_> {
    fn pixels(
        &self,
        image: &cosmic_text::SwashImage,
        baseline: i32,
        mut put: impl FnMut(i32, i32, u8),
    ) {
        let p = image.placement;
        let left = self.x.saturating_add(p.left);
        let top = self.y.saturating_add(baseline - p.top);
        for y in 0..p.height as i32 {
            for x in 0..p.width as i32 {
                let cov = coverage(image, (y * p.width as i32 + x) as usize);
                if cov != 0 {
                    put(left.saturating_add(x), top.saturating_add(y), cov);
                }
            }
        }
    }
}

impl RasterTarget<'_> {
    fn put(&mut self, x: i32, y: i32, cov: u8) {
        if (0..self.width).contains(&x) && (0..self.height).contains(&y) {
            let at = y as usize * self.width as usize + x as usize;
            self.out[at] = self.out[at].max(cov);
        }
    }

    fn blit<'a>(
        &mut self,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
        colr: &mut HashMap<fontdb::ID, bool>,
        grid_faces: &[Option<fontdb::ID>; 4],
        glyphs: impl ExactSizeIterator<Item = BlitGlyph<'a>> + Clone,
    ) -> Option<()> {
        let (w, h) = (self.width, self.height);
        let mut bounds = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        let mut single = None;
        // Preserve the original integer placement and max blend whenever it fits.
        // Measure the union before clipping, including the offsets of all marks.
        for glyph in glyphs.clone() {
            let image = raster(fonts, swash, colr, &glyph)?;
            let fallback = !grid_faces.contains(&Some(glyph.cache_key.font_id));
            glyph.pixels(&image, self.baseline, |x, y, cov| {
                if fallback {
                    let [l, t, r, b] = bounds;
                    bounds = [
                        l.min(x),
                        t.min(y),
                        r.max(x.saturating_add(1)),
                        b.max(y.saturating_add(1)),
                    ];
                }
                self.put(x, y, cov);
            });
            if glyphs.len() == 1 {
                single = Some(image);
            }
        }
        let [left, top, right, bottom] = bounds;
        if self.out.is_empty() || (left >= 0 && top >= 0 && right <= w && bottom <= h) {
            return Some(());
        }

        let iw = right as f64 - left as f64;
        let ih = bottom as f64 - top as f64;
        let scale = 1_f64.min(w as f64 / iw).min(h as f64 / ih);
        let x0 = (w as f64 - iw * scale) / 2.;
        let x0 = if scale == 1. { x0.round() } else { x0 };
        // Scale about the grid baseline, shifting only as far as the line requires.
        let y0 = (self.baseline as f64 + (top as f64 - self.baseline as f64) * scale)
            .clamp(0., (h as f64 - ih * scale).max(0.));

        // A long cluster must never require an unbounded intermediate surface.
        // Replay only overflowing multi-glyph cells, one raster at a time.
        self.out.fill(0);
        let mut area = vec![0_f32; self.out.len()];
        for glyph in glyphs {
            let image = single
                .take()
                .or_else(|| raster(fonts, swash, colr, &glyph))?;
            if grid_faces.contains(&Some(glyph.cache_key.font_id)) {
                glyph.pixels(&image, self.baseline, |x, y, cov| self.put(x, y, cov));
                continue;
            }
            glyph.pixels(&image, self.baseline, |x, y, cov| {
                // Each scaled source pixel covers at most four destination pixels.
                // Integrate coverage so even thin strokes survive downsampling.
                let dx = x0 + (x as f64 - left as f64) * scale;
                let dy = y0 + (y as f64 - top as f64) * scale;
                for (ty, sy) in overlaps(dy, scale, h) {
                    for (tx, sx) in overlaps(dx, scale, w) {
                        area[ty * w as usize + tx] += sx * sy * f32::from(cov);
                    }
                }
            });
            for (dst, value) in self.out.iter_mut().zip(&mut area) {
                *dst = (*dst).max(value.round() as u8);
                *value = 0.;
            }
        }
        Some(())
    }
}

/// Length of the scaled interval inside each pixel it crosses.
fn overlaps(start: f64, scale: f64, limit: i32) -> impl Iterator<Item = (usize, f32)> {
    let end = start + scale;
    (start as i32..(end.ceil() as i32).min(limit)).map(move |pixel| {
        let length = end.min(f64::from(pixel + 1)) - start.max(f64::from(pixel));
        (pixel as usize, length as f32)
    })
}

/// Maximum font buffer size hashed in full. Tiny test fixtures omit OpenType table checksums;
/// real font files are tens of KiB to tens of MiB and use the table-directory identity below.
const FULL_HASH_LIMIT: usize = 4096;

/// Fast, deterministic identity for face `index` of font bytes `data` (SFNT or TrueType
/// collection).
///
/// For real-sized OpenType/TTC files this hashes only the face's offset table, 16-byte table
/// directory records (each carrying tag, 32-bit OpenType checksum, offset and length), the
/// `head` table when present (`fontRevision`, `checkSumAdjustment` and timestamps), the file
/// length and the face index — typically a few hundred bytes instead of 15–30 MiB. Tiny buffers
/// (`<= 4 KiB`) are hashed in full so synthetic fixtures with zeroed checksums still distinguish
/// outline edits.
pub fn face_identity(data: &[u8], index: u32) -> [u8; 32] {
    if data.len() <= FULL_HASH_LIMIT {
        let mut buf = Vec::with_capacity(16 + 4 + data.len());
        buf.extend_from_slice(b"xiu-face-full-1\0");
        buf.extend_from_slice(&index.to_le_bytes());
        buf.extend_from_slice(data);
        return xiu_glyphs::face_hash(&buf);
    }
    if let Some(digest) = sfnt_directory_identity(data, index) {
        return digest;
    }
    // Non-SFNT or truncated large buffer: hash total length, face index, and head/mid/tail slices.
    let mut buf = Vec::with_capacity(16 + 8 + 4 + 3 * 1024);
    buf.extend_from_slice(b"xiu-face-raw-1\0\0");
    buf.extend_from_slice(&(data.len() as u64).to_le_bytes());
    buf.extend_from_slice(&index.to_le_bytes());
    let mid = data.len() / 2;
    buf.extend_from_slice(&data[..1024]);
    buf.extend_from_slice(&data[mid - 512..mid + 512]);
    buf.extend_from_slice(&data[data.len() - 1024..]);
    xiu_glyphs::face_hash(&buf)
}

fn sfnt_directory_identity(data: &[u8], index: u32) -> Option<[u8; 32]> {
    let u32_at = |at: usize| {
        data.get(at..at.checked_add(4)?)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let magic: [u8; 4] = data.get(0..4)?.try_into().ok()?;
    let face_offset = if &magic == b"ttcf" {
        let count = u32_at(8)?;
        if index >= count {
            return None;
        }
        let off_pos = 12usize.checked_add(4usize.checked_mul(index as usize)?)?;
        u32_at(off_pos)? as usize
    } else if matches!(&magic, b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"typ1") {
        0
    } else {
        return None;
    };
    let count_bytes: [u8; 2] = data
        .get(face_offset.checked_add(4)?..face_offset.checked_add(6)?)?
        .try_into()
        .ok()?;
    let num_tables = usize::from(u16::from_be_bytes(count_bytes));
    if num_tables == 0 {
        return None;
    }
    let dir_start = face_offset.checked_add(12)?;
    let dir_end = dir_start.checked_add(num_tables.checked_mul(16)?)?;
    let header_and_dir = data.get(face_offset..dir_end)?;
    let mut head_bytes: &[u8] = &[];
    for rec in header_and_dir[12..].as_chunks::<16>().0 {
        if rec.starts_with(b"head") {
            let head_off = u32::from_be_bytes([rec[8], rec[9], rec[10], rec[11]]) as usize;
            let head_len = u32::from_be_bytes([rec[12], rec[13], rec[14], rec[15]]) as usize;
            if head_len <= 128
                && let Some(end) = head_off.checked_add(head_len)
                && let Some(slice) = data.get(head_off..end)
            {
                head_bytes = slice;
            }
            break;
        }
    }
    let mut buf = Vec::with_capacity(16 + 8 + 4 + header_and_dir.len() + head_bytes.len());
    buf.extend_from_slice(b"xiu-face-dir-1\0\0");
    buf.extend_from_slice(&(data.len() as u64).to_le_bytes());
    buf.extend_from_slice(&index.to_le_bytes());
    buf.extend_from_slice(header_and_dir);
    buf.extend_from_slice(head_bytes);
    Some(xiu_glyphs::face_hash(&buf))
}

/// Whether shaping found every glyph of a grapheme: none of `ids` is a font's .notdef (glyph 0).
pub fn holds_every_glyph(ids: &[u16]) -> bool {
    !ids.contains(&0)
}

/// Whether the font `data` (a font file, or face `index` of a collection) has a table `tag`, read
/// from its table directory alone; false for what is not a font.
pub fn has_table(data: &[u8], index: u32, tag: [u8; 4]) -> bool {
    let u32_at = |at: usize| {
        data.get(at..at + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let face = if data.get(0..4) == Some(b"ttcf".as_slice()) {
        let Some(count) = u32_at(8) else {
            return false;
        };
        if index >= count {
            return false;
        }
        match u32_at(12 + 4 * index as usize) {
            Some(at) => at as usize,
            None => return false,
        }
    } else {
        0
    };
    let Some(tables) = data
        .get(face + 4..face + 6)
        .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
    else {
        return false;
    };
    (0..tables).any(|i| {
        let at = face + 12 + 16 * i;
        data.get(at..at + 4) == Some(tag.as_slice())
    })
}

/// Whether `cluster` (the text a glyph stands for) shows nothing of its own: blanks and the
/// marks that only join or select (ZWJ, ZWNJ, variation selectors, a word joiner, tags).
pub fn invisible(cluster: &str) -> bool {
    cluster.chars().all(|c| {
        c.is_whitespace()
            || matches!(c,
                '\u{200B}'..='\u{200F}'
                | '\u{2060}'..='\u{2064}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{E0000}'..='\u{E007F}'
                | '\u{E0100}'..='\u{E01EF}')
    })
}

/// Whether a glyph that was found and rendered counts as missing (the grapheme handed on whole):
/// when it drew no ink although it stands for something visible and its font has a COLR table. A
/// colour font's glyph swash cannot paint (COLRv1: swash reads COLRv0 only) comes out empty, and
/// an emoji would vanish; a font's own blank glyph (U+2800 in Cascadia Mono) has no COLR table
/// behind it and stays blank.
pub fn inkless_counts_as_missing(inked: bool, colr: bool, cluster: &str) -> bool {
    !inked && colr && !invisible(cluster)
}

/// The grid's cell and baseline from the shaped "0": its advance across (every glyph of a
/// monospace font has it), the line's height down, and the run's baseline (cosmic-text centres
/// the font's box in the line); a font that gives no "0" falls back to proportions of the size.
pub fn grid_metrics(font_px: f32, zero: Option<(f32, f32)>) -> (CellSize, i32) {
    measured_grid(&Console::default(), f64::from(font_px / FONT_PX), zero)
}

fn measured_grid(console: &Console, scale: f64, zero: Option<(f32, f32)>) -> (CellSize, i32) {
    if let Some((advance, line_y)) = zero
        && advance > 0.
    {
        return (console.cell(scale, advance), line_y.round() as i32);
    }
    let cell = console.cell(scale, console.font_px(scale) * 0.6);
    (cell, (cell.height as f32 * 0.77).round() as i32)
}

impl FontGlyphs {
    fn shaped_signature(&mut self) -> Option<[u8; 32]> {
        let mut ids = Vec::new();
        for glyph in self.shape_buffer.layout_runs().flat_map(|run| run.glyphs) {
            if glyph.glyph_id == 0 {
                return None;
            }
            if ids.last() != Some(&glyph.font_id) {
                ids.push(glyph.font_id);
            }
        }
        if let [id] = ids.as_slice() {
            return Some(self.single_face_signature(*id));
        }
        let mut signature = Vec::with_capacity(ids.len() * 36);
        for id in ids {
            let (hash, index) = self.face(id);
            signature.extend_from_slice(&hash);
            signature.extend_from_slice(&index.to_le_bytes());
        }
        Some(xiu_glyphs::face_hash(&signature))
    }
}

impl FontSource for FontGlyphs {
    fn grid_face(&self) -> ([u8; 32], u32) {
        self.grid_face
    }

    fn source(&mut self, grapheme: &str) -> Option<[u8; 32]> {
        self.source_for(grapheme, Face::Regular)
    }

    fn source_for(&mut self, grapheme: &str, face: Face) -> Option<[u8; 32]> {
        let face = self.available_face(face);
        let (signature, actual) = if crate::glyphs::is_powerline(grapheme) {
            let (id, _, actual) = self.powerline_glyph(grapheme.chars().next()?, face)?;
            (self.single_face_signature(id), actual)
        } else if let Some((id, _, _)) = self.ascii_grid_glyph(grapheme, face) {
            (self.single_face_signature(id), face)
        } else if grapheme.chars().nth(1).is_some() {
            let cluster = self.cluster(grapheme, face)?;
            (self.single_face_signature(cluster.id), cluster.face)
        } else {
            let actual = self.shape(grapheme, face);
            (self.shaped_signature()?, actual)
        };
        if actual == Face::Regular {
            return Some(signature);
        }
        let mut tagged = [0; 33];
        tagged[..32].copy_from_slice(&signature);
        tagged[32] = actual as u8;
        Some(xiu_glyphs::face_hash(&tagged))
    }

    fn cell(&self) -> CellSize {
        self.cell
    }

    fn set_console(&mut self, console: &Console, scale: f64) {
        if self.console.font != console.font {
            // Resolve only against this database.
            // Always give the shaper the database's name, never an input path.
            let found = console.font.as_deref().and_then(|requested| {
                self.families()
                    .find(|name| name.eq_ignore_ascii_case(requested))
                    .map(str::to_owned)
            });
            self.family = found.or_else(|| self.default_family.clone());
        }
        self.console.clone_from(console);
        self.set_scale(scale);
    }

    fn set_scale(&mut self, scale: f64) {
        let px = self.console.font_px(scale);
        let height = self.console.cell(scale, 0.).height;
        if px != self.font_px {
            self.font_px = px;
        }
        self.shape_buffer
            .set_metrics(Metrics::new(px, height as f32));
        self.last_shaped = None;
        self.shape("0", Face::Regular);
        let grid = self
            .shape_buffer
            .layout_runs()
            .next()
            .and_then(|r| r.glyphs.first())
            .map(|g| g.font_id);
        if self.grid != grid {
            self.clusters = Default::default();
            self.grid = grid;
            self.grid_faces = self.find_grid_faces();
            self.grid_face = match grid {
                Some(id) => self.face(id),
                None => (xiu_glyphs::face_hash(b"no grid face"), 0),
            };
        }
        let zero = self
            .shape_buffer
            .layout_runs()
            .next()
            .map(|run| (run.glyphs.iter().map(|g| g.w).sum::<f32>(), run.line_y));
        let (cell, baseline) = measured_grid(&self.console, scale, zero);
        self.cell = cell;
        self.baseline = baseline;
        log::info!(
            "text at {} px (scale {scale}): cells of {}x{}, the baseline {} px down",
            self.font_px,
            cell.width,
            cell.height,
            baseline
        );
    }

    fn baseline(&self) -> i32 {
        self.baseline
    }

    fn draw(&mut self, grapheme: &str, width: u16, height: u16) -> Option<Vec<u8>> {
        self.draw_for(grapheme, width, height, Face::Regular)
    }

    fn draw_for(&mut self, grapheme: &str, width: u16, height: u16, face: Face) -> Option<Vec<u8>> {
        let face = self.available_face(face);
        if crate::glyphs::is_powerline(grapheme) {
            return self.draw_powerline(grapheme.chars().next()?, width, height, face);
        }
        let (w, h) = (i32::from(width), i32::from(height));
        let mut out = vec![0u8; usize::from(width) * usize::from(height)];
        if grapheme.chars().nth(1).is_some() {
            if invisible(grapheme) {
                return Some(out);
            }
            let cluster = self.cluster(grapheme, face)?;
            let scale = self.font_px / cluster.units;
            let advance = cluster
                .glyphs
                .iter()
                .map(|(_, p)| p.x_advance as f32)
                .sum::<f32>()
                * scale;
            let mut x = ((w as f32 - advance) / 2.0).round().max(0.0);
            let mut target = RasterTarget {
                out: &mut out,
                width: w,
                height: h,
                baseline: self.baseline,
            };
            let font_px = self.font_px;
            let cluster = cluster.as_ref();
            let glyphs = cluster.glyphs.iter().map(move |&(glyph_id, pos)| {
                let (cache_key, px, py) = cosmic_text::CacheKey::new(
                    cluster.id,
                    glyph_id,
                    font_px,
                    (
                        x + pos.x_offset as f32 * scale,
                        (-pos.y_offset as f32 * scale).trunc(),
                    ),
                    cluster.weight,
                    cosmic_text::CacheKeyFlags::empty(),
                );
                x += pos.x_advance as f32 * scale;
                BlitGlyph {
                    cache_key,
                    x: px,
                    y: py,
                    cluster: grapheme,
                }
            });
            target.blit(
                &mut self.fonts,
                &mut self.swash,
                &mut self.colr,
                &self.grid_faces,
                glyphs,
            )?;
            return Some(out);
        }
        if let Some((grid_id, glyph_id, advance)) = self.ascii_grid_glyph(grapheme, face) {
            let x0 = ((w as f32 - advance) / 2.0).round().max(0.0);
            let (cache_key, px, py) = cosmic_text::CacheKey::new(
                grid_id,
                glyph_id,
                self.font_px,
                (x0, 0.0),
                self.weight(face),
                cosmic_text::CacheKeyFlags::empty(),
            );
            let mut target = RasterTarget {
                out: &mut out,
                width: w,
                height: h,
                baseline: self.baseline,
            };
            let glyph = BlitGlyph {
                cache_key,
                x: px,
                y: py,
                cluster: grapheme,
            };
            let Some(image) = raster(&mut self.fonts, &mut self.swash, &mut self.colr, &glyph)
            else {
                return grapheme.trim().is_empty().then_some(out);
            };
            glyph.pixels(&image, self.baseline, |x, y, cov| target.put(x, y, cov));
            return Some(out);
        }
        self.draw_shaped(grapheme, w, h, out, face)
    }

    /// The same glyphs at the same places as [`FontSource::draw_for`] sets their bitmaps, as
    /// the outlines those bitmaps are filled from (made for this size, as they are). None where
    /// the bitmap is more than its outline filled: a cluster of several characters (laid out
    /// mark by mark), a Powerline sign from a font (cut to its ink), a glyph of a font that
    /// paints in colour, and a glyph of another font than the grid's that does not fit its box
    /// (its bitmap is fitted into it).
    fn outline_for(
        &mut self,
        grapheme: &str,
        width: u16,
        height: u16,
        face: Face,
    ) -> Option<Outline> {
        let face = self.available_face(face);
        if crate::glyphs::is_powerline(grapheme) || grapheme.chars().nth(1).is_some() {
            return None;
        }
        let (w, h) = (f32::from(width), f32::from(height));
        let mut placed = Vec::new();
        if let Some((grid_id, glyph_id, advance)) = self.ascii_grid_glyph(grapheme, face) {
            let x0 = ((w - advance) / 2.0).round().max(0.0);
            placed.push(cosmic_text::CacheKey::new(
                grid_id,
                glyph_id,
                self.font_px,
                (x0, 0.0),
                self.weight(face),
                cosmic_text::CacheKeyFlags::empty(),
            ));
        } else {
            self.shape(grapheme, face);
            for run in self.shape_buffer.layout_runs() {
                if run.glyphs.is_empty() {
                    continue;
                }
                let x0 = ((w - run.line_w) / 2.0).round().max(0.0);
                for glyph in run.glyphs {
                    if glyph.glyph_id == 0 {
                        return None;
                    }
                    let physical = glyph.physical((x0, 0.0), 1.0);
                    placed.push((physical.cache_key, physical.x, physical.y));
                }
            }
        }
        let mut path = Path::new();
        let mut fitted = false;
        for (key, x, y) in placed {
            let id = key.font_id;
            let plain = *self.plain.entry(id).or_insert_with(|| {
                self.fonts
                    .db()
                    .with_face_data(id, |data, index| {
                        ![*b"COLR", *b"CBDT", *b"sbix", *b"SVG "]
                            .into_iter()
                            .any(|table| has_table(data, index, table))
                    })
                    .unwrap_or(false)
            });
            // A bitmap set between two rows of pixels is drawn there by the font's own code
            // alone.
            if !plain || key.y_bin != cosmic_text::SubpixelBin::Zero {
                return None;
            }
            fitted |= !self.grid_faces.contains(&Some(id));
            let commands = self
                .swash
                .get_outline_commands_uncached(&mut self.fonts, key)?;
            // the font's y is up from the baseline, the box's down from its top
            let (dx, dy) = (x as f32 + key.x_bin.as_float(), (y + self.baseline) as f32);
            let at = |x: f32, y: f32| [dx + x, dy - y];
            for command in commands.iter() {
                match command {
                    cosmic_text::Command::MoveTo(to) => path.move_to(at(to.x, to.y)),
                    cosmic_text::Command::LineTo(to) => path.line_to(at(to.x, to.y)),
                    cosmic_text::Command::QuadTo(control, to) => {
                        path.quad_to(at(control.x, control.y), at(to.x, to.y));
                    }
                    cosmic_text::Command::CurveTo(first, second, to) => {
                        path.cubic_to(at(first.x, first.y), at(second.x, second.y), at(to.x, to.y))
                    }
                    cosmic_text::Command::Close => path.close(),
                }
            }
        }
        let outline = path.finish();
        let [left, top, right, bottom] = outline.bounds()?;
        // what is not the grid's own is fitted into the box where it does not fit as it is
        if fitted && (left < 0.0 || top < 0.0 || right > w || bottom > h) {
            return None;
        }
        Some(outline)
    }

    fn describe(&self) -> String {
        format!(
            "{} ({} faces), {} for the grid at {} px",
            self.what,
            self.fonts.db().len(),
            self.family.as_deref().unwrap_or("its monospace"),
            self.font_px
        )
    }
}

/// The native glyphs: the system's fonts, and the hollow box for what none has.
pub type SystemGlyphs = Layered<FontGlyphs, MissingBoxes>;

/// Loads the system's fonts (once: it reads every font file's names), picks the grid's font from
/// this OS's list and measures the grid at `scale`.
pub fn system_glyphs(scale: f64) -> SystemGlyphs {
    let began = std::time::Instant::now();
    let fonts = FontSystem::new();
    let family = pick_family(
        monospace_preferences(FontOs::native()),
        fonts
            .db()
            .faces()
            .flat_map(|f| f.families.iter().map(|(name, _)| name.clone())),
    )
    .map(str::to_string);
    let faces = fonts.db().len();
    let glyphs = FontGlyphs::new(fonts, family, scale, "the system's fonts");
    log::info!(
        "{faces} system font faces loaded in {:.1} ms; the grid's font: {} ({})",
        began.elapsed().as_secs_f64() * 1000.0, // to the microsecond
        glyphs.family().unwrap_or("the system's monospace"),
        glyphs.grid_file().as_deref().unwrap_or("no file")
    );
    Layered::new(Some(glyphs), MissingBoxes::new(scale))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn face_candidates_require_real_weight_and_style() {
        use fontdb::Style::{Italic, Normal, Oblique};
        let candidates = [
            (400, Normal),
            (599, Normal),
            (600, Normal),
            (700, Normal),
            (400, Oblique),
            (400, Italic),
            (700, Oblique),
            (600, Italic),
        ];
        for (face, expected) in [
            (Face::Regular, (400, Normal)),
            (Face::Bold, (700, Normal)),
            (Face::Italic, (400, Italic)),
            (Face::BoldItalic, (700, Oblique)),
        ] {
            let best = candidates
                .into_iter()
                .filter_map(|(w, s)| Some((face_score(face, fontdb::Weight(w), s)?, (w, s))))
                .min_by_key(|(score, _)| *score)
                .unwrap()
                .1;
            assert_eq!(best, expected);
        }
        assert!(face_score(Face::Bold, fontdb::Weight(599), Normal).is_none());
        assert!(face_score(Face::Bold, fontdb::Weight(600), Normal).is_some());
        assert!(face_score(Face::BoldItalic, fontdb::Weight(700), Normal).is_none());
        assert!(face_score(Face::Italic, fontdb::Weight(700), Oblique).is_none());
        assert!(face_score(Face::Italic, fontdb::Weight(400), Oblique).is_some());
    }

    #[test]
    fn installed_faces_shape_and_rasterize_on_the_regular_grid() {
        let mut source = system_glyphs(1.25);
        let font = source.font_mut().unwrap();
        let (w, h) = (font.cell.width as u16, font.cell.height as u16);
        for face in [Face::Bold, Face::Italic, Face::BoldItalic] {
            // Start with the selected grid family, then try another installed monospace family.
            if font.grid_faces[face as usize].is_none() {
                let family = font
                    .fonts
                    .db()
                    .faces()
                    .filter(|f| f.monospaced)
                    .filter(|f| face_score(face, f.weight, f.style).is_some())
                    .flat_map(|f| &f.families)
                    .map(|(name, _)| name)
                    .find(|name| {
                        font.fonts.db().faces().any(|f| {
                            face_score(Face::Regular, f.weight, f.style).is_some()
                                && f.families.iter().any(|(regular, _)| regular == *name)
                        })
                    })
                    .cloned();
                let Some(family) = family else {
                    eprintln!(
                        "No installed monospace family supplies {face:?}; skipping this face"
                    );
                    continue;
                };
                font.family = Some(family);
                font.set_scale(1.25);
            }
            let id = font.grid_faces[face as usize].expect("installed family member");
            let info = font.fonts.db().face(id).unwrap();
            assert!(face_score(face, info.weight, info.style).is_some());
            let regular = font.source_for("a", Face::Regular).unwrap();
            let styled = font.source_for("a", face).unwrap();
            assert_ne!(styled, regular);
            let fast = font.draw_for("a", w, h, face).unwrap();
            assert_ne!(fast, font.draw_for("a", w, h, Face::Regular).unwrap());
            font.shape("a", Face::Regular);
            let shaped = font
                .draw_shaped(
                    "a",
                    i32::from(w),
                    i32::from(h),
                    vec![0; usize::from(w) * usize::from(h)],
                    face,
                )
                .unwrap();
            assert_eq!(fast, shaped);
            assert_eq!(
                font.shape_buffer.layout_runs().next().unwrap().glyphs[0].font_id,
                id
            );
        }
    }

    #[test]
    fn the_grid_font_is_the_first_preferred_family_present() {
        let available = || {
            ["Arial", "consolas", "Cascadia Mono", "Microsoft YaHei"]
                .map(String::from)
                .into_iter()
        };
        assert_eq!(
            pick_family(&["Cascadia Mono", "Consolas"], available()),
            Some("Cascadia Mono")
        );
        assert_eq!(
            pick_family(&["Missing", "Consolas"], available()),
            Some("Consolas")
        );
        assert_eq!(pick_family(&["Missing"], available()), None);
    }

    #[test]
    fn each_os_prefers_its_own_monospace_fonts() {
        let windows = monospace_preferences(FontOs::Windows);
        assert_eq!(windows[..2], ["Cascadia Mono", "Consolas"]);
        assert_eq!(monospace_preferences(FontOs::Unix)[0], "DejaVu Sans Mono");
        let native = monospace_preferences(FontOs::native());
        if cfg!(windows) {
            assert_eq!(native, windows);
        } else {
            assert_eq!(native[0], "DejaVu Sans Mono");
        }
    }

    #[test]
    fn the_grid_is_measured_from_the_zero_and_its_baseline() {
        // Cascadia Mono at 20 px: an advance of 11.72, cosmic-text's baseline 19.93
        assert_eq!(
            grid_metrics(20.0, Some((11.72, 19.93))),
            (
                CellSize {
                    width: 12,
                    height: 26
                },
                20
            )
        );
        // no "0": proportions of the size
        assert_eq!(
            grid_metrics(20.0, None),
            (
                CellSize {
                    width: 12,
                    height: 26
                },
                20
            )
        );
        assert_eq!(grid_metrics(20.0, Some((0.0, 19.0))).0.width, 12);
    }

    /// The system's grid font file: a font of its own, with nothing else beside it.
    fn grid_font_alone() -> Option<(Vec<u8>, String)> {
        let system = system_glyphs(1.25);
        let font = system.font()?;
        let family = font.family()?.to_string();
        let path = font.grid_file()?;
        Some((std::fs::read(&path).ok()?, family))
    }

    #[test]
    fn a_font_alone_draws_what_it_holds_and_hands_on_the_rest() {
        // with this computer's own grid font (none is bundled): skipped where the system has none
        // of the list
        let Some((bytes, family)) = grid_font_alone() else {
            eprintln!("no font of the list on this system: skipped");
            return;
        };
        let mut alone = FontGlyphs::from_bytes(bytes, 1.25).expect("the system's font reads");
        assert_eq!(alone.family(), Some(family.as_str()));
        let mut native = system_glyphs(1.25);
        // the same cell and baseline as the system's fonts give natively
        assert_eq!(alone.cell(), crate::glyphs::GlyphSource::cell(&native));
        let (w, h) = (alone.cell().width as u16, alone.cell().height as u16);
        // a Latin letter: drawn, the same pixels as natively
        let a = alone.draw("a", w, h).expect("the grid font has a");
        assert!(a.iter().any(|&c| c > 0));
        assert_eq!(
            a,
            crate::glyphs::GlyphSource::rasterize(&mut native, "a", w, h)
        );
        // a blank is drawn (as nothing), never handed on
        assert_eq!(
            alone.draw(" ", w, h),
            Some(vec![0; usize::from(w) * usize::from(h)])
        );
        // an unassigned code point and 修 are not in a monospace Latin font: handed on
        assert_eq!(alone.draw("\u{0378}", w, h), None);
        assert_eq!(alone.draw("修", w * 2, h), None);
        // and every font of this OS's list the system has, alone
        let listed = listed_fonts();
        assert!(
            listed.iter().any(|(_, f)| *f == family),
            "{family} is of the list"
        );
        for (bytes, family) in listed {
            let mut alone = FontGlyphs::from_bytes(bytes, 1.25).expect("a listed font reads");
            assert_eq!(alone.family(), Some(family.as_str()));
            hands_on_exactly_what_it_lacks(&mut alone);
        }
    }

    /// The glyph ids `text` shapes to in `font` (0: the font's .notdef).
    fn glyph_ids(font: &mut FontGlyphs, text: &str) -> Vec<u16> {
        font.shape(text, Face::Regular);
        font.shape_buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter().map(|g| g.glyph_id))
            .collect()
    }

    /// Every file of this OS's list the system has, each with the family it is picked by.
    fn listed_fonts() -> Vec<(Vec<u8>, String)> {
        let fonts = FontSystem::new();
        monospace_preferences(FontOs::native())
            .iter()
            .filter_map(|family| {
                let id = fonts.db().query(&fontdb::Query {
                    families: &[Family::Name(family)],
                    ..fontdb::Query::default()
                })?;
                let path = match &fonts.db().face(id)?.source {
                    fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => {
                        path.clone()
                    }
                    fontdb::Source::Binary(_) => return None,
                };
                Some((std::fs::read(path).ok()?, family.to_string()))
            })
            .collect()
    }

    /// A font alone draws a grapheme exactly when it holds every glyph of it, and hands on the
    /// rest whole: never a .notdef box among glyphs it has.
    fn hands_on_exactly_what_it_lacks(alone: &mut FontGlyphs) {
        let family = alone.family().unwrap_or("its monospace").to_string();
        let (w, h) = (alone.cell().width as u16, alone.cell().height as u16);
        // handed on by every font of either list: a keycap (the digit is there, U+20E3 is not;
        // drawing all but whole .notdef clusters would give [676, 861, 0] in Cascadia Mono and [20, 3, 0] in DejaVu
        // Sans Mono with a .notdef box), a ZWJ family, an emoji, an unassigned code point, 修
        for text in [
            "1\u{FE0F}\u{20E3}",
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            "\u{1F642}",
            "\u{0378}",
            "修",
        ] {
            assert_eq!(
                alone.draw(text, w * 2, h),
                None,
                "{family}: {text:?} is handed on"
            );
        }
        // the rest depends on the font: a heart, check and warning sign with VS16 are handed on
        // in Cascadia Mono ([0, 861]: no heart) and drawn in DejaVu Sans Mono ([2883, 3]: the
        // heart, the VS16 a space), as each OS's own window draws them; a braille blank is a
        // glyph without ink in Cascadia Mono (drawn blank) and missing in DejaVu Sans Mono
        for text in [
            "\u{2764}\u{FE0F}",
            "\u{2714}\u{FE0F}",
            "\u{26A0}\u{FE0F}",
            "\u{2764}",
            "a\u{20DD}",
            "x\u{0332}",
            "\u{2800}",
            "a",
            " ",
        ] {
            let ids = glyph_ids(alone, text);
            let drawn = alone.draw(text, w * 2, h);
            assert_eq!(
                drawn.is_some(),
                !ids.is_empty() && !ids.contains(&0),
                "{family}: {text:?} shapes to {ids:?}"
            );
        }
    }

    #[test]
    fn a_grapheme_is_drawn_only_when_every_glyph_is_found() {
        assert!(holds_every_glyph(&[68]));
        assert!(holds_every_glyph(&[]));
        assert!(!holds_every_glyph(&[0]));
        // a heart with VS16, a keycap, a ZWJ family: shaped in a Latin font, not all .notdef
        assert!(!holds_every_glyph(&[0, 861]));
        assert!(!holds_every_glyph(&[676, 861, 0]));
        assert!(!holds_every_glyph(&[0, 861, 0, 861, 0]));
    }

    #[test]
    fn natively_a_partly_missing_grapheme_is_handed_on_too() {
        // no system font has U+0378; the VS16 after it shapes to a space glyph
        let mut native = system_glyphs(1.25);
        let Some(font) = native.font_mut() else {
            return;
        };
        let (w, h) = (font.cell().width as u16, font.cell().height as u16);
        assert_eq!(font.draw("\u{0378}\u{FE0F}", w, h), None);
        assert_eq!(font.draw("\u{0378}", w, h), None);
    }

    #[test]
    fn natively_a_glyph_the_font_holds_without_ink_is_blank_not_a_box() {
        // U+2800 (braille blank, the empty areas of braille graphs): Cascadia Mono has it as an
        // empty glyph, drawn blank. DejaVu Sans Mono lacks it, but cosmic-text falls back to
        // DejaVu Sans, whose U+2800 is blank too: only where no font here has it is it the box
        let mut native = system_glyphs(1.25);
        let Some(font) = native.font_mut() else {
            return;
        };
        let ids = glyph_ids(font, "\u{2800}");
        let (w, h) = (font.cell().width as u16, font.cell().height as u16);
        let drawn = crate::glyphs::GlyphSource::rasterize(&mut native, "\u{2800}", w, h);
        if ids.is_empty() || ids.contains(&0) {
            eprintln!("no font here has U+2800 ({ids:?}): the box");
            assert!(drawn.iter().any(|&p| p > 0), "the missing box");
            return;
        }
        assert_eq!(drawn, vec![0; usize::from(w) * usize::from(h)], "{ids:?}");
    }

    #[test]
    fn every_glyph_sits_on_the_grid_fonts_baseline() {
        let mut native = system_glyphs(1.25);
        let Some(font) = native.font_mut() else {
            return;
        };
        let (w, h) = (font.cell().width as u16, font.cell().height as u16);
        // the bottom of a flat-bottomed letter is the baseline (the row above it is its last)
        let bottom = |c: &[u8], w: u16| {
            (0..usize::from(h)).rev().find(|&y| {
                c[y * usize::from(w)..(y + 1) * usize::from(w)]
                    .iter()
                    .any(|&p| p > 128)
            })
        };
        let Some(x) = font.draw("x", w, h) else {
            return;
        };
        let baseline = font.baseline() as usize;
        assert_eq!(bottom(&x, w), Some(baseline - 1));
        // 修 and 🙂 from fallback fonts (whose own lines sit lower): each glyph image's top is
        // exactly the grid baseline less the image's own height above its baseline
        for (text, cells) in [("修", 2u16), ("🙂", 2)] {
            let Some(drawn) = font.draw(text, w * cells, h) else {
                continue;
            };
            font.shape(text, Face::Regular);
            let (physical, line_y) = {
                let run = font.shape_buffer.layout_runs().next().unwrap();
                (run.glyphs[0].physical((0.0, 0.0), 1.0), run.line_y)
            };
            let baseline = font.baseline();
            let image = font
                .swash
                .get_image(&mut font.fonts, physical.cache_key)
                .as_ref()
                .unwrap();
            // the image's first row with anything in it (an emoji's may start transparent)
            let bytes = match image.content {
                SwashContent::Mask => 1,
                _ => 4,
            };
            let row = image.placement.width as usize * bytes;
            let lead = image
                .data
                .chunks(row)
                .position(|r| r.iter().skip(bytes - 1).step_by(bytes).any(|&c| c > 0))
                .unwrap() as i32;
            let want = baseline + physical.y - image.placement.top + lead;
            let stride = usize::from(w * cells);
            let first = (0..usize::from(h))
                .find(|&y| drawn[y * stride..(y + 1) * stride].iter().any(|&p| p > 0))
                .unwrap() as i32;
            assert_eq!(
                first,
                want.max(0),
                "{text}: its own line puts its top at {}",
                line_y.round() as i32 + physical.y - image.placement.top
            );
        }
    }

    /// A font's bytes with the table directory alone: `tags`, each a record of 16 bytes.
    fn directory(tags: &[&[u8; 4]]) -> Vec<u8> {
        let mut out = vec![0, 1, 0, 0];
        out.extend((tags.len() as u16).to_be_bytes());
        out.extend([0; 6]);
        for tag in tags {
            out.extend(tag.as_slice());
            out.extend([0; 12]);
        }
        out
    }

    #[test]
    fn a_table_is_found_in_a_font_and_in_a_face_of_a_collection() {
        let colr = directory(&[b"cmap", b"COLR", b"glyf"]);
        let plain = directory(&[b"cmap", b"glyf", b"loca"]);
        assert!(has_table(&colr, 0, *b"COLR"));
        assert!(!has_table(&plain, 0, *b"COLR"));
        assert!(has_table(&plain, 0, *b"loca"));
        // a collection: the plain face first, the colour one second
        let mut ttc = b"ttcf".to_vec();
        ttc.extend([0, 1, 0, 0]);
        ttc.extend(2u32.to_be_bytes());
        let first = 12 + 8;
        ttc.extend((first as u32).to_be_bytes());
        ttc.extend(((first + plain.len()) as u32).to_be_bytes());
        ttc.extend(&plain);
        ttc.extend(&colr);
        assert!(!has_table(&ttc, 0, *b"COLR"));
        assert!(has_table(&ttc, 1, *b"COLR"));
        assert!(!has_table(&ttc, 2, *b"COLR"), "no third face");
        // what is not a font, or is cut short, has no table
        for broken in [&b""[..], b"ttcf", &colr[..20], &ttc[..14]] {
            assert!(!has_table(broken, 0, *b"COLR"), "{broken:?}");
        }
        // the system's own files, where they are: Cascadia Mono has none, Segoe UI Emoji has one
        for (path, colour) in [
            ("C:/Windows/Fonts/CascadiaMono.ttf", false),
            ("C:/Windows/Fonts/seguiemj.ttf", true),
        ] {
            if let Ok(bytes) = std::fs::read(path) {
                assert_eq!(has_table(&bytes, 0, *b"COLR"), colour, "{path}");
            }
        }
    }

    #[test]
    fn only_an_inkless_glyph_of_a_colour_font_that_should_show_counts_as_missing() {
        // a colour emoji swash painted nothing of (COLRv1): handed on, never a blank cell
        assert!(inkless_counts_as_missing(false, true, "\u{1F642}"));
        assert!(inkless_counts_as_missing(
            false,
            true,
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"
        ));
        // drawn: kept
        assert!(!inkless_counts_as_missing(true, true, "\u{1F642}"));
        // a blank glyph of a font without COLR (U+2800 in Cascadia Mono, a space): blank
        assert!(!inkless_counts_as_missing(false, false, "\u{2800}"));
        assert!(!inkless_counts_as_missing(false, false, " "));
        // a colour font's own blanks and joiners show nothing anyway
        for quiet in [" ", "\u{FE0F}", "\u{200D}", "\u{E0067}\u{E007F}", ""] {
            assert!(invisible(quiet), "{quiet:?}");
            assert!(!inkless_counts_as_missing(false, true, quiet), "{quiet:?}");
        }
        for shown in ["\u{2800}", "a", "\u{20E3}", "修"] {
            assert!(!invisible(shown), "{shown:?}");
        }
    }

    /// A font of two glyphs, made here. Glyph 1 is either a triangle or an empty
    /// outline. An optional COLR table has no layers for swash to render.
    fn test_font(family: &str, codepoint: char, colr: bool, right_tip: Option<bool>) -> Vec<u8> {
        fixture_font(family, &codepoint.to_string(), colr, right_tip, false)
    }

    fn fixture_font(
        family: &str,
        text: &str,
        colr: bool,
        right_tip: Option<bool>,
        joined: bool,
    ) -> Vec<u8> {
        triangle_font(family, text, colr, right_tip, joined, [100, 0, 400, 500])
    }

    fn triangle_font(
        family: &str,
        text: &str,
        colr: bool,
        right_tip: Option<bool>,
        joined: bool,
        [left, bottom, width, height]: [i16; 4],
    ) -> Vec<u8> {
        fn be(parts: &[&[u8]]) -> Vec<u8> {
            parts.concat()
        }
        let (u16b, i16b, u32b) = (
            |v: u16| v.to_be_bytes().to_vec(),
            |v: i16| v.to_be_bytes().to_vec(),
            |v: u32| v.to_be_bytes().to_vec(),
        );
        let head = be(&[
            &u16b(1),
            &u16b(0),
            &u32b(0x0001_0000),
            &u32b(0),
            &u32b(0x5F0F_3CF5),
            &u16b(0x000B),
            &u16b(1000),
            &[0; 16],
            &i16b(0),
            &i16b(-200),
            &i16b(600),
            &i16b(800),
            &u16b(0),
            &u16b(8),
            &i16b(2),
            &i16b(0),
            &i16b(0),
        ]);
        assert_eq!(head.len(), 54);
        let hhea = be(&[
            &u16b(1),
            &u16b(0),
            &i16b(800),
            &i16b(-200),
            &i16b(0),
            &u16b(600),
            &i16b(0),
            &i16b(0),
            &i16b(600),
            &i16b(1),
            &i16b(0),
            &i16b(0),
            &[0; 8],
            &i16b(0),
            &u16b(2),
        ]);
        assert_eq!(hhea.len(), 36);
        let maxp = be(&[&u32b(0x0000_5000), &u16b(2)]);
        let hmtx = be(&[&u16b(600), &i16b(0), &u16b(600), &i16b(left.min(0))]);
        // Format 12 maps each component to the triangle. Optionally declare
        // the default variation for the first character in format 14.
        let mut chars: Vec<_> = text
            .chars()
            .filter(|c| !matches!(c, '\u{fe0e}' | '\u{fe0f}'))
            .collect();
        let components = chars.len();
        let selector = text
            .chars()
            .nth(1)
            .filter(|c| joined && matches!(c, '\u{fe0e}' | '\u{fe0f}'));
        if matches!(family, "Grid" | "Left" | "Right") {
            chars.push('0');
        }
        chars.sort_unstable();
        chars.dedup();
        let count = chars.len() as u32;
        let mut cmap = be(&[&u16b(0), &u16b(if selector.is_some() { 2 } else { 1 })]);
        if selector.is_some() {
            cmap.extend(be(&[&u16b(0), &u16b(5), &u32b(20 + 16 + 12 * count)]));
        }
        cmap.extend(be(&[
            &u16b(3),
            &u16b(10),
            &u32b(if selector.is_some() { 20 } else { 12 }),
            &u16b(12),
            &u16b(0),
            &u32b(16 + 12 * count),
            &u32b(0),
            &u32b(count),
        ]));
        for ch in chars {
            cmap.extend(be(&[&u32b(ch.into()), &u32b(ch.into()), &u32b(1)]));
        }
        if let Some(vs) = selector {
            cmap.extend(be(&[
                &u16b(14),
                &u32b(29),
                &u32b(1),
                &u32b(vs.into())[1..],
                &u32b(21),
                &u32b(0),
                &u32b(1),
                &u32b(text.chars().next().unwrap().into())[1..],
                &[0],
            ]));
        }
        // A triangle offset inside the glyph box, with three on-curve points.
        let mut glyf = Vec::new();
        if let Some(right) = right_tip {
            let (start, dx) = if right {
                (left, width)
            } else {
                (left + width, -width)
            };
            glyf = be(&[
                &i16b(1),
                &i16b(left),
                &i16b(bottom),
                &i16b(left + width),
                &i16b(bottom + height),
                &u16b(2),
                &u16b(0),
                &[1, 1, 1],
                &i16b(start),
                &i16b(dx),
                &i16b(-dx),
                &i16b(bottom),
                &i16b(height / 2),
                &i16b(height / 2),
                &[0],
            ]);
        }
        let loca = be(&[&u16b(0), &u16b(0), &u16b((glyf.len() / 2) as u16)]);
        glyf.resize(glyf.len().max(4), 0);
        let postscript = family.replace(' ', "");
        let names: [(u16, &str); 2] = [(1, family), (6, &postscript)];
        let strings: Vec<Vec<u8>> = names
            .iter()
            .map(|(_, s)| s.encode_utf16().flat_map(u16::to_be_bytes).collect())
            .collect();
        let mut name = be(&[&u16b(0), &u16b(2), &u16b(6 + 12 * 2)]);
        let mut at = 0u16;
        for ((id, _), s) in names.iter().zip(&strings) {
            let len = s.len() as u16;
            name.extend(be(&[
                &u16b(3),
                &u16b(1),
                &u16b(0x409),
                &u16b(*id),
                &u16b(len),
                &u16b(at),
            ]));
            at += len;
        }
        name.extend(strings.concat());
        let post = be(&[
            &u32b(0x0003_0000),
            &u32b(0),
            &i16b(-100),
            &i16b(50),
            &u32b(u32::from(!matches!(
                family,
                "Symbols Nerd Font" | "JetBrainsMono Nerd Font"
            ))),
            &[0; 16],
        ]);
        let colr_table = be(&[&u16b(0), &u16b(0), &u32b(14), &u32b(14), &u16b(0)]);
        let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
            (b"cmap", cmap),
            (b"glyf", glyf),
            (b"head", head),
            (b"hhea", hhea),
            (b"hmtx", hmtx),
            (b"loca", loca),
            (b"maxp", maxp),
            (b"name", name),
            (b"post", post),
        ];
        if colr {
            tables.push((b"COLR", colr_table));
        }
        if joined && components > 1 {
            // One DFLT script, one required ligature. N copies of glyph 1
            // become a single glyph 1, so the result is pixel-comparable.
            let mut words: Vec<u16> = vec![1, 0, 10, 30, 44];
            words.extend([1, 0x4446, 0x4c54, 8, 4, 0, 0, 0xffff, 1, 0]); // DFLT
            words.extend([1, 0x726c, 0x6967, 8, 0, 1, 0]); // rlig
            words.extend([1, 4, 4, 0, 1, 8]); // ligature lookup
            words.extend([1, 8, 1, 14, 1, 1, 1, 1, 4, 1, components as u16]);
            words.extend(std::iter::repeat_n(1, components - 1));
            tables.push((
                b"GSUB",
                words.into_iter().flat_map(u16::to_be_bytes).collect(),
            ));
        }
        tables.sort_by_key(|(tag, _)| **tag);
        let count = tables.len() as u16;
        let mut out = be(&[&u32b(0x0001_0000), &u16b(count), &[0; 6]]);
        let mut offset = 12 + 16 * tables.len();
        let mut data = Vec::new();
        for (tag, table) in &tables {
            out.extend(be(&[
                tag.as_slice(),
                &u32b(0),
                &u32b(offset as u32),
                &u32b(table.len() as u32),
            ]));
            data.extend(table);
            while data.len() % 4 != 0 {
                data.push(0);
            }
            offset = 12 + 16 * tables.len() + data.len();
        }
        out.extend(data);
        out
    }

    /// The bold font's file was removed or replaced after its names were read.
    #[test]
    fn a_face_whose_file_is_gone_draws_a_glyph_or_the_box_and_never_fails() {
        let mut db = fontdb::Database::new();
        db.load_font_data(fixture_font("Grid", "ab", false, Some(true), false));
        let mut gone = db.faces().next().unwrap().clone();
        gone.weight = fontdb::Weight::BOLD;
        gone.source = fontdb::Source::File("a font that is not there.ttf".into());
        let gone = db.push_face_info(gone);
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let glyphs = FontGlyphs::new(fonts, Some("Grid".into()), 1., "fixtures");
        assert_eq!(glyphs.grid_faces[Face::Bold as usize], Some(gone));
        let mut glyphs = Layered::new(Some(glyphs), crate::glyphs::MissingBoxes::new(1.));
        let strike = crate::glyphs::strike(&glyphs, 1.);
        for text in ["a", "b", "z", "a\u{301}", "\u{e0a0}"] {
            for face in [Face::Bold, Face::BoldItalic, Face::Regular] {
                let key = crate::glyphs::key_for(&mut glyphs, strike, text, [8, 16], face);
                let drawn = crate::glyphs::bitmap_for(&mut glyphs, text, &key, face).unwrap();
                assert!(drawn.pixels.iter().any(|&p| p > 0), "{text:?} {face:?}");
            }
        }
    }

    fn cluster_fonts(grid: &str, fallback: Option<&str>) -> FontGlyphs {
        let mut db = fontdb::Database::new();
        db.load_font_data(fixture_font("Grid", grid, false, Some(true), false));
        if let Some(text) = fallback {
            db.load_font_data(fixture_font("Fallback", text, false, Some(false), true));
        }
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        FontGlyphs::new(fonts, Some("Grid".into()), 1., "fixtures")
    }

    fn at_sizes(font: &mut FontGlyphs, mut check: impl FnMut(&mut FontGlyphs, u16, u16, f64)) {
        for size in [8, 16, 64] {
            for scale in [1., 1.25, 1.5, 2., 3.] {
                let mut console = Console {
                    size,
                    ..Console::default()
                };
                if scale == 1.5 {
                    console.style.letter_spacing = 1;
                    console.style.line_height = 150;
                }
                font.set_console(&console, scale);
                let cell = font.cell();
                check(font, cell.width as u16, cell.height as u16, scale);
            }
        }
    }

    fn fallback_triangle(text: &str, bounds: [i16; 4]) -> FontGlyphs {
        let mut db = fontdb::Database::new();
        db.load_font_data(test_font("Grid", 'a', false, Some(true)));
        db.load_font_data(triangle_font(
            "Fallback",
            text,
            false,
            Some(true),
            false,
            bounds,
        ));
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        FontGlyphs::new(fonts, Some("Grid".into()), 1., "fixtures")
    }

    fn edges(mask: &[u8], width: u16) -> [i32; 4] {
        let w = i32::from(width);
        let mut bounds = [w, mask.len() as i32, 0, 0];
        for (i, _) in mask.iter().enumerate().filter(|(_, a)| **a > 0) {
            let (x, y) = (i as i32 % w, i as i32 / w);
            let [l, t, r, b] = bounds;
            bounds = [l.min(x), t.min(y), r.max(x + 1), b.max(y + 1)];
        }
        assert!(bounds[2] > 0, "empty mask");
        bounds
    }

    #[test]
    fn fallback_ink_wider_than_its_advance_keeps_the_tip_and_baseline() {
        let mut font = fallback_triangle("→", [0, 0, 1600, 800]);
        at_sizes(&mut font, |font, w, h, _| {
            let mask = font.draw("→", w, h).unwrap();
            let [l, t, r, b] = edges(&mask, w);
            assert_eq!((l, r, b), (0, i32::from(w), font.baseline()));
            assert!(
                (2 * (b - t) - (r - l)).abs() <= 3,
                "{w}x{h}: {l} {t} {r} {b}"
            );
        });
    }

    #[test]
    fn fallback_ink_above_and_below_the_line_fits_and_is_centred() {
        let mut font = fallback_triangle("①", [0, -800, 600, 2400]);
        at_sizes(&mut font, |font, w, h, _| {
            let [l, t, r, b] = edges(&font.draw("①", w, h).unwrap(), w);
            assert_eq!((t, b), (0, i32::from(h)));
            assert!((l + r - i32::from(w)).abs() <= 1);
            assert!(((r - l) as f32 - f32::from(h) / 4.).abs() <= 1.5);
        });
    }

    #[test]
    fn fallback_negative_bearing_moves_the_whole_outline_inside() {
        let mut font = fallback_triangle("→", [-300, 0, 400, 500]);
        at_sizes(&mut font, |font, w, h, _| {
            let [l, _, r, b] = edges(&font.draw("→", w, h).unwrap(), w);
            assert!((l + r - i32::from(w)).abs() <= 1);
            assert!(((r - l) as f32 - font.font_px * 0.4).abs() <= 2.);
            assert_eq!(b, font.baseline());
        });
    }

    #[test]
    fn fallback_wide_cluster_scales_base_and_mark_together() {
        let text = "x\u{332}";
        let mut font = fallback_triangle(text, [0, 0, 1800, 600]);
        assert_eq!(font.cluster(text, Face::Regular).unwrap().glyphs.len(), 2);
        at_sizes(&mut font, |font, w, h, _| {
            let w = 2 * w;
            let mask = font.draw(text, w, h).unwrap();
            let [l, t, r, b] = edges(&mask, w);
            assert_eq!((l, r), (0, i32::from(w)));
            // A larger box captures both original outlines without clipping.
            let large = (4. * font.font_px) as u16;
            let baseline = font.baseline;
            font.baseline = i32::from(large / 2);
            let full = font.draw(text, large, large).unwrap();
            font.baseline = baseline;
            let [x, y, right, bottom] = edges(&full, large);
            let ratio = f32::from(w) / (right - x) as f32;
            // Fractional first and last rows both count as ink. Check their
            // positions relative to the baseline, including a clamped descent.
            let descent = (bottom - i32::from(large / 2)) as f32 * ratio;
            let end = (baseline as f32 + descent).min(f32::from(h));
            let start = end - (bottom - y) as f32 * ratio;
            assert!(
                (t as f32 - start).abs() <= 1. && (b as f32 - end).abs() <= 1.,
                "{w}x{h}: {t}..{b}, expected {start}..{end}"
            );
            let base = edges(&font.draw("x", w, h).unwrap(), w);
            assert!(b - t > base[3] - base[1], "missing mark at {w}x{h}");
        });
    }

    #[test]
    fn grid_overhang_keeps_the_original_crop_at_every_size() {
        let bytes = triangle_font("Grid", "a", false, Some(true), false, [-200, 0, 1400, 800]);
        let mut font = FontGlyphs::from_bytes(bytes, 1.).unwrap();
        at_sizes(&mut font, |font, w, h, _| {
            // Without fitting: the advance centred and the native raster clipped.
            let (id, glyph, advance) = font.ascii_grid_glyph("a", Face::Regular).unwrap();
            let x = ((f32::from(w) - advance) / 2.).round().max(0.);
            let (key, x, _) = cosmic_text::CacheKey::new(
                id,
                glyph,
                font.font_px,
                (x, 0.),
                font.weight(Face::Regular),
                cosmic_text::CacheKeyFlags::empty(),
            );
            let image = font.swash.get_image_uncached(&mut font.fonts, key).unwrap();
            let p = image.placement;
            let mut original = vec![0; usize::from(w) * usize::from(h)];
            for (i, dst) in original.iter_mut().enumerate() {
                let sx = i as i32 % i32::from(w) - x - p.left;
                let sy = i as i32 / i32::from(w) - font.baseline() + p.top;
                if (0..p.width as i32).contains(&sx) && (0..p.height as i32).contains(&sy) {
                    *dst = coverage(&image, sy as usize * p.width as usize + sx as usize);
                }
            }
            assert_eq!(font.draw("a", w, h).unwrap(), original);
            assert_eq!(
                font.draw_shaped(
                    "a",
                    w.into(),
                    h.into(),
                    vec![0; original.len()],
                    Face::Regular
                )
                .unwrap(),
                original
            );
        });
    }

    #[test]
    fn fitting_fallback_matches_the_original_grid_masks() {
        let mut font = cluster_fonts("a", Some("→"));
        let mut reference =
            FontGlyphs::from_bytes(test_font("Left", 'a', false, Some(false)), 1.).unwrap();
        at_sizes(&mut font, |font, w, h, scale| {
            reference.set_console(&font.console, scale);
            for width in [w, 2 * w] {
                let expected = reference.draw("a", width, h).unwrap();
                assert_eq!(font.draw("→", width, h).unwrap(), expected);
                assert_eq!(font.draw("→\u{fe0e}", width, h).unwrap(), expected);
            }
        });
    }

    #[test]
    fn programming_ligatures_keep_one_advance_per_cell() {
        use crate::cells::{CellLayers, CellLook, prepare_cells};
        use xiu_core::grid::Margins;
        use xiu_term::{Config, Term};
        for text in ["!=", "->", "===", "www"] {
            let bytes = fixture_font("Grid", text, false, Some(true), true);
            let mut font = FontGlyphs::from_bytes(bytes, 1.).unwrap();
            assert_eq!(font.cluster(text, Face::Regular).unwrap().glyphs.len(), 1);
            at_sizes(&mut font, |font, w, h, scale| {
                for (prefix, columns) in [("", 1), ("\x1b#6", 2)] {
                    let mut term = Term::new(Config {
                        cols: 10,
                        rows: 1,
                        ..Config::default()
                    });
                    term.advance(format!("{prefix}{text}\x1b[1;2H").as_bytes());
                    let mut layers = CellLayers::default();
                    prepare_cells(
                        &term,
                        CellLook::LINE_SHELL,
                        font.cell(),
                        Margins::even(0),
                        scale,
                        false,
                        &mut layers,
                    );
                    assert_eq!(layers.text.len(), text.len());
                    let step = f32::from(w * columns);
                    assert_eq!(layers.front.last().unwrap().rect[0], step);
                    for (i, instance) in layers.text.iter().enumerate() {
                        assert_eq!(instance.rect, [i as f32 * step, 0., step, f32::from(h)]);
                        let mut scratch = String::new();
                        let cell = instance.glyph.unwrap().text(&term, &mut scratch);
                        assert_eq!(cell, &text[i..i + 1]);
                        let fast = font.draw(cell, w, h).unwrap();
                        let shaped = font
                            .draw_shaped(
                                cell,
                                w.into(),
                                h.into(),
                                vec![0; fast.len()],
                                Face::Regular,
                            )
                            .unwrap();
                        assert_eq!(fast, shaped);
                    }
                }
            });
        }
    }

    const JOINED: [&str; 4] = ["👨\u{200d}👩\u{200d}👧", "🇨🇦", "1\u{fe0f}\u{20e3}", "👍🏽"];

    #[test]
    fn cluster_uses_the_ligature_face_at_the_supplied_width() {
        for text in JOINED {
            let mut font = cluster_fonts(text, Some(text));
            let id = font.fonts.db().faces().last().unwrap().id;
            let mut reference =
                FontGlyphs::from_bytes(test_font("Left", '0', false, Some(false)), 1.).unwrap();
            assert_eq!(
                font.source(text),
                Some(font.single_face_signature(id)),
                "{text}"
            );
            for w in [10, 20] {
                let expected = reference.draw("0", w, 20).unwrap();
                assert!(expected.iter().any(|&p| p > 0));
                assert_eq!(font.draw(text, w, 20).unwrap(), expected, "{text}");
            }
        }
    }

    #[test]
    fn cluster_without_a_ligature_gets_one_box_for_both_cells() {
        use crate::glyphs::{GlyphSource, missing_box, missing_line};
        for text in JOINED {
            let mut font = cluster_fonts(text, None);
            assert_eq!(font.source(text), None, "{text}");
            let expected = missing_box(20, 20, missing_line(font.font_px));
            let mut source = Layered::new(Some(font), MissingBoxes::new(1.));
            assert_eq!(source.rasterize(text, 20, 20), expected, "{text}");
        }
    }

    #[test]
    fn cluster_selects_the_declared_variation_and_caches_each_choice() {
        for (text, other) in [("❤\u{fe0f}", "❤\u{fe0e}"), ("❤\u{fe0e}", "❤\u{fe0f}")] {
            let mut font = cluster_fonts("❤ ", Some(text));
            let grid = font.single_face_signature(font.grid.unwrap());
            let fallback = font.fonts.db().faces().last().unwrap().id;
            let variant = font.single_face_signature(fallback);
            assert_eq!(font.source(text), Some(variant), "{text:?}");
            assert_eq!(font.source(other), Some(grid));
            let cached = font.cluster(text, Face::Regular).unwrap();
            assert_eq!(cached.glyphs.len(), 1);
            assert_eq!(font.source(text), Some(variant));
            assert!(font.draw(text, 20, 20).is_some());
            assert!(Arc::ptr_eq(
                &cached,
                &font.cluster(text, Face::Regular).unwrap()
            ));
        }
    }

    #[test]
    fn cluster_cache_bounds_misses_and_skips_oversized_labels() {
        let mut font = cluster_fonts("0", None);
        for i in 0..=CLUSTERS_PER_FACE {
            let base = char::from_u32(0xe100 + i as u32).unwrap();
            let text = format!("{base}\u{fe0f}");
            assert_eq!(font.source(&text), None);
            let cache = &font.clusters[Face::Regular as usize];
            assert!(matches!(cache.get(text.as_str()), Some(None)));
            assert!(cache.len() <= CLUSTERS_PER_FACE);
        }
        let long = format!("0\u{fe0f}{}", "\u{301}".repeat(150));
        assert_eq!(font.source(&long), None);
        assert!(!font.clusters[Face::Regular as usize].contains_key(long.as_str()));
    }

    #[test]
    fn drawn_glyphs_are_kept_by_the_atlas_alone() {
        let mut font = cluster_fonts("x\u{332}", None);
        for text in ["x", "\u{332}", "x\u{332}", "0"] {
            assert!(font.draw(text, 10, 20).is_some(), "{text:?}");
        }
        assert!(font.swash.image_cache.is_empty());
        let mut symbols = arrow_fonts();
        assert!(
            symbols
                .font_mut()
                .unwrap()
                .draw("\u{e0a0}", 10, 20)
                .is_some()
        );
        assert!(symbols.font().unwrap().swash.image_cache.is_empty());
    }

    #[test]
    fn cluster_combining_mark_needs_one_face_for_base_and_mark() {
        let text = "x\u{332}";
        let mut split = cluster_fonts("x", Some("\u{332}"));
        assert_eq!(split.source(text), None);
        assert_eq!(split.draw(text, 10, 20), None);
        let mut font = cluster_fonts(text, Some("\u{332}"));
        assert_eq!(font.source(text), font.source("x"));
        assert!(font.draw(text, 10, 20).is_some());
    }

    /// The same metrics, opposite outlines. Both sources are memory-only.
    pub(crate) fn arrow_fonts() -> SystemGlyphs {
        let mut db = fontdb::Database::new();
        db.load_font_data(test_font("Right", '\u{e0a0}', false, Some(true)));
        db.load_font_data(test_font("Left", '\u{e0a0}', false, Some(false)));
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        Layered::new(
            Some(FontGlyphs::new(fonts, Some("Right".into()), 1., "fixtures")),
            MissingBoxes::new(1.),
        )
    }

    #[test]
    fn profile_family_uses_only_installed_names_and_rekeys_the_shape_and_bitmap() {
        use crate::glyphs::GlyphSource;
        let mut glyphs = arrow_fonts();
        let original = glyphs.grid_face();
        let signature = glyphs.source("0");
        assert_eq!(glyphs.source("\u{e0a0}"), signature);
        let mask = glyphs.rasterize("0", 10, 21);
        let mut console = Console {
            font: Some("leFT".into()),
            ..Console::default()
        };
        glyphs.set_console(&console, 1.);
        assert_eq!(glyphs.font().unwrap().family(), Some("Left"));
        assert_ne!(glyphs.grid_face(), original);
        assert_ne!(glyphs.source("0"), signature);
        assert_eq!(glyphs.source("\u{e0a0}"), glyphs.source("0"));
        assert_ne!(glyphs.rasterize("0", 10, 21), mask);
        for bad in ["Left.ttf", "file:///Left", "absent", "Left, Right"] {
            console.font = Some(bad.into());
            glyphs.set_console(&console, 1.);
            assert_eq!(glyphs.font().unwrap().family(), Some("Right"));
            assert_eq!(glyphs.grid_face(), original);
            assert_eq!(glyphs.source("0"), signature);
            assert_eq!(glyphs.rasterize("0", 10, 21), mask);
        }
    }

    #[test]
    fn profile_line_height_repositions_ink_and_rekeys_the_strike_at_scene_scale() {
        use crate::glyphs::{GlyphSource, console_strike};
        let mut glyphs = arrow_fonts();
        let mut console = Console {
            size: 20,
            ..Console::default()
        };
        console.style.letter_spacing = 3;
        glyphs.set_console(&console, 1.25);
        let first = console_strike(&glyphs, 1.25, &console);
        assert_eq!(f32::from_bits(first.pixel_size_bits), 25.);
        let baseline = glyphs.font().unwrap().baseline();
        assert_eq!(
            glyphs.cell(),
            CellSize {
                width: 19,
                height: 33
            }
        );
        console.style.line_height = 170;
        glyphs.set_console(&console, 1.25);
        assert_ne!(console_strike(&glyphs, 1.25, &console), first);
        assert_eq!(
            glyphs.cell(),
            CellSize {
                width: 19,
                height: 43
            }
        );
        assert_eq!(glyphs.font().unwrap().baseline(), baseline + 5);
        let mut fallback = MissingBoxes::new(1.);
        fallback.set_console(&console, 1.25);
        assert_eq!(fallback.cell(), glyphs.cell());
    }

    #[test]
    fn banner_prefetch_supplies_the_rasterizers_exact_face_hash() {
        let mut db = fontdb::Database::new();
        db.load_font_data(test_font("Grid", '0', false, Some(true)));
        let cjk = test_font("Banner fallback", '修', false, Some(false));
        let expected = face_identity(&cjk, 0);
        db.load_font_data(cjk);
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let mut glyphs = FontGlyphs::new(fonts, Some("Grid".into()), 1., "fixtures");
        let grid_id = glyphs.grid.expect("grid face resolved");
        glyphs.prefetch_banner_faces();
        let id = *glyphs
            .faces
            .keys()
            .find(|&&id| id != grid_id)
            .expect("banner fallback cached");
        assert_eq!(glyphs.face(id), (expected, 0));
        let count = glyphs.faces.len();
        glyphs.prefetch_banner_faces();
        assert_eq!(glyphs.faces.len(), count);
    }

    #[test]
    fn draw_hands_on_an_inkless_glyph_of_a_colour_font_and_keeps_a_plain_fonts_blank() {
        // the same empty glyph for U+1F642: from a font with a COLR table it is a colour glyph
        // swash could not paint (handed on, never a blank cell); from one without, the font's own
        // blank (drawn blank). Without the rule in `draw` the first would come out blank too.
        let text = "\u{1F642}";
        let colour = test_font("Xiu Inkless Test", '🙂', true, None);
        let plain = test_font("Xiu Inkless Test", '🙂', false, None);
        assert!(has_table(&colour, 0, *b"COLR") && !has_table(&plain, 0, *b"COLR"));
        let mut plain = FontGlyphs::from_bytes(plain, 1.25).expect("the plain font reads");
        let (w, h) = (plain.cell().width as u16 * 2, plain.cell().height as u16);
        assert_eq!(glyph_ids(&mut plain, text), vec![1], "found, not .notdef");
        let blank = plain.draw(text, w, h).expect("found and rendered: drawn");
        assert!(
            blank.iter().all(|&c| c == 0),
            "and blank, as the font has it"
        );
        let mut colour = FontGlyphs::from_bytes(colour, 1.25).expect("the colour font reads");
        assert_eq!(glyph_ids(&mut colour, text), vec![1]);
        assert_eq!(colour.draw(text, w, h), None, "handed on");
    }

    #[test]
    fn powerline_pictograms_use_the_grid_then_a_covering_mono_then_the_procedure() {
        use crate::glyphs::{GlyphSource, powerline};
        let mut db = fontdb::Database::new();
        for (name, codepoint, right) in [
            ("Symbols Nerd Font", '\u{e0a0}', false),
            ("JetBrainsMono Nerd Font Propo", '\u{e0a2}', false),
            ("A Mono PL", '\u{e0a0}', false),
            ("B Mono NF", '\u{e0a1}', false),
            ("Grid", '\u{e0a0}', true),
        ] {
            db.load_font_data(test_font(name, codepoint, false, Some(right)));
        }
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let mut font = FontGlyphs::new(fonts, Some("Grid".into()), 1., "fixtures");
        for (ch, family) in [('\u{e0a0}', "Grid"), ('\u{e0a1}', "B Mono NF")] {
            let (id, _, _) = font.powerline_glyph(ch, Face::Regular).unwrap();
            assert_eq!(font.fonts.db().face(id).unwrap().families[0].0, family);
        }
        assert!(font.powerline_glyph('\u{e0a2}', Face::Regular).is_none());
        let mut source = Layered::new(Some(font), MissingBoxes::new(1.));
        for (w, h) in [(19, 27), (3, 3)] {
            assert_eq!(
                source.rasterize("\u{e0a2}", w, h),
                powerline("\u{e0a2}", w, h).unwrap()
            );
        }
    }

    #[test]
    fn changing_the_covering_symbol_face_invalidates_only_its_grapheme_key() {
        use crate::glyphs::GlyphSource;
        let system = |symbol| {
            let mut db = fontdb::Database::new();
            db.load_font_data(test_font("Grid", '0', false, Some(true)));
            if let Some(right) = symbol {
                db.load_font_data(test_font("Installed NF", '\u{e0a1}', false, Some(right)));
            }
            Layered::new(
                Some(FontGlyphs::new(
                    FontSystem::new_with_locale_and_db("en-US".into(), db),
                    Some("Grid".into()),
                    1.,
                    "fixtures",
                )),
                MissingBoxes::new(1.),
            )
        };
        let mut absent = system(None);
        let mut installed = system(Some(true));
        let mut replaced = system(Some(false));
        assert_eq!(absent.grid_face(), installed.grid_face());
        assert_eq!(absent.source("0"), installed.source("0"));
        assert_ne!(absent.source("\u{e0a1}"), installed.source("\u{e0a1}"));
        assert_ne!(installed.source("\u{e0a1}"), replaced.source("\u{e0a1}"));
    }

    /// Fonts with a COLR table to draw emoji with: the files XIU_TEST_FONTS names (paths as the
    /// OS separates them; e.g. a COLRv1-only Noto Color Emoji, which no OS here has as the
    /// emoji font Xiu falls back to) and the system's own colour faces.
    fn colour_fonts() -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        if let Some(given) = std::env::var_os("XIU_TEST_FONTS") {
            for path in std::env::split_paths(&given) {
                let bytes = std::fs::read(&path).expect("a font XIU_TEST_FONTS names");
                out.push((path.display().to_string(), bytes));
            }
        }
        let fonts = FontSystem::new();
        let mut seen = std::collections::HashSet::new();
        // the emoji faces only: reading every file's table directory would map every font
        for face in fonts
            .db()
            .faces()
            .filter(|f| f.families.iter().any(|(name, _)| name.contains("Emoji")))
        {
            let path = match &face.source {
                fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => path.clone(),
                fontdb::Source::Binary(_) => continue,
            };
            if !seen.insert(path.clone()) {
                continue;
            }
            let colour = fonts
                .db()
                .with_face_data(face.id, |data, index| has_table(data, index, *b"COLR"))
                .unwrap_or(false);
            if colour && let Ok(bytes) = std::fs::read(&path) {
                out.push((path.display().to_string(), bytes));
            }
        }
        out.retain(|(_, bytes)| has_table(bytes, 0, *b"COLR"));
        out
    }

    #[test]
    fn an_emoji_from_a_colour_font_is_drawn_or_handed_on_never_left_blank() {
        // a COLRv1 glyph swash cannot paint comes out without ink: it is handed on whole (to
        // the hollow box) instead of vanishing
        let fonts = colour_fonts();
        if fonts.is_empty() {
            eprintln!("no font with a COLR table here: skipped");
        }
        for (path, bytes) in fonts {
            let Some(mut font) = FontGlyphs::from_bytes(bytes, 1.25) else {
                continue;
            };
            let (w, h) = (font.cell().width as u16 * 2, font.cell().height as u16);
            for text in [
                "\u{1F642}",
                "\u{2764}\u{FE0F}",
                "1\u{FE0F}\u{20E3}",
                "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            ] {
                let ids = glyph_ids(&mut font, text);
                let drawn = font.draw(text, w, h);
                eprintln!(
                    "{path}: {text:?} shapes to {ids:?}: {}",
                    match &drawn {
                        None => "handed on",
                        Some(d) if d.iter().any(|&c| c > 0) => "drawn",
                        Some(_) => "BLANK",
                    }
                );
                if let Some(d) = drawn {
                    assert!(d.iter().any(|&c| c > 0), "{path}: {text:?} left blank");
                }
            }
        }
    }

    #[test]
    fn cjk_miss_shapes_once_across_source_and_draw() {
        let mut db = fontdb::Database::new();
        db.load_font_data(test_font("Grid", '0', false, Some(true)));
        db.load_font_data(test_font("CJK Fallback", '修', false, Some(false)));
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let mut glyphs = FontGlyphs::new(fonts, Some("Grid".into()), 1.0, "fixtures");
        let (w, h) = (glyphs.cell().width as u16, glyphs.cell().height as u16);

        let before = glyphs.buffer_shapes;
        let grid_id = glyphs.grid.unwrap();
        let src = glyphs.source("修").expect("CJK fallback supplies 修");
        assert_ne!(src, glyphs.single_face_signature(grid_id));
        let pixels = glyphs.draw("修", w * 2, h).expect("CJK fallback draws 修");
        assert!(pixels.iter().any(|&p| p > 0), "修 draws ink");
        assert_eq!(
            glyphs.buffer_shapes - before,
            1,
            "source + draw on a CJK miss must shape once (2 without single-pass reuse)"
        );
    }

    #[test]
    fn ascii_grid_miss_skips_buffer_shaping_with_pixel_exact_parity() {
        let mut db = fontdb::Database::new();
        db.load_font_data(test_font("Grid", 'a', false, Some(true)));
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
        let mut fixture = FontGlyphs::new(fonts, Some("Grid".into()), 1.0, "fixtures");
        let (w, h) = (fixture.cell().width as u16, fixture.cell().height as u16);

        let before = fixture.buffer_shapes;
        let fast_src = fixture.source("a").expect("grid font has a");
        let fast_pixels = fixture.draw("a", w, h).expect("grid font draws a");
        assert_eq!(
            fixture.buffer_shapes, before,
            "ASCII grid-font miss must use 0 Buffer shapes"
        );
        assert!(fast_pixels.iter().any(|&p| p > 0), "a draws ink");

        fixture.last_shaped = None;
        let shaped_pixels = fixture
            .draw_shaped(
                "a",
                i32::from(w),
                i32::from(h),
                vec![0; usize::from(w) * usize::from(h)],
                Face::Regular,
            )
            .expect("shaped path draws a");
        assert_eq!(fixture.buffer_shapes, before + 1);
        assert_eq!(fast_pixels, shaped_pixels);
        let run = fixture.shape_buffer.layout_runs().next().unwrap();
        let shaped_id = run.glyphs[0].font_id;
        assert_eq!(fast_src, fixture.single_face_signature(shaped_id));

        // Full printable ASCII parity on the host's real grid font, when present.
        let Some((bytes, _)) = grid_font_alone() else {
            return;
        };
        let mut alone = FontGlyphs::from_bytes(bytes, 1.25).expect("grid font reads");
        let (w, h) = (alone.cell().width as u16, alone.cell().height as u16);
        let buf_len = usize::from(w) * usize::from(h);
        for b in b' '..=b'~' {
            let text = [b];
            let grapheme = std::str::from_utf8(&text).unwrap();
            let before = alone.buffer_shapes;
            let fast_src = alone.source(grapheme).expect("grid font has ASCII");
            let fast_pixels = alone.draw(grapheme, w, h).expect("grid font draws ASCII");
            assert_eq!(
                alone.buffer_shapes, before,
                "ASCII {grapheme:?} must not use Buffer shaping"
            );
            alone.last_shaped = None;
            let shaped_pixels = alone
                .draw_shaped(
                    grapheme,
                    i32::from(w),
                    i32::from(h),
                    vec![0; buf_len],
                    Face::Regular,
                )
                .expect("shaped path draws ASCII");
            assert_eq!(
                fast_pixels, shaped_pixels,
                "ASCII {grapheme:?} fast path must be pixel-identical to Buffer shaping"
            );
            let run = alone.shape_buffer.layout_runs().next().unwrap();
            let shaped_id = run.glyphs[0].font_id;
            assert_eq!(
                fast_src,
                alone.single_face_signature(shaped_id),
                "ASCII {grapheme:?} source digest must match shaped path"
            );
        }
    }

    const SYNTH_PAYLOAD: usize = 16 * 1024 * 1024;

    /// A synthetic single-face SFNT with a 16 MiB `glyf` payload. Returns the font, the `head`
    /// table offset and the payload offset.
    fn synthetic_16_mib_sfnt() -> (Vec<u8>, usize, usize) {
        let dir_end = 12 + 3 * 16;
        let head_off = dir_end;
        let head_len = 54usize;
        let cmap_off = head_off + 56;
        let cmap_len = 16usize;
        let glyf_off = cmap_off + cmap_len;
        let total = glyf_off + SYNTH_PAYLOAD;

        let mut font = vec![0u8; total];
        font[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        font[4..6].copy_from_slice(&3u16.to_be_bytes());
        let write_rec =
            |buf: &mut [u8], slot: usize, tag: &[u8; 4], csum: u32, off: usize, len: usize| {
                let at = 12 + slot * 16;
                buf[at..at + 4].copy_from_slice(tag);
                buf[at + 4..at + 8].copy_from_slice(&csum.to_be_bytes());
                buf[at + 8..at + 12].copy_from_slice(&(off as u32).to_be_bytes());
                buf[at + 12..at + 16].copy_from_slice(&(len as u32).to_be_bytes());
            };
        write_rec(&mut font, 0, b"cmap", 0x1111_2222, cmap_off, cmap_len);
        write_rec(&mut font, 1, b"glyf", 0x3333_4444, glyf_off, SYNTH_PAYLOAD);
        write_rec(&mut font, 2, b"head", 0x5555_6666, head_off, head_len);
        font[head_off..head_off + 4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        font[head_off + 8..head_off + 12].copy_from_slice(&0xDEAD_BEEFu32.to_be_bytes());
        (font, head_off, glyf_off)
    }

    /// A synthetic two-face TTC sharing one 16 MiB `glyf` payload. Returns the collection and
    /// the payload offset.
    fn synthetic_16_mib_ttc() -> (Vec<u8>, usize) {
        let face0_off = 12 + 8;
        let face1_off = face0_off + 12 + 16;
        let ttc_glyf_off = face1_off + 12 + 16;
        let mut ttc = vec![0u8; ttc_glyf_off + SYNTH_PAYLOAD];
        ttc[0..4].copy_from_slice(b"ttcf");
        ttc[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        ttc[8..12].copy_from_slice(&2u32.to_be_bytes());
        ttc[12..16].copy_from_slice(&(face0_off as u32).to_be_bytes());
        ttc[16..20].copy_from_slice(&(face1_off as u32).to_be_bytes());
        for (face_off, csum) in [(face0_off, 0xAAAA_0001u32), (face1_off, 0xBBBB_0002u32)] {
            ttc[face_off..face_off + 4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
            ttc[face_off + 4..face_off + 6].copy_from_slice(&1u16.to_be_bytes());
            let rec = face_off + 12;
            ttc[rec..rec + 4].copy_from_slice(b"glyf");
            ttc[rec + 4..rec + 8].copy_from_slice(&csum.to_be_bytes());
            ttc[rec + 8..rec + 12].copy_from_slice(&(ttc_glyf_off as u32).to_be_bytes());
            ttc[rec + 12..rec + 16].copy_from_slice(&(SYNTH_PAYLOAD as u32).to_be_bytes());
        }
        (ttc, ttc_glyf_off)
    }

    /// Payload positions probed by the structural "does not read the payload" checks: start,
    /// middle and end of the 16 MiB `glyf` table, plus a few spread in between.
    fn payload_probes(glyf_off: usize) -> [usize; 6] {
        let p = SYNTH_PAYLOAD;
        [0, 1, p / 3, p / 2, p - 2, p - 1].map(|at| glyf_off + at)
    }

    #[test]
    fn face_identity_of_16_mib_sfnt_tracks_directory_and_head() {
        let (mut font, head_off, _) = synthetic_16_mib_sfnt();
        let id = face_identity(&font, 0);
        assert_eq!(face_identity(&font, 0), id);
        // Directory checksum change invalidates identity.
        font[12 + 16 + 4] ^= 1;
        assert_ne!(face_identity(&font, 0), id);
        font[12 + 16 + 4] ^= 1;
        // head table revision / checkSumAdjustment change invalidates identity.
        font[head_off + 8] ^= 1;
        assert_ne!(face_identity(&font, 0), id);
        font[head_off + 8] ^= 1;
        assert_eq!(face_identity(&font, 0), id);
    }

    #[test]
    fn face_identity_of_16_mib_sfnt_does_not_read_the_payload() {
        // Structural proof that the identity is O(directory), not O(file): every payload byte
        // probed below can change without changing the identity. Hashing the whole payload (or
        // any sampled slice of it) would make one of these flips change the identity.
        let (mut font, _, glyf_off) = synthetic_16_mib_sfnt();
        let id = face_identity(&font, 0);
        for at in payload_probes(glyf_off) {
            font[at] ^= 0xA5;
            assert_eq!(
                face_identity(&font, 0),
                id,
                "payload byte at {at} must not feed the identity"
            );
        }
        // A whole-payload rewrite is invisible too; only the directory/head speak.
        font[glyf_off..].fill(0x5A);
        assert_eq!(face_identity(&font, 0), id);
    }

    #[test]
    fn face_identity_of_16_mib_ttc_distinguishes_faces_without_reading_payload() {
        let (mut ttc, glyf_off) = synthetic_16_mib_ttc();
        let f0 = face_identity(&ttc, 0);
        let f1 = face_identity(&ttc, 1);
        assert_ne!(f0, f1);
        for at in payload_probes(glyf_off) {
            ttc[at] ^= 0xA5;
        }
        assert_eq!(face_identity(&ttc, 0), f0);
        assert_eq!(face_identity(&ttc, 1), f1);
    }

    /// An outline against the bitmap of the same letter in the same box: the most any pixel's
    /// cover differs (of 255), how much the weight differs (the sums of all cover, as a share),
    /// and how far the place does (the two centres of the cover, in pixels).
    fn against_bitmap(outline: &Outline, bitmap: &[u8], w: u16, h: u16) -> (f32, f32, f32) {
        let (mut most, mut sums, mut centres) = (0.0f32, [0.0f32; 2], [[0.0f32; 2]; 2]);
        for (i, &drawn) in bitmap.iter().enumerate() {
            let (x, y) = ((i % usize::from(w)) as f32, (i / usize::from(w)) as f32);
            let cover = [
                outline.cover([x, y], [x + 1.0, y + 1.0]) * 255.0,
                f32::from(drawn),
            ];
            most = most.max((cover[0] - cover[1]).abs());
            for which in 0..2 {
                sums[which] += cover[which];
                centres[which][0] += cover[which] * (x + 0.5);
                centres[which][1] += cover[which] * (y + 0.5);
            }
        }
        assert_eq!(usize::from(h) * usize::from(w), bitmap.len());
        assert!(sums[1] > 0.0, "the bitmap has ink");
        let centre = |which: usize| centres[which].map(|c| c / sums[which]);
        let shift = (centre(0)[0] - centre(1)[0]).hypot(centre(0)[1] - centre(1)[1]);
        (most, (sums[0] - sums[1]).abs() / sums[1], shift)
    }

    /// At its own size an outline covers each pixel as the bitmap of the same letter does (the
    /// bitmap is that outline filled): within two levels of 255 a pixel, so nothing of its
    /// weight or its place changes when the one is drawn for the other. A font made here: its
    /// letter is a triangle with sharp corners, also one that reaches out of its box.
    #[test]
    fn an_outline_fills_its_box_as_the_bitmap_does_at_every_size() {
        for bounds in [[100, 0, 400, 500], [-200, 0, 1400, 800]] {
            let bytes = triangle_font("Grid", "a", false, Some(true), false, bounds);
            let mut font = FontGlyphs::from_bytes(bytes, 1.).unwrap();
            at_sizes(&mut font, |font, w, h, scale| {
                let outline = font
                    .outline_for("a", w, h, Face::Regular)
                    .expect("the letter has an outline");
                let bitmap = font.draw("a", w, h).unwrap();
                let (most, weight, shift) = against_bitmap(&outline, &bitmap, w, h);
                assert!(
                    most <= 2.0 && weight <= 0.002 && shift <= 0.01,
                    "{w}x{h} at {scale}: a pixel off by {most}, the weight by {weight}, the place by {shift}"
                );
            });
        }
    }

    /// The same with this computer's own grid font, every letter of ASCII, plain and bold:
    /// skipped where the system has no font of the list. A real font's curves are cut more
    /// coarsely by the code that fills its bitmaps than they are here (a small dot loses a
    /// fiftieth of its area there), so the limits are wider: no pixel off by more than 24 of
    /// 255, no letter's weight by more than 3 %, none's place by more than a tenth of a pixel.
    /// With Cascadia Mono at 1, 1.25 and 2 times the most were 18 of 255, 2 % and 0.07 px.
    #[test]
    fn the_grid_fonts_outlines_fill_their_boxes_as_its_bitmaps_do() {
        let Some((_, family)) = grid_font_alone() else {
            eprintln!("no font of the list on this system: skipped");
            return;
        };
        let mut worst = (0.0f32, 0.0f32, 0.0f32);
        let mut pieces = (0, 0);
        for scale in [1.0, 1.25, 2.0] {
            let mut font = system_glyphs(scale);
            let cell = crate::glyphs::GlyphSource::cell(&font);
            let (w, h) = (cell.width as u16, cell.height as u16);
            let font = font.font_mut().unwrap();
            for face in [Face::Regular, Face::Bold] {
                for letter in ('!'..='~').map(String::from) {
                    let outline = font
                        .outline_for(&letter, w, h, face)
                        .unwrap_or_else(|| panic!("{family}: {letter:?} has an outline"));
                    let bitmap = font.draw_for(&letter, w, h, face).unwrap();
                    let (most, weight, shift) = against_bitmap(&outline, &bitmap, w, h);
                    assert!(
                        most <= 24.0 && weight <= 0.03 && shift <= 0.1,
                        "{family} {letter:?} {face:?} at {scale}: a pixel off by {most}, the weight by {weight}, the place by {shift}"
                    );
                    worst = (worst.0.max(most), worst.1.max(weight), worst.2.max(shift));
                    pieces = (pieces.0 + outline.pieces().len(), pieces.1 + 1);
                }
            }
        }
        eprintln!(
            "{family}: at the most a pixel off by {} of 255, the weight by {:.5}, the place by {:.5} px; {} pieces a letter in the mean",
            worst.0,
            worst.1,
            worst.2,
            pieces.0 / pieces.1
        );
    }

    /// What is more than its outline filled keeps its bitmap: a cluster, a Powerline sign from
    /// a font, a glyph of a font that paints in colour, and a glyph of another font that is
    /// fitted into its box.
    #[test]
    fn what_is_not_its_outline_filled_has_no_outline() {
        // the font has the mark and the sign too: it is not for want of them
        let mut font = cluster_fonts("a\u{301}\u{e0a0}", None);
        let cell = font.cell();
        let (w, h) = (cell.width as u16, cell.height as u16);
        assert!(font.outline_for("a", w, h, Face::Regular).is_some());
        // bold of a family without a bold face is the plain letter
        assert_eq!(
            font.outline_for("a", w, h, Face::Bold),
            font.outline_for("a", w, h, Face::Regular)
        );
        assert_eq!(font.outline_for("a\u{301}", w, h, Face::Regular), None);
        assert_eq!(font.outline_for("\u{e0a0}", w, h, Face::Regular), None);
        assert_eq!(
            font.outline_for("b", w, h, Face::Regular),
            None,
            "not in it"
        );
        assert_eq!(font.outline_for(" ", w, h, Face::Regular), None, "no ink");
        let mut colour = FontGlyphs::from_bytes(test_font("Grid", 'a', true, Some(true)), 1.)
            .expect("the colour font reads");
        assert_eq!(colour.outline_for("a", w, h, Face::Regular), None);
        // another font's glyph: as it is where it fits, its bitmap where that is fitted
        let mut fits = fallback_triangle("→", [100, 0, 400, 500]);
        let outline = fits.outline_for("→", w, h, Face::Regular).expect("it fits");
        let bitmap = fits.draw("→", w, h).unwrap();
        let (most, ..) = against_bitmap(&outline, &bitmap, w, h);
        assert!(most <= 2.0, "{most}");
        let mut wide = fallback_triangle("→", [-200, 0, 1400, 800]);
        assert_eq!(wide.outline_for("→", w, h, Face::Regular), None);
    }

    /// Timing check kept as a bench: wall clock on a shared runner is not a correctness signal.
    /// Run with `cargo test -p xiu-render face_identity_16_mib_bench -- --ignored`.
    #[test]
    #[ignore = "wall-clock bench; structure is asserted by the non-ignored tests"]
    fn face_identity_16_mib_bench() {
        let (font, _, _) = synthetic_16_mib_sfnt();
        let (ttc, _) = synthetic_16_mib_ttc();
        let best = (0..5)
            .map(|_| {
                let began = std::time::Instant::now();
                std::hint::black_box(face_identity(std::hint::black_box(&font), 0));
                std::hint::black_box(face_identity(std::hint::black_box(&ttc), 0));
                std::hint::black_box(face_identity(std::hint::black_box(&ttc), 1));
                began.elapsed()
            })
            .min()
            .unwrap();
        assert!(
            best < std::time::Duration::from_millis(5),
            "best of 5 face_identity runs over 16 MiB fonts took {best:?} (expected < 5 ms)"
        );
    }
}
