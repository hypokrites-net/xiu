//! CSS Fonts variant groups and low-level OpenType feature values.
use super::*;
use PropertyDeclaration as D;

pub type FeatureSettings = Arc<BTreeMap<[u8; 4], u32>>;
pub type VariantWords = Arc<[&'static str]>;
pub type Alternates = Arc<[(&'static str, Vec<String>)]>;

pub(super) fn feature_settings(p: &mut ValueParser<'_>) -> Option<FeatureSettings> {
    let mut values = BTreeMap::new();
    if !p.keyword("normal") {
        loop {
            let Token::String(name) = p.next_token()? else {
                return None;
            };
            let tag: [u8; 4] = name.as_bytes().try_into().ok()?;
            if !tag.iter().all(|b| (32..=126).contains(b)) || values.len() >= 256 {
                return None;
            }
            let value = if p.keyword("off") {
                0
            } else if p.keyword("on") || p.is_exhausted() {
                1
            } else if let Some(n) = p.attempt(integer) {
                u32::try_from(n).ok()?
            } else {
                1
            };
            values.insert(tag, value);
            if !comma(p) {
                break;
            }
        }
    }
    Some(Arc::new(values))
}

pub(super) fn synthesis_style(p: &mut ValueParser<'_>) -> Option<&'static str> {
    keyword_of(
        p,
        &[("none", "none"), ("auto", "auto"), ("oblique-only", "oblique-only")],
    )
}
pub(super) fn synthesis_switch(p: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(p, &[("none", false), ("auto", true)])
}
pub(super) fn synthesis_shorthand(p: &mut ValueParser<'_>) -> Option<Vec<D>> {
    let mut flags = [false; 4];
    if !p.keyword("none") {
        while let Some(k) = p.ident() {
            let i = ["weight", "style", "small-caps", "position"]
                .iter()
                .position(|&s| s == k)?;
            if std::mem::replace(&mut flags[i], true) {
                return None;
            }
        }
        if !flags.contains(&true) {
            return None;
        }
    }
    let [weight, style, caps, position] = flags;
    Some(vec![
        D::FontSynthesisWeight(weight),
        D::FontSynthesisStyle(if style { "auto" } else { "none" }),
        D::FontSynthesisSmallCaps(caps),
        D::FontSynthesisPosition(position),
    ])
}

pub(super) fn language_override(p: &mut ValueParser<'_>) -> Option<Option<Arc<str>>> {
    if p.keyword("normal") {
        return Some(None);
    }
    let Token::String(s) = p.next_token()? else {
        return None;
    };
    Some(Some(Arc::from(s.as_str())))
}

pub(super) fn kerning(p: &mut ValueParser<'_>) -> Option<&'static str> {
    keyword_of(p, &[("none", "none"), ("normal", "normal"), ("auto", "auto")])
}
pub(super) fn emoji_variant(p: &mut ValueParser<'_>) -> Option<&'static str> {
    keyword_of(
        p,
        &[
            ("normal", "normal"),
            ("emoji", "emoji"),
            ("text", "text"),
            ("unicode", "unicode"),
        ],
    )
}
pub(super) fn position_variant(p: &mut ValueParser<'_>) -> Option<&'static str> {
    keyword_of(p, &[("normal", "normal"), ("sub", "sub"), ("super", "super")])
}

const LIGATURES: &[&[&str]] = &[
    &["common-ligatures", "no-common-ligatures"],
    &["discretionary-ligatures", "no-discretionary-ligatures"],
    &["historical-ligatures", "no-historical-ligatures"],
    &["contextual", "no-contextual"],
];
const EAST_ASIAN: &[&[&str]] = &[
    &["jis78", "jis83", "jis90", "jis04", "simplified", "traditional"],
    &["full-width", "proportional-width"],
    &["ruby"],
];
const ALTERNATES: &[&str] = &[
    "stylistic",
    "styleset",
    "character-variant",
    "swash",
    "ornaments",
    "annotation",
];

fn words(p: &mut ValueParser<'_>, groups: &'static [&[&str]]) -> Option<VariantWords> {
    if p.keyword("normal") {
        return Some(Default::default());
    }
    let mut values = vec![None; groups.len()];
    while let Some(k) = p.ident() {
        let i = groups.iter().position(|g| g.contains(&k.as_str()))?;
        if values[i].is_some() {
            return None;
        }
        values[i] = groups[i].iter().copied().find(|&w| w == k);
    }
    values
        .iter()
        .any(Option::is_some)
        .then(|| values.into_iter().flatten().collect())
}
pub(super) fn ligatures(p: &mut ValueParser<'_>) -> Option<VariantWords> {
    if p.keyword("none") {
        return Some(Arc::from(["none"]));
    }
    words(p, LIGATURES)
}
pub(super) fn east_asian(p: &mut ValueParser<'_>) -> Option<VariantWords> {
    words(p, EAST_ASIAN)
}
pub(super) fn alternates(p: &mut ValueParser<'_>) -> Option<Alternates> {
    if p.keyword("normal") {
        return Some(Default::default());
    }
    let mut values = Vec::new();
    while !p.is_exhausted() {
        let mut names = Vec::new();
        let kind = if p.keyword("historical-forms") {
            "historical-forms"
        } else {
            let ComponentValue::Function { name, args } = p.next_value()? else {
                return None;
            };
            let kind = ALTERNATES.iter().copied().find(|k| k.eq_ignore_ascii_case(name))?;
            let mut args = ValueParser::new(args);
            loop {
                let Token::Ident(name) = args.next_token()? else {
                    return None;
                };
                if names.len() >= 256
                    || name.len() > 256
                    || CssWideKeyword::from_ident(name).is_some()
                    || name.eq_ignore_ascii_case("default")
                {
                    return None;
                }
                names.push(name.clone());
                if !comma(&mut args) {
                    break;
                }
            }
            if !args.is_exhausted() || names.len() > 1 && !matches!(kind, "styleset" | "character-variant") {
                return None;
            }
            kind
        };
        if values.iter().any(|(k, _)| *k == kind) {
            return None;
        }
        values.push((kind, names));
    }
    (!values.is_empty()).then(|| values.into())
}

// Partition the unordered shorthand so longhands check their own exclusive groups.
pub(super) fn variant_shorthand(p: &mut ValueParser<'_>) -> Option<Vec<D>> {
    let mut groups: [Vec<ComponentValue>; 7] = Default::default();
    if p.keyword("none") {
        groups[2].push(ComponentValue::Token(Token::Ident("none".into())));
    } else if !p.keyword("normal") {
        if p.is_exhausted() {
            return None;
        }
        while let Some(value) = p.next_value() {
            let i = match value {
                ComponentValue::Function { .. } => 4,
                ComponentValue::Token(Token::Ident(k)) => {
                    let k = k.to_ascii_lowercase();
                    let k = k.as_str();
                    if matches!(k, "normal" | "none") {
                        return None;
                    }
                    if FontVariantCaps::WORDS.iter().any(|(w, _)| *w == k) {
                        0
                    } else if LIGATURES.iter().any(|g| g.contains(&k)) {
                        2
                    } else if EAST_ASIAN.iter().any(|g| g.contains(&k)) {
                        3
                    } else if k == "historical-forms" {
                        4
                    } else if matches!(k, "emoji" | "text" | "unicode") {
                        6
                    } else if matches!(k, "sub" | "super") {
                        5
                    } else {
                        1
                    }
                }
                _ => return None,
            };
            if groups[i].len() >= 7 {
                return None;
            }
            groups[i].push(value.clone());
        }
    }
    let ids = ShorthandId::FontVariant.longhands();
    groups
        .iter()
        .zip(ids)
        .map(|(g, &id)| {
            if g.is_empty() {
                return Some(D::CssWide(id, CssWideKeyword::Initial));
            }
            let mut p = ValueParser::new(g);
            let d = id.parse_specified(&mut p)?;
            p.is_exhausted().then_some(d)
        })
        .collect()
}

impl ComputedValues {
    /// Map common OpenType language systems to the BCP 47 tags the shaper accepts.
    pub fn shaping_language(&self) -> Option<&str> {
        let Some(tag) = self.font_language_override.as_deref() else {
            return self.language.as_deref();
        };
        match tag.trim_end() {
            "TRK" => Some("tr"),
            "DEU" => Some("de"),
            "SRB" => Some("sr"),
            "ENG" => Some("en"),
            "FRA" => Some("fr"),
            "NLD" => Some("nl"),
            "RUS" => Some("ru"),
            "ARA" => Some("ar"),
            "JAN" => Some("ja"),
            "ZHS" => Some("zh-Hans"),
            "ZHT" => Some("zh-Hant"),
            _ => self.language.as_deref(),
        }
    }

    /// CSS Fonts 4 section 7.2. Explicit settings win, including explicit zeroes.
    pub fn open_type_features(&self) -> BTreeMap<[u8; 4], u32> {
        let mut values = BTreeMap::new();
        if self.writing_mode != WritingMode::HorizontalTb && self.text_orientation == TextOrientation::Upright {
            values.insert(*b"vert", 1);
        }
        if self.writing_mode != WritingMode::HorizontalTb && self.font_feature_settings.contains_key(b"vkrn") {
            values.insert(*b"kern", 0);
        }
        let mut set = |tag: &[u8; 4], v| {
            values.insert(*tag, v);
        };
        if self.font_kerning != "auto" {
            let enabled = u32::from(self.font_kerning == "normal");
            if self.writing_mode == WritingMode::HorizontalTb {
                set(b"kern", enabled);
            } else {
                set(b"kern", 0);
                set(b"vkrn", enabled);
            }
        }
        for &k in self.font_variant_ligatures.iter() {
            let v = u32::from(!k.starts_with("no-"));
            match k.trim_start_matches("no-") {
                "none" => {
                    for tag in [b"liga", b"clig", b"calt", b"dlig", b"hlig"] {
                        set(tag, 0);
                    }
                }
                "common-ligatures" => {
                    set(b"liga", v);
                    set(b"clig", v);
                }
                "discretionary-ligatures" => set(b"dlig", v),
                "historical-ligatures" => set(b"hlig", v),
                "contextual" => set(b"calt", v),
                _ => {}
            }
        }
        // Effective spacing between letters turns every optional ligature off (css-text-3
        // §8.2), also one that `font-variant-ligatures` or the font face asks for: such
        // properties come after both and before `font-feature-settings` (css-fonts-4 §7.2).
        // Required shaping (rlig) is never disabled.
        if self.letter_spacing != 0.
            || self.text_justify == "inter-character"
                && (matches!(self.text_align, TextAlign::Justify | TextAlign::JustifyAll)
                    || self.text_align_last == Some(TextAlign::Justify))
        {
            for tag in [b"liga", b"clig", b"dlig", b"hlig"] {
                set(tag, 0);
            }
        }
        for &k in self.font_variant_east_asian.iter() {
            set(
                match k {
                    "jis78" => b"jp78",
                    "jis83" => b"jp83",
                    "jis90" => b"jp90",
                    "jis04" => b"jp04",
                    "simplified" => b"smpl",
                    "traditional" => b"trad",
                    "full-width" => b"fwid",
                    "proportional-width" => b"pwid",
                    "ruby" => b"ruby",
                    _ => continue,
                },
                1,
            );
        }
        let n = self.font_variant_numeric;
        if let Some(figure) = n.figure {
            set(
                match figure {
                    NumericFigure::LiningNums => b"lnum",
                    NumericFigure::OldstyleNums => b"onum",
                },
                1,
            );
        }
        if let Some(spacing) = n.spacing {
            set(
                match spacing {
                    NumericSpacing::ProportionalNums => b"pnum",
                    NumericSpacing::TabularNums => b"tnum",
                },
                1,
            );
        }
        if let Some(fraction) = n.fraction {
            set(
                match fraction {
                    NumericFraction::DiagonalFractions => b"frac",
                    NumericFraction::StackedFractions => b"afrc",
                },
                1,
            );
        }
        if n.ordinal {
            set(b"ordn", 1);
        }
        if n.slashed_zero {
            set(b"zero", 1);
        }
        use FontVariantCaps::*;
        match self.font_variant_caps {
            Normal => {}
            SmallCaps => set(b"smcp", 1),
            AllSmallCaps => {
                set(b"smcp", 1);
                set(b"c2sc", 1);
            }
            PetiteCaps => set(b"pcap", 1),
            AllPetiteCaps => {
                set(b"pcap", 1);
                set(b"c2pc", 1);
            }
            Unicase => set(b"unic", 1),
            TitlingCaps => set(b"titl", 1),
        }
        match self.font_variant_position {
            "sub" => set(b"subs", 1),
            "super" => set(b"sups", 1),
            _ => {}
        }
        for (kind, _) in self.font_variant_alternates.iter() {
            if *kind == "historical-forms" {
                set(b"hist", 1);
            }
        }
        values.extend(self.font_feature_settings.iter().map(|(&k, &v)| (k, v)));
        values
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FontPalette {
    Name(Arc<str>),
    Mix(Arc<PaletteMix>),
}

impl Default for FontPalette {
    fn default() -> Self {
        Self::Name(Arc::from("normal"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteMix {
    pub left: FontPalette,
    pub right: FontPalette,
    pub weights: [f32; 2],
}

pub(super) fn parse_font_palette(p: &mut ValueParser<'_>) -> Option<FontPalette> {
    fn weight(p: &mut ValueParser<'_>) -> Option<f32> {
        p.attempt(|p| match p.next_token()? {
            Token::Percentage(n) if (0. ..=100.).contains(n) => Some(*n as f32),
            _ => None,
        })
    }
    fn parse(p: &mut ValueParser<'_>, budget: &mut usize, depth: usize) -> Option<FontPalette> {
        if let Some(name) = p.attempt(palette_name) {
            return Some(FontPalette::Name(name));
        }
        if depth == 8 || *budget == 0 {
            return None;
        }
        *budget -= 1;
        let ComponentValue::Function { name, args } = p.next_value()? else {
            return None;
        };
        let mut q = ValueParser::new(args);
        if !name.eq_ignore_ascii_case("palette-mix") || !q.keyword("in") || !q.keyword("srgb") || !comma(&mut q) {
            return None;
        }
        let left = parse(&mut q, budget, depth + 1)?;
        let a = weight(&mut q);
        comma(&mut q).then_some(())?;
        let right = parse(&mut q, budget, depth + 1)?;
        let b = weight(&mut q);
        let a = a.unwrap_or(100. - b.unwrap_or(50.));
        let b = b.unwrap_or(100. - a);
        (q.is_exhausted() && a + b > 0.).then(|| {
            FontPalette::Mix(Arc::new(PaletteMix {
                left,
                right,
                weights: [a, b],
            }))
        })
    }
    parse(p, &mut 32, 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteBase {
    Index(u32),
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteValues {
    pub base: PaletteBase,
    pub colors: BTreeMap<u16, Rgba>,
}

fn palette_index(p: &mut ValueParser<'_>) -> Option<u32> {
    if let Some(index) = p.attempt(integer) {
        return u32::try_from(index).ok();
    }
    // Outside an element, em and rem refer to the initial font size.
    fn lengths(v: &mut ComponentValue) {
        match v {
            ComponentValue::Token(Token::Dimension { value, unit, .. })
                if unit.eq_ignore_ascii_case("em") || unit.eq_ignore_ascii_case("rem") =>
            {
                *value *= f64::from(MEDIUM_FONT_SIZE);
                *unit = "px".into();
            }
            ComponentValue::Function { args, .. } | ComponentValue::Block { contents: args, .. } => {
                args.iter_mut().for_each(lengths)
            }
            _ => {}
        }
    }
    let mut value = p.next_value()?.clone();
    lengths(&mut value);
    let n = ValueParser::new(&[value]).number_math()?;
    Some((n + 0.5).floor() as u32)
}

fn palette_colors(p: &mut ValueParser<'_>) -> Option<BTreeMap<u16, Rgba>> {
    let mut colors = BTreeMap::new();
    loop {
        let index = palette_index(p)?;
        let Color::Rgba(color) = p.color()? else { return None };
        // CPAL indices are 16-bit. Ignore out-of-range entries independently.
        if let Ok(index) = u16::try_from(index) {
            colors.insert(index, color);
        }
        if p.is_exhausted() {
            return Some(colors);
        }
        if colors.len() >= 4096 || !comma(p) {
            return None;
        }
    }
}

// Keep aliases distinct by family, feature type and case-sensitive custom identifier.
// The same alias may mean different things in different families.
type AliasKey = (String, String, String);
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontRules {
    palettes: BTreeMap<(Arc<str>, String), Arc<PaletteValues>>,
    aliases: BTreeMap<AliasKey, Arc<[u32]>>,
    pub descriptors: Vec<(FontFaceRule, FeatureSettings, FontVariationSettings)>,
}

impl FontRules {
    // CSS Fonts 4, @font-palette-values: a dashed identifier is case
    // sensitive. Resolve it separately for each actual family in a run.
    pub fn palette(&self, name: &Arc<str>, family: &str) -> Option<&PaletteValues> {
        self.palettes
            .get(&(name.clone(), family.to_ascii_lowercase()))
            .map(AsRef::as_ref)
    }

    pub(crate) fn collect_palette(
        &mut self,
        prelude: &[ComponentValue],
        block: &[ComponentValue],
        remaining: &mut usize,
    ) -> Option<()> {
        let mut p = ValueParser::new(prelude);
        let name = palette_name(&mut p).filter(|s| s.starts_with("--") && p.is_exhausted())?;
        let mut families = None;
        let mut base = PaletteBase::Index(0);
        let mut colors = BTreeMap::new();
        for d in crate::syntax::declarations(block).into_iter().filter(|d| !d.important) {
            let mut p = ValueParser::new(&d.value);
            match d.name.to_ascii_lowercase().as_str() {
                "font-family" => {
                    if let Some(names) = parse_font_family(&mut p).filter(|names| {
                        p.is_exhausted()
                            && names
                                .iter()
                                .all(|f| matches!(f, FontFamily::Named(n) if n.len() <= 256))
                    }) {
                        families = Some(names);
                    }
                }
                "base-palette" => {
                    let value = if p.keyword("light") {
                        Some(PaletteBase::Light)
                    } else if p.keyword("dark") {
                        Some(PaletteBase::Dark)
                    } else {
                        palette_index(&mut p).map(PaletteBase::Index)
                    };
                    if let Some(value) = value.filter(|_| p.is_exhausted()) {
                        base = value;
                    }
                }
                "override-colors" => {
                    if let Some(values) = palette_colors(&mut p) {
                        colors = values;
                    }
                }
                _ => {}
            }
        }
        let palette = Arc::new(PaletteValues { base, colors });
        for family in families?.into_iter().take(64.min(*remaining)) {
            if let FontFamily::Named(family) = family {
                self.palettes
                    .insert((name.clone(), family.to_ascii_lowercase()), palette.clone());
                *remaining -= 1;
            }
        }
        Some(())
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        for (key, palette) in &other.palettes {
            if self.palettes.len() < 4096 || self.palettes.contains_key(key) {
                self.palettes.insert(key.clone(), palette.clone());
            }
        }
        self.aliases.extend(
            other
                .aliases
                .iter()
                .take(4096 - self.aliases.len())
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        self.descriptors
            .extend(other.descriptors.iter().take(256 - self.descriptors.len()).cloned());
    }

    pub(crate) fn add_descriptors(&mut self, face: &FontFaceRule, decls: &[crate::syntax::Declaration]) {
        let mut features = FeatureSettings::default();
        let mut axes = FontVariationSettings::default();
        for d in decls {
            let mut p = ValueParser::new(&d.value);
            if d.name.eq_ignore_ascii_case("font-feature-settings") {
                if let Some(v) = feature_settings(&mut p).filter(|_| p.is_exhausted()) {
                    features = v;
                }
            } else if d.name.eq_ignore_ascii_case("font-variation-settings")
                && let Some(v) = parse_font_variation_settings(&mut p).filter(|_| p.is_exhausted())
            {
                axes = v;
            }
        }
        if !features.is_empty() || !axes.is_empty() || face.explicit_weight || face.oblique_range.is_some() {
            // The source list is only for loading. Do not retain another copy
            // of potentially large inline font URLs in every style map.
            let selector = FontFaceRule {
                ascent_override: face.ascent_override,
                descent_override: face.descent_override,
                line_gap_override: face.line_gap_override,
                size_adjust: face.size_adjust,
                family: face.family.clone(),
                weight: face.weight,
                explicit_weight: face.explicit_weight,
                oblique_range: face.oblique_range,
                stretch: face.stretch,
                style: face.style,
                unicode_range: face.unicode_range.clone(),
                sources: Vec::new(),
            };
            self.descriptors.push((selector, features, axes));
        }
    }

    pub(crate) fn collect_aliases(
        &mut self,
        prelude: &[ComponentValue],
        block: &[ComponentValue],
        remaining: &mut usize,
    ) {
        use crate::syntax::{Rule, rules};
        let mut p = ValueParser::new(prelude);
        let Some(families) = parse_font_family(&mut p).filter(|_| p.is_exhausted()) else {
            return;
        };
        let families: Vec<_> = families
            .into_iter()
            .filter_map(|f| match f {
                FontFamily::Named(n) if n.len() <= 256 => Some(n.to_ascii_lowercase()),
                _ => None,
            })
            .take(64)
            .collect();
        for sub in rules(block, false) {
            let Rule::At(sub) = sub else { continue };
            let kind = sub.name.to_ascii_lowercase();
            if !ALTERNATES.contains(&kind.as_str()) || !sub.prelude.iter().all(ComponentValue::is_whitespace) {
                continue;
            }
            let Some(body) = sub.block else { continue };
            for d in crate::syntax::declarations(&body) {
                if d.name.len() > 256 || d.important {
                    continue;
                }
                let mut p = ValueParser::new(&d.value);
                let mut nums = Vec::new();
                let max = match kind.as_str() {
                    "styleset" => 99,
                    "character-variant" => 2,
                    _ => 1,
                };
                while nums.len() < max && !p.is_exhausted() {
                    let Some(v) = p.attempt(integer).and_then(|n| u32::try_from(n).ok()) else {
                        nums.clear();
                        break;
                    };
                    nums.push(v);
                }
                if nums.is_empty() || !p.is_exhausted() {
                    continue;
                }
                let nums: Arc<[u32]> = nums.into();
                for f in &families {
                    if *remaining == 0 {
                        return;
                    }
                    *remaining -= 1;
                    self.aliases
                        .insert((f.clone(), kind.clone(), d.name.clone()), nums.clone());
                }
            }
        }
    }

    pub fn named_features(&self, family: &str, alternates: &Alternates) -> BTreeMap<[u8; 4], u32> {
        let mut out = BTreeMap::new();
        if self.aliases.is_empty() || family.len() > 256 {
            return out;
        }
        let family = family.to_ascii_lowercase();
        for (kind, names) in alternates.iter() {
            for name in names {
                let Some(nums) = self.aliases.get(&(family.clone(), kind.to_string(), name.clone())) else {
                    continue;
                };
                let v = nums[0];
                let numbered =
                    |prefix: &[u8; 2], n: u32| [prefix[0], prefix[1], b'0' + (n / 10) as u8, b'0' + (n % 10) as u8];
                match *kind {
                    "styleset" => {
                        for &n in nums.iter().filter(|&&n| (1..=99).contains(&n)) {
                            out.insert(numbered(b"ss", n), 1);
                        }
                    }
                    "character-variant" if (1..=99).contains(&v) => {
                        out.insert(numbered(b"cv", v), nums.get(1).copied().unwrap_or(1));
                    }
                    "stylistic" => {
                        out.insert(*b"salt", v);
                    }
                    "swash" => {
                        out.insert(*b"swsh", v);
                        out.insert(*b"cswh", v);
                    }
                    "ornaments" => {
                        out.insert(*b"ornm", v);
                    }
                    "annotation" => {
                        out.insert(*b"nalt", v);
                    }
                    _ => {}
                }
            }
        }
        out
    }
}
