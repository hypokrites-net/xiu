//! Value types shared by the properties, specified and computed, and their parsers.

use crate::properties::LonghandId;
use crate::syntax::{ComponentValue, Token};

/// The largest length the engine computes, in CSS px: 2^25 - 1, about where Blink's lengths
/// saturate (its 26.6 fixed-point `LayoutUnit`). Lengths, font sizes and resolved
/// percentages are clamped to it, so that sums of them stay finite: two nested
/// `padding: 2e38px` boxes made an infinite document, whose display list no reader took.
pub const MAX_LENGTH: f32 = 33_554_431.0;

/// The largest computed `font-size`, in CSS px: a glyph costs its size squared to rasterize,
/// and the display list refuses larger text (`lhtml_display_list::MAX_TEXT_SIZE`).
pub const MAX_FONT_SIZE: f32 = 10_000.0;

/// A length clamped to `-MAX_LENGTH..=MAX_LENGTH`, NaN taken as 0.
pub fn clamp_length(px: f32) -> f32 {
    if px.is_nan() {
        0.0
    } else {
        px.clamp(-MAX_LENGTH, MAX_LENGTH)
    }
}

/// A length's unit (CSS Values 4: absolute, font-relative, viewport-relative).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LengthUnit {
    Px,
    Cm,
    Mm,
    Q,
    In,
    Pt,
    Pc,
    Em,
    Rem,
    Ex,
    Cap,
    Rcap,
    Rlh,
    Ch,
    Rex,
    Rch,
    Ic,
    Ric,
    Lh,
    Vw,
    Vh,
    Vmin,
    Vmax,
}

impl LengthUnit {
    pub fn from_name(unit: &str) -> Option<LengthUnit> {
        let unit = unit.to_ascii_lowercase();
        Some(match unit.as_str() {
            "px" => LengthUnit::Px,
            "cm" => LengthUnit::Cm,
            "mm" => LengthUnit::Mm,
            "q" => LengthUnit::Q,
            "in" => LengthUnit::In,
            "pt" => LengthUnit::Pt,
            "pc" => LengthUnit::Pc,
            "em" => LengthUnit::Em,
            "rem" => LengthUnit::Rem,
            "ex" => LengthUnit::Ex,
            "cap" => LengthUnit::Cap,
            "rcap" => LengthUnit::Rcap,
            "rlh" => LengthUnit::Rlh,
            "ch" => LengthUnit::Ch,
            "rex" => LengthUnit::Rex,
            "rch" => LengthUnit::Rch,
            "ic" => LengthUnit::Ic,
            "ric" => LengthUnit::Ric,
            "lh" => LengthUnit::Lh,
            "vw" => LengthUnit::Vw,
            "vh" => LengthUnit::Vh,
            "vmin" => LengthUnit::Vmin,
            "vmax" => LengthUnit::Vmax,
            _ => return None,
        })
    }
}

/// Font-relative unit scales, in ems of the selected face. Missing x-height and zero advance use 0.5em.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FontUnitMetrics {
    pub x_height: Option<f32>,
    pub cap_height: Option<f32>,
    pub zero_advance: Option<f32>,
    /// A line's height under `line-height: normal`.
    pub normal_line_height: Option<f32>,
}

/// What `1lh` is (CSS Values 4 §6.1.1): the `line-height` of an element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineUnit {
    Px(f32),
    /// `normal` at this `font-size`: the height the selected face gives it.
    Normal(f32),
}

impl LineUnit {
    /// The line height in px. `metrics` of the element's face are looked up only for `normal`;
    /// a face without them counts 1.2em.
    pub fn to_px(self, metrics: impl FnOnce() -> FontUnitMetrics) -> f32 {
        match self {
            LineUnit::Px(px) => px,
            LineUnit::Normal(size) => clamp_length(size * metrics().normal_line_height.unwrap_or(1.2)),
        }
    }
}

/// The root element's computed font and line height. Face lookup stays lazy, even for rem.
#[derive(Clone, Copy)]
pub struct RootFont<'a> {
    pub size: f32,
    pub line_height: LineUnit,
    pub metrics: &'a dyn Fn() -> FontUnitMetrics,
}

impl RootFont<'_> {
    /// For contexts without a font provider.
    pub fn fallback(size: f32) -> Self {
        Self {
            size,
            line_height: LineUnit::Normal(size),
            metrics: &FontUnitMetrics::default,
        }
    }
}

/// What resolving a length needs: the font sizes, face metrics and viewport.
#[derive(Clone, Copy)]
pub struct LengthContext<'a> {
    /// Looked up only when a declaration uses a face-dependent unit.
    pub font_metrics: &'a dyn Fn() -> FontUnitMetrics,
    /// The element's computed `font-size` (its parent's, when `font-size` itself is resolved).
    pub font_size: f32,
    /// None on the root itself, where the local units already supply the root values.
    pub root_font: Option<RootFont<'a>>,
    /// The element's `line-height` (its parent's, when `line-height` itself is resolved).
    pub line_height: LineUnit,
    pub viewport_width: f32,
    pub viewport_height: f32,
}

/// A specified length: a number and its unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Length {
    pub value: f32,
    pub unit: LengthUnit,
}

impl Length {
    pub fn px(value: f32) -> Length {
        Length {
            value,
            unit: LengthUnit::Px,
        }
    }

    /// The length in CSS pixels, clamped to [`MAX_LENGTH`].
    pub fn to_px(self, cx: &LengthContext<'_>) -> f32 {
        let v = self.value;
        // CSS Values 4 §6.1.1: root-relative units equal their local counterparts
        // on the root. During the root's own font-size computation these are initial values.
        let root = cx.root_font.unwrap_or(RootFont {
            size: cx.font_size,
            line_height: cx.line_height,
            metrics: cx.font_metrics,
        });
        clamp_length(match self.unit {
            LengthUnit::Px => v,
            LengthUnit::Cm => v * 96.0 / 2.54,
            LengthUnit::Mm => v * 96.0 / 25.4,
            LengthUnit::Q => v * 96.0 / 101.6,
            LengthUnit::In => v * 96.0,
            LengthUnit::Pt => v * 96.0 / 72.0,
            LengthUnit::Pc => v * 16.0,
            LengthUnit::Em => v * cx.font_size,
            LengthUnit::Rem => v * root.size,
            LengthUnit::Ex => v * cx.font_size * (cx.font_metrics)().x_height.unwrap_or(0.5),
            LengthUnit::Ch => v * cx.font_size * (cx.font_metrics)().zero_advance.unwrap_or(0.5),
            LengthUnit::Cap => v * cx.font_size * (cx.font_metrics)().cap_height.unwrap_or(0.8),
            LengthUnit::Rcap => v * root.size * (root.metrics)().cap_height.unwrap_or(0.8),
            LengthUnit::Rex => v * root.size * (root.metrics)().x_height.unwrap_or(0.5),
            LengthUnit::Rch => v * root.size * (root.metrics)().zero_advance.unwrap_or(0.5),
            LengthUnit::Rlh => v * root.line_height.to_px(root.metrics),
            LengthUnit::Ic => v * cx.font_size,
            LengthUnit::Ric => v * root.size,
            LengthUnit::Lh => v * cx.line_height.to_px(cx.font_metrics),
            LengthUnit::Vw => v * cx.viewport_width / 100.0,
            LengthUnit::Vh => v * cx.viewport_height / 100.0,
            LengthUnit::Vmin => v * cx.viewport_width.min(cx.viewport_height) / 100.0,
            LengthUnit::Vmax => v * cx.viewport_width.max(cx.viewport_height) / 100.0,
        })
    }
}

/// Terms a flat `calc()` sum of lengths keeps.
pub const MAX_SUM_TERMS: usize = 4;

/// Leaves a `min()`/`max()`/`clamp()` tree keeps.
const MAX_MATH_LEAVES: usize = 8;
const MAX_MATH_OPS: usize = 8;
const MAX_MATH_CHILDREN: usize = 24;
const MATH_OP_BIT: u8 = 0x80;

/// A specified `calc()` sum: lengths of each unit, plus a percentage as a fraction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixedSum {
    lengths: [Length; MAX_SUM_TERMS],
    count: u8,
    percent: f32,
    has_percent: bool,
}

impl MixedSum {
    fn zero() -> MixedSum {
        MixedSum {
            lengths: [Length::px(0.0); MAX_SUM_TERMS],
            count: 0,
            percent: 0.0,
            has_percent: false,
        }
    }

    fn from_length(length: Length) -> MixedSum {
        let mut sum = MixedSum::zero();
        sum.add_length(length);
        sum
    }

    fn from_percent(percent: f32) -> MixedSum {
        MixedSum {
            lengths: [Length::px(0.0); MAX_SUM_TERMS],
            count: 0,
            percent,
            has_percent: true,
        }
    }

    fn add_length(&mut self, length: Length) -> bool {
        for existing in &mut self.lengths[..usize::from(self.count)] {
            if existing.unit == length.unit {
                existing.value += length.value;
                return existing.value.is_finite();
            }
        }
        if usize::from(self.count) >= MAX_SUM_TERMS {
            return false;
        }
        self.lengths[usize::from(self.count)] = length;
        self.count += 1;
        length.value.is_finite()
    }

    fn add(&mut self, other: MixedSum) -> bool {
        for &length in &other.lengths[..usize::from(other.count)] {
            if !self.add_length(length) {
                return false;
            }
        }
        self.percent += other.percent;
        self.has_percent |= other.has_percent;
        self.percent.is_finite()
    }

    fn scale(&mut self, scalar: f64) -> bool {
        if !scalar.is_finite() {
            return false;
        }
        for length in &mut self.lengths[..usize::from(self.count)] {
            length.value = (f64::from(length.value) * scalar) as f32;
            if !length.value.is_finite() {
                return false;
            }
        }
        self.percent = (f64::from(self.percent) * scalar) as f32;
        self.percent.is_finite()
    }

    fn pair(self, cx: &LengthContext<'_>) -> (f32, f32) {
        let px = self.lengths[..usize::from(self.count)]
            .iter()
            .map(|length| length.to_px(cx))
            .sum();
        (clamp_length(px), self.percent)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MathOp {
    kind: u8,
    start: u8,
    count: u8,
}

/// Nested `min()`/`max()` of mixed length-percentage sums (`clamp()` is `max(min, min(val, max))`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct MathExpr {
    leaves: [MixedSum; MAX_MATH_LEAVES],
    leaf_count: u8,
    ops: [MathOp; MAX_MATH_OPS],
    op_count: u8,
    children: [u8; MAX_MATH_CHILDREN],
    child_count: u8,
    root: u8,
}

impl MathExpr {
    fn from_sum(sum: MixedSum) -> MathExpr {
        let mut expr = MathExpr {
            leaves: [MixedSum::zero(); MAX_MATH_LEAVES],
            leaf_count: 1,
            ops: [MathOp {
                kind: 0,
                start: 0,
                count: 0,
            }; MAX_MATH_OPS],
            op_count: 0,
            children: [0; MAX_MATH_CHILDREN],
            child_count: 0,
            root: 0,
        };
        expr.leaves[0] = sum;
        expr
    }

    fn as_sum(self) -> Option<MixedSum> {
        (self.op_count == 0 && self.leaf_count == 1).then_some(self.leaves[0])
    }

    fn scale(&mut self, scalar: f64) -> bool {
        if scalar < 0.0 {
            for op in &mut self.ops[..usize::from(self.op_count)] {
                op.kind = match op.kind {
                    1 => 2,
                    2 => 1,
                    _ => return false,
                };
            }
        }
        self.leaves[..usize::from(self.leaf_count)]
            .iter_mut()
            .all(|leaf| leaf.scale(scalar))
    }

    fn add_sum(&mut self, sum: MixedSum) -> bool {
        self.leaves[..usize::from(self.leaf_count)]
            .iter_mut()
            .all(|leaf| leaf.add(sum))
    }

    fn append(&mut self, other: MathExpr) -> Option<(u8, u8, u8)> {
        let leaf_base = self.leaf_count;
        let op_base = self.op_count;
        let child_base = self.child_count;
        if usize::from(leaf_base) + usize::from(other.leaf_count) > MAX_MATH_LEAVES
            || usize::from(op_base) + usize::from(other.op_count) > MAX_MATH_OPS
            || usize::from(child_base) + usize::from(other.child_count) > MAX_MATH_CHILDREN
        {
            return None;
        }
        for i in 0..usize::from(other.leaf_count) {
            self.leaves[usize::from(leaf_base) + i] = other.leaves[i];
        }
        self.leaf_count += other.leaf_count;
        for i in 0..usize::from(other.child_count) {
            let child = other.children[i];
            self.children[usize::from(child_base) + i] = if child & MATH_OP_BIT == 0 {
                child + leaf_base
            } else {
                ((child & !MATH_OP_BIT) + op_base) | MATH_OP_BIT
            };
        }
        self.child_count += other.child_count;
        for i in 0..usize::from(other.op_count) {
            let mut op = other.ops[i];
            op.start += child_base;
            self.ops[usize::from(op_base) + i] = op;
        }
        self.op_count += other.op_count;
        let root = if other.root & MATH_OP_BIT == 0 {
            other.root + leaf_base
        } else {
            ((other.root & !MATH_OP_BIT) + op_base) | MATH_OP_BIT
        };
        Some((root, leaf_base, op_base))
    }

    fn combine(kind: u8, parts: &[MathExpr]) -> Option<MathExpr> {
        if parts.is_empty() {
            return None;
        }
        if parts.len() == 1 {
            return Some(parts[0]);
        }
        let mut expr = MathExpr {
            leaves: [MixedSum::zero(); MAX_MATH_LEAVES],
            leaf_count: 0,
            ops: [MathOp {
                kind: 0,
                start: 0,
                count: 0,
            }; MAX_MATH_OPS],
            op_count: 0,
            children: [0; MAX_MATH_CHILDREN],
            child_count: 0,
            root: 0,
        };
        let mut roots = [0u8; MAX_MATH_LEAVES];
        for (i, part) in parts.iter().enumerate() {
            let (root, _, _) = expr.append(*part)?;
            roots[i] = root;
        }
        let start = expr.child_count;
        for root in roots.iter().take(parts.len()) {
            if usize::from(expr.child_count) >= MAX_MATH_CHILDREN {
                return None;
            }
            expr.children[usize::from(expr.child_count)] = *root;
            expr.child_count += 1;
        }
        if usize::from(expr.op_count) >= MAX_MATH_OPS {
            return None;
        }
        expr.ops[usize::from(expr.op_count)] = MathOp {
            kind,
            start,
            count: parts.len() as u8,
        };
        expr.root = expr.op_count | MATH_OP_BIT;
        expr.op_count += 1;
        Some(expr)
    }
}

/// A `<length>`, or a flat `calc()` sum of lengths such as `calc(1em + 10px)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LengthSum {
    terms: [Length; MAX_SUM_TERMS],
    count: u8,
    calc: bool,
}

impl From<Length> for LengthSum {
    fn from(length: Length) -> Self {
        let mut terms = [Length::px(0.0); MAX_SUM_TERMS];
        terms[0] = length;
        LengthSum {
            terms,
            count: 1,
            calc: false,
        }
    }
}

impl LengthSum {
    /// The sum in CSS pixels, clamped to [`MAX_LENGTH`].
    pub fn to_px(self, cx: &LengthContext<'_>) -> f32 {
        clamp_length(self.terms[..usize::from(self.count)].iter().map(|t| t.to_px(cx)).sum())
    }

    /// A plain negative length (a `calc()` is clamped at computed-value time instead).
    pub fn is_negative_literal(self) -> bool {
        !self.calc && self.terms[0].value < 0.0
    }
}

/// A specified `<length-percentage>`; a percentage is kept as a fraction (50% is 0.5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LengthPercentage {
    Length(Length),
    Percentage(f32),
    LengthPair(Length, Length, bool),
    /// Math that needs more than one length or percentage term. The flag clamps at zero.
    Sum(LengthPercentageMath, bool),
    /// A two-term sum. Range restrictions apply to the sum, not its terms.
    Calc {
        length: Length,
        percent: f32,
        non_negative: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LengthPercentageMath {
    Lengths(LengthSum),
    PercentageComparison(PercentageComparison),
    Mixed(MixedSum),
    Pair {
        is_min: bool,
        a: MixedSum,
        b: MixedSum,
    },
    Triple {
        outer_max: bool,
        a: MixedSum,
        b: MixedSum,
        c: MixedSum,
    },
}

/// A comparison of percentages can be reduced to one coefficient for each sign of the basis.
/// Mixed `min()`/`max()`/`clamp()` keep up to three `(px, percent)` terms until used-value time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PercentageComparison {
    positive_basis: f32,
    negative_basis: f32,
    mixed_px: [f32; 3],
    mixed_percent: [f32; 3],
    mixed_count: u8,
    mixed_kind: u8,
}

/// What a mixed [`PercentageComparison`] does with its terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MixedKind {
    Min,
    Max,
    /// The larger of the first and of the smaller of the others.
    Clamp,
    /// The smaller of the first and of the larger of the others.
    MinOfMax,
}

impl PercentageComparison {
    fn percent_only(positive_basis: f32, negative_basis: f32) -> PercentageComparison {
        PercentageComparison {
            positive_basis,
            negative_basis,
            mixed_px: [0.; 3],
            mixed_percent: [0.; 3],
            mixed_count: 0,
            mixed_kind: 0,
        }
    }

    fn mixed(kind: u8, terms: &[(f32, f32)]) -> PercentageComparison {
        let mut comparison = PercentageComparison::percent_only(0., 0.);
        comparison.mixed_kind = kind;
        comparison.mixed_count = terms.len() as u8;
        for (i, &(px, percent)) in terms.iter().enumerate() {
            comparison.mixed_px[i] = px;
            comparison.mixed_percent[i] = percent;
        }
        comparison
    }

    /// The percentages of a positive and of a negative basis, as fractions.
    pub(crate) fn coefficients(self) -> (f32, f32) {
        (self.positive_basis, self.negative_basis)
    }

    /// The function and its terms, as pixels and a fraction of the basis, where lengths are compared too.
    pub(crate) fn mixed_terms(&self) -> Option<(MixedKind, Vec<(f32, f32)>)> {
        let kind = match self.mixed_kind {
            _ if self.mixed_count == 0 => return None,
            1 => MixedKind::Min,
            2 => MixedKind::Max,
            3 => MixedKind::Clamp,
            _ => MixedKind::MinOfMax,
        };
        let term = |i| (self.mixed_px[i], self.mixed_percent[i]);
        Some((kind, (0..usize::from(self.mixed_count)).map(term).collect()))
    }

    /// With every length in it multiplied by a positive factor.
    pub fn scaled(mut self, factor: f32) -> PercentageComparison {
        for px in &mut self.mixed_px {
            *px = clamp_length(*px * factor);
        }
        self
    }

    fn resolve(self, basis: f32) -> f32 {
        if self.mixed_count == 0 {
            return basis
                * if basis < 0. {
                    self.negative_basis
                } else {
                    self.positive_basis
                };
        }
        let v = |i: usize| self.mixed_px[i] + basis * self.mixed_percent[i];
        match self.mixed_kind {
            1 => v(0).min(v(1)),
            2 => v(0).max(v(1)),
            3 => v(0).max(v(1).min(v(2))),
            _ => v(0).min(v(1).max(v(2))),
        }
    }
}

impl LengthPercentage {
    pub fn zero() -> LengthPercentage {
        LengthPercentage::Length(Length::px(0.0))
    }

    pub fn compute(&self, cx: &LengthContext<'_>) -> ComputedLength {
        match *self {
            LengthPercentage::Length(l) => ComputedLength::Px(l.to_px(cx)),
            LengthPercentage::Percentage(p) => ComputedLength::Percent(p),
            LengthPercentage::LengthPair(a, b, non_negative) => {
                let px = clamp_length(a.to_px(cx) + b.to_px(cx));
                ComputedLength::Px(if non_negative { px.max(0.) } else { px })
            }
            LengthPercentage::Sum(LengthPercentageMath::Lengths(sum), non_negative) => {
                let px = sum.to_px(cx);
                ComputedLength::Px(if non_negative { px.max(0.) } else { px })
            }
            LengthPercentage::Sum(LengthPercentageMath::PercentageComparison(comparison), non_negative) => {
                ComputedLength::PercentageComparison(comparison, non_negative)
            }
            LengthPercentage::Sum(LengthPercentageMath::Mixed(sum), non_negative) => {
                affine_computed(sum, cx, non_negative)
            }
            LengthPercentage::Sum(LengthPercentageMath::Pair { is_min, a, b }, non_negative) => {
                compute_mixed_pair(is_min, a, b, cx, non_negative)
            }
            LengthPercentage::Sum(LengthPercentageMath::Triple { outer_max, a, b, c }, non_negative) => {
                compute_mixed_triple(outer_max, a, b, c, cx, non_negative)
            }
            LengthPercentage::Calc {
                length,
                percent,
                non_negative,
            } => ComputedLength::Calc {
                px: length.to_px(cx),
                percent,
                non_negative,
            },
        }
    }
}

/// Intrinsic keywords supported on horizontal widths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntrinsicWidth {
    MinContent,
    MaxContent,
    FitContent,
}

/// A specified length, percentage, auto or intrinsic width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LengthPercentageOrAuto {
    Auto,
    Intrinsic(IntrinsicWidth),
    LengthPercentage(LengthPercentage),
    /// `fit-content(<length-percentage>)`, for `flex-basis`.
    FitContent(LengthPercentage),
    /// `stretch(<length-percentage>)`, for `flex-basis`.
    Stretch(LengthPercentage),
}

impl LengthPercentageOrAuto {
    pub fn compute(&self, cx: &LengthContext<'_>) -> ComputedLengthOrAuto {
        match self {
            LengthPercentageOrAuto::Auto => ComputedLengthOrAuto::Auto,
            LengthPercentageOrAuto::Intrinsic(kind) => ComputedLengthOrAuto::Intrinsic(*kind),
            LengthPercentageOrAuto::LengthPercentage(lp) => ComputedLengthOrAuto::Length(lp.compute(cx)),
            LengthPercentageOrAuto::FitContent(lp) => ComputedLengthOrAuto::FitContent(lp.compute(cx)),
            LengthPercentageOrAuto::Stretch(lp) => ComputedLengthOrAuto::Stretch(lp.compute(cx)),
        }
    }
}

/// A specified `<length-percentage> | none` (the `max-*` properties).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LengthPercentageOrNone {
    None,
    Intrinsic(IntrinsicWidth),
    LengthPercentage(LengthPercentage),
}

/// A computed `<length-percentage>`. The absolute term is in CSS pixels.
/// The percentage term stays relative until its basis is known.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ComputedLength {
    Px(f32),
    Percent(f32),
    Calc { px: f32, percent: f32, non_negative: bool },
    PercentageComparison(PercentageComparison, bool),
}

impl ComputedLength {
    pub const ZERO: ComputedLength = ComputedLength::Px(0.0);

    /// The used value against a basis (a containing block's width, say), clamped to
    /// [`MAX_LENGTH`]; a percentage of an unknown basis is 0.
    pub fn resolve(self, basis: Option<f32>) -> f32 {
        clamp_length(match self {
            ComputedLength::Px(px) => px,
            ComputedLength::Percent(p) => basis.map_or(0.0, |b| b * p),
            ComputedLength::Calc {
                px,
                percent,
                non_negative,
            } => {
                let value = px + basis.map_or(0., |b| b * percent);
                if non_negative { value.max(0.) } else { value }
            }
            ComputedLength::PercentageComparison(comparison, non_negative) => {
                let value = comparison.resolve(basis.unwrap_or(0.));
                if non_negative { value.max(0.) } else { value }
            }
        })
    }
}

impl ComputedLength {
    /// `100%` less the lengths, for a basis that is not negative: an edge that is given from
    /// the start, as an inset from the end. `None` when more than one of them is math that
    /// compares lengths with percentages, or one that takes three comparisons.
    pub(crate) fn from_end(lengths: &[ComputedLength]) -> Option<ComputedLength> {
        let positive = |&(px, percent): &(f32, f32)| px >= 0. && percent >= 0.;
        let mut rest = (0., 1.);
        let mut compared: Option<(MixedKind, Vec<(f32, f32)>)> = None;
        for length in lengths {
            let (kind, terms) = match *length {
                ComputedLength::Px(px) => (None, vec![(px, 0.)]),
                ComputedLength::Percent(percent) => (None, vec![(0., percent)]),
                ComputedLength::Calc {
                    px,
                    percent,
                    non_negative,
                } => {
                    let term = (px, percent);
                    if non_negative && !positive(&term) {
                        (Some(MixedKind::Max), vec![term, (0., 0.)])
                    } else {
                        (None, vec![term])
                    }
                }
                ComputedLength::PercentageComparison(comparison, non_negative) => match comparison.mixed_terms() {
                    None => {
                        let percent = comparison.positive_basis;
                        (None, vec![(0., if non_negative { percent.max(0.) } else { percent })])
                    }
                    Some((kind, mut terms)) => {
                        let least = |i: usize| positive(&terms[i]);
                        let at_least_zero = match kind {
                            MixedKind::Min => least(0) && least(1),
                            MixedKind::Max => least(0) || least(1),
                            MixedKind::Clamp => least(0) || (least(1) && least(2)),
                            MixedKind::MinOfMax => least(0) && (least(1) || least(2)),
                        };
                        if !non_negative || at_least_zero {
                            (Some(kind), terms)
                        } else if kind == MixedKind::Min {
                            terms.insert(0, (0., 0.));
                            (Some(MixedKind::Clamp), terms)
                        } else {
                            return None;
                        }
                    }
                },
            };
            match kind {
                None => rest = (rest.0 - terms[0].0, rest.1 - terms[0].1),
                Some(_) if compared.is_some() => return None,
                Some(kind) => compared = Some((kind, terms)),
            }
        }
        let Some((kind, mut terms)) = compared else {
            return Some(match rest {
                (0., percent) => ComputedLength::Percent(percent),
                (px, percent) => ComputedLength::Calc {
                    px,
                    percent,
                    non_negative: false,
                },
            });
        };
        for (px, percent) in &mut terms {
            (*px, *percent) = (rest.0 - *px, rest.1 - *percent);
        }
        // the larger a length, the smaller what is left
        let kind = match kind {
            MixedKind::Min => 2,
            MixedKind::Max => 1,
            MixedKind::Clamp => 4,
            MixedKind::MinOfMax => 3,
        };
        Some(ComputedLength::PercentageComparison(
            PercentageComparison::mixed(kind, &terms),
            false,
        ))
    }
}

/// A computed `<length-percentage> | auto`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ComputedLengthOrAuto {
    Auto,
    /// An automatic minimum size with a floor in CSS pixels.
    AutoMin(f32),
    Intrinsic(IntrinsicWidth),
    Length(ComputedLength),
    /// The content's size within this much room for the margin box.
    FitContent(ComputedLength),
    /// The size with which the margin box fills this much room.
    Stretch(ComputedLength),
}

impl ComputedLengthOrAuto {
    pub fn is_auto(self) -> bool {
        matches!(self, ComputedLengthOrAuto::Auto)
    }

    /// The used value against a basis, or `None` for `auto`.
    pub fn resolve(self, basis: Option<f32>) -> Option<f32> {
        match self {
            ComputedLengthOrAuto::Auto
            | ComputedLengthOrAuto::Intrinsic(_)
            | ComputedLengthOrAuto::FitContent(_)
            | ComputedLengthOrAuto::Stretch(_) => None,
            ComputedLengthOrAuto::AutoMin(px) => Some(px),
            ComputedLengthOrAuto::Length(l) => Some(l.resolve(basis)),
        }
    }
}

/// A computed `<length-percentage> | none`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ComputedLengthOrNone {
    None,
    Intrinsic(IntrinsicWidth),
    Length(ComputedLength),
}

/// An sRGB colour with straight (not premultiplied) alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba::new(0, 0, 0, 0);
    pub const BLACK: Rgba = Rgba::new(0, 0, 0, 255);
    pub const WHITE: Rgba = Rgba::new(255, 255, 255, 255);

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }

    pub const fn from_rgb_u32(rgb: u32) -> Rgba {
        Rgba::new((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
    }
}

/// A colour that does not depend on `color-scheme`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BaseColor {
    Rgba(Rgba),
    CurrentColor,
    CurrentMix(CurrentMix),
}

impl From<BaseColor> for Color {
    fn from(color: BaseColor) -> Color {
        match color {
            BaseColor::Rgba(rgba) => Color::Rgba(rgba),
            BaseColor::CurrentColor => Color::CurrentColor,
            BaseColor::CurrentMix(mix) => Color::CurrentMix(mix),
        }
    }
}

/// `light-dark(<color>, <color>)` (css-color-5 §6.1), flattened to its light and dark branches.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LightDark {
    pub light: BaseColor,
    pub dark: BaseColor,
}

/// A colour as declared and computed: an RGBA value or `currentcolor`, which is resolved
/// against the element's `color` where it is used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Color {
    Rgba(Rgba),
    CurrentColor,
    /// `color-mix()` with `currentcolor` in it, which is no colour before that is known.
    CurrentMix(CurrentMix),
    /// `light-dark()` before the element's used `color-scheme` is known.
    LightDark(LightDark),
}

impl Color {
    /// Pick the light or dark branch for `scheme`, resolving any `light-dark()`.
    pub fn for_scheme(self, scheme: crate::media::ColorScheme) -> Color {
        match self {
            Color::LightDark(ld) => match scheme {
                crate::media::ColorScheme::Light => ld.light.into(),
                crate::media::ColorScheme::Dark => ld.dark.into(),
            },
            other => other,
        }
    }

    fn to_base(self, scheme: crate::media::ColorScheme) -> BaseColor {
        match self.for_scheme(scheme) {
            Color::Rgba(rgba) => BaseColor::Rgba(rgba),
            Color::CurrentColor => BaseColor::CurrentColor,
            Color::CurrentMix(mix) => BaseColor::CurrentMix(mix),
            Color::LightDark(_) => unreachable!(),
        }
    }

    /// The colour, with `currentcolor` taken from `current`.
    pub fn resolve(self, current: Rgba) -> Rgba {
        match self {
            Color::Rgba(rgba) => rgba,
            Color::CurrentColor => current,
            Color::CurrentMix(mix) => {
                let [own, other] = mix.shares.map(|share| f32::from(share) / 10_000.);
                Space::Oklab.weighted(Hue::Shorter, (current, own), (mix.other, other))
            }
            Color::LightDark(ld) => Color::from(ld.light).resolve(current),
        }
    }
}

/// `currentcolor` and another colour, mixed in Oklab (css-color-5 §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CurrentMix {
    other: Rgba,
    /// The percentages of `currentcolor` and of the other one, in hundredths.
    shares: [u16; 2],
}

/// The `<system-color>`s of buttons (css-color-4 §6.2) in the UA style sheet's light widgets,
/// also by the names that are deprecated (appendix A).
fn button_color(name: &str) -> Option<Rgba> {
    let rgb = match name.to_ascii_lowercase().as_str() {
        "buttontext" => 0x000000,
        "buttonface" | "buttonhighlight" | "buttonshadow" | "threedface" => 0xefefef,
        "buttonborder" | "activeborder" | "inactiveborder" | "threeddarkshadow" | "threedhighlight"
        | "threedlightshadow" | "threedshadow" | "windowframe" => 0x767676,
        _ => return None,
    };
    Some(Rgba::from_rgb_u32(rgb))
}

/// `color-mix()` of two colours (css-color-5 §2), in Oklab when no space is named. One with
/// `currentcolor` keeps it for later, which holds only an Oklab mix and one with `transparent`,
/// the same in every space.
fn color_mix(args: &[ComponentValue]) -> Option<Color> {
    let mut p = ValueParser::new(args);
    let named = p.attempt(|p| interpolation(p).filter(|_| matches!(p.next_token(), Some(Token::Comma))));
    let (space, hue) = named.unwrap_or((Space::Oklab, Hue::Shorter));
    let percentage = |p: &mut ValueParser<'_>| {
        p.attempt(|p| match p.next_token()? {
            Token::Percentage(n) if (0. ..=100.).contains(n) => Some(*n as f32 / 100.),
            _ => None,
        })
    };
    let part = |p: &mut ValueParser<'_>| {
        let before = percentage(p);
        let color = p.color()?;
        Some((color, before.or_else(|| percentage(p))))
    };
    let (a, share_a) = part(&mut p)?;
    if !matches!(p.next_token()?, Token::Comma) {
        return None;
    }
    let (b, share_b) = part(&mut p)?;
    let share_a = share_a.unwrap_or(1. - share_b.unwrap_or(0.5));
    let share_b = share_b.unwrap_or(1. - share_a);
    if !p.is_exhausted() || share_a + share_b == 0. {
        return None;
    }
    let mix_pair = |a: Color, b: Color| -> Option<Color> {
        let (other, own_share, other_share) = match (a, b) {
            (Color::Rgba(a), Color::Rgba(b)) => {
                return Some(Color::Rgba(space.weighted(hue, (a, share_a), (b, share_b))));
            }
            (Color::CurrentColor, Color::Rgba(other)) => (other, share_a, share_b),
            (Color::Rgba(other), Color::CurrentColor) => (other, share_b, share_a),
            (Color::CurrentColor, Color::CurrentColor) => (Rgba::TRANSPARENT, share_a + share_b, 0.),
            _ => return None,
        };
        let hundredths = |share: f32| (share * 10_000.).round() as u16;
        (other.a == 0 || space == Space::Oklab).then_some(Color::CurrentMix(CurrentMix {
            other,
            shares: [hundredths(own_share), hundredths(other_share)],
        }))
    };
    if matches!(a, Color::LightDark(_)) || matches!(b, Color::LightDark(_)) {
        use crate::media::ColorScheme;
        let light = mix_pair(a.for_scheme(ColorScheme::Light), b.for_scheme(ColorScheme::Light))?;
        let dark = mix_pair(a.for_scheme(ColorScheme::Dark), b.for_scheme(ColorScheme::Dark))?;
        return Some(Color::LightDark(LightDark {
            light: light.to_base(ColorScheme::Light),
            dark: dark.to_base(ColorScheme::Dark),
        }));
    }
    mix_pair(a, b)
}

/// `light-dark(<color>, <color>)` (css-color-5 §6.1).
fn light_dark(args: &[ComponentValue]) -> Option<Color> {
    use crate::media::ColorScheme;
    let mut p = ValueParser::new(args);
    let light = p.color()?;
    if !matches!(p.next_token()?, Token::Comma) {
        return None;
    }
    let dark = p.color()?;
    p.is_exhausted().then(|| {
        Color::LightDark(LightDark {
            light: light.to_base(ColorScheme::Light),
            dark: dark.to_base(ColorScheme::Dark),
        })
    })
}

/// CSS Color 4's named colours, sorted by name.
const NAMED_COLORS: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

/// A named colour (ASCII case-insensitive), `transparent` included.
pub fn named_color(name: &str) -> Option<Rgba> {
    let name = name.to_ascii_lowercase();
    if name == "transparent" {
        return Some(Rgba::TRANSPARENT);
    }
    NAMED_COLORS
        .binary_search_by(|(n, _)| (*n).cmp(name.as_str()))
        .ok()
        .map(|i| Rgba::from_rgb_u32(NAMED_COLORS[i].1))
}

/// A hex colour's digits (3, 4, 6 or 8 of them, without the `#`).
pub fn hex_color(digits: &str) -> Option<Rgba> {
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let n = |s: &str| u8::from_str_radix(s, 16).ok();
    let d = |i: usize| n(&digits[i..=i].repeat(2));
    match digits.len() {
        3 => Some(Rgba::new(d(0)?, d(1)?, d(2)?, 255)),
        4 => Some(Rgba::new(d(0)?, d(1)?, d(2)?, d(3)?)),
        6 => Some(Rgba::new(n(&digits[0..2])?, n(&digits[2..4])?, n(&digits[4..6])?, 255)),
        8 => Some(Rgba::new(
            n(&digits[0..2])?,
            n(&digits[2..4])?,
            n(&digits[4..6])?,
            n(&digits[6..8])?,
        )),
        _ => None,
    }
}

/// A cursor over a declaration's value that skips whitespace.
#[derive(Clone, Debug)]
pub struct ValueParser<'a> {
    values: &'a [ComponentValue],
    pos: usize,
    /// Whether a unitless number is a length in px here: the quirks-mode "unitless length"
    /// quirk, for the properties the Quirks Mode standard lists.
    pub unitless_lengths: bool,
    parts: Option<Vec<Part>>,
}

/// Where a shorthand has the value of one of its longhands. A list has a part for each layer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Part {
    pub id: LonghandId,
    pub said: Said,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Said {
    /// The component values of the shorthand from here to there.
    Here(std::ops::Range<usize>),
    /// Component values put together from several places.
    Made(Vec<ComponentValue>),
    /// Not at all, in this layer of a list.
    Omitted,
}

impl<'a> ValueParser<'a> {
    pub fn new(values: &'a [ComponentValue]) -> ValueParser<'a> {
        ValueParser {
            values,
            pos: 0,
            unitless_lengths: false,
            parts: None,
        }
    }

    /// Has the shorthand parsers note where they read each longhand's value.
    pub(crate) fn note_parts(&mut self) {
        self.parts = Some(Vec::new());
    }

    pub(crate) fn take_parts(&mut self) -> Vec<Part> {
        self.parts.take().unwrap_or_default()
    }

    /// Notes what a longhand's value was read from.
    pub(crate) fn note(&mut self, id: LonghandId, said: Said) {
        if let Some(parts) = &mut self.parts {
            parts.push(Part { id, said });
        }
    }

    /// As [`attempt`](Self::attempt), noting what was read as the value of a longhand.
    pub(crate) fn part<T>(
        &mut self,
        id: LonghandId,
        parse: impl FnOnce(&mut ValueParser<'a>) -> Option<T>,
    ) -> Option<T> {
        let (value, range) = self.with_range(parse)?;
        self.note(id, Said::Here(range));
        Some(value)
    }

    /// As [`attempt`](Self::attempt), with where it read.
    pub(crate) fn with_range<T>(
        &mut self,
        parse: impl FnOnce(&mut ValueParser<'a>) -> Option<T>,
    ) -> Option<(T, std::ops::Range<usize>)> {
        self.skip_whitespace();
        let start = self.pos;
        let result = self.attempt(parse)?;
        Some((result, start..self.pos))
    }

    fn skip_whitespace(&mut self) {
        while self.values.get(self.pos).is_some_and(ComponentValue::is_whitespace) {
            self.pos += 1;
        }
    }

    /// The next component value that is not whitespace, consumed.
    pub fn next_value(&mut self) -> Option<&'a ComponentValue> {
        self.skip_whitespace();
        let value = self.values.get(self.pos)?;
        self.pos += 1;
        Some(value)
    }

    /// The next token, consumed (`None` at the end or at a function or block).
    pub fn next_token(&mut self) -> Option<&'a Token> {
        let start = self.pos;
        match self.next_value() {
            Some(ComponentValue::Token(token)) => Some(token),
            _ => {
                self.pos = start;
                None
            }
        }
    }

    /// Whether everything but whitespace has been consumed.
    pub fn is_exhausted(&mut self) -> bool {
        self.skip_whitespace();
        self.pos >= self.values.len()
    }

    /// Runs `parse`, putting the cursor back if it fails.
    pub fn attempt<T>(&mut self, parse: impl FnOnce(&mut ValueParser<'a>) -> Option<T>) -> Option<T> {
        let start = self.pos;
        let result = parse(self);
        if result.is_none() {
            self.pos = start;
        }
        result
    }

    /// As [`attempt`](Self::attempt), with the component values it consumed.
    pub(crate) fn with_values<T>(
        &mut self,
        parse: impl FnOnce(&mut ValueParser<'a>) -> Option<T>,
    ) -> Option<(T, &'a [ComponentValue])> {
        let (result, range) = self.with_range(parse)?;
        Some((result, &self.values[range]))
    }

    /// An identifier, consumed, in ASCII lowercase.
    pub fn ident(&mut self) -> Option<String> {
        self.attempt(|p| match p.next_token()? {
            Token::Ident(name) => Some(name.to_ascii_lowercase()),
            _ => None,
        })
    }

    /// The identifier `keyword` (ASCII case-insensitive), consumed.
    pub fn keyword(&mut self, keyword: &str) -> bool {
        self.attempt(|p| match p.next_token()? {
            Token::Ident(name) if name.eq_ignore_ascii_case(keyword) => Some(()),
            _ => None,
        })
        .is_some()
    }

    /// A `<number>`, consumed.
    pub fn number(&mut self) -> Option<f32> {
        self.attempt(|p| match p.next_token()? {
            Token::Number { value, .. } => Some(*value as f32),
            _ => None,
        })
    }

    /// A `<length>`: a dimension with a length unit, `0`, or in quirks mode for the listed
    /// properties any unitless number.
    pub fn length(&mut self) -> Option<Length> {
        let unitless = self.unitless_lengths;
        self.attempt(|p| match p.next_token()? {
            Token::Dimension { value, unit, .. } => LengthUnit::from_name(unit).map(|unit| Length {
                value: *value as f32,
                unit,
            }),
            Token::Number { value, .. } if *value == 0.0 || unitless => Some(Length::px(*value as f32)),
            _ => None,
        })
    }

    /// A `<length>` or a `calc()` adding and subtracting lengths (`calc(1em + 10px)`).
    pub fn length_sum(&mut self) -> Option<LengthSum> {
        if let Some(length) = self.length() {
            return Some(length.into());
        }
        self.attempt(|p| match p.next_value()? {
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("calc") => length_calc(args),
            _ => None,
        })
    }

    /// A `calc()` of numbers, of percentages (as fractions) or of angles (in degrees).
    pub(crate) fn calc(&mut self) -> Option<(f64, CalcUnit)> {
        self.attempt(|p| match p.next_value()? {
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("calc") => calc_group(args, 0, false),
            _ => None,
        })
    }

    /// An arithmetic value in a non-negative numeric property.
    pub(crate) fn non_negative_number_calc(&mut self) -> Option<f32> {
        // `max` resolves NaN to zero. Clamp infinities to the supported range.
        let value = self.number_math()?;
        Some(value.max(0.).min(f64::from(f32::MAX)) as f32)
    }

    /// A `calc()` that divides one length by another, `calc(100vw / 1920px)`, which is a number
    /// (css-values-4 §10.2.1).
    pub(crate) fn length_ratio(&mut self) -> Option<(LengthSum, LengthSum)> {
        self.attempt(|p| match p.next_value()? {
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("calc") => {
                let is = |v: &ComponentValue, c: char| v.token() == Some(&Token::Delim(c));
                // a sum binds less than the division
                if args.iter().any(|v| is(v, '+') || is(v, '-')) {
                    return None;
                }
                let at = args.iter().rposition(|v| is(v, '/'))?;
                let (over, under) = (&args[..at], &args[at + 1..]);
                // what follows the divisor would multiply the quotient
                let one = under.iter().filter(|v| !v.is_whitespace()).count() == 1;
                one.then_some((length_calc(over)?, length_calc(under)?))
            }
            _ => None,
        })
    }

    /// `calc()` or another math function of numbers alone, which may give NaN or an infinity.
    pub(crate) fn number_math(&mut self) -> Option<f64> {
        self.attempt(|p| match p.next_value()? {
            ComponentValue::Function { name, args } => number_function(name, args, 0),
            _ => None,
        })
    }

    /// A `<length-percentage>`.
    pub fn length_percentage(&mut self) -> Option<LengthPercentage> {
        self.parse_length_percentage(false)
    }

    /// A `<length-percentage>` that may not be negative.
    pub fn non_negative_length_percentage(&mut self) -> Option<LengthPercentage> {
        self.parse_length_percentage(true)
    }

    fn parse_length_percentage(&mut self, non_negative: bool) -> Option<LengthPercentage> {
        self.attempt(|p| {
            if let Some(length) = p.length() {
                return (!non_negative || length.value >= 0.).then_some(LengthPercentage::Length(length));
            }
            match p.next_value()? {
                ComponentValue::Token(Token::Percentage(value)) if !non_negative || *value >= 0. => {
                    Some(LengthPercentage::Percentage(*value as f32 / 100.))
                }
                ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("min") => {
                    percentage_comparison(args, f32::min, f32::max, non_negative)
                        .or_else(|| length_math(name, args, non_negative, 0))
                }
                ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("max") => {
                    percentage_comparison(args, f32::max, f32::min, non_negative)
                        .or_else(|| length_math(name, args, non_negative, 0))
                }
                ComponentValue::Function { name, args }
                    if ["calc", "clamp"].iter().any(|known| name.eq_ignore_ascii_case(known)) =>
                {
                    length_math(name, args, non_negative, 0)
                }
                _ => None,
            }
        })
    }

    /// A `<color>`: a name, a hex colour, `rgb()`/`rgba()`, `hsl()`/`hsla()`, `transparent`
    /// or `currentcolor`.
    pub fn color(&mut self) -> Option<Color> {
        self.attempt(|p| match p.next_value()? {
            ComponentValue::Token(Token::Ident(name)) => {
                if name.eq_ignore_ascii_case("currentcolor") {
                    Some(Color::CurrentColor)
                } else {
                    named_color(name).or_else(|| button_color(name)).map(Color::Rgba)
                }
            }
            ComponentValue::Token(Token::Hash { value, .. }) => hex_color(value).map(Color::Rgba),
            v @ ComponentValue::Function { name, .. }
                if matches!(
                    name.to_ascii_lowercase().as_str(),
                    "color" | "oklch" | "oklab" | "lab" | "lch" | "hwb"
                ) =>
            {
                gradient_color(&mut ValueParser::new(std::slice::from_ref(v)), &mut false, &mut None)
            }
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("color-mix") => color_mix(args),
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("light-dark") => light_dark(args),
            ComponentValue::Function { name, args } => color_function(name, args).map(Color::Rgba),
            _ => None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalcUnit {
    Number,
    Length(LengthUnit),
    Percentage,
    /// In degrees.
    Angle,
    /// In dots per CSS pixel.
    Resolution,
    /// In milliseconds.
    Time,
}

/// Milliseconds in one of a time `unit`.
pub(crate) fn time_unit(unit: &str) -> Option<f64> {
    if unit.eq_ignore_ascii_case("s") {
        Some(1000.)
    } else {
        unit.eq_ignore_ascii_case("ms").then_some(1.)
    }
}

fn resolution_unit(unit: &str) -> Option<f64> {
    Some(match unit.to_ascii_lowercase().as_str() {
        "x" | "dppx" => 1.,
        "dpi" => 1. / 96.,
        "dpcm" => 2.54 / 96.,
        _ => return None,
    })
}

pub(crate) fn image_resolution(value: &ComponentValue) -> Option<f32> {
    let density = match value {
        ComponentValue::Token(Token::Dimension { value, unit, .. }) if *value >= 0. => *value * resolution_unit(unit)?,
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("calc") => {
            let (density, CalcUnit::Resolution) = calc_group(args, 0, false)? else {
                return None;
            };
            density.max(0.)
        }
        _ => return None,
    } as f32;
    density.is_finite().then_some(density)
}

fn percentage_comparison(
    args: &[ComponentValue],
    positive: fn(f32, f32) -> f32,
    negative: fn(f32, f32) -> f32,
    non_negative: bool,
) -> Option<LengthPercentage> {
    let mut operands = args.split(|v| matches!(v, ComponentValue::Token(Token::Comma)));
    let percentage = |operand| {
        let mut p = ValueParser::new(operand);
        let value = match p.next_value()? {
            ComponentValue::Token(Token::Percentage(value)) => *value / 100.,
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("calc") => {
                let (value, CalcUnit::Percentage) = calc_group(args, 0, false)? else {
                    return None;
                };
                value
            }
            _ => return None,
        } as f32;
        (value.is_finite() && p.is_exhausted()).then_some(value)
    };
    let first = percentage(operands.next()?)?;
    let (mut positive_basis, mut negative_basis) = (first, first);
    // Once the basis is negative the ordering of all percentages reverses.
    for operand in operands {
        let value = percentage(operand)?;
        positive_basis = positive(positive_basis, value);
        negative_basis = negative(negative_basis, value);
    }
    Some(LengthPercentage::Sum(
        LengthPercentageMath::PercentageComparison(PercentageComparison::percent_only(positive_basis, negative_basis)),
        non_negative,
    ))
}

/// Degrees in one of an angle `unit`.
pub(crate) fn angle_unit(unit: &str) -> Option<f64> {
    Some(match unit.to_ascii_lowercase().as_str() {
        "deg" => 1.,
        "grad" => 0.9,
        "turn" => 360.,
        "rad" => 1f64.to_degrees(),
        _ => return None,
    })
}

/// Whether a function is a calculation (css-values-4 §10).
pub(crate) fn is_math(name: &str) -> bool {
    ["calc", "min", "max", "clamp", "round", "mod", "rem", "abs", "sign"]
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known))
}

/// The value of a math function whose arguments are numbers (css-values-4 §10.1 to §10.6).
pub(crate) fn number_function(name: &str, args: &[ComponentValue], depth: usize) -> Option<f64> {
    if !is_math(name) {
        return None;
    }
    let name = name.to_ascii_lowercase();
    let mut parts = args
        .split(|value| value.token() == Some(&Token::Comma))
        .collect::<Vec<_>>();
    let mut strategy = "nearest".to_owned();
    if name == "round" {
        let mut first = ValueParser::new(parts[0]);
        if let Some(Token::Ident(word)) = first.next_token()
            && ["nearest", "up", "down", "to-zero"].contains(&word.to_ascii_lowercase().as_str())
        {
            first.is_exhausted().then_some(())?;
            strategy = word.to_ascii_lowercase();
            parts.remove(0);
        }
    }
    let values = parts
        .into_iter()
        .map(|part| match calc_group(part, depth, true)? {
            (value, CalcUnit::Number) => Some(value),
            (value, _) if name == "sign" => Some(value),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    // A comparison with NaN is NaN, which `f64::min` and `f64::max` leave out.
    let pick = |a: f64, b: f64, take_b: bool| if a.is_nan() || (!b.is_nan() && !take_b) { a } else { b };
    let min = |a: f64, b: f64| pick(a, b, b.total_cmp(&a).is_lt());
    let max = |a: f64, b: f64| pick(a, b, b.total_cmp(&a).is_gt());
    Some(match (name.as_str(), values.as_slice()) {
        ("calc", &[value]) => value,
        ("min", values) => values.iter().copied().reduce(min)?,
        ("max", values) => values.iter().copied().reduce(max)?,
        ("clamp", &[low, value, high]) => max(low, min(value, high)),
        ("abs", &[value]) => value.abs(),
        ("sign", &[value]) if value == 0. || value.is_nan() => value,
        ("sign", &[value]) => value.signum(),
        ("rem", &[a, b]) => a % b,
        ("mod", &[a, b]) => {
            let left = a % b;
            if b.is_infinite() && a.is_sign_negative() != b.is_sign_negative() {
                f64::NAN
            } else if left == 0. {
                left.copysign(b)
            } else if (left < 0.) != (b < 0.) {
                left + b
            } else {
                left
            }
        }
        ("round", &[value]) => rounded_to(value, 1., &strategy),
        ("round", &[value, step]) => rounded_to(value, step, &strategy),
        _ => return None,
    })
}

fn rounded_to(value: f64, step: f64, strategy: &str) -> f64 {
    if step.is_infinite() && value.is_finite() {
        return match strategy {
            "up" if value > 0. => f64::INFINITY,
            "down" if value < 0. => f64::NEG_INFINITY,
            _ => 0f64.copysign(value),
        };
    }
    let steps = value / step.abs();
    let steps = match strategy {
        "up" => steps.ceil(),
        "down" => steps.floor(),
        "to-zero" => steps.trunc(),
        _ if steps.fract() == -0.5 => steps.ceil(),
        _ => steps.round(),
    };
    steps * step.abs()
}

/// A sum of products of one unit: what `calc()` or a parenthesis holds.
fn calc_group(contents: &[ComponentValue], depth: usize, constants: bool) -> Option<(f64, CalcUnit)> {
    let mut group = ValueParser::new(contents);
    let (mut sum, unit) = calc_product(&mut group, 1., depth, constants)?;
    while !contents[group.pos..].iter().all(ComponentValue::is_whitespace) {
        let sign = calc_sign(&mut group)?;
        let (term, term_unit) = calc_product(&mut group, sign, depth, constants)?;
        if term_unit != unit {
            return None;
        }
        sum += term;
    }
    Some((sum, unit))
}

fn calc_product(input: &mut ValueParser<'_>, sign: f64, depth: usize, constants: bool) -> Option<(f64, CalcUnit)> {
    let mut value = sign;
    let mut unit = CalcUnit::Number;
    let mut divide = false;
    loop {
        let part = input.next_value()?;
        let (factor, factor_unit) = match part {
            ComponentValue::Token(Token::Number { value, .. }) => (*value, CalcUnit::Number),
            ComponentValue::Token(Token::Ident(name)) if constants => (
                match name.to_ascii_lowercase().as_str() {
                    "infinity" => f64::INFINITY,
                    "-infinity" => f64::NEG_INFINITY,
                    "nan" => f64::NAN,
                    "pi" => std::f64::consts::PI,
                    "e" => std::f64::consts::E,
                    _ => return None,
                },
                CalcUnit::Number,
            ),
            ComponentValue::Token(Token::Dimension { value, unit, .. }) => match LengthUnit::from_name(unit) {
                Some(unit) => (*value, CalcUnit::Length(unit)),
                None => match (angle_unit(unit), time_unit(unit)) {
                    (Some(scale), _) => (*value * scale, CalcUnit::Angle),
                    (_, Some(scale)) => (*value * scale, CalcUnit::Time),
                    _ => (*value * resolution_unit(unit)?, CalcUnit::Resolution),
                },
            },
            ComponentValue::Token(Token::Percentage(value)) => (*value / 100., CalcUnit::Percentage),
            ComponentValue::Block {
                kind: crate::syntax::BlockKind::Paren,
                contents,
            } if depth < 16 => calc_group(contents, depth + 1, constants)?,
            ComponentValue::Function { name, args } if constants && depth < 16 => {
                (number_function(name, args, depth + 1)?, CalcUnit::Number)
            }
            _ => return None,
        };
        // CSS Values 4 §10.9.1: literal zero is positive, calculated zero can have either sign.
        let factor = if factor == 0. && part.token().is_some() {
            0.
        } else {
            factor
        };
        if factor_unit != CalcUnit::Number {
            if divide || unit != CalcUnit::Number {
                return None;
            }
            unit = factor_unit;
        }
        if !constants && (!factor.is_finite() || (divide && factor == 0.)) {
            return None;
        }
        value = if divide { value / factor } else { value * factor };
        // Leave any whitespace before + or - for the sum parser.
        let Some(op) = input.attempt(|p| match p.next_token()? {
            Token::Delim(op @ ('*' | '/')) => Some(*op),
            _ => None,
        }) else {
            break;
        };
        divide = op == '/';
    }
    (constants || value.is_finite()).then_some((value, unit))
}

/// A binary + or - requires whitespace on both sides.
fn calc_sign(input: &mut ValueParser<'_>) -> Option<f64> {
    if !input.values.get(input.pos)?.is_whitespace() {
        return None;
    }
    let sign = match input.next_token()? {
        Token::Delim('+') => 1.,
        Token::Delim('-') => -1.,
        _ => return None,
    };
    input.values.get(input.pos)?.is_whitespace().then_some(sign)
}

enum CalcAtom {
    Number(f64),
    Expr(Box<MathExpr>),
}

fn affine_computed(sum: MixedSum, cx: &LengthContext<'_>, non_negative: bool) -> ComputedLength {
    let (px, percent) = sum.pair(cx);
    if sum.has_percent {
        // also 0%, which needs a basis like any other
        ComputedLength::Calc {
            px,
            percent,
            non_negative,
        }
    } else {
        ComputedLength::Px(if non_negative { px.max(0.) } else { px })
    }
}

fn compute_mixed_pair(
    is_min: bool,
    a: MixedSum,
    b: MixedSum,
    cx: &LengthContext<'_>,
    non_negative: bool,
) -> ComputedLength {
    let terms = [a.pair(cx), b.pair(cx)];
    let percent = a.has_percent || b.has_percent;
    compute_mixed_terms(if is_min { 1 } else { 2 }, &terms, percent, non_negative)
}

fn compute_mixed_triple(
    outer_max: bool,
    a: MixedSum,
    b: MixedSum,
    c: MixedSum,
    cx: &LengthContext<'_>,
    non_negative: bool,
) -> ComputedLength {
    let terms = [a.pair(cx), b.pair(cx), c.pair(cx)];
    let percent = a.has_percent || b.has_percent || c.has_percent;
    compute_mixed_terms(if outer_max { 3 } else { 4 }, &terms, percent, non_negative)
}

fn compute_mixed_terms(kind: u8, terms: &[(f32, f32)], percent: bool, non_negative: bool) -> ComputedLength {
    if !percent {
        let value = match kind {
            1 => terms[0].0.min(terms[1].0),
            2 => terms[0].0.max(terms[1].0),
            3 => terms[0].0.max(terms[1].0.min(terms[2].0)),
            _ => terms[0].0.min(terms[1].0.max(terms[2].0)),
        };
        return ComputedLength::Px(clamp_length(if non_negative { value.max(0.) } else { value }));
    }
    ComputedLength::PercentageComparison(PercentageComparison::mixed(kind, terms), non_negative)
}

fn length_math(name: &str, args: &[ComponentValue], non_negative: bool, depth: usize) -> Option<LengthPercentage> {
    expr_to_length_percentage(parse_math_fn(name, args, depth)?, non_negative)
}

fn expr_to_length_percentage(expr: MathExpr, non_negative: bool) -> Option<LengthPercentage> {
    if let Some(sum) = expr.as_sum() {
        return Some(mixed_to_length_percentage(sum, non_negative));
    }
    Some(LengthPercentage::Sum(expr_to_math(expr)?, non_negative))
}

fn expr_to_math(expr: MathExpr) -> Option<LengthPercentageMath> {
    if expr.op_count == 1 {
        let op = expr.ops[0];
        let start = usize::from(op.start);
        let count = usize::from(op.count);
        if count != 2 || (0..count).any(|i| expr.children[start + i] & MATH_OP_BIT != 0) {
            return None;
        }
        return Some(LengthPercentageMath::Pair {
            is_min: op.kind == 1,
            a: expr.leaves[usize::from(expr.children[start])],
            b: expr.leaves[usize::from(expr.children[start + 1])],
        });
    }
    if expr.op_count != 2 || expr.root & MATH_OP_BIT == 0 {
        return None;
    }
    let outer = expr.ops[usize::from(expr.root & !MATH_OP_BIT)];
    if outer.count != 2 {
        return None;
    }
    let start = usize::from(outer.start);
    let c0 = expr.children[start];
    let c1 = expr.children[start + 1];
    let (leaf, inner) = if c0 & MATH_OP_BIT == 0 && c1 & MATH_OP_BIT != 0 {
        (c0, c1)
    } else if c1 & MATH_OP_BIT == 0 && c0 & MATH_OP_BIT != 0 {
        (c1, c0)
    } else {
        return None;
    };
    let inner_op = expr.ops[usize::from(inner & !MATH_OP_BIT)];
    let inner_start = usize::from(inner_op.start);
    if inner_op.count != 2
        || inner_op.children_are_ops(&expr, inner_start)
        || !matches!((outer.kind, inner_op.kind), (2, 1) | (1, 2))
    {
        return None;
    }
    Some(LengthPercentageMath::Triple {
        outer_max: outer.kind == 2,
        a: expr.leaves[usize::from(leaf)],
        b: expr.leaves[usize::from(expr.children[inner_start])],
        c: expr.leaves[usize::from(expr.children[inner_start + 1])],
    })
}

impl MathOp {
    fn children_are_ops(self, expr: &MathExpr, start: usize) -> bool {
        (0..usize::from(self.count)).any(|i| expr.children[start + i] & MATH_OP_BIT != 0)
    }
}

fn mixed_to_length_percentage(sum: MixedSum, non_negative: bool) -> LengthPercentage {
    if sum.count == 0 && sum.has_percent {
        return LengthPercentage::Percentage(if non_negative { sum.percent.max(0.) } else { sum.percent });
    }
    if sum.count == 1 && !sum.has_percent {
        let mut length = sum.lengths[0];
        if non_negative {
            length.value = length.value.max(0.);
        }
        return LengthPercentage::Length(length);
    }
    if sum.count == 2 && !sum.has_percent {
        return LengthPercentage::LengthPair(sum.lengths[0], sum.lengths[1], non_negative);
    }
    if sum.count == 1 && sum.has_percent {
        return LengthPercentage::Calc {
            length: sum.lengths[0],
            percent: sum.percent,
            non_negative,
        };
    }
    if sum.count == 0 {
        return LengthPercentage::Length(Length::px(0.0));
    }
    if !sum.has_percent {
        let mut lengths = LengthSum::from(Length::px(0.0));
        lengths.calc = true;
        lengths.count = sum.count;
        lengths.terms = sum.lengths;
        return LengthPercentage::Sum(LengthPercentageMath::Lengths(lengths), non_negative);
    }
    LengthPercentage::Sum(LengthPercentageMath::Mixed(sum), non_negative)
}

fn parse_math_fn(name: &str, args: &[ComponentValue], depth: usize) -> Option<MathExpr> {
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "calc" => match mixed_group(args, depth)? {
            CalcAtom::Expr(expr) => Some(*expr),
            CalcAtom::Number(_) => None,
        },
        "min" | "max" => {
            let parts = comma_math_args(args, depth)?;
            MathExpr::combine(if name == "min" { 1 } else { 2 }, &parts)
        }
        "clamp" => {
            let parts = comma_math_args(args, depth)?;
            if parts.len() != 3 {
                return None;
            }
            let inner = MathExpr::combine(1, &[parts[1], parts[2]])?;
            MathExpr::combine(2, &[parts[0], inner])
        }
        _ => None,
    }
}

fn comma_math_args(args: &[ComponentValue], depth: usize) -> Option<Vec<MathExpr>> {
    args.split(|value| value.token() == Some(&Token::Comma))
        .map(|part| match mixed_group(part, depth)? {
            CalcAtom::Expr(expr) => Some(*expr),
            CalcAtom::Number(_) => None,
        })
        .collect()
}

fn mixed_group(contents: &[ComponentValue], depth: usize) -> Option<CalcAtom> {
    if depth > 16 {
        return None;
    }
    let mut group = ValueParser::new(contents);
    let mut value = mixed_product(&mut group, 1., depth)?;
    while !contents[group.pos..].iter().all(ComponentValue::is_whitespace) {
        let sign = calc_sign(&mut group)?;
        let term = mixed_product(&mut group, sign, depth)?;
        value = add_atoms(value, term)?;
    }
    Some(value)
}

fn mixed_product(input: &mut ValueParser<'_>, sign: f64, depth: usize) -> Option<CalcAtom> {
    let mut value = mixed_factor(input, depth)?;
    value = scale_atom(value, sign)?;
    while let Some(op) = input.attempt(|p| match p.next_token()? {
        Token::Delim(op @ ('*' | '/')) => Some(*op),
        _ => None,
    }) {
        let factor = mixed_factor(input, depth)?;
        value = if op == '/' {
            div_atoms(value, factor)?
        } else {
            mul_atoms(value, factor)?
        };
    }
    Some(value)
}

fn mixed_factor(input: &mut ValueParser<'_>, depth: usize) -> Option<CalcAtom> {
    match input.next_value()? {
        ComponentValue::Token(Token::Number { value, .. }) => Some(CalcAtom::Number(*value)),
        ComponentValue::Token(Token::Dimension { value, unit, .. }) => {
            let unit = LengthUnit::from_name(unit)?;
            let value = *value as f32;
            value.is_finite().then(|| {
                CalcAtom::Expr(Box::new(MathExpr::from_sum(MixedSum::from_length(Length {
                    value,
                    unit,
                }))))
            })
        }
        ComponentValue::Token(Token::Percentage(value)) => {
            let value = *value as f32 / 100.;
            value
                .is_finite()
                .then(|| CalcAtom::Expr(Box::new(MathExpr::from_sum(MixedSum::from_percent(value)))))
        }
        ComponentValue::Block {
            kind: crate::syntax::BlockKind::Paren,
            contents,
        } => mixed_group(contents, depth + 1),
        ComponentValue::Function { name, args }
            if ["calc", "min", "max", "clamp"]
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known)) =>
        {
            Some(CalcAtom::Expr(Box::new(parse_math_fn(name, args, depth + 1)?)))
        }
        _ => None,
    }
}

fn scale_atom(value: CalcAtom, scalar: f64) -> Option<CalcAtom> {
    match value {
        CalcAtom::Number(n) => {
            let n = n * scalar;
            n.is_finite().then_some(CalcAtom::Number(n))
        }
        CalcAtom::Expr(mut expr) => expr.scale(scalar).then_some(CalcAtom::Expr(expr)),
    }
}

fn add_atoms(left: CalcAtom, right: CalcAtom) -> Option<CalcAtom> {
    match (left, right) {
        (CalcAtom::Number(a), CalcAtom::Number(b)) => {
            let n = a + b;
            n.is_finite().then_some(CalcAtom::Number(n))
        }
        (CalcAtom::Expr(mut a), CalcAtom::Expr(b)) => {
            if let (Some(sa), Some(sb)) = (a.as_sum(), b.as_sum()) {
                let mut sum = sa;
                return sum.add(sb).then(|| CalcAtom::Expr(Box::new(MathExpr::from_sum(sum))));
            }
            if let Some(sum) = b.as_sum() {
                return a.add_sum(sum).then_some(CalcAtom::Expr(a));
            }
            if let Some(sum) = a.as_sum() {
                let mut b = b;
                return b.add_sum(sum).then_some(CalcAtom::Expr(b));
            }
            None
        }
        _ => None,
    }
}

fn mul_atoms(left: CalcAtom, right: CalcAtom) -> Option<CalcAtom> {
    match (left, right) {
        (CalcAtom::Number(a), CalcAtom::Number(b)) => {
            let n = a * b;
            n.is_finite().then_some(CalcAtom::Number(n))
        }
        (CalcAtom::Number(n), CalcAtom::Expr(e)) | (CalcAtom::Expr(e), CalcAtom::Number(n)) => {
            scale_atom(CalcAtom::Expr(e), n)
        }
        _ => None,
    }
}

fn div_atoms(left: CalcAtom, right: CalcAtom) -> Option<CalcAtom> {
    let CalcAtom::Number(n) = right else {
        return None;
    };
    scale_atom(left, 1. / n) // not finite for a zero, and refused
}

/// A `calc()` of lengths, after nested `calc()` is flattened.
fn length_calc(args: &[ComponentValue]) -> Option<LengthSum> {
    let sum = parse_math_fn("calc", args, 0)?.as_sum()?;
    if sum.has_percent || sum.count == 0 {
        return None;
    }
    let mut out = LengthSum::from(Length::px(0.0));
    out.calc = true;
    out.count = sum.count;
    out.terms = sum.lengths;
    Some(out)
}

/// `rgb()`, `rgba()`, `hsl()` and `hsla()`, with commas or spaces and an optional alpha.
fn color_function(name: &str, args: &[ComponentValue]) -> Option<Rgba> {
    let name = name.to_ascii_lowercase();
    let tokens = args
        .iter()
        .filter(|v| !v.is_whitespace())
        .map(ComponentValue::token)
        .collect::<Option<Vec<_>>>()?;
    let (parts, alpha, legacy) = match tokens.as_slice() {
        [a, b, c] => ([*a, *b, *c], None, false),
        [a, b, c, Token::Delim('/'), alpha] => ([*a, *b, *c], Some(*alpha), false),
        [a, Token::Comma, b, Token::Comma, c] => ([*a, *b, *c], None, true),
        [a, Token::Comma, b, Token::Comma, c, Token::Comma, alpha] => ([*a, *b, *c], Some(*alpha), true),
        _ => return None,
    };
    let alpha = match alpha {
        None => 1.0,
        Some(Token::Number { value, .. }) => *value as f32,
        Some(Token::Percentage(value)) => *value as f32 / 100.0,
        Some(_) => return None,
    };
    let alpha = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    match name.as_str() {
        "rgb" | "rgba" => {
            if legacy
                && !parts.iter().all(|t| matches!(t, Token::Number { .. }))
                && !parts.iter().all(|t| matches!(t, Token::Percentage(_)))
            {
                return None;
            }
            let channel = |t: &Token| match t {
                Token::Number { value, .. } => Some(value.clamp(0.0, 255.0).round() as u8),
                Token::Percentage(value) => Some((value.clamp(0.0, 100.0) * 255.0 / 100.0).round() as u8),
                _ => None,
            };
            Some(Rgba::new(
                channel(parts[0])?,
                channel(parts[1])?,
                channel(parts[2])?,
                alpha,
            ))
        }
        "hsl" | "hsla" => {
            let hue = match parts[0] {
                Token::Number { value, .. } => *value as f32,
                Token::Dimension { value, unit, .. } => (value * angle_unit(unit)?) as f32,
                _ => return None,
            };
            let fraction = |t: &Token| match t {
                Token::Percentage(value) => Some((*value as f32 / 100.0).clamp(0.0, 1.0)),
                Token::Number { value, .. } if !legacy => Some((*value as f32 / 100.0).clamp(0.0, 1.0)),
                _ => None,
            };
            let (r, g, b) = hsl_to_rgb(hue, fraction(parts[1])?, fraction(parts[2])?);
            Some(Rgba::new(r, g, b, alpha))
        }
        _ => None,
    }
}

/// CSS Color 4's `hslToRgb`.
fn hsl_to_rgb(hue: f32, saturation: f32, lightness: f32) -> (u8, u8, u8) {
    let hue = hue.rem_euclid(360.0);
    let f = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        let a = saturation * lightness.min(1.0 - lightness);
        let v = lightness - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    };
    (f(0.0), f(8.0), f(4.0))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientKind {
    Linear(f32), // turns clockwise from up
    Corner(f32, f32),
    Radial { circle: bool, closest: bool, corner: bool },
    Conic(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Space {
    Srgb,
    LinearRgb,
    Hsl,
    Oklab,
    Oklch,
    Lab(CieStops),
    Lch(CieStops),
}

/// Original D50 coordinates for stops that would lose precision or clip
/// when stored in the paint ramp. Keep this inline and bounded since
/// interpolation spaces are copied by value. Other stops use RGB conversion.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CieStops {
    entries: [(Rgba, [f32; 3]); 8],
    len: u8,
}

impl CieStops {
    fn get(&self, color: Rgba) -> Option<[f32; 3]> {
        self.entries[..self.len as usize]
            .iter()
            .find(|(c, _)| *c == color)
            .map(|entry| entry.1)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Hue {
    #[default]
    Shorter,
    Longer,
    Increasing,
    Decreasing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gradient<L> {
    pub kind: GradientKind,
    pub center: [L; 2],
    pub radii: Option<[L; 2]>,
    pub repeating: bool,
    pub space: Space,
    pub hue: Hue,
    // Missing colour means a transition hint. Missing position is fixed at paint.
    pub stops: Vec<(Option<Color>, Option<L>)>,
    /// The function as it was written.
    pub(crate) written: std::sync::Arc<ComponentValue>,
}

impl Gradient<LengthPercentage> {
    pub fn compute(&self, cx: &LengthContext<'_>) -> Gradient<ComputedLength> {
        self.compute_in(cx, crate::media::ColorScheme::Light)
    }

    pub(crate) fn compute_in(
        &self,
        cx: &LengthContext<'_>,
        scheme: crate::media::ColorScheme,
    ) -> Gradient<ComputedLength> {
        let compute = |l: LengthPercentage| l.compute(cx);
        Gradient {
            kind: self.kind,
            center: self.center.map(compute),
            radii: self.radii.map(|r| r.map(compute)),
            repeating: self.repeating,
            space: self.space,
            hue: self.hue,
            stops: self
                .stops
                .iter()
                .map(|&(c, l)| (c.map(|c| c.for_scheme(scheme)), l.map(compute)))
                .collect(),
            written: crate::computed::absolute_one(&self.written, cx),
        }
    }
}

fn turns(t: &Token) -> Option<f32> {
    match t {
        Token::Number { value, .. } if *value == 0. => Some(0.),
        Token::Dimension { value, unit, .. } => Some(
            *value as f32
                / match unit.to_ascii_lowercase().as_str() {
                    "deg" => 360.,
                    "grad" => 400.,
                    "turn" => 1.,
                    "rad" => std::f32::consts::TAU,
                    _ => return None,
                },
        ),
        _ => None,
    }
}

fn angular_position(p: &mut ValueParser<'_>) -> Option<f32> {
    let term = |t: &Token| match t {
        Token::Percentage(n) => Some(*n as f32 / 100.),
        _ => turns(t),
    };
    match p.next_value()? {
        ComponentValue::Token(t) => term(t),
        ComponentValue::Function { name, args } => {
            let mut q = ValueParser::new(args);
            let mut n = term(q.next_token()?)?;
            let name = name.to_ascii_lowercase();
            match name.as_str() {
                "calc" => {
                    while !q.is_exhausted() {
                        let sign = match q.next_token()? {
                            Token::Delim('+') => 1.,
                            Token::Delim('-') => -1.,
                            _ => return None,
                        };
                        n += sign * term(q.next_token()?)?;
                    }
                }
                "min" | "max" | "clamp" => {
                    let next = |q: &mut ValueParser<'_>| {
                        matches!(q.next_token()?, Token::Comma).then(|| term(q.next_token()?))?
                    };
                    if name == "clamp" {
                        n = n.max(next(&mut q)?.min(next(&mut q)?))
                    } else {
                        while !q.is_exhausted() {
                            let v = next(&mut q)?;
                            n = if name == "max" { n.max(v) } else { n.min(v) }
                        }
                    }
                }
                _ => return None,
            }
            q.is_exhausted().then_some(n)
        }
        _ => None,
    }
}

fn interpolation(p: &mut ValueParser<'_>) -> Option<(Space, Hue)> {
    p.keyword("in").then_some(())?;
    let space = match p.ident()?.as_str() {
        "srgb" => Space::Srgb,
        // Linear changes of basis commute with premultiplied interpolation.
        "srgb-linear" | "xyz" | "xyz-d50" | "xyz-d65" | "display-p3-linear" => Space::LinearRgb,
        "hsl" => Space::Hsl,
        "oklab" => Space::Oklab,
        "oklch" => Space::Oklch,
        "lab" => Space::Lab(CieStops::default()),
        "lch" => Space::Lch(CieStops::default()),
        _ => return None,
    };
    let mut hue = Hue::Shorter;
    if matches!(space, Space::Hsl | Space::Oklch | Space::Lch(_)) {
        hue = p
            .attempt(|q| {
                let h = match q.ident()?.as_str() {
                    "shorter" => Hue::Shorter,
                    "longer" => Hue::Longer,
                    "increasing" => Hue::Increasing,
                    "decreasing" => Hue::Decreasing,
                    _ => return None,
                };
                q.keyword("hue").then_some(h)
            })
            .unwrap_or_default();
    }
    Some((space, hue))
}

// Fold products in gradient coordinates and color channels without changing
// how ordinary length/percentage sums are parsed.
fn product(args: &[ComponentValue]) -> Option<Token> {
    let mut p = ValueParser::new(args);
    let a = p.next_token()?;
    let op = p.next_token()?;
    let number;
    let b = match p.next_value()? {
        ComponentValue::Block {
            kind: crate::syntax::BlockKind::Paren,
            contents,
        } => {
            let mut q = ValueParser::new(contents);
            let mut value = q.number()?;
            while !q.is_exhausted() {
                let sign = match q.next_token()? {
                    Token::Delim('+') => 1.,
                    Token::Delim('-') => -1.,
                    _ => return None,
                };
                value += sign * q.number()?;
            }
            number = Token::Number {
                value: value as f64,
                signed: false,
                integer: false,
            };
            &number
        }
        v => v.token()?,
    };
    if !p.is_exhausted() {
        return None;
    }
    let scalar = |t: &Token| match t {
        Token::Number { value, .. } => Some(*value),
        Token::Ident(s) if s.eq_ignore_ascii_case("infinity") => Some(f64::INFINITY),
        _ => None,
    };
    let (factor, t) = match op {
        Token::Delim('*') if scalar(a).is_some() => (scalar(a)?, b),
        Token::Delim('*') => (scalar(b)?, a),
        Token::Delim('/') => (1. / scalar(b)?, a),
        _ => return None,
    };
    let scale = |x: f64| clamp_length((factor * x) as f32) as f64;
    Some(match t {
        Token::Dimension { value, unit, .. } => Token::Dimension {
            value: scale(*value),
            unit: unit.clone(),
            integer: false,
        },
        Token::Percentage(n) => Token::Percentage(scale(*n)),
        Token::Number { value, .. } => Token::Number {
            value: scale(*value),
            integer: false,
            signed: false,
        },
        _ => return None,
    })
}

pub(crate) struct GradientContext<'a> {
    pub line: f32,
    pub container: [f32; 2],
    pub sibling: &'a dyn Fn() -> usize,
    pub color: Rgba,
}

pub(crate) fn resolve_gradient_tokens(v: &mut ComponentValue, cx: Option<&GradientContext<'_>>) -> bool {
    let mut dynamic = false;
    match v {
        ComponentValue::Token(Token::Dimension { unit, value, .. }) => {
            let scale = match unit.to_ascii_lowercase().as_str() {
                "lh" => cx.map_or(1., |c| c.line),
                "cqw" | "cqi" => cx.map_or(1., |c| c.container[0] / 100.),
                "cqh" | "cqb" => cx.map_or(1., |c| c.container[1] / 100.),
                _ => return false,
            };
            *value *= scale as f64;
            *unit = "px".into();
            dynamic = true;
        }
        ComponentValue::Function { name, args } => {
            for arg in args.iter_mut() {
                if name.eq_ignore_ascii_case("color-mix")
                    && matches!(arg,ComponentValue::Token(Token::Ident(s)) if s.eq_ignore_ascii_case("currentcolor"))
                {
                    dynamic = true;
                    let c = cx.map_or(Rgba::BLACK, |c| c.color);
                    *arg = ComponentValue::Token(Token::Hash {
                        value: format!("{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a),
                        id: false,
                    });
                }
                dynamic |= resolve_gradient_tokens(arg, cx)
            }
            let result = match name.to_ascii_lowercase().as_str() {
                "sibling-index" if args.iter().all(ComponentValue::is_whitespace) => {
                    dynamic = true;
                    Some(Token::Number {
                        value: cx.map_or(1, |c| (c.sibling)()) as f64,
                        signed: false,
                        integer: true,
                    })
                }
                "calc" => product(args),
                "sign" => {
                    let mut p = ValueParser::new(args);
                    match p.next_token() {
                        Some(
                            Token::Dimension { value, .. } | Token::Number { value, .. } | Token::Percentage(value),
                        ) if p.is_exhausted() => Some(Token::Number {
                            value: if *value == 0. { 0. } else { value.signum() },
                            signed: false,
                            integer: true,
                        }),
                        _ => None,
                    }
                }
                _ => None,
            };
            if let Some(t) = result {
                *v = ComponentValue::Token(t)
            }
        }
        _ => {}
    }
    dynamic
}

#[derive(Clone, Copy, PartialEq)]
struct StopChannels {
    space: std::mem::Discriminant<Space>,
    values: [f32; 3],
    missing: [bool; 3],
}

fn gradient_color(p: &mut ValueParser<'_>, modern: &mut bool, source: &mut Option<StopChannels>) -> Option<Color> {
    let ComponentValue::Function { name, args } = p.next_value()? else {
        return None;
    };
    let mut q = ValueParser::new(args);
    let channel = |p: &mut ValueParser<'_>, scale: f32| match p.next_token()? {
        Token::Number { value, .. } => Some(*value as f32 * scale),
        Token::Percentage(n) => Some(*n as f32 / 100.),
        Token::Ident(s) if s.eq_ignore_ascii_case("none") => Some(0.),
        _ => None,
    };
    let hue = |p: &mut ValueParser<'_>| match p.next_token()? {
        Token::Number { value, .. } => Some(value.rem_euclid(360.) as f32),
        Token::Ident(s) if s.eq_ignore_ascii_case("none") => Some(0.),
        t => Some((turns(t)? * 360.).rem_euclid(360.)),
    };
    let name = name.to_ascii_lowercase();
    // CSS Color 5 relative Lab/LCH: convert the origin before resolving
    // channel identifiers in numeric expressions. Omitted alpha is inherited.
    let relative;
    let mut default_alpha = 255;
    if matches!(name.as_str(), "lab" | "lch") && q.keyword("from") {
        let Color::Rgba(origin) = q.color()? else { return None };
        let (space, labels) = if name == "lab" {
            (Space::Lab(CieStops::default()), ["l", "a", "b", "alpha"])
        } else {
            (Space::Lch(CieStops::default()), ["l", "c", "h", "alpha"])
        };
        let [l, a, b] = space.components(origin);
        let channels = [l, a, b, f32::from(origin.a) / 255.];
        default_alpha = origin.a;
        fn substitute(v: &mut ComponentValue, labels: &[&str; 4], channels: &[f32; 4]) {
            match v {
                ComponentValue::Token(Token::Ident(s)) => {
                    if let Some(i) = labels.iter().position(|n| s.eq_ignore_ascii_case(n)) {
                        *v = ComponentValue::Token(Token::Number {
                            value: f64::from(channels[i]),
                            integer: false,
                            signed: false,
                        });
                    }
                }
                ComponentValue::Function { args, .. } | ComponentValue::Block { contents: args, .. } => {
                    args.iter_mut().for_each(|v| substitute(v, labels, channels));
                }
                _ => {}
            }
        }
        let mut values = args[q.pos..].to_vec();
        for v in &mut values {
            substitute(v, &labels, &channels);
            if let ComponentValue::Function { name, args } = v {
                *v = ComponentValue::Token(Token::Number {
                    value: number_function(name, args, 0)?,
                    integer: false,
                    signed: false,
                });
            }
        }
        relative = values;
        q = ValueParser::new(&relative);
    }
    let (space, channels) = match name.as_str() {
        "rgb" if q.keyword("from") => {
            let c = q.color()?;
            *modern = true;
            return (q.keyword("r") && q.keyword("g") && q.keyword("b") && q.is_exhausted()).then_some(c);
        }
        "rgb"
            if args
                .iter()
                .any(|v| matches!(v.token(),Some(Token::Ident(s)) if s.eq_ignore_ascii_case("none"))) =>
        {
            *modern = true;
            (
                Space::Srgb,
                [
                    channel(&mut q, 1. / 255.)?,
                    channel(&mut q, 1. / 255.)?,
                    channel(&mut q, 1. / 255.)?,
                ],
            )
        }
        "color-mix" => {
            let (space, hue) = interpolation(&mut q)?;
            *modern = true;
            let mut stops = Vec::new();
            let mut total = 0.;
            let mut omitted = 0;
            while !q.is_exhausted() {
                if stops.len() >= 256 || !matches!(q.next_token()?, Token::Comma) {
                    return None;
                }
                let Color::Rgba(c) = q.color()? else { return None };
                let weight = q.attempt(|p| match p.next_token()? {
                    Token::Percentage(v) if (0. ..=100.).contains(v) => Some(*v as f32 / 100.),
                    _ => None,
                });
                if let Some(w) = weight {
                    total += w
                } else {
                    omitted += 1
                }
                stops.push((c, weight));
            }
            if space != Space::Srgb {
                let [(a, None), (b, None)] = stops.as_slice() else {
                    return None;
                };
                let (values, alpha) = space.mix_channels(hue, *a, *b, 0.5);
                *source = Some(StopChannels {
                    space: std::mem::discriminant(&space),
                    values,
                    missing: [false; 3],
                });
                return Some(Color::Rgba(space.rgba(values, alpha)));
            }
            let share = (1. - total).max(0.) / omitted.max(1) as f32;
            total += share * omitted as f32;
            if total == 0. {
                return None;
            }
            let mut sum = [0.; 3];
            let mut alpha = 0.;
            for (c, w) in stops {
                let a = c.a as f32 * w.unwrap_or(share) / total;
                alpha += a;
                for (v, n) in sum.iter_mut().zip([c.r, c.g, c.b]) {
                    *v += n as f32 * a
                }
            }
            let [r, g, b] = sum.map(|n| (n / alpha).round() as u8);
            return Some(Color::Rgba(Rgba::new(r, g, b, (alpha * total.min(1.)).round() as u8)));
        }
        "color" if q.keyword("srgb") => {
            *modern = true;
            (
                Space::Srgb,
                [channel(&mut q, 1.)?, channel(&mut q, 1.)?, channel(&mut q, 1.)?],
            )
        }
        "lab" | "lch" | "oklab" | "oklch" => {
            *modern = true;
            let component = |p: &mut ValueParser<'_>, range: f32| match p.next_token()? {
                Token::Number { value, .. } => Some(*value as f32),
                Token::Percentage(n) => Some(*n as f32 * range / 100.),
                Token::Ident(s) if s.eq_ignore_ascii_case("none") => Some(0.),
                _ => None,
            };
            if matches!(name.as_str(), "oklab" | "oklch") {
                let light = component(&mut q, 1.)?;
                let a = component(&mut q, 0.4)?;
                if name == "oklab" {
                    (Space::Oklab, [light, a, component(&mut q, 0.4)?])
                } else {
                    (Space::Oklch, [light, a, hue(&mut q)?])
                }
            } else {
                let light = component(&mut q, 100.)?.clamp(0., 100.);
                if name == "lab" {
                    (
                        Space::Lab(CieStops::default()),
                        [light, component(&mut q, 125.)?, component(&mut q, 125.)?],
                    )
                } else {
                    let chroma = component(&mut q, 150.)?.max(0.);
                    (Space::Lch(CieStops::default()), [light, chroma, hue(&mut q)?])
                }
            }
        }
        "hsl" | "hwb" => {
            let h = hue(&mut q)?;
            let a = channel(&mut q, 0.01)?;
            let b = channel(&mut q, 0.01)?;
            if name == "hsl" {
                (Space::Hsl, [a, b, h])
            } else {
                let (r, g, b0) = hsl_to_rgb(h, 1., 0.5);
                (
                    Space::Srgb,
                    [r, g, b0].map(|v| {
                        if a + b >= 1. {
                            a / (a + b)
                        } else {
                            a + (1. - a - b) * v as f32 / 255.
                        }
                    }),
                )
            }
        }
        _ => return None,
    };
    let alpha = if q.is_exhausted() {
        default_alpha
    } else {
        if !matches!(q.next_token()?, Token::Delim('/')) {
            return None;
        }
        (channel(&mut q, 1.)? * 255.).round() as u8
    };
    if !q.is_exhausted() {
        return None;
    }
    let mut tokens = args
        .iter()
        .filter_map(ComponentValue::token)
        .filter(|t| !matches!(t, Token::Whitespace));
    if name == "color" {
        tokens.next();
    }
    let mut missing =
        std::array::from_fn(|_| matches!(tokens.next(), Some(Token::Ident(s)) if s.eq_ignore_ascii_case("none")));
    if space == Space::Hsl {
        missing.rotate_left(1);
    } else if name == "hwb" {
        missing = [false; 3];
    }
    *source = Some(StopChannels {
        space: std::mem::discriminant(&space),
        values: channels,
        missing,
    });
    Some(Color::Rgba(space.rgba(channels, alpha)))
}

pub fn parse_gradient(input: &mut ValueParser<'_>) -> Option<Gradient<LengthPercentage>> {
    use GradientKind::*;
    let value = input.next_value()?;
    let ComponentValue::Function { name, args } = value else {
        return None;
    };
    let name = name.to_ascii_lowercase();
    let repeating = name.starts_with("repeating-");
    let mut kind = match name.strip_prefix("repeating-").unwrap_or(&name) {
        "linear-gradient" => Linear(0.5),
        "radial-gradient" => Radial {
            circle: false,
            closest: false,
            corner: true,
        },
        "conic-gradient" => Conic(0.),
        _ => return None,
    };
    let mut parts = args
        .split(|v| matches!(v, ComponentValue::Token(Token::Comma)))
        .peekable();
    let mut p = ValueParser::new(parts.peek()?);
    let mut center = [LengthPercentage::Percentage(0.5); 2];
    let mut radii = None;
    let mut method = p.attempt(interpolation);
    let mut prelude = method.is_some();
    match kind {
        Linear(_) => {
            if p.keyword("to") {
                let mut x = 0.;
                let mut y = 0.;
                for _ in 0..2 {
                    if x == 0. && p.keyword("left") {
                        x = -1.
                    } else if x == 0. && p.keyword("right") {
                        x = 1.
                    } else if y == 0. && p.keyword("top") {
                        y = -1.
                    } else if y == 0. && p.keyword("bottom") {
                        y = 1.
                    } else {
                        break;
                    }
                }
                kind = match (x, y) {
                    (0., 0.) => return None,
                    (0., -1.) => Linear(0.),
                    (0., _) => Linear(0.5),
                    (1., 0.) => Linear(0.25),
                    (-1., 0.) => Linear(0.75),
                    _ => Corner(x, y),
                };
                prelude = true;
            } else if let Some(angle) = p.attempt(|q| turns(q.next_token()?)) {
                kind = Linear(angle);
                prelude = true;
            }
        }
        Conic(_) => {
            if p.keyword("from") {
                kind = Conic(turns(p.next_token()?)?);
                prelude = true;
            }
        }
        Radial { .. } => {
            let shape = |p: &mut ValueParser<'_>| {
                if p.keyword("circle") {
                    Some(true)
                } else {
                    p.keyword("ellipse").then_some(false)
                }
            };
            let mut circle = shape(&mut p);
            let mut closest = false;
            let mut corner = true;
            if let Some(x) = p.non_negative_length_percentage() {
                let y = p.non_negative_length_percentage();
                circle = circle.or_else(|| shape(&mut p));
                if circle.is_some_and(|c| c != y.is_none())
                    || (y.is_none() && matches!(x, LengthPercentage::Percentage(_)))
                {
                    return None;
                }
                circle = Some(y.is_none());
                radii = Some([x, y.unwrap_or(x)]);
                prelude = true;
            } else if let Some((a, b)) = p.attempt(|q| match q.ident()?.as_str() {
                "closest-side" => Some((true, false)),
                "closest-corner" => Some((true, true)),
                "farthest-side" => Some((false, false)),
                "farthest-corner" => Some((false, true)),
                _ => None,
            }) {
                closest = a;
                corner = b;
                circle = circle.or_else(|| shape(&mut p));
                prelude = true;
            }
            prelude |= circle.is_some();
            kind = Radial {
                circle: circle.unwrap_or(false),
                closest,
                corner,
            };
        }
        Corner(..) => unreachable!(),
    }
    if matches!(kind, Radial { .. } | Conic(_)) && p.keyword("at") {
        center = crate::properties::parse_object_position(&mut p)?;
        prelude = true;
    }
    if prelude {
        method = method.or_else(|| p.attempt(interpolation));
        if !p.is_exhausted() {
            return None;
        }
        parts.next();
    }
    let mut modern = false;
    let mut stops = Vec::new();
    let mut sources = Vec::new();
    let position = |p: &mut ValueParser<'_>| {
        if matches!(kind, Conic(_)) {
            p.attempt(angular_position).map(LengthPercentage::Percentage)
        } else {
            p.length_percentage()
        }
    };
    let mut hint = true;
    for part in parts {
        if stops.len() >= 256 {
            return None;
        }
        let mut q = ValueParser::new(part);
        let mut source = None;
        let c = q
            .attempt(|p| gradient_color(p, &mut modern, &mut source))
            .or_else(|| q.color());
        let pos = position(&mut q);
        if c.is_none() && (hint || pos.is_none()) {
            return None;
        }
        hint = c.is_none();
        sources.push(source);
        stops.push((c, pos));
        if !hint && pos.is_some() && !q.is_exhausted() {
            sources.push(source);
            stops.push((c, Some(position(&mut q)?)))
        }
        if !q.is_exhausted() {
            return None;
        }
    }
    if hint {
        return None;
    }
    let (mut space, hue) = method.unwrap_or((if modern { Space::Oklab } else { Space::Srgb }, Hue::Shorter));
    space.prepare_stops(&mut stops, &sources);
    Some(Gradient {
        kind,
        center,
        radii,
        repeating,
        space,
        hue,
        stops,
        written: std::sync::Arc::new(value.clone()),
    })
}

type SpecifiedStop = (Option<Color>, Option<LengthPercentage>);

// Splitting a stop with an omitted position must not give each half a
// different position. Distribute it within its original run first.
fn split_position(stops: &[SpecifiedStop], i: usize) -> Option<LengthPercentage> {
    use LengthPercentage::{Length, Percentage};
    if let Some(p) = stops[i].1 {
        return Some(p);
    }
    let lo = (0..i).rfind(|&j| stops[j].1.is_some()).unwrap_or(0);
    let hi = (i + 1..stops.len())
        .find(|&j| stops[j].1.is_some())
        .unwrap_or(stops.len() - 1);
    let t = (i - lo) as f32 / (hi - lo) as f32;
    match (
        stops[lo].1.unwrap_or(Percentage(0.)),
        stops[hi].1.unwrap_or(Percentage(1.)),
    ) {
        (Percentage(a), Percentage(b)) => Some(Percentage(a + (b - a) * t)),
        (Length(mut a), Length(b)) if a.unit == b.unit => {
            a.value += (b.value - a.value) * t;
            Some(Length(a))
        }
        (Length(mut length), Percentage(b)) => {
            length.value *= 1. - t;
            Some(LengthPercentage::Calc {
                length,
                percent: b * t,
                non_negative: false,
            })
        }
        (Percentage(a), Length(mut length)) => {
            length.value *= t;
            Some(LengthPercentage::Calc {
                length,
                percent: a * (1. - t),
                non_negative: false,
            })
        }
        _ => None,
    }
}

// Polar spaces store hue last, in degrees. It is never premultiplied.
impl Space {
    fn prepare_stops(&mut self, stops: &mut Vec<SpecifiedStop>, sources: &[Option<StopChannels>]) {
        let space = *self;
        let source = |i: usize| sources[i].filter(|s| s.space == std::mem::discriminant(&space));
        if let Self::Lab(cache) | Self::Lch(cache) = self {
            for (i, &(color, _)) in stops.iter().enumerate() {
                // The ramp identifies stops by RGBA alone. Fall back to
                // conversion if clipping made different colors indistinguishable.
                if let (Some(Color::Rgba(c)), Some(s)) = (color, source(i))
                    && !s.missing.contains(&true)
                    && cache.get(c).is_none()
                    && let Some(slot) = cache.entries.get_mut(cache.len as usize)
                    && !stops.iter().enumerate().any(|(j, &(other, _))| {
                        other == Some(Color::CurrentColor) || (other == color && source(j) != Some(s))
                    })
                {
                    *slot = (c, s.values);
                    cache.len += 1;
                }
            }
        }
        let missing = |i| source(i).is_some_and(|s| s.missing.contains(&true));
        if !(0..stops.len()).any(missing) {
            return;
        }
        let original = stops.as_slice();
        let channels = |i: usize| {
            let Color::Rgba(c) = original[i].0? else { return None };
            Some(source(i).map_or_else(|| space.components(c), |s| s.values))
        };
        // Missing components take their values from the other endpoint of
        // each interval. Two missing components both resolve to zero.
        let borrow = |i: usize, j: usize| {
            let mut v = channels(i)?;
            if let Some(s) = source(i) {
                for (k, value) in v.iter_mut().enumerate() {
                    if s.missing[k] {
                        *value = channels(j)?[k];
                    }
                }
            }
            Some(v)
        };
        let mut resolved = Vec::with_capacity(original.len());
        for (i, &(color, pos)) in original.iter().enumerate() {
            if missing(i)
                && let Some(Color::Rgba(c)) = color
            {
                let side = |j| borrow(i, j).map(|v| Color::Rgba(space.rgba(v, c.a)));
                let left = (0..i).rev().find(|&j| original[j].0.is_some()).and_then(side);
                let right = (i + 1..original.len())
                    .find(|&j| original[j].0.is_some())
                    .and_then(side);
                if left != right
                    && left.is_some()
                    && right.is_some()
                    && let Some(p) = split_position(original, i)
                {
                    resolved.push((left, Some(p)));
                    resolved.push((right, Some(p)));
                } else {
                    resolved.push((left.or(right).or(color), pos));
                }
            } else {
                resolved.push((color, pos));
            }
        }
        *stops = resolved;
    }

    fn components(self, c: Rgba) -> [f32; 3] {
        if let Self::Lab(cache) | Self::Lch(cache) = self
            && let Some(v) = cache.get(c)
        {
            return v;
        }
        let rgb = [c.r, c.g, c.b].map(|x| x as f32 / 255.);
        let [r, g, b] = rgb;
        if self == Self::Srgb {
            return rgb;
        }
        if self == Self::Hsl {
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let d = max - min;
            let l = (max + min) / 2.;
            if d == 0. {
                return [0., l, 0.];
            }
            let h = if max == r {
                (g - b) / d
            } else if max == g {
                2. + (b - r) / d
            } else {
                4. + (r - g) / d
            };
            return [d / (1. - (2. * l - 1.).abs()), l, (60. * h).rem_euclid(360.)];
        }
        let linear = rgb.map(|v| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        if self == Self::LinearRgb {
            return linear;
        }
        let [r, g, b] = linear;
        if matches!(self, Self::Lab(_) | Self::Lch(_)) {
            // Linear sRGB to Bradford-adapted XYZ, relative to D50 white.
            let f = |t: f32| {
                if t > 216. / 24389. {
                    t.cbrt()
                } else {
                    (t * (24389. / 27.) + 16.) / 116.
                }
            };
            let x = f((0.43606573 * r + 0.38515148 * g + 0.14307846 * b) / 0.9642957);
            let y = f(0.22249319 * r + 0.71688706 * g + 0.06061979 * b);
            let z = f((0.01392392 * r + 0.09708132 * g + 0.71409935 * b) / 0.8251046);
            let light = 116. * y - 16.;
            let a = 500. * (x - y);
            let b = 200. * (y - z);
            return if matches!(self, Self::Lch(_)) {
                [light, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.)]
            } else {
                [light, a, b]
            };
        }
        // Linear sRGB -> LMS -> Oklab.
        let l = (0.41222146 * r + 0.53633255 * g + 0.051445995 * b).cbrt();
        let m = (0.2119035 * r + 0.6806995 * g + 0.10739696 * b).cbrt();
        let s = (0.08830246 * r + 0.28171885 * g + 0.6299787 * b).cbrt();
        let light = 0.21045426 * l + 0.7936178 * m - 0.004072047 * s;
        let a = 1.9779985 * l - 2.4285922 * m + 0.4505937 * s;
        let b = 0.025904037 * l + 0.78277177 * m - 0.80867577 * s;
        if self == Self::Oklch {
            [light, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.)]
        } else {
            [light, a, b]
        }
    }

    fn rgba(self, mut v: [f32; 3], alpha: u8) -> Rgba {
        if self == Self::Hsl {
            let (r, g, b) = hsl_to_rgb(v[2], v[0], v[1]);
            return Rgba::new(r, g, b, alpha);
        }
        if matches!(self, Self::Lab(_) | Self::Lch(_)) {
            let [light, mut a, mut b] = v;
            if matches!(self, Self::Lch(_)) {
                (a, b) = (a * b.to_radians().cos(), a * b.to_radians().sin());
            }
            let inv = |t: f32| {
                if t > 6. / 29. {
                    t.powi(3)
                } else {
                    (116. * t - 16.) * (27. / 24389.)
                }
            };
            let fy = (light + 16.) / 116.;
            let x = 0.9642957 * inv(fy + a / 500.);
            let y = inv(fy);
            let z = 0.8251046 * inv(fy - b / 200.);
            v = [
                3.134_136 * x - 1.6173863 * y - 0.49066195 * z,
                -0.9787955 * x + 1.9162545 * y + 0.03344273 * z,
                0.07195538 * x - 0.22897683 * y + 1.405386 * z,
            ];
        } else if matches!(self, Self::Oklab | Self::Oklch) {
            let [light, mut a, mut b] = v;
            if self == Self::Oklch {
                (a, b) = (a * b.to_radians().cos(), a * b.to_radians().sin())
            }
            let l = (light + 0.39633778 * a + 0.21580376 * b).powi(3);
            let m = (light - 0.105561346 * a - 0.06385417 * b).powi(3);
            let s = (light - 0.08948418 * a - 1.2914855 * b).powi(3);
            v = [
                4.0767417 * l - 3.3077116 * m + 0.23096994 * s,
                -1.268438 * l + 2.6097574 * m - 0.3413194 * s,
                -0.0041960863 * l - 0.7034186 * m + 1.7076147 * s,
            ];
        }
        if self != Self::Srgb {
            v = v.map(|x| {
                if x <= 0.0031308 {
                    x * 12.92
                } else {
                    1.055 * x.powf(1. / 2.4) - 0.055
                }
            })
        }
        let [r, g, b] = v.map(|x| (255. * x).round() as u8);
        Rgba::new(r, g, b, alpha)
    }

    pub fn mix(self, hue: Hue, a: Rgba, b: Rgba, t: f32) -> Rgba {
        let (channels, alpha) = self.mix_channels(hue, a, b, t);
        self.rgba(channels, alpha)
    }

    /// Two colours by their percentages (css-color-5 §2.1): their ratio mixes them, and what they
    /// lack of 100% together makes the mix that much more transparent.
    fn weighted(self, hue: Hue, (a, share_a): (Rgba, f32), (b, share_b): (Rgba, f32)) -> Rgba {
        let sum = share_a + share_b;
        let mut color = self.mix(hue, a, b, share_b / sum);
        color.a = (color.a as f32 * sum.min(1.)).round() as u8;
        color
    }

    fn mix_channels(self, hue: Hue, a: Rgba, b: Rgba, t: f32) -> ([f32; 3], u8) {
        let wa = (1. - t) * a.a as f32;
        let wb = t * b.a as f32;
        let alpha = wa + wb;
        if alpha == 0. {
            return ([0.; 3], 0);
        }
        let [x, y] = [self.components(a), self.components(b)];
        let mut v = std::array::from_fn(|i| (wa * x[i] + wb * y[i]) / alpha);
        if matches!(self, Self::Hsl | Self::Oklch | Self::Lch(_)) {
            let gray = |c: Rgba| c.r == c.g && c.g == c.b;
            let start = if gray(a) { y[2] } else { x[2] };
            let d = if gray(b) { 0. } else { y[2] - start };
            v[2] = start
                + t * match hue {
                    Hue::Longer if d > 0. && d < 180. => d - 360.,
                    Hue::Longer if d <= 0. && d > -180. => d + 360.,
                    Hue::Shorter if d > 180. => d - 360.,
                    Hue::Shorter if d < -180. => d + 360.,
                    Hue::Increasing if d < 0. => d + 360.,
                    Hue::Decreasing if d > 0. => d - 360.,
                    _ => d,
                }
        }
        if matches!(self, Self::Lch(_)) {
            v[2] = v[2].rem_euclid(360.);
        }
        (v, alpha.round() as u8)
    }
}

/// One specified `box-shadow` layer (css-backgrounds-3 §7.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxShadow {
    pub x: LengthSum,
    pub y: LengthSum,
    pub blur: LengthSum,
    pub spread: LengthSum,
    pub color: Color,
    pub inset: bool,
}

/// One computed `box-shadow` layer, lengths in CSS pixels; the colour may still be
/// `currentcolor`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComputedBoxShadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
    pub inset: bool,
}

impl BoxShadow {
    pub fn compute(&self, cx: &LengthContext<'_>) -> ComputedBoxShadow {
        ComputedBoxShadow {
            x: self.x.to_px(cx),
            y: self.y.to_px(cx),
            blur: self.blur.to_px(cx).max(0.0),
            spread: self.spread.to_px(cx),
            color: self.color,
            inset: self.inset,
        }
    }
}

/// `none` or a comma-separated list of `[inset? && <length>{2,4} && <color>?]`, the
/// first layer on top. A missing colour is `currentcolor`; a negative blur is invalid.
pub fn parse_box_shadow_list(input: &mut ValueParser<'_>) -> Option<Vec<BoxShadow>> {
    parse_shadow_list(input, false)
}

/// `text-shadow` (css-text-decor-3 §4): `none` or a comma-separated list of
/// `[<length>{2,3} && <color>?]`, the first layer on top.
pub fn parse_text_shadow_list(input: &mut ValueParser<'_>) -> Option<Vec<BoxShadow>> {
    parse_shadow_list(input, true)
}

fn parse_shadow_list(input: &mut ValueParser<'_>, text: bool) -> Option<Vec<BoxShadow>> {
    if input.keyword("none") {
        return Some(Vec::new());
    }
    let mut layers = Vec::new();
    loop {
        layers.push(parse_box_shadow_layer(input, text)?);
        if input.is_exhausted() {
            return Some(layers);
        }
        if !matches!(input.next_token()?, Token::Comma) {
            return None;
        }
    }
}

fn parse_box_shadow_layer(input: &mut ValueParser<'_>, text: bool) -> Option<BoxShadow> {
    let (mut inset, mut color, mut lengths) = (false, None, Vec::new());
    let most = if text { 3 } else { 4 };
    loop {
        if !text && !inset && input.keyword("inset") {
            inset = true;
            continue;
        }
        if lengths.is_empty() {
            while lengths.len() < most {
                match input.length_sum() {
                    Some(length) => lengths.push(length),
                    None => break,
                }
            }
            if !lengths.is_empty() {
                continue;
            }
        }
        if color.is_none()
            && let Some(c) = input.attempt(|p| p.color())
        {
            color = Some(c);
            continue;
        }
        break;
    }
    if lengths.len() < 2 || lengths.get(2).is_some_and(|blur| blur.is_negative_literal()) {
        return None;
    }
    let zero = LengthSum::from(Length::px(0.0));
    Some(BoxShadow {
        x: lengths[0],
        y: lengths[1],
        blur: lengths.get(2).copied().unwrap_or(zero),
        spread: lengths.get(3).copied().unwrap_or(zero),
        color: color.unwrap_or(Color::CurrentColor),
        inset,
    })
}
