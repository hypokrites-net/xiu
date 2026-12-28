//! Fixed metrics without font files. The default face draws a 1em square
//! with 0.8em ascent and 0.2em descent. Spaces are blank. A test can use
//! smaller cells for generic families without relying on host fonts. Their
//! boxes have the character's code point cut into them: another letter
//! looks different, though it reads as none. Marks on a letter are not drawn.

use unicode_script::{Script, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

use crate::fixed_web::{WebLayer, is_web};
use crate::{
    Direction, FaceInfo, FaceSource, Family, FontId, FontMetrics, FontQuery, FontStyle, FontSynthesis, FontVariation,
    GlyphContent, GlyphImage, GlyphRasterizer, ShapeRequest, ShapedGlyph, ShapedRun, TextSystem, WebFont, fingerprint,
};

#[derive(Clone, Copy, PartialEq)]
enum ClusterPick {
    Web((FontId, usize)),
    Fixed(usize),
    SystemKana,
}

const METRICS: FontMetrics = FontMetrics {
    ascent: 0.8,
    descent: 0.2,
    line_gap: 0.0,
    x_height: 0.8,
    zero_advance: Some(1.0),
    cap_height: 0.8,
    underline_offset: 0.1,
    underline_thickness: 0.05,
    strikeout_offset: 0.3,
    strikeout_thickness: 0.05,
};

#[derive(Clone, Debug)]
struct GenericFace {
    family: Family,
    face: FaceInfo,
    metrics: FontMetrics,
    locale: Option<UiFace>,
}

/// Script-specific system UI substitutes. Latin and common characters keep
/// the default sans face even within a localized run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UiFace {
    Chinese,
    Japanese,
    Korean,
    Nastaliq,
}

impl UiFace {
    fn for_language(language: &str) -> Option<Self> {
        let primary = language.split('-').next()?;
        if primary.eq_ignore_ascii_case("zh") || primary.eq_ignore_ascii_case("yue") {
            Some(Self::Chinese)
        } else if primary.eq_ignore_ascii_case("ja") {
            Some(Self::Japanese)
        } else if primary.eq_ignore_ascii_case("ko") {
            Some(Self::Korean)
        } else if primary.eq_ignore_ascii_case("ur") || primary.eq_ignore_ascii_case("ks") {
            Some(Self::Nastaliq)
        } else {
            None
        }
    }

    fn covers(self, c: char) -> bool {
        if matches!(c, '\u{ff61}'..='\u{ffdc}') {
            return false; // halfwidth forms
        }
        match self {
            Self::Chinese => matches!(c.script(), Script::Han | Script::Bopomofo),
            Self::Japanese => matches!(c.script(), Script::Han | Script::Hiragana | Script::Katakana),
            Self::Korean => matches!(c.script(), Script::Han | Script::Hangul),
            Self::Nastaliq => c.script() == Script::Arabic,
        }
    }

    // Solid boxes model different UI designs with whole-pixel ink at 16px.
    // CJK ink leaves side bearings inside a full-em cell. Nastaliq has a
    // wider joining cell than the default sans face.
    fn ink_scale(self) -> f32 {
        match self {
            Self::Chinese => 15. / 16.,
            Self::Japanese | Self::Korean => 14. / 16.,
            Self::Nastaliq => 11. / 16.,
        }
    }
}

/// One set of square glyphs, optionally at different sizes for generic
/// families and heavier UI cuts. A glyph's id is its
/// cluster's first code point.
#[derive(Clone, Debug)]
pub struct FixedTextSystem {
    face: FaceInfo,
    generics: Vec<GenericFace>,
    substitutes: std::collections::HashMap<String, String>,
    /// The document's web fonts, drawn from their own data.
    web: WebLayer,
    /// The faces [`install_fonts`](Self::install_fonts) added, under every family name of theirs.
    installed: Vec<WebFont>,
}

impl FixedTextSystem {
    pub const FAMILY: &'static str = "Liminal Fixed";

    pub fn new() -> FixedTextSystem {
        FixedTextSystem {
            generics: Vec::new(),
            substitutes: Default::default(),
            web: WebLayer::default(),
            installed: Vec::new(),
            face: FaceInfo {
                color: None,
                overrides: Default::default(),
                id: FontId(0),
                family: Self::FAMILY.to_string(),
                postscript_name: "LiminalFixed".to_string(),
                weight: 400,
                style: FontStyle::Normal,
                stretch: 100.0,
                monospaced: true,
                face_index: 0,
                // the face's identity names what it is, not the repository, so a rename keeps it
                fingerprint: fingerprint(b"liminal fixed face: 1em squares, ascent 0.8em, version 1"),
                source: FaceSource::Builtin("fixed".to_string()),
                variations: Vec::new(),
                synthesis: FontSynthesis::default(),
            },
        }
    }

    /// Keep the square glyphs and advances, but give the generic serif
    /// fallback a 14px ascent and 4px descent at the default 16px size.
    /// This keeps the normal line and baseline on whole pixels at that
    /// size. Ahem retains the unspaced solid em square.
    pub fn with_serif_leading() -> Self {
        Self::with_serif_advance(1.)
    }

    /// Deterministic substitutes for the generic families. At 16px the cells are 8px for
    /// serif (4px word spaces) and 10px for monospace. Sans-serif uses a
    /// 10px cell with half-width narrow letters and punctuation, and stands
    /// on the line like serif: the usual faces of both kinds have an ascent
    /// near 0.9em and round to the same 14px. The
    /// built-in fixed face and Ahem stay square.
    pub fn with_generic_metrics() -> Self {
        let mut fixed = Self::with_serif_advance(0.5);
        fixed.add_generic(
            Family::SansSerif,
            FontMetrics {
                ascent: 14. / 16.,
                descent: 4. / 16.,
                zero_advance: Some(10. / 16.),
                ..METRICS
            },
        );
        fixed.add_generic(
            Family::Monospace,
            FontMetrics {
                zero_advance: Some(10. / 16.),
                ..METRICS
            },
        );
        // The ink fills its box. Represent a heavier cut by one
        // extra pixel of ink and advance at the default 16px size.
        for (name, width) in [
            ("ui-serif", 9.),
            ("ui-sans-serif", 10.),
            ("ui-monospace", 10.),
            ("ui-rounded", 11.),
        ] {
            fixed.add_generic(
                Family::Named(name.into()),
                FontMetrics {
                    zero_advance: Some(width / 16.),
                    ..METRICS
                },
            );
        }
        for i in 0..fixed.generics.len() {
            let regular = &fixed.generics[i];
            let synthetic = !matches!(regular.family, Family::Named(_));
            let mut metrics = regular.metrics;
            if !synthetic {
                metrics.zero_advance = metrics.zero_advance.map(|width| width + 1. / 16.);
            }
            fixed.add_generic(regular.family.clone(), metrics);
            let bold = &mut fixed.generics.last_mut().unwrap().face;
            bold.weight = 700;
            bold.synthesis.bold = synthetic;
            bold.family.push_str(" Bold");
            bold.postscript_name.push_str("Bold");
        }
        // Append instances so existing upright face indices remain stable.
        for i in 0..fixed.generics.len() {
            let mut slanted = fixed.generics[i].clone();
            let face = &mut slanted.face;
            face.face_index = 1 + fixed.generics.len() as u32;
            face.id = FontId(face.face_index);
            face.synthesis.oblique_degrees = FontSynthesis::OBLIQUE_DEGREES;
            face.family.push_str(" Oblique");
            face.postscript_name.push_str("Oblique");
            fixed.generics.push(slanted);
        }
        // Append script fallbacks with the same Latin metrics and synthesis
        // as the corresponding sans cut. Replay resolves each by name.
        let original = fixed.generics.len();
        for i in 0..original {
            if fixed.generics[i].family != Family::SansSerif {
                continue;
            }
            for locale in [UiFace::Chinese, UiFace::Japanese, UiFace::Korean, UiFace::Nastaliq] {
                let mut local = fixed.generics[i].clone();
                local.family = Family::SystemUi;
                local.locale = Some(locale);
                let face = &mut local.face;
                face.face_index = 1 + fixed.generics.len() as u32;
                face.id = FontId(face.face_index);
                face.family.push_str(&format!(" {locale:?}"));
                face.postscript_name.push_str(&format!("{locale:?}"));
                fixed.generics.push(local);
            }
        }
        // Last-resort fallback for missing named families has a bold cut
        // with the same advances as regular. Keep its own face identity so
        // disabling synthetic weight never changes that cut on replay.
        for slanted in [false, true] {
            let mut fallback = fixed.generics[0].clone();
            let face = &mut fallback.face;
            face.weight = 700;
            face.face_index = 1 + fixed.generics.len() as u32;
            face.id = FontId(face.face_index);
            face.family.push_str(" Fallback Bold");
            face.postscript_name.push_str("FallbackBold");
            if slanted {
                face.synthesis.oblique_degrees = FontSynthesis::OBLIQUE_DEGREES;
                face.family.push_str(" Oblique");
                face.postscript_name.push_str("Oblique");
            }
            fixed.generics.push(fallback);
        }
        fixed
    }

    fn with_serif_advance(advance: f32) -> Self {
        let mut fixed = Self::new();
        fixed.add_generic(
            Family::Serif,
            FontMetrics {
                ascent: 14. / 16.,
                descent: 4. / 16.,
                zero_advance: Some(advance),
                ..METRICS
            },
        );
        fixed
    }

    fn add_generic(&mut self, family: Family, mut metrics: FontMetrics) {
        // The height of the square above the baseline scales with the
        // cell. The line's ascent and descent still use the CSS em.
        let scale = metrics.zero_advance.unwrap_or(1.);
        metrics.x_height = METRICS.x_height * scale;
        metrics.cap_height = METRICS.cap_height * scale;
        let monospaced = match &family {
            Family::SansSerif => false,
            Family::Named(name) => name == "ui-monospace",
            _ => true,
        };
        // Display lists look faces up again by name. Sharing the square
        // face's name would lose the generic mask and cell width on replay.
        let name = match &family {
            Family::Named(name) => format!("{} {name}", Self::FAMILY),
            _ => format!("{} {family:?}", Self::FAMILY),
        };
        // Xiu recognizes the built-in collection by the base fingerprint.
        // Its glyph cache distinguishes faces within it by index.
        let face_index = 1 + self.generics.len() as u32;
        self.generics.push(GenericFace {
            family,
            locale: None,
            face: FaceInfo {
                monospaced,
                face_index,
                postscript_name: name.replace(' ', ""),
                family: name,
                id: FontId(face_index),
                ..self.face.clone()
            },
            metrics,
        });
    }

    fn select(&mut self, query: &FontQuery) -> FontId {
        self.select_face(query, false, None)
    }

    fn select_face(&mut self, query: &FontQuery, skip_ahem: bool, locale: Option<UiFace>) -> FontId {
        for (index, family) in query.families.iter().chain([&Family::Serif]).enumerate() {
            let last_resort = index == query.families.len() && index != 0;
            let family = match family {
                Family::SystemUi if locale.is_none() => &Family::SansSerif,
                Family::Cursive | Family::Fantasy => &Family::Serif,
                other => other,
            };
            let named = if let Family::Named(name) = family {
                if !skip_ahem
                    && self.web.is_active()
                    && let Some(web) = self.web.family_match(name, query)
                {
                    return web;
                }
                let target = if self.substitutes.is_empty() || name.len() > 256 {
                    name
                } else {
                    self.substitutes.get(&name.to_ascii_lowercase()).unwrap_or(name)
                };
                if skip_ahem && target.eq_ignore_ascii_case("Ahem") {
                    continue;
                }
                if target.eq_ignore_ascii_case(Self::FAMILY) || target.eq_ignore_ascii_case("Ahem") {
                    return self.face.id;
                }
                Some(target)
            } else {
                None
            };
            // With real 400 and 700 cuts CSS searches upward first above
            // 500. Synthetic bold instead uses the backend's 600 threshold.
            let bold = if named.is_some() || last_resort {
                query.weight > 500
            } else {
                query.synthesis.weight && query.weight >= 600
            };
            let slant = query.synthesis.style && query.style != FontStyle::Normal;
            let mut regular = None;
            for g in &self.generics {
                let matches = if let Some(name) = named {
                    // Display list replay identifies the precise cut by name.
                    if name.eq_ignore_ascii_case(&g.face.family) {
                        return g.face.id;
                    }
                    matches!(&g.family, Family::Named(n) if name.eq_ignore_ascii_case(n))
                } else {
                    family == &g.family && (*family != Family::SystemUi || g.locale == locale)
                };
                if matches {
                    // Explicit serif has synthetic bold. The last-resort
                    // family has its own bold cut at the regular advance.
                    if g.family == Family::Serif && g.face.weight == 700 && g.face.synthesis.bold == last_resort {
                        continue;
                    }
                    if (g.face.weight == 700) == bold && (g.face.synthesis.oblique_degrees != 0.) == slant {
                        return g.face.id;
                    }
                    regular.get_or_insert(g.face.id);
                }
            }
            if let Some(id) = regular {
                return id;
            }
        }
        self.face.id
    }
    // Use the same two widths for shaping and rasterization, independently
    // of the host's installed fonts. Keep the vertical metrics unchanged.
    fn cell_width(face: &FaceInfo, c: char, cell: f32) -> f32 {
        if !face.monospaced && " ijlrtI.,:;!|'\u{a0}-\u{2010}\u{2011}".contains(c) {
            cell * 0.5
        } else {
            cell
        }
    }

    fn advance(&self, font: FontId, c: char, size: f32) -> f32 {
        if font == self.face.id {
            return size;
        }
        let generic = &self.generics[font.0 as usize - 1];
        if let Some(locale) = generic.locale {
            return if locale == UiFace::Nastaliq {
                size * locale.ink_scale()
            } else {
                size
            };
        }
        let scale = generic.metrics.zero_advance.unwrap_or(1.);
        // Compact serif uses a quarter-em word space. The full-em
        // serif used for line metrics retains its square advances.
        if generic.family == Family::Serif && scale < 1. && matches!(c, ' ' | '\u{a0}') {
            return size * 0.25;
        }
        Self::cell_width(&generic.face, c, size * scale)
    }

    /// Outer ink bounds (width, height, ascent in pixels), without allocating a mask.
    pub fn ink_box(face: &FaceInfo, glyph_id: u32, size: f32) -> Option<(u32, u32, i32)> {
        let c = char::from_u32(glyph_id)?;
        if is_blank(c) || crate::unicode::zero_width_control(c) || !size.is_finite() {
            return None;
        }
        let height = size.round() as u32;
        let width = Self::cell_width(face, c, size).round() as u32;
        (width > 0 && height > 0).then_some((width, height, (METRICS.ascent * size).round() as i32))
    }

    /// The ink itself as rectangles (x, y, width, height) from the top left of its [`ink_box`](Self::ink_box):
    /// the whole box in the square face, which stands for Ahem, whose letters are all alike.
    pub fn ink_rects(face: &FaceInfo, glyph_id: u32, size: f32) -> Vec<[u32; 4]> {
        match Self::ink_box(face, glyph_id, size) {
            None => Vec::new(),
            Some((width, height, _)) if face.face_index == 0 => vec![[0, 0, width, height]],
            Some((width, height, _)) => engraved(
                width,
                height,
                match glyph_id {
                    // Text fonts draw the three hyphens alike.
                    0x2010 | 0x2011 => u32::from('-'),
                    _ => glyph_id,
                },
            ),
        }
    }

    /// Adds font files as if they were installed on the machine: documents reach their faces by
    /// family name, without a rule of their own.
    #[cfg(feature = "cosmic")]
    pub fn install_fonts(&mut self, files: impl IntoIterator<Item = Vec<u8>>) {
        self.installed
            .extend(files.into_iter().flat_map(crate::cosmic::installed_faces));
        self.set_web_fonts(&[]);
    }

    fn face_metrics(&self, font: FontId) -> Option<FontMetrics> {
        match font.0 {
            0 => Some(METRICS),
            id => self.generics.get(id as usize - 1).map(|g| g.metrics),
        }
    }
}

impl Default for FixedTextSystem {
    fn default() -> Self {
        Self::new()
    }
}

/// Approximate the built-in Ahem substitute's Latin, symbol and
/// ideograph coverage when the author supplied fallback families.
fn square_coverage(c: char) -> bool {
    matches!(c as u32, 0..=0xff | 0x131 | 0x152..=0x153 | 0x178 | 0x192 | 0x2c6..=0x2dd |
        0x394 | 0x3a5 | 0x3a7 | 0x3a9 | 0x3bc | 0x3c0 | 0x2000..=0x206f | 0x2100..=0x22ff |
        0x25ca | 0x3000 | 0xf000..=0xf002 | 0xfeff)
        || "〇一二三四五六七八九十囗土木横水火纵金".contains(c)
}

/// Characters drawn blank.
fn is_blank(c: char) -> bool {
    c.is_whitespace()
}

/// Fixed-face drawers suppress raw control IDs. Use Unicode control pictures
/// for C0 and DEL, and distinct private-use boxes for C1 (no control pictures).
/// Only the glyph ID changes; clusters still address the original text.
fn fixed_glyph(c: char) -> u32 {
    match c {
        '\t' | '\n' | '\r' => c as u32,
        // Use a blank glyph known to fixed-face drawers even when they
        // don't recognize ALM, MVS or the deprecated directional controls.
        '\u{061c}' | '\u{180e}' | '\u{206a}'..='\u{206f}' => 0x200b,
        '\0'..='\x1f' => 0x2400 + c as u32,
        '\x7f' => 0x2421,
        '\u{80}'..='\u{9f}' => 0xe000 + (c as u32 - 0x80),
        _ => c as u32,
    }
}

/// The character that stands for `c` in text from right to left (UAX #9 L4), of the common mirrored pairs.
fn mirrored(c: char) -> char {
    const PAIRS: &str = "()<>[]{}«»‹›≤≥≪≫⁅⁆⁽⁾₍₎⟨⟩⟪⟫〈〉《》「」『』【】〔〕（）＜＞［］｛｝｢｣";
    let at = PAIRS.chars().position(|p| p == c);
    at.and_then(|at| PAIRS.chars().nth(at ^ 1)).unwrap_or(c)
}

/// Parts of a run, in the order of its text, laid end to end in visual order.
fn end_to_end(mut parts: Vec<ShapedRun>, direction: Direction) -> ShapedRun {
    if direction == Direction::Rtl {
        parts.reverse();
    }
    let mut run = ShapedRun {
        direction,
        ..ShapedRun::default()
    };
    for part in parts {
        let x = run.width;
        run.glyphs.extend(part.glyphs.into_iter().map(|mut g| {
            g.x += x;
            g
        }));
        run.width += part.width;
        run.ascent = run.ascent.max(part.ascent);
        run.descent = run.descent.max(part.descent);
    }
    run
}

/// The box of a character as rectangles (x, y, width, height), with its code point cut into it, so that
/// letters differ to the eye. The outermost pixels stay, and with them the ink bounds. The 21 bits of
/// a code point stand in 5 rows of 5, or 7 rows of 3 in a narrow box; a box too small for either folds
/// them into the cells it has.
fn engraved(width: u32, height: u32, code: u32) -> Vec<[u32; 4]> {
    let (across, down) = (width.saturating_sub(2), height.saturating_sub(2));
    let (columns, rows) = [(5, 5), (3, 7)]
        .into_iter()
        .find(|&(columns, rows)| columns <= across && rows <= down)
        .unwrap_or((across.min(5), down.min(5)));
    let cells = columns * rows;
    if cells == 0 {
        return vec![[0, 0, width, height]];
    }
    let cut = (0..21)
        .filter(|bit| code >> bit & 1 != 0)
        .fold(0u32, |cut, bit| cut ^ 1 << (bit % cells));
    let side = (across / columns).min(down / rows);
    let (left, top) = ((width - columns * side) / 2, (height - rows * side) / 2);
    // the holes of each row of cells between two whole rows, then what is left between them
    let mut bands = vec![(0, Vec::new())];
    for row in 0..rows {
        let holes: Vec<_> = (0..columns)
            .filter(|column| cut >> (row * columns + column) & 1 != 0)
            .map(|column| (left + column * side, left + (column + 1) * side))
            .collect();
        bands.push((top + row * side, holes));
    }
    bands.push((top + rows * side, Vec::new()));
    bands.dedup_by(|next, band| next.1 == band.1);
    let mut rects = Vec::new();
    for (i, (y, holes)) in bands.iter().enumerate() {
        let bottom = bands.get(i + 1).map_or(height, |next| next.0);
        let mut x = 0;
        for &(start, end) in holes.iter().chain([&(width, width)]) {
            if start > x {
                rects.push([x, *y, start - x, bottom - y]);
            }
            x = end;
        }
    }
    rects
}

impl TextSystem for FixedTextSystem {
    fn set_font_substitutes(&mut self, faces: &mut dyn Iterator<Item = (&str, Option<&[String]>)>) {
        self.substitutes.clear();
        if !self.generics.is_empty() {
            // URL faces retain the fixed backend's square placeholder.
            // Resolve local() only against builtins, never recursively.
            for (name, local) in faces.take(1024) {
                let target = match local {
                    // a web font that loaded is drawn from its data (set_web_fonts); one that
                    // did not is not available, and its family is skipped
                    None if cfg!(feature = "cosmic") => continue,
                    None => Self::FAMILY,
                    Some(names) => {
                        let Some(target) = names.iter().find(|target| {
                            target.eq_ignore_ascii_case(Self::FAMILY)
                                || target.eq_ignore_ascii_case("Ahem")
                                || self.generics.iter().any(|g| {
                                    target.eq_ignore_ascii_case(&g.face.family)
                                        || matches!(&g.family, Family::Named(n) if target.eq_ignore_ascii_case(n))
                                })
                        }) else {
                            continue;
                        };
                        target.as_str()
                    }
                };
                self.substitutes.insert(name.to_ascii_lowercase(), target.to_owned());
            }
        }
    }

    fn set_web_fonts(&mut self, fonts: &[WebFont]) {
        if self.installed.is_empty() {
            return self.web.set(fonts);
        }
        // a rule of the document hides the installed family of its name (css-fonts-4 §4.2)
        let hidden = |face: &&WebFont| fonts.iter().any(|f| f.family == face.family);
        let installed = self.installed.iter().filter(|face| !hidden(face));
        let all: Vec<_> = fonts.iter().chain(installed).cloned().collect();
        self.web.set(&all);
    }

    fn face_by_fingerprint(&mut self, fingerprint: &[u8; 32], face_index: u32) -> Option<FontId> {
        self.web.by_fingerprint(fingerprint, face_index)
    }

    fn ink_extent(&mut self, font: FontId, glyph_id: u32) -> Option<(f32, f32)> {
        if is_web(font) {
            return self.web.ink_extent(font, glyph_id);
        }
        self.face(font)?;
        let c = char::from_u32(glyph_id)?;
        let scale = self.glyph_size(font, 1.);
        (!is_blank(c) && !crate::unicode::zero_width_control(c))
            .then_some((-METRICS.ascent * scale, METRICS.descent * scale))
    }

    fn match_font(&mut self, query: &FontQuery) -> Option<FontId> {
        Some(self.select(query))
    }

    fn face(&self, font: FontId) -> Option<&FaceInfo> {
        if is_web(font) {
            return self.web.face(font);
        }
        match font.0 {
            0 => Some(&self.face),
            id => self.generics.get(id as usize - 1).map(|g| &g.face),
        }
    }

    fn metrics(&mut self, font: FontId) -> Option<FontMetrics> {
        if is_web(font) {
            return self.web.metrics(font);
        }
        self.face_metrics(font)
    }

    fn glyph_size(&self, font: FontId, size: f32) -> f32 {
        let Some(generic) = font.0.checked_sub(1).and_then(|i| self.generics.get(i as usize)) else {
            return size;
        };
        let cell = generic
            .locale
            .map(UiFace::ink_scale)
            .or(generic.metrics.zero_advance)
            .unwrap_or(1.);
        // Use the same em fraction as Cosmic's outline emboldening.
        // Snap the expansion to whole pixels so subpixel growth cannot
        // shift the rounded baseline of an otherwise unchanged square.
        // The fallback serif bold cut also retains the regular advance.
        let extra = if generic.face.synthesis.bold || generic.family == Family::Serif && generic.face.weight == 700 {
            (size / 48.).round()
        } else {
            0.
        };
        size * cell + extra
    }

    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        if let Some(run) = crate::shape_separators(self, request) {
            return run;
        }
        let turns = request.direction == Direction::Rtl || !request.text.is_ascii();
        if turns && request.text.contains(|c| mirrored(c) != c) {
            self.shape_mirrored(request)
        } else {
            self.shape_run(request)
        }
    }

    fn add_font_data(&mut self, _data: Vec<u8>) -> Vec<FontId> {
        // it holds no font files of its own: a document's web fonts come through set_web_fonts
        Vec::new()
    }

    fn instance(&mut self, font: FontId, variations: &[FontVariation], synthesis: FontSynthesis) -> Option<FontId> {
        if is_web(font) {
            return self.web.instance(font, variations, synthesis);
        }
        self.fixed_instance(font, synthesis)
    }
}

impl FixedTextSystem {
    /// Shapes each mirrored character apart, in the direction of its level (UAX #9 L4). The level
    /// comes from the whole run, which later goes to several fonts in pieces.
    fn shape_mirrored(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        let mut ranges = Vec::new();
        let mut start = 0;
        for run in crate::unicode::bidi_runs(request.text, Some(request.direction)) {
            let direction = run.direction();
            for (offset, cluster) in request.text[run.range.clone()].grapheme_indices(true) {
                if !cluster.starts_with(|c| mirrored(c) != c) {
                    continue;
                }
                let at = run.range.start + offset;
                if start < at {
                    ranges.push((start..at, request.direction));
                }
                start = at + cluster.len();
                ranges.push((at..start, direction));
            }
        }
        if start < request.text.len() {
            ranges.push((start..request.text.len(), request.direction));
        }
        let shape = |(range, direction): (std::ops::Range<usize>, Direction)| {
            let start = range.start as u32;
            let mut part = self.shape_run(&ShapeRequest {
                direction,
                ..request.part(range)
            });
            part.glyphs.iter_mut().for_each(|g| g.cluster += start);
            part
        };
        let parts = ranges.into_iter().map(shape).collect();
        end_to_end(parts, request.direction)
    }

    fn shape_run(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        if self.web.is_active()
            && request
                .font
                .families
                .iter()
                .any(|f| matches!(f, Family::Named(n) if self.web.has_family(n)))
        {
            return self.shape_mixed(request);
        }
        let font = self.select(request.font);
        self.shape_fixed_variants(request, font)
    }

    /// The family that takes `c`: a web face whose `unicode-range` and cmap both include it,
    /// else the next listed family, else a system face for kana.
    fn cluster_pick(&mut self, request: &ShapeRequest<'_>, c: char, selector: Option<char>) -> ClusterPick {
        let families = &request.font.families;
        let mut fallback = None;
        let mut pick = ClusterPick::Fixed(families.len());
        for (i, family) in families.iter().enumerate() {
            match family {
                Family::Named(name) if self.web.has_family(name) => {
                    if let Some(font) = self.web.char_font(name, request.font, c) {
                        if let Some(selector) = selector
                            && !self.web.supports_presentation(font.1, c, selector)
                        {
                            fallback.get_or_insert(ClusterPick::Web(font));
                            continue;
                        }
                        fallback = None;
                        pick = ClusterPick::Web(font);
                        break;
                    }
                }
                Family::Named(name) if !self.has_named(name) => {}
                _ => {
                    pick = ClusterPick::Fixed(i);
                    break;
                }
            }
        }
        // CSS Fonts 4 §5.2: after all listed families miss, choose a
        // system fallback for the script, independently for each cluster.
        if pick == ClusterPick::Fixed(families.len()) && crate::Script::of(c).is_kana() {
            pick = ClusterPick::SystemKana;
        }
        fallback.unwrap_or(pick)
    }

    /// Shapes a run naming a web family: each cluster goes to the first family that has a
    /// glyph for it (a web face whose `unicode-range` and character map take it in), and each
    /// stretch of clusters on one choice is shaped on its own, then laid end to end in visual
    /// order.
    fn shape_mixed(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        let families = &request.font.families;
        let mut segments: Vec<(ClusterPick, usize, usize)> = Vec::new();
        // CSS Fonts 4 §5.2: the first available font is the one used for U+0020.
        let first_available = self.cluster_pick(request, ' ', None);
        for (offset, cluster) in request.text.grapheme_indices(true) {
            let Some(c) = cluster.chars().next() else {
                continue;
            };
            let selector = cluster.chars().nth(1).filter(|c| matches!(c, '\u{fe0e}' | '\u{fe0f}'));
            // CSS Fonts 4 §5.3: a private use character takes any family that the list names (icon fonts stand
            // behind the text's font), but no generic one. Without one the first font shows that it is missing.
            let pick = match self.cluster_pick(request, c, selector) {
                ClusterPick::Web(font) => ClusterPick::Web(font),
                ClusterPick::Fixed(i) if matches!(families.get(i), Some(Family::Named(_))) => ClusterPick::Fixed(i),
                _ if crate::unicode::private_use(c) => first_available,
                pick => pick,
            };
            match segments.last_mut() {
                Some((last, _, end)) if *last == pick => *end = offset + cluster.len(),
                _ => segments.push((pick, offset, offset + cluster.len())),
            }
        }
        // Layout adjusted the size for the first available face. Splitting the
        // run must not promote each segment's face to that primary face.
        let primary = self.select(request.font);
        let segment_size = |system: &mut Self, font| match request.size_adjust {
            Some(adjust) if font != primary => system.metrics(font).map_or(request.size, |m| adjust.size_for(&m)),
            _ => request.size,
        };
        let mut parts = Vec::with_capacity(segments.len());
        for (pick, start, end) in segments {
            let piece = request.part(start..end);
            let mut part = match pick {
                ClusterPick::Web((font, index)) => {
                    let size = segment_size(self, font);
                    self.web.shape(font, index, &ShapeRequest { size, ..piece })
                }
                ClusterPick::Fixed(_) | ClusterPick::SystemKana => {
                    // Later web families are not the fixed squares' to draw.
                    let families = if let ClusterPick::Fixed(i) = pick {
                        families[i..]
                            .iter()
                            .filter(|f| !matches!(f, Family::Named(n) if self.web.has_family(n)))
                            .cloned()
                            .collect()
                    } else {
                        vec![Family::SansSerif]
                    };
                    let query = FontQuery {
                        families,
                        ..request.font.clone()
                    };
                    let font = self.select(&query);
                    let size = segment_size(self, font);
                    self.shape_fixed_variants(
                        &ShapeRequest {
                            font: &query,
                            size,
                            ..piece
                        },
                        font,
                    )
                }
            };
            for glyph in &mut part.glyphs {
                glyph.cluster += start as u32;
            }
            parts.push(part);
        }
        let mut run = end_to_end(parts, request.direction);
        // As in shape_fixed, the first available face controls the run's
        // line metrics. Fallback glyphs can overhang that line. In particular,
        // half-size ruby and emphasis use the same strut when a mark falls back.
        if !run.glyphs.is_empty()
            && request.size.is_finite()
            && request.size > 0.
            && let Some(metrics) = self.metrics(primary)
        {
            run.ascent = metrics.ascent * request.size;
            run.descent = metrics.descent * request.size;
        }
        run
    }

    /// Whether a family name finds one of the fixed faces (the square face, Ahem, a named
    /// cut or a document's `local()` alias); a name that finds none is skipped.
    fn has_named(&self, name: &str) -> bool {
        let target = self
            .substitutes
            .get(&name.to_ascii_lowercase())
            .map_or(name, String::as_str);
        target.eq_ignore_ascii_case(Self::FAMILY)
            || target.eq_ignore_ascii_case("Ahem")
            || self.generics.iter().any(|g| {
                target.eq_ignore_ascii_case(&g.face.family)
                    || matches!(&g.family, Family::Named(n) if target.eq_ignore_ascii_case(n))
            })
    }

    fn shape_fixed_variants(&mut self, request: &ShapeRequest<'_>, font: FontId) -> ShapedRun {
        crate::variants::shape(request, |_| false, |r| self.shape_fixed(r, font))
    }

    fn shape_fixed(&mut self, request: &ShapeRequest<'_>, font: FontId) -> ShapedRun {
        let size = if request.size.is_finite() {
            request.size.max(0.0)
        } else {
            0.0
        };
        let mut clusters: Vec<(usize, &str)> = request.text.grapheme_indices(true).collect();
        if request.direction == Direction::Rtl {
            clusters.reverse();
        }
        let metrics = self.metrics(font).unwrap();
        let fallback = if font == self.face.id && request.font.families.len() > 1 {
            self.select_face(request.font, true, None)
        } else {
            font
        };
        let localized = request
            .language
            .and_then(UiFace::for_language)
            .filter(|_| request.font.families.contains(&Family::SystemUi))
            .map(|locale| (locale, self.select_face(request.font, fallback != font, Some(locale))));
        let primary = font;
        let mut glyphs = Vec::with_capacity(clusters.len());
        let mut x = 0.0;
        for (offset, cluster) in clusters {
            let Some(first) = cluster.chars().next() else {
                continue;
            };
            let font = if fallback != font && !square_coverage(first) {
                fallback
            } else {
                font
            };
            let font = match localized {
                Some((locale, local)) if font == fallback && locale.covers(first) => local,
                _ => font,
            };
            // Under font-size-adjust a fallback face takes its own adjusted size.
            let size = match request.size_adjust {
                Some(adjust) if font != primary => self.metrics(font).map_or(size, |m| adjust.size_for(&m)),
                _ => size,
            };
            let advance = if crate::unicode::zero_width_control(first) {
                0.0
            } else {
                // Only a different cut changes cell metrics. Splitting a
                // run at a style or bidi boundary must preserve its width.
                let spacing = if request.letter_spacing != 0.
                    && crate::unicode::suppress_tracking(request.text, offset..offset + cluster.len())
                {
                    0.
                } else {
                    request.letter_spacing
                };
                self.advance(font, first, size) + spacing
            };
            glyphs.push(ShapedGlyph {
                font,
                glyph_id: fixed_glyph(match request.direction {
                    // shape_mirrored gave it the direction of its level
                    Direction::Rtl => mirrored(first),
                    Direction::Ltr => first,
                }),
                cluster: offset as u32,
                x,
                y: 0.0,
                advance,
                size,
            });
            x += advance;
        }
        ShapedRun {
            glyphs,
            width: x,
            ascent: metrics.ascent * size,
            descent: metrics.descent * size,
            direction: request.direction,
        }
    }

    fn fixed_instance(&mut self, font: FontId, synthesis: FontSynthesis) -> Option<FontId> {
        let face = self.face(font)?;
        if font == self.face.id || face.synthesis == synthesis {
            return Some(font);
        }
        let original = &self.generics[font.0 as usize - 1];
        // A real bold cut is a distinct base. Only synthetic weight and
        // slant can be switched off when replaying an instance.
        let base_weight = |f: &FaceInfo| if f.synthesis.bold { 400 } else { f.weight };
        Some(
            self.generics
                .iter()
                .find(|g| {
                    g.family == original.family
                        && g.locale == original.locale
                        && base_weight(&g.face) == base_weight(face)
                        && g.face.synthesis == synthesis
                })
                .map_or(font, |g| g.face.id),
        )
    }
}

impl GlyphRasterizer for FixedTextSystem {
    fn rasterize(&mut self, font: FontId, glyph_id: u32, size: f32, subpixel: (f32, f32)) -> Option<GlyphImage> {
        if is_web(font) {
            return self.web.rasterize(font, glyph_id, size, subpixel);
        }
        let face = self.face(font)?;
        let (width, height, top) = Self::ink_box(face, glyph_id, size)?;
        // a mask past u32's pixel count is not drawn (the multiply would overflow)
        let pixels = width.checked_mul(height)?;
        let mut mask = vec![0; pixels as usize];
        for [x, y, across, down] in Self::ink_rects(face, glyph_id, size) {
            for row in mask
                .chunks_exact_mut(width as usize)
                .skip(y as usize)
                .take(down as usize)
            {
                row[x as usize..(x + across) as usize].fill(255);
            }
        }
        let mut left = 0;
        let mut stride = width;
        let angle = face.synthesis.oblique_degrees;
        if angle != 0. {
            // Shift each scanline about the baseline without changing advances.
            let slope = angle.to_radians().tan();
            let shift = |row: u32| ((top as f32 - row as f32) * slope).round() as i32;
            left = shift(height - 1);
            stride = width.checked_add(shift(0).abs_diff(left))?;
            let mut skewed = vec![0; stride.checked_mul(height)? as usize];
            for (row, source) in mask.chunks_exact(width as usize).enumerate() {
                let start = row * stride as usize + (shift(row as u32) - left) as usize;
                skewed[start..start + source.len()].copy_from_slice(source);
            }
            mask = skewed;
        }
        Some(GlyphImage {
            left,
            top,
            width: stride,
            height,
            content: GlyphContent::Mask(mask),
        })
    }
}
