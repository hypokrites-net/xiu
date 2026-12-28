//! CSS transforms (css-transforms-1, and the 3D functions of css-transforms-2 as their
//! projection onto the page: there is no `perspective` property and no 3D rendering context).

use crate::ComputedValues;
use crate::syntax::{ComponentValue, Token};
use crate::values::{
    CalcUnit, ComputedLength, Length, LengthContext, LengthPercentage, LengthSum, ValueParser, angle_unit,
};

/// Rows of a 4x4 matrix that multiplies column vectors.
type Matrix = [[f64; 4]; 4];

const IDENTITY: Matrix = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.], [0., 0., 0., 1.]];

/// One `<transform-function>`: `P` is a length or percentage, `L` a length. Only
/// translations and `perspective()` carry lengths; everything else is a plain matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TransformFunction<P = ComputedLength, L = f32> {
    Translate(P, P, L),
    /// `perspective()`, `None` for `none`.
    Perspective(Option<L>),
    Matrix(Matrix),
}

/// The functions of `transform`, or the one a `translate`, `rotate` or `scale` stands for;
/// empty for `none`.
pub(crate) type SpecifiedTransform = Vec<TransformFunction<LengthPercentage, LengthSum>>;
pub(crate) type SpecifiedOrigin = (LengthPercentage, LengthPercentage, LengthSum);

/// The computed `transform-origin`, from the top left of the border box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformOrigin {
    pub x: ComputedLength,
    pub y: ComputedLength,
    pub z: f32,
}

impl TransformOrigin {
    pub const CENTER: TransformOrigin = TransformOrigin {
        x: ComputedLength::Percent(0.5),
        y: ComputedLength::Percent(0.5),
        z: 0.,
    };
}

/// `transform-box` (css-transforms-1 §8): the box `transform-origin` and percentages refer to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransformBox {
    ContentBox,
    BorderBox,
    FillBox,
    StrokeBox,
    ViewBox,
}

impl TransformBox {
    pub(crate) fn word(self) -> &'static str {
        match self {
            TransformBox::ContentBox => "content-box",
            TransformBox::BorderBox => "border-box",
            TransformBox::FillBox => "fill-box",
            TransformBox::StrokeBox => "stroke-box",
            TransformBox::ViewBox => "view-box",
        }
    }

    /// Whether the reference box of a CSS box is its content box; it is the border box
    /// otherwise.
    pub fn is_content_box(self) -> bool {
        matches!(self, TransformBox::ContentBox | TransformBox::FillBox)
    }
}

/// What `will-change` promises, as far as it changes painting or layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WillChange {
    /// A property that makes a backdrop root.
    pub backdrop_root: bool,
    /// A transform property: the box is a stacking context and contains its absolutely
    /// positioned and fixed descendants, as if it were transformed.
    pub transform: bool,
}

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..4).map(|k| a[r][k] * b[k][c]).sum()))
}

fn determinant(m: &Matrix) -> f64 {
    let minor = |a: usize, b: usize, r: usize| m[r][a] * m[r + 1][b] - m[r][b] * m[r + 1][a];
    // Laplace expansion along the first two rows
    [
        (0, 1, 2, 3, 1.),
        (0, 2, 1, 3, -1.),
        (0, 3, 1, 2, 1.),
        (1, 2, 0, 3, 1.),
        (1, 3, 0, 2, -1.),
        (2, 3, 0, 1, 1.),
    ]
    .iter()
    .map(|&(a, b, c, d, sign)| sign * minor(a, b, 0) * minor(c, d, 2))
    .sum()
}

fn translation(x: f64, y: f64, z: f64) -> Matrix {
    let mut m = IDENTITY;
    (m[0][3], m[1][3], m[2][3]) = (x, y, z);
    m
}

fn scaling(x: f64, y: f64, z: f64) -> Matrix {
    let mut m = IDENTITY;
    (m[0][0], m[1][1], m[2][2]) = (x, y, z);
    m
}

/// A turn by `degrees` about the axis (`x`, `y`, `z`); no turn about the zero vector.
fn rotation(x: f64, y: f64, z: f64, degrees: f64) -> Matrix {
    // Normalize the magnitude first so squaring the components cannot overflow or underflow.
    let scale = x.abs().max(y.abs()).max(z.abs());
    if scale == 0. || ![x, y, z].into_iter().all(f64::is_finite) {
        return IDENTITY;
    }
    let [x, y, z] = [x, y, z].map(|v| v / scale);
    let length = (x * x + y * y + z * z).sqrt();
    let axis = [x / length, y / length, z / length];
    let [x, y, z] = axis;
    // quarter turns are exact, so an upright box stays upright
    let exact = |v: f64| if (v - v.round()).abs() < 1e-12 { v.round() } else { v };
    let (s, c) = degrees.rem_euclid(360.).to_radians().sin_cos();
    let (s, c) = (exact(s), exact(c));
    let cross = [[0., -z, y], [z, 0., -x], [-y, x, 0.]];
    let mut m = IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = IDENTITY[i][j] * c + (1. - c) * axis[i] * axis[j] + s * cross[i][j];
        }
    }
    m
}

fn comma(p: &mut ValueParser<'_>) -> Option<()> {
    p.attempt(|p| matches!(p.next_token()?, Token::Comma).then_some(()))
}

/// An `<angle>`, in degrees.
pub(crate) fn angle(p: &mut ValueParser<'_>) -> Option<f64> {
    if let Some((value, unit)) = p.calc() {
        return (unit == CalcUnit::Angle).then_some(value);
    }
    p.attempt(|p| match p.next_token()? {
        Token::Dimension { value, unit, .. } => Some(value * angle_unit(unit)?),
        _ => None,
    })
}

/// An `<angle>` or, in a transform function only, `0`.
fn degrees(p: &mut ValueParser<'_>) -> Option<f64> {
    angle(p).or_else(|| p.number().filter(|&n| n == 0.).map(|_| 0.))
}

/// `count` comma-separated values, or as few as `least`.
fn list(
    p: &mut ValueParser<'_>,
    least: usize,
    count: usize,
    one: fn(&mut ValueParser<'_>) -> Option<f64>,
) -> Option<Vec<f64>> {
    let mut values = vec![one(p)?];
    while values.len() < count && comma(p).is_some() {
        values.push(one(p)?);
    }
    (values.len() >= least).then_some(values)
}

fn number(p: &mut ValueParser<'_>) -> Option<f64> {
    if let Some((value, unit)) = p.calc() {
        return (unit == CalcUnit::Number).then_some(value);
    }
    p.attempt(|p| match p.next_token()? {
        Token::Number { value, .. } => Some(*value),
        _ => None,
    })
}

/// A scale factor: a number or a percentage.
fn factor(p: &mut ValueParser<'_>) -> Option<f64> {
    if let Some((value, unit)) = p.calc() {
        return matches!(unit, CalcUnit::Number | CalcUnit::Percentage).then_some(value);
    }
    p.attempt(|p| match p.next_token()? {
        Token::Number { value, .. } => Some(*value),
        Token::Percentage(value) => Some(value / 100.),
        _ => None,
    })
}

fn function(name: &str, p: &mut ValueParser<'_>) -> Option<TransformFunction<LengthPercentage, LengthSum>> {
    use TransformFunction::{Perspective, Translate};
    let zero = LengthPercentage::Length(Length::px(0.));
    let none = LengthSum::from(Length::px(0.));
    let skew = |x: f64, y: f64| {
        let mut m = IDENTITY;
        (m[0][1], m[1][0]) = (x.to_radians().tan(), y.to_radians().tan());
        m
    };
    let matrix = match name {
        "translate" => {
            let x = p.length_percentage()?;
            let y = if comma(p).is_some() {
                p.length_percentage()?
            } else {
                zero
            };
            return Some(Translate(x, y, none));
        }
        "translatex" => return Some(Translate(p.length_percentage()?, zero, none)),
        "translatey" => return Some(Translate(zero, p.length_percentage()?, none)),
        "translatez" => return Some(Translate(zero, zero, p.length_sum()?)),
        "translate3d" => {
            let x = p.length_percentage()?;
            comma(p)?;
            let y = p.length_percentage()?;
            comma(p)?;
            return Some(Translate(x, y, p.length_sum()?));
        }
        "perspective" => {
            if p.keyword("none") {
                return Some(Perspective(None));
            }
            return p
                .length_sum()
                .filter(|l| !l.is_negative_literal())
                .map(|l| Perspective(Some(l)));
        }
        "rotate" | "rotatez" => rotation(0., 0., 1., degrees(p)?),
        "rotatex" => rotation(1., 0., 0., degrees(p)?),
        "rotatey" => rotation(0., 1., 0., degrees(p)?),
        "rotate3d" => {
            let axis = list(p, 3, 3, number)?;
            comma(p)?;
            rotation(axis[0], axis[1], axis[2], degrees(p)?)
        }
        "scale" => {
            let s = list(p, 1, 2, factor)?;
            scaling(s[0], *s.get(1).unwrap_or(&s[0]), 1.)
        }
        "scalex" => scaling(factor(p)?, 1., 1.),
        "scaley" => scaling(1., factor(p)?, 1.),
        "scalez" => scaling(1., 1., factor(p)?),
        "scale3d" => {
            let s = list(p, 3, 3, factor)?;
            scaling(s[0], s[1], s[2])
        }
        "skew" => {
            let a = list(p, 1, 2, degrees)?;
            skew(a[0], *a.get(1).unwrap_or(&0.))
        }
        "skewx" => skew(degrees(p)?, 0.),
        "skewy" => skew(0., degrees(p)?),
        "matrix" => {
            let v = list(p, 6, 6, number)?;
            let mut m = IDENTITY;
            (m[0][0], m[1][0], m[0][1], m[1][1], m[0][3], m[1][3]) = (v[0], v[1], v[2], v[3], v[4], v[5]);
            m
        }
        "matrix3d" => {
            let v = list(p, 16, 16, number)?;
            std::array::from_fn(|r| std::array::from_fn(|c| v[c * 4 + r]))
        }
        _ => return None,
    };
    Some(TransformFunction::Matrix(matrix))
}

/// `transform`: `none` (an empty list) or one or more functions.
pub(crate) fn parse_transform(input: &mut ValueParser<'_>) -> Option<SpecifiedTransform> {
    if input.keyword("none") {
        return Some(Vec::new());
    }
    let mut functions = Vec::new();
    while let Some(value) = input.next_value() {
        let ComponentValue::Function { name, args } = value else {
            return None;
        };
        let mut p = ValueParser::new(args);
        functions.push(function(&name.to_ascii_lowercase(), &mut p)?);
        if !p.is_exhausted() {
            return None;
        }
    }
    (!functions.is_empty()).then_some(functions)
}

/// The `transform` attribute of an SVG element (css-transforms-1 §7): functions of plain
/// numbers, in user units and degrees, apart by white space or one comma. They become the
/// one matrix they stand for; `none` and a blank value are no transform.
pub(crate) fn parse_svg_transform(value: &str) -> Option<SpecifiedTransform> {
    fn space(s: &str) -> &str {
        s.trim_start_matches(|c: char| c.is_ascii_whitespace())
    }
    /// What follows optional white space and one comma, and whether there was a comma.
    fn separator(s: &str) -> (&str, bool) {
        let s = space(s);
        s.strip_prefix(',').map_or((s, false), |rest| (space(rest), true))
    }
    fn number(s: &str) -> Option<(f64, &str)> {
        let digits = |at: usize| at + s[at..].bytes().take_while(u8::is_ascii_digit).count();
        let sign = |at: usize| at + usize::from(s[at..].starts_with(['+', '-']));
        let whole = digits(sign(0));
        let mut end = whole;
        let mut any = whole > sign(0);
        if s[end..].starts_with('.') && digits(end + 1) > end + 1 {
            end = digits(end + 1);
            any = true;
        }
        if !any {
            return None;
        }
        if s[end..].starts_with(['e', 'E']) {
            let start = sign(end + 1);
            if digits(start) > start {
                end = digits(start);
            }
        }
        let n: f64 = s[..end].parse().ok()?;
        n.is_finite().then_some((n, &s[end..]))
    }
    let mut rest = space(value);
    if rest.is_empty() || rest.trim_end().eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    let mut matrix = IDENTITY;
    loop {
        let (name, args) = rest.split_once('(')?;
        let mut args = space(args);
        let mut n = Vec::with_capacity(6);
        while let Some((value, after)) = number(args) {
            if n.len() == 6 {
                return None;
            }
            n.push(value);
            let (next, comma) = separator(after);
            if comma && next.starts_with(')') {
                return None;
            }
            args = next;
        }
        let after = args.strip_prefix(')')?;
        let tan = |degrees: f64| degrees.to_radians().tan();
        let mut m = IDENTITY;
        match (name.trim_end(), n.as_slice()) {
            ("translate", &[x]) => m = translation(x, 0., 0.),
            ("translate", &[x, y]) => m = translation(x, y, 0.),
            ("scale", &[s]) => m = scaling(s, s, 1.),
            ("scale", &[x, y]) => m = scaling(x, y, 1.),
            ("rotate", &[a]) => m = rotation(0., 0., 1., a),
            ("rotate", &[a, x, y]) => {
                m = multiply(&translation(x, y, 0.), &rotation(0., 0., 1., a));
                m = multiply(&m, &translation(-x, -y, 0.));
            }
            ("skewX", &[a]) => m[0][1] = tan(a),
            ("skewY", &[a]) => m[1][0] = tan(a),
            ("matrix", &[a, b, c, d, e, f]) => {
                (m[0][0], m[1][0], m[0][1], m[1][1], m[0][3], m[1][3]) = (a, b, c, d, e, f);
            }
            _ => return None,
        }
        matrix = multiply(&matrix, &m);
        let (next, comma) = separator(after);
        if next.is_empty() {
            let finite = matrix.iter().flatten().all(|v| v.is_finite());
            return (finite && !comma).then(|| vec![TransformFunction::Matrix(matrix)]);
        }
        rest = next;
    }
}

/// `translate`: `none` or one or two lengths or percentages, then a length along z.
pub(crate) fn parse_translate(input: &mut ValueParser<'_>) -> Option<SpecifiedTransform> {
    if input.keyword("none") {
        return Some(Vec::new());
    }
    let zero = Length::px(0.);
    let x = input.length_percentage()?;
    let (y, z) = match input.length_percentage() {
        Some(y) => (y, input.length_sum()),
        None => (LengthPercentage::Length(zero), None),
    };
    Some(vec![TransformFunction::Translate(x, y, z.unwrap_or(zero.into()))])
}

/// `rotate`: `none` or an angle, before or after it the axis (`x`, `y`, `z` or a vector).
pub(crate) fn parse_rotate(input: &mut ValueParser<'_>) -> Option<SpecifiedTransform> {
    if input.keyword("none") {
        return Some(Vec::new());
    }
    let axis = |p: &mut ValueParser<'_>| {
        p.attempt(|p| match p.ident()?.as_str() {
            "x" => Some([1., 0., 0.]),
            "y" => Some([0., 1., 0.]),
            "z" => Some([0., 0., 1.]),
            _ => None,
        })
        .or_else(|| p.attempt(|p| Some([number(p)?, number(p)?, number(p)?])))
    };
    let first = axis(input);
    let by = angle(input)?;
    let [x, y, z] = first.or_else(|| axis(input)).unwrap_or([0., 0., 1.]);
    Some(vec![TransformFunction::Matrix(rotation(x, y, z, by))])
}

/// `scale`: `none` or one to three factors, y taking x's when it is left out.
pub(crate) fn parse_scale(input: &mut ValueParser<'_>) -> Option<SpecifiedTransform> {
    if input.keyword("none") {
        return Some(Vec::new());
    }
    let x = factor(input)?;
    let y = input.attempt(factor);
    let z = y.and_then(|_| input.attempt(factor));
    let matrix = scaling(x, y.unwrap_or(x), z.unwrap_or(1.));
    Some(vec![TransformFunction::Matrix(matrix)])
}

pub(crate) fn parse_transform_box(input: &mut ValueParser<'_>) -> Option<TransformBox> {
    Some(match input.ident()?.as_str() {
        "content-box" => TransformBox::ContentBox,
        "border-box" => TransformBox::BorderBox,
        "fill-box" => TransformBox::FillBox,
        "stroke-box" => TransformBox::StrokeBox,
        "view-box" => TransformBox::ViewBox,
        _ => return None,
    })
}

pub(crate) fn compute_transform(functions: &SpecifiedTransform, cx: &LengthContext<'_>) -> Vec<TransformFunction> {
    use TransformFunction::{Matrix, Perspective, Translate};
    functions
        .iter()
        .map(|f| match *f {
            Translate(x, y, z) => Translate(x.compute(cx), y.compute(cx), z.to_px(cx)),
            Perspective(d) => Perspective(d.map(|d| d.to_px(cx).max(0.))),
            Matrix(m) => Matrix(m),
        })
        .collect()
}

/// `transform-origin`: one or two positions (a keyword may name its axis, in either
/// order), then a length along z.
pub(crate) fn parse_transform_origin(input: &mut ValueParser<'_>) -> Option<SpecifiedOrigin> {
    #[derive(Clone, Copy, PartialEq)]
    enum Axis {
        X,
        Y,
        Either,
    }
    let position = |p: &mut ValueParser<'_>| {
        if let Some(v) = p.length_percentage() {
            return Some((None, v));
        }
        p.attempt(|p| {
            let (axis, at) = match p.ident()?.as_str() {
                "left" => (Axis::X, 0.),
                "right" => (Axis::X, 1.),
                "top" => (Axis::Y, 0.),
                "bottom" => (Axis::Y, 1.),
                "center" => (Axis::Either, 0.5),
                _ => return None,
            };
            Some((Some(axis), LengthPercentage::Percentage(at)))
        })
    };
    let center = LengthPercentage::Percentage(0.5);
    let (first, a) = position(input)?;
    let Some((second, b)) = position(input) else {
        let zero = Length::px(0.).into();
        return Some(if first == Some(Axis::Y) {
            (center, a, zero)
        } else {
            (a, center, zero)
        });
    };
    let (x, y) = if first == Some(Axis::Y) || second == Some(Axis::X) {
        // a length or percentage is always x first, so only keywords may swap
        if first.is_none() || second.is_none() || first == Some(Axis::X) || second == Some(Axis::Y) {
            return None;
        }
        (b, a)
    } else {
        (a, b)
    };
    Some((x, y, input.length_sum().unwrap_or(Length::px(0.).into())))
}

pub(crate) fn compute_transform_origin(&(x, y, z): &SpecifiedOrigin, cx: &LengthContext<'_>) -> TransformOrigin {
    TransformOrigin {
        x: x.compute(cx),
        y: y.compute(cx),
        z: z.to_px(cx),
    }
}

pub(crate) fn parse_will_change(input: &mut ValueParser<'_>) -> Option<WillChange> {
    let mut will = WillChange::default();
    if input.keyword("auto") {
        return Some(will);
    }
    loop {
        match input.ident()?.as_str() {
            "auto" | "will-change" | "none" | "all" | "default" | "initial" | "inherit" | "unset" | "revert"
            | "revert-layer" | "revert-rule" => return None,
            "opacity" | "filter" | "backdrop-filter" | "mix-blend-mode" | "clip-path" | "mask" | "mask-image"
            | "mask-border" => will.backdrop_root = true,
            "transform" | "translate" | "rotate" | "scale" | "perspective" => will.transform = true,
            _ => {}
        }
        if comma(input).is_none() {
            return Some(will);
        }
    }
}

/// The functions one after the other, for a box of this size.
fn product<'a>(functions: impl Iterator<Item = &'a TransformFunction>, width: f32, height: f32) -> Matrix {
    let length = |l: ComputedLength, basis: f32| f64::from(l.resolve(Some(basis)));
    functions.fold(IDENTITY, |m, f| {
        let next = match *f {
            TransformFunction::Translate(x, y, z) => translation(length(x, width), length(y, height), z.into()),
            TransformFunction::Perspective(None) => return m,
            TransformFunction::Perspective(Some(d)) => {
                let mut m = IDENTITY;
                // css-transforms-2 §5.1: a depth below 1px counts as 1px
                m[3][2] = -1. / f64::from(d.max(1.));
                m
            }
            TransformFunction::Matrix(m) => m,
        };
        multiply(&m, &next)
    })
}

impl ComputedValues {
    /// Whether `transform`, `translate`, `rotate` or `scale` is anything but `none`,
    /// identity functions included.
    pub fn is_transformed(&self) -> bool {
        self.transform_functions().next().is_some()
    }

    /// The matrix of `transform` alone, about the origin of a box of this size; `None` when it is
    /// `none`.
    pub fn transform_only(&self, width: f32, height: f32) -> Option<[[f64; 4]; 4]> {
        (!self.transform.is_empty()).then(|| product(self.transform.iter(), width, height))
    }

    /// The transform functions in the order they apply (css-transforms-2 §6): `translate`,
    /// `rotate`, `scale`, then those of `transform`.
    fn transform_functions(&self) -> impl Iterator<Item = &TransformFunction> {
        [&self.translate, &self.rotate, &self.scale, &self.transform]
            .into_iter()
            .flatten()
    }

    /// The transform about the `transform-origin` of a box whose reference box
    /// (`transform-box`) is `width` by `height`, in coordinates from that box's top left, as `[a, b, c, d, e, f]` (x' = a x + c y + e,
    /// y' = b x + d y + f). 3D functions are projected flat; what `perspective()` would
    /// foreshorten within the box is left out. All zero when nothing of the box shows.
    pub fn transform_matrix(&self, width: f32, height: f32) -> [f64; 6] {
        let length = |l: ComputedLength, basis: f32| f64::from(l.resolve(Some(basis)));
        let origin = &self.transform_origin;
        let (x, y, z) = (length(origin.x, width), length(origin.y, height), f64::from(origin.z));
        let mut m = multiply(
            &translation(x, y, z),
            &product(self.transform_functions(), width, height),
        );
        m = multiply(&m, &translation(-x, -y, -z));
        let w = m[3][3];
        // at or behind the viewer, or flattened along any axis, z included: nothing is shown
        // (css-transforms-1 §3)
        if w <= 0. || determinant(&m) == 0. {
            return [0.; 6];
        }
        [m[0][0], m[1][0], m[0][1], m[1][1], m[0][3], m[1][3]].map(|v| v / w)
    }
}
