//! The page renderer's text interface: fonts, font matching, shaping, metrics, glyph images, line
//! breaking opportunities and bidi, behind traits of ours.
//!
//! # What this crate owns
//!
//! - The interface layout and painting use for text: [`TextSystem`] (a font database,
//!   matching by family, weight, style and stretch, shaping a run with its direction,
//!   script and language, font metrics) and [`GlyphRasterizer`] (a glyph's image, for a rasterizer
//!   in tests; Xiu draws glyphs itself).
//! - Font instances: a [`FontId`] names a face with the variation coordinates and
//!   synthesis its drawer applies ([`FaceInfo`]). The cosmic shaper accepts weight only.
//! - Unicode below layout ([`unicode`]): line breaking opportunities (UAX #14), bidi
//!   levels (UAX #9), script runs (UAX #24) and graphemes (UAX #29).
//! - Two implementations: [`CosmicTextSystem`] over cosmic-text 0.19, the text stack Xiu
//!   uses, so one font stack serves both (feature `cosmic`, on by default); and
//!   [`FixedTextSystem`], deterministic square glyphs without font files, for layout tests
//!   and reftests.
//!
//! # What it must not do
//!
//! - Lay out lines or boxes: it says where a line may break; `lhtml-layout` decides.
//! - Know CSS: queries come as plain families, weights and styles; `lhtml-layout` maps the
//!   computed style to them.
//! - Draw: glyph images go to whoever draws; Xiu rasterizes with its
//!   own pipeline from the display list's glyph ids.
//!
//! Where CSS asks for more than the crate below can do, our own code extends or replaces
//! the implementation behind the same traits.

#![forbid(unsafe_code)]

mod color;
#[cfg(feature = "cosmic")]
mod cosmic;
pub use color::ColorFont;
mod fixed;
mod fixed_web;
pub mod unicode;
mod variants;
pub mod webfont;

#[cfg(feature = "cosmic")]
pub use cosmic::CosmicTextSystem;
pub use fixed::FixedTextSystem;
pub use unicode::{BidiRun, BreakOpportunity, Script};

/// A document's web font: one `@font-face` rule's decoded font data (sfnt bytes, see
/// [`webfont::decode_font`]) and the descriptors that select it.
#[derive(Clone, Debug, PartialEq)]
pub struct WebFont {
    pub overrides: MetricOverrides,
    /// The CSS family name the rule adds the face to, ASCII lowercase.
    pub family: String,
    pub data: std::sync::Arc<Vec<u8>>,
    /// The `font-weight` descriptor's range.
    pub weight: (u16, u16),
    pub style: FontStyle,
    /// The `font-stretch` descriptor's range, in percent.
    pub stretch: (f32, f32),
    /// The `unicode-range` descriptor; empty for all of Unicode.
    pub unicode_range: Vec<(u32, u32)>,
}

impl WebFont {
    /// The same data (by address) and descriptors: what lets a text system skip a repeated
    /// [`TextSystem::set_web_fonts`] without hashing the data again.
    pub fn same(&self, other: &WebFont) -> bool {
        std::sync::Arc::ptr_eq(&self.data, &other.data)
            && self.overrides == other.overrides
            && self.family == other.family
            && self.weight == other.weight
            && self.style == other.style
            && self.stretch == other.stretch
            && self.unicode_range == other.unicode_range
    }

    /// Whether the `unicode-range` descriptor takes in `c`.
    pub fn in_range(&self, c: char) -> bool {
        self.unicode_range.is_empty() || self.unicode_range.iter().any(|&(a, b)| (a..=b).contains(&(c as u32)))
    }

    /// How far the face's descriptors are from a query, smaller nearer (CSS Fonts 4 font
    /// matching: stretch first, then style, then weight; a descriptor's range matches any
    /// value inside it).
    pub fn distance(&self, query: &FontQuery) -> ((bool, u32), u8, u32) {
        let width = query.requested_width();
        let stretch = stretch_rank(width, width.max(self.stretch.0).min(self.stretch.1));
        let style = match (query.style, self.style) {
            (a, b) if a == b => 0,
            (FontStyle::Italic, FontStyle::Oblique) if query.synthesis.oblique_only => 4,
            // CSS Fonts 4, font-style matching: italic may use oblique,
            // but an oblique request tries upright before an italic cut.
            (FontStyle::Italic, FontStyle::Oblique) => 1,
            (FontStyle::Oblique, FontStyle::Italic) => 4,
            (FontStyle::Normal, _) => 2,
            _ => 3,
        };
        let w = f32::from(query.weight);
        let (lo, hi) = (f32::from(self.weight.0), f32::from(self.weight.1));
        // below 400 lighter faces come first, above 500 heavier ones; 400 to 500 try up to 500
        let weight = if (lo..=hi).contains(&w) {
            0
        } else if w < 400. {
            if hi < w {
                (w - hi) as u32
            } else {
                1000 + (lo - w) as u32
            }
        } else if w > 500. {
            if lo > w {
                (lo - w) as u32
            } else {
                1000 + (w - hi) as u32
            }
        } else if lo > w && lo <= 500. {
            (lo - w) as u32
        } else if hi < w {
            500 + (w - hi) as u32
        } else {
            1000 + (lo - w) as u32
        };
        (stretch, style, weight)
    }
}

// CSS Fonts 4 searches narrower faces first at or below normal width, wider
// ones first above it. Nonnegative float bits sort by distance without rounding.
fn stretch_rank(width: f32, actual: f32) -> (bool, u32) {
    let reverse = if width <= 100. { actual > width } else { actual < width };
    (reverse, (actual - width).abs().to_bits())
}

/// A face instance the text system knows (a face, its variation coordinates and its
/// synthesis): its position in the system's face table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontId(pub u32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontStyle {
    #[default]
    Normal,
    Italic,
    Oblique,
}

/// A family in a font query: a name, or one of CSS's generic families.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Named(String),
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
    SystemUi,
}

/// What a font is asked for by (CSS Fonts 4's font matching inputs).
#[derive(Clone, Debug, PartialEq)]
pub struct FontQuery {
    /// Synthesis permissions apply after matching real faces and variable axes.
    pub synthesis: SynthesisOptions,
    /// The slnt coordinate came from font-style, so descriptor limits still apply.
    pub automatic_slant: bool,
    /// Overrides indexed by CSS family, applied only to matching document faces.
    pub web_settings: std::sync::Arc<[WebSettings]>,
    /// Tried in order; the first family with a face wins.
    pub families: Vec<Family>,
    /// 1 to 1000 (400 normal, 700 bold).
    pub weight: u16,
    pub style: FontStyle,
    /// A percentage of the normal width (100).
    pub stretch: f32,
    /// Requested coordinates after face matching. Unknown axes are ignored by each face.
    pub variations: std::sync::Arc<std::collections::BTreeMap<[u8; 4], f32>>,
    /// Automatic optical size when enabled, overridden by an explicit `opsz` coordinate.
    pub optical_size: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SynthesisOptions {
    pub weight: bool,
    pub style: bool,
    pub oblique_only: bool,
    /// High-level variants eligible for fallback when native forms are missing.
    pub small_caps: bool,
    pub position: bool,
}

impl Default for SynthesisOptions {
    fn default() -> Self {
        Self {
            weight: true,
            style: true,
            oblique_only: false,
            small_caps: false,
            position: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WebSettings {
    pub family: String,
    pub face: Option<FaceSelector>,
    pub features: Vec<FontFeature>,
    pub variations: std::sync::Arc<std::collections::BTreeMap<[u8; 4], f32>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FaceSelector {
    pub explicit_weight: bool,
    pub oblique_range: Option<(f32, f32)>,
    pub weight: (u16, u16),
    pub style: FontStyle,
    pub stretch: (f32, f32),
    pub unicode_range: Vec<(u32, u32)>,
}

impl FontQuery {
    #[cfg(feature = "cosmic")]
    fn settings_for<'a>(&'a self, web: &WebFont) -> impl Iterator<Item = &'a WebSettings> {
        self.web_settings.iter().filter(move |s| {
            s.family.eq_ignore_ascii_case(&web.family)
                && s.face.as_ref().is_none_or(|f| {
                    f.weight == web.weight
                        && f.style == web.style
                        && f.stretch == web.stretch
                        && f.unicode_range == web.unicode_range
                })
        })
    }

    #[cfg(feature = "cosmic")]
    fn web_selector(&self, web: &WebFont) -> Option<&FaceSelector> {
        self.settings_for(web).find_map(|s| s.face.as_ref())
    }

    #[cfg(feature = "cosmic")]
    fn web_query(&self, web: &WebFont) -> std::borrow::Cow<'_, Self> {
        let mut query = std::borrow::Cow::Borrowed(self);
        let Some(settings) = self.settings_for(web).find(|s| s.face.is_some()) else {
            return query;
        };
        let face = settings.face.as_ref().unwrap();
        // Only automatic coordinates are limited by the face descriptors.
        // A low-level setting on the element still wins over both.
        if face.explicit_weight {
            let (a, b) = face.weight;
            query.to_mut().weight = self.weight.clamp(a.min(b), a.max(b));
        }
        let mut axes = settings.variations.clone();
        if let Some((a, b)) = face.oblique_range
            && a.is_finite()
            && b.is_finite()
        {
            let degrees = if self.style == FontStyle::Normal {
                0.
            } else {
                self.oblique_degrees()
            };
            std::sync::Arc::make_mut(&mut axes)
                .entry(*b"slnt")
                .or_insert(-degrees.clamp(a.min(b), a.max(b)));
            if face.style == FontStyle::Normal {
                std::sync::Arc::make_mut(&mut axes).entry(*b"ital").or_insert(0.);
            }
        }
        if !axes.is_empty() {
            for (&tag, &v) in self.variations.iter() {
                if self.automatic_slant && tag == *b"slnt" && axes.contains_key(&tag) {
                    continue;
                }
                std::sync::Arc::make_mut(&mut axes).insert(tag, v);
            }
            query.to_mut().variations = axes;
        }
        query
    }

    #[cfg(feature = "cosmic")]
    fn oblique_degrees(&self) -> f32 {
        if self.automatic_slant
            && let Some(&angle) = self.variations.get(b"slnt")
        {
            return (-angle).clamp(-89., 89.);
        }
        FontSynthesis::OBLIQUE_DEGREES
    }

    #[cfg(feature = "cosmic")]
    fn web_features<'a>(&self, web: &WebFont, features: &'a [FontFeature]) -> std::borrow::Cow<'a, [FontFeature]> {
        if self.web_settings.is_empty() {
            return std::borrow::Cow::Borrowed(features);
        }
        let mut merged = std::collections::BTreeMap::new();
        for s in self.settings_for(web) {
            merged.extend(s.features.iter().map(|f| (f.tag, f.value)));
        }
        if merged.is_empty() {
            return std::borrow::Cow::Borrowed(features);
        }
        merged.extend(features.iter().map(|f| (f.tag, f.value)));
        std::borrow::Cow::Owned(
            merged
                .into_iter()
                .map(|(tag, value)| FontFeature { tag, value })
                .collect(),
        )
    }

    fn requested_width(&self) -> f32 {
        if self.stretch.is_finite() { self.stretch } else { 100. }
    }
}

impl Default for FontQuery {
    fn default() -> Self {
        FontQuery {
            synthesis: SynthesisOptions::default(),
            automatic_slant: false,
            web_settings: Default::default(),
            families: vec![Family::Serif],
            weight: 400,
            style: FontStyle::Normal,
            stretch: 100.0,
            variations: Default::default(),
            optical_size: None,
        }
    }
}

/// Where a face's data comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FaceSource {
    /// A font the operating system has.
    System,
    /// Font data added at run time ([`TextSystem::add_font_data`]: web fonts, fonts that the host
    /// brings).
    Data,
    /// A face the text system makes up (the fixed system's boxes).
    Builtin(String),
}

/// An OpenType variation axis and its value in the axis's own units, as OpenType and CSS's
/// `font-variation-settings` write it (`wght` 700).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontVariation {
    pub tag: [u8; 4],
    pub value: f32,
}

impl FontVariation {
    /// The weight axis.
    pub const WGHT: [u8; 4] = *b"wght";
    /// The optical size axis.
    pub const OPSZ: [u8; 4] = *b"opsz";

    pub const fn new(tag: [u8; 4], value: f32) -> FontVariation {
        FontVariation { tag, value }
    }
}

/// What a drawer synthesizes for a face that lacks the weight or slant asked of it (CSS
/// Fonts 4's `font-synthesis`). Layout measures without it: synthesis changes the glyphs'
/// outlines, not their advances.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FontSynthesis {
    /// Thicken the outlines: a weight of 600 or more was asked of a face whose heaviest
    /// weight is below 600.
    pub bold: bool,
    /// Skew the outlines by this angle in degrees, their tops to the right: italic or
    /// oblique asked of an upright face ([`FontSynthesis::OBLIQUE_DEGREES`]); 0 upright.
    pub oblique_degrees: f32,
}

impl FontSynthesis {
    /// CSS Fonts 4 §2.8 allows the UA to synthesize missing bold faces.
    /// For hinted bitmaps, grow by a whole pixel at minimum and keep
    /// grid-fitted stems on pixel boundaries. Advances are unchanged.
    #[cfg(feature = "cosmic")]
    pub(crate) fn raster_weight(self, size: f32) -> f32 {
        if self.bold { (size / 48.).round().max(1.) } else { 0. }
    }

    /// The skew of a synthesized italic: 14 degrees, cosmic-text's (and about Skia's, a
    /// quarter of the height).
    pub const OBLIQUE_DEGREES: f32 = 14.0;

    /// Our rule, as Firefox's (CSS Fonts 4 leaves it to the user agent): bold when a weight
    /// of 600 or more is asked of a face whose heaviest weight (a variable face's `wght`
    /// maximum) is below 600; oblique when italic or oblique is asked of an upright face.
    pub fn for_request(weight: u16, style: FontStyle, heaviest: u16, face_style: FontStyle) -> FontSynthesis {
        FontSynthesis {
            bold: weight >= 600 && heaviest < 600,
            oblique_degrees: if style != FontStyle::Normal && face_style == FontStyle::Normal {
                Self::OBLIQUE_DEGREES
            } else {
                0.0
            },
        }
    }

    pub fn is_none(&self) -> bool {
        !self.bold && self.oblique_degrees == 0.0
    }
}

impl FaceInfo {
    /// Upright vertical glyphs are sheared at paint time. The fixed square face
    /// has no slanted instance, so it takes the requested angle directly.
    pub fn vertical_oblique_slope(&self, requested_degrees: f32) -> f32 {
        let degrees = if self.synthesis.oblique_degrees != 0.
            || (self.family == FixedTextSystem::FAMILY
                && matches!(&self.source, FaceSource::Builtin(name) if name == "fixed"))
        {
            requested_degrees
        } else {
            0.
        };
        degrees.clamp(-89., 89.).to_radians().tan()
    }
}

/// A face and the variation coordinates and synthesis its drawer applies, as carried in
/// the display list's font table.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceInfo {
    pub overrides: MetricOverrides,
    /// COLR v0 outlines and CPAL colors, shared across instances.
    pub color: Option<ColorFont>,
    pub id: FontId,
    pub family: String,
    pub postscript_name: String,
    /// The face's own weight, style and stretch: what finds it in a font database (the
    /// instance's weight is in `variations`).
    pub weight: u16,
    pub style: FontStyle,
    pub stretch: f32,
    pub monospaced: bool,
    /// The face's index in its font file (a collection holds several).
    pub face_index: u32,
    /// [`fingerprint`] of the font file's bytes: the face's identity across machines.
    pub fingerprint: [u8; 32],
    pub source: FaceSource,
    /// Axis coordinates for this instance, clamped to the face's supported ranges.
    pub variations: Vec<FontVariation>,
    pub synthesis: FontSynthesis,
}

/// CSS Fonts 4, @font-face metrics. Percentages replace font metrics
/// before size-adjust scales *all* metrics and outlines of this face.
/// Scaling the aspect too lets font-size-adjust normalize the result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetricOverrides {
    pub ascent: Option<f32>,
    pub descent: Option<f32>,
    pub line_gap: Option<f32>,
    pub scale: f32,
}

impl Default for MetricOverrides {
    fn default() -> Self {
        Self {
            ascent: None,
            descent: None,
            line_gap: None,
            scale: 1.,
        }
    }
}

#[cfg(feature = "cosmic")]
impl MetricOverrides {
    fn glyph_size(self, size: f32) -> f32 {
        (size * self.scale).min(10_000.)
    }

    fn apply(self, m: FontMetrics) -> FontMetrics {
        let s = self.scale;
        FontMetrics {
            ascent: self.ascent.unwrap_or(m.ascent) * s,
            descent: self.descent.unwrap_or(m.descent) * s,
            line_gap: self.line_gap.unwrap_or(m.line_gap) * s,
            x_height: m.x_height * s,
            cap_height: m.cap_height * s,
            zero_advance: m.zero_advance.map(|v| v * s),
            underline_offset: m.underline_offset * s,
            underline_thickness: m.underline_thickness * s,
            strikeout_offset: m.strikeout_offset * s,
            strikeout_thickness: m.strikeout_thickness * s,
        }
    }
}

/// A face's metrics in em units (multiply by the font size).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    /// Above the baseline.
    pub ascent: f32,
    /// Below the baseline, positive.
    pub descent: f32,
    pub line_gap: f32,
    /// The face's x-height (or the top of its x glyph), with the CSS 0.5em fallback.
    pub x_height: f32,
    /// Horizontal advance of this face's U+0030, absent if it has no zero or advance.
    pub zero_advance: Option<f32>,
    pub cap_height: f32,
    /// From the baseline to the underline's top, positive below.
    pub underline_offset: f32,
    pub underline_thickness: f32,
    /// From the baseline to the line-through's top, positive above.
    pub strikeout_offset: f32,
    pub strikeout_thickness: f32,
}

/// The face metric `font-size-adjust` normalizes (CSS Fonts 5 §2.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SizeAdjustMetric {
    ExHeight,
    CapHeight,
    ChWidth,
    /// The text system reads no ideographic advances: the CSS 1em fallback.
    IcWidth,
    /// As `IcWidth`.
    IcHeight,
}

impl FontMetrics {
    /// The face's aspect value for `metric`, in em.
    pub fn aspect(&self, metric: SizeAdjustMetric) -> f32 {
        match metric {
            SizeAdjustMetric::ExHeight => self.x_height,
            SizeAdjustMetric::CapHeight => self.cap_height,
            SizeAdjustMetric::ChWidth => self.zero_advance.unwrap_or(0.5),
            SizeAdjustMetric::IcWidth | SizeAdjustMetric::IcHeight => 1.,
        }
    }
}

/// The used font size for `font-size-adjust: <metric> <target>`: `size * target / aspect`,
/// where `aspect` is the matched face's metric in em. A face without a usable aspect, or a
/// non-finite result, keeps `size`. Each face of a run is adjusted with its own aspect.
pub fn adjusted_font_size(size: f32, target: f32, aspect: f32) -> f32 {
    let used = size * target / aspect;
    if aspect > 0. && aspect.is_finite() && used.is_finite() {
        used
    } else {
        size
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

/// An OpenType feature setting (`font-feature-settings: "liga" 0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontFeature {
    pub tag: [u8; 4],
    pub value: u32,
}

/// `font-variant-numeric: tabular-nums` as an OpenType feature.
pub const TABULAR_NUMS: FontFeature = FontFeature {
    tag: *b"tnum",
    value: 1,
};

/// The OpenType features a run is shaped with. Letter spacing turns the optional ligatures
/// a font has on by itself (`liga`, `clig`) off (css-text-3 §8.2). Required ones stay, and
/// the request's own features come later, so they win (css-fonts-4 §7.2).
#[cfg(feature = "cosmic")]
pub(crate) fn shaping_features(request: &ShapeRequest<'_>) -> impl Iterator<Item = FontFeature> {
    let spaced = request.letter_spacing != 0.;
    [*b"liga", *b"clig"]
        .into_iter()
        .filter(move |_| spaced)
        .map(|tag| FontFeature { tag, value: 0 })
        .chain(request.features.iter().copied())
}

/// Pads each ASCII digit cluster of a left-to-right run to `widest` px, centring it in
/// the wider cell, for a font without (or ignoring) the `tnum` feature. `text` is the
/// run's text, which the glyph clusters index.
pub fn pad_tabular_digits(run: &mut ShapedRun, text: &str, widest: f32) {
    let mut shift = 0.0;
    for cluster in run.glyphs.chunk_by_mut(|a, b| a.cluster == b.cluster) {
        let start = cluster[0].cluster as usize;
        let mut offset = shift;
        if text.as_bytes().get(start).is_some_and(u8::is_ascii_digit) {
            let advance: f32 = cluster.iter().map(|g| g.advance).sum();
            let extra = (widest - advance).max(0.);
            offset += extra / 2.;
            cluster[0].advance += extra;
            shift += extra;
        }
        for glyph in cluster {
            glyph.x += offset;
        }
    }
    run.width += shift;
}

impl<'a> ShapeRequest<'a> {
    /// The request for the bytes `range` of this one's text alone, which still join with the
    /// text around them.
    pub(crate) fn part(&self, range: std::ops::Range<usize>) -> ShapeRequest<'a> {
        let [mut before, mut after] = self.context;
        if range.start > 0 {
            before = &self.text[..range.start];
        }
        if range.end < self.text.len() {
            after = &self.text[range.end..];
        }
        ShapeRequest {
            text: &self.text[range],
            context: [before, after],
            ..*self
        }
    }
}

/// One run to shape: text in one direction and one script, with one font query.
#[derive(Clone, Debug)]
pub struct ShapeRequest<'a> {
    pub text: &'a str,
    pub font: &'a FontQuery,
    /// The font size in CSS px.
    pub size: f32,
    pub direction: Direction,
    /// The run's script (ISO 15924), when the caller has itemized it.
    pub script: Option<Script>,
    /// The content language (BCP 47, from `lang`).
    pub language: Option<&'a str>,
    pub features: &'a [FontFeature],
    /// Extra space after each glyph cluster, in px (`letter-spacing`).
    pub letter_spacing: f32,
    /// The text before and after the run that its first and last letters join with, though it
    /// is not shaped here (css-text-3 §7.3). Empty where nothing joins.
    pub context: [&'a str; 2],
    /// `font-size-adjust` on the run: each fallback face is shaped at its own adjusted
    /// size. `None` keeps every glyph at `size`.
    pub size_adjust: Option<SizeAdjust>,
}

/// Unicode §5.8: line and paragraph separators are layout controls. When
/// retained within a line, give them space glyphs, even if the font maps
/// them to visible marks. Match and shape the space with its neighbours,
/// then restore cluster positions in the original UTF-8.
fn shape_separators(system: &mut dyn TextSystem, request: &ShapeRequest<'_>) -> Option<ShapedRun> {
    let separators = ['\u{2028}', '\u{2029}'];
    if !request.text.contains(separators) {
        return None;
    }
    let mut text = String::with_capacity(request.text.len());
    let mut offsets = Vec::with_capacity(request.text.len());
    for (start, c) in request.text.char_indices() {
        text.push(if separators.contains(&c) { ' ' } else { c });
        offsets.resize(text.len(), start as u32);
    }
    // One bounded re-entry: the replacement contains no separators.
    let mut run = system.shape(&ShapeRequest {
        text: &text,
        ..*request
    });
    for g in &mut run.glyphs {
        if let Some(&original) = offsets.get(g.cluster as usize) {
            g.cluster = original;
        }
    }
    Some(run)
}

/// `font-size-adjust: <metric> <target>` for a run whose font size (before adjusting) is
/// `size`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SizeAdjust {
    pub metric: SizeAdjustMetric,
    pub target: f32,
    /// The computed font size before adjusting, in px.
    pub size: f32,
}

impl SizeAdjust {
    /// The size a face with these metrics is shaped at: `adjusted_font_size` with the
    /// face's own aspect.
    pub fn size_for(&self, metrics: &FontMetrics) -> f32 {
        adjusted_font_size(self.size, self.target, metrics.aspect(self.metric))
    }
}

/// One shaped glyph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapedGlyph {
    /// The face it came from (fallback may use several in one run).
    pub font: FontId,
    pub glyph_id: u32,
    /// The byte offset in the run's text of the cluster the glyph belongs to.
    pub cluster: u32,
    /// Where the glyph's origin sits from the run's start (its pen position plus the
    /// shaper's offset), in px.
    pub x: f32,
    /// The origin's offset from the baseline, in px, positive down (usually 0).
    pub y: f32,
    /// How far the pen moves after it, in px (letter spacing included).
    pub advance: f32,
    /// The font size the glyph was shaped at and is drawn at, in px: the run's size, or
    /// a fallback face's own size under `font-size-adjust`.
    pub size: f32,
}

/// One step of a glyph's outline, in px from the glyph's origin on the baseline, y down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OutlineVerb {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    QuadTo(f32, f32, f32, f32),
    CurveTo(f32, f32, f32, f32, f32, f32),
    Close,
}

/// A shaped run: its glyphs in visual (drawing) order, and its extent in px.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapedRun {
    pub glyphs: Vec<ShapedGlyph>,
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    pub direction: Direction,
}

/// What a glyph image holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlyphContent {
    /// One coverage byte per pixel.
    Mask(Vec<u8>),
    /// Four bytes per pixel, RGBA with straight (not premultiplied) alpha: colour glyphs
    /// (emoji).
    Color(Vec<u8>),
}

/// A glyph rasterized at one size: its pixels and where they sit from the glyph's origin
/// on the baseline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphImage {
    pub left: i32,
    /// From the baseline up to the image's top row.
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub content: GlyphContent,
}

/// The text interface layout uses.
pub trait TextSystem {
    /// Replace document-scoped substitutes for backends without font files.
    /// Each item gives a CSS family and its ordered local targets (None for URL sources).
    fn set_font_substitutes(&mut self, _faces: &mut dyn Iterator<Item = (&str, Option<&[String]>)>) {}
    /// Replace the document's web fonts (its loaded `@font-face` faces): a query naming one
    /// of their families matches them before anything else. A system that keeps no font
    /// files ignores them.
    fn set_web_fonts(&mut self, _fonts: &[WebFont]) {}
    /// The face a display list's font table names by file fingerprint and index, for
    /// systems whose faces a family name does not find again (a document's web fonts).
    fn face_by_fingerprint(&mut self, _fingerprint: &[u8; 32], _face_index: u32) -> Option<FontId> {
        None
    }
    /// The face a query matches, trying its families in order and then the system's
    /// default; `None` when the system has no fonts at all.
    fn match_font(&mut self, query: &FontQuery) -> Option<FontId>;
    /// What a face is.
    fn face(&self, font: FontId) -> Option<&FaceInfo>;
    /// A face's metrics.
    fn metrics(&mut self, font: FontId) -> Option<FontMetrics>;
    /// Vertical extent of glyph ink in ems relative to the baseline, positive down.
    fn ink_extent(&mut self, _font: FontId, _glyph_id: u32) -> Option<(f32, f32)> {
        None
    }

    /// Size to give the drawer for this face. A fallback can scale its
    /// glyphs to fit the measured cells without changing the line strut.
    fn glyph_size(&self, _font: FontId, size: f32) -> f32 {
        size
    }
    /// Shapes one run, falling back to other faces for characters the first lacks. The text
    /// holds no paragraph separator: layout splits lines at forced breaks first. Each glyph
    /// names the instance to draw, with the variations and synthesis chosen for its face.
    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun;
    /// Adds font data (a web font, a font that the host brings); the faces it
    /// held.
    fn add_font_data(&mut self, data: Vec<u8>) -> Vec<FontId>;
    /// The instance of `font`'s face at these variation coordinates and with this
    /// synthesis: what a drawer rasterizes a display list's font table entry with. `None`
    /// for a font the system does not know.
    fn instance(&mut self, font: FontId, variations: &[FontVariation], synthesis: FontSynthesis) -> Option<FontId>;
}

/// Glyph images, for whoever rasterizes on the CPU.
pub trait GlyphRasterizer {
    /// The image of one glyph of an instance (its variations applied, its synthesis drawn)
    /// at `size` px, at a subpixel offset in `[0, 1)` on each axis; `None` for a glyph with
    /// no pixels (a space).
    fn rasterize(&mut self, font: FontId, glyph_id: u32, size: f32, subpixel: (f32, f32)) -> Option<GlyphImage>;
}

impl<T: TextSystem + ?Sized> TextSystem for Box<T> {
    fn set_font_substitutes(&mut self, faces: &mut dyn Iterator<Item = (&str, Option<&[String]>)>) {
        (**self).set_font_substitutes(faces);
    }
    fn set_web_fonts(&mut self, fonts: &[WebFont]) {
        (**self).set_web_fonts(fonts);
    }
    fn face_by_fingerprint(&mut self, fingerprint: &[u8; 32], face_index: u32) -> Option<FontId> {
        (**self).face_by_fingerprint(fingerprint, face_index)
    }
    fn match_font(&mut self, query: &FontQuery) -> Option<FontId> {
        (**self).match_font(query)
    }

    fn face(&self, font: FontId) -> Option<&FaceInfo> {
        (**self).face(font)
    }

    fn metrics(&mut self, font: FontId) -> Option<FontMetrics> {
        (**self).metrics(font)
    }

    fn ink_extent(&mut self, font: FontId, glyph_id: u32) -> Option<(f32, f32)> {
        (**self).ink_extent(font, glyph_id)
    }

    fn glyph_size(&self, font: FontId, size: f32) -> f32 {
        (**self).glyph_size(font, size)
    }

    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        (**self).shape(request)
    }

    fn add_font_data(&mut self, data: Vec<u8>) -> Vec<FontId> {
        (**self).add_font_data(data)
    }

    fn instance(&mut self, font: FontId, variations: &[FontVariation], synthesis: FontSynthesis) -> Option<FontId> {
        (**self).instance(font, variations, synthesis)
    }
}

impl<T: GlyphRasterizer + ?Sized> GlyphRasterizer for Box<T> {
    fn rasterize(&mut self, font: FontId, glyph_id: u32, size: f32, subpixel: (f32, f32)) -> Option<GlyphImage> {
        (**self).rasterize(font, glyph_id, size, subpixel)
    }
}

/// The fingerprint of a font file: the SHA-256 of its bytes, the face's identity in the
/// display list's font table (`lhtml_display_list::Fingerprint::of` is the same function).
pub fn fingerprint(bytes: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).into()
}
