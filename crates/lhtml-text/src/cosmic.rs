//! The text system over cosmic-text 0.19, the version Xiu draws with, so one font stack serves
//! both: fontdb holds the faces, we match them, harfrust shapes (with cosmic-text's font fallback),
//! skrifa reads metrics, and swash (cosmic-text's own) rasterizes.
//!
//! What cosmic-text cannot take is bridged here: it takes one family per run (the CSS list is
//! matched here first), finds a paragraph's direction from its text (the run is prefixed with a
//! directional mark), and takes no script or language per run: a run with a language, or a script
//! other than the one its text suggests, is shaped here through harfrust with both set when its
//! face covers it, so the face's language system (`locl` and friends) applies. It shapes a variable
//! face at a weight. We resolve variation coordinates and synthesis for each selected face,
//! including fallback glyphs, and rasterize directly with swash since cosmic-text's glyph cache
//! cannot embolden.

use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::skrifa::prelude::{FontRef, MetadataProvider, Size, Tag};
use cosmic_text::skrifa::raw::TableProvider;
use cosmic_text::{Attrs, AttrsList, FeatureTag, FontFeatures, FontSystem, Hinting, ShapeLine, Shaping, Wrap, fontdb};
use swash::scale::image::Content;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform, Vector};

use crate::{
    Direction, FaceInfo, FaceSource, Family, FontId, FontMetrics, FontQuery, FontStyle, FontSynthesis, FontVariation,
    GlyphContent, GlyphImage, GlyphRasterizer, OutlineVerb, Script, ShapeRequest, ShapedGlyph, ShapedRun, TextSystem,
    WebFont, fingerprint,
};

/// The families tried, in order, for each CSS generic family: the first one installed is
/// used (Windows' names first, then the common Linux ones).
const SERIF: &[&str] = &[
    "Times New Roman",
    "DejaVu Serif",
    "Liberation Serif",
    "Noto Serif",
    "Times",
];
const SANS_SERIF: &[&str] = &[
    "Arial",
    "Liberation Sans",
    "DejaVu Sans",
    "Noto Sans",
    "Helvetica",
    "Open Sans",
];
const MONOSPACE: &[&str] = &[
    "Consolas",
    "Courier New",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Noto Sans Mono",
];
const CURSIVE: &[&str] = &["Comic Sans MS", "URW Chancery L", "Apple Chancery"];
const FANTASY: &[&str] = &["Impact", "Papyrus"];
const SYSTEM_UI: &[&str] = &["Segoe UI", "Cantarell", "Ubuntu", "Noto Sans", "DejaVu Sans"];

/// A face of the database as read once: what every instance of it shares.
#[derive(Clone, Debug)]
struct BaseFace {
    /// The face's names, weight, style, stretch, index, fingerprint and source (`id`,
    /// `variations` and `synthesis` are the instance's).
    info: FaceInfo,
    /// Supported design axes in the font's order, including their usable ranges.
    axes: Arc<[AxisRange]>,
}

#[derive(Clone, Copy, Debug)]
struct AxisRange {
    tag: [u8; 4],
    min: f32,
    max: f32,
}

fn axes(data: &[u8], index: u32) -> Arc<[AxisRange]> {
    swash::FontRef::from_index(data, index as usize)
        .into_iter()
        .flat_map(|font| font.variations())
        .filter(|axis| axis.min_value() <= axis.max_value())
        .map(|axis| AxisRange {
            tag: axis.tag().to_be_bytes(),
            min: axis.min_value(),
            max: axis.max_value(),
        })
        .collect()
}

// CSS Fonts 4 face selection. Within each search phase prefer the closest
// available value. For a range the nearest endpoint (or the request) competes.
fn match_rank(face: &fontdb::FaceInfo, axes: &[AxisRange], query: &FontQuery) -> ((bool, u32), u8, (u8, f32)) {
    let coordinate = |tag, requested: f32, default| {
        axes.iter()
            .find(|a| a.tag == tag)
            .map_or(default, |a| requested.clamp(a.min, a.max))
    };
    let width = query.requested_width();
    let actual = coordinate(*b"wdth", width, stretch_percentage(face.stretch));
    let stretch = crate::stretch_rank(width, actual);

    use fontdb::Style::{Italic, Normal, Oblique};
    let styles = match query.style {
        FontStyle::Normal => [Normal, Oblique, Italic],
        FontStyle::Italic if query.synthesis.oblique_only => [Italic, Normal, Oblique],
        FontStyle::Italic => [Italic, Oblique, Normal],
        FontStyle::Oblique if query.synthesis.style => [Oblique, Normal, Italic],
        FontStyle::Oblique => [Oblique, Italic, Normal],
    };
    let style = styles
        .iter()
        .position(|&s| {
            s == face.style
                || (s == Italic && coordinate(*b"ital", 1., 0.) == 1.)
                || (s == Oblique && coordinate(*b"slnt", -FontSynthesis::OBLIQUE_DEGREES, 0.) < 0.)
        })
        .unwrap() as u8;

    let weight = f32::from(query.weight.clamp(1, 1000));
    let actual = coordinate(FontVariation::WGHT, weight, f32::from(face.weight.0));
    let phase = if weight < 400. {
        u8::from(actual > weight)
    } else if weight > 500. {
        u8::from(actual < weight)
    } else if actual > 500. {
        2
    } else {
        u8::from(actual < weight)
    };
    (stretch, style, (phase, (actual - weight).abs()))
}

/// An instance's identity: its face, its variations and its synthesis (floats as bits).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct InstanceKey {
    overrides: [Option<u32>; 4],
    color_family: Option<Arc<str>>,
    face: fontdb::ID,
    variations: Vec<([u8; 4], u32)>,
    bold: bool,
    oblique: u32,
}

/// The text system over cosmic-text.
pub struct CosmicTextSystem {
    fonts: FontSystem,
    scale: ScaleContext,
    /// Our face table: the instances matched, shaped or asked for so far.
    faces: Vec<FaceInfo>,
    db_ids: Vec<fontdb::ID>,
    /// Font-relative units and line metrics are independent of size for a given instance.
    metrics: HashMap<FontId, FontMetrics>,
    instances: HashMap<InstanceKey, FontId>,
    bases: HashMap<fontdb::ID, BaseFace>,
    // Matching must not fingerprint every file in a family.
    candidate_axes: HashMap<fontdb::ID, Arc<[AxisRange]>>,
    /// Lower-cased family name to the database's spelling: CSS compares family names
    /// without ASCII case, fontdb with it.
    family_names: HashMap<String, String>,
    system_ui: Option<String>,
    /// A rule selects a particular file, even if another has the same internal names.
    web: Vec<(WebFont, fontdb::ID)>,
    /// All faces of each web file, including collections.
    web_loaded: HashMap<[u8; 32], Vec<fontdb::ID>>,
    /// Matching and fallback exclude retired files. Old display lists still draw through fonts.
    current: Option<Box<FontSystem>>,
}

impl std::fmt::Debug for CosmicTextSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CosmicTextSystem")
            .field("database_faces", &self.fonts.db().len())
            .field("faces", &self.faces)
            .finish_non_exhaustive()
    }
}

impl CosmicTextSystem {
    /// The operating system's fonts. Loading them takes a while (up to a second in a release
    /// build): make one and keep it.
    pub fn with_system_fonts() -> CosmicTextSystem {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Self::from_database(db)
    }

    /// Only the fonts given (font files' bytes): what a system without fonts has, and what tests
    /// use for results that do not depend on the machine.
    pub fn with_fonts(fonts: impl IntoIterator<Item = Vec<u8>>) -> CosmicTextSystem {
        let mut db = fontdb::Database::new();
        for data in fonts {
            db.load_font_data(data);
        }
        Self::from_database(db)
    }

    fn from_database(db: fontdb::Database) -> CosmicTextSystem {
        let mut system = CosmicTextSystem {
            fonts: FontSystem::new_with_locale_and_db("en-US".to_string(), db),
            scale: ScaleContext::new(),
            faces: Vec::new(),
            db_ids: Vec::new(),
            metrics: HashMap::new(),
            instances: HashMap::new(),
            bases: HashMap::new(),
            candidate_axes: HashMap::new(),
            family_names: HashMap::new(),
            system_ui: None,
            web: Vec::new(),
            web_loaded: HashMap::new(),
            current: None,
        };
        system.database_changed();
        system
    }

    /// The number of faces in the font database.
    pub fn database_len(&self) -> usize {
        self.current.as_deref().unwrap_or(&self.fonts).db().len()
    }

    /// The bytes of the font file an instance's face is in (its whole collection, for a
    /// face in one): what a drawer without the face would be handed, found by its
    /// fingerprint.
    pub fn font_file(&self, font: FontId) -> Option<Vec<u8>> {
        let id = self.db_id(font)?;
        self.fonts.db().with_face_data(id, |data, _| data.to_vec())
    }

    /// Whether the database has a family of this name (ASCII case ignored, as CSS compares).
    pub fn has_family(&self, name: &str) -> bool {
        self.family_names.contains_key(&name.to_ascii_lowercase())
    }

    /// The outline of one glyph of an instance at `size` px, unhinted, in px from the
    /// glyph's origin on the baseline with y down (SVG's user space): what a vector drawer
    /// fills and strokes. The instance's variations, oblique skew and emboldening apply.
    /// `None` for a font the system does not know or a glyph without an outline.
    pub fn outline(&mut self, font: FontId, glyph_id: u32, size: f32) -> Option<Vec<OutlineVerb>> {
        use swash::zeno::{Command, PathData};
        let id = self.db_id(font)?;
        let glyph = u16::try_from(glyph_id).ok()?;
        if !size.is_finite() || size <= 0.0 {
            return None;
        }
        let info = &self.faces[font.0 as usize];
        let (weight, variations, synthesis) = (instance_weight(info), info.variations.clone(), info.synthesis);
        let loaded = self.fonts.get_font(id, fontdb::Weight(weight))?;
        let face = loaded.as_swash();
        let coords: Vec<i16> = face
            .variations()
            .normalized_coords(variations.iter().map(|v| (swash::Tag::from_be_bytes(v.tag), v.value)))
            .collect();
        let mut scaler = self.scale.builder(face).size(size).normalized_coords(&coords).build();
        let mut outline = scaler.scale_outline(glyph)?;
        if synthesis.bold {
            outline.embolden(size / 48.0, size / 48.0);
        }
        let skew = synthesis.oblique_degrees.to_radians().tan();
        let skew = if skew.is_finite() { skew } else { 0.0 };
        // Font units are y up: flip, and lean the tops right for a synthesized oblique.
        let p = |v: swash::zeno::Vector| (v.x + v.y * skew, -v.y);
        let verbs: Vec<OutlineVerb> = outline
            .path()
            .commands()
            .map(|c| match c {
                Command::MoveTo(a) => OutlineVerb::MoveTo(p(a).0, p(a).1),
                Command::LineTo(a) => OutlineVerb::LineTo(p(a).0, p(a).1),
                Command::QuadTo(a, b) => OutlineVerb::QuadTo(p(a).0, p(a).1, p(b).0, p(b).1),
                Command::CurveTo(a, b, c) => OutlineVerb::CurveTo(p(a).0, p(a).1, p(b).0, p(b).1, p(c).0, p(c).1),
                Command::Close => OutlineVerb::Close,
            })
            .collect();
        (!verbs.is_empty()).then_some(verbs)
    }

    /// Whether an instance's face maps `c` to a glyph (its cmap).
    pub fn has_glyph(&mut self, font: FontId, c: char) -> bool {
        let Some(id) = self.db_id(font) else {
            return false;
        };
        let weight = instance_weight(&self.faces[font.0 as usize]);
        self.fonts
            .get_font(id, fontdb::Weight(weight))
            .is_some_and(|f| f.as_swash().charmap().map(c) != 0)
    }

    fn web_face(&self, name: &str, query: &FontQuery) -> Option<&(WebFont, fontdb::ID)> {
        self.web
            .iter()
            .filter(|(font, _)| font.family.eq_ignore_ascii_case(name))
            .min_by_key(|(font, _)| font.distance(query))
    }

    /// Re-reads the family names and picks the generic families after the database changed.
    fn database_changed(&mut self) {
        // A database clone shares file data and preserves IDs. Only make one when
        // earlier documents left faces that cosmic-text must not use for fallback.
        let mut current = None;
        for ids in self.web_loaded.values() {
            if let Some(first) = ids.first()
                && !self.web.iter().any(|(_, id)| id == first)
            {
                let db = current.get_or_insert_with(|| self.fonts.db().clone());
                for &id in ids {
                    db.remove_face(id);
                }
            }
        }
        self.current = current.map(|db| Box::new(FontSystem::new_with_locale_and_db("en-US".into(), db)));
        let fonts = self.current.as_deref_mut().unwrap_or(&mut self.fonts);
        self.family_names.clear();
        for face in fonts.db().faces() {
            for (name, _) in &face.families {
                self.family_names
                    .entry(name.to_ascii_lowercase())
                    .or_insert_with(|| name.clone());
            }
        }
        // a database with no family of a generic's list falls back to its first family
        let any = fonts
            .db()
            .faces()
            .next()
            .and_then(|f| f.families.first())
            .map(|(n, _)| n.clone());
        let pick = |names: &[&str]| -> Option<String> {
            names
                .iter()
                .find_map(|n| self.family_names.get(&n.to_ascii_lowercase()).cloned())
        };
        let (serif, sans, mono, cursive, fantasy) = (
            pick(SERIF).or_else(|| any.clone()),
            pick(SANS_SERIF).or_else(|| any.clone()),
            pick(MONOSPACE)
                .or_else(|| {
                    fonts
                        .db()
                        .faces()
                        .find(|f| f.monospaced)
                        .and_then(|f| f.families.first())
                        .map(|(name, _)| name.clone())
                })
                .or_else(|| any.clone()),
            pick(CURSIVE).or_else(|| any.clone()),
            pick(FANTASY).or_else(|| any.clone()),
        );
        self.system_ui = pick(SYSTEM_UI).or_else(|| sans.clone());
        let db = fonts.db_mut();
        if let Some(name) = serif {
            db.set_serif_family(name);
        }
        if let Some(name) = sans {
            db.set_sans_serif_family(name);
        }
        if let Some(name) = mono {
            db.set_monospace_family(name);
        }
        if let Some(name) = cursive {
            db.set_cursive_family(name);
        }
        if let Some(name) = fantasy {
            db.set_fantasy_family(name);
        }
    }

    /// A database face as read once, including its variation axis ranges.
    fn base_face(&mut self, id: fontdb::ID) -> Option<BaseFace> {
        if let Some(base) = self.bases.get(&id) {
            return Some(base.clone());
        }
        let db = self.fonts.db();
        let face = db.face(id)?;
        let cached = self.candidate_axes.remove(&id);
        let (fingerprint, axes, color) = db
            .with_face_data(id, |data, index| {
                (
                    fingerprint(data),
                    cached.unwrap_or_else(|| axes(data, index)),
                    crate::ColorFont::read(data, index),
                )
            })
            .unwrap_or_default();
        let info = FaceInfo {
            overrides: Default::default(),
            color,
            id: FontId(u32::MAX),
            family: face.families.first().map(|(n, _)| n.clone()).unwrap_or_default(),
            postscript_name: face.post_script_name.clone(),
            weight: face.weight.0,
            style: match face.style {
                fontdb::Style::Normal => FontStyle::Normal,
                fontdb::Style::Italic => FontStyle::Italic,
                fontdb::Style::Oblique => FontStyle::Oblique,
            },
            stretch: stretch_percentage(face.stretch),
            monospaced: face.monospaced,
            face_index: face.index,
            fingerprint,
            source: match face.source {
                fontdb::Source::Binary(_) => FaceSource::Data,
                #[allow(unreachable_patterns)]
                _ => FaceSource::System,
            },
            variations: Vec::new(),
            synthesis: FontSynthesis::default(),
        };
        let base = BaseFace { info, axes };
        self.bases.insert(id, base.clone());
        Some(base)
    }

    fn instance_at(&mut self, id: fontdb::ID, query: &FontQuery) -> Option<FontId> {
        self.resolve_instance(id, query, None, None)
    }

    pub(crate) fn web_instance(&mut self, font: FontId, query: &FontQuery, web: &WebFont) -> Option<FontId> {
        self.resolve_web(self.db_id(font)?, query, web)
    }

    fn resolve_web(&mut self, id: fontdb::ID, query: &FontQuery, web: &WebFont) -> Option<FontId> {
        let mut synthesis = FontSynthesis::for_request(query.weight, query.style, web.weight.1, web.style);
        if synthesis.oblique_degrees != 0. {
            synthesis.oblique_degrees = query.oblique_degrees();
        }
        let limits = query.web_selector(web);
        self.resolve_instance(id, &query.web_query(web), Some((synthesis, limits)), Some(web))
    }

    /// The chosen face at its supported coordinates and with the requested synthesis.
    /// Explicit coordinates override automatic ones, even when they cancel a slant.
    fn resolve_instance(
        &mut self,
        id: fontdb::ID,
        query: &FontQuery,
        web: Option<(FontSynthesis, Option<&crate::FaceSelector>)>,
        rule: Option<&WebFont>,
    ) -> Option<FontId> {
        let mut base = self.base_face(id)?;
        if let Some(rule) = rule {
            base.info.overrides = rule.overrides;
            if let Some(color) = &mut base.info.color {
                color.family = Some(Arc::from(rule.family.as_str()));
            }
        }
        let weight = query.weight.clamp(1, 1000);
        let mut variations = Vec::new();
        let mut heaviest = base.info.weight;
        let italic = base.axes.iter().any(|a| a.tag == *b"ital" && a.max >= 1.);
        let oblique = base.axes.iter().any(|a| a.tag == *b"slnt" && a.min < 0.);
        let use_italic =
            italic && (query.style == FontStyle::Italic || (query.style == FontStyle::Oblique && !oblique));
        let use_slant = oblique && query.style != FontStyle::Normal && !use_italic;
        for axis in base.axes.iter() {
            let automatic = match axis.tag {
                FontVariation::WGHT => {
                    heaviest = axis.max.clamp(0.0, 1000.0) as u16;
                    Some(f32::from(weight))
                }
                FontVariation::OPSZ => query.optical_size,
                tag if tag == *b"wdth" && query.stretch != 100. => Some(query.stretch),
                tag if tag == *b"ital" && use_italic => Some(1.),
                tag if tag == *b"slnt" && use_slant => Some(-FontSynthesis::OBLIQUE_DEGREES),
                _ => None,
            };
            if let Some(value) = query
                .variations
                .get(&axis.tag)
                .copied()
                .or(automatic)
                .filter(|v| v.is_finite())
            {
                variations.push(FontVariation::new(axis.tag, value.clamp(axis.min, axis.max)));
            }
        }
        let (mut synthesis, limits) = web.unwrap_or_else(|| {
            (
                FontSynthesis::for_request(weight, query.style, heaviest, base.info.style),
                None,
            )
        });
        let native_weight =
            base.axes.iter().any(|a| a.tag == FontVariation::WGHT) && !limits.is_some_and(|f| f.explicit_weight);
        if !query.synthesis.weight || native_weight || base.info.weight >= 600 {
            synthesis.bold = false;
        }
        let upright = limits.is_some_and(|f| f.style == FontStyle::Normal && f.oblique_range.is_some());
        if (use_italic || use_slant) && !upright || base.info.style != FontStyle::Normal || !query.synthesis.style {
            synthesis.oblique_degrees = 0.;
        } else if web.is_none() && synthesis.oblique_degrees != 0. {
            synthesis.oblique_degrees = query.oblique_degrees();
        }
        self.instance_of(id, base, variations, synthesis)
    }

    /// The face table's entry for an instance, added the first time.
    fn instance_of(
        &mut self,
        id: fontdb::ID,
        base: BaseFace,
        variations: Vec<FontVariation>,
        synthesis: FontSynthesis,
    ) -> Option<FontId> {
        let m = base.info.overrides;
        let key = InstanceKey {
            overrides: [m.ascent, m.descent, m.line_gap, Some(m.scale)].map(|v| v.map(f32::to_bits)),
            color_family: base.info.color.as_ref().and_then(|c| c.family.clone()),
            face: id,
            variations: variations.iter().map(|v| (v.tag, v.value.to_bits())).collect(),
            bold: synthesis.bold,
            oblique: synthesis.oblique_degrees.to_bits(),
        };
        if let Some(&font) = self.instances.get(&key) {
            return Some(font);
        }
        let font = FontId(u32::try_from(self.faces.len()).ok()?);
        let mut info = base.info;
        info.id = font;
        info.variations = variations;
        info.synthesis = synthesis;
        self.faces.push(info);
        self.db_ids.push(id);
        self.instances.insert(key, font);
        Some(font)
    }

    /// CSS Fonts 4 §5.3: only a family that the list names, and no generic one, may draw a private use character.
    fn named_family_has(&mut self, font: &FontQuery, c: char) -> Option<FontId> {
        font.families.iter().find_map(|family| {
            let Family::Named(name) = family else { return None };
            // match_font alone would resolve a missing name to a generic family.
            if let Some((web, _)) = self.web_face(name, font) {
                if !web.in_range(c) {
                    return None;
                }
            } else if !self.has_family(name) {
                return None;
            }
            let query = FontQuery {
                families: vec![family.clone()],
                ..font.clone()
            };
            self.match_font(&query).filter(|&id| self.has_glyph(id, c))
        })
    }

    /// Shape directly when the run needs an explicit script, language or web face.
    /// Leave runs with missing glyphs to cosmic-text for fallback.
    /// Layout asks for every run left to right and reorders its clusters itself: each part of
    /// the text is shaped in its own direction, the one it joins and forms ligatures in.
    fn shape_with_segment_properties(&mut self, request: &ShapeRequest<'_>, primary: FontId) -> Option<ShapedRun> {
        use cosmic_text::harfrust;
        let vague = |s: &Script| [Script::COMMON, Script::INHERITED, Script::UNKNOWN].contains(s);
        let guessed = request.text.chars().map(Script::of).find(|s| !vague(s));
        // Shape the two kana syllabaries in one OpenType run even when
        // cosmic-text would itemize them by their distinct Unicode scripts.
        let script = request
            .script
            .filter(|s| !vague(s) && (s.is_kana() || Some(*s) != guessed));
        let language = request
            .language
            .filter(|l| !l.is_empty())
            .and_then(|l| l.parse::<harfrust::Language>().ok());
        let id = self.db_id(primary)?;
        // Attrs identifies a face by family and style. Those can be identical
        // in two files whose CSS stretch descriptors distinguish them.
        // ShapeLine partitions on whitespace. A feature lookup may consume
        // the space itself, so send the complete segment to HarfRust.
        if script.is_none()
            && request.context == [""; 2]
            && !request.text.contains(joiner)
            && language.is_none()
            && (request.features.is_empty() || !request.text.contains(' '))
            && !self.web.iter().any(|&(_, web)| web == id)
        {
            return None;
        }
        if !request.text.char_indices().all(|(at, c)| {
            if matches!(c, '\u{fe0e}' | '\u{fe0f}') && request.text[..at].ends_with(crate::unicode::private_use) {
                return true;
            }
            if crate::unicode::private_use(c) {
                return match self.named_family_has(request.font, c) {
                    Some(id) => id == primary,
                    None => !self.has_glyph(primary, c),
                };
            }
            c.is_control() || joiner(c) || self.has_glyph(primary, c)
        }) {
            return None;
        }
        if request.size == 0. {
            // A zero-size outline must not reach paint, where size zero
            // means the glyph inherits the fragment's size.
            return Some(ShapedRun {
                direction: request.direction,
                ..Default::default()
            });
        }
        let weight = instance_weight(self.face(primary)?);
        let font = self.fonts.get_font(id, fontdb::Weight(weight))?;
        let features: Vec<_> = crate::shaping_features(request)
            .map(|f| harfrust::Feature::new(harfrust::Tag::new(&f.tag), f.value, 0..usize::MAX))
            .collect();
        let metrics = font.metrics();
        let scale = request.size / metrics.units_per_em as f32;
        let mut run = ShapedRun {
            direction: request.direction,
            ascent: metrics.ascent * scale,
            descent: -metrics.descent * scale,
            ..ShapedRun::default()
        };
        let mut pen = 0.;
        let parts = crate::unicode::bidi_runs(request.text, Some(request.direction));
        let levels: Vec<_> = parts.iter().map(|part| part.level).collect();
        for part in crate::unicode::reorder_line(&levels).into_iter().map(|i| &parts[i]) {
            let text = &request.text[part.range.clone()];
            let mut buffer = harfrust::UnicodeBuffer::new();
            buffer.push_str(
                &text
                    .chars()
                    .map(|c| {
                        if c == '\t' {
                            ' '
                        } else {
                            without_paragraph_separators(c)
                        }
                    })
                    .collect::<String>(),
            );
            let [before, after] = request.part(part.range.clone()).context;
            buffer.set_pre_context(before);
            buffer.set_post_context(after);
            buffer.guess_segment_properties();
            buffer.set_direction(match part.direction() {
                Direction::Ltr => harfrust::Direction::LeftToRight,
                Direction::Rtl => harfrust::Direction::RightToLeft,
            });
            if let Some(script) = script.and_then(|s| harfrust::Script::from_iso15924_tag(harfrust::Tag::new(&s.0))) {
                buffer.set_script(script);
            }
            if let Some(language) = &language {
                buffer.set_language(language.clone());
            }
            let shaped = font.shaper().shape(buffer, &features);
            let infos = shaped.glyph_infos();
            let positions = shaped.glyph_positions();
            for cluster in infos
                .iter()
                .zip(positions)
                .collect::<Vec<_>>()
                .chunk_by(|a, b| a.0.cluster == b.0.cluster)
            {
                let start = cluster[0].0.cluster as usize;
                let first = run.glyphs.len();
                for (info, pos) in cluster {
                    run.glyphs.push(ShapedGlyph {
                        font: primary,
                        glyph_id: info.glyph_id,
                        cluster: part.range.start as u32 + info.cluster,
                        x: pen + pos.x_offset as f32 * scale,
                        y: -(pos.y_offset as f32) * scale,
                        advance: pos.x_advance as f32 * scale,
                        // Only the primary face shapes here, and font-size-adjust scales
                        // fallback faces alone, so every glyph keeps the run's size.
                        size: request.size,
                    });
                    pen += pos.x_advance as f32 * scale;
                }
                if request.letter_spacing == 0. {
                    continue;
                }
                let end = infos
                    .iter()
                    .map(|i| i.cluster as usize)
                    .filter(|&c| c > start)
                    .min()
                    .unwrap_or(text.len());
                if !crate::unicode::suppress_tracking(text, start..end)
                    && let Some(glyph) = run.glyphs[first..].iter_mut().rfind(|g| g.advance != 0.)
                {
                    glyph.advance += request.letter_spacing;
                    pen += request.letter_spacing;
                }
            }
        }
        run.width = pen.max(0.0);
        Some(run)
    }

    fn db_id(&self, font: FontId) -> Option<fontdb::ID> {
        self.db_ids.get(font.0 as usize).copied()
    }
}

/// The faces of a font file as an installed font has them: one for each family name it gives, in any
/// language, with its own weight, style and stretch. Full and PostScript names are no family names.
pub(crate) fn installed_faces(data: Vec<u8>) -> Vec<WebFont> {
    let data = Arc::new(data);
    let mut db = fontdb::Database::new();
    db.load_font_source(fontdb::Source::Binary(data.clone()));
    let mut faces = Vec::new();
    // a web face is its file's first face
    for face in db.faces().filter(|face| face.index == 0) {
        for (family, _) in &face.families {
            faces.push(WebFont {
                overrides: Default::default(),
                family: family.to_ascii_lowercase(),
                data: data.clone(),
                weight: (face.weight.0, face.weight.0),
                style: match face.style {
                    fontdb::Style::Normal => FontStyle::Normal,
                    fontdb::Style::Italic => FontStyle::Italic,
                    fontdb::Style::Oblique => FontStyle::Oblique,
                },
                stretch: (stretch_percentage(face.stretch), stretch_percentage(face.stretch)),
                unicode_range: Vec::new(),
            });
        }
    }
    faces
}

fn stretch_percentage(stretch: fontdb::Stretch) -> f32 {
    use fontdb::Stretch as S;
    match stretch {
        S::UltraCondensed => 50.0,
        S::ExtraCondensed => 62.5,
        S::Condensed => 75.0,
        S::SemiCondensed => 87.5,
        S::Normal => 100.0,
        S::SemiExpanded => 112.5,
        S::Expanded => 125.0,
        S::ExtraExpanded => 150.0,
        S::UltraExpanded => 200.0,
    }
}

fn stretch_keyword(percentage: f32) -> fontdb::Stretch {
    use fontdb::Stretch as S;
    match percentage {
        p if p <= 56.25 => S::UltraCondensed,
        p if p <= 68.75 => S::ExtraCondensed,
        p if p <= 81.25 => S::Condensed,
        p if p <= 93.75 => S::SemiCondensed,
        p if p <= 106.25 => S::Normal,
        p if p <= 118.75 => S::SemiExpanded,
        p if p <= 137.5 => S::Expanded,
        p if p <= 175.0 => S::ExtraExpanded,
        _ => S::UltraExpanded,
    }
}

/// The weight an instance is at: its `wght`, or the face's own.
fn instance_weight(info: &FaceInfo) -> u16 {
    info.variations
        .iter()
        .find(|v| v.tag == FontVariation::WGHT)
        .map_or(info.weight, |v| v.value.round().clamp(1.0, 1000.0) as u16)
}

fn style_of(style: FontStyle) -> fontdb::Style {
    match style {
        FontStyle::Normal => fontdb::Style::Normal,
        FontStyle::Italic => fontdb::Style::Italic,
        FontStyle::Oblique => fontdb::Style::Oblique,
    }
}

/// The zero-width joiners: they need no glyph, and work on letters across the bidi levels that
/// cosmic-text would shape apart.
fn joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}')
}

/// A paragraph separator (bidi class B) swapped for a character of the same UTF-8 length,
/// so that byte offsets hold and cosmic-text sees one paragraph.
fn without_paragraph_separators(c: char) -> char {
    match c {
        '\n' | '\r' | '\u{1c}'..='\u{1e}' => ' ',
        '\u{85}' => '\u{a0}',
        '\u{2029}' => '\u{2028}',
        c => c,
    }
}

impl TextSystem for CosmicTextSystem {
    fn ink_extent(&mut self, font: FontId, glyph_id: u32) -> Option<(f32, f32)> {
        let image = self.rasterize(font, glyph_id, 32., (0., 0.))?;
        let top = -(image.top as f32);
        Some((top / 32., (top + image.height as f32) / 32.))
    }

    fn match_font(&mut self, query: &FontQuery) -> Option<FontId> {
        let db = self.current.as_deref().unwrap_or(&self.fonts).db();
        let fallback = [Family::Serif, Family::SansSerif];
        for family in query.families.iter().chain(&fallback) {
            if let Family::Named(name) = family
                && let Some((web, id)) = self.web_face(name, query)
            {
                return self.resolve_web(*id, query, &web.clone());
            }
            let family = match family {
                Family::Named(n) => match self.family_names.get(&n.to_ascii_lowercase()) {
                    Some(found) => fontdb::Family::Name(found),
                    None if n.eq_ignore_ascii_case("ui-monospace") => fontdb::Family::Monospace,
                    None if n.eq_ignore_ascii_case("ui-serif") => fontdb::Family::Serif,
                    None if n.eq_ignore_ascii_case("ui-sans-serif") || n.eq_ignore_ascii_case("ui-rounded") => {
                        fontdb::Family::Name(self.system_ui.as_deref()?)
                    }
                    None => continue,
                },
                Family::Serif => fontdb::Family::Serif,
                Family::SansSerif => fontdb::Family::SansSerif,
                Family::Monospace => fontdb::Family::Monospace,
                Family::Cursive => fontdb::Family::Cursive,
                Family::Fantasy => fontdb::Family::Fantasy,
                Family::SystemUi => fontdb::Family::Name(self.system_ui.as_deref()?),
            };
            let name = db.family_name(&family);
            let found = db
                .faces()
                .filter(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)))
                .map(|face| {
                    let ranges = match self.bases.get(&face.id) {
                        Some(base) => &base.axes,
                        None => self
                            .candidate_axes
                            .entry(face.id)
                            .or_insert_with(|| db.with_face_data(face.id, axes).unwrap_or_default()),
                    };
                    (face.id, match_rank(face, ranges, query))
                })
                .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
                .map(|(id, _)| id);
            if let Some(id) = found {
                return self.instance_at(id, query);
            }
        }
        let any = db.faces().next()?.id;
        self.instance_at(any, query)
    }

    fn face(&self, font: FontId) -> Option<&FaceInfo> {
        self.faces.get(font.0 as usize)
    }

    fn metrics(&mut self, font: FontId) -> Option<FontMetrics> {
        if let Some(cached) = self.metrics.get(&font) {
            return Some(*cached);
        }
        let id = self.db_id(font)?;
        let info = &self.faces[font.0 as usize];
        let loaded = self.fonts.get_font(id, fontdb::Weight(instance_weight(info)))?;
        let face = FontRef::from_index(loaded.data(), info.face_index).ok()?;
        let location = face
            .axes()
            .location(info.variations.iter().map(|v| (Tag::new(&v.tag), v.value)));
        let m = face.metrics(Size::unscaled(), &location);
        let upem = f32::from(m.units_per_em);
        if upem <= 0.0 {
            return None;
        }
        // They are the sTypo* ones of OS/2 where the font sets USE_TYPO_METRICS, else those of hhea.
        let ascent = m.ascent / upem;
        let descent = -m.descent / upem;
        let charmap = face.charmap();
        let glyphs = face.glyph_metrics(Size::unscaled(), &location);
        let x_height = m
            .x_height
            .filter(|&v| v > 0.0)
            .or_else(|| glyphs.bounds(charmap.map('x')?).map(|b| b.y_max).filter(|&v| v > 0.0))
            .map_or(0.5, |v| v / upem);
        // An absent hmtx reads as zero in skrifa. A real zero-width glyph is valid.
        let zero_advance = face
            .hmtx()
            .ok()
            .filter(|t| !t.h_metrics().is_empty())
            .and_then(|_| glyphs.advance_width(charmap.map('0')?))
            .map(|v| v / upem);
        let underline = m.underline.map(|d| (-d.offset / upem, d.thickness / upem));
        let strikeout = m.strikeout.map(|d| (d.offset / upem, d.thickness / upem));
        let metrics = FontMetrics {
            ascent,
            descent,
            line_gap: m.leading / upem,
            x_height,
            zero_advance,
            cap_height: m
                .cap_height
                .filter(|&v| v > 0.)
                .or_else(|| glyphs.bounds(charmap.map('H')?).map(|b| b.y_max).filter(|&v| v > 0.))
                // CSS Values 4 section 6.1.1: fall back to ascent if no capital can be measured.
                .map_or(ascent, |v| v / upem),
            underline_offset: underline.map_or(0.1, |u| u.0),
            underline_thickness: underline.map_or(0.05, |u| u.1),
            strikeout_offset: strikeout.map_or(x_height / 2.0 + 0.025, |s| s.0),
            strikeout_thickness: strikeout.map_or(0.05, |s| s.1),
        };
        let metrics = info.overrides.apply(metrics);
        self.metrics.insert(font, metrics);
        Some(metrics)
    }

    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        if let Some(run) = crate::shape_separators(self, request) {
            return run;
        }
        let mut run = ShapedRun {
            direction: request.direction,
            ..ShapedRun::default()
        };
        if request.text.is_empty() || !request.size.is_finite() || request.size <= 0.0 {
            return run;
        }
        let Some(primary) = self.match_font(request.font) else {
            return run;
        };
        let web_features;
        let adjusted;
        let request = if !request.font.web_settings.is_empty()
            && let Some((web, _)) = request.font.families.iter().find_map(|f| {
                let Family::Named(name) = f else { return None };
                self.web_face(name, request.font)
                    .filter(|(_, id)| Some(*id) == self.db_id(primary))
            }) {
            web_features = request.font.web_features(web, request.features);
            adjusted = ShapeRequest {
                features: &web_features,
                ..*request
            };
            &adjusted
        } else {
            request
        };
        if request.font.synthesis.small_caps || request.font.synthesis.position {
            let info = &self.faces[primary.0 as usize];
            let loaded = self
                .db_id(primary)
                .and_then(|id| self.fonts.get_font(id, fontdb::Weight(instance_weight(info))));
            let face = loaded
                .as_ref()
                .and_then(|font| FontRef::from_index(font.data(), info.face_index).ok());
            let has_feature = |tag: &[u8; 4]| {
                face.as_ref()
                    .and_then(|face| face.gsub().ok())
                    .and_then(|gsub| gsub.feature_list().ok())
                    .is_some_and(|list| list.feature_records().iter().any(|r| r.feature_tag() == Tag::new(tag)))
            };
            // Disable the synthesis wrapper when shaping the resulting spans.
            let mut query = request.font.clone();
            query.synthesis.small_caps = false;
            query.synthesis.position = false;
            return crate::variants::shape(request, has_feature, |r| {
                self.shape(&ShapeRequest { font: &query, ..*r })
            });
        }
        let overrides = self.faces[primary.0 as usize].overrides;
        let primary_size = overrides.glyph_size(request.size);
        if let Some(mut run) = self.shape_with_segment_properties(
            &ShapeRequest {
                size: primary_size,
                ..*request
            },
            primary,
        ) {
            if overrides != Default::default()
                && let Some(m) = self.metrics(primary)
            {
                run.ascent = m.ascent * request.size;
                run.descent = m.descent * request.size;
            }
            return run;
        }
        let face = self.faces[primary.0 as usize].clone();
        let family = face.family.clone();
        // Give cosmic-text the selected cut so it cannot round the original
        // request to a different static face when it repeats the lookup.
        let mut shaping_weight = fontdb::Weight(face.weight);
        // Attrs uses the same integer for face selection and the weight axis. Pass an
        // explicit coordinate only when doing so preserves the CSS-matched face.
        if face.variations.iter().any(|v| v.tag == FontVariation::WGHT) {
            let weight = fontdb::Weight(instance_weight(&face));
            let db = self.current.as_deref().unwrap_or(&self.fonts).db();
            let selected = db.query(&fontdb::Query {
                families: &[fontdb::Family::Name(&family)],
                weight,
                style: style_of(face.style),
                stretch: stretch_keyword(face.stretch),
            });
            if selected == self.db_id(primary) {
                shaping_weight = weight;
            }
        }
        // cosmic-text finds a paragraph's direction from its first strong character: a mark
        // of the direction asked comes first, and its glyphs are dropped below
        let mark = match request.direction {
            Direction::Ltr => '\u{200e}',
            Direction::Rtl => '\u{200f}',
        };
        let prefix = mark.len_utf8();
        let mut text = String::with_capacity(request.text.len() + prefix);
        text.push(mark);
        text.extend(request.text.chars().map(without_paragraph_separators));
        let mut features = FontFeatures::new();
        for feature in crate::shaping_features(request) {
            features.set(FeatureTag::new(&feature.tag), feature.value);
        }
        let attrs = Attrs::new()
            .family(fontdb::Family::Name(&family))
            .weight(shaping_weight)
            .style(style_of(face.style))
            .stretch(stretch_keyword(face.stretch))
            .font_features(features);
        let fonts = self.current.as_deref_mut().unwrap_or(&mut self.fonts);
        let mut line = ShapeLine::new(fonts, &text, &AttrsList::new(&attrs), Shaping::Advanced, 8);
        // Cosmic's installed fallback doesn't know the CSS list. Correct private-use
        // glyphs before layout so the pen also uses the chosen face's advance.
        if text.contains(crate::unicode::private_use) {
            for word in line.spans.iter_mut().flat_map(|s| &mut s.words) {
                let mut replaced = None;
                word.glyphs.retain_mut(|glyph| {
                    // A selector in the same cluster must not become a second missing glyph.
                    if replaced == Some(glyph.start) {
                        return false;
                    }
                    let c = text.get(glyph.start..).and_then(|s| s.chars().next());
                    let Some(c) = c.filter(|&c| crate::unicode::private_use(c)) else {
                        return true;
                    };
                    let named = self.named_family_has(request.font, c);
                    let font = named.unwrap_or(primary);
                    let id = self.db_ids[font.0 as usize];
                    if named.is_some() && glyph.font_id == id {
                        return true;
                    }
                    let weight = fontdb::Weight(instance_weight(&self.faces[font.0 as usize]));
                    let Some(loaded) = self.fonts.get_font(id, weight) else {
                        return true;
                    };
                    let face = loaded.as_swash();
                    let metrics = loaded.metrics();
                    glyph.font_id = id;
                    glyph.font_weight = weight;
                    glyph.glyph_id = named.map_or(0, |_| face.charmap().map(c));
                    glyph.x_advance = face.glyph_metrics(&[]).scale(1.).advance_width(glyph.glyph_id);
                    glyph.ascent = metrics.ascent / metrics.units_per_em as f32;
                    glyph.descent = -metrics.descent / metrics.units_per_em as f32;
                    glyph.x_offset = 0.;
                    glyph.y_offset = 0.;
                    replaced = Some(glyph.start);
                    true
                });
            }
        }
        let lines = line.layout(request.size, None, Wrap::None, None, None, Hinting::Disabled);
        let Some(line) = lines.into_iter().next() else {
            return run;
        };
        let kept: Vec<_> = line.glyphs.iter().filter(|g| g.end > prefix).collect();
        let dropped: f32 = line.glyphs.iter().filter(|g| g.end <= prefix).map(|g| g.w).sum();
        let shift = kept.iter().map(|g| g.x).fold(f32::INFINITY, f32::min);
        let shift = if shift.is_finite() { shift } else { 0.0 };
        // Apply the run's query separately to each fallback face and synthesis.
        let mut instances = HashMap::from([(self.db_id(primary).unwrap(), Some(primary))]);
        // cosmic-text tracks every glyph, including marks. Shift whole
        // clusters together in visual order and leave zero-width controls
        // and cursive letters at their shaped advances.
        let mut tracking = 0.;
        // Under font-size-adjust each fallback face is scaled to its own adjusted size:
        // its glyphs' advances and offsets grow by that size over the run's, and the pen
        // moves on by the difference.
        let mut scales: HashMap<FontId, f32> = HashMap::new();
        let mut grown = 0.;
        for cluster in kept.chunk_by(|a, b| a.start == b.start) {
            let start = cluster[0].start.saturating_sub(prefix);
            let first = run.glyphs.len();
            for g in cluster {
                let font = *instances
                    .entry(g.font_id)
                    .or_insert_with(|| self.instance_at(g.font_id, request.font));
                let Some(font) = font else {
                    continue;
                };
                let size = match request.size_adjust {
                    Some(adjust) if font != primary => *scales
                        .entry(font)
                        .or_insert_with(|| self.metrics(font).map_or(request.size, |m| adjust.size_for(&m))),
                    _ if font == primary => primary_size,
                    _ => request.size,
                };
                if size == 0. {
                    grown -= g.w;
                    continue;
                }
                let scale = size / request.size;
                run.glyphs.push(ShapedGlyph {
                    font,
                    glyph_id: u32::from(g.glyph_id),
                    cluster: start as u32,
                    x: g.x - shift + scale * g.font_size * g.x_offset + tracking + grown,
                    y: g.y - scale * g.font_size * g.y_offset,
                    advance: scale * g.w,
                    size,
                });
                grown += (scale - 1.) * g.w;
            }
            if request.letter_spacing != 0.
                && !crate::unicode::suppress_tracking(request.text, start..cluster[0].end - prefix)
                && let Some(glyph) = run.glyphs[first..].iter_mut().rfind(|g| g.advance != 0.)
            {
                glyph.advance += request.letter_spacing;
                tracking += request.letter_spacing;
            }
        }
        run.width = (line.w - dropped + tracking + grown).max(0.0);
        if overrides != Default::default()
            && let Some(m) = self.metrics(primary)
        {
            run.ascent = m.ascent * request.size;
            run.descent = m.descent * request.size;
        } else {
            run.ascent = line.max_ascent;
            run.descent = line.max_descent;
        }
        run
    }

    fn set_web_fonts(&mut self, fonts: &[WebFont]) {
        if self.web.len() == fonts.len() && self.web.iter().zip(fonts).all(|((a, _), b)| a.same(b)) {
            return;
        }
        self.web.clear();
        for font in fonts {
            let key = fingerprint(&font.data);
            let ids = self.web_loaded.entry(key).or_insert_with(|| {
                self.fonts
                    .db_mut()
                    .load_font_source(fontdb::Source::Binary(Arc::new(font.data.as_ref().clone())))
                    .to_vec()
            });
            if let Some(&id) = ids.first() {
                self.web.push((font.clone(), id));
            }
        }
        self.database_changed();
    }

    fn add_font_data(&mut self, data: Vec<u8>) -> Vec<FontId> {
        let ids = self
            .fonts
            .db_mut()
            .load_font_source(fontdb::Source::Binary(Arc::new(data)));
        self.database_changed();
        // each face at its own weight and style: nothing synthesized
        ids.into_iter()
            .filter_map(|id| {
                let face = self.fonts.db().face(id)?;
                let style = match face.style {
                    fontdb::Style::Normal => FontStyle::Normal,
                    fontdb::Style::Italic => FontStyle::Italic,
                    fontdb::Style::Oblique => FontStyle::Oblique,
                };
                let weight = face.weight.0;
                self.instance_at(
                    id,
                    &FontQuery {
                        weight,
                        style,
                        ..Default::default()
                    },
                )
            })
            .collect()
    }

    fn instance(&mut self, font: FontId, variations: &[FontVariation], synthesis: FontSynthesis) -> Option<FontId> {
        let id = self.db_id(font)?;
        let base = self.base_face(id)?;
        let variations = variations
            .iter()
            .filter(|v| v.value.is_finite())
            .map(|v| {
                let axis = base.axes.iter().find(|a| a.tag == v.tag);
                axis.map_or(*v, |a| FontVariation::new(v.tag, v.value.clamp(a.min, a.max)))
            })
            .collect();
        let oblique = synthesis.oblique_degrees;
        let synthesis = FontSynthesis {
            bold: synthesis.bold,
            oblique_degrees: if oblique.is_finite() {
                oblique.clamp(-89.0, 89.0)
            } else {
                0.0
            },
        };
        self.instance_of(id, base, variations, synthesis)
    }
}

impl GlyphRasterizer for CosmicTextSystem {
    /// With swash, as cosmic-text's glyph cache does (hinted, a colour outline or bitmap
    /// first), and also the instance's variations, its oblique skew and its emboldening:
    /// thicker by `size / 24` in all (swash moves each side out by its strength, `size / 48`,
    /// as FreeType's synthetic bold does).
    fn rasterize(&mut self, font: FontId, glyph_id: u32, size: f32, subpixel: (f32, f32)) -> Option<GlyphImage> {
        let id = self.db_id(font)?;
        let glyph = u16::try_from(glyph_id).ok()?;
        if !size.is_finite() || size <= 0.0 {
            return None;
        }
        let info = &self.faces[font.0 as usize];
        let (weight, variations, synthesis) = (instance_weight(info), info.variations.clone(), info.synthesis);
        let loaded = self.fonts.get_font(id, fontdb::Weight(weight))?;
        let face = loaded.as_swash();
        let coords: Vec<i16> = face
            .variations()
            .normalized_coords(variations.iter().map(|v| (swash::Tag::from_be_bytes(v.tag), v.value)))
            .collect();
        let mut scaler = self
            .scale
            .builder(face)
            .size(size)
            .hint(true)
            .normalized_coords(&coords)
            .build();
        let skew = (synthesis.oblique_degrees != 0.0)
            .then(|| Transform::skew(Angle::from_degrees(synthesis.oblique_degrees), Angle::from_degrees(0.0)));
        // COLR v0 layer IDs refer to ordinary outlines, even if the
        // layer is itself a base glyph. Paint supplies the layer colors.
        let sources = &[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ];
        let outline = info.color.as_ref().is_some_and(|c| c.is_layer(glyph));
        let mut image = Render::new(if outline { &[Source::Outline] } else { sources })
            .format(Format::Alpha)
            .offset(Vector::new(subpixel.0, subpixel.1))
            .transform(skew)
            .embolden(synthesis.raster_weight(size))
            .render(&mut scaler, glyph)?;
        // CSS Fonts 4 §2.5: font-size scales the em. When grid fitting
        // expands an exactly em-high outline beyond an integral pixel
        // em, snap its design bounds together instead of independently.
        // Preserve real overshoots, synthetic ink and bitmap strikes.
        if image.placement.height as f32 > size
            && size.fract() == 0.
            && subpixel.1 == 0.
            && synthesis == FontSynthesis::default()
            && matches!(image.source, Source::Outline)
        {
            let mut design = self.scale.builder(face).size(size).normalized_coords(&coords).build();
            if let Some(path) = design.scale_outline(glyph) {
                let bounds = path.bounds();
                let top = bounds.max.y;
                if top - bounds.min.y == size
                    && let Some(fitted) = Render::new(&[Source::Outline])
                        .format(Format::Alpha)
                        .offset(Vector::new(subpixel.0, top.round() - top))
                        .render(&mut design, glyph)
                {
                    image = fitted;
                }
            }
        }
        let (width, height) = (image.placement.width, image.placement.height);
        if width == 0 || height == 0 {
            return None;
        }
        let content = match image.content {
            Content::Mask => GlyphContent::Mask(image.data),
            Content::Color => GlyphContent::Color(image.data),
            // one coverage value per pixel from the subpixel mask's green channel
            Content::SubpixelMask => GlyphContent::Mask(image.data.iter().skip(1).step_by(4).copied().collect()),
        };
        Some(GlyphImage {
            left: image.placement.left,
            top: image.placement.top,
            width,
            height,
            content,
        })
    }
}
