//! The property registry: every longhand in one list ([`LonghandId`]), with its name,
//! whether it inherits, its initial value, how its value parses and how it computes;
//! shorthands expand to longhands; custom properties and `var()`.
//!
//! A property is added by adding one line to the `longhands!` list below (and a field
//! appears in [`ComputedValues`]), its parse and compute functions, and its tests. The initial set:
//! display, the box model (margins, padding, borders, sizes, box-sizing), colours, fonts,
//! `text-align`, `white-space`, `visibility` and `opacity`.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use lhtml_dom::QuirksMode;

use crate::syntax::{ComponentValue, Token};
use crate::transform::{
    SpecifiedOrigin, SpecifiedTransform, TransformBox, TransformFunction, TransformOrigin, WillChange,
    compute_transform, compute_transform_origin, parse_rotate, parse_scale, parse_transform, parse_transform_box,
    parse_transform_origin, parse_translate, parse_will_change,
};
use crate::values::LengthSum;
use crate::values::{
    Color, ComputedLength, ComputedLengthOrAuto, ComputedLengthOrNone, Length, LengthContext, LengthPercentage,
    LengthPercentageOrAuto, LengthPercentageOrNone, MAX_FONT_SIZE, Part, Rgba, Said, ValueParser, clamp_length,
};

/// The initial `font-size`: `medium`, the user's default (16px until preferences reach it).
pub const MEDIUM_FONT_SIZE: f32 = 16.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Content<T> {
    Text(Arc<str>),
    Image(T),
    Items(Arc<[ContentItem]>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContentItem {
    Text(Arc<str>),
    /// `attr(<name>, <string>?)` (css-values-5 §7.7): the fallback stands in for a
    /// missing attribute.
    Attr(String, Option<Arc<str>>),
    Counter(CounterExpression),
    OpenQuote,
    CloseQuote,
    NoOpenQuote,
    NoCloseQuote,
}

pub type QuotePairs = Arc<[(String, String)]>;

pub(crate) fn auto_quotes() -> QuotePairs {
    static DEFAULT: OnceLock<QuotePairs> = OnceLock::new();
    DEFAULT
        .get_or_init(|| Arc::from([("“".into(), "”".into()), ("‘".into(), "’".into())]))
        .clone()
}

/// A single CSS image. Sheet parsing replaces the temporary spelling with a
/// shared slot before retaining the declaration. Only the loader can supply
/// an image for that slot after its normal resource checks.
#[derive(Clone, Debug, PartialEq)]
pub enum BackgroundImage {
    ContextGradient(Arc<ComponentValue>),
    Gradient(Arc<crate::values::Gradient<LengthPercentage>>),
    None,
    Url(String),
    Slot(Arc<OnceLock<usize>>),
    /// `image()` with one or more sources and an optional colour. The sheet
    /// fills `slots` from `urls`; paint uses the first slot that loaded.
    ImageFn(ImageFunction),
}

/// Sources and colour of `image()`, before and after the sheet binds slots.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageFunction {
    pub(crate) urls: Arc<[String]>,
    pub(crate) slots: Arc<[Arc<OnceLock<usize>>]>,
    pub(crate) color: Option<Color>,
    /// `ltr` or `rtl` when the function named a direction. The picture is not
    /// flipped here (css-images-4 would, when it differs from the element).
    #[allow(dead_code)]
    pub(crate) tag: Option<Direction>,
}

impl BackgroundImage {
    pub fn urls(&self) -> &[String] {
        match self {
            Self::Url(url) => std::slice::from_ref(url),
            Self::ImageFn(image) => &image.urls,
            _ => &[],
        }
    }

    pub(crate) fn bind_slots(&mut self, lookup: impl Fn(&str) -> Option<Arc<OnceLock<usize>>>) {
        match self {
            Self::Url(url) => {
                *self = lookup(url).map(Self::Slot).unwrap_or(Self::None);
            }
            Self::ImageFn(image) => {
                image.slots = image.urls.iter().filter_map(|url| lookup(url)).collect();
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundClip {
    Box(VisualBox),
    Text,
    BorderArea,
}

/// Nonempty lists cycle independently, including across empty image slots.
#[derive(Clone, Debug, PartialEq)]
pub struct Layers<T>(pub(crate) Arc<[T]>);
impl<T> Layers<T> {
    fn one(value: T) -> Self {
        Self(Arc::from([value]))
    }
    pub fn at(&self, i: usize) -> &T {
        &self.0[i % self.0.len()]
    }
}
impl Layers<[ComputedLength; 2]> {
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut ComputedLength> {
        Arc::make_mut(&mut self.0).iter_mut().flatten()
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum BackgroundSource {
    Image(usize, f32),
    /// Several `image()` sources, then a colour with no natural size.
    Fallbacks {
        slots: Arc<[usize]>,
        density: f32,
        color: Option<Arc<crate::values::Gradient<ComputedLength>>>,
    },
    Gradient(Arc<crate::values::Gradient<ComputedLength>>),
    ContextGradient(Arc<ComponentValue>),
}
pub type BackgroundLayers = Layers<Option<BackgroundSource>>;
impl BackgroundLayers {
    pub fn is_some(&self) -> bool {
        self.0.iter().any(Option::is_some)
    }
    pub fn indices(&self) -> std::ops::Range<usize> {
        0..self.0.len()
    }
}

// The sheet binds one URL per declaration. Keep each URL exposed to that
// pass, then link the admitted slots before choosing the cascade winner.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageSequence {
    density: f32,
    index: usize,
    slots: Arc<[LayerSlot]>,
}
#[derive(Clone, Debug, PartialEq)]
struct LayerSlot {
    density: f32,
    source: OnceLock<BackgroundImage>,
}
type SpecifiedImage = (BackgroundImage, ImageSequence);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundAttachment {
    Scroll,
    Fixed,
    Local,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatMode {
    Repeat,
    NoRepeat,
    Round,
    Space,
}
/// What `contain` turns on: layout or paint containment, which isolate the box
/// (`any`), and paint containment, which also clips like `overflow: clip`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Containment {
    pub any: bool,
    pub paint: bool,
    /// Size containment (`size`, `strict`): the box sizes as if empty (css-contain-2 §3.1).
    pub size: bool,
    /// Inline-size containment: only its inline size ignores its contents.
    pub inline_size: bool,
}
impl Containment {
    pub const NONE: Self = Self {
        any: false,
        paint: false,
        size: false,
        inline_size: false,
    };
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackgroundRepeat {
    pub x: RepeatMode,
    pub y: RepeatMode,
}

impl BackgroundRepeat {
    const BOTH: Self = Self {
        x: RepeatMode::Repeat,
        y: RepeatMode::Repeat,
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundSize<T> {
    Contain,
    Cover,
    Explicit([T; 2]),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectFit {
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
}

/// `object-view-box` (css-images-5 §5.4): `none` or a `<basic-shape-rect>`.
/// Percentages resolve against the element's natural width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ObjectViewBox<T = ComputedLength> {
    None,
    /// `inset()`: top, right, bottom, left.
    Inset([T; 4]),
    /// `rect()`: top, right, bottom, left; `None` is `auto`.
    Rect([Option<T>; 4]),
    /// `xywh()`: x, y, width, height.
    Xywh([T; 4]),
}

impl ObjectViewBox {
    /// The view box in CSS pixels against `natural`, or `None` when the property
    /// counts as `none` (no natural size, or a box with no area).
    pub fn resolve(self, natural: (f32, f32)) -> Option<(f32, f32, f32, f32)> {
        let (nw, nh) = natural;
        if nw <= 0. || nh <= 0. {
            return None;
        }
        let (x, y, w, h) = match self {
            Self::None => return None,
            Self::Inset([top, right, bottom, left]) => {
                let x = left.resolve(Some(nw));
                let y = top.resolve(Some(nh));
                (
                    x,
                    y,
                    nw - right.resolve(Some(nw)) - x,
                    nh - bottom.resolve(Some(nh)) - y,
                )
            }
            Self::Rect([top, right, bottom, left]) => {
                let x = left.map_or(0., |v| v.resolve(Some(nw)));
                let y = top.map_or(0., |v| v.resolve(Some(nh)));
                let right = right.map_or(nw, |v| v.resolve(Some(nw)));
                let bottom = bottom.map_or(nh, |v| v.resolve(Some(nh)));
                (x, y, right - x, bottom - y)
            }
            Self::Xywh([x, y, w, h]) => (
                x.resolve(Some(nw)),
                y.resolve(Some(nh)),
                w.resolve(Some(nw)),
                h.resolve(Some(nh)),
            ),
        };
        (w > 0. && h > 0.).then_some((x, y, w, h))
    }
}

/// `clip-path` (css-masking-1 §5): `none` or a basic shape and/or a geometry box.
/// `url()` is not read. Percentages resolve against the reference box when painted.
#[derive(Clone, Debug, PartialEq)]
pub enum ClipPath<S = BasicShape> {
    None,
    Clip { geometry: GeometryBox, shape: Option<S> },
}

impl<S> ClipPath<S> {
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}

/// `border-shape` with one shape (css-borders-4): it cuts the box's background. The border is
/// not drawn along it, and the form with two shapes is not read.
#[derive(Clone, Debug, PartialEq)]
pub struct BorderShape<S = BasicShape> {
    pub shape: S,
    pub geometry: GeometryBox,
}

/// `<geometry-box>` values `clip-path` and `border-shape` use as the reference box
/// (css-masking-1, css-borders-4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GeometryBox {
    #[default]
    BorderBox,
    PaddingBox,
    ContentBox,
    MarginBox,
    /// The middle of the border's width on each side.
    HalfBorderBox,
}

/// A `<basic-shape>` as written. `rect()` and `xywh()` are `inset()` once computed
/// (css-shapes-1 §3).
#[derive(Clone, Debug, PartialEq)]
pub enum SpecifiedShape {
    Shape(BasicShape<LengthPercentage>),
    /// The edges' distances from the top and the left: top, right, bottom, left; `None` for `auto`,
    /// the reference box's own edge.
    Rect {
        edges: [Option<LengthPercentage>; 4],
        round: Option<[[LengthPercentage; 2]; 4]>,
    },
    /// The left and top edge, the width and the height.
    Xywh {
        place: [LengthPercentage; 4],
        round: Option<[[LengthPercentage; 2]; 4]>,
    },
}

/// A `<basic-shape>` `clip-path` accepts (css-shapes-1 §3).
#[derive(Clone, Debug, PartialEq)]
pub enum BasicShape<T = ComputedLength> {
    Inset {
        edges: [T; 4],
        /// Top-left, top-right, bottom-right, bottom-left; each (horizontal, vertical).
        round: Option<[[T; 2]; 4]>,
    },
    Circle {
        radius: ShapeRadius<T>,
        position: [T; 2],
    },
    Ellipse {
        rx: ShapeRadius<T>,
        ry: ShapeRadius<T>,
        position: [T; 2],
    },
    Polygon {
        fill: FillRule,
        points: Arc<[[T; 2]]>,
    },
}

/// `closest-side` | `farthest-side` | `<length-percentage>` (css-shapes-1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeRadius<T = ComputedLength> {
    ClosestSide,
    FarthestSide,
    Length(T),
}

/// `nonzero` | `evenodd` (css-shapes-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

// ---- keyword types ----

/// `display` (CSS Display 3), as the keywords the engine knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Display {
    None,
    Contents,
    Block,
    Inline,
    InlineBlock,
    RubyText,
    FlowRoot,
    ListItem,
    Table,
    InlineTable,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableRow,
    TableCell,
    TableColumnGroup,
    TableColumn,
    TableCaption,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    GridLanes,
    InlineGridLanes,
    /// The legacy boxes, only as specified: which box they compute to depends on
    /// `-webkit-box-orient`.
    WebkitBox,
    WebkitInlineBox,
}

impl Display {
    /// Whether the box is inline-level (it sits in a line).
    pub fn is_inline_level(self) -> bool {
        matches!(
            self,
            Display::Inline
                | Display::InlineBlock
                | Display::RubyText
                | Display::InlineTable
                | Display::InlineFlex
                | Display::InlineGrid
                | Display::InlineGridLanes
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Float {
    None,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Clear {
    None,
    Left,
    Right,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

impl Position {
    /// Absolute positioning includes fixed positioning (CSS 2.2 §9.6).
    pub fn is_absolute(self) -> bool {
        matches!(self, Self::Absolute | Self::Fixed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BorderStyle {
    None,
    Hidden,
    Dotted,
    Dashed,
    Solid,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}

/// `scrollbar-width` (css-scrollbars-1 §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollbarWidth {
    Auto,
    Thin,
    None,
}

/// `scroll-marker-group` (css-overflow-5 §3.1): where a scroll container's
/// `::scroll-marker-group` box goes, if anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollMarkerGroup {
    None,
    Before,
    After,
}

/// `break-before` / `break-after` (css-break-3 §3.1): whether a break between boxes
/// is forced, avoided or left to the fragmentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BreakBetween {
    Auto,
    Avoid,
    /// `page`, `left`, `right`, `recto`, `verso`, `always`, `all` and `column`: a
    /// column break in a multi-column container (a page break breaks its columns too).
    Forced,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableLayout {
    Auto,
    Fixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BorderCollapse {
    Separate,
    Collapse,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontStyle {
    Normal,
    Italic,
    Oblique,
    ObliqueAngle(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontVariantCaps {
    Normal,
    SmallCaps,
    AllSmallCaps,
    PetiteCaps,
    AllPetiteCaps,
    Unicase,
    TitlingCaps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontOpticalSizing {
    Auto,
    None,
}

/// Low-level OpenType coordinates, keyed by case-sensitive, four-byte axis tags.
pub type FontVariationSettings = Arc<BTreeMap<[u8; 4], f32>>;

/// `font-variant-numeric` figure group (CSS Fonts 4 §2.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumericFigure {
    LiningNums,
    OldstyleNums,
}

/// `font-variant-numeric` spacing group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumericSpacing {
    ProportionalNums,
    TabularNums,
}

/// `font-variant-numeric` fraction group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumericFraction {
    DiagonalFractions,
    StackedFractions,
}

/// `font-variant-numeric`: at most one value per group, plus `ordinal` and
/// `slashed-zero`. `NORMAL` is the initial value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct FontVariantNumeric {
    pub figure: Option<NumericFigure>,
    pub spacing: Option<NumericSpacing>,
    pub fraction: Option<NumericFraction>,
    pub ordinal: bool,
    pub slashed_zero: bool,
}

impl FontVariantNumeric {
    pub const NORMAL: Self = Self {
        figure: None,
        spacing: None,
        fraction: None,
        ordinal: false,
        slashed_zero: false,
    };

    pub fn is_normal(self) -> bool {
        self == Self::NORMAL
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextOrientation {
    Mixed,
    Upright,
    Sideways,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WritingMode {
    HorizontalTb,
    VerticalRl,
    VerticalLr,
    SidewaysRl,
    SidewaysLr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnicodeBidi {
    Normal,
    Embed,
    Isolate,
    IsolateOverride,
    Override,
    Plaintext,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Ltr,
    Rtl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextAlign {
    Start,
    End,
    Left,
    Right,
    Center,
    Justify,
    MatchParent,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextIndent<T> {
    pub amount: T,
    pub hanging: bool,
    pub each_line: bool,
}

impl TextIndent<ComputedLength> {
    pub const INITIAL: Self = Self {
        amount: ComputedLength::ZERO,
        hanging: false,
        each_line: false,
    };

    /// CSS Text 3 §8.1. Hanging inverts the set of indented lines.
    pub fn resolve(self, basis: Option<f32>, first: bool) -> f32 {
        if first != self.hanging {
            self.amount.resolve(basis)
        } else {
            0.
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WhiteSpace {
    Collapse,
    Discard,
    Preserve,
    PreserveSpaces,
    PreserveBreaks,
    BreakSpaces,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextTransform {
    pub case: TextCase,
    pub full_width: bool,
    pub full_size_kana: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextCase {
    None,
    MathAuto,
    Capitalize,
    Uppercase,
    Lowercase,
}

impl TextTransform {
    /// Append the Unicode default titlecase mapping for one word initial.
    /// Language-specific digraphs such as Dutch IJ are handled by the caller.
    pub fn push_titlecase(out: &mut String, c: char) {
        match c {
            // Digraph triplets have distinct upper, title and lower forms.
            '\u{1c4}'..='\u{1c6}' => out.push('\u{1c5}'),
            '\u{1c7}'..='\u{1c9}' => out.push('\u{1c8}'),
            '\u{1ca}'..='\u{1cc}' => out.push('\u{1cb}'),
            '\u{1f1}'..='\u{1f3}' => out.push('\u{1f2}'),
            // Georgian Mkhedruli has no initial capital.
            '\u{10d0}'..='\u{10fa}' | '\u{10fd}'..='\u{10ff}' => out.push(c),
            // Greek retains the iota subscript in titlecase. Each 16-code
            // point group starts with eight lowercase, then eight titlecase.
            '\u{1f80}'..='\u{1faf}' => out.push(char::from_u32(c as u32 | 8).unwrap()),
            '\u{1fb3}' | '\u{1fbc}' => out.push('\u{1fbc}'),
            '\u{1fc3}' | '\u{1fcc}' => out.push('\u{1fcc}'),
            '\u{1ff3}' | '\u{1ffc}' => out.push('\u{1ffc}'),
            '\u{1fb2}' | '\u{1fb4}' | '\u{1fb7}' | '\u{1fc2}' | '\u{1fc4}' | '\u{1fc7}' | '\u{1ff2}' | '\u{1ff4}'
            | '\u{1ff7}' => {
                out.extend(c.to_uppercase().map(|u| if u == '\u{399}' { '\u{345}' } else { u }));
            }
            // Sharp s and Latin and Armenian ligatures expand with only
            // their first letter uppercase.
            'ß' | '\u{587}' | '\u{fb00}'..='\u{fb06}' | '\u{fb13}'..='\u{fb17}' => {
                let mut upper = c.to_uppercase();
                out.extend(upper.next());
                out.extend(upper.flat_map(char::to_lowercase));
            }
            _ => out.extend(c.to_uppercase()),
        }
    }
}

impl TextTransform {
    const NONE: Self = Self {
        case: TextCase::None,
        full_width: false,
        full_size_kana: false,
    };
}

fn parse_text_transform(input: &mut ValueParser<'_>) -> Option<TextTransform> {
    let mut result = TextTransform::NONE;
    // CSS Text 4 §2.1: math-auto is a standalone alternative.
    if input.keyword("math-auto") {
        result.case = TextCase::MathAuto;
        return Some(result);
    }
    loop {
        match input.ident()?.as_str() {
            "none" if result == TextTransform::NONE => return Some(result),
            "full-width" if !result.full_width => result.full_width = true,
            "full-size-kana" if !result.full_size_kana => result.full_size_kana = true,
            keyword if result.case == TextCase::None => {
                result.case = match keyword {
                    "capitalize" => TextCase::Capitalize,
                    "uppercase" => TextCase::Uppercase,
                    "lowercase" => TextCase::Lowercase,
                    _ => return None,
                }
            }
            _ => return None,
        }
        if input.is_exhausted() {
            return Some(result);
        }
    }
}

/// css-text-4 §4.2 `white-space-trim`: none | discard-before || discard-after || discard-inner
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WhiteSpaceTrim {
    pub before: bool,
    pub after: bool,
    pub inner: bool,
}

fn parse_white_space_trim(input: &mut ValueParser<'_>) -> Option<WhiteSpaceTrim> {
    let mut result = WhiteSpaceTrim::default();
    loop {
        match input.ident()?.as_str() {
            "none" if result == WhiteSpaceTrim::default() => return input.is_exhausted().then_some(result),
            "discard-before" if !result.before => result.before = true,
            "discard-after" if !result.after => result.after = true,
            "discard-inner" if !result.inner => result.inner = true,
            _ => return None,
        }
        if input.is_exhausted() {
            return Some(result);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct HangingPunctuation {
    pub first: bool,
    pub last: bool,
}

/// `text-fit` (css-text-5): the text of a line box grows or shrinks to the line's width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextFit {
    /// `grow`: only ever larger than its font size; otherwise `shrink`, only ever smaller.
    pub grow: bool,
    pub lines: FitLines,
    /// The largest factor of `grow`, the smallest of `shrink`.
    pub limit: Option<f32>,
}

/// Which lines `text-fit` scales, and whether together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FitLines {
    /// All by the factor of the longest.
    Consistent,
    /// Each by its own, but for the last line and those before a forced break.
    PerLine,
    /// Each by its own.
    PerLineAll,
}

/// The boundaries of ideographic text that get extra space (css-text-4 §8.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextAutospace {
    /// `ideograph-alpha`: beside non-ideographic letters.
    pub alpha: bool,
    /// `ideograph-numeric`: beside non-ideographic decimal numerals.
    pub numeric: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineBreak {
    Auto,
    Loose,
    Normal,
    Strict,
    Anywhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WordBreak {
    Normal,
    AutoPhrase,
    BreakAll,
    KeepAll,
    KeepHangul,
    Manual,
    BreakWord,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverflowWrap {
    Normal,
    BreakWord,
    Anywhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hyphens {
    None,
    Manual,
    Auto,
}

/// One axis of `overflow` (css-overflow-3 §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Overflow {
    Visible,
    Hidden,
    Scroll,
    Auto,
    Clip,
}

/// A `<visual-box>` (css-box-4 §3.1): the edge `overflow-clip-margin` starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VisualBox {
    ContentBox,
    PaddingBox,
    BorderBox,
}

/// `overflow-clip-margin` (css-overflow-4 §3.2): signed offset from the chosen edge.
/// `L` is the specified then the computed (px) length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverflowClipMargin<L> {
    pub edge: VisualBox,
    pub margin: L,
}

/// `list-style-type` (CSS Lists 3): the keywords the engine draws a marker for, and any
/// other counter style's name as `Other` (no marker yet).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListStyleType {
    None,
    Disc,
    Circle,
    Square,
    Decimal,
    DecimalLeadingZero,
    LowerGreek,
    Armenian,
    Georgian,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
    DisclosureOpen,
    DisclosureClosed,
    Other,
}

/// `list-style-position` (CSS Lists 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListStylePosition {
    Outside,
    Inside,
}

/// `cursor` (CSS UI 4): the keywords the engine knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cursor {
    Auto,
    Default,
    Pointer,
    Text,
    Move,
    NotAllowed,
    Wait,
    Help,
    Crosshair,
    Grab,
    Grabbing,
    Progress,
}

/// A cursor value: a keyword or a url image.
#[derive(Clone, Debug, PartialEq)]
pub enum CursorValue {
    Keyword(Cursor),
    Url(String),
}

/// `pointer-events` (CSS UI 4): the keywords the engine knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PointerEvents {
    Auto,
    None,
    Visible,
    VisiblePainted,
    VisibleFill,
    VisibleStroke,
    Painted,
    Fill,
    Stroke,
    All,
}

/// One `counter-reset`, `counter-increment` or `counter-set` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counter {
    pub name: String,
    pub value: i32,
}

/// A parsed counter declaration list.
pub type CounterList = Vec<Counter>;

impl Overflow {
    /// `hidden`, `scroll` or `auto`: the box is a scroll container on this axis.
    pub fn scrolls(self) -> bool {
        matches!(self, Overflow::Hidden | Overflow::Scroll | Overflow::Auto)
    }

    /// Whether content past the padding edge is clipped on this axis.
    pub fn clips(self) -> bool {
        self != Overflow::Visible
    }

    /// Whether the user may scroll this axis (`hidden` scrolls only by script).
    pub fn user_scrollable(self) -> bool {
        matches!(self, Overflow::Scroll | Overflow::Auto)
    }
}

/// `text-overflow` (css-overflow-3 §5.1, css-overflow-4 §5.1; one value: the end side).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TextOverflow {
    Clip,
    Ellipsis,
    /// `<string>`: the given text replaces the overflowing content
    String(Arc<str>),
}

impl TextOverflow {
    /// The marker shown at the end edge, or `None` for `clip`.
    pub fn marker(&self) -> Option<&str> {
        match self {
            TextOverflow::Clip => None,
            TextOverflow::Ellipsis => Some("\u{2026}"),
            TextOverflow::String(s) => Some(s),
        }
    }
}

/// `max-lines` (css-overflow-4 §4.2): `none | [<integer> || auto]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MaxLines {
    /// The number of lines kept.
    pub count: Option<i32>,
    /// Keep no more lines than fit the box's height.
    pub auto: bool,
}

/// `continue` (css-overflow-4 §4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClampContinue {
    Auto,
    Discard,
    Collapse,
    /// set by `-webkit-line-clamp`: clamps only under `-webkit-box-orient: vertical`
    WebkitLegacy,
}

/// One axis of `overscroll-behavior` (css-overscroll-1 §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverscrollBehavior {
    Auto,
    Contain,
    None,
}

impl OverscrollBehavior {
    /// Whether scrolling chains past this box to its ancestors.
    pub fn chains(self) -> bool {
        self == OverscrollBehavior::Auto
    }
}

/// `animation-direction` (CSS Animations 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnimationDirection {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

/// `animation-play-state` (CSS Animations 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnimationPlayState {
    Running,
    Paused,
}

/// `animation-fill-mode` (CSS Animations 1): whether an animation has its first keyframe before
/// it starts, and its last one after it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AnimationFillMode {
    None,
    Forwards,
    Backwards,
    Both,
}

/// `animation-iteration-count`: `infinite` or a non-negative number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AnimationIterationCount {
    Infinite,
    Count(f32),
}

/// Where a `steps()` jump happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepPosition {
    Start,
    End,
    /// `jump-none`: neither the start nor the end jumps.
    None,
    /// `jump-both`: both jump.
    Both,
}

/// An easing function (css-easing-2).
#[derive(Clone, Debug, PartialEq)]
pub enum AnimationTimingFunction {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    StepStart,
    StepEnd,
    Steps {
        count: u32,
        position: StepPosition,
    },
    CubicBezier {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
    },
    /// `linear()`: the points (input, output) with straight lines between them, in order.
    Points(Arc<[(f32, f32)]>),
}

impl AnimationTimingFunction {
    /// The cubic-bezier control points of the named easings and `cubic-bezier(...)`.
    pub fn cubic_bezier(&self) -> Option<(f32, f32, f32, f32)> {
        Some(match *self {
            Self::Linear => (0.0, 0.0, 1.0, 1.0),
            Self::Ease => (0.25, 0.1, 0.25, 1.0),
            Self::EaseIn => (0.42, 0.0, 1.0, 1.0),
            Self::EaseOut => (0.0, 0.0, 0.58, 1.0),
            Self::EaseInOut => (0.42, 0.0, 0.58, 1.0),
            Self::CubicBezier { x1, y1, x2, y2 } => (x1, y1, x2, y2),
            Self::StepStart | Self::StepEnd | Self::Steps { .. } | Self::Points(_) => return None,
        })
    }

    /// Whether the progress rests between its changes, as with steps.
    pub fn is_stepped(&self) -> bool {
        matches!(self, Self::StepStart | Self::StepEnd | Self::Steps { .. })
    }

    /// Eased progress for an interval progress `q` in `0.0..=1.0`.
    pub fn apply(&self, q: f32) -> f32 {
        let q = q.clamp(0.0, 1.0);
        match *self {
            Self::Linear => q,
            Self::Points(ref points) => along(points, q),
            Self::StepStart => 1.0,
            Self::StepEnd => {
                if q >= 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Steps { count, position } => {
                let count = count.max(1) as f32;
                match position {
                    StepPosition::End => {
                        if q >= 1.0 {
                            1.0
                        } else {
                            (q * count).floor() / count
                        }
                    }
                    StepPosition::Start => ((q * count).floor() + 1.0).min(count) / count,
                    StepPosition::None => ((q * count).floor() / (count - 1.0).max(1.0)).min(1.0),
                    StepPosition::Both => ((q * count).floor() + 1.0) / (count + 1.0),
                }
            }
            Self::Ease | Self::EaseIn | Self::EaseOut | Self::EaseInOut | Self::CubicBezier { .. } => {
                let (x1, y1, x2, y2) = self.cubic_bezier().unwrap_or((0.25, 0.1, 0.25, 1.0));
                cubic_bezier_y(x1, y1, x2, y2, q)
            }
        }
    }
}

/// The height of the line through `points` at `q` (css-easing-2 §2.2). Where two points have the
/// same input the later one counts. Past the ends the line of the last two goes on.
fn along(points: &[(f32, f32)], q: f32) -> f32 {
    let [first, .., last] = points else {
        return points.first().map_or(q, |p| p.1);
    };
    let after = points.partition_point(|p| p.0 <= q).clamp(1, points.len() - 1);
    let (a, b) = (points[after - 1], points[after]);
    if a.0 == b.0 {
        return if q < first.0 { first.1 } else { last.1 };
    }
    a.1 + (b.1 - a.1) * (q - a.0) / (b.0 - a.0)
}

fn cubic_bezier_y(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let component = |c1: f32, c2: f32, t: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * c1 + 3.0 * u * t * t * c2 + t * t * t
    };
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..32 {
        let mid = (lo + hi) / 2.0;
        if component(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    component(y1, y2, (lo + hi) / 2.0)
}

/// One entry of `transition-property`: `all`, `none`, or a named property
/// (stored lower-cased, as property names are ASCII case-insensitive).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TransitionProperty {
    All,
    None,
    Named(String),
}

/// A single transition resolved for one property: its duration and delay in
/// milliseconds and its timing function.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedTransition {
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub timing_function: AnimationTimingFunction,
}

impl ResolvedTransition {
    /// The current value at `elapsed_ms` (see [`sample_transition`]).
    pub fn value_at(&self, from: f32, to: f32, elapsed_ms: f32) -> f32 {
        sample_transition(self, from, to, elapsed_ms)
    }
}

/// The current value of a transitioning property: `from` before the delay
/// has elapsed, `to` once the duration has elapsed (at once, after the
/// delay, for a zero duration), and the timing function's interpolation
/// between them otherwise. A negative delay starts partway through. A
/// non-finite elapsed time or delay yields `to`. Pure: no clock, no threads.
pub fn sample_transition(transition: &ResolvedTransition, from: f32, to: f32, elapsed_ms: f32) -> f32 {
    if !elapsed_ms.is_finite() || !transition.delay_ms.is_finite() {
        return to;
    }
    let local = elapsed_ms - transition.delay_ms;
    if local < 0.0 {
        return from;
    }
    if !transition.duration_ms.is_finite() || transition.duration_ms <= 0.0 {
        return to;
    }
    let progress = local / transition.duration_ms;
    if progress >= 1.0 {
        return to;
    }
    from + (to - from) * transition.timing_function.apply(progress)
}

/// Alias for [`sample_transition`].
pub fn transition_value(transition: &ResolvedTransition, from: f32, to: f32, elapsed_ms: f32) -> f32 {
    sample_transition(transition, from, to, elapsed_ms)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Visibility {
    Visible,
    Hidden,
    Collapse,
}

/// A generic font family (CSS Fonts 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GenericFamily {
    Serif,
    SansSerif,
    Monospace,
    Cursive,
    Fantasy,
    SystemUi,
}

/// One entry of `font-family`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FontFamily {
    Named(String),
    Generic(GenericFamily),
}

/// Target aspect ratio for the used font size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontSizeAdjust {
    None,
    ExHeight(f32),
    CapHeight(f32),
    ChWidth(f32),
    IcWidth(f32),
    IcHeight(f32),
    /// `[<metric>] from-font`: the metric's aspect of the element's first available
    /// font (CSS Fonts 5 §2.6). Layout, which knows the face, replaces it with that
    /// number for the element and its descendants.
    FromFont(FontSizeAdjustMetric),
    /// `from-font` inherited (or `inherit`ed) from the parent: the parent's number.
    FromFontInherited(FontSizeAdjustMetric),
}

/// The face metric a `font-size-adjust` value names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontSizeAdjustMetric {
    ExHeight,
    CapHeight,
    ChWidth,
    IcWidth,
    IcHeight,
}

impl FontSizeAdjustMetric {
    /// The value with this metric and `ratio`.
    pub fn with(self, ratio: f32) -> FontSizeAdjust {
        match self {
            Self::ExHeight => FontSizeAdjust::ExHeight(ratio),
            Self::CapHeight => FontSizeAdjust::CapHeight(ratio),
            Self::ChWidth => FontSizeAdjust::ChWidth(ratio),
            Self::IcWidth => FontSizeAdjust::IcWidth(ratio),
            Self::IcHeight => FontSizeAdjust::IcHeight(ratio),
        }
    }
}

/// A specified `font-size`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontSize {
    Length(LengthPercentage),
    /// An absolute-size keyword, as its factor of `medium` (`x-large` is 1.5).
    Keyword(f32),
    Larger,
    Smaller,
}

/// A specified `font-weight`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontWeight {
    Absolute(u16),
    Bolder,
    Lighter,
}

/// A specified `line-height`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineHeight {
    Normal,
    Number(f32),
    Length(LengthPercentage),
}

/// A computed `line-height`: a number stays a number (children inherit the factor).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ComputedLineHeight {
    Normal,
    Number(f32),
    Px(f32),
}

/// CSS 2.2 §10.8.1. A percentage uses the element's own line height, including
/// font metrics for `normal`, so it stays a fraction until layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VerticalAlign<L = ComputedLength> {
    Baseline,
    Sub,
    Super,
    Top,
    TextTop,
    Middle,
    Bottom,
    TextBottom,
    Length(L),
}

/// A specified corner radius: horizontal and vertical.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CornerRadius(pub LengthPercentage, pub LengthPercentage);

/// A computed corner radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComputedCornerRadius(pub ComputedLength, pub ComputedLength);

impl ComputedCornerRadius {
    pub const ZERO: ComputedCornerRadius = ComputedCornerRadius(ComputedLength::ZERO, ComputedLength::ZERO);
}

/// The cascade rolls back color origins for `revert` and `revert-layer`.
/// Other properties currently treat these keywords as `unset`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CssWideKeyword {
    Initial,
    Inherit,
    Unset,
    Revert,
    RevertLayer,
}

impl CssWideKeyword {
    fn from_ident(name: &str) -> Option<CssWideKeyword> {
        Some(match name.to_ascii_lowercase().as_str() {
            "initial" => CssWideKeyword::Initial,
            "inherit" => CssWideKeyword::Inherit,
            "unset" => CssWideKeyword::Unset,
            "revert" => CssWideKeyword::Revert,
            "revert-layer" => CssWideKeyword::RevertLayer,
            _ => return None,
        })
    }
}

/// The custom properties an element has (`--name: value`), inherited as token lists.
pub type CustomProperties = Arc<BTreeMap<String, Arc<Vec<ComponentValue>>>>;

/// `color-scheme` (css-color-adjust-1 §2): `normal | [ light | dark | <custom-ident> ]+ && only?`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ColorSchemeValue {
    pub light: bool,
    pub dark: bool,
    pub only: bool,
}

impl ColorSchemeValue {
    pub const NORMAL: ColorSchemeValue = ColorSchemeValue {
        light: false,
        dark: false,
        only: false,
    };

    /// The used color scheme given the user's preference (css-color-adjust-1 §2.1).
    pub fn used(self, preferred: crate::media::ColorScheme) -> crate::media::ColorScheme {
        match (self.light, self.dark) {
            (false, true) => crate::media::ColorScheme::Dark,
            (true, true) => preferred,
            _ => crate::media::ColorScheme::Light,
        }
    }
}

/// What computing a value needs.
#[derive(Clone, Copy)]
pub struct ComputeContext<'a> {
    /// The parent's computed values (the initial values for the root).
    pub parent: &'a ComputedValues,
    /// Font sizes and the viewport for lengths. While `font-size` itself is computed, its
    /// `font_size` is the parent's; afterwards it is the element's own.
    pub lengths: LengthContext<'a>,
    pub quirks_mode: QuirksMode,
    /// The element's used color scheme for `light-dark()`.
    pub color_scheme: crate::media::ColorScheme,
}

macro_rules! longhands {
    ($(
        $(#[doc = $doc:literal])*
        $variant:ident($name:literal, $field:ident: $specified:ty => $computed:ty,
            inherited: $inherited:literal, initial: $initial:expr,
            parse: $parse:path, compute: $compute:path);
    )*) => {
        /// Every longhand property the engine knows: the registry.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum LonghandId {
            $($(#[doc = $doc])* $variant,)*
        }

        impl LonghandId {
            /// Every longhand, in registry order.
            pub const ALL: &'static [LonghandId] = &[$(LonghandId::$variant),*];

            /// The property's name.
            pub fn name(self) -> &'static str {
                match self {
                    $(LonghandId::$variant => $name,)*
                }
            }

            /// Whether the property inherits by default.
            pub fn inherited(self) -> bool {
                match self {
                    $(LonghandId::$variant => $inherited,)*
                }
            }

            /// The longhand with this name (ASCII case-insensitive).
            pub fn from_name(name: &str) -> Option<LonghandId> {
                LonghandId::ALL.iter().copied().find(|id| id.name().eq_ignore_ascii_case(name))
            }

            /// The property's position in [`LonghandId::ALL`].
            pub fn index(self) -> usize {
                self as usize
            }

            fn parse_specified(self, input: &mut ValueParser<'_>) -> Option<PropertyDeclaration> {
                match self {
                    $(LonghandId::$variant => $parse(input).map(PropertyDeclaration::$variant),)*
                }
            }
        }

        /// A declaration of one longhand: its specified value; a CSS-wide keyword; a value
        /// waiting for `var()` substitution; or a custom property.
        #[derive(Clone, Debug, PartialEq)]
        pub enum PropertyDeclaration {
            $($variant($specified),)*
            CssWide(LonghandId, CssWideKeyword),
            /// A value with `var()` in it, parsed once its variables are substituted at
            /// computed-value time; `shorthand` when it was written on a shorthand.
            WithVariables {
                id: LonghandId,
                shorthand: Option<ShorthandId>,
                value: Arc<Vec<ComponentValue>>,
            },
            /// `--name: value`.
            Custom(String, Arc<Vec<ComponentValue>>),
            /// A declaration whose own form drops something the computed value has, with the
            /// value as it was written.
            Written(Box<PropertyDeclaration>, Arc<[ComponentValue]>),
        }

        impl PropertyDeclaration {
            /// The longhand it declares (`None` for a custom property).
            pub fn id(&self) -> Option<LonghandId> {
                // The cascade visits all declarations here before keeping only
                // the last one for this longhand. Share the loader's handles,
                // never raw URLs or a snapshot of potentially pending loads.
                if let Self::BackgroundImage((image, seq)) = self
                    && let Some(layer) = seq.slots.get(seq.index)
                {
                    layer.source.get_or_init(|| image.clone());
                }
                match self {
                    $(PropertyDeclaration::$variant(_) => Some(LonghandId::$variant),)*
                    PropertyDeclaration::CssWide(id, _) => Some(*id),
                    PropertyDeclaration::WithVariables { id, .. } => Some(*id),
                    PropertyDeclaration::Custom(..) => None,
                    PropertyDeclaration::Written(declaration, _) => declaration.id(),
                }
            }

            /// The declaration without the text it was written as.
            pub fn typed(&self) -> &PropertyDeclaration {
                match self {
                    PropertyDeclaration::Written(declaration, _) => declaration,
                    other => other,
                }
            }
        }

        /// The computed values of every longhand, and the custom properties, for one
        /// element.
        #[derive(Clone, Debug, PartialEq)]
        pub struct ComputedValues {
            $($(#[doc = $doc])* pub $field: $computed,)*
            // Layout consumes the resolved widths. Inheritance needs the
            // computed lengths even for a side suppressed by its style.
            computed_border_widths: Option<[f32; 4]>,
            /// Used letter spacing in px. The inherited value keeps its percentage.
            pub letter_spacing: f32,
            pub custom: CustomProperties,
            /// What the fields leave out of some properties' values: the values as they were
            /// written, with their lengths in px.
            pub(crate) written: Option<Arc<BTreeMap<LonghandId, Arc<[ComponentValue]>>>>,
            /// The inherited document language for shaping. An empty lang attribute resets it.
            pub language: Option<Arc<str>>,
            pub font_rules: Arc<FontRules>,
            /// Whether a first-line fragment inherits color through this box.
            pub inherits_color: bool,
            /// Font properties specified on this box, for first-line inheritance.
            first_line_font_overrides: u32,
            /// Keyword table size in px before generic family adjustment.
            pub(crate) font_size_keyword: Option<f32>,
            /// Consumed at finish, after both display and font-size have cascaded.
            default_ruby_size: bool,
            /// Source face x-height in em, when available for size adjustment.
            pub source_x_height: Option<f32>,
            pub within_transform: bool,
            pub(crate) query_size: [Option<f32>; 2],
            /// Static flex and grid items can establish stacking contexts.
            pub stacking_item: bool,
            /// Nearest decorating block across anonymous wrappers.
            pub decoration_block: Option<Arc<ComputedValues>>,
            /// The tree of the rule that `animation_name` comes from: the host of its shadow root.
            pub animation_tree: Option<lhtml_dom::NodeId>,
            // Paint samples these properties after the cascade, below important winners.
            pub(crate) important_opacity: bool,
            pub(crate) important_filter: bool,
            pub(crate) important_backdrop_filter: bool,
            /// Used geometry on a laid-out text fragment.
            pub text_decorations: Arc<[TextDecoration]>,
            pub decoration_ink: Arc<[(f32, f32)]>,
            pub inline_before_blockification: bool,
            /// HTML §15.5.3: the box is laid out as a button (an anonymous button
            /// content box), set by the box tree, never inherited.
            pub button_layout: bool,
            /// A one-line text field: its text is centred in the block axis and laid out as
            /// a block's, whatever inner display the element is given. Never inherited.
            pub text_field: bool,
            /// Intrinsic content width of a text field or textarea, in CSS pixels.
            pub text_control_width: Option<f32>,
            /// The element generates a fieldset box with its own anonymous content box.
            pub fieldset_layout: bool,
            /// HTML editing state, including inheritance from the parent.
            pub editable: bool,
            /// A `-webkit-box` flex container, whose items' `align-self` does nothing.
            pub(crate) legacy_flex: bool,
            pub decoration_start: bool,
            pub decoration_end: bool,
            pub decoration_trim: f32,
        }

        impl ComputedValues {
            /// The values of a child that no declaration applies to.
            pub fn inheriting(parent: &ComputedValues) -> ComputedValues {
                let mut style = ComputedValues::initial();
                for &id in LonghandId::ALL.iter().filter(|id| id.inherited()) {
                    style.copy_property(parent, id);
                }
                style.custom = parent.custom.clone();
                style.language = parent.language.clone();
                style.font_rules = parent.font_rules.clone();
                style.finish();
                style
            }

            /// Every property at its initial value.
            pub fn initial() -> ComputedValues {
                ComputedValues {
                    $($field: $initial,)*
                    computed_border_widths: None,
                    letter_spacing: 0.,
                    custom: CustomProperties::default(),
                    written: None,
                    language: None,
                    font_rules: Arc::default(),
                    inherits_color: true,
                    first_line_font_overrides: 0,
                    font_size_keyword: Some(MEDIUM_FONT_SIZE),
                    default_ruby_size: true,
                    source_x_height: None,
                    within_transform: false,
                    query_size: [None; 2],
                    stacking_item: false,
                    decoration_block: None,
                    animation_tree: None,
                    important_opacity: false,
                    important_filter: false,
                    important_backdrop_filter: false,
                    text_decorations: Arc::default(),
                    decoration_ink: Arc::default(),
                    inline_before_blockification: false,
                    button_layout: false,
                    text_field: false,
                    text_control_width: None,
                    fieldset_layout: false,
                    editable: false,
                    legacy_flex: false,
                    decoration_start: false,
                    decoration_end: false,
                    decoration_trim: 0.,
                }
            }

            /// Takes one property's value from another element's (inheritance).
            pub fn copy_property(&mut self, from: &ComputedValues, id: LonghandId) {
                if id == L::FontSize {
                    self.font_size_keyword = from.font_size_keyword;
                }
                if id == L::AnimationName {
                    self.animation_tree = from.animation_tree;
                }
                if from.written.is_some() || self.written.is_some() {
                    self.set_written(id, from.written.as_ref().and_then(|w| w.get(&id)).cloned());
                }
                match (id, from.computed_border_widths) {
                    (L::BorderTopWidth, Some(widths)) => self.border_top_width = widths[0],
                    (L::BorderRightWidth, Some(widths)) => self.border_right_width = widths[1],
                    (L::BorderBottomWidth, Some(widths)) => self.border_bottom_width = widths[2],
                    (L::BorderLeftWidth, Some(widths)) => self.border_left_width = widths[3],
                    $((LonghandId::$variant, _) => self.$field = from.$field.clone(),)*
                }
            }

            /// Puts one property back to its initial value.
            pub fn reset_property(&mut self, id: LonghandId) {
                if id == L::FontSize {
                    self.font_size_keyword = Some(MEDIUM_FONT_SIZE);
                }
                self.set_written(id, None);
                match id {
                    $(LonghandId::$variant => self.$field = $initial,)*
                }
            }

            /// Applies a declaration that has won the cascade for its property.
            /// `WithVariables` and `Custom` are resolved by the cascade before this.
            pub fn apply(&mut self, declaration: &PropertyDeclaration, cx: &ComputeContext<'_>) {
                self.apply_with_metrics(declaration, cx, &|_| (cx.lengths.font_metrics)());
            }

            /// Resolves ex/ch against the style as it stands after its font properties
            /// have been computed. The caller supplies the parent's face for font-size.
            pub(crate) fn apply_with_metrics(
                &mut self,
                declaration: &PropertyDeclaration,
                cx: &ComputeContext<'_>,
                metrics: &dyn Fn(&Self) -> crate::values::FontUnitMetrics,
            ) {
                if let Some(id) = declaration.id()
                    && !matches!(declaration.typed(), PropertyDeclaration::WithVariables { .. })
                {
                    let physical = crate::cascade::physical_id(id, self);
                    if physical != id {
                        let declaration = crate::cascade::physical_declaration(physical, declaration.clone());
                        return self.apply_with_metrics(&declaration, cx, metrics);
                    }
                }
                if matches!(declaration, PropertyDeclaration::FontSize(_) | PropertyDeclaration::CssWide(L::FontSize, _)) {
                    self.default_ruby_size = false;
                }
                if let PropertyDeclaration::FontSize(size) = declaration {
                    self.font_size_keyword = match size {
                        FontSize::Keyword(scale) => Some(keyword_pixels(*scale)),
                        _ => None,
                    };
                }
                if matches!(declaration,
                    PropertyDeclaration::Color(Color::Rgba(_) | Color::CurrentMix(_))
                    | PropertyDeclaration::CssWide(L::Color, CssWideKeyword::Initial)
                ) || matches!(
                    declaration,
                    PropertyDeclaration::Color(color @ Color::LightDark(_))
                        if color.for_scheme(cx.color_scheme) != Color::CurrentColor
                ) {
                    self.inherits_color = false;
                }
                if self.written.is_some() && let Some(id) = declaration.id() {
                    self.set_written(id, None);
                }
                match declaration {
                    $(PropertyDeclaration::$variant(value) => {
                        let lengths = LengthContext { font_metrics: &|| metrics(self), ..cx.lengths };
                        self.$field = $compute(value, &ComputeContext { lengths, ..*cx });
                    },)*
                    PropertyDeclaration::CssWide(id, keyword) => {
                        let inherit = match keyword {
                            CssWideKeyword::Inherit => true,
                            CssWideKeyword::Initial => false,
                            _ => id.inherited(),
                        };
                        if inherit {
                            self.copy_property(cx.parent, *id);
                        } else {
                            self.reset_property(*id);
                        }
                    }
                    PropertyDeclaration::Written(declaration, value) => {
                        self.apply_with_metrics(declaration, cx, metrics);
                        if let Some(id) = declaration.id() {
                            let lengths = LengthContext { font_metrics: &|| metrics(self), ..cx.lengths };
                            let value = crate::computed::absolute(value, &lengths);
                            self.set_written(id, Some(value));
                        }
                    }
                    PropertyDeclaration::WithVariables { .. } | PropertyDeclaration::Custom(..) => {}
                }
            }
        }
    };
}

longhands! {
    /// `display`
    Display("display", display: Display => Display,
        inherited: false, initial: Display::Inline, parse: parse_display, compute: keep);
    /// `float`
    Float("float", float: Float => Float,
        inherited: false, initial: Float::None, parse: parse_float, compute: keep);
    /// `clear`
    Clear("clear", clear: Clear => Clear,
        inherited: false, initial: Clear::None, parse: parse_clear, compute: keep);
    /// `position`
    Position("position", position: Position => Position,
        inherited: false, initial: Position::Static, parse: parse_position, compute: keep);
    /// `z-index`, with `None` for `auto` to distinguish it from stack level zero.
    ZIndex("z-index", z_index: Option<i32> => Option<i32>,
        inherited: false, initial: None, parse: parse_z_index, compute: keep);
    /// `cursor`
    Cursor("cursor", cursor: Vec<CursorValue> => Vec<CursorValue>,
        inherited: true, initial: vec![CursorValue::Keyword(Cursor::Auto)], parse: parse_cursor, compute: keep);
    /// `pointer-events`
    PointerEvents("pointer-events", pointer_events: PointerEvents => PointerEvents,
        inherited: true, initial: PointerEvents::Auto, parse: parse_pointer_events, compute: keep);
    /// `top`
    Top("top", top: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto,
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// `right`
    Right("right", right: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto,
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// `bottom`
    Bottom("bottom", bottom: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto,
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// `left`
    Left("left", left: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto,
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// `overflow-x`
    OverflowX("overflow-x", overflow_x: Overflow => Overflow,
        inherited: false, initial: Overflow::Visible, parse: parse_overflow, compute: keep);
    /// `overflow-y`
    OverflowY("overflow-y", overflow_y: Overflow => Overflow,
        inherited: false, initial: Overflow::Visible, parse: parse_overflow, compute: keep);
    /// `overflow-clip-margin` (`<visual-box> || <length [0,∞]>`)
    OverflowClipMargin("overflow-clip-margin", overflow_clip_margin: OverflowClipMargin<Length> => OverflowClipMargin<f32>,
        inherited: false, initial: OverflowClipMargin { edge: VisualBox::PaddingBox, margin: 0.0 },
        parse: parse_overflow_clip_margin, compute: compute_overflow_clip_margin);
    /// `scrollbar-width` (css-scrollbars-1 §4)
    ScrollbarWidth("scrollbar-width", scrollbar_width: ScrollbarWidth => ScrollbarWidth,
        inherited: false, initial: ScrollbarWidth::Auto, parse: parse_scrollbar_width, compute: keep);
    /// `scrollbar-color` (css-scrollbars-1 §2): the thumb's and the track's. None is `auto`.
    ScrollbarColor("scrollbar-color", scrollbar_color: Option<[Color; 2]> => Option<[Color; 2]>,
        inherited: true, initial: None, parse: parse_scrollbar_color, compute: compute_scrollbar_color);
    /// `scroll-marker-group` (css-overflow-5 §3.1)
    ScrollMarkerGroup("scroll-marker-group", scroll_marker_group: ScrollMarkerGroup => ScrollMarkerGroup,
        inherited: false, initial: ScrollMarkerGroup::None, parse: parse_scroll_marker_group, compute: keep);
    /// `break-before` (css-break-3 §3.1)
    BreakBefore("break-before", break_before: BreakBetween => BreakBetween,
        inherited: false, initial: BreakBetween::Auto, parse: parse_break_between, compute: keep);
    /// `break-after` (css-break-3 §3.1)
    BreakAfter("break-after", break_after: BreakBetween => BreakBetween,
        inherited: false, initial: BreakBetween::Auto, parse: parse_break_between, compute: keep);
    /// `scroll-target-group` (css-overflow-5 §3.3): `auto` makes the element's anchors
    /// with a fragment scroll markers (stored as whether it is `auto`)
    ScrollTargetGroup("scroll-target-group", scroll_target_group: bool => bool,
        inherited: false, initial: false, parse: parse_scroll_target_group, compute: keep);
    /// `text-overflow`
    TextOverflow("text-overflow", text_overflow: TextOverflow => TextOverflow,
        inherited: false, initial: TextOverflow::Clip, parse: parse_text_overflow, compute: keep);
    /// `max-lines` (css-overflow-4 §4.2), set by the `line-clamp` and `-webkit-line-clamp`
    /// shorthands
    MaxLines("max-lines", max_lines: MaxLines => MaxLines,
        inherited: false, initial: MaxLines::default(), parse: parse_max_lines, compute: keep);
    /// Marker shaped at the end of the last visible line, if any.
    BlockEllipsis("block-ellipsis", block_ellipsis: Option<Arc<str>> => Option<Arc<str>>,
        inherited: false, initial: None, parse: parse_block_ellipsis, compute: keep);
    /// `continue` (css-overflow-4 §4.4): whether and how the lines after `max-lines` go
    Continue("continue", clamp_continue: ClampContinue => ClampContinue,
        inherited: false, initial: ClampContinue::Auto, parse: parse_continue, compute: keep);
    /// `-webkit-box-orient`: true when `vertical` (or `block-axis`)
    WebkitBoxOrient("-webkit-box-orient", webkit_box_vertical: bool => bool,
        inherited: false, initial: false, parse: parse_webkit_box_orient, compute: keep);
    /// `-webkit-box-align`: takes the place of `align-items` in a legacy flex box
    WebkitBoxAlign("-webkit-box-align", webkit_box_align: Alignment => Alignment,
        inherited: false, initial: Alignment::Stretch, parse: parse_webkit_box_align, compute: keep);
    /// `overscroll-behavior-x`
    OverscrollBehaviorX("overscroll-behavior-x", overscroll_behavior_x: OverscrollBehavior => OverscrollBehavior,
        inherited: false, initial: OverscrollBehavior::Auto, parse: parse_overscroll_behavior, compute: keep);
    /// `overscroll-behavior-y`
    OverscrollBehaviorY("overscroll-behavior-y", overscroll_behavior_y: OverscrollBehavior => OverscrollBehavior,
        inherited: false, initial: OverscrollBehavior::Auto, parse: parse_overscroll_behavior, compute: keep);
    /// `margin-top`
    MarginTop("margin-top", margin_top: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Length(ComputedLength::ZERO),
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// `margin-right`
    MarginRight("margin-right", margin_right: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Length(ComputedLength::ZERO),
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// `margin-bottom`
    MarginBottom("margin-bottom", margin_bottom: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Length(ComputedLength::ZERO),
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// `margin-left`
    MarginLeft("margin-left", margin_left: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Length(ComputedLength::ZERO),
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// `margin-inline-start`
    MarginInlineStart("margin-inline-start", margin_inline_start: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Length(ComputedLength::ZERO),
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// `margin-inline-end`
    MarginInlineEnd("margin-inline-end", margin_inline_end: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Length(ComputedLength::ZERO),
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    MarginBlockStart("margin-block-start", margin_block_start: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Length(ComputedLength::ZERO),
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    MarginBlockEnd("margin-block-end", margin_block_end: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Length(ComputedLength::ZERO),
        parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    /// Explicit column tracks.
    GridTemplateColumns("grid-template-columns", grid_columns: GridTracks<LengthPercentage> => GridTracks,
        inherited: false, initial: GridTracks::default(), parse: grid_tracks, compute: compute_grid_tracks);
    /// Explicit row tracks.
    GridTemplateRows("grid-template-rows", grid_rows: GridTracks<LengthPercentage> => GridTracks,
        inherited: false, initial: GridTracks::default(), parse: grid_tracks, compute: compute_grid_tracks);
    /// Grid item column lines.
    GridColumnStart("grid-column-start", grid_column_start: GridLine => GridLine,
        inherited: false, initial: GridLine::Auto, parse: grid_line, compute: keep);
    /// Ending line.
    GridColumnEnd("grid-column-end", grid_column_end: GridLine => GridLine,
        inherited: false, initial: GridLine::Auto, parse: grid_line, compute: keep);
    /// Grid item row lines.
    GridRowStart("grid-row-start", grid_row_start: GridLine => GridLine,
        inherited: false, initial: GridLine::Auto, parse: grid_line, compute: keep);
    /// Ending line.
    GridRowEnd("grid-row-end", grid_row_end: GridLine => GridLine,
        inherited: false, initial: GridLine::Auto, parse: grid_line, compute: keep);
    /// Inline alignment of grid items.
    JustifyItems("justify-items", justify_items: Alignment => Alignment,
        inherited: false, initial: Alignment::Normal, parse: parse_align_items, compute: keep);
    /// Inline self-alignment of a grid item.
    JustifySelf("justify-self", justify_self: Alignment => Alignment,
        inherited: false, initial: Alignment::Auto, parse: parse_align_self, compute: keep);
    /// Named areas that require placement.
    GridTemplateAreas("grid-template-areas", grid_areas: GridAreas => GridAreas,
        inherited: false, initial: GridAreas::default(), parse: grid_areas, compute: keep);
    /// The explicit lane axis, or normal if omitted.
    GridLanesDirection("grid-lanes-direction", grid_lanes_direction: GridLanesDirection => GridLanesDirection,
        inherited: false, initial: GridLanesDirection::default(), parse: grid_lanes_direction, compute: keep);
    /// Whether to backfill holes left by spanning items in grid lanes.
    GridLanesPack("grid-lanes-pack", grid_lanes_dense: bool => bool,
        inherited: false, initial: false, parse: grid_lanes_pack, compute: keep);
    /// How far apart two grid-lanes positions may be and still count as a tie.
    FitTolerance("fit-tolerance", fit_tolerance: FitTolerance<LengthPercentage> => FitTolerance,
        inherited: false, initial: FitTolerance::Normal, parse: fit_tolerance, compute: compute_fit_tolerance);
    /// Grid auto-placement direction.
    GridAutoFlow("grid-auto-flow", grid_flow: GridFlow => GridFlow,
        inherited: false, initial: GridFlow::default(), parse: grid_flow, compute: keep);
    /// Implicit columns.
    GridAutoColumns("grid-auto-columns", grid_auto_columns: GridTracks<LengthPercentage> => GridTracks,
        inherited: false, initial: GridTracks::default(), parse: auto_tracks, compute: compute_grid_tracks);
    /// Implicit rows.
    GridAutoRows("grid-auto-rows", grid_auto_rows: GridTracks<LengthPercentage> => GridTracks,
        inherited: false, initial: GridTracks::default(), parse: auto_tracks, compute: compute_grid_tracks);
    /// Preferred width to height ratio for flex sizing.
    AspectRatio("aspect-ratio", aspect_ratio: Option<PreferredRatio> => Option<PreferredRatio>,
        inherited: false, initial: None, parse: parse_ratio, compute: keep);
    /// flex-direction
    FlexDirection("flex-direction", flex_direction: FlexDirection => FlexDirection,
        inherited: false, initial: FlexDirection::Row, parse: parse_flex_direction, compute: keep);
    /// flex-wrap
    FlexWrap("flex-wrap", flex_wrap: FlexWrap => FlexWrap,
        inherited: false, initial: FlexWrap::Nowrap, parse: parse_flex_wrap, compute: keep);
    FlexLineCount("flex-line-count", flex_line_count: i32 => i32,
        inherited: false, initial: 1, parse: parse_flex_line_count, compute: keep);
    /// flex-grow
    FlexGrow("flex-grow", flex_grow: f32 => f32,
        inherited: false, initial: 0., parse: factor, compute: keep);
    /// flex-shrink
    FlexShrink("flex-shrink", flex_shrink: f32 => f32,
        inherited: false, initial: 1., parse: factor, compute: keep);
    /// order
    Order("order", order: i32 => i32,
        inherited: false, initial: 0, parse: integer, compute: keep);
    /// align-items
    AlignItems("align-items", align_items: Alignment => Alignment,
        inherited: false, initial: Alignment::Normal, parse: parse_align_items, compute: keep);
    /// align-self
    AlignSelf("align-self", align_self: Alignment => Alignment,
        inherited: false, initial: Alignment::Auto, parse: parse_align_self, compute: keep);
    /// align-content
    AlignContent("align-content", align_content: Alignment => Alignment,
        inherited: false, initial: Alignment::Stretch, parse: parse_align_content, compute: keep);
    /// justify-content
    JustifyContent("justify-content", justify_content: Alignment => Alignment,
        inherited: false, initial: Alignment::FlexStart, parse: parse_justify_content, compute: keep);
    /// flex-basis
    FlexBasis("flex-basis", flex_basis: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: basis, compute: compute_or_auto);
    /// row-gap
    RowGap("row-gap", row_gap: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: gutter, compute: compute_or_auto);
    /// column-gap
    ColumnGap("column-gap", column_gap: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: gutter, compute: compute_or_auto);
    /// `column-count`, with `None` for `auto`
    ColumnCount("column-count", column_count: Option<i32> => Option<i32>,
        inherited: false, initial: None, parse: parse_column_count, compute: keep);
    /// `column-width`
    ColumnWidth("column-width", column_width: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: parse_column_width, compute: compute_or_auto);
    /// `column-rule-width`
    ColumnRuleWidth("column-rule-width", column_rule_width: LengthSum => f32,
        inherited: false, initial: 3.0, parse: parse_outline_width, compute: compute_outline_width);
    /// `column-rule-style`
    ColumnRuleStyle("column-rule-style", column_rule_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `column-rule-color`
    ColumnRuleColor("column-rule-color", column_rule_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `row-rule-width`
    RowRuleWidth("row-rule-width", row_rule_width: LengthSum => f32,
        inherited: false, initial: 3.0, parse: parse_outline_width, compute: compute_outline_width);
    /// `row-rule-style`
    RowRuleStyle("row-rule-style", row_rule_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `row-rule-color`
    RowRuleColor("row-rule-color", row_rule_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `column-height`
    ColumnHeight("column-height", column_height: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: parse_column_width, compute: compute_or_auto);
    /// `column-wrap`
    ColumnWrap("column-wrap", column_wrap: ColumnWrap => ColumnWrap,
        inherited: false, initial: ColumnWrap::Auto, parse: parse_column_wrap, compute: keep);
    /// `column-fill`
    ColumnFill("column-fill", column_fill: ColumnFill => ColumnFill,
        inherited: false, initial: ColumnFill::Balance, parse: parse_column_fill, compute: keep);
    /// `column-span`
    ColumnSpan("column-span", column_span: ColumnSpan => ColumnSpan,
        inherited: false, initial: ColumnSpan::None, parse: parse_column_span, compute: keep);
    /// `break-inside`
    BreakInside("break-inside", break_inside: BreakInside => BreakInside,
        inherited: false, initial: BreakInside::Auto, parse: parse_break_inside, compute: keep);
    /// `orphans`: the fewest lines of a block before a break in it
    Orphans("orphans", orphans: i32 => i32,
        inherited: true, initial: 2, parse: parse_line_count, compute: keep);
    /// `widows`: the fewest after one
    Widows("widows", widows: i32 => i32,
        inherited: true, initial: 2, parse: parse_line_count, compute: keep);
    /// `padding-top`
    PaddingTop("padding-top", padding_top: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_padding, compute: compute_length_percentage);
    /// `padding-right`
    PaddingRight("padding-right", padding_right: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_padding, compute: compute_length_percentage);
    /// `padding-bottom`
    PaddingBottom("padding-bottom", padding_bottom: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_padding, compute: compute_length_percentage);
    /// `padding-left`
    PaddingLeft("padding-left", padding_left: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_padding, compute: compute_length_percentage);
    PaddingInlineStart("padding-inline-start",padding_inline_start: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_padding, compute: compute_length_percentage);
    PaddingInlineEnd("padding-inline-end",padding_inline_end: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_padding, compute: compute_length_percentage);
    PaddingBlockStart("padding-block-start",padding_block_start: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_padding, compute: compute_length_percentage);
    PaddingBlockEnd("padding-block-end",padding_block_end: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_padding, compute: compute_length_percentage);
    OutlineWidth("outline-width", outline_width: LengthSum => f32,
        inherited: false, initial: 3.0, parse: parse_outline_width, compute: compute_outline_width);
    OutlineStyle("outline-style", outline_style: OutlineStyle => OutlineStyle,
        inherited: false, initial: OutlineStyle::Line(BorderStyle::None), parse: parse_outline_style, compute: keep);
    /// Author-specified accent for automatic focus rings.
    AccentColor("accent-color", accent_color: Option<Color> => Option<Color>,
        inherited: true, initial: None, parse: parse_auto_color, compute: compute_optional_color);
    /// None denotes auto, resolved at paint time according to outline-style.
    OutlineColor("outline-color", outline_color: Option<Color> => Option<Color>,
        inherited: false, initial: None, parse: parse_auto_color, compute: compute_optional_color);
    /// None denotes inset, resolved against the final outline width.
    OutlineOffset("outline-offset", outline_offset: Option<LengthSum> => Option<f32>,
        inherited: false, initial: Some(0.0), parse: parse_outline_offset, compute: compute_outline_offset);

    /// `border-top-width` (resolved in px, zero for a none or hidden side)
    BorderTopWidth("border-top-width", border_top_width: Length => f32,
        inherited: false, initial: 3.0, parse: parse_border_width, compute: compute_length);
    /// `border-right-width`
    BorderRightWidth("border-right-width", border_right_width: Length => f32,
        inherited: false, initial: 3.0, parse: parse_border_width, compute: compute_length);
    /// `border-bottom-width`
    BorderBottomWidth("border-bottom-width", border_bottom_width: Length => f32,
        inherited: false, initial: 3.0, parse: parse_border_width, compute: compute_length);
    /// `border-left-width`
    BorderLeftWidth("border-left-width", border_left_width: Length => f32,
        inherited: false, initial: 3.0, parse: parse_border_width, compute: compute_length);
    /// `border-top-style`
    BorderTopStyle("border-top-style", border_top_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `border-right-style`
    BorderRightStyle("border-right-style", border_right_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `border-bottom-style`
    BorderBottomStyle("border-bottom-style", border_bottom_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `border-left-style`
    BorderLeftStyle("border-left-style", border_left_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `border-top-color`
    BorderTopColor("border-top-color", border_top_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `border-right-color`
    BorderRightColor("border-right-color", border_right_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `border-bottom-color`
    BorderBottomColor("border-bottom-color", border_bottom_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `border-left-color`
    BorderLeftColor("border-left-color", border_left_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `border-inline-start-width`
    BorderInlineStartWidth("border-inline-start-width", border_inline_start_width: Length => f32,
        inherited: false, initial: 3.0, parse: parse_border_width, compute: compute_length);
    /// `border-inline-end-width`
    BorderInlineEndWidth("border-inline-end-width", border_inline_end_width: Length => f32,
        inherited: false, initial: 3.0, parse: parse_border_width, compute: compute_length);
    /// `border-block-start-width`
    BorderBlockStartWidth("border-block-start-width", border_block_start_width: Length => f32,
        inherited: false, initial: 3.0, parse: parse_border_width, compute: compute_length);
    /// `border-block-end-width`
    BorderBlockEndWidth("border-block-end-width", border_block_end_width: Length => f32,
        inherited: false, initial: 3.0, parse: parse_border_width, compute: compute_length);
    /// `border-inline-start-style`
    BorderInlineStartStyle("border-inline-start-style", border_inline_start_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `border-inline-end-style`
    BorderInlineEndStyle("border-inline-end-style", border_inline_end_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `border-block-start-style`
    BorderBlockStartStyle("border-block-start-style", border_block_start_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `border-block-end-style`
    BorderBlockEndStyle("border-block-end-style", border_block_end_style: BorderStyle => BorderStyle,
        inherited: false, initial: BorderStyle::None, parse: parse_border_style, compute: keep);
    /// `border-inline-start-color`
    BorderInlineStartColor("border-inline-start-color", border_inline_start_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `border-inline-end-color`
    BorderInlineEndColor("border-inline-end-color", border_inline_end_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `border-block-start-color`
    BorderBlockStartColor("border-block-start-color", border_block_start_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `border-block-end-color`
    BorderBlockEndColor("border-block-end-color", border_block_end_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `border-top-left-radius`
    BorderTopLeftRadius("border-top-left-radius", border_top_left_radius: CornerRadius => ComputedCornerRadius,
        inherited: false, initial: ComputedCornerRadius::ZERO, parse: parse_corner_radius, compute: compute_corner);
    /// `border-top-right-radius`
    BorderTopRightRadius("border-top-right-radius", border_top_right_radius: CornerRadius => ComputedCornerRadius,
        inherited: false, initial: ComputedCornerRadius::ZERO, parse: parse_corner_radius, compute: compute_corner);
    /// `border-bottom-right-radius`
    BorderBottomRightRadius("border-bottom-right-radius", border_bottom_right_radius: CornerRadius => ComputedCornerRadius,
        inherited: false, initial: ComputedCornerRadius::ZERO, parse: parse_corner_radius, compute: compute_corner);
    /// `border-bottom-left-radius`
    BorderBottomLeftRadius("border-bottom-left-radius", border_bottom_left_radius: CornerRadius => ComputedCornerRadius,
        inherited: false, initial: ComputedCornerRadius::ZERO, parse: parse_corner_radius, compute: compute_corner);
    /// `width`
    Width("width", width: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: preferred_size, compute: compute_or_auto);
    /// `height`
    Height("height", height: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: preferred_size, compute: compute_or_auto);
    /// `min-width`
    MinWidth("min-width", min_width: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: parse_width, compute: compute_or_auto);
    /// `min-height`
    MinHeight("min-height", min_height: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: parse_width, compute: compute_or_auto);
    /// `max-width`
    MaxWidth("max-width", max_width: LengthPercentageOrNone => ComputedLengthOrNone,
        inherited: false, initial: ComputedLengthOrNone::None, parse: parse_max_size, compute: compute_or_none);
    /// `max-height`
    MaxHeight("max-height", max_height: LengthPercentageOrNone => ComputedLengthOrNone,
        inherited: false, initial: ComputedLengthOrNone::None, parse: parse_max_size, compute: compute_or_none);
    InlineSize("inline-size", inline_size: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: preferred_size, compute: compute_or_auto);
    BlockSize("block-size", block_size: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: preferred_size, compute: compute_or_auto);
    MinInlineSize("min-inline-size", min_inline_size: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: parse_width, compute: compute_or_auto);
    MinBlockSize("min-block-size", min_block_size: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: false, initial: ComputedLengthOrAuto::Auto, parse: parse_width, compute: compute_or_auto);
    MaxInlineSize("max-inline-size", max_inline_size: LengthPercentageOrNone => ComputedLengthOrNone,
        inherited: false, initial: ComputedLengthOrNone::None, parse: parse_max_size, compute: compute_or_none);
    MaxBlockSize("max-block-size", max_block_size: LengthPercentageOrNone => ComputedLengthOrNone,
        inherited: false, initial: ComputedLengthOrNone::None, parse: parse_max_size, compute: compute_or_none);
    /// `box-sizing`
    BoxSizing("box-sizing", box_sizing: BoxSizing => BoxSizing,
        inherited: false, initial: BoxSizing::ContentBox, parse: parse_box_sizing, compute: keep);
    /// `contain` (css-contain-2 §2), as whether layout or paint containment applies: so far
    /// only its effect on overflow propagation (css-overflow-3 §3.3) is used.
    Contain("contain", contain: Containment => Containment,
        inherited: false, initial: Containment::NONE, parse: parse_contain, compute: keep);
    ContainIntrinsicWidth("contain-intrinsic-width", contain_intrinsic_width: Option<Length> => Option<f32>,
        inherited: false, initial: None, parse: contain_intrinsic_length, compute: compute_contain_intrinsic_length);
    ContainIntrinsicHeight("contain-intrinsic-height", contain_intrinsic_height: Option<Length> => Option<f32>,
        inherited: false, initial: None, parse: contain_intrinsic_length, compute: compute_contain_intrinsic_length);
    ContainIntrinsicInlineSize("contain-intrinsic-inline-size", contain_intrinsic_inline_size: Option<Length> => Option<f32>,
        inherited: false, initial: None, parse: contain_intrinsic_length, compute: compute_contain_intrinsic_length);
    ContainIntrinsicBlockSize("contain-intrinsic-block-size", contain_intrinsic_block_size: Option<Length> => Option<f32>,
        inherited: false, initial: None, parse: contain_intrinsic_length, compute: compute_contain_intrinsic_length);
    /// `content-visibility` (css-contain-2 §4).
    ContentVisibility("content-visibility", content_visibility: ContentVisibility => ContentVisibility,
        inherited: false, initial: ContentVisibility::Visible, parse: parse_content_visibility, compute: keep);
    /// `table-layout`
    TableLayout("table-layout", table_layout: TableLayout => TableLayout,
        inherited: false, initial: TableLayout::Auto, parse: parse_table_layout, compute: keep);
    /// `border-collapse`
    BorderCollapse("border-collapse", border_collapse: BorderCollapse => BorderCollapse,
        inherited: true, initial: BorderCollapse::Separate, parse: parse_border_collapse, compute: keep);
    /// `empty-cells`: whether a cell without content shows its box when borders are separate.
    EmptyCells("empty-cells", empty_cells: EmptyCells => EmptyCells,
        inherited: true, initial: EmptyCells::Show, parse: parse_empty_cells, compute: keep);
    /// `caption-side`: true for `bottom` (`block-end`), false for `top` (`block-start`).
    CaptionSide("caption-side", caption_bottom: bool => bool,
        inherited: true, initial: false, parse: parse_caption_side, compute: keep);
    /// `border-spacing` in CSS pixels, horizontal then vertical.
    BorderSpacing("border-spacing", border_spacing: [Length; 2] => [f32; 2],
        inherited: true, initial: [0.0; 2], parse: parse_border_spacing, compute: compute_border_spacing);
    /// `color-scheme` (css-color-adjust-1 §2)
    ColorScheme("color-scheme", color_scheme: ColorSchemeValue => ColorSchemeValue,
        inherited: true, initial: ColorSchemeValue::NORMAL, parse: parse_color_scheme, compute: keep);
    TextFillColor("-webkit-text-fill-color", text_fill_color: Color => Color,
        inherited: true, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    /// `color` (computed to an RGBA value; `currentcolor` here is the parent's colour)
    Color("color", color: Color => Rgba,
        inherited: true, initial: Rgba::BLACK, parse: parse_color, compute: compute_color);
    /// `background-color`
    BackgroundColor("background-color", background_color: Color => Color,
        inherited: false, initial: Color::Rgba(Rgba::TRANSPARENT), parse: parse_color, compute: compute_color_value);
    /// `box-shadow` layers, the first on top (empty for `none`).
    BoxShadow("box-shadow", box_shadow: Vec<crate::values::BoxShadow> => Vec<crate::values::ComputedBoxShadow>,
        inherited: false, initial: Vec::new(), parse: crate::values::parse_box_shadow_list, compute: compute_box_shadow);
    /// `text-shadow` layers, the first on top (empty for `none`); no spread or `inset`.
    TextShadow("text-shadow", text_shadow: Vec<crate::values::BoxShadow> => Vec<crate::values::ComputedBoxShadow>,
        inherited: true, initial: Vec::new(), parse: crate::values::parse_text_shadow_list, compute: compute_box_shadow);
    /// A loader-assigned index for a single image from a style sheet.
    ListStyleImage("list-style-image", list_style_image: (BackgroundImage, f32) => Option<(Arc<[usize]>, f32)>,
        inherited: true, initial: None, parse: parse_css_image, compute: compute_css_image);
    BackgroundImage("background-image", background_image: SpecifiedImage => BackgroundLayers,
        inherited: false, initial: Layers::one(None), parse: parse_background_layers, compute: compute_background_layers);
    /// One generated image, interpreted as an alpha mask.
    MaskImage("mask-image", mask_image: SpecifiedImage => BackgroundLayers,
        inherited: false, initial: Layers::one(None), parse: parse_mask_image, compute: compute_background_layers);
    /// Horizontal and vertical offsets within the positioning area.
    BackgroundPosition("background-position", background_position: Layers<[LengthPercentage; 2]> => Layers<[ComputedLength; 2]>,
        inherited: false, initial: Layers::one([ComputedLength::ZERO; 2]), parse: parse_position_list, compute: compute_position_list);
    /// CSS Images 3 concrete object sizing and positioning.
    ObjectFit("object-fit", object_fit: ObjectFit => ObjectFit,
        inherited: false, initial: ObjectFit::Fill, parse: parse_object_fit, compute: keep);
    /// Offsets within the content box after fitting.
    ObjectPosition("object-position", object_position: [LengthPercentage; 2] => [ComputedLength; 2],
        inherited: false, initial: [ComputedLength::Percent(0.5); 2], parse: parse_object_position, compute: compute_background_position);
    /// `object-view-box` (css-images-5 §5.4): `none` or `inset()` / `rect()` / `xywh()`.
    ObjectViewBox("object-view-box", object_view_box: Box<ObjectViewBox<LengthPercentage>> => ObjectViewBox,
        inherited: false, initial: ObjectViewBox::None, parse: parse_object_view_box, compute: compute_object_view_box);
    /// Size of a single background tile.
    BackgroundSize("background-size", background_size: Layers<BackgroundSize<LengthPercentageOrAuto>> => Layers<BackgroundSize<ComputedLengthOrAuto>>,
        inherited: false, initial: Layers::one(BackgroundSize::Explicit([ComputedLengthOrAuto::Auto; 2])), parse: parse_size_list, compute: compute_size_list);
    /// Positioning area for image sizing and offsets.
    BackgroundOrigin("background-origin", background_origin: Layers<VisualBox> => Layers<VisualBox>,
        inherited: false, initial: Layers::one(VisualBox::PaddingBox), parse: parse_origin_list, compute: keep);
    /// Painting area for the background color and image.
    BackgroundClip("background-clip", background_clip: Layers<BackgroundClip> => Layers<BackgroundClip>,
        inherited: false, initial: Layers::one(BackgroundClip::Box(VisualBox::BorderBox)), parse: parse_clip_list, compute: keep);
    /// `background-blend-mode` (compositing-1 §5.3): one mode per image layer, cycling.
    BackgroundBlendMode("background-blend-mode", background_blend_mode: Layers<MixBlendMode> => Layers<MixBlendMode>,
        inherited: false, initial: Layers::one(MixBlendMode::Normal), parse: parse_blend_mode_list, compute: keep);
    /// `transform` functions, in order (empty for `none`).
    Transform("transform", transform: SpecifiedTransform => Vec<TransformFunction>,
        inherited: false, initial: Vec::new(), parse: parse_transform, compute: compute_transform_functions);
    TransformOrigin("transform-origin", transform_origin: SpecifiedOrigin => TransformOrigin,
        inherited: false, initial: TransformOrigin::CENTER, parse: parse_transform_origin, compute: compute_origin);
    /// `translate`, `rotate` and `scale`: the one function each stands for (empty for `none`).
    Translate("translate", translate: SpecifiedTransform => Vec<TransformFunction>,
        inherited: false, initial: Vec::new(), parse: parse_translate, compute: compute_transform_functions);
    Rotate("rotate", rotate: SpecifiedTransform => Vec<TransformFunction>,
        inherited: false, initial: Vec::new(), parse: parse_rotate, compute: compute_transform_functions);
    Scale("scale", scale: SpecifiedTransform => Vec<TransformFunction>,
        inherited: false, initial: Vec::new(), parse: parse_scale, compute: compute_transform_functions);
    TransformBox("transform-box", transform_box: TransformBox => TransformBox,
        inherited: false, initial: TransformBox::ViewBox, parse: parse_transform_box, compute: keep);
    BackgroundPositionX("background-position-x", background_position_x: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_x, compute: compute_length_percentage);
    BackgroundPositionY("background-position-y", background_position_y: LengthPercentage => ComputedLength,
        inherited: false, initial: ComputedLength::ZERO, parse: parse_y, compute: compute_length_percentage);
    ContainerType("container-type", container_type: u8 => u8,
        inherited: false, initial: 0, parse: parse_container_type, compute: keep);
    BackgroundAttachment("background-attachment", background_attachment: Layers<BackgroundAttachment> => Layers<BackgroundAttachment>,
        inherited: false, initial: Layers::one(BackgroundAttachment::Scroll), parse: parse_attachment_list, compute: keep);
    /// Image tiling along each axis.
    BackgroundRepeat("background-repeat", background_repeat: Layers<BackgroundRepeat> => Layers<BackgroundRepeat>,
        inherited: false, initial: Layers::one(BackgroundRepeat::BOTH), parse: parse_repeat_list, compute: keep);
    /// `font-family`
    FontFamily("font-family", font_family: Vec<FontFamily> => Vec<FontFamily>,
        inherited: true, initial: vec![FontFamily::Generic(GenericFamily::Serif)],
        parse: parse_font_family, compute: keep);
    /// `font-size` (computed in px)
    FontSize("font-size", font_size: FontSize => f32,
        inherited: true, initial: MEDIUM_FONT_SIZE, parse: parse_font_size, compute: compute_font_size);
    /// `font-size-adjust`
    FontPalette("font-palette", font_palette: FontPalette => FontPalette,
        inherited: true, initial: FontPalette::default(), parse: parse_font_palette, compute: keep);
    FontSizeAdjust("font-size-adjust", font_size_adjust: FontSizeAdjust => FontSizeAdjust,
        inherited: true, initial: FontSizeAdjust::None, parse: parse_font_size_adjust, compute: keep);
    /// `font-weight` (computed to a number, 1 to 1000)
    FontWeight("font-weight", font_weight: FontWeight => u16,
        inherited: true, initial: 400, parse: parse_font_weight, compute: compute_font_weight);
    /// `font-style`
    FontStyle("font-style", font_style: FontStyle => FontStyle,
        inherited: true, initial: FontStyle::Normal, parse: parse_font_style, compute: keep);
    /// `font-stretch` (a percentage of the normal width; the keywords map to theirs)
    FontStretch("font-stretch", font_stretch: f32 => f32,
        inherited: true, initial: 100., parse: parse_font_stretch, compute: keep);
    /// `font-optical-sizing`
    FontOpticalSizing("font-optical-sizing", font_optical_sizing: FontOpticalSizing => FontOpticalSizing,
        inherited: true, initial: FontOpticalSizing::Auto, parse: parse_font_optical_sizing, compute: keep);
    /// `font-variation-settings`
    FontVariationSettings("font-variation-settings", font_variation_settings: FontVariationSettings => FontVariationSettings,
        inherited: true, initial: FontVariationSettings::default(), parse: parse_font_variation_settings, compute: keep);
    /// `font-variant-position`
    FontVariantPosition("font-variant-position", font_variant_position: &'static str => &'static str,
        inherited: true, initial: "normal", parse: position_variant, compute: keep);
    FontVariantEmoji("font-variant-emoji", font_variant_emoji: &'static str => &'static str,
        inherited: true, initial: "normal", parse: emoji_variant, compute: keep);
    /// `font-language-override`
    FontLanguageOverride("font-language-override", font_language_override: Option<Arc<str>> => Option<Arc<str>>,
        inherited: true, initial: None, parse: language_override, compute: keep);
    /// `font-kerning`
    FontKerning("font-kerning", font_kerning: &'static str => &'static str,
        inherited: true, initial: "auto", parse: kerning, compute: keep);
    /// `font-variant-east-asian`
    FontVariantEastAsian("font-variant-east-asian", font_variant_east_asian: VariantWords => VariantWords,
        inherited: true, initial: Default::default(), parse: east_asian, compute: keep);
    /// `font-variant-ligatures`
    FontVariantLigatures("font-variant-ligatures", font_variant_ligatures: VariantWords => VariantWords,
        inherited: true, initial: Default::default(), parse: ligatures, compute: keep);
    /// `font-variant-alternates`
    FontVariantAlternates("font-variant-alternates", font_variant_alternates: Alternates => Alternates,
        inherited: true, initial: Default::default(), parse: alternates, compute: keep);
    /// `font-feature-settings`
    FontFeatureSettings("font-feature-settings", font_feature_settings: FeatureSettings => FeatureSettings,
        inherited: true, initial: Default::default(), parse: feature_settings, compute: keep);
    /// `font-synthesis-weight`
    FontSynthesisWeight("font-synthesis-weight", font_synthesis_weight: bool => bool,
        inherited: true, initial: true, parse: synthesis_switch, compute: keep);
    /// `font-synthesis-style`
    FontSynthesisStyle("font-synthesis-style", font_synthesis_style: &'static str => &'static str,
        inherited: true, initial: "auto", parse: synthesis_style, compute: keep);
    /// `font-synthesis-small-caps`
    FontSynthesisSmallCaps("font-synthesis-small-caps", font_synthesis_small_caps: bool => bool,
        inherited: true, initial: true, parse: synthesis_switch, compute: keep);
    /// `font-synthesis-position`
    FontSynthesisPosition("font-synthesis-position", font_synthesis_position: bool => bool,
        inherited: true, initial: true, parse: synthesis_switch, compute: keep);
    /// `font-variant-caps`
    FontVariantCaps("font-variant-caps", font_variant_caps: FontVariantCaps => FontVariantCaps,
        inherited: true, initial: FontVariantCaps::Normal, parse: parse_font_variant_caps, compute: keep);
    /// `font-variant-numeric`
    FontVariantNumeric("font-variant-numeric", font_variant_numeric: FontVariantNumeric => FontVariantNumeric,
        inherited: true, initial: FontVariantNumeric::NORMAL, parse: parse_font_variant_numeric, compute: keep);
    /// `line-height`
    LineHeight("line-height", line_height: LineHeight => ComputedLineHeight,
        inherited: true, initial: ComputedLineHeight::Normal, parse: parse_line_height, compute: compute_line_height);
    /// `vertical-align`
    VerticalAlign("vertical-align", vertical_align: VerticalAlign<LengthPercentage> => VerticalAlign,
        inherited: false, initial: VerticalAlign::Baseline, parse: parse_vertical_align, compute: compute_vertical_align);
    /// Extra advance between typographic characters, relative to the used font size.
    LetterSpacing("letter-spacing", letter_spacing_value: LengthPercentage => ComputedLength,
        inherited: true, initial: ComputedLength::ZERO, parse: parse_spacing, compute: compute_length_percentage);
    /// Extra advance at word separators. Percentages resolve against the used font size.
    WordSpacing("word-spacing", word_spacing: LengthPercentage => ComputedLength,
        inherited: true, initial: ComputedLength::ZERO, parse: parse_spacing, compute: compute_length_percentage);
    /// Inherited opening and closing strings by nesting level.
    Quotes("quotes", quotes: QuotePairs => QuotePairs,
        inherited: true, initial: auto_quotes(), parse: parse_quotes, compute: keep);
    /// A replacement image or generated content list. `normal` and `none` both suppress
    /// `::before` and `::after`. Repeated matches share the declaration's text.
    Content("content", content: SpecifiedContent => Option<Content<(Arc<[usize]>, f32)>>,
        inherited: false, initial: None, parse: parse_content, compute: compute_content);
    ImageOrientation("image-orientation", image_from_exif: bool => bool,
        inherited: true, initial: true, parse: parse_image_orientation, compute: keep);
    /// `counter-reset`: names with optional reset values (default 0).
    CounterReset("counter-reset", counter_reset: CounterList => CounterList,
        inherited: false, initial: CounterList::new(), parse: parse_counter_reset, compute: keep);
    /// `counter-increment`: names with optional increments (default 1).
    CounterIncrement("counter-increment", counter_increment: CounterList => CounterList,
        inherited: false, initial: CounterList::new(), parse: parse_counter_increment, compute: keep);
    /// `counter-set`: names with optional set values (default 0).
    CounterSet("counter-set", counter_set: CounterList => CounterList,
        inherited: false, initial: CounterList::new(), parse: parse_counter_set, compute: keep);
    /// Glyph orientation within vertical lines.
    TextOrientation("text-orientation", text_orientation: TextOrientation => TextOrientation,
        inherited: true, initial: TextOrientation::Mixed, parse: parse_text_orientation, compute: keep);
    WritingMode("writing-mode", writing_mode: WritingMode => WritingMode,
        inherited: true, initial: WritingMode::HorizontalTb, parse: parse_writing_mode, compute: keep);
    UnicodeBidi("unicode-bidi", unicode_bidi: UnicodeBidi => UnicodeBidi,
        inherited: false, initial: UnicodeBidi::Normal, parse: parse_unicode_bidi, compute: keep);
    Direction("direction", direction: Direction => Direction,
        inherited: true, initial: Direction::Ltr, parse: parse_direction, compute: keep);
    TextEmphasisStyle("text-emphasis-style",text_emphasis_style: EmphasisStyle => EmphasisStyle,
        inherited: true, initial: EmphasisStyle::None, parse: parse_emphasis_style, compute: keep);
    TextEmphasisColor("text-emphasis-color",text_emphasis_color: Color => Color,
        inherited: true, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    TextEmphasisPosition("text-emphasis-position",text_emphasis_position: EmphasisPosition => EmphasisPosition,
        inherited: true, initial: EmphasisPosition::default(), parse: parse_emphasis_position, compute: keep);
    RubyPosition("ruby-position",ruby_under: bool => bool,
        inherited: true, initial: false, parse: parse_ruby_position, compute: keep);
    TextDecorationLine("text-decoration-line",text_decoration_line: DecorationLine => DecorationLine,
        inherited: false, initial: DecorationLine::default(), parse: parse_decoration_line, compute: keep);
    TextDecorationStyle("text-decoration-style",text_decoration_style: DecorationStyle => DecorationStyle,
        inherited: false, initial: DecorationStyle::Solid, parse: parse_decoration_style, compute: keep);
    TextDecorationColor("text-decoration-color",text_decoration_color: Color => Color,
        inherited: false, initial: Color::CurrentColor, parse: parse_color, compute: compute_color_value);
    TextDecorationThickness("text-decoration-thickness",text_decoration_thickness: DecorationThickness<LengthPercentage> => DecorationThickness<ComputedLength>,
        inherited: false, initial: DecorationThickness::Auto, parse: parse_thickness, compute: compute_thickness);
    TextUnderlineOffset("text-underline-offset",text_underline_offset: LengthPercentageOrAuto => ComputedLengthOrAuto,
        inherited: true, initial: ComputedLengthOrAuto::Auto, parse: parse_length_percentage_or_auto, compute: compute_or_auto);
    TextDecorationInset("text-decoration-inset",text_decoration_inset: [LengthPercentage;2] => Option<Arc<[ComputedLength;2]>>,
        inherited: false, initial: None, parse: parse_decoration_inset, compute: compute_decoration_inset);
    BoxDecorationBreak("box-decoration-break",box_decoration_clone: bool => bool,
        inherited: false, initial: false, parse: parse_decoration_break, compute: keep);
    TextDecorationSkipInk("text-decoration-skip-ink",text_decoration_skip_ink: bool => bool,
        inherited: true, initial: false, parse: parse_skip_ink, compute: keep);
    TextDecorationSkipSpaces("text-decoration-skip-spaces",text_decoration_skip_spaces: SkipSpaces => SkipSpaces,
        inherited: true, initial: SkipSpaces::Edges, parse: parse_skip_spaces, compute: keep);
    TextUnderlinePosition("text-underline-position",text_underline_position: UnderlinePosition => UnderlinePosition,
        inherited: true, initial: UnderlinePosition::Auto, parse: parse_underline_position, compute: keep);
    /// `text-align-all`
    TextAlign("text-align-all", text_align: TextAlign => TextAlign,
        inherited: true, initial: TextAlign::Start, parse: parse_text_align, compute: compute_text_align);
    TextJustify("text-justify", text_justify: &'static str => &'static str,
        inherited: true, initial: "auto", parse: parse_text_justify, compute: keep);
    TextAlignLast("text-align-last", text_align_last: Option<TextAlign> => Option<TextAlign>,
        inherited: true, initial: None, parse: parse_text_align_last, compute: compute_text_align_last);
    TextIndent("text-indent", text_indent: TextIndent<LengthPercentage> => TextIndent<ComputedLength>,
        inherited: true, initial: TextIndent::INITIAL, parse: parse_indent, compute: compute_indent);
    HangingPunctuation("hanging-punctuation", hanging_punctuation: HangingPunctuation => HangingPunctuation,
        inherited: true, initial: HangingPunctuation::default(), parse: parse_hanging_punctuation, compute: keep);
    TextWrapMode("text-wrap-mode", text_wrap_mode: bool => bool,
        inherited: true, initial: true, parse: parse_wrap_mode, compute: keep);
    TextWrapStyle("text-wrap-style", text_wrap_balance: bool => bool,
        inherited: true, initial: false, parse: parse_wrap_style, compute: keep);
    /// `text-fit`, `None` for `none`
    TextFit("text-fit", text_fit: Option<TextFit> => Option<TextFit>,
        inherited: true, initial: None, parse: parse_text_fit, compute: keep);
    WhiteSpaceCollapse("white-space-collapse", white_space: WhiteSpace => WhiteSpace,
        inherited: true, initial: WhiteSpace::Collapse, parse: parse_collapse, compute: keep);
    WhiteSpaceTrim("white-space-trim", white_space_trim: WhiteSpaceTrim => WhiteSpaceTrim,
        inherited: false, initial: WhiteSpaceTrim::default(), parse: parse_white_space_trim, compute: keep);
    TabSize("tab-size", tab_size: TabSize<Length> => TabSize<f32>,
        inherited: true, initial: TabSize::Spaces(8.), parse: parse_tab_size, compute: compute_tab_size);
    WrapInside("wrap-inside", avoid_wrap_inside: bool => bool,
        inherited: false, initial: false, parse: parse_wrap_inside, compute: keep);
    /// `line-break`
    LineBreak("line-break", line_break: LineBreak => LineBreak,
        inherited: true, initial: LineBreak::Auto, parse: parse_line_break, compute: keep);
    /// `text-transform`
    TextTransform("text-transform", text_transform: TextTransform => TextTransform,
        inherited: true, initial: TextTransform::NONE, parse: parse_text_transform, compute: keep);
    /// Explicit East Asian inter-script spacing. The UA leaves auto unspaced.
    TextAutospace("text-autospace", text_autospace: TextAutospace => TextAutospace,
        inherited: true, initial: TextAutospace::default(), parse: parse_text_autospace, compute: keep);
    /// `word-break`
    WordBreak("word-break", word_break: WordBreak => WordBreak,
        inherited: true, initial: WordBreak::Normal, parse: parse_word_break, compute: keep);
    /// `overflow-wrap`
    OverflowWrap("overflow-wrap", overflow_wrap: OverflowWrap => OverflowWrap,
        inherited: true, initial: OverflowWrap::Normal, parse: parse_overflow_wrap, compute: keep);
    Hyphens("hyphens", hyphens: Hyphens => Hyphens,
        inherited: true, initial: Hyphens::Manual, parse: parse_hyphens, compute: keep);
    HyphenateCharacter("hyphenate-character", hyphenate_character: Option<Arc<str>> => Option<Arc<str>>,
        inherited: true, initial: None, parse: parse_hyphenate_character, compute: keep);
    /// Minimum word length and minimum lengths on each side of an automatic break.
    HyphenateLimitChars("hyphenate-limit-chars", hyphenate_limit_chars: [Option<u32>; 3] => [Option<u32>; 3],
        inherited: true, initial: [None; 3], parse: parse_hyphenate_limit_chars, compute: keep);
    /// `visibility`
    Visibility("visibility", visibility: Visibility => Visibility,
        inherited: true, initial: Visibility::Visible, parse: parse_visibility, compute: keep);
    /// `list-style-type`
    ListStyleType("list-style-type", list_style_type: ListStyleType => ListStyleType,
        inherited: true, initial: ListStyleType::Disc, parse: parse_list_style_type, compute: keep);
    /// `list-style-position`
    ListStylePosition("list-style-position", list_style_position: ListStylePosition => ListStylePosition,
        inherited: true, initial: ListStylePosition::Outside, parse: parse_list_style_position, compute: keep);
    /// Ordered Filter Effects functions.
    BackdropFilter("backdrop-filter", backdrop_filter: Backdrop => Backdrop,
        inherited: false, initial: Backdrop::default(), parse: parse_backdrop, compute: keep);
    // Track backdrop isolation independently of drawing clips or blending.
    WillChange("will-change", will_change: WillChange => WillChange,
        inherited: false, initial: WillChange::default(), parse: parse_will_change, compute: keep);
    ClipPath("clip-path", clip_path: Box<ClipPath<SpecifiedShape>> => ClipPath,
        inherited: false, initial: ClipPath::None, parse: parse_clip_path, compute: compute_clip_path);
    BorderShape("border-shape", border_shape: Option<Box<BorderShape<SpecifiedShape>>> => Option<Arc<BorderShape>>,
        inherited: false, initial: None, parse: parse_border_shape, compute: compute_border_shape);
    /// `clip` (CSS 2.2 §11.1.2): `rect(top, right, bottom, left)` offsets from the
    /// border box's top left corner in px, `None` for an `auto` edge; `None` for `auto`.
    Clip("clip", clip: Option<[Option<LengthSum>; 4]> => Option<[Option<f32>; 4]>,
        inherited: false, initial: None, parse: parse_clip_rect, compute: compute_clip);
    MixBlendMode("mix-blend-mode", mix_blend_mode: MixBlendMode => MixBlendMode,
        inherited: false, initial: MixBlendMode::Normal, parse: parse_mix_blend_mode, compute: keep);
    Filter("filter", filter: Vec<FilterFunction> => Vec<FilterFunction>,
        inherited: false, initial: Vec::new(), parse: parse_filter, compute: keep);
    /// `opacity`
    Opacity("opacity", opacity: f32 => f32,
        inherited: false, initial: 1.0, parse: parse_opacity, compute: compute_opacity);
    /// `zoom` (computed as a factor; `normal` is 1)
    Zoom("zoom", zoom: ZoomFactor => f32,
        inherited: false, initial: 1.0, parse: parse_zoom, compute: compute_zoom);
    /// `stroke-width`
    StrokeWidth("stroke-width", stroke_width: LengthPercentage => ComputedLength,
        inherited: true, initial: ComputedLength::Px(1.0), parse: parse_stroke_width, compute: compute_length_percentage);
    // An empty list of an animation property is its initial value, which nearly every element has.
    /// `animation-name`, an entry for each animation, and `None` for `none`
    AnimationName("animation-name", animation_name: Vec<Option<String>> => Vec<Option<String>>,
        inherited: false, initial: Vec::new(), parse: parse_animation_names, compute: keep);
    /// `animation-duration` in milliseconds
    AnimationDuration("animation-duration", animation_duration: Vec<f32> => Vec<f32>,
        inherited: false, initial: Vec::new(), parse: parse_durations, compute: keep);
    /// `animation-timing-function`
    AnimationTimingFunction("animation-timing-function", animation_timing_function: Vec<AnimationTimingFunction> => Vec<AnimationTimingFunction>,
        inherited: false, initial: Vec::new(), parse: parse_timing_functions, compute: keep);
    /// `animation-iteration-count`
    AnimationIterationCount("animation-iteration-count", animation_iteration_count: Vec<AnimationIterationCount> => Vec<AnimationIterationCount>,
        inherited: false, initial: Vec::new(), parse: parse_animation_iteration_counts, compute: keep);
    /// `animation-direction`
    AnimationDirection("animation-direction", animation_direction: Vec<AnimationDirection> => Vec<AnimationDirection>,
        inherited: false, initial: Vec::new(), parse: keyword_list, compute: keep);
    /// `animation-delay` in milliseconds (may be negative)
    AnimationDelay("animation-delay", animation_delay: Vec<f32> => Vec<f32>,
        inherited: false, initial: Vec::new(), parse: parse_delays, compute: keep);
    /// `animation-play-state`
    AnimationPlayState("animation-play-state", animation_play_state: Vec<AnimationPlayState> => Vec<AnimationPlayState>,
        inherited: false, initial: Vec::new(), parse: keyword_list, compute: keep);
    /// `animation-fill-mode`
    AnimationFillMode("animation-fill-mode", animation_fill_mode: Vec<AnimationFillMode> => Vec<AnimationFillMode>,
        inherited: false, initial: Vec::new(), parse: keyword_list, compute: keep);
    /// `transition-property`
    TransitionProperty("transition-property", transition_property: Vec<TransitionProperty> => Vec<TransitionProperty>,
        inherited: false, initial: vec![TransitionProperty::All], parse: parse_transition_property, compute: keep);
    /// `transition-duration` in milliseconds
    TransitionDuration("transition-duration", transition_duration: Vec<f32> => Vec<f32>,
        inherited: false, initial: vec![0.0], parse: parse_durations, compute: keep);
    /// `transition-timing-function`
    TransitionTimingFunction("transition-timing-function", transition_timing_function: Vec<AnimationTimingFunction> => Vec<AnimationTimingFunction>,
        inherited: false, initial: vec![AnimationTimingFunction::Ease], parse: parse_timing_functions, compute: keep);
    /// `transition-delay` in milliseconds (may be negative)
    TransitionDelay("transition-delay", transition_delay: Vec<f32> => Vec<f32>,
        inherited: false, initial: vec![0.0], parse: parse_delays, compute: keep);
}

impl Default for ComputedValues {
    fn default() -> Self {
        ComputedValues::initial()
    }
}

macro_rules! first_line_fonts {
    ($($index:literal => $id:ident, $field:ident;)*) => {
        fn first_line_font_bit(id: LonghandId) -> Option<u32> {
            match id {
                $(LonghandId::$id => Some(1 << $index),)*
                _ => None,
            }
        }

        impl ComputedValues {
            /// CSS Pseudo 4 §2.1. The font inherited inside the first formatted line
            /// comes from the corresponding first-line parent. An inline's own
            /// declarations still apply. Text and anonymous boxes introduce no
            /// declarations of their own.
            pub fn with_first_line_font(&self, parent: &Self, first: &Self, own_box: bool) -> Option<Self> {
                let mut styled = None;
                $(if parent.$field != first.$field && self.$field == parent.$field
                    && (!own_box || self.first_line_font_overrides & (1 << $index) == 0)
                {
                    let style = styled.get_or_insert_with(|| self.clone());
                    style.copy_property(first, LonghandId::$id);
                })*
                styled
            }
        }
    };
}

first_line_fonts! {
    0 => FontFamily, font_family;
    1 => FontSize, font_size;
    2 => FontWeight, font_weight;
    3 => FontStyle, font_style;
    4 => FontStretch, font_stretch;
    5 => FontSizeAdjust, font_size_adjust;
    6 => FontVariationSettings, font_variation_settings;
    7 => LineHeight, line_height;
    8 => FontOpticalSizing, font_optical_sizing;
    9 => FontVariantPosition, font_variant_position;
    10 => FontVariantEmoji, font_variant_emoji;
    11 => FontLanguageOverride, font_language_override;
    12 => FontKerning, font_kerning;
    13 => FontVariantEastAsian, font_variant_east_asian;
    14 => FontVariantLigatures, font_variant_ligatures;
    15 => FontVariantAlternates, font_variant_alternates;
    16 => FontFeatureSettings, font_feature_settings;
    17 => FontSynthesisWeight, font_synthesis_weight;
    18 => FontSynthesisStyle, font_synthesis_style;
    19 => FontSynthesisSmallCaps, font_synthesis_small_caps;
    20 => FontSynthesisPosition, font_synthesis_position;
    21 => FontVariantCaps, font_variant_caps;
    22 => FontVariantNumeric, font_variant_numeric;
    23 => FontPalette, font_palette;
}

impl ComputedValues {
    /// CSS Flexbox 2 §5.2. The legacy box model uses its own line behavior.
    pub fn used_flex_wrap(&self) -> FlexWrap {
        if self.legacy_flex {
            FlexWrap::Nowrap
        } else {
            self.flex_wrap
        }
    }

    pub(crate) fn record_first_line_font(&mut self, id: LonghandId, winner: &PropertyDeclaration) {
        if let Some(mask) = first_line_font_bit(id)
            && !matches!(winner.typed(), PropertyDeclaration::CssWide(_, keyword) if *keyword != CssWideKeyword::Initial)
        {
            self.first_line_font_overrides |= mask;
        }
    }

    fn set_written(&mut self, id: LonghandId, value: Option<Arc<[ComponentValue]>>) {
        match value {
            Some(value) => {
                Arc::make_mut(self.written.get_or_insert_default()).insert(id, value);
            }
            None => {
                if let Some(written) = &mut self.written
                    && written.contains_key(&id)
                {
                    Arc::make_mut(written).remove(&id);
                }
            }
        }
    }

    /// Resolve horizontal aliases and suppress unused border widths for layout.
    pub fn finish(&mut self) {
        // The UA gives annotations half-size text unless the author
        // supplied a size. Descendants inherit the reduced size too.
        if std::mem::take(&mut self.default_ruby_size) && self.display == Display::RubyText {
            self.font_size *= 0.5;
            self.font_size_keyword = self.font_size_keyword.map(|scale| scale * 0.5);
        }
        self.letter_spacing = self.letter_spacing_value.resolve(Some(self.font_size));
        // css-overflow-3 §3: visible/clip beside a scrolling value compute to auto/hidden.
        if self.overflow_x.scrolls() != self.overflow_y.scrolls() {
            let fix = |o: Overflow| match o {
                Overflow::Visible => Overflow::Auto,
                Overflow::Clip => Overflow::Hidden,
                other => other,
            };
            self.overflow_x = fix(self.overflow_x);
            self.overflow_y = fix(self.overflow_y);
        }
        (self.margin_inline_start, self.margin_inline_end) = match self.direction {
            Direction::Ltr => (self.margin_left, self.margin_right),
            Direction::Rtl => (self.margin_right, self.margin_left),
        };
        (self.padding_inline_start, self.padding_inline_end) = match self.direction {
            Direction::Ltr => (self.padding_left, self.padding_right),
            Direction::Rtl => (self.padding_right, self.padding_left),
        };
        (self.padding_block_start, self.padding_block_end) = match self.writing_mode {
            WritingMode::HorizontalTb => (self.padding_top, self.padding_bottom),
            WritingMode::VerticalLr | WritingMode::SidewaysLr => (self.padding_left, self.padding_right),
            WritingMode::VerticalRl | WritingMode::SidewaysRl => (self.padding_right, self.padding_left),
        };
        self.computed_border_widths.get_or_insert([
            self.border_top_width,
            self.border_right_width,
            self.border_bottom_width,
            self.border_left_width,
        ]);
        let none = |s: BorderStyle| matches!(s, BorderStyle::None | BorderStyle::Hidden);
        if none(self.border_top_style) {
            self.border_top_width = 0.0;
        }
        if none(self.border_right_style) {
            self.border_right_width = 0.0;
        }
        if none(self.border_bottom_style) {
            self.border_bottom_width = 0.0;
        }
        if none(self.border_left_style) {
            self.border_left_width = 0.0;
        }
    }

    /// Whether the box is a scroll container (css-overflow-3 §3): either axis is
    /// `hidden`, `scroll` or `auto` (after the computed fixup, then both are).
    pub fn is_scroll_container(&self) -> bool {
        self.overflow_x.scrolls() || self.overflow_y.scrolls()
    }

    /// Whether either axis clips or scrolls (anything but `visible` on both).
    pub fn overflow_not_visible(&self) -> bool {
        self.overflow_x.clips() || self.overflow_y.clips()
    }

    /// The overflow per axis the box's painting clips by: paint containment clips a
    /// `visible` axis like `clip` (css-contain-2 §3.4).
    pub fn painted_overflow(&self) -> (Overflow, Overflow) {
        let paint = |o: Overflow| {
            if self.contain.paint && o == Overflow::Visible {
                Overflow::Clip
            } else {
                o
            }
        };
        (paint(self.overflow_x), paint(self.overflow_y))
    }

    /// A colour resolved against this element's `color`.
    pub fn resolve_color(&self, color: Color) -> Rgba {
        color.resolve(self.color)
    }

    /// The used line height in px for this element's font (`normal` is 1.2 times the font
    /// size until the text interface's font metrics reach the cascade), clamped to
    /// [`MAX_LENGTH`](crate::values::MAX_LENGTH).
    pub fn line_height_px(&self) -> f32 {
        clamp_length(match self.line_height {
            ComputedLineHeight::Normal => self.font_size * 1.2,
            ComputedLineHeight::Number(n) => self.font_size * n,
            ComputedLineHeight::Px(px) => px,
        })
    }

    /// What `1lh` is on this element, to be measured with its face where that is `normal`.
    pub fn line_unit(&self) -> crate::values::LineUnit {
        use crate::values::LineUnit;
        match self.line_height {
            ComputedLineHeight::Normal => LineUnit::Normal(self.font_size),
            _ => LineUnit::Px(self.line_height_px()),
        }
    }

    /// The transition that applies to `property` (ASCII case-insensitive), if
    /// any: the first `transition-property` entry that is `all` or names it.
    /// The duration, timing-function and delay lists are matched to the
    /// property list by repetition, and truncated past its length.
    pub fn transition_for(&self, property: &str) -> Option<ResolvedTransition> {
        let property = property.to_ascii_lowercase();
        let index = self.transition_property.iter().position(|entry| match entry {
            TransitionProperty::All => true,
            TransitionProperty::None => false,
            TransitionProperty::Named(name) => name == &property,
        })?;
        let duration_ms = if self.transition_duration.is_empty() {
            0.0
        } else {
            self.transition_duration[index % self.transition_duration.len()]
        };
        let delay_ms = if self.transition_delay.is_empty() {
            0.0
        } else {
            self.transition_delay[index % self.transition_delay.len()]
        };
        let timing_function = if self.transition_timing_function.is_empty() {
            AnimationTimingFunction::Ease
        } else {
            self.transition_timing_function[index % self.transition_timing_function.len()].clone()
        };
        Some(ResolvedTransition {
            duration_ms,
            delay_ms,
            timing_function,
        })
    }

    /// The current value of `property` transitioning from `from` to `to` at
    /// `elapsed_ms`: its transition's interpolation, or `to` at once when
    /// the property has no transition.
    pub fn transition_value(&self, property: &str, from: f32, to: f32, elapsed_ms: f32) -> f32 {
        match self.transition_for(property) {
            Some(transition) => transition.value_at(from, to, elapsed_ms),
            None => to,
        }
    }
}

// ---- compute functions ----

fn keep<T: Clone>(value: &T, _cx: &ComputeContext<'_>) -> T {
    value.clone()
}

fn compute_or_auto(value: &LengthPercentageOrAuto, cx: &ComputeContext<'_>) -> ComputedLengthOrAuto {
    value.compute(&cx.lengths)
}

fn compute_length_percentage(value: &LengthPercentage, cx: &ComputeContext<'_>) -> ComputedLength {
    value.compute(&cx.lengths)
}

fn compute_or_none(value: &LengthPercentageOrNone, cx: &ComputeContext<'_>) -> ComputedLengthOrNone {
    match value {
        LengthPercentageOrNone::None => ComputedLengthOrNone::None,
        LengthPercentageOrNone::Intrinsic(v) => ComputedLengthOrNone::Intrinsic(*v),
        LengthPercentageOrNone::LengthPercentage(lp) => ComputedLengthOrNone::Length(lp.compute(&cx.lengths)),
    }
}

fn compute_length(value: &Length, cx: &ComputeContext<'_>) -> f32 {
    value.to_px(&cx.lengths)
}

fn compute_overflow_clip_margin(
    value: &OverflowClipMargin<Length>,
    cx: &ComputeContext<'_>,
) -> OverflowClipMargin<f32> {
    OverflowClipMargin {
        edge: value.edge,
        margin: value.margin.to_px(&cx.lengths),
    }
}

fn compute_border_spacing(value: &[Length; 2], cx: &ComputeContext<'_>) -> [f32; 2] {
    value.map(|length| length.to_px(&cx.lengths))
}

fn compute_box_shadow(
    value: &[crate::values::BoxShadow],
    cx: &ComputeContext<'_>,
) -> Vec<crate::values::ComputedBoxShadow> {
    value
        .iter()
        .map(|layer| {
            let mut computed = layer.compute(&cx.lengths);
            computed.color = computed.color.for_scheme(cx.color_scheme);
            computed
        })
        .collect()
}

fn compute_corner(value: &CornerRadius, cx: &ComputeContext<'_>) -> ComputedCornerRadius {
    ComputedCornerRadius(value.0.compute(&cx.lengths), value.1.compute(&cx.lengths))
}

fn compute_color(value: &Color, cx: &ComputeContext<'_>) -> Rgba {
    value.for_scheme(cx.color_scheme).resolve(cx.parent.color)
}

fn compute_color_value(value: &Color, cx: &ComputeContext<'_>) -> Color {
    value.for_scheme(cx.color_scheme)
}

fn compute_optional_color(value: &Option<Color>, cx: &ComputeContext<'_>) -> Option<Color> {
    value.map(|color| color.for_scheme(cx.color_scheme))
}

// CSS Fonts 4 §2.5 leaves the absolute keyword table to the UA. Use
// whole CSS pixels for its entries so successive em boxes share crisp
// edges. Explicit lengths and family adjustments remain fractional.
pub(crate) fn keyword_pixels(scale: f32) -> f32 {
    (MEDIUM_FONT_SIZE * scale).round()
}

/// The computed font size, from 0 to [`MAX_FONT_SIZE`].
fn compute_font_size(value: &FontSize, cx: &ComputeContext<'_>) -> f32 {
    let parent = cx.parent.font_size;
    let size = match *value {
        FontSize::Length(value) => value.compute(&cx.lengths).resolve(Some(parent)),
        FontSize::Keyword(factor) => keyword_pixels(factor),
        FontSize::Larger => parent * 1.2,
        FontSize::Smaller => parent / 1.2,
    };
    clamp_length(size).clamp(0.0, MAX_FONT_SIZE)
}

/// `bolder` and `lighter` from the parent's weight (CSS Fonts 4's table).
fn compute_font_weight(value: &FontWeight, cx: &ComputeContext<'_>) -> u16 {
    let parent = cx.parent.font_weight;
    match *value {
        FontWeight::Absolute(w) => w,
        FontWeight::Bolder => match parent {
            0..=349 => 400,
            350..=549 => 700,
            _ => parent.max(900),
        },
        FontWeight::Lighter => match parent {
            0..=99 => parent,
            100..=549 => 100,
            550..=749 => 400,
            _ => 700,
        },
    }
}

fn compute_line_height(value: &LineHeight, cx: &ComputeContext<'_>) -> ComputedLineHeight {
    match *value {
        LineHeight::Normal => ComputedLineHeight::Normal,
        LineHeight::Number(n) => ComputedLineHeight::Number(n),
        LineHeight::Length(value) => {
            ComputedLineHeight::Px(value.compute(&cx.lengths).resolve(Some(cx.lengths.font_size)))
        }
    }
}

fn compute_vertical_align(value: &VerticalAlign<LengthPercentage>, cx: &ComputeContext<'_>) -> VerticalAlign {
    use VerticalAlign::*;
    match *value {
        Baseline => Baseline,
        Sub => Sub,
        Super => Super,
        Top => Top,
        TextTop => TextTop,
        Middle => Middle,
        Bottom => Bottom,
        TextBottom => TextBottom,
        Length(length) => Length(length.compute(&cx.lengths)),
    }
}

fn compute_opacity(value: &f32, _cx: &ComputeContext<'_>) -> f32 {
    value.clamp(0.0, 1.0)
}

// ---- parse functions ----

/// The values of a type that is nothing but keywords, by the words they are written with. The
/// first word of a value is the one it is serialised as.
pub(crate) trait Keyword: Copy + PartialEq + 'static {
    const WORDS: &'static [(&'static str, Self)];

    fn word(self) -> &'static str {
        Self::WORDS
            .iter()
            .find(|(_, value)| *value == self)
            .map_or("", |(word, _)| word)
    }
}

fn keyword_of<T: Clone>(input: &mut ValueParser<'_>, table: &[(&str, T)]) -> Option<T> {
    let ident = input.ident()?;
    table.iter().find(|(name, _)| *name == ident).map(|(_, v)| v.clone())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}
impl FlexDirection {
    pub fn row(self) -> bool {
        matches!(self, Self::Row | Self::RowReverse)
    }
}
impl Keyword for FlexDirection {
    const WORDS: &'static [(&'static str, FlexDirection)] = &[
        ("row", FlexDirection::Row),
        ("row-reverse", FlexDirection::RowReverse),
        ("column", FlexDirection::Column),
        ("column-reverse", FlexDirection::ColumnReverse),
    ];
}
fn parse_flex_direction(p: &mut ValueParser<'_>) -> Option<FlexDirection> {
    keyword_of(p, FlexDirection::WORDS)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlexWrap {
    Nowrap,
    Wrap,
    WrapReverse,
    Balance,
    BalanceReverse,
}
fn parse_flex_line_count(p: &mut ValueParser<'_>) -> Option<i32> {
    parse_column_count(p)?
}
fn parse_flex_wrap(p: &mut ValueParser<'_>) -> Option<FlexWrap> {
    if p.keyword("nowrap") {
        return Some(FlexWrap::Nowrap);
    }
    let balance = p.keyword("balance");
    let reverse = p.keyword("wrap-reverse");
    if !reverse && !p.keyword("wrap") && !balance {
        return None;
    }
    Some(match (balance || p.keyword("balance"), reverse) {
        (true, true) => FlexWrap::BalanceReverse,
        (true, false) => FlexWrap::Balance,
        (false, true) => FlexWrap::WrapReverse,
        (false, false) => FlexWrap::Wrap,
    })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alignment {
    Auto,
    Normal,
    Stretch,
    Center,
    Start,
    End,
    FlowStart,
    FlowEnd,
    SelfStart,
    SelfEnd,
    FlexStart,
    FlexEnd,
    Left,
    Right,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    Baseline,
    LastBaseline,
    SafeCenter,
    SafeEnd,
    SafeFlexEnd,
    SafeFlexStart,
    SafeSelfEnd,
    SafeLeft,
    SafeRight,
}

impl Keyword for Alignment {
    // `parse_alignment` reads them, because each property takes only some.
    const WORDS: &'static [(&'static str, Alignment)] = &[
        ("auto", Alignment::Auto),
        ("normal", Alignment::Normal),
        ("stretch", Alignment::Stretch),
        ("center", Alignment::Center),
        ("start", Alignment::Start),
        ("end", Alignment::End),
        ("flow-start", Alignment::FlowStart),
        ("flow-end", Alignment::FlowEnd),
        ("self-start", Alignment::SelfStart),
        ("self-end", Alignment::SelfEnd),
        ("flex-start", Alignment::FlexStart),
        ("flex-end", Alignment::FlexEnd),
        ("left", Alignment::Left),
        ("right", Alignment::Right),
        ("space-between", Alignment::SpaceBetween),
        ("space-around", Alignment::SpaceAround),
        ("space-evenly", Alignment::SpaceEvenly),
        ("baseline", Alignment::Baseline),
        ("last baseline", Alignment::LastBaseline),
        ("safe center", Alignment::SafeCenter),
        ("safe end", Alignment::SafeEnd),
        ("safe flex-end", Alignment::SafeFlexEnd),
        ("safe flex-start", Alignment::SafeFlexStart),
        ("safe self-end", Alignment::SafeSelfEnd),
        ("safe left", Alignment::SafeLeft),
        ("safe right", Alignment::SafeRight),
    ];
}

fn parse_align_items(p: &mut ValueParser<'_>) -> Option<Alignment> {
    parse_alignment(p, L::AlignItems)
}
fn parse_align_self(p: &mut ValueParser<'_>) -> Option<Alignment> {
    parse_alignment(p, L::AlignSelf)
}
fn parse_align_content(p: &mut ValueParser<'_>) -> Option<Alignment> {
    parse_alignment(p, L::AlignContent)
}
fn parse_justify_content(p: &mut ValueParser<'_>) -> Option<Alignment> {
    parse_alignment(p, L::JustifyContent)
}

fn parse_alignment(p: &mut ValueParser<'_>, property: L) -> Option<Alignment> {
    use Alignment as A;
    let content = matches!(property, L::AlignContent | L::JustifyContent);
    let safe = p.keyword("safe");
    if !safe && !p.keyword("unsafe") {
        if property == L::AlignSelf && p.keyword("auto") {
            return Some(A::Auto);
        }
        if property != L::JustifyContent {
            if p.keyword("last") {
                return p.keyword("baseline").then_some(A::LastBaseline);
            }
            if p.keyword("first") {
                return p.keyword("baseline").then_some(A::Baseline);
            }
            if p.keyword("baseline") {
                return Some(A::Baseline);
            }
        }
        if let Some(a) = p.attempt(|p| keyword_of(p, &[("normal", A::Normal), ("stretch", A::Stretch)])) {
            return Some(a);
        }
        if content
            && let Some(a) = p.attempt(|p| {
                keyword_of(
                    p,
                    &[
                        ("space-between", A::SpaceBetween),
                        ("space-around", A::SpaceAround),
                        ("space-evenly", A::SpaceEvenly),
                    ],
                )
            })
        {
            return Some(a);
        }
    }
    let value = keyword_of(
        p,
        &[
            ("center", A::Center),
            ("start", A::Start),
            ("end", A::End),
            ("flow-start", A::FlowStart),
            ("flow-end", A::FlowEnd),
            ("self-start", A::SelfStart),
            ("self-end", A::SelfEnd),
            ("flex-start", A::FlexStart),
            ("flex-end", A::FlexEnd),
            ("left", A::Left),
            ("right", A::Right),
        ],
    )?;
    Some(match value {
        A::SelfStart | A::SelfEnd if content => return None,
        A::Left | A::Right if property != L::JustifyContent => return None,
        A::Center if safe => A::SafeCenter,
        A::SelfEnd if safe => A::SafeSelfEnd,
        A::End if safe => A::SafeEnd,
        A::FlexEnd if safe => A::SafeFlexEnd,
        A::FlexStart if safe => A::SafeFlexStart,
        A::Left if safe => A::SafeLeft,
        A::Right if safe => A::SafeRight,
        _ => value,
    })
}
/// The most tracks an explicit grid may have on one axis. A longer list makes its declaration
/// invalid: this is the only track list that is refused for what layout can do.
pub const MAX_GRID_TRACKS: usize = 1024;

/// The most counter names one declaration may set.
pub const MAX_COUNTERS: usize = 1024;
/// The most UTF-8 bytes a counter name may use.
pub const MAX_COUNTER_NAME_BYTES: usize = 1024;

/// A sizing function of a track (css-grid-2 §7.2.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrackBreadth<T = ComputedLength> {
    Length(T),
    /// Only as a maximum.
    Fr(f32),
    Auto,
    MinContent,
    MaxContent,
}

/// How a track is sized.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridTrack<T = ComputedLength> {
    /// `minmax(min, max)`. A breadth on its own is both, but a flexible one has the minimum `auto`.
    MinMax(TrackBreadth<T>, TrackBreadth<T>),
    FitContent(T),
}

impl<T> GridTrack<T> {
    pub const AUTO: Self = Self::MinMax(TrackBreadth::Auto, TrackBreadth::Auto);

    pub const fn fr(factor: f32) -> Self {
        Self::MinMax(TrackBreadth::Auto, TrackBreadth::Fr(factor))
    }

    /// Whether the track has a length to count `auto-fill` repetitions with, as every track beside
    /// an automatic repeat must (`<fixed-size>`, css-grid-2 §7.2).
    fn has_length(&self) -> bool {
        matches!(
            self,
            Self::MinMax(TrackBreadth::Length(_), _) | Self::MinMax(_, TrackBreadth::Length(_))
        )
    }

    /// The same track with its lengths changed.
    pub fn map<U>(self, mut length: impl FnMut(T) -> U) -> GridTrack<U> {
        let mut breadth = |breadth| match breadth {
            TrackBreadth::Length(l) => TrackBreadth::Length(length(l)),
            TrackBreadth::Fr(n) => TrackBreadth::Fr(n),
            TrackBreadth::Auto => TrackBreadth::Auto,
            TrackBreadth::MinContent => TrackBreadth::MinContent,
            TrackBreadth::MaxContent => TrackBreadth::MaxContent,
        };
        match self {
            Self::MinMax(min, max) => GridTrack::MinMax(breadth(min), breadth(max)),
            Self::FitContent(limit) => GridTrack::FitContent(length(limit)),
        }
    }
}

impl GridTrack {
    pub const fn px(size: f32) -> Self {
        let size = TrackBreadth::Length(ComputedLength::Px(size));
        Self::MinMax(size, size)
    }
}

/// The one automatic repeat a track list may have.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoRepeat {
    /// Its pattern in [`GridTracks::sizes`].
    pub tracks: std::ops::Range<usize>,
    /// The names of its pattern in [`GridTracks::names`].
    pub names: std::ops::Range<usize>,
    /// `auto-fit`: tracks without items collapse.
    pub fit: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GridTracks<T = ComputedLength> {
    pub sizes: Arc<[GridTrack<T>]>,
    /// Each name with the index of its line, in the order they are written.
    pub names: Arc<[(usize, Arc<str>)]>,
    pub subgrid: bool,
    /// Subgrid line lists (including empty ones) and the auto-fill pattern.
    pub line_lists: usize,
    /// The pattern is in `sizes` and `names` once, until layout knows how often it fits.
    pub auto_repeat: Option<AutoRepeat>,
    pub name_repeat: Option<std::ops::Range<usize>>,
}

impl<T> Default for GridTracks<T> {
    fn default() -> Self {
        Self {
            sizes: Arc::default(),
            names: Arc::default(),
            subgrid: false,
            line_lists: 0,
            auto_repeat: None,
            name_repeat: None,
        }
    }
}

impl<T: Copy> GridTracks<T> {
    /// The same list with the lengths of its tracks changed.
    pub fn map<U>(&self, mut length: impl FnMut(T) -> U) -> GridTracks<U> {
        GridTracks {
            sizes: self.sizes.iter().map(|track| track.map(&mut length)).collect(),
            names: self.names.clone(),
            subgrid: self.subgrid,
            line_lists: self.line_lists,
            auto_repeat: self.auto_repeat.clone(),
            name_repeat: self.name_repeat.clone(),
        }
    }

    /// The list with the pattern of its automatic repeat `count` times. `auto_repeat` then
    /// has all of them.
    pub fn repeated(&self, count: usize) -> Self {
        let Some(AutoRepeat { tracks, names, fit }) = self.auto_repeat.clone() else {
            return self.clone();
        };
        let step = tracks.len();
        let shifted = |names: std::ops::Range<usize>, by: usize, back: usize| {
            self.names[names]
                .iter()
                .map(move |(line, name)| (line + by - back, name.clone()))
        };
        Self {
            sizes: self.sizes[..tracks.start]
                .iter()
                .chain(self.sizes[tracks.clone()].iter().cycle().take(count * step))
                .chain(&self.sizes[tracks.end..])
                .copied()
                .collect(),
            names: shifted(0..names.start, 0, 0)
                .chain((0..count).flat_map(|copy| shifted(names.clone(), copy * step, 0)))
                .chain(shifted(names.end..self.names.len(), count * step, step))
                .collect(),
            auto_repeat: Some(AutoRepeat {
                tracks: tracks.start..tracks.start + count * step,
                names: names.start..names.start + count * names.len(),
                fit,
            }),
            ..self.clone()
        }
    }
}

fn compute_grid_tracks(value: &GridTracks<LengthPercentage>, cx: &ComputeContext<'_>) -> GridTracks {
    value.map(|length| length.compute(&cx.lengths))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum GridLine {
    #[default]
    Auto,
    Line(i32, Option<Arc<str>>),
    Name(Arc<str>),
    Span(usize, Option<Arc<str>>),
}

fn grid_name(p: &mut ValueParser<'_>) -> Option<Arc<str>> {
    let Token::Ident(n) = p.next_token()? else { return None };
    (![
        "auto",
        "span",
        "default",
        "initial",
        "inherit",
        "unset",
        "revert",
        "revert-layer",
    ]
    .iter()
    .any(|k| n.eq_ignore_ascii_case(k)))
    .then(|| Arc::from(n.as_str()))
}

fn grid_line(p: &mut ValueParser<'_>) -> Option<GridLine> {
    if p.keyword("auto") {
        return Some(GridLine::Auto);
    }
    let leading = p.keyword("span");
    // A calculation is rounded and brought into the range, where a plain number out of it is wrong.
    let mut calculated = false;
    let mut number = |p: &mut ValueParser<'_>| {
        p.attempt(integer).or_else(|| {
            let most = (MAX_GRID_TRACKS + 1) as f64;
            let value = (p.number_math()? + 0.5).floor().clamp(-most, most);
            calculated = true;
            Some(value as i32)
        })
    };
    let mut n = number(p);
    let name = p.attempt(grid_name);
    if n.is_none() && name.is_some() {
        n = number(p);
    }
    if n.is_none() && name.is_none() {
        return None;
    }
    let span = leading || p.keyword("span");
    if calculated {
        n = n.map(|n| match n {
            n if span => n.clamp(1, MAX_GRID_TRACKS as i32),
            0 => 1,
            n => n,
        });
    }
    if span {
        let n = n.unwrap_or(1);
        return (n > 0 && n as usize <= MAX_GRID_TRACKS).then_some(GridLine::Span(n as usize, name));
    }
    match n {
        Some(i) if i != 0 && i.unsigned_abs() as usize <= MAX_GRID_TRACKS + 1 => Some(GridLine::Line(i, name)),
        None => Some(GridLine::Name(name?)),
        _ => None,
    }
}

fn next_line(p: &mut ValueParser<'_>, id: LonghandId, fallback: &GridLine) -> Option<GridLine> {
    if p.is_exhausted() {
        return Some(if matches!(fallback, GridLine::Name(_)) {
            fallback.clone()
        } else {
            GridLine::Auto
        });
    }
    if !matches!(p.next_token()?, Token::Delim('/')) {
        return None;
    }
    p.part(id, grid_line)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GridFlow {
    /// Set during box construction for grid-lanes containers.
    pub lanes: bool,
    pub column: bool,
    pub dense: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GridLanesDirection {
    pub row: Option<bool>,
    pub fill_reverse: bool,
    pub track_reverse: bool,
}

fn grid_lanes_pack(p: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(p, &[("normal", false), ("dense", true)])
}

fn grid_lanes_direction(p: &mut ValueParser<'_>) -> Option<GridLanesDirection> {
    let mut direction = GridLanesDirection::default();
    if p.keyword("normal") {
        return Some(direction);
    }
    direction.row = p.attempt(|p| keyword_of(p, &[("row", true), ("column", false)]));
    direction.fill_reverse = p.keyword("fill-reverse");
    direction.track_reverse = p.keyword("track-reverse");
    if direction.track_reverse && !direction.fill_reverse {
        direction.fill_reverse = p.keyword("fill-reverse");
    }
    (direction != GridLanesDirection::default()).then_some(direction)
}

/// CSS Grid 3 placement tolerance. A percentage waits for the size of the grid axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum FitTolerance<L = ComputedLength> {
    /// `1em`.
    #[default]
    Normal,
    /// Every position ties, so items take the tracks in order.
    Infinite,
    Length(L),
}

fn fit_tolerance(p: &mut ValueParser<'_>) -> Option<FitTolerance<LengthPercentage>> {
    if p.keyword("normal") {
        Some(FitTolerance::Normal)
    } else if p.keyword("infinite") {
        Some(FitTolerance::Infinite)
    } else {
        parse_padding(p).map(FitTolerance::Length)
    }
}

fn compute_fit_tolerance(value: &FitTolerance<LengthPercentage>, cx: &ComputeContext<'_>) -> FitTolerance {
    match value {
        FitTolerance::Normal => FitTolerance::Normal,
        FitTolerance::Infinite => FitTolerance::Infinite,
        FitTolerance::Length(l) => FitTolerance::Length(l.compute(&cx.lengths)),
    }
}

fn grid_flow(p: &mut ValueParser<'_>) -> Option<GridFlow> {
    let dense = p.keyword("dense");
    let column = p.keyword("column");
    if !column && !p.keyword("row") && !dense {
        return None;
    }
    Some(GridFlow {
        lanes: false,
        column,
        dense: dense || p.keyword("dense"),
    })
}

fn auto_tracks(p: &mut ValueParser<'_>) -> Option<GridTracks<LengthPercentage>> {
    let mut sizes = Vec::new();
    while let Some(v) = p.next_value() {
        if sizes.len() == MAX_GRID_TRACKS {
            return None;
        }
        sizes.push(track_size(v)?);
    }
    (!sizes.is_empty()).then(|| GridTracks {
        sizes: sizes.into(),
        ..GridTracks::default()
    })
}

fn grid_tracks(p: &mut ValueParser<'_>) -> Option<GridTracks<LengthPercentage>> {
    if p.keyword("none") {
        return Some(GridTracks::default());
    }
    let subgrid = p.keyword("subgrid");
    let mut line_lists = 0;
    let mut name_repeat = None;
    let mut auto_repeat = false;
    let mut pattern = None;
    let mut fit = false;
    let mut all_have_lengths = true;
    let mut names = Vec::new();
    let mut sizes = Vec::new();
    while let Some(v) = p.next_value() {
        let mut repeating = false;
        let (count, parts) = match v {
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("repeat") => {
                let mut inner = ValueParser::new(args);
                let n = match inner.next_token()? {
                    Token::Number {
                        integer: true, value, ..
                    } if *value >= 1. => *value as usize,
                    Token::Ident(s)
                        if s.eq_ignore_ascii_case("auto-fill") || !subgrid && s.eq_ignore_ascii_case("auto-fit") =>
                    {
                        if auto_repeat {
                            return None;
                        }
                        auto_repeat = true;
                        repeating = true;
                        fit = s.eq_ignore_ascii_case("auto-fit");
                        1
                    }
                    _ => return None,
                };
                if !matches!(inner.next_token()?, Token::Comma) || inner.is_exhausted() {
                    return None;
                }
                (n, inner)
            }

            _ => (1, ValueParser::new(std::slice::from_ref(v))),
        };
        let mut parts = parts;
        let start = if subgrid { line_lists } else { sizes.len() };
        let first_name = names.len();
        while let Some(part) = parts.next_value() {
            if let ComponentValue::Block {
                kind: crate::syntax::BlockKind::Bracket,
                contents,
            } = part
            {
                let mut list = ValueParser::new(contents);
                while !list.is_exhausted() {
                    if names.len() >= MAX_GRID_TRACKS * 4 {
                        return None;
                    }
                    names.push((if subgrid { line_lists } else { sizes.len() }, grid_name(&mut list)?));
                }
                if subgrid {
                    line_lists += 1;
                }
                continue;
            }
            if subgrid || sizes.len() == MAX_GRID_TRACKS {
                return None;
            }
            let track = track_size(part)?;
            if repeating {
                // css-grid-3 §2.3 lets intrinsic tracks repeat too, but no flexible ones without
                // a length.
                if matches!(track, GridTrack::MinMax(_, TrackBreadth::Fr(_))) && !track.has_length() {
                    return None;
                }
            } else {
                all_have_lengths &= track.has_length();
            }
            sizes.push(track);
        }
        let end = if subgrid { line_lists } else { sizes.len() };
        if subgrid && repeating {
            name_repeat = Some(start..end);
        } else if repeating {
            pattern = Some(AutoRepeat {
                tracks: start..end,
                names: first_name..names.len(),
                fit,
            });
        }
        if end == start && matches!(v, ComponentValue::Block { .. }) {
            continue;
        }
        if end == start || count > (MAX_GRID_TRACKS + usize::from(subgrid) - start) / (end - start) {
            return None;
        }
        let last_name = names.len();
        if (last_name - first_name) * count + first_name > MAX_GRID_TRACKS * 4 {
            return None;
        }
        for i in 1..count {
            for j in first_name..last_name {
                names.push((names[j].0 + i * (end - start), names[j].1.clone()));
            }
            if subgrid {
                line_lists += end - start;
            } else {
                sizes.extend_from_within(start..end);
            }
        }
    }
    if auto_repeat && !all_have_lengths {
        return None;
    }
    (!sizes.is_empty() || subgrid).then(|| GridTracks {
        sizes: sizes.into(),
        names: names.into(),
        auto_repeat: pattern,
        subgrid,
        line_lists,
        name_repeat,
    })
}

fn track_size(v: &ComponentValue) -> Option<GridTrack<LengthPercentage>> {
    let mut own = ValueParser::new(std::slice::from_ref(v));
    let track = match v {
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("minmax") => {
            own = ValueParser::new(args);
            let min = track_breadth(&mut own, false)?;
            if !matches!(own.next_token()?, Token::Comma) {
                return None;
            }
            GridTrack::MinMax(min, track_breadth(&mut own, true)?)
        }
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("fit-content") => {
            own = ValueParser::new(args);
            GridTrack::FitContent(own.non_negative_length_percentage()?)
        }
        _ => match track_breadth(&mut own, true)? {
            TrackBreadth::Fr(factor) => GridTrack::fr(factor),
            breadth => GridTrack::MinMax(breadth, breadth),
        },
    };
    own.is_exhausted().then_some(track)
}

fn track_breadth(p: &mut ValueParser<'_>, flexible: bool) -> Option<TrackBreadth<LengthPercentage>> {
    let keyword = p.attempt(|p| {
        keyword_of(
            p,
            &[
                ("auto", TrackBreadth::Auto),
                ("min-content", TrackBreadth::MinContent),
                ("max-content", TrackBreadth::MaxContent),
            ],
        )
    });
    let flex = |p: &mut ValueParser<'_>| match p.next_token()? {
        Token::Dimension { value, unit, .. } if flexible && *value >= 0. && unit.eq_ignore_ascii_case("fr") => {
            Some(TrackBreadth::Fr(*value as f32))
        }
        _ => None,
    };
    keyword
        .or_else(|| p.attempt(flex))
        .or_else(|| p.non_negative_length_percentage().map(TrackBreadth::Length))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GridAreas {
    pub rows: usize,
    pub columns: usize,
    pub bounds: Arc<[Area]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub name: String,
    pub rows: std::ops::Range<usize>,
    pub columns: std::ops::Range<usize>,
}

fn grid_areas(p: &mut ValueParser<'_>) -> Option<GridAreas> {
    if p.keyword("none") {
        return Some(GridAreas::default());
    }
    let mut areas = std::collections::BTreeMap::new();
    let mut rows = 0;
    let mut columns = 0;
    while !p.is_exhausted() {
        let Token::String(row) = p.next_token()? else {
            return None;
        };
        let mut cells = row.chars().peekable();
        let mut x = 0;
        while let Some(c) = cells.next() {
            if c.is_ascii_whitespace() {
                continue;
            }
            if c == '.' {
                while cells.next_if_eq(&'.').is_some() {}
            } else {
                let valid = |c: &char| !c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
                if !valid(&c) {
                    return None;
                }
                let mut name = c.to_string();
                while let Some(ch) = cells.next_if(valid) {
                    name.push(ch)
                }
                let (area, n) = areas.entry(name.clone()).or_insert_with(|| {
                    (
                        Area {
                            name,
                            rows: rows..rows + 1,
                            columns: x..x + 1,
                        },
                        0,
                    )
                });
                area.columns.start = area.columns.start.min(x);
                area.columns.end = area.columns.end.max(x + 1);
                area.rows.end = rows + 1;
                *n += 1;
            }
            x += 1;
            if x > MAX_GRID_TRACKS {
                return None;
            }
        }
        if x == 0 || rows > 0 && columns != x || rows >= MAX_GRID_TRACKS {
            return None;
        }
        rows += 1;
        columns = x;
    }
    let mut bounds = Vec::new();
    for (area, n) in areas.into_values() {
        if n != area.rows.len() * area.columns.len() {
            return None;
        }
        bounds.push(area);
    }
    (rows > 0).then(|| GridAreas {
        rows,
        columns,
        bounds: bounds.into(),
    })
}

/// A list of tracks and the component values it was read from.
type TrackList = (GridTracks<LengthPercentage>, Vec<ComponentValue>);

#[derive(Default)]
struct Template {
    tracks: [TrackList; 2],
    implicit: [TrackList; 2],
    areas: GridAreas,
    flow: GridFlow,
}
fn grid_template(p: &mut ValueParser<'_>, grid: bool) -> Option<Template> {
    let mut axes = [Vec::new(), Vec::new()];
    let mut axis = 0;
    let mut areas = Vec::new();
    let mut auto = None;
    let mut dense = None;
    let mut needs_size = false;
    while let Some(v) = p.next_value() {
        if needs_size && track_size(v).is_none() {
            axes[0].push(ComponentValue::Token(Token::Ident("auto".into())));
        }
        needs_size = false;
        match v {
            ComponentValue::Token(Token::Delim('/')) if axis == 0 => axis = 1,
            ComponentValue::Token(Token::Ident(s)) if grid && s.eq_ignore_ascii_case("auto-flow") && auto.is_none() => {
                auto = Some(axis)
            }
            ComponentValue::Token(Token::Ident(s)) if grid && s.eq_ignore_ascii_case("dense") && dense.is_none() => {
                dense = Some(axis)
            }
            ComponentValue::Token(Token::String(_)) if axis == 0 => {
                areas.push(v.clone());
                needs_size = true
            }
            _ => axes[axis].push(v.clone()),
        }
    }
    if needs_size {
        axes[0].push(ComponentValue::Token(Token::Ident("auto".into())));
    }
    if dense.is_some() && dense != auto || auto.is_some() && (axis == 0 || !areas.is_empty()) {
        return None;
    }
    if axis == 0 && areas.is_empty() {
        return (axes[0].len() == 1 && ValueParser::new(&axes[0]).keyword("none")).then_some(Template::default());
    }
    let mut result = Template::default();
    for (i, values) in axes.iter().enumerate().take(axis + 1) {
        if values.is_empty() && (auto == Some(i) || i == 0 && !areas.is_empty()) {
            continue;
        }
        let mut parser = ValueParser::new(values);
        let list = if auto == Some(i) {
            auto_tracks(&mut parser)?
        } else {
            grid_tracks(&mut parser)?
        };
        if !parser.is_exhausted() {
            return None;
        }
        let space = [ComponentValue::Token(Token::Whitespace)];
        let written = values.iter().map(std::slice::from_ref).collect::<Vec<_>>();
        let list = (list, written.join(&space[..]));
        if auto != Some(i) {
            result.tracks[i] = list;
        } else {
            result.implicit[i] = list;
        }
    }
    if !areas.is_empty() {
        result.areas = grid_areas(&mut ValueParser::new(&areas))?;
    }
    result.flow = GridFlow {
        lanes: false,
        column: auto == Some(1),
        dense: dense.is_some(),
    };
    Some(result)
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreferredRatio {
    pub ratio: f32,
    pub auto: bool,
}

fn parse_ratio(p: &mut ValueParser<'_>) -> Option<Option<PreferredRatio>> {
    let auto = p.keyword("auto");
    if auto && p.is_exhausted() {
        return Some(None);
    }
    let w = factor(p)?;
    let h = if p
        .attempt(|p| matches!(p.next_token()?, Token::Delim('/')).then_some(()))
        .is_some()
    {
        factor(p)?
    } else {
        1.
    };
    let auto = auto || p.keyword("auto");
    let r = w / h;
    Some((r.is_finite() && r > 0.).then_some(PreferredRatio { ratio: r, auto }))
}
fn factor(p: &mut ValueParser<'_>) -> Option<f32> {
    p.attempt(|p| p.number().filter(|v| *v >= 0. && v.is_finite()))
        .or_else(|| p.non_negative_number_calc())
}
fn parse_column_count(p: &mut ValueParser<'_>) -> Option<Option<i32>> {
    parse_z_index(p).filter(|v| v.is_none_or(|n| n >= 1))
}
/// css-break-3 §3.3: an integer of at least one.
fn parse_line_count(p: &mut ValueParser<'_>) -> Option<i32> {
    parse_z_index(p).flatten().filter(|n| *n >= 1)
}
fn parse_column_width(p: &mut ValueParser<'_>) -> Option<LengthPercentageOrAuto> {
    if p.keyword("auto") {
        return Some(LengthPercentageOrAuto::Auto);
    }
    p.length()
        .filter(|l| l.value >= 0.)
        .map(|l| LengthPercentageOrAuto::LengthPercentage(LengthPercentage::Length(l)))
}
/// `column-fill`; `balance-all` is `balance` outside paged media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnFill {
    Balance,
    Auto,
}
impl Keyword for ColumnFill {
    const WORDS: &'static [(&'static str, ColumnFill)] = &[
        ("balance", ColumnFill::Balance),
        ("balance-all", ColumnFill::Balance),
        ("auto", ColumnFill::Auto),
    ];
}
fn parse_column_fill(p: &mut ValueParser<'_>) -> Option<ColumnFill> {
    keyword_of(p, ColumnFill::WORDS)
}
/// `column-wrap` (css-multicol-2 §3.6): whether columns that do not fit start a new line of them.
/// `auto` does where `column-height` is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnWrap {
    Auto,
    Nowrap,
    Wrap,
}
impl Keyword for ColumnWrap {
    const WORDS: &'static [(&'static str, ColumnWrap)] = &[
        ("auto", ColumnWrap::Auto),
        ("nowrap", ColumnWrap::Nowrap),
        ("wrap", ColumnWrap::Wrap),
    ];
}
fn parse_column_wrap(p: &mut ValueParser<'_>) -> Option<ColumnWrap> {
    keyword_of(p, ColumnWrap::WORDS)
}
/// `column-span` (css-multicol-1 §6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnSpan {
    None,
    All,
}
impl Keyword for ColumnSpan {
    const WORDS: &'static [(&'static str, ColumnSpan)] = &[("none", ColumnSpan::None), ("all", ColumnSpan::All)];
}
fn parse_column_span(p: &mut ValueParser<'_>) -> Option<ColumnSpan> {
    keyword_of(p, ColumnSpan::WORDS)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BreakInside {
    Auto,
    Avoid,
}
impl Keyword for BreakInside {
    const WORDS: &'static [(&'static str, BreakInside)] = &[
        ("auto", BreakInside::Auto),
        ("avoid", BreakInside::Avoid),
        ("avoid-page", BreakInside::Auto),
        ("avoid-column", BreakInside::Avoid),
    ];
}
fn parse_break_inside(p: &mut ValueParser<'_>) -> Option<BreakInside> {
    keyword_of(p, BreakInside::WORDS)
}
fn integer(p: &mut ValueParser<'_>) -> Option<i32> {
    parse_z_index(p)?
}
fn basis(p: &mut ValueParser<'_>) -> Option<LengthPercentageOrAuto> {
    if p.keyword("content") {
        Some(LengthPercentageOrAuto::Intrinsic(
            crate::values::IntrinsicWidth::MaxContent,
        ))
    } else {
        size_function(p, "stretch")
            .map(LengthPercentageOrAuto::Stretch)
            .or_else(|| preferred_size(p))
    }
}

fn size_function(p: &mut ValueParser<'_>, function: &str) -> Option<LengthPercentage> {
    p.attempt(|p| {
        let ComponentValue::Function { name, args } = p.next_value()? else {
            return None;
        };
        if !name.eq_ignore_ascii_case(function) {
            return None;
        }
        let mut inner = ValueParser::new(args);
        let length = inner.non_negative_length_percentage()?;
        inner.is_exhausted().then_some(length)
    })
}

// Sizing 4 §3.2 and Flexbox §7.2.3. The function also applies when
// flex-basis:auto takes the preferred size from the main-size property.
fn preferred_size(p: &mut ValueParser<'_>) -> Option<LengthPercentageOrAuto> {
    size_function(p, "fit-content")
        .map(LengthPercentageOrAuto::FitContent)
        .or_else(|| parse_width(p))
}
// Keep normal distinct from zero for subgrid inheritance.
fn gutter(p: &mut ValueParser<'_>) -> Option<LengthPercentageOrAuto> {
    if p.keyword("normal") {
        Some(LengthPercentageOrAuto::Auto)
    } else {
        parse_padding(p).map(LengthPercentageOrAuto::LengthPercentage)
    }
}
impl Keyword for Display {
    const WORDS: &'static [(&'static str, Display)] = &[
        ("none", Display::None),
        ("contents", Display::Contents),
        ("block", Display::Block),
        ("inline", Display::Inline),
        ("inline-block", Display::InlineBlock),
        ("ruby-text", Display::RubyText),
        ("flow-root", Display::FlowRoot),
        ("list-item", Display::ListItem),
        ("table", Display::Table),
        ("inline-table", Display::InlineTable),
        ("table-row-group", Display::TableRowGroup),
        ("table-header-group", Display::TableHeaderGroup),
        ("table-footer-group", Display::TableFooterGroup),
        ("table-row", Display::TableRow),
        ("table-cell", Display::TableCell),
        ("table-column-group", Display::TableColumnGroup),
        ("table-column", Display::TableColumn),
        ("table-caption", Display::TableCaption),
        ("-webkit-box", Display::WebkitBox),
        ("-webkit-inline-box", Display::WebkitInlineBox),
        ("flex", Display::Flex),
        ("inline-flex", Display::InlineFlex),
        ("grid", Display::Grid),
        ("grid-lanes", Display::GridLanes),
        ("inline-grid-lanes", Display::InlineGridLanes),
        ("inline-grid", Display::InlineGrid),
        ("-webkit-flex", Display::Flex),
        ("-webkit-inline-flex", Display::InlineFlex),
    ];
}
fn parse_display(input: &mut ValueParser<'_>) -> Option<Display> {
    // CSS Display 3 §2 and CSS Grid 3 §2: the outside and inside
    // keywords are unordered. A grid with inline outer display is
    // the same atomic inline box as the legacy inline-grid spelling.
    use Display::{Block, Grid, GridLanes, Inline, InlineGrid, InlineGridLanes};
    let first = keyword_of(input, Display::WORDS)?;
    if input.is_exhausted() {
        return Some(first);
    }
    match (first, keyword_of(input, Display::WORDS)?) {
        (Inline, Grid) | (Grid, Inline) => Some(InlineGrid),
        (Block, Grid) | (Grid, Block) => Some(Grid),
        (Inline, GridLanes) | (GridLanes, Inline) => Some(InlineGridLanes),
        (Block, GridLanes) | (GridLanes, Block) => Some(GridLanes),
        _ => None,
    }
}

impl Keyword for Float {
    const WORDS: &'static [(&'static str, Float)] =
        &[("none", Float::None), ("left", Float::Left), ("right", Float::Right)];
}
fn parse_float(input: &mut ValueParser<'_>) -> Option<Float> {
    keyword_of(input, Float::WORDS)
}

impl Keyword for Clear {
    const WORDS: &'static [(&'static str, Clear)] = &[
        ("none", Clear::None),
        ("left", Clear::Left),
        ("right", Clear::Right),
        ("both", Clear::Both),
    ];
}
fn parse_clear(input: &mut ValueParser<'_>) -> Option<Clear> {
    keyword_of(input, Clear::WORDS)
}

impl Keyword for Position {
    const WORDS: &'static [(&'static str, Position)] = &[
        ("static", Position::Static),
        ("relative", Position::Relative),
        ("absolute", Position::Absolute),
        ("fixed", Position::Fixed),
        ("sticky", Position::Sticky),
    ];
}
fn parse_position(input: &mut ValueParser<'_>) -> Option<Position> {
    keyword_of(input, Position::WORDS)
}

fn parse_z_index(input: &mut ValueParser<'_>) -> Option<Option<i32>> {
    if input.keyword("auto") {
        return Some(None);
    }
    // Keep integer syntax and precision from the token. The cast saturates at
    // the display list's supported stack levels.
    match input.next_token()? {
        Token::Number {
            value, integer: true, ..
        } => Some(Some(*value as i32)),
        _ => None,
    }
}

fn parse_length_percentage_or_auto(input: &mut ValueParser<'_>) -> Option<LengthPercentageOrAuto> {
    if input.keyword("auto") {
        return Some(LengthPercentageOrAuto::Auto);
    }
    input.length_percentage().map(LengthPercentageOrAuto::LengthPercentage)
}

fn parse_padding(input: &mut ValueParser<'_>) -> Option<LengthPercentage> {
    input.non_negative_length_percentage()
}

fn parse_width(input: &mut ValueParser<'_>) -> Option<LengthPercentageOrAuto> {
    use crate::values::IntrinsicWidth::*;
    let keywords = [
        ("min-content", MinContent),
        ("max-content", MaxContent),
        ("fit-content", FitContent),
    ];
    input
        .attempt(|p| keyword_of(p, &keywords))
        .map(LengthPercentageOrAuto::Intrinsic)
        .or_else(|| parse_size(input))
}

fn parse_size(input: &mut ValueParser<'_>) -> Option<LengthPercentageOrAuto> {
    if input.keyword("auto") {
        return Some(LengthPercentageOrAuto::Auto);
    }
    input
        .non_negative_length_percentage()
        .map(LengthPercentageOrAuto::LengthPercentage)
}

fn parse_max_size(input: &mut ValueParser<'_>) -> Option<LengthPercentageOrNone> {
    if input.keyword("none") {
        return Some(LengthPercentageOrNone::None);
    }
    match parse_width(input)? {
        LengthPercentageOrAuto::Auto | LengthPercentageOrAuto::FitContent(_) | LengthPercentageOrAuto::Stretch(_) => {
            None
        }
        LengthPercentageOrAuto::Intrinsic(v) => Some(LengthPercentageOrNone::Intrinsic(v)),
        LengthPercentageOrAuto::LengthPercentage(v) => Some(LengthPercentageOrNone::LengthPercentage(v)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineStyle {
    Auto,
    Line(BorderStyle),
}

fn parse_outline_style(input: &mut ValueParser<'_>) -> Option<OutlineStyle> {
    if input.keyword("auto") {
        return Some(OutlineStyle::Auto);
    }
    parse_border_style(input)
        .filter(|s| *s != BorderStyle::Hidden)
        .map(OutlineStyle::Line)
}

fn parse_auto_color(input: &mut ValueParser<'_>) -> Option<Option<Color>> {
    if input.keyword("auto") {
        Some(None)
    } else {
        parse_color(input).map(Some)
    }
}

fn parse_outline_width(input: &mut ValueParser<'_>) -> Option<LengthSum> {
    input
        .attempt(parse_border_width)
        .map(Into::into)
        .or_else(|| input.length_sum().filter(|v| !v.is_negative_literal()))
}

fn compute_outline_width(value: &LengthSum, cx: &ComputeContext<'_>) -> f32 {
    // Snap a positive line width down to whole pixels, with a one-pixel minimum.
    let width = value.to_px(&cx.lengths);
    if width > 0.0 { width.floor().max(1.0) } else { 0.0 }
}

fn parse_outline_offset(input: &mut ValueParser<'_>) -> Option<Option<LengthSum>> {
    if input.keyword("inset") {
        Some(None)
    } else {
        input.length_sum().map(Some)
    }
}

fn compute_outline_offset(value: &Option<LengthSum>, cx: &ComputeContext<'_>) -> Option<f32> {
    value.map(|v| v.to_px(&cx.lengths))
}

fn parse_border_width(input: &mut ValueParser<'_>) -> Option<Length> {
    if let Some(width) = input.attempt(|p| keyword_of(p, &[("thin", 1.0), ("medium", 3.0), ("thick", 5.0)])) {
        return Some(Length::px(width));
    }
    input.attempt(|p| p.length().filter(|l| l.value >= 0.0))
}

impl Keyword for BorderStyle {
    const WORDS: &'static [(&'static str, BorderStyle)] = &[
        ("none", BorderStyle::None),
        ("hidden", BorderStyle::Hidden),
        ("dotted", BorderStyle::Dotted),
        ("dashed", BorderStyle::Dashed),
        ("solid", BorderStyle::Solid),
        ("double", BorderStyle::Double),
        ("groove", BorderStyle::Groove),
        ("ridge", BorderStyle::Ridge),
        ("inset", BorderStyle::Inset),
        ("outset", BorderStyle::Outset),
    ];
}
fn parse_border_style(input: &mut ValueParser<'_>) -> Option<BorderStyle> {
    keyword_of(input, BorderStyle::WORDS)
}

fn parse_color(input: &mut ValueParser<'_>) -> Option<Color> {
    input.color()
}

fn parse_color_scheme(input: &mut ValueParser<'_>) -> Option<ColorSchemeValue> {
    if input.keyword("normal") {
        return input.is_exhausted().then_some(ColorSchemeValue::NORMAL);
    }
    let mut only = false;
    let mut seen_scheme = false;
    let mut light = false;
    let mut dark = false;
    let mut only_after = false;
    while !input.is_exhausted() {
        let word = input.ident()?;
        if word == "only" {
            if only || only_after {
                return None;
            }
            only = true;
            only_after = seen_scheme;
            continue;
        }
        if only_after || word == "normal" || word == "default" || CssWideKeyword::from_ident(&word).is_some() {
            return None;
        }
        seen_scheme = true;
        match word.as_str() {
            "light" => light = true,
            "dark" => dark = true,
            _ => {}
        }
    }
    seen_scheme.then_some(ColorSchemeValue { light, dark, only })
}

fn parse_corner_radius(input: &mut ValueParser<'_>) -> Option<CornerRadius> {
    let horizontal = input.non_negative_length_percentage()?;
    let vertical = input.non_negative_length_percentage().unwrap_or(horizontal);
    Some(CornerRadius(horizontal, vertical))
}

impl Keyword for ScrollbarWidth {
    const WORDS: &'static [(&'static str, ScrollbarWidth)] = &[
        ("auto", ScrollbarWidth::Auto),
        ("thin", ScrollbarWidth::Thin),
        ("none", ScrollbarWidth::None),
    ];
}
fn parse_scrollbar_color(input: &mut ValueParser<'_>) -> Option<Option<[Color; 2]>> {
    if input.keyword("auto") {
        return Some(None);
    }
    Some(Some([parse_color(input)?, parse_color(input)?]))
}

fn compute_scrollbar_color(value: &Option<[Color; 2]>, cx: &ComputeContext<'_>) -> Option<[Color; 2]> {
    value.map(|colors| colors.map(|color| color.for_scheme(cx.color_scheme)))
}

fn parse_scrollbar_width(input: &mut ValueParser<'_>) -> Option<ScrollbarWidth> {
    keyword_of(input, ScrollbarWidth::WORDS)
}

impl Keyword for ScrollMarkerGroup {
    const WORDS: &'static [(&'static str, ScrollMarkerGroup)] = &[
        ("none", ScrollMarkerGroup::None),
        ("before", ScrollMarkerGroup::Before),
        ("after", ScrollMarkerGroup::After),
    ];
}
fn parse_scroll_marker_group(input: &mut ValueParser<'_>) -> Option<ScrollMarkerGroup> {
    keyword_of(input, ScrollMarkerGroup::WORDS)
}

impl Keyword for BreakBetween {
    const WORDS: &'static [(&'static str, BreakBetween)] = &[
        ("auto", BreakBetween::Auto),
        ("avoid", BreakBetween::Avoid),
        ("avoid-page", BreakBetween::Auto),
        ("avoid-column", BreakBetween::Avoid),
        ("avoid-region", BreakBetween::Auto),
        ("always", BreakBetween::Forced),
        ("all", BreakBetween::Forced),
        ("page", BreakBetween::Forced),
        ("left", BreakBetween::Forced),
        ("right", BreakBetween::Forced),
        ("recto", BreakBetween::Forced),
        ("verso", BreakBetween::Forced),
        ("column", BreakBetween::Forced),
        ("region", BreakBetween::Auto),
    ];
}
fn parse_break_between(input: &mut ValueParser<'_>) -> Option<BreakBetween> {
    keyword_of(input, BreakBetween::WORDS)
}

fn parse_scroll_target_group(input: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(input, &[("none", false), ("auto", true)])
}

impl Keyword for BoxSizing {
    const WORDS: &'static [(&'static str, BoxSizing)] = &[
        ("content-box", BoxSizing::ContentBox),
        ("border-box", BoxSizing::BorderBox),
    ];
}
fn parse_box_sizing(input: &mut ValueParser<'_>) -> Option<BoxSizing> {
    keyword_of(input, BoxSizing::WORDS)
}

/// `content-visibility` (css-contain-2 §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContentVisibility {
    Visible,
    /// The element's contents are skipped.
    Hidden,
    /// Containment applies; contents are skipped only while off screen (not modelled).
    Auto,
}

impl Keyword for ContentVisibility {
    const WORDS: &'static [(&'static str, ContentVisibility)] = &[
        ("visible", ContentVisibility::Visible),
        ("hidden", ContentVisibility::Hidden),
        ("auto", ContentVisibility::Auto),
    ];
}
fn parse_content_visibility(input: &mut ValueParser<'_>) -> Option<ContentVisibility> {
    keyword_of(input, ContentVisibility::WORDS)
}

fn contain_intrinsic_length(input: &mut ValueParser<'_>) -> Option<Option<Length>> {
    // The remembered size for 'auto' is absent until the engine can skip contents.
    input.keyword("auto");
    if input.keyword("none") {
        Some(None)
    } else {
        input.length().filter(|length| length.value >= 0.).map(Some)
    }
}

fn compute_contain_intrinsic_length(value: &Option<Length>, cx: &ComputeContext<'_>) -> Option<f32> {
    value.as_ref().map(|value| compute_length(value, cx))
}

fn parse_contain(input: &mut ValueParser<'_>) -> Option<Containment> {
    if input.keyword("none") {
        return Some(Containment::NONE);
    }
    let mut seen = Vec::new();
    while let Some(word) = input.ident() {
        if !matches!(
            word.as_str(),
            "size" | "inline-size" | "layout" | "style" | "paint" | "strict" | "content"
        ) || seen.contains(&word)
        {
            return None;
        }
        seen.push(word);
    }
    if seen.is_empty()
        || seen.len() > 1 && seen.iter().any(|w| matches!(w.as_str(), "strict" | "content"))
        || seen.iter().any(|w| w == "size") && seen.iter().any(|w| w == "inline-size")
    {
        return None;
    }
    Some(Containment {
        any: seen
            .iter()
            .any(|w| matches!(w.as_str(), "layout" | "paint" | "strict" | "content")),
        paint: seen
            .iter()
            .any(|w| matches!(w.as_str(), "paint" | "strict" | "content")),
        size: seen.iter().any(|w| matches!(w.as_str(), "size" | "strict")),
        inline_size: seen.iter().any(|w| w == "inline-size"),
    })
}

impl Keyword for TableLayout {
    const WORDS: &'static [(&'static str, TableLayout)] = &[("auto", TableLayout::Auto), ("fixed", TableLayout::Fixed)];
}
fn parse_table_layout(input: &mut ValueParser<'_>) -> Option<TableLayout> {
    keyword_of(input, TableLayout::WORDS)
}

fn parse_caption_side(input: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(
        input,
        &[
            ("top", false),
            ("block-start", false),
            ("bottom", true),
            ("block-end", true),
        ],
    )
}

impl Keyword for BorderCollapse {
    const WORDS: &'static [(&'static str, BorderCollapse)] = &[
        ("separate", BorderCollapse::Separate),
        ("collapse", BorderCollapse::Collapse),
    ];
}
fn parse_border_collapse(input: &mut ValueParser<'_>) -> Option<BorderCollapse> {
    keyword_of(input, BorderCollapse::WORDS)
}

/// `empty-cells`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptyCells {
    Show,
    Hide,
}

impl Keyword for EmptyCells {
    const WORDS: &'static [(&'static str, EmptyCells)] = &[("show", EmptyCells::Show), ("hide", EmptyCells::Hide)];
}
fn parse_empty_cells(input: &mut ValueParser<'_>) -> Option<EmptyCells> {
    keyword_of(input, EmptyCells::WORDS)
}

fn parse_border_spacing(input: &mut ValueParser<'_>) -> Option<[Length; 2]> {
    let horizontal = input.length()?;
    let vertical = input.length().unwrap_or(horizontal);
    (horizontal.value >= 0.0 && vertical.value >= 0.0).then_some([horizontal, vertical])
}

pub(crate) fn parse_font_family(input: &mut ValueParser<'_>) -> Option<Vec<FontFamily>> {
    let mut families = Vec::new();
    loop {
        families.push(match input.next_token()? {
            Token::String(name) => FontFamily::Named(name.clone()),
            Token::Ident(first) => {
                let mut name = first.clone();
                let mut single = true;
                while let Some(word) = input.attempt(|p| match p.next_token()? {
                    Token::Ident(word) => Some(word),
                    _ => None,
                }) {
                    single = false;
                    name.push(' ');
                    name.push_str(word);
                }
                if single {
                    match name.to_ascii_lowercase().as_str() {
                        "serif" => FontFamily::Generic(GenericFamily::Serif),
                        "sans-serif" => FontFamily::Generic(GenericFamily::SansSerif),
                        "monospace" => FontFamily::Generic(GenericFamily::Monospace),
                        "cursive" => FontFamily::Generic(GenericFamily::Cursive),
                        "fantasy" => FontFamily::Generic(GenericFamily::Fantasy),
                        "system-ui" => FontFamily::Generic(GenericFamily::SystemUi),
                        _ if CssWideKeyword::from_ident(&name).is_some() || name.eq_ignore_ascii_case("default") => {
                            return None;
                        }
                        _ => FontFamily::Named(name),
                    }
                } else {
                    FontFamily::Named(name)
                }
            }
            _ => return None,
        });
        if input.is_exhausted() {
            return Some(families);
        }
        if !matches!(input.next_token(), Some(Token::Comma)) {
            return None;
        }
    }
}

fn parse_font_size_adjust(input: &mut ValueParser<'_>) -> Option<FontSizeAdjust> {
    use FontSizeAdjust::*;
    if input.keyword("none") {
        return Some(None);
    }
    use FontSizeAdjustMetric as M;
    let metric = if input.keyword("cap-height") {
        M::CapHeight
    } else if input.keyword("ch-width") {
        M::ChWidth
    } else if input.keyword("ic-width") {
        M::IcWidth
    } else if input.keyword("ic-height") {
        M::IcHeight
    } else {
        input.keyword("ex-height");
        M::ExHeight
    };
    if input.keyword("from-font") {
        return Some(FromFont(metric));
    }
    let ratio = if let Some(n) = input.number() {
        n
    } else {
        // Flat products and quotients of numbers, without recursive descent.
        let ComponentValue::Function { name, args } = input.next_value()? else {
            return Option::None;
        };
        if !name.eq_ignore_ascii_case("calc") {
            return Option::None;
        }
        let mut expr = ValueParser::new(args);
        let mut n = expr.number()?;
        while !expr.is_exhausted() {
            match expr.next_token()? {
                Token::Delim('*') => n *= expr.number()?,
                Token::Delim('/') => n /= expr.number()?,
                _ => return Option::None,
            }
        }
        n
    };
    (ratio.is_finite() && ratio >= 0.).then(|| metric.with(ratio))
}

fn parse_font_size(input: &mut ValueParser<'_>) -> Option<FontSize> {
    let keyword = input.attempt(|p| {
        keyword_of(
            p,
            &[
                ("xx-small", 3.0 / 5.0),
                ("x-small", 3.0 / 4.0),
                ("small", 8.0 / 9.0),
                ("medium", 1.0),
                ("large", 6.0 / 5.0),
                ("x-large", 3.0 / 2.0),
                ("xx-large", 2.0),
                ("xxx-large", 3.0),
            ],
        )
    });
    if let Some(factor) = keyword {
        return Some(FontSize::Keyword(factor));
    }
    if input.keyword("larger") {
        return Some(FontSize::Larger);
    }
    if input.keyword("smaller") {
        return Some(FontSize::Smaller);
    }
    input.non_negative_length_percentage().map(FontSize::Length)
}

fn parse_font_weight(input: &mut ValueParser<'_>) -> Option<FontWeight> {
    let keyword = input.attempt(|p| {
        keyword_of(
            p,
            &[
                ("normal", FontWeight::Absolute(400)),
                ("bold", FontWeight::Absolute(700)),
                ("bolder", FontWeight::Bolder),
                ("lighter", FontWeight::Lighter),
            ],
        )
    });
    if keyword.is_some() {
        return keyword;
    }
    let n = input.number()?;
    (1.0..=1000.0).contains(&n).then_some(FontWeight::Absolute(n as u16))
}

impl Keyword for FontStyle {
    const WORDS: &'static [(&'static str, FontStyle)] = &[
        ("normal", FontStyle::Normal),
        ("italic", FontStyle::Italic),
        ("oblique", FontStyle::Oblique),
    ];
}
fn parse_font_style(input: &mut ValueParser<'_>) -> Option<FontStyle> {
    let style = keyword_of(input, FontStyle::WORDS)?;
    if style == FontStyle::Oblique
        && let Some(degrees) = input.attempt(crate::transform::angle)
    {
        return (-90. ..=90.)
            .contains(&degrees)
            .then_some(FontStyle::ObliqueAngle(degrees as f32));
    }
    Some(style)
}

/// `normal`, a width keyword or a non-negative percentage (CSS Fonts 4 §2.3).
fn parse_font_stretch(input: &mut ValueParser<'_>) -> Option<f32> {
    if let Some(Token::Percentage(p)) =
        input.attempt(|p| p.next_token().filter(|t| matches!(t, Token::Percentage(v) if *v >= 0.)))
    {
        return Some(*p as f32);
    }
    keyword_of(
        input,
        &[
            ("ultra-condensed", 50.),
            ("extra-condensed", 62.5),
            ("condensed", 75.),
            ("semi-condensed", 87.5),
            ("normal", 100.),
            ("semi-expanded", 112.5),
            ("expanded", 125.),
            ("extra-expanded", 150.),
            ("ultra-expanded", 200.),
        ],
    )
}

impl Keyword for FontOpticalSizing {
    const WORDS: &'static [(&'static str, FontOpticalSizing)] =
        &[("auto", FontOpticalSizing::Auto), ("none", FontOpticalSizing::None)];
}
fn parse_font_optical_sizing(input: &mut ValueParser<'_>) -> Option<FontOpticalSizing> {
    keyword_of(input, FontOpticalSizing::WORDS)
}

fn parse_font_variation_settings(input: &mut ValueParser<'_>) -> Option<FontVariationSettings> {
    let mut settings = BTreeMap::new();
    if input.keyword("normal") {
        return Some(Arc::new(settings));
    }
    loop {
        let Token::String(name) = input.next_token()? else {
            return None;
        };
        let tag = <[u8; 4]>::try_from(name.as_bytes()).ok()?;
        let value = input.number()?;
        if !tag.iter().all(|byte| (0x20..=0x7e).contains(byte)) || !value.is_finite() {
            return None;
        }
        settings.insert(tag, value);
        if input.is_exhausted() {
            return Some(Arc::new(settings));
        }
        if !matches!(input.next_token(), Some(Token::Comma)) {
            return None;
        }
    }
}

impl Keyword for FontVariantCaps {
    const WORDS: &'static [(&'static str, FontVariantCaps)] = &[
        ("normal", FontVariantCaps::Normal),
        ("small-caps", FontVariantCaps::SmallCaps),
        ("all-small-caps", FontVariantCaps::AllSmallCaps),
        ("petite-caps", FontVariantCaps::PetiteCaps),
        ("all-petite-caps", FontVariantCaps::AllPetiteCaps),
        ("unicase", FontVariantCaps::Unicase),
        ("titling-caps", FontVariantCaps::TitlingCaps),
    ];
}
fn parse_font_variant_caps(input: &mut ValueParser<'_>) -> Option<FontVariantCaps> {
    keyword_of(input, FontVariantCaps::WORDS)
}

fn palette_name(input: &mut ValueParser<'_>) -> Option<Arc<str>> {
    let Token::Ident(name) = input.next_token()? else {
        return None;
    };
    if name.starts_with("--") && name.len() > 2 && name.len() <= 256 {
        return Some(Arc::from(name.as_str()));
    }
    let keyword = name.to_ascii_lowercase();
    matches!(keyword.as_str(), "normal" | "light" | "dark").then(|| keyword.into())
}

mod font_variants;
pub use font_variants::*;

fn parse_font_variant_numeric(input: &mut ValueParser<'_>) -> Option<FontVariantNumeric> {
    let mut result = FontVariantNumeric::NORMAL;
    if input.keyword("normal") {
        return Some(result);
    }
    while let Some(ident) = input.ident() {
        match ident.as_str() {
            "lining-nums" => {
                if result.figure.is_some() {
                    return None;
                }
                result.figure = Some(NumericFigure::LiningNums);
            }
            "oldstyle-nums" => {
                if result.figure.is_some() {
                    return None;
                }
                result.figure = Some(NumericFigure::OldstyleNums);
            }
            "proportional-nums" => {
                if result.spacing.is_some() {
                    return None;
                }
                result.spacing = Some(NumericSpacing::ProportionalNums);
            }
            "tabular-nums" => {
                if result.spacing.is_some() {
                    return None;
                }
                result.spacing = Some(NumericSpacing::TabularNums);
            }
            "diagonal-fractions" => {
                if result.fraction.is_some() {
                    return None;
                }
                result.fraction = Some(NumericFraction::DiagonalFractions);
            }
            "stacked-fractions" => {
                if result.fraction.is_some() {
                    return None;
                }
                result.fraction = Some(NumericFraction::StackedFractions);
            }
            "ordinal" => {
                if result.ordinal {
                    return None;
                }
                result.ordinal = true;
            }
            "slashed-zero" => {
                if result.slashed_zero {
                    return None;
                }
                result.slashed_zero = true;
            }
            _ => return None,
        }
    }
    (!result.is_normal()).then_some(result)
}

fn parse_line_height(input: &mut ValueParser<'_>) -> Option<LineHeight> {
    if input.keyword("normal") {
        return Some(LineHeight::Normal);
    }
    if let Some(n) = input.number() {
        return (n >= 0.0).then_some(LineHeight::Number(n));
    }
    input.non_negative_length_percentage().map(LineHeight::Length)
}

fn parse_vertical_align(input: &mut ValueParser<'_>) -> Option<VerticalAlign<LengthPercentage>> {
    if let Some(length) = input.length_percentage() {
        return Some(VerticalAlign::Length(length));
    }
    keyword_of(
        input,
        &[
            ("baseline", VerticalAlign::Baseline),
            ("sub", VerticalAlign::Sub),
            ("super", VerticalAlign::Super),
            ("top", VerticalAlign::Top),
            ("text-top", VerticalAlign::TextTop),
            ("middle", VerticalAlign::Middle),
            ("bottom", VerticalAlign::Bottom),
            ("text-bottom", VerticalAlign::TextBottom),
        ],
    )
}

fn parse_spacing(input: &mut ValueParser<'_>) -> Option<LengthPercentage> {
    if input.keyword("normal") {
        return Some(LengthPercentage::zero());
    }
    input.length_percentage()
}

fn parse_image_orientation(input: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(input, &[("none", false), ("from-image", true)])
}

type SpecifiedContent = Option<Content<(BackgroundImage, f32)>>;
fn compute_content(value: &SpecifiedContent, cx: &ComputeContext<'_>) -> Option<Content<(Arc<[usize]>, f32)>> {
    Some(match value.as_ref()? {
        Content::Items(items) => Content::Items(items.clone()),
        Content::Text(text) => Content::Text(text.clone()),
        Content::Image(image) => Content::Image(compute_css_image(image, cx)?),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CounterExpression {
    pub name: String,
    pub separator: Option<String>,
    pub style: ListStyleType,
}

fn counter_name(input: &mut ValueParser<'_>) -> Option<String> {
    // ValueParser::ident folds keywords, but custom identifiers are case-sensitive.
    let Token::Ident(name) = input.next_token()? else {
        return None;
    };
    (name.len() <= MAX_COUNTER_NAME_BYTES
        && CssWideKeyword::from_ident(name).is_none()
        && !name.eq_ignore_ascii_case("none")
        && !name.eq_ignore_ascii_case("default"))
    .then(|| name.clone())
}

const MAX_CONTENT_ITEMS: usize = 1024;

fn parse_quotes(input: &mut ValueParser<'_>) -> Option<QuotePairs> {
    if input.keyword("none") {
        return Some(Arc::from([]));
    }
    if input.keyword("auto") {
        return Some(auto_quotes());
    }
    let mut pairs = Vec::new();
    while !input.is_exhausted() {
        if pairs.len() >= MAX_CONTENT_ITEMS {
            return None;
        }
        let Token::String(open) = input.next_token()? else {
            return None;
        };
        let Token::String(close) = input.next_token()? else {
            return None;
        };
        pairs.push((open.clone(), close.clone()));
    }
    (!pairs.is_empty()).then(|| pairs.into())
}

fn parse_content(input: &mut ValueParser<'_>) -> Option<SpecifiedContent> {
    if let Some(image) = input.attempt(parse_css_image) {
        let keep = matches!(
            image.0,
            BackgroundImage::Url(_) | BackgroundImage::ImageFn(_) | BackgroundImage::Slot(_)
        );
        return Some(keep.then_some(Content::Image(image)));
    }
    if input.keyword("normal") || input.keyword("none") {
        return Some(None);
    }
    let mut items = Vec::new();
    while !input.is_exhausted() {
        if items.len() >= MAX_CONTENT_ITEMS {
            return None;
        }
        items.push(parse_content_item(input)?);
    }
    match items.as_slice() {
        [] => None,
        [ContentItem::Text(text)] => Some(Some(Content::Text(text.clone()))),
        _ => Some(Some(Content::Items(items.into()))),
    }
}

fn parse_content_item(input: &mut ValueParser<'_>) -> Option<ContentItem> {
    Some(match input.next_value()? {
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("attr") => {
            let mut args = ValueParser::new(args);
            let Token::Ident(name) = args.next_token()? else {
                return None;
            };
            let fallback = if args.is_exhausted() {
                None
            } else {
                let Token::Comma = args.next_token()? else { return None };
                let Token::String(text) = args.next_token()? else {
                    return None;
                };
                Some(Arc::from(text.as_str()))
            };
            if !args.is_exhausted() {
                return None;
            }
            ContentItem::Attr(name.clone(), fallback)
        }
        ComponentValue::Function { name, args }
            if name.eq_ignore_ascii_case("counter") || name.eq_ignore_ascii_case("counters") =>
        {
            let mut args = ValueParser::new(args);
            let counter = counter_name(&mut args)?;
            let separator = if name.eq_ignore_ascii_case("counters") {
                let Token::Comma = args.next_token()? else { return None };
                let Token::String(text) = args.next_token()? else {
                    return None;
                };
                Some(text.clone())
            } else {
                None
            };
            let style = if args.is_exhausted() {
                ListStyleType::Decimal
            } else {
                let Token::Comma = args.next_token()? else { return None };
                parse_list_style_type(&mut args)?
            };
            if !args.is_exhausted() || matches!(style, ListStyleType::Other | ListStyleType::None) {
                return None;
            }
            ContentItem::Counter(CounterExpression {
                name: counter,
                separator,
                style,
            })
        }
        value => match value.token()? {
            Token::String(text) => ContentItem::Text(Arc::from(text.as_str())),
            Token::Ident(name) if name.eq_ignore_ascii_case("open-quote") => ContentItem::OpenQuote,
            Token::Ident(name) if name.eq_ignore_ascii_case("close-quote") => ContentItem::CloseQuote,
            Token::Ident(name) if name.eq_ignore_ascii_case("no-open-quote") => ContentItem::NoOpenQuote,
            Token::Ident(name) if name.eq_ignore_ascii_case("no-close-quote") => ContentItem::NoCloseQuote,
            _ => return None,
        },
    })
}

fn parse_counter_list(input: &mut ValueParser<'_>, default: i32) -> Option<CounterList> {
    if input.keyword("none") {
        return if input.is_exhausted() { Some(Vec::new()) } else { None };
    }
    let mut out = Vec::new();
    while !input.is_exhausted() {
        if out.len() >= MAX_COUNTERS {
            return None;
        }
        let name = counter_name(input)?;
        let value = input.attempt(integer).unwrap_or(default);
        out.push(Counter { name, value });
    }
    (!out.is_empty()).then_some(out)
}

fn parse_counter_reset(input: &mut ValueParser<'_>) -> Option<CounterList> {
    parse_counter_list(input, 0)
}

fn parse_counter_increment(input: &mut ValueParser<'_>) -> Option<CounterList> {
    parse_counter_list(input, 1)
}

fn parse_counter_set(input: &mut ValueParser<'_>) -> Option<CounterList> {
    parse_counter_list(input, 0)
}

impl Keyword for TextOrientation {
    const WORDS: &'static [(&'static str, TextOrientation)] = &[
        ("sideways", TextOrientation::Sideways),
        ("mixed", TextOrientation::Mixed),
        ("upright", TextOrientation::Upright),
    ];
}
fn parse_text_orientation(input: &mut ValueParser<'_>) -> Option<TextOrientation> {
    keyword_of(input, TextOrientation::WORDS)
}

impl Keyword for WritingMode {
    const WORDS: &'static [(&'static str, WritingMode)] = &[
        ("horizontal-tb", WritingMode::HorizontalTb),
        ("vertical-rl", WritingMode::VerticalRl),
        ("vertical-lr", WritingMode::VerticalLr),
        ("sideways-rl", WritingMode::SidewaysRl),
        ("sideways-lr", WritingMode::SidewaysLr),
    ];
}
fn parse_writing_mode(input: &mut ValueParser<'_>) -> Option<WritingMode> {
    keyword_of(input, WritingMode::WORDS)
}

impl Keyword for UnicodeBidi {
    const WORDS: &'static [(&'static str, UnicodeBidi)] = &[
        ("normal", UnicodeBidi::Normal),
        ("embed", UnicodeBidi::Embed),
        ("isolate", UnicodeBidi::Isolate),
        ("bidi-override", UnicodeBidi::Override),
        ("isolate-override", UnicodeBidi::IsolateOverride),
        ("plaintext", UnicodeBidi::Plaintext),
    ];
}
fn parse_unicode_bidi(input: &mut ValueParser<'_>) -> Option<UnicodeBidi> {
    keyword_of(input, UnicodeBidi::WORDS)
}

impl Keyword for Direction {
    const WORDS: &'static [(&'static str, Direction)] = &[("ltr", Direction::Ltr), ("rtl", Direction::Rtl)];
}
fn parse_direction(input: &mut ValueParser<'_>) -> Option<Direction> {
    keyword_of(input, Direction::WORDS)
}

impl Keyword for TextAlign {
    const WORDS: &'static [(&'static str, TextAlign)] = &[
        ("start", TextAlign::Start),
        ("end", TextAlign::End),
        ("left", TextAlign::Left),
        ("right", TextAlign::Right),
        ("center", TextAlign::Center),
        ("justify", TextAlign::Justify),
        ("match-parent", TextAlign::MatchParent),
    ];
}
fn parse_text_align(input: &mut ValueParser<'_>) -> Option<TextAlign> {
    keyword_of(input, TextAlign::WORDS)
}

fn parse_text_justify(input: &mut ValueParser<'_>) -> Option<&'static str> {
    keyword_of(
        input,
        &[
            ("auto", "auto"),
            ("inter-word", "inter-word"),
            ("inter-character", "inter-character"),
            ("none", "none"),
        ],
    )
}

fn parse_text_align_last(input: &mut ValueParser<'_>) -> Option<Option<TextAlign>> {
    if input.keyword("auto") {
        return Some(None);
    }
    parse_text_align(input).map(Some)
}

// CSS Text 3 §6.1: match-parent resolves logical edges in the parent's
// direction before the value can be inherited by a differently directed box.
fn parent_alignment(align: TextAlign, cx: &ComputeContext<'_>) -> TextAlign {
    if cx.lengths.root_font.is_none() {
        return TextAlign::Start;
    }
    match (align, cx.parent.direction) {
        (TextAlign::Start, Direction::Ltr) | (TextAlign::End, Direction::Rtl) => TextAlign::Left,
        (TextAlign::Start, Direction::Rtl) | (TextAlign::End, Direction::Ltr) => TextAlign::Right,
        _ => align,
    }
}

fn compute_text_align(value: &TextAlign, cx: &ComputeContext<'_>) -> TextAlign {
    match value {
        TextAlign::MatchParent => parent_alignment(cx.parent.text_align, cx),
        _ => *value,
    }
}

fn compute_text_align_last(value: &Option<TextAlign>, cx: &ComputeContext<'_>) -> Option<TextAlign> {
    match value {
        Some(TextAlign::MatchParent) => Some(parent_alignment(cx.parent.last_line_alignment(), cx)),
        _ => *value,
    }
}

impl ComputedValues {
    /// CSS Text 3 §6.3. Auto follows the paragraph except that justified
    /// paragraphs start-align the last line and lines before forced breaks.
    pub fn last_line_alignment(&self) -> TextAlign {
        self.text_align_last.unwrap_or(match self.text_align {
            TextAlign::Justify => TextAlign::Start,
            align => align,
        })
    }
}

fn parse_indent(input: &mut ValueParser<'_>) -> Option<TextIndent<LengthPercentage>> {
    // CSS Text 3 §8.1: <length-percentage> && hanging? && each-line?
    let (mut amount, mut hanging, mut each_line) = (None, false, false);
    while !input.is_exhausted() {
        if !hanging && input.keyword("hanging") {
            hanging = true;
        } else if !each_line && input.keyword("each-line") {
            each_line = true;
        } else if amount.is_none() {
            amount = Some(input.length_percentage()?);
        } else {
            return None;
        }
    }
    Some(TextIndent {
        amount: amount?,
        hanging,
        each_line,
    })
}

fn compute_indent(value: &TextIndent<LengthPercentage>, cx: &ComputeContext<'_>) -> TextIndent<ComputedLength> {
    TextIndent {
        amount: value.amount.compute(&cx.lengths),
        hanging: value.hanging,
        each_line: value.each_line,
    }
}

fn parse_hanging_punctuation(input: &mut ValueParser<'_>) -> Option<HangingPunctuation> {
    let mut value = HangingPunctuation::default();
    loop {
        match input.ident()?.as_str() {
            "none" if !value.first && !value.last => return Some(value),
            "first" if !value.first => value.first = true,
            "last" if !value.last => value.last = true,
            _ => return None,
        }
        if input.is_exhausted() {
            return Some(value);
        }
    }
}

impl Keyword for FitLines {
    const WORDS: &'static [(&'static str, FitLines)] = &[
        ("consistent", FitLines::Consistent),
        ("per-line", FitLines::PerLine),
        ("per-line-all", FitLines::PerLineAll),
    ];
}

/// `none | [ grow | shrink ] [ consistent | per-line | per-line-all ]? <percentage [0,∞]>?`
fn parse_text_fit(input: &mut ValueParser<'_>) -> Option<Option<TextFit>> {
    let Some(grow) = keyword_of(input, &[("none", None), ("grow", Some(true)), ("shrink", Some(false))])? else {
        return Some(None);
    };
    let lines = input.attempt(|p| keyword_of(p, FitLines::WORDS));
    let limit = if input.is_exhausted() {
        None
    } else if let Some((value, unit)) = input.calc() {
        // A calculation is clamped to the range, a percentage outside it is invalid.
        (unit == crate::values::CalcUnit::Percentage).then_some(())?;
        Some(value.max(0.))
    } else {
        match input.next_token()? {
            Token::Percentage(value) if *value >= 0. => Some(*value / 100.),
            _ => return None,
        }
    };
    Some(Some(TextFit {
        grow,
        lines: lines.unwrap_or(FitLines::Consistent),
        limit: limit.map(|value| value.min(f64::from(f32::MAX)) as f32),
    }))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabSize<T> {
    Spaces(f32),
    Length(T),
}

fn parse_tab_size(input: &mut ValueParser<'_>) -> Option<TabSize<Length>> {
    if let Some(n) = input.attempt(|p| p.number()) {
        return (n >= 0.).then_some(TabSize::Spaces(n));
    }
    input.length().filter(|l| l.value >= 0.).map(TabSize::Length)
}

fn compute_tab_size(value: &TabSize<Length>, cx: &ComputeContext<'_>) -> TabSize<f32> {
    match value {
        TabSize::Spaces(n) => TabSize::Spaces(*n),
        TabSize::Length(l) => TabSize::Length(compute_length(l, cx)),
    }
}

fn parse_wrap_mode(input: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(input, &[("wrap", true), ("nowrap", false)])
}

// css-text-4 §6.1: only `balance` changes line breaking here.
fn parse_wrap_style(input: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(
        input,
        &[
            ("auto", false),
            ("balance", true),
            ("stable", false),
            ("pretty", false),
            ("avoid-orphans", false),
        ],
    )
}

impl Keyword for WhiteSpace {
    const WORDS: &'static [(&'static str, WhiteSpace)] = &[
        ("collapse", WhiteSpace::Collapse),
        ("discard", WhiteSpace::Discard),
        ("preserve", WhiteSpace::Preserve),
        ("preserve-spaces", WhiteSpace::PreserveSpaces),
        ("preserve-breaks", WhiteSpace::PreserveBreaks),
        ("break-spaces", WhiteSpace::BreakSpaces),
    ];
}
fn parse_collapse(input: &mut ValueParser<'_>) -> Option<WhiteSpace> {
    keyword_of(input, WhiteSpace::WORDS)
}

fn parse_list_style_type(input: &mut ValueParser<'_>) -> Option<ListStyleType> {
    let ident = input.ident()?;
    Some(list_style_keyword(&ident))
}

impl Keyword for ListStylePosition {
    const WORDS: &'static [(&'static str, ListStylePosition)] = &[
        ("outside", ListStylePosition::Outside),
        ("inside", ListStylePosition::Inside),
    ];
}
fn parse_list_style_position(input: &mut ValueParser<'_>) -> Option<ListStylePosition> {
    keyword_of(input, ListStylePosition::WORDS)
}

impl ListStyleType {
    /// The keyword; empty for a counter style of another name.
    pub(crate) fn name(self) -> &'static str {
        match self {
            ListStyleType::None => "none",
            ListStyleType::Disc => "disc",
            ListStyleType::Circle => "circle",
            ListStyleType::Square => "square",
            ListStyleType::Decimal => "decimal",
            ListStyleType::DecimalLeadingZero => "decimal-leading-zero",
            ListStyleType::LowerGreek => "lower-greek",
            ListStyleType::Armenian => "armenian",
            ListStyleType::Georgian => "georgian",
            ListStyleType::LowerAlpha => "lower-alpha",
            ListStyleType::UpperAlpha => "upper-alpha",
            ListStyleType::LowerRoman => "lower-roman",
            ListStyleType::UpperRoman => "upper-roman",
            ListStyleType::DisclosureOpen => "disclosure-open",
            ListStyleType::DisclosureClosed => "disclosure-closed",
            ListStyleType::Other => "",
        }
    }
}

fn list_style_keyword(ident: &str) -> ListStyleType {
    match ident {
        "none" => ListStyleType::None,
        "disc" => ListStyleType::Disc,
        "circle" => ListStyleType::Circle,
        "square" => ListStyleType::Square,
        "decimal" => ListStyleType::Decimal,
        "decimal-leading-zero" => ListStyleType::DecimalLeadingZero,
        "lower-greek" => ListStyleType::LowerGreek,
        "armenian" => ListStyleType::Armenian,
        "georgian" => ListStyleType::Georgian,
        "lower-alpha" | "lower-latin" => ListStyleType::LowerAlpha,
        "upper-alpha" | "upper-latin" => ListStyleType::UpperAlpha,
        "lower-roman" => ListStyleType::LowerRoman,
        "upper-roman" => ListStyleType::UpperRoman,
        "disclosure-open" => ListStyleType::DisclosureOpen,
        "disclosure-closed" => ListStyleType::DisclosureClosed,
        _ => ListStyleType::Other,
    }
}

impl Keyword for Cursor {
    const WORDS: &'static [(&'static str, Cursor)] = &[
        ("auto", Cursor::Auto),
        ("default", Cursor::Default),
        ("pointer", Cursor::Pointer),
        ("text", Cursor::Text),
        ("move", Cursor::Move),
        ("not-allowed", Cursor::NotAllowed),
        ("wait", Cursor::Wait),
        ("help", Cursor::Help),
        ("crosshair", Cursor::Crosshair),
        ("grab", Cursor::Grab),
        ("grabbing", Cursor::Grabbing),
        ("progress", Cursor::Progress),
    ];
}
fn parse_cursor_keyword(input: &mut ValueParser<'_>) -> Option<Cursor> {
    keyword_of(input, Cursor::WORDS)
}

fn parse_pointer_events_keyword(input: &mut ValueParser<'_>) -> Option<PointerEvents> {
    let ident = input.ident()?;
    match ident.to_ascii_lowercase().as_str() {
        "auto" => Some(PointerEvents::Auto),
        "none" => Some(PointerEvents::None),
        "visible" => Some(PointerEvents::Visible),
        "visiblepainted" => Some(PointerEvents::VisiblePainted),
        "visiblefill" => Some(PointerEvents::VisibleFill),
        "visiblestroke" => Some(PointerEvents::VisibleStroke),
        "painted" => Some(PointerEvents::Painted),
        "fill" => Some(PointerEvents::Fill),
        "stroke" => Some(PointerEvents::Stroke),
        "all" => Some(PointerEvents::All),
        _ => None,
    }
}

pub(crate) enum FontSource {
    Url(String),
    Local(Vec<String>),
}

pub(crate) fn font_source(decls: &[crate::syntax::Declaration]) -> Option<(String, FontSource)> {
    let descriptor = |key: &str| decls.iter().rev().find(|d| d.name.eq_ignore_ascii_case(key));
    let mut family = ValueParser::new(&descriptor("font-family")?.value);
    let mut names = parse_font_family(&mut family)?;
    let FontFamily::Named(name) = names.pop()? else {
        return None;
    };
    if !names.is_empty() || !family.is_exhausted() || name.len() > 256 {
        return None;
    }
    let src = &descriptor("src")?.value;
    let source = if let Some(url) = parse_url(&mut ValueParser::new(src)) {
        FontSource::Url(url)
    } else {
        let mut locals = Vec::new();
        let mut sources = ValueParser::new(src);
        while let Some(ComponentValue::Function { name, args }) = sources.next_value() {
            if !name.eq_ignore_ascii_case("local") {
                break;
            }
            let mut input = ValueParser::new(args);
            let mut names = parse_font_family(&mut input)?;
            let FontFamily::Named(local) = names.pop()? else {
                return None;
            };
            if !names.is_empty() || !input.is_exhausted() || local.len() > 256 {
                return None;
            }
            locals.push(local);
            if locals.len() == 16 || !matches!(sources.next_token(), Some(Token::Comma)) {
                break;
            }
        }
        if locals.is_empty() {
            return None;
        }
        FontSource::Local(locals)
    };
    Some((name.to_ascii_lowercase(), source))
}

/// How an `@font-face` rule's face slants (its `font-style` descriptor).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FaceStyle {
    #[default]
    Normal,
    Italic,
    Oblique,
}

/// One `@font-face` rule with URL sources: the family it adds a face to, the sources to try
/// in order, and the descriptors that select it.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFaceRule {
    /// Fractions of the used font size, or the font's own metrics.
    pub ascent_override: Option<f32>,
    pub descent_override: Option<f32>,
    pub line_gap_override: Option<f32>,
    pub size_adjust: f32,
    /// The family name, ASCII lowercase.
    pub family: String,
    /// The `url()` sources with a format the engine decodes (or none named), in order.
    pub sources: Vec<String>,
    /// The `font-weight` descriptor's range.
    pub weight: (u16, u16),
    /// A non-auto descriptor restricts automatic selection on a variable face.
    pub explicit_weight: bool,
    pub style: FaceStyle,
    /// CSS angles (opposite in sign to OpenType slnt), or an unrestricted axis.
    pub oblique_range: Option<(f32, f32)>,
    /// The `font-stretch` descriptor's range, in percent.
    pub stretch: (f32, f32),
    /// The `unicode-range` descriptor's ranges; empty for all of Unicode.
    pub unicode_range: Vec<(u32, u32)>,
}

pub(crate) fn font_face_rule(decls: &[crate::syntax::Declaration]) -> Option<FontFaceRule> {
    let descriptor = |key: &str| decls.iter().rev().find(|d| d.name.eq_ignore_ascii_case(key));
    let mut family = ValueParser::new(&descriptor("font-family")?.value);
    let mut names = parse_font_family(&mut family)?;
    let FontFamily::Named(name) = names.pop()? else {
        return None;
    };
    if !names.is_empty() || !family.is_exhausted() || name.len() > 256 {
        return None;
    }
    let mut sources = Vec::new();
    for entry in descriptor("src")?
        .value
        .split(|v| matches!(v, ComponentValue::Token(Token::Comma)))
    {
        let mut input = ValueParser::new(entry);
        let Some(url) = parse_url(&mut input) else {
            continue;
        };
        let mut supported = true;
        while let Some(value) = input.next_value() {
            match value {
                ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("format") => {
                    let mut args = ValueParser::new(args);
                    let format = match args.next_token() {
                        Some(Token::String(s) | Token::Ident(s)) => s.to_ascii_lowercase(),
                        _ => String::new(),
                    };
                    supported &= matches!(
                        format.as_str(),
                        "woff"
                            | "woff2"
                            | "truetype"
                            | "opentype"
                            | "woff-variations"
                            | "woff2-variations"
                            | "truetype-variations"
                            | "opentype-variations"
                    );
                }
                ComponentValue::Function { name, .. } if name.eq_ignore_ascii_case("tech") => supported = false,
                _ => supported = false,
            }
        }
        if supported && url.len() <= 4096 && sources.len() < 8 {
            sources.push(url);
        }
    }
    if sources.is_empty() {
        return None;
    }
    // A malformed weight descriptor is ignored, leaving the rest of the face usable.
    let weight_descriptor = descriptor("font-weight").and_then(|d| {
        let mut input = ValueParser::new(&d.value);
        let one = |p: &mut ValueParser<'_>| -> Option<u16> {
            if p.keyword("normal") {
                Some(400)
            } else if p.keyword("bold") {
                Some(700)
            } else {
                p.number()
                    .filter(|n| (1.0..=1000.0).contains(n))
                    .map(|n| n.round() as u16)
            }
        };
        let low = one(&mut input)?;
        let high = if input.is_exhausted() { low } else { one(&mut input)? };
        input.is_exhausted().then_some((low.min(high), low.max(high)))
    });
    let weight = weight_descriptor.unwrap_or((400, 400));
    let (style, oblique_range) = match descriptor("font-style") {
        None => (FaceStyle::Normal, None),
        Some(d) => {
            let mut p = ValueParser::new(&d.value);
            match parse_font_style(&mut p) {
                Some(FontStyle::Normal) => (FaceStyle::Normal, Some((0., 0.))),
                Some(FontStyle::Italic) => (FaceStyle::Italic, None),
                Some(FontStyle::Oblique) => (FaceStyle::Oblique, Some((14., 14.))),
                Some(FontStyle::ObliqueAngle(first)) => {
                    let last = if p.is_exhausted() {
                        first
                    } else {
                        let angle = crate::transform::angle(&mut p)? as f32;
                        if !(-90. ..=90.).contains(&angle) || !p.is_exhausted() {
                            return None;
                        }
                        angle
                    };
                    (FaceStyle::Oblique, Some((first.min(last), first.max(last))))
                }
                None => (FaceStyle::Normal, None),
            }
        }
    };
    let stretch = match descriptor("font-stretch") {
        None => (100., 100.),
        Some(d) => {
            let mut input = ValueParser::new(&d.value);
            let one = |p: &mut ValueParser<'_>| -> Option<f32> {
                if let Some(Token::Percentage(v)) =
                    p.attempt(|p| p.next_token().filter(|t| matches!(t, Token::Percentage(_))))
                {
                    return Some(*v as f32);
                }
                Some(match p.ident()?.as_str() {
                    "ultra-condensed" => 50.,
                    "extra-condensed" => 62.5,
                    "condensed" => 75.,
                    "semi-condensed" => 87.5,
                    "normal" => 100.,
                    "semi-expanded" => 112.5,
                    "expanded" => 125.,
                    "extra-expanded" => 150.,
                    "ultra-expanded" => 200.,
                    _ => return None,
                })
            };
            match one(&mut input) {
                Some(low) => {
                    let high = one(&mut input).unwrap_or(low);
                    (low.min(high), low.max(high))
                }
                None => (100., 100.),
            }
        }
    };
    let unicode_range = match descriptor("unicode-range") {
        None => Vec::new(),
        Some(d) => parse_unicode_ranges(&d.value)?,
    };
    // CSS Fonts 4, metric override and size-adjust descriptors. Invalid
    // declarations do not erase a previous value. Zero is a valid override.
    let ratio = |key: &str| {
        decls
            .iter()
            .rev()
            .filter(|d| !d.important && d.name.eq_ignore_ascii_case(key))
            .find_map(|d| {
                let mut p = ValueParser::new(&d.value);
                if key != "size-adjust" && p.keyword("normal") {
                    return p.is_exhausted().then_some(None);
                }
                let n = match p.calc() {
                    Some((v, crate::values::CalcUnit::Percentage)) => v.max(0.),
                    Some(_) => return None,
                    None => match p.next_token()? {
                        Token::Percentage(v) => *v / 100.,
                        _ => return None,
                    },
                };
                (p.is_exhausted() && n >= 0. && n.is_finite()).then_some(Some((n as f32).min(MAX_FONT_SIZE)))
            })
            .flatten()
    };
    Some(FontFaceRule {
        ascent_override: ratio("ascent-override"),
        descent_override: ratio("descent-override"),
        line_gap_override: ratio("line-gap-override"),
        size_adjust: ratio("size-adjust").unwrap_or(1.),
        family: name.to_ascii_lowercase(),
        sources,
        weight,
        explicit_weight: weight_descriptor.is_some(),
        style,
        oblique_range,
        stretch,
        unicode_range,
    })
}

/// `unicode-range`'s comma-separated `<urange>`s, read back from the tokens they were split
/// into (CSS Syntax: consume a unicode-range by its tokens' representation).
fn parse_unicode_ranges(values: &[ComponentValue]) -> Option<Vec<(u32, u32)>> {
    let mut ranges = Vec::new();
    for entry in values.split(|v| matches!(v, ComponentValue::Token(Token::Comma))) {
        let mut text = String::new();
        for value in entry {
            let ComponentValue::Token(token) = value else {
                return None;
            };
            let number = |value: f64, signed: bool| {
                let sign = if signed && value >= 0. { "+" } else { "" };
                format!("{sign}{}", value as i64)
            };
            match token {
                Token::Whitespace => continue,
                Token::Ident(s) => text.push_str(s),
                Token::Delim(c) => text.push(*c),
                Token::Number {
                    value,
                    signed,
                    integer: true,
                } => text.push_str(&number(*value, *signed)),
                Token::Dimension {
                    value,
                    integer: true,
                    unit,
                } => {
                    text.push_str(&number(*value, *value < 0. || text.ends_with(['u', 'U'])));
                    text.push_str(unit);
                }
                _ => return None,
            }
        }
        let rest = text.strip_prefix(['u', 'U'])?.strip_prefix('+')?;
        let (start, end) = match rest.split_once('-') {
            Some((a, b)) => (u32::from_str_radix(a, 16).ok()?, u32::from_str_radix(b, 16).ok()?),
            None if rest.contains('?') => (
                u32::from_str_radix(&rest.replace('?', "0"), 16).ok()?,
                u32::from_str_radix(&rest.replace('?', "F"), 16).ok()?,
            ),
            None => {
                let v = u32::from_str_radix(rest, 16).ok()?;
                (v, v)
            }
        };
        if rest.len() > 13 || start > end || start > 0x10ffff {
            return None;
        }
        ranges.push((start, end.min(0x10ffff)));
        if ranges.len() == 64 {
            break;
        }
    }
    Some(ranges)
}

fn parse_url(input: &mut ValueParser<'_>) -> Option<String> {
    match input.next_value()? {
        ComponentValue::Token(Token::Url(url)) => Some(url.to_string()),
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
            let mut args = ValueParser::new(args);
            let Token::String(url) = args.next_token()? else {
                return None;
            };
            if !args.is_exhausted() {
                return None;
            }
            Some(url.to_string())
        }
        _ => None,
    }
}

fn parse_cursor(input: &mut ValueParser<'_>) -> Option<Vec<CursorValue>> {
    let mut values = Vec::new();
    if input.is_exhausted() {
        return None;
    }
    loop {
        if let Some(cursor) = input.attempt(parse_cursor_keyword) {
            values.push(CursorValue::Keyword(cursor));
        } else {
            values.push(CursorValue::Url(parse_url(input)?));
        }
        if input.is_exhausted() {
            break;
        }
        if !matches!(input.next_token()?, Token::Comma) {
            return None;
        }
    }
    Some(values)
}

fn parse_pointer_events(input: &mut ValueParser<'_>) -> Option<PointerEvents> {
    input.attempt(parse_pointer_events_keyword)
}

impl Keyword for Visibility {
    const WORDS: &'static [(&'static str, Visibility)] = &[
        ("visible", Visibility::Visible),
        ("hidden", Visibility::Hidden),
        ("collapse", Visibility::Collapse),
    ];
}
fn parse_visibility(input: &mut ValueParser<'_>) -> Option<Visibility> {
    keyword_of(input, Visibility::WORDS)
}

fn parse_wrap_inside(input: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(input, &[("auto", false), ("avoid", true)])
}

impl Keyword for LineBreak {
    const WORDS: &'static [(&'static str, LineBreak)] = &[
        ("auto", LineBreak::Auto),
        ("loose", LineBreak::Loose),
        ("normal", LineBreak::Normal),
        ("strict", LineBreak::Strict),
        ("anywhere", LineBreak::Anywhere),
    ];
}
fn parse_line_break(input: &mut ValueParser<'_>) -> Option<LineBreak> {
    keyword_of(input, LineBreak::WORDS)
}

/// `normal | auto | no-autospace | [ ideograph-alpha || ideograph-numeric ] || insert`.
/// `punctuation` and `replace` are not supported, so they make the declaration invalid.
fn parse_text_autospace(input: &mut ValueParser<'_>) -> Option<TextAutospace> {
    let mut value = TextAutospace::default();
    let mut insert = false;
    let mut first = true;
    loop {
        match input.ident()?.as_str() {
            "normal" if first => {
                return Some(TextAutospace {
                    alpha: true,
                    numeric: true,
                });
            }
            "no-autospace" | "auto" if first => return Some(value),
            "ideograph-alpha" if !value.alpha => value.alpha = true,
            "ideograph-numeric" if !value.numeric => value.numeric = true,
            "insert" if !insert => insert = true,
            _ => return None,
        }
        first = false;
        if input.is_exhausted() {
            return (value != TextAutospace::default()).then_some(value);
        }
    }
}

impl Keyword for WordBreak {
    const WORDS: &'static [(&'static str, WordBreak)] = &[
        ("normal", WordBreak::Normal),
        ("auto-phrase", WordBreak::AutoPhrase),
        ("break-all", WordBreak::BreakAll),
        ("keep-all", WordBreak::KeepAll),
        ("keep-hangul", WordBreak::KeepHangul),
        ("manual", WordBreak::Manual),
        ("break-word", WordBreak::BreakWord),
    ];
}
fn parse_word_break(input: &mut ValueParser<'_>) -> Option<WordBreak> {
    keyword_of(input, WordBreak::WORDS)
}

impl Keyword for Hyphens {
    const WORDS: &'static [(&'static str, Hyphens)] = &[
        ("none", Hyphens::None),
        ("manual", Hyphens::Manual),
        ("auto", Hyphens::Auto),
    ];
}
fn parse_hyphens(input: &mut ValueParser<'_>) -> Option<Hyphens> {
    keyword_of(input, Hyphens::WORDS)
}

fn parse_hyphenate_limit_chars(input: &mut ValueParser<'_>) -> Option<[Option<u32>; 3]> {
    fn limit(input: &mut ValueParser<'_>) -> Option<Option<u32>> {
        if input.keyword("auto") {
            Some(None)
        } else if let Some(n) = input.number_math() {
            Some(Some((n + 0.5).floor() as u32))
        } else {
            Some(Some(integer(input)?.try_into().ok()?))
        }
    }
    // CSS Text 4 §6.3.4: the second defaults to auto and the third repeats the second.
    let total = limit(input)?;
    let before = if input.is_exhausted() { None } else { limit(input)? };
    let after = if input.is_exhausted() { before } else { limit(input)? };
    Some([total, before, after])
}

fn parse_hyphenate_character(input: &mut ValueParser<'_>) -> Option<Option<Arc<str>>> {
    if input.keyword("auto") {
        return Some(None);
    }
    match input.next_token()? {
        Token::String(s) => Some(Some(Arc::from(s.as_str()))),
        _ => None,
    }
}

impl Keyword for Overflow {
    const WORDS: &'static [(&'static str, Overflow)] = &[
        ("visible", Overflow::Visible),
        ("hidden", Overflow::Hidden),
        ("scroll", Overflow::Scroll),
        ("auto", Overflow::Auto),
        ("clip", Overflow::Clip),
        // a legacy name of `auto` (css-overflow-3 §3.1), and serialized as it
        ("overlay", Overflow::Auto),
    ];
}
fn parse_overflow(input: &mut ValueParser<'_>) -> Option<Overflow> {
    keyword_of(input, Overflow::WORDS)
}

impl Keyword for VisualBox {
    const WORDS: &'static [(&'static str, VisualBox)] = &[
        ("content-box", VisualBox::ContentBox),
        ("padding-box", VisualBox::PaddingBox),
        ("border-box", VisualBox::BorderBox),
    ];
}
fn parse_visual_box(input: &mut ValueParser<'_>) -> Option<VisualBox> {
    keyword_of(input, VisualBox::WORDS)
}

fn parse_overflow_clip_margin(input: &mut ValueParser<'_>) -> Option<OverflowClipMargin<Length>> {
    let (mut edge, mut margin) = (None, None);
    loop {
        if edge.is_none()
            && let Some(b) = input.attempt(parse_visual_box)
        {
            edge = Some(b);
        } else if margin.is_none()
            && let Some(l) = input.attempt(|p| p.length())
        {
            margin = Some(l);
        } else {
            break;
        }
    }
    (edge.is_some() || margin.is_some()).then(|| OverflowClipMargin {
        edge: edge.unwrap_or(VisualBox::PaddingBox),
        margin: margin.unwrap_or(Length::px(0.0)),
    })
}

fn parse_text_overflow(input: &mut ValueParser<'_>) -> Option<TextOverflow> {
    if input.keyword("clip") {
        return Some(TextOverflow::Clip);
    }
    if input.keyword("ellipsis") {
        return Some(TextOverflow::Ellipsis);
    }
    match input.next_token()? {
        Token::String(s) => Some(TextOverflow::String(Arc::from(s.as_str()))),
        _ => None,
    }
}

fn parse_line_clamp(input: &mut ValueParser<'_>) -> Option<Option<i32>> {
    if input.keyword("none") {
        return Some(None);
    }
    match input.next_token()? {
        Token::Number {
            value, integer: true, ..
        } if *value >= 1. => Some(Some(*value as i32)),
        _ => None,
    }
}

fn parse_max_lines(input: &mut ValueParser<'_>) -> Option<MaxLines> {
    if input.keyword("none") {
        return Some(MaxLines::default());
    }
    let mut auto = input.keyword("auto");
    let count = input.attempt(parse_line_count);
    auto |= !auto && input.keyword("auto");
    (auto || count.is_some()).then_some(MaxLines { count, auto })
}

fn parse_block_ellipsis(input: &mut ValueParser<'_>) -> Option<Option<Arc<str>>> {
    if input.keyword("no-ellipsis") {
        return Some(None);
    }
    if input.keyword("ellipsis") {
        return Some(Some(Arc::from("\u{2026}")));
    }
    match input.next_token()? {
        Token::String(s) => Some(Some(Arc::from(s.as_str()))),
        _ => None,
    }
}

impl Keyword for ClampContinue {
    const WORDS: &'static [(&'static str, ClampContinue)] = &[
        ("auto", ClampContinue::Auto),
        ("discard", ClampContinue::Discard),
        ("collapse", ClampContinue::Collapse),
        ("-webkit-legacy", ClampContinue::WebkitLegacy),
    ];
}
fn parse_continue(input: &mut ValueParser<'_>) -> Option<ClampContinue> {
    keyword_of(input, ClampContinue::WORDS)
}

fn parse_webkit_box_orient(input: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(
        input,
        &[
            ("horizontal", false),
            ("inline-axis", false),
            ("vertical", true),
            ("block-axis", true),
        ],
    )
}

fn parse_webkit_box_align(input: &mut ValueParser<'_>) -> Option<Alignment> {
    keyword_of(
        input,
        &[
            ("stretch", Alignment::Stretch),
            ("start", Alignment::FlexStart),
            ("end", Alignment::FlexEnd),
            ("center", Alignment::Center),
            ("baseline", Alignment::Baseline),
        ],
    )
}

impl Keyword for OverscrollBehavior {
    const WORDS: &'static [(&'static str, OverscrollBehavior)] = &[
        ("auto", OverscrollBehavior::Auto),
        ("contain", OverscrollBehavior::Contain),
        ("none", OverscrollBehavior::None),
    ];
}
fn parse_overscroll_behavior(input: &mut ValueParser<'_>) -> Option<OverscrollBehavior> {
    keyword_of(input, OverscrollBehavior::WORDS)
}

impl Keyword for OverflowWrap {
    const WORDS: &'static [(&'static str, OverflowWrap)] = &[
        ("normal", OverflowWrap::Normal),
        ("break-word", OverflowWrap::BreakWord),
        ("anywhere", OverflowWrap::Anywhere),
    ];
}
fn parse_overflow_wrap(input: &mut ValueParser<'_>) -> Option<OverflowWrap> {
    keyword_of(input, OverflowWrap::WORDS)
}

/// A specified `zoom`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZoomFactor {
    Number(f32),
    /// One length divided by another.
    Ratio(LengthSum, LengthSum),
}

fn parse_zoom(input: &mut ValueParser<'_>) -> Option<ZoomFactor> {
    if input.keyword("normal") {
        return Some(ZoomFactor::Number(1.0));
    }
    if let Some(n) = input.number() {
        return (n >= 0.0 && n.is_finite()).then_some(ZoomFactor::Number(n));
    }
    if let Some((over, under)) = input.length_ratio() {
        return Some(ZoomFactor::Ratio(over, under));
    }
    if let Some(n) = input.non_negative_number_calc() {
        return Some(ZoomFactor::Number(n));
    }
    input.attempt(|p| match p.next_token()? {
        Token::Percentage(v) => {
            let factor = *v as f32 / 100.0;
            (factor >= 0.0 && factor.is_finite()).then_some(ZoomFactor::Number(factor))
        }
        _ => None,
    })
}

fn compute_zoom(value: &ZoomFactor, cx: &ComputeContext<'_>) -> f32 {
    match value {
        ZoomFactor::Number(n) => *n,
        ZoomFactor::Ratio(over, under) => {
            let ratio = over.to_px(&cx.lengths) / under.to_px(&cx.lengths);
            // 0 / 0 is no number, and counts as 0
            if ratio.is_nan() { 0. } else { ratio.clamp(0., f32::MAX) }
        }
    }
}

fn parse_stroke_width(input: &mut ValueParser<'_>) -> Option<LengthPercentage> {
    input.non_negative_length_percentage()
}

/// Filter Effects 1. Spatial filters are validated but not painted yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FilterFunction {
    Opacity(f32),
    Brightness(f32),
    Contrast(f32),
    Grayscale(f32),
    Invert(f32),
    Saturate(f32),
    Sepia(f32),
    HueRotate(f32),
    ComponentTransfer([[f32; 2]; 3]),
    Blur,
    DropShadow,
}

impl FilterFunction {
    pub(crate) fn identity(self) -> Self {
        use FilterFunction::*;
        match self {
            Opacity(_) => Opacity(1.),
            Brightness(_) => Brightness(1.),
            Contrast(_) => Contrast(1.),
            Saturate(_) => Saturate(1.),
            Grayscale(_) => Grayscale(0.),
            Invert(_) => Invert(0.),
            Sepia(_) => Sepia(0.),
            HueRotate(_) => HueRotate(0.),
            Blur | DropShadow | ComponentTransfer(_) => self,
        }
    }

    pub(crate) fn interpolate(self, to: Self, q: f32) -> Option<Self> {
        use FilterFunction::*;
        let mix = |a: f32, b: f32| a * (1. - q) + b * q;
        Some(match (self, to) {
            (Opacity(a), Opacity(b)) => Opacity(mix(a, b).clamp(0., 1.)),
            (Brightness(a), Brightness(b)) => Brightness(mix(a, b).max(0.)),
            (Contrast(a), Contrast(b)) => Contrast(mix(a, b).max(0.)),
            (Saturate(a), Saturate(b)) => Saturate(mix(a, b).max(0.)),
            (Grayscale(a), Grayscale(b)) => Grayscale(mix(a, b).clamp(0., 1.)),
            (Invert(a), Invert(b)) => Invert(mix(a, b).clamp(0., 1.)),
            (Sepia(a), Sepia(b)) => Sepia(mix(a, b).clamp(0., 1.)),
            (HueRotate(a), HueRotate(b)) => HueRotate(mix(a, b)),
            (Blur, Blur) | (DropShadow, DropShadow) => self,
            _ => return None,
        })
    }
}

/// A colour function list or a same-document SVG filter reference.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Backdrop {
    pub functions: Vec<FilterFunction>,
    pub reference: Option<String>,
}

fn parse_backdrop(input: &mut ValueParser<'_>) -> Option<Backdrop> {
    if let Some(url) = input.attempt(parse_url) {
        let id = url.strip_prefix('#')?;
        return (!id.is_empty() && id.len() <= 1024).then(|| Backdrop {
            functions: Vec::new(),
            reference: Some(id.to_owned()),
        });
    }
    Some(Backdrop {
        functions: parse_filter(input)?,
        reference: None,
    })
}

fn parse_clip_rect(input: &mut ValueParser<'_>) -> Option<Option<[Option<LengthSum>; 4]>> {
    if input.keyword("auto") {
        return Some(None);
    }
    let ComponentValue::Function { name, args } = input.next_value()? else {
        return None;
    };
    if !name.eq_ignore_ascii_case("rect") {
        return None;
    }
    let mut p = ValueParser::new(args);
    let mut edges = [None; 4];
    // Commas between all four edges, or (the legacy form) between none.
    let mut commas = None;
    for (i, edge) in edges.iter_mut().enumerate() {
        if i > 0 {
            let comma = comma(&mut p);
            if *commas.get_or_insert(comma) != comma {
                return None;
            }
        }
        *edge = if p.keyword("auto") { None } else { Some(p.length_sum()?) };
    }
    p.is_exhausted().then_some(Some(edges))
}

fn compute_clip(value: &Option<[Option<LengthSum>; 4]>, cx: &ComputeContext<'_>) -> Option<[Option<f32>; 4]> {
    value.map(|edges| edges.map(|edge| edge.map(|v| v.to_px(&cx.lengths))))
}

fn parse_clip_path(input: &mut ValueParser<'_>) -> Option<Box<ClipPath<SpecifiedShape>>> {
    if input.keyword("none") {
        return input.is_exhausted().then_some(Box::new(ClipPath::None));
    }
    if input.attempt(parse_url).is_some() {
        return None;
    }
    let mut geometry = None;
    let mut shape = None;
    loop {
        if geometry.is_none()
            && let Some(box_) = input.attempt(parse_geometry_box)
        {
            geometry = Some(box_);
            continue;
        }
        if shape.is_none()
            && let Some(next) = input.attempt(parse_basic_shape)
        {
            shape = Some(next);
            continue;
        }
        break;
    }
    if geometry.is_none() && shape.is_none() {
        return None;
    }
    input.is_exhausted().then_some(Box::new(ClipPath::Clip {
        geometry: geometry.unwrap_or(GeometryBox::BorderBox),
        shape,
    }))
}

/// `none | <basic-shape> <geometry-box>?`: the first half of css-borders-4's grammar.
fn parse_border_shape(input: &mut ValueParser<'_>) -> Option<Option<Box<BorderShape<SpecifiedShape>>>> {
    if input.keyword("none") {
        return Some(None);
    }
    let shape = parse_basic_shape(input)?;
    let geometry = input.attempt(parse_geometry_box).unwrap_or(GeometryBox::HalfBorderBox);
    Some(Some(Box::new(BorderShape { shape, geometry })))
}

fn parse_geometry_box(input: &mut ValueParser<'_>) -> Option<GeometryBox> {
    keyword_of(input, GeometryBox::WORDS)
}

impl Keyword for GeometryBox {
    const WORDS: &'static [(&'static str, GeometryBox)] = &[
        ("border-box", GeometryBox::BorderBox),
        ("padding-box", GeometryBox::PaddingBox),
        ("content-box", GeometryBox::ContentBox),
        ("margin-box", GeometryBox::MarginBox),
        ("half-border-box", GeometryBox::HalfBorderBox),
    ];
}

fn parse_basic_shape(input: &mut ValueParser<'_>) -> Option<SpecifiedShape> {
    let ComponentValue::Function { name, args } = input.next_value()? else {
        return None;
    };
    let mut p = ValueParser::new(args);
    let shape = match name.to_ascii_lowercase().as_str() {
        "inset" => parse_clip_inset(&mut p)?,
        "circle" => parse_clip_circle(&mut p)?,
        "ellipse" => parse_clip_ellipse(&mut p)?,
        "polygon" => parse_clip_polygon(&mut p)?,
        "rect" => {
            let edges = parse_rect_edges(&mut p)?;
            let round = parse_shape_radii(&mut p)?;
            return p.is_exhausted().then_some(SpecifiedShape::Rect { edges, round });
        }
        "xywh" => {
            let place = parse_xywh_place(&mut p)?;
            let round = parse_shape_radii(&mut p)?;
            return p.is_exhausted().then_some(SpecifiedShape::Xywh { place, round });
        }
        _ => return None,
    };
    Some(SpecifiedShape::Shape(shape))
}

fn parse_clip_inset(input: &mut ValueParser<'_>) -> Option<BasicShape<LengthPercentage>> {
    let edges = parse_inset_args_keep_rest(input)?;
    let round = parse_shape_radii(input)?;
    input.is_exhausted().then_some(BasicShape::Inset { edges, round })
}

fn parse_inset_args_keep_rest(input: &mut ValueParser<'_>) -> Option<[LengthPercentage; 4]> {
    let mut edges = Vec::new();
    while edges.len() < 4 {
        let Some(value) = input.attempt(ValueParser::length_percentage) else {
            break;
        };
        edges.push(value);
    }
    match edges.as_slice() {
        [a] => Some([*a, *a, *a, *a]),
        [a, b] => Some([*a, *b, *a, *b]),
        [a, b, c] => Some([*a, *b, *c, *b]),
        [a, b, c, d] => Some([*a, *b, *c, *d]),
        _ => None,
    }
}

fn parse_four_nonneg(input: &mut ValueParser<'_>) -> Option<[LengthPercentage; 4]> {
    let mut edges = Vec::new();
    while edges.len() < 4 {
        let Some(value) = input.attempt(ValueParser::non_negative_length_percentage) else {
            break;
        };
        edges.push(value);
    }
    match edges.as_slice() {
        [a] => Some([*a, *a, *a, *a]),
        [a, b] => Some([*a, *b, *a, *b]),
        [a, b, c] => Some([*a, *b, *c, *b]),
        [a, b, c, d] => Some([*a, *b, *c, *d]),
        _ => None,
    }
}

fn parse_shape_radii(input: &mut ValueParser<'_>) -> Option<Option<[[LengthPercentage; 2]; 4]>> {
    if input.is_exhausted() {
        return Some(None);
    }
    if !input.keyword("round") {
        return None;
    }
    let horiz = parse_four_nonneg(input)?;
    let vert = if input
        .attempt(|p| match p.next_token()? {
            Token::Delim('/') => Some(()),
            _ => None,
        })
        .is_some()
    {
        parse_four_nonneg(input)?
    } else {
        horiz
    };
    Some(Some([
        [horiz[0], vert[0]],
        [horiz[1], vert[1]],
        [horiz[2], vert[2]],
        [horiz[3], vert[3]],
    ]))
}

fn parse_shape_radius(input: &mut ValueParser<'_>) -> Option<ShapeRadius<LengthPercentage>> {
    if input.keyword("closest-side") {
        Some(ShapeRadius::ClosestSide)
    } else if input.keyword("farthest-side") {
        Some(ShapeRadius::FarthestSide)
    } else {
        Some(ShapeRadius::Length(input.non_negative_length_percentage()?))
    }
}

fn parse_clip_circle(input: &mut ValueParser<'_>) -> Option<BasicShape<LengthPercentage>> {
    let radius = input.attempt(parse_shape_radius).unwrap_or(ShapeRadius::ClosestSide);
    let position = if input.keyword("at") {
        parse_position_offsets(input, false)?
    } else {
        [LengthPercentage::Percentage(0.5), LengthPercentage::Percentage(0.5)]
    };
    input.is_exhausted().then_some(BasicShape::Circle { radius, position })
}

fn parse_clip_ellipse(input: &mut ValueParser<'_>) -> Option<BasicShape<LengthPercentage>> {
    let (rx, ry) = if let Some(rx) = input.attempt(parse_shape_radius) {
        (rx, parse_shape_radius(input)?)
    } else {
        (ShapeRadius::ClosestSide, ShapeRadius::ClosestSide)
    };
    let position = if input.keyword("at") {
        parse_position_offsets(input, false)?
    } else {
        [LengthPercentage::Percentage(0.5), LengthPercentage::Percentage(0.5)]
    };
    input.is_exhausted().then_some(BasicShape::Ellipse { rx, ry, position })
}

const MAX_POLYGON_POINTS: usize = 256;

fn parse_clip_polygon(input: &mut ValueParser<'_>) -> Option<BasicShape<LengthPercentage>> {
    let fill = if let Some(fill) = input.attempt(|p| {
        let fill = if p.keyword("evenodd") {
            FillRule::EvenOdd
        } else if p.keyword("nonzero") {
            FillRule::NonZero
        } else {
            return None;
        };
        comma(p).then_some(fill)
    }) {
        fill
    } else {
        FillRule::NonZero
    };
    let mut points = Vec::new();
    loop {
        let x = input.length_percentage()?;
        let y = input.length_percentage()?;
        if points.len() >= MAX_POLYGON_POINTS {
            return None;
        }
        points.push([x, y]);
        if !comma(input) {
            break;
        }
    }
    (!points.is_empty() && input.is_exhausted()).then(|| BasicShape::Polygon {
        fill,
        points: Arc::from(points),
    })
}

/// `None` when `rect()` or `xywh()` has math that `inset()` cannot say
/// ([`ComputedLength::from_end`]).
fn compute_shape(shape: &SpecifiedShape, cx: &ComputeContext<'_>) -> Option<BasicShape> {
    let length = |v: &LengthPercentage| v.compute(&cx.lengths);
    let radius = |r: &ShapeRadius<LengthPercentage>| match r {
        ShapeRadius::ClosestSide => ShapeRadius::ClosestSide,
        ShapeRadius::FarthestSide => ShapeRadius::FarthestSide,
        ShapeRadius::Length(v) => ShapeRadius::Length(length(v)),
    };
    let corners = |round: &Option<[[LengthPercentage; 2]; 4]>| {
        round.map(|corners| corners.map(|[x, y]| [length(&x), length(&y)]))
    };
    Some(match shape {
        SpecifiedShape::Rect { edges, round } => {
            let [top, right, bottom, left] = edges.map(|edge| edge.map(|v| length(&v)));
            let start = |edge: Option<ComputedLength>| edge.unwrap_or(ComputedLength::Percent(0.));
            let end = |edge: Option<ComputedLength>| match edge {
                None => Some(ComputedLength::Percent(0.)),
                Some(edge) => ComputedLength::from_end(&[edge]),
            };
            BasicShape::Inset {
                edges: [start(top), end(right)?, end(bottom)?, start(left)],
                round: corners(round),
            }
        }
        SpecifiedShape::Xywh { place, round } => {
            let [x, y, w, h] = place.map(|v| length(&v));
            BasicShape::Inset {
                edges: [
                    y,
                    ComputedLength::from_end(&[x, w])?,
                    ComputedLength::from_end(&[y, h])?,
                    x,
                ],
                round: corners(round),
            }
        }
        SpecifiedShape::Shape(BasicShape::Inset { edges, round }) => BasicShape::Inset {
            edges: edges.map(|v| length(&v)),
            round: corners(round),
        },
        SpecifiedShape::Shape(BasicShape::Circle { radius: r, position }) => BasicShape::Circle {
            radius: radius(r),
            position: position.map(|v| length(&v)),
        },
        SpecifiedShape::Shape(BasicShape::Ellipse { rx, ry, position }) => BasicShape::Ellipse {
            rx: radius(rx),
            ry: radius(ry),
            position: position.map(|v| length(&v)),
        },
        SpecifiedShape::Shape(BasicShape::Polygon { fill, points }) => BasicShape::Polygon {
            fill: *fill,
            points: points.iter().map(|[x, y]| [length(x), length(y)]).collect(),
        },
    })
}

#[allow(clippy::borrowed_box)]
fn compute_clip_path(value: &Box<ClipPath<SpecifiedShape>>, cx: &ComputeContext<'_>) -> ClipPath {
    let ClipPath::Clip { geometry, shape } = &**value else {
        return ClipPath::None;
    };
    let geometry = *geometry;
    match shape {
        None => ClipPath::Clip { geometry, shape: None },
        Some(shape) => compute_shape(shape, cx).map_or(ClipPath::None, |shape| ClipPath::Clip {
            geometry,
            shape: Some(shape),
        }),
    }
}

fn compute_border_shape(
    value: &Option<Box<BorderShape<SpecifiedShape>>>,
    cx: &ComputeContext<'_>,
) -> Option<Arc<BorderShape>> {
    let value = value.as_ref()?;
    Some(Arc::new(BorderShape {
        shape: compute_shape(&value.shape, cx)?,
        geometry: value.geometry,
    }))
}

/// `mix-blend-mode` (compositing-1 §5): how this stacking context blends with what is behind it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixBlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    PlusLighter,
    PlusDarker,
}

impl MixBlendMode {
    pub fn is_normal(self) -> bool {
        matches!(self, Self::Normal)
    }
}

impl Keyword for MixBlendMode {
    const WORDS: &'static [(&'static str, MixBlendMode)] = &[
        ("normal", MixBlendMode::Normal),
        ("multiply", MixBlendMode::Multiply),
        ("screen", MixBlendMode::Screen),
        ("overlay", MixBlendMode::Overlay),
        ("darken", MixBlendMode::Darken),
        ("lighten", MixBlendMode::Lighten),
        ("color-dodge", MixBlendMode::ColorDodge),
        ("color-burn", MixBlendMode::ColorBurn),
        ("hard-light", MixBlendMode::HardLight),
        ("soft-light", MixBlendMode::SoftLight),
        ("difference", MixBlendMode::Difference),
        ("exclusion", MixBlendMode::Exclusion),
        ("hue", MixBlendMode::Hue),
        ("saturation", MixBlendMode::Saturation),
        ("color", MixBlendMode::Color),
        ("luminosity", MixBlendMode::Luminosity),
        ("plus-lighter", MixBlendMode::PlusLighter),
        ("plus-darker", MixBlendMode::PlusDarker),
    ];
}

fn parse_mix_blend_mode(input: &mut ValueParser<'_>) -> Option<MixBlendMode> {
    keyword_of(input, MixBlendMode::WORDS)
}

fn parse_filter(input: &mut ValueParser<'_>) -> Option<Vec<FilterFunction>> {
    use FilterFunction::*;
    let mut list = Vec::new();
    if input.keyword("none") {
        return Some(list);
    }
    while let Some(value) = input.next_value() {
        let ComponentValue::Function { name, args } = value else {
            return None;
        };
        if list.len() == 64 {
            return None;
        }
        let mut p = ValueParser::new(args);
        let empty = p.is_exhausted();
        let filter = match name.to_ascii_lowercase().as_str() {
            "blur" => {
                if !empty && p.length_sum()?.is_negative_literal() {
                    return None;
                }
                Blur
            }
            "drop-shadow" => {
                if crate::values::parse_text_shadow_list(&mut p)?.len() != 1 {
                    return None;
                }
                DropShadow
            }
            "hue-rotate" => {
                let degrees = if empty || p.attempt(|q| (q.number()? == 0.).then_some(())).is_some() {
                    0.
                } else {
                    let Token::Dimension { value, unit, .. } = p.next_token()? else {
                        return None;
                    };
                    match unit.to_ascii_lowercase().as_str() {
                        "deg" => *value,
                        "turn" => value * 360.,
                        "grad" => value * 0.9,
                        "rad" => value.to_degrees(),
                        _ => return None,
                    }
                };
                if !(degrees as f32).is_finite() {
                    return None;
                }
                HueRotate(degrees as f32)
            }
            name => {
                let n = if empty { 1. } else { parse_opacity(&mut p)? };
                if !n.is_finite() || n < 0. {
                    return None;
                }
                match name {
                    "brightness" => Brightness(n),
                    "contrast" => Contrast(n),
                    "saturate" => Saturate(n),
                    "opacity" => Opacity(n.min(1.)),
                    "grayscale" => Grayscale(n.min(1.)),
                    "invert" => Invert(n.min(1.)),
                    "sepia" => Sepia(n.min(1.)),
                    _ => return None,
                }
            }
        };
        if !p.is_exhausted() {
            return None;
        }
        list.push(filter);
    }
    (!list.is_empty()).then_some(list)
}

fn parse_opacity(input: &mut ValueParser<'_>) -> Option<f32> {
    if let Some(n) = input.number() {
        return Some(n);
    }
    input.attempt(|p| match p.next_token()? {
        Token::Percentage(v) => Some(*v as f32 / 100.0),
        _ => None,
    })
}

fn parse_animation_name(input: &mut ValueParser<'_>) -> Option<Option<String>> {
    if let Some(name) = input.attempt(|p| match p.next_token()? {
        Token::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }) {
        return Some(Some(name));
    }
    let ident = match input.next_token()? {
        Token::Ident(s) => s.clone(),
        _ => return None,
    };
    if ident.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let reserved = ["default", "revert-rule"];
    if CssWideKeyword::from_ident(&ident).is_some() || reserved.iter().any(|word| ident.eq_ignore_ascii_case(word)) {
        return None;
    }
    Some(Some(ident))
}

/// A `<time>` or a `calc()` of times, in milliseconds. A calculated one is brought into the range.
fn parse_time_ms(input: &mut ValueParser<'_>, allow_negative: bool) -> Option<f32> {
    if let Some((ms, unit)) = input.calc() {
        let ms = if allow_negative { ms } else { ms.max(0.) } as f32;
        return (unit == crate::values::CalcUnit::Time && ms.is_finite()).then_some(ms + 0.);
    }
    let ms = match input.next_token()? {
        Token::Dimension { value, unit, .. } => (value * crate::values::time_unit(unit)?) as f32,
        _ => return None,
    };
    // A zero has no sign.
    (ms.is_finite() && (allow_negative || ms >= 0.0)).then_some(ms + 0.)
}

/// Values of a list with commas between them.
fn comma_list<T>(input: &mut ValueParser<'_>, parse: impl Fn(&mut ValueParser<'_>) -> Option<T>) -> Option<Vec<T>> {
    let mut list = vec![parse(input)?];
    while !input.is_exhausted() {
        if !matches!(input.next_token(), Some(Token::Comma)) {
            return None;
        }
        list.push(parse(input)?);
    }
    Some(list)
}

fn keyword_list<T: Keyword>(input: &mut ValueParser<'_>) -> Option<Vec<T>> {
    comma_list(input, |input| keyword_of(input, T::WORDS))
}

fn parse_animation_names(input: &mut ValueParser<'_>) -> Option<Vec<Option<String>>> {
    comma_list(input, parse_animation_name)
}

fn parse_durations(input: &mut ValueParser<'_>) -> Option<Vec<f32>> {
    comma_list(input, |input| parse_time_ms(input, false))
}

fn parse_delays(input: &mut ValueParser<'_>) -> Option<Vec<f32>> {
    comma_list(input, |input| parse_time_ms(input, true))
}

fn parse_timing_functions(input: &mut ValueParser<'_>) -> Option<Vec<AnimationTimingFunction>> {
    comma_list(input, parse_timing_function)
}

fn parse_animation_iteration_counts(input: &mut ValueParser<'_>) -> Option<Vec<AnimationIterationCount>> {
    comma_list(input, parse_animation_iteration_count)
}

fn timing_function_from_args(name: &str, args: &[ComponentValue]) -> Option<AnimationTimingFunction> {
    if name.eq_ignore_ascii_case("steps") {
        let mut p = ValueParser::new(args);
        let count = match p.next_token()? {
            Token::Number {
                value, integer: true, ..
            } if *value >= 1.0 && *value <= 1_000_000.0 => *value as u32,
            _ => return None,
        };
        let position = if p.is_exhausted() {
            StepPosition::End
        } else {
            if !matches!(p.next_token(), Some(Token::Comma)) {
                return None;
            }
            let pos = p.ident()?.to_ascii_lowercase();
            match pos.as_str() {
                "start" | "jump-start" => StepPosition::Start,
                "end" | "jump-end" => StepPosition::End,
                "jump-none" if count > 1 => StepPosition::None,
                "jump-both" => StepPosition::Both,
                _ => return None,
            }
        };
        return p
            .is_exhausted()
            .then_some(AnimationTimingFunction::Steps { count, position });
    }
    if name.eq_ignore_ascii_case("cubic-bezier") {
        let mut p = ValueParser::new(args);
        let mut coords = [0.0f32; 4];
        for (i, coord) in coords.iter_mut().enumerate() {
            if i > 0 && !matches!(p.next_token(), Some(Token::Comma)) {
                return None;
            }
            *coord = p.number()?;
            if !(*coord).is_finite() {
                return None;
            }
        }
        if !p.is_exhausted() || !(0.0..=1.0).contains(&coords[0]) || !(0.0..=1.0).contains(&coords[2]) {
            return None;
        }
        return Some(AnimationTimingFunction::CubicBezier {
            x1: coords[0],
            y1: coords[1],
            x2: coords[2],
            y2: coords[3],
        });
    }
    if name.eq_ignore_ascii_case("linear") {
        return linear_points(args).map(AnimationTimingFunction::Points);
    }
    None
}

/// The points of `linear()` (css-easing-2 §2.2.1): each argument is an output with up to two
/// inputs. Inputs that are left out are spread evenly, and none is before the one ahead of it.
fn linear_points(args: &[ComponentValue]) -> Option<Arc<[(f32, f32)]>> {
    let mut points: Vec<(Option<f32>, f32)> = Vec::new();
    for stop in args.split(|v| v.token() == Some(&Token::Comma)) {
        let mut p = ValueParser::new(stop);
        let percentage = |p: &mut ValueParser<'_>| {
            p.attempt(|p| match p.next_token()? {
                Token::Percentage(v) => Some(*v as f32 / 100.0),
                _ => None,
            })
        };
        let mut from = percentage(&mut p);
        let output = p.number()?;
        if from.is_none() {
            from = percentage(&mut p);
        }
        let to = from.and_then(|_| percentage(&mut p));
        if !p.is_exhausted() || !output.is_finite() {
            return None;
        }
        points.push((from, output));
        if to.is_some() {
            points.push((to, output));
        }
    }
    if points.len() < 2 {
        return None;
    }
    let end = points.len() - 1;
    points[0].0.get_or_insert(0.0);
    points[end].0.get_or_insert(1.0);
    let mut furthest = f32::NEG_INFINITY;
    for input in points.iter_mut().filter_map(|p| p.0.as_mut()) {
        furthest = furthest.max(*input);
        *input = furthest;
    }
    let mut known = 0;
    for i in 1..points.len() {
        let Some(end) = points[i].0 else { continue };
        let start = points[known].0.unwrap_or(0.0);
        for (step, point) in points[known..i].iter_mut().enumerate().skip(1) {
            point.0 = Some(start + (end - start) * step as f32 / (i - known) as f32);
        }
        known = i;
    }
    Some(
        points
            .into_iter()
            .map(|(input, output)| (input.unwrap_or(0.0), output))
            .collect(),
    )
}

fn parse_timing_function(input: &mut ValueParser<'_>) -> Option<AnimationTimingFunction> {
    if let Some(tf) = input.attempt(|p| match p.next_value()? {
        ComponentValue::Function { name, args } => timing_function_from_args(name, args),
        _ => None,
    }) {
        return Some(tf);
    }
    keyword_of(
        input,
        &[
            ("linear", AnimationTimingFunction::Linear),
            ("ease", AnimationTimingFunction::Ease),
            ("ease-in", AnimationTimingFunction::EaseIn),
            ("ease-out", AnimationTimingFunction::EaseOut),
            ("ease-in-out", AnimationTimingFunction::EaseInOut),
            ("step-start", AnimationTimingFunction::StepStart),
            ("step-end", AnimationTimingFunction::StepEnd),
        ],
    )
}

fn parse_animation_iteration_count(input: &mut ValueParser<'_>) -> Option<AnimationIterationCount> {
    if input.keyword("infinite") {
        return Some(AnimationIterationCount::Infinite);
    }
    if let Some(n) = input.non_negative_number_calc() {
        return Some(AnimationIterationCount::Count(n));
    }
    let n = input.number()?;
    (n >= 0.0 && n.is_finite()).then_some(AnimationIterationCount::Count(n))
}

impl Keyword for AnimationDirection {
    const WORDS: &'static [(&'static str, AnimationDirection)] = &[
        ("normal", AnimationDirection::Normal),
        ("reverse", AnimationDirection::Reverse),
        ("alternate", AnimationDirection::Alternate),
        ("alternate-reverse", AnimationDirection::AlternateReverse),
    ];
}

impl Keyword for AnimationFillMode {
    const WORDS: &'static [(&'static str, AnimationFillMode)] = &[
        ("none", AnimationFillMode::None),
        ("forwards", AnimationFillMode::Forwards),
        ("backwards", AnimationFillMode::Backwards),
        ("both", AnimationFillMode::Both),
    ];
}

impl Keyword for AnimationPlayState {
    const WORDS: &'static [(&'static str, AnimationPlayState)] = &[
        ("running", AnimationPlayState::Running),
        ("paused", AnimationPlayState::Paused),
    ];
}

/// The parts of one animation of the `animation` shorthand.
#[derive(Default)]
struct SingleAnimation {
    name: Option<Option<String>>,
    duration: Option<f32>,
    function: Option<AnimationTimingFunction>,
    iterations: Option<AnimationIterationCount>,
    direction: Option<AnimationDirection>,
    delay: Option<f32>,
    play_state: Option<AnimationPlayState>,
    fill: Option<AnimationFillMode>,
}

/// One animation, its parts in any order, up to a comma. The first time is the duration and the
/// second the delay. A word that can be said of another part is that part's, and only then the name.
fn parse_single_animation(input: &mut ValueParser<'_>) -> Option<SingleAnimation> {
    fn take<T>(part: &mut Option<T>, value: Option<T>) -> bool {
        let taken = part.is_none() && value.is_some();
        if taken {
            *part = value;
        }
        taken
    }
    let mut one = SingleAnimation::default();
    let mut any = false;
    while !input.is_exhausted() {
        let mut comma = false;
        input.attempt(|p| {
            comma = p.next_token() == Some(&Token::Comma);
            None::<()>
        });
        if comma {
            break;
        }
        any = true;
        if one.delay.is_none()
            && let Some((time, at)) = input.with_range(|p| parse_time_ms(p, one.duration.is_some()))
        {
            let (part, id) = if one.duration.is_none() {
                (&mut one.duration, L::AnimationDuration)
            } else {
                (&mut one.delay, L::AnimationDelay)
            };
            *part = Some(time);
            input.note(id, Said::Here(at));
            continue;
        }
        let taken = (one.function.is_none() && take(&mut one.function, input.attempt(parse_timing_function)))
            || (one.iterations.is_none() && take(&mut one.iterations, input.attempt(parse_animation_iteration_count)))
            || (one.direction.is_none() && take(&mut one.direction, input.attempt(|p| keyword_of(p, Keyword::WORDS))))
            || (one.play_state.is_none()
                && take(&mut one.play_state, input.attempt(|p| keyword_of(p, Keyword::WORDS))))
            || (one.fill.is_none() && take(&mut one.fill, input.attempt(|p| keyword_of(p, Keyword::WORDS))))
            || (one.name.is_none() && take(&mut one.name, input.attempt(parse_animation_name)));
        if !taken {
            return None;
        }
    }
    for (time, id) in [(one.duration, L::AnimationDuration), (one.delay, L::AnimationDelay)] {
        if time.is_none() {
            input.note(id, Said::Omitted);
        }
    }
    any.then_some(one)
}

/// The `animation` shorthand (css-animations-1 §4.10).
fn parse_animation(input: &mut ValueParser<'_>) -> Option<Vec<PropertyDeclaration>> {
    use PropertyDeclaration as D;
    let all = comma_list(input, parse_single_animation)?;
    fn list<T>(all: &[SingleAnimation], part: impl Fn(&SingleAnimation) -> Option<T>, initial: T) -> Vec<T>
    where
        T: Clone,
    {
        all.iter().map(|one| part(one).unwrap_or(initial.clone())).collect()
    }
    Some(vec![
        D::AnimationName(list(&all, |one| one.name.clone(), None)),
        D::AnimationDuration(list(&all, |one| one.duration, 0.0)),
        D::AnimationTimingFunction(list(&all, |one| one.function.clone(), AnimationTimingFunction::Ease)),
        D::AnimationIterationCount(list(&all, |one| one.iterations, AnimationIterationCount::Count(1.0))),
        D::AnimationDirection(list(&all, |one| one.direction, AnimationDirection::Normal)),
        D::AnimationDelay(list(&all, |one| one.delay, 0.0)),
        D::AnimationPlayState(list(&all, |one| one.play_state, AnimationPlayState::Running)),
        D::AnimationFillMode(list(&all, |one| one.fill, AnimationFillMode::None)),
    ])
}

fn parse_transition_property(input: &mut ValueParser<'_>) -> Option<Vec<TransitionProperty>> {
    let first = input.ident()?;
    if CssWideKeyword::from_ident(&first).is_some() {
        return None;
    }
    if first == "all" {
        return input.is_exhausted().then_some(vec![TransitionProperty::All]);
    }
    if first == "none" {
        return input.is_exhausted().then_some(vec![TransitionProperty::None]);
    }
    let mut properties = vec![TransitionProperty::Named(first)];
    while !input.is_exhausted() {
        if !matches!(input.next_token(), Some(Token::Comma)) {
            return None;
        }
        let ident = input.ident()?;
        if ident == "all" || ident == "none" || CssWideKeyword::from_ident(&ident).is_some() {
            return None;
        }
        properties.push(TransitionProperty::Named(ident));
    }
    Some(properties)
}

fn is_transition_timing_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "linear" | "ease" | "ease-in" | "ease-out" | "ease-in-out" | "step-start" | "step-end"
    )
}

/// The `transition` shorthand: comma-separated single transitions, each
/// `[none | <custom-ident>] || <time> || <timing-function> || <time>`
/// (the first time is the duration, the second the delay; omitted
/// components take their initial values).
fn parse_transition(input: &mut ValueParser<'_>) -> Option<Vec<PropertyDeclaration>> {
    use PropertyDeclaration as D;
    let (mut properties, mut durations, mut timings, mut delays) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut property, mut duration, mut timing, mut delay) = (None, None, None, None);
    let mut times = 0;
    let mut started = false;
    let omitted = |input: &mut ValueParser<'_>, duration: Option<f32>, delay: Option<f32>| {
        for (time, id) in [(duration, L::TransitionDuration), (delay, L::TransitionDelay)] {
            if time.is_none() {
                input.note(id, Said::Omitted);
            }
        }
    };
    while !input.is_exhausted() {
        if input
            .attempt(|p| matches!(p.next_token()?, Token::Comma).then_some(()))
            .is_some()
        {
            if !started {
                return None;
            }
            omitted(input, duration, delay);
            properties.push(property.take().unwrap_or(TransitionProperty::All));
            durations.push(duration.take().unwrap_or(0.0));
            timings.push(timing.take().unwrap_or(AnimationTimingFunction::Ease));
            delays.push(delay.take().unwrap_or(0.0));
            times = 0;
            started = false;
            if input.is_exhausted() {
                return None;
            }
            continue;
        }
        if times < 2
            && let Some((t, at)) = input.with_range(|p| parse_time_ms(p, times != 0))
        {
            if times == 0 {
                duration = Some(t);
                input.note(L::TransitionDuration, Said::Here(at));
            } else {
                delay = Some(t);
                input.note(L::TransitionDelay, Said::Here(at));
            }
            times += 1;
            started = true;
            continue;
        }
        if timing.is_none()
            && let Some(v) = input.attempt(parse_timing_function)
        {
            timing = Some(v);
            started = true;
            continue;
        }
        if property.is_none()
            && let Some(v) = input.attempt(|p| {
                let ident = p.ident()?;
                if CssWideKeyword::from_ident(&ident).is_some() || is_transition_timing_keyword(&ident) {
                    return None;
                }
                Some(if ident == "all" {
                    TransitionProperty::All
                } else if ident == "none" {
                    TransitionProperty::None
                } else {
                    TransitionProperty::Named(ident)
                })
            })
        {
            property = Some(v);
            started = true;
            continue;
        }
        return None;
    }
    if !started {
        return None;
    }
    omitted(input, duration, delay);
    properties.push(property.unwrap_or(TransitionProperty::All));
    durations.push(duration.unwrap_or(0.0));
    timings.push(timing.unwrap_or(AnimationTimingFunction::Ease));
    delays.push(delay.unwrap_or(0.0));
    Some(vec![
        D::TransitionProperty(properties),
        D::TransitionDuration(durations),
        D::TransitionTimingFunction(timings),
        D::TransitionDelay(delays),
    ])
}

// ---- shorthands ----

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecorationLine {
    pub underline: bool,
    pub overline: bool,
    pub line_through: bool,
    pub blink: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecorationStyle {
    Solid,
    Double,
    Dotted,
    Dashed,
    Wavy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnderlinePosition {
    Auto,
    FromFont,
    FromFontLeft,
    FromFontRight,
    Under,
    Left,
    Right,
    UnderLeft,
    UnderRight,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DecorationThickness<T> {
    Auto,
    FromFont,
    Length(T),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipSpaces {
    None,
    Start,
    End,
    Edges,
    All,
}

fn parse_decoration_break(input: &mut ValueParser<'_>) -> Option<bool> {
    if input.keyword("clone") {
        Some(true)
    } else {
        input.keyword("slice").then_some(false)
    }
}

fn parse_decoration_inset(input: &mut ValueParser<'_>) -> Option<[LengthPercentage; 2]> {
    if input.keyword("auto") {
        // UA choice: leave a small gap proportional to the decorating
        // font at each end, independent of the length of the run.
        return Some(
            [LengthPercentage::Length(Length {
                value: 0.1,
                unit: crate::values::LengthUnit::Em,
            }); 2],
        );
    }
    let start = input.length_percentage()?;
    Some([start, input.length_percentage().unwrap_or(start)])
}

fn compute_decoration_inset(v: &[LengthPercentage; 2], cx: &ComputeContext<'_>) -> Option<Arc<[ComputedLength; 2]>> {
    Some(Arc::new(v.map(|l| l.compute(&cx.lengths))))
}

fn parse_skip_ink(input: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(input, &[("auto", true), ("all", true), ("none", false)])
}

fn parse_skip_spaces(input: &mut ValueParser<'_>) -> Option<SkipSpaces> {
    use SkipSpaces::*;
    if input.keyword("none") {
        Some(None)
    } else if input.keyword("all") {
        Some(All)
    } else if input.keyword("start") {
        Some(if input.keyword("end") { Edges } else { Start })
    } else if input.keyword("end") {
        Some(if input.keyword("start") { Edges } else { End })
    } else {
        Option::None
    }
}

/// One decorating box's metrics, relative to a text fragment's baseline.
#[derive(Clone, Debug, PartialEq)]
pub struct TextDecoration {
    pub inset: Option<Arc<[ComputedLength; 2]>>,
    pub clone_per_line: bool,
    pub rtl: bool,
    pub trim: [f32; 2],
    pub inset_padding: f32,
    pub phase: f32,
    pub line_width: f32,
    pub line: DecorationLine,
    pub style: DecorationStyle,
    pub color: Rgba,
    pub thickness: f32,
    pub strike_thickness: f32,
    pub underline: f32,
    pub overline: f32,
    pub strike: f32,
}

fn parse_decoration_line(input: &mut ValueParser<'_>) -> Option<DecorationLine> {
    let mut lines = DecorationLine::default();
    if input.keyword("none") {
        return Some(lines);
    }
    loop {
        let slot = if input.keyword("underline") {
            &mut lines.underline
        } else if input.keyword("overline") {
            &mut lines.overline
        } else if input.keyword("line-through") {
            &mut lines.line_through
        } else if input.keyword("blink") {
            &mut lines.blink
        } else {
            break;
        };
        if *slot {
            return None;
        }
        *slot = true;
    }
    (lines != DecorationLine::default()).then_some(lines)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmphasisStyle {
    None,
    Auto { open: bool },
    Mark(Arc<str>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EmphasisPosition {
    #[default]
    Auto,
    Explicit {
        under: bool,
        left: bool,
    },
}

fn parse_ruby_position(input: &mut ValueParser<'_>) -> Option<bool> {
    keyword_of(input, &[("over", false), ("under", true)])
}

fn parse_emphasis_position(input: &mut ValueParser<'_>) -> Option<EmphasisPosition> {
    if input.attempt(|p| keyword_of(p, &[("auto", ())])).is_some() {
        return Some(EmphasisPosition::default());
    }
    let (mut under, mut left) = (None, None);
    while !input.is_exhausted() {
        match input.ident()?.as_str() {
            side @ ("over" | "under") if under.is_none() => under = Some(side == "under"),
            side @ ("left" | "right") if left.is_none() => left = Some(side == "left"),
            _ => return None,
        }
    }
    Some(EmphasisPosition::Explicit {
        under: under?,
        left: left.unwrap_or(false),
    })
}

fn parse_emphasis_style(input: &mut ValueParser<'_>) -> Option<EmphasisStyle> {
    if let Some(s) = input.attempt(|p| match p.next_token()? {
        Token::String(s) => Some(Arc::from(s.as_str())),
        _ => None,
    }) {
        return Some(EmphasisStyle::Mark(s));
    }
    if input.attempt(|p| keyword_of(p, &[("none", ())])).is_some() {
        return Some(EmphasisStyle::None);
    }
    let fill = |p: &mut ValueParser<'_>| keyword_of(p, &[("open", true), ("filled", false)]);
    let open = input.attempt(fill);
    let shape = input.attempt(|p| {
        keyword_of(
            p,
            &[
                ("dot", ["•", "◦"]),
                ("circle", ["●", "○"]),
                ("double-circle", ["◉", "◎"]),
                ("triangle", ["▲", "△"]),
                ("sesame", ["﹅", "﹆"]),
            ],
        )
    });
    if let Some(pair) = shape {
        let open = open.or_else(|| input.attempt(fill)).unwrap_or(false);
        Some(EmphasisStyle::Mark(Arc::from(pair[open as usize])))
    } else {
        open.map(|open| EmphasisStyle::Auto { open })
    }
}

impl Keyword for DecorationStyle {
    const WORDS: &'static [(&'static str, DecorationStyle)] = &[
        ("solid", DecorationStyle::Solid),
        ("double", DecorationStyle::Double),
        ("dotted", DecorationStyle::Dotted),
        ("dashed", DecorationStyle::Dashed),
        ("wavy", DecorationStyle::Wavy),
    ];
}
fn parse_decoration_style(input: &mut ValueParser<'_>) -> Option<DecorationStyle> {
    keyword_of(input, DecorationStyle::WORDS)
}
fn parse_underline_position(input: &mut ValueParser<'_>) -> Option<UnderlinePosition> {
    use UnderlinePosition::*;
    if input.keyword("auto") {
        return Some(Auto);
    }
    let metric = |p: &mut ValueParser<'_>| keyword_of(p, &[("from-font", FromFont), ("under", Under)]);
    let first = input.attempt(metric);
    let side = input.attempt(|p| keyword_of(p, &[("left", Left), ("right", Right)]));
    match (first.or_else(|| input.attempt(metric)), side) {
        (Some(FromFont), Some(Left)) => Some(FromFontLeft),
        (Some(FromFont), Some(Right)) => Some(FromFontRight),
        (Some(Under), Some(Left)) => Some(UnderLeft),
        (Some(Under), Some(Right)) => Some(UnderRight),
        (position, side) => position.or(side),
    }
}
fn parse_thickness(input: &mut ValueParser<'_>) -> Option<DecorationThickness<LengthPercentage>> {
    if input.keyword("auto") {
        Some(DecorationThickness::Auto)
    } else if input.keyword("from-font") {
        Some(DecorationThickness::FromFont)
    } else {
        input.non_negative_length_percentage().map(DecorationThickness::Length)
    }
}
fn compute_thickness(
    v: &DecorationThickness<LengthPercentage>,
    cx: &ComputeContext<'_>,
) -> DecorationThickness<ComputedLength> {
    use DecorationThickness::*;
    match v {
        Auto => Auto,
        FromFont => FromFont,
        Length(l) => Length(compute_length_percentage(l, cx)),
    }
}

/// The shorthands the engine knows, each expanding to its longhands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShorthandId {
    ContainIntrinsicSize,
    All,
    TextEmphasis,
    TextDecoration,
    GridColumn,
    GridRow,
    GridArea,
    GridTemplate,
    Grid,
    PlaceContent,
    PlaceItems,
    PlaceSelf,
    Flex,
    FlexFlow,
    Columns,
    ColumnRule,
    RowRule,
    /// Both of them.
    Rule,
    WhiteSpace,
    TextAlign,
    TextWrap,
    LineClamp,
    WebkitLineClamp,
    Gap,
    Font,
    FontVariant,
    FontSynthesis,
    Inset,
    Margin,
    MarginInline,
    MarginBlock,
    Padding,
    BorderWidth,
    BorderStyle,
    BorderColor,
    BorderInlineStart,
    BorderInlineEnd,
    BorderBlockStart,
    BorderBlockEnd,
    BorderInline,
    BorderBlock,
    BorderInlineWidth,
    BorderInlineStyle,
    BorderInlineColor,
    BorderBlockWidth,
    BorderBlockStyle,
    BorderBlockColor,
    BorderTop,
    BorderRight,
    BorderBottom,
    BorderLeft,
    Outline,
    Border,
    BorderRadius,
    Background,
    ListStyle,
    Overflow,
    OverscrollBehavior,
    Animation,
    Transition,
}

use LonghandId as L;

impl ShorthandId {
    pub const ALL: &'static [ShorthandId] = &[
        ShorthandId::All,
        ShorthandId::TextEmphasis,
        ShorthandId::TextDecoration,
        ShorthandId::GridRow,
        ShorthandId::GridColumn,
        ShorthandId::GridArea,
        ShorthandId::GridTemplate,
        ShorthandId::Grid,
        ShorthandId::PlaceContent,
        ShorthandId::PlaceItems,
        ShorthandId::PlaceSelf,
        ShorthandId::Gap,
        ShorthandId::ContainIntrinsicSize,
        ShorthandId::FlexFlow,
        ShorthandId::Columns,
        ShorthandId::ColumnRule,
        ShorthandId::RowRule,
        ShorthandId::Rule,
        ShorthandId::WhiteSpace,
        ShorthandId::TextAlign,
        ShorthandId::TextWrap,
        ShorthandId::LineClamp,
        ShorthandId::WebkitLineClamp,
        ShorthandId::Flex,
        ShorthandId::Font,
        ShorthandId::FontVariant,
        ShorthandId::FontSynthesis,
        ShorthandId::Inset,
        ShorthandId::Margin,
        ShorthandId::MarginInline,
        ShorthandId::MarginBlock,
        ShorthandId::Padding,
        ShorthandId::BorderWidth,
        ShorthandId::BorderStyle,
        ShorthandId::BorderColor,
        ShorthandId::BorderInlineStart,
        ShorthandId::BorderInlineEnd,
        ShorthandId::BorderBlockStart,
        ShorthandId::BorderBlockEnd,
        ShorthandId::BorderInline,
        ShorthandId::BorderBlock,
        ShorthandId::BorderInlineWidth,
        ShorthandId::BorderInlineStyle,
        ShorthandId::BorderInlineColor,
        ShorthandId::BorderBlockWidth,
        ShorthandId::BorderBlockStyle,
        ShorthandId::BorderBlockColor,
        ShorthandId::BorderTop,
        ShorthandId::BorderRight,
        ShorthandId::BorderBottom,
        ShorthandId::BorderLeft,
        ShorthandId::Outline,
        ShorthandId::Border,
        ShorthandId::BorderRadius,
        ShorthandId::Background,
        ShorthandId::ListStyle,
        ShorthandId::Overflow,
        ShorthandId::OverscrollBehavior,
        ShorthandId::Animation,
        ShorthandId::Transition,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::GridRow => "grid-row",
            Self::GridColumn => "grid-column",
            Self::GridArea => "grid-area",
            ShorthandId::GridTemplate => "grid-template",
            ShorthandId::Grid => "grid",
            ShorthandId::PlaceContent => "place-content",
            ShorthandId::PlaceItems => "place-items",
            ShorthandId::PlaceSelf => "place-self",
            ShorthandId::Gap => "gap",
            ShorthandId::ContainIntrinsicSize => "contain-intrinsic-size",
            ShorthandId::FlexFlow => "flex-flow",
            ShorthandId::Columns => "columns",
            ShorthandId::ColumnRule => "column-rule",
            ShorthandId::RowRule => "row-rule",
            ShorthandId::Rule => "rule",
            ShorthandId::WhiteSpace => "white-space",
            ShorthandId::TextAlign => "text-align",
            ShorthandId::TextWrap => "text-wrap",
            ShorthandId::LineClamp => "line-clamp",
            ShorthandId::WebkitLineClamp => "-webkit-line-clamp",
            ShorthandId::TextEmphasis => "text-emphasis",
            ShorthandId::TextDecoration => "text-decoration",
            ShorthandId::Flex => "flex",
            ShorthandId::Font => "font",
            ShorthandId::FontVariant => "font-variant",
            ShorthandId::FontSynthesis => "font-synthesis",
            ShorthandId::Inset => "inset",
            ShorthandId::Margin => "margin",
            ShorthandId::MarginInline => "margin-inline",
            ShorthandId::MarginBlock => "margin-block",
            ShorthandId::Padding => "padding",
            ShorthandId::BorderWidth => "border-width",
            ShorthandId::BorderStyle => "border-style",
            ShorthandId::BorderColor => "border-color",
            ShorthandId::BorderInlineStart => "border-inline-start",
            ShorthandId::BorderInlineEnd => "border-inline-end",
            ShorthandId::BorderBlockStart => "border-block-start",
            ShorthandId::BorderBlockEnd => "border-block-end",
            ShorthandId::BorderInline => "border-inline",
            ShorthandId::BorderBlock => "border-block",
            ShorthandId::BorderInlineWidth => "border-inline-width",
            ShorthandId::BorderInlineStyle => "border-inline-style",
            ShorthandId::BorderInlineColor => "border-inline-color",
            ShorthandId::BorderBlockWidth => "border-block-width",
            ShorthandId::BorderBlockStyle => "border-block-style",
            ShorthandId::BorderBlockColor => "border-block-color",
            ShorthandId::BorderTop => "border-top",
            ShorthandId::BorderRight => "border-right",
            ShorthandId::BorderBottom => "border-bottom",
            ShorthandId::BorderLeft => "border-left",
            ShorthandId::Outline => "outline",
            ShorthandId::Border => "border",
            ShorthandId::BorderRadius => "border-radius",
            ShorthandId::Background => "background",
            ShorthandId::ListStyle => "list-style",
            ShorthandId::Overflow => "overflow",
            ShorthandId::OverscrollBehavior => "overscroll-behavior",
            ShorthandId::Animation => "animation",
            ShorthandId::Transition => "transition",
        }
    }

    pub fn from_name(name: &str) -> Option<ShorthandId> {
        ShorthandId::ALL
            .iter()
            .copied()
            .find(|s| s.name().eq_ignore_ascii_case(name))
    }

    /// The longhands the shorthand sets (all of them, even those it leaves at initial).
    pub fn longhands(self) -> &'static [LonghandId] {
        match self {
            Self::All => {
                static LONGHANDS: std::sync::OnceLock<Vec<LonghandId>> = std::sync::OnceLock::new();
                LONGHANDS.get_or_init(|| {
                    L::ALL
                        .iter()
                        .copied()
                        .filter(|id| !matches!(id, L::Direction | L::UnicodeBidi))
                        .collect()
                })
            }
            Self::GridRow => &[L::GridRowStart, L::GridRowEnd],
            Self::GridColumn => &[L::GridColumnStart, L::GridColumnEnd],
            Self::GridArea => &[L::GridRowStart, L::GridColumnStart, L::GridRowEnd, L::GridColumnEnd],
            Self::Grid => &[
                L::GridTemplateRows,
                L::GridTemplateColumns,
                L::GridTemplateAreas,
                L::GridAutoRows,
                L::GridAutoColumns,
                L::GridAutoFlow,
            ],
            ShorthandId::GridTemplate => &[L::GridTemplateRows, L::GridTemplateColumns, L::GridTemplateAreas],
            ShorthandId::PlaceContent => &[L::AlignContent, L::JustifyContent],
            ShorthandId::PlaceItems => &[L::AlignItems, L::JustifyItems],
            ShorthandId::PlaceSelf => &[L::AlignSelf, L::JustifySelf],
            ShorthandId::Gap => &[L::RowGap, L::ColumnGap],
            ShorthandId::ContainIntrinsicSize => &[L::ContainIntrinsicWidth, L::ContainIntrinsicHeight],
            ShorthandId::Overflow => &[L::OverflowX, L::OverflowY],
            ShorthandId::OverscrollBehavior => &[L::OverscrollBehaviorX, L::OverscrollBehaviorY],
            ShorthandId::Animation => &[
                L::AnimationName,
                L::AnimationDuration,
                L::AnimationTimingFunction,
                L::AnimationIterationCount,
                L::AnimationDirection,
                L::AnimationDelay,
                L::AnimationPlayState,
                L::AnimationFillMode,
            ],
            ShorthandId::Transition => &[
                L::TransitionProperty,
                L::TransitionDuration,
                L::TransitionTimingFunction,
                L::TransitionDelay,
            ],
            ShorthandId::FlexFlow => &[L::FlexDirection, L::FlexWrap],
            ShorthandId::Columns => &[L::ColumnWidth, L::ColumnCount, L::ColumnHeight],
            ShorthandId::ColumnRule => &[L::ColumnRuleWidth, L::ColumnRuleStyle, L::ColumnRuleColor],
            ShorthandId::RowRule => &[L::RowRuleWidth, L::RowRuleStyle, L::RowRuleColor],
            ShorthandId::Rule => &[
                L::ColumnRuleWidth,
                L::ColumnRuleStyle,
                L::ColumnRuleColor,
                L::RowRuleWidth,
                L::RowRuleStyle,
                L::RowRuleColor,
            ],
            ShorthandId::WhiteSpace => &[L::WhiteSpaceCollapse, L::TextWrapMode, L::WhiteSpaceTrim],
            ShorthandId::TextAlign => &[L::TextAlign, L::TextAlignLast],
            ShorthandId::TextWrap => &[L::TextWrapMode, L::TextWrapStyle],
            ShorthandId::LineClamp | ShorthandId::WebkitLineClamp => &[L::MaxLines, L::Continue, L::BlockEllipsis],
            ShorthandId::TextEmphasis => &[L::TextEmphasisStyle, L::TextEmphasisColor],
            ShorthandId::TextDecoration => &[
                L::TextDecorationLine,
                L::TextDecorationStyle,
                L::TextDecorationColor,
                L::TextDecorationThickness,
            ],
            ShorthandId::Flex => &[L::FlexGrow, L::FlexShrink, L::FlexBasis],
            ShorthandId::Font => &[
                L::FontStyle,
                L::FontVariantCaps,
                L::FontVariantNumeric,
                L::FontWeight,
                L::FontSize,
                L::FontSizeAdjust,
                L::LineHeight,
                L::FontFamily,
                L::FontOpticalSizing,
                L::FontVariationSettings,
                L::FontVariantLigatures,
                L::FontVariantEastAsian,
                L::FontVariantAlternates,
                L::FontVariantPosition,
                L::FontVariantEmoji,
                L::FontFeatureSettings,
                L::FontKerning,
                L::FontLanguageOverride,
            ],
            ShorthandId::FontVariant => &[
                L::FontVariantCaps,
                L::FontVariantNumeric,
                L::FontVariantLigatures,
                L::FontVariantEastAsian,
                L::FontVariantAlternates,
                L::FontVariantPosition,
                L::FontVariantEmoji,
            ],
            ShorthandId::FontSynthesis => &[
                L::FontSynthesisWeight,
                L::FontSynthesisStyle,
                L::FontSynthesisSmallCaps,
                L::FontSynthesisPosition,
            ],
            ShorthandId::Inset => &[L::Top, L::Right, L::Bottom, L::Left],
            ShorthandId::Margin => &[L::MarginTop, L::MarginRight, L::MarginBottom, L::MarginLeft],
            ShorthandId::MarginInline => &[L::MarginInlineStart, L::MarginInlineEnd],
            ShorthandId::MarginBlock => &[L::MarginBlockStart, L::MarginBlockEnd],
            ShorthandId::Padding => &[L::PaddingTop, L::PaddingRight, L::PaddingBottom, L::PaddingLeft],
            ShorthandId::BorderWidth => &[
                L::BorderTopWidth,
                L::BorderRightWidth,
                L::BorderBottomWidth,
                L::BorderLeftWidth,
            ],
            ShorthandId::BorderStyle => &[
                L::BorderTopStyle,
                L::BorderRightStyle,
                L::BorderBottomStyle,
                L::BorderLeftStyle,
            ],
            ShorthandId::BorderColor => &[
                L::BorderTopColor,
                L::BorderRightColor,
                L::BorderBottomColor,
                L::BorderLeftColor,
            ],
            ShorthandId::BorderInlineStart => &[
                L::BorderInlineStartWidth,
                L::BorderInlineStartStyle,
                L::BorderInlineStartColor,
            ],
            ShorthandId::BorderInlineEnd => &[
                L::BorderInlineEndWidth,
                L::BorderInlineEndStyle,
                L::BorderInlineEndColor,
            ],
            ShorthandId::BorderBlockStart => &[
                L::BorderBlockStartWidth,
                L::BorderBlockStartStyle,
                L::BorderBlockStartColor,
            ],
            ShorthandId::BorderBlockEnd => &[L::BorderBlockEndWidth, L::BorderBlockEndStyle, L::BorderBlockEndColor],
            ShorthandId::BorderInline => &[
                L::BorderInlineStartWidth,
                L::BorderInlineEndWidth,
                L::BorderInlineStartStyle,
                L::BorderInlineEndStyle,
                L::BorderInlineStartColor,
                L::BorderInlineEndColor,
            ],
            ShorthandId::BorderBlock => &[
                L::BorderBlockStartWidth,
                L::BorderBlockEndWidth,
                L::BorderBlockStartStyle,
                L::BorderBlockEndStyle,
                L::BorderBlockStartColor,
                L::BorderBlockEndColor,
            ],
            ShorthandId::BorderInlineWidth => &[L::BorderInlineStartWidth, L::BorderInlineEndWidth],
            ShorthandId::BorderInlineStyle => &[L::BorderInlineStartStyle, L::BorderInlineEndStyle],
            ShorthandId::BorderInlineColor => &[L::BorderInlineStartColor, L::BorderInlineEndColor],
            ShorthandId::BorderBlockWidth => &[L::BorderBlockStartWidth, L::BorderBlockEndWidth],
            ShorthandId::BorderBlockStyle => &[L::BorderBlockStartStyle, L::BorderBlockEndStyle],
            ShorthandId::BorderBlockColor => &[L::BorderBlockStartColor, L::BorderBlockEndColor],
            ShorthandId::BorderTop => &[L::BorderTopWidth, L::BorderTopStyle, L::BorderTopColor],
            ShorthandId::BorderRight => &[L::BorderRightWidth, L::BorderRightStyle, L::BorderRightColor],
            ShorthandId::BorderBottom => &[L::BorderBottomWidth, L::BorderBottomStyle, L::BorderBottomColor],
            ShorthandId::BorderLeft => &[L::BorderLeftWidth, L::BorderLeftStyle, L::BorderLeftColor],
            ShorthandId::Outline => &[L::OutlineWidth, L::OutlineStyle, L::OutlineColor],
            ShorthandId::Border => &[
                L::BorderTopWidth,
                L::BorderRightWidth,
                L::BorderBottomWidth,
                L::BorderLeftWidth,
                L::BorderTopStyle,
                L::BorderRightStyle,
                L::BorderBottomStyle,
                L::BorderLeftStyle,
                L::BorderTopColor,
                L::BorderRightColor,
                L::BorderBottomColor,
                L::BorderLeftColor,
            ],
            ShorthandId::BorderRadius => &[
                L::BorderTopLeftRadius,
                L::BorderTopRightRadius,
                L::BorderBottomRightRadius,
                L::BorderBottomLeftRadius,
            ],
            ShorthandId::Background => &[
                L::BackgroundColor,
                L::BackgroundImage,
                L::BackgroundPosition,
                L::BackgroundSize,
                L::BackgroundRepeat,
                L::BackgroundAttachment,
                L::BackgroundOrigin,
                L::BackgroundClip,
            ],
            // image is parsed and not kept until markers have it
            ShorthandId::ListStyle => &[L::ListStyleType, L::ListStylePosition, L::ListStyleImage],
        }
    }

    fn parse(self, input: &mut ValueParser<'_>) -> Option<Vec<PropertyDeclaration>> {
        use PropertyDeclaration as D;
        match self {
            Self::All => None, // Only CSS-wide keywords are accepted by `all`.
            ShorthandId::GridTemplate | ShorthandId::Grid => {
                let Template {
                    tracks: [rows, columns],
                    implicit: [r, c],
                    areas,
                    flow,
                } = grid_template(input, self == Self::Grid)?;
                // An axis with no list of its own is at its initial value.
                let mut list = |make: fn(GridTracks<LengthPercentage>) -> D, (tracks, value): TrackList| {
                    let list = make(tracks);
                    if value.is_empty() {
                        return list;
                    }
                    let list = kept(list, &value);
                    if let Some(id) = list.id() {
                        input.note(id, Said::Made(value));
                    }
                    list
                };
                let mut out = vec![
                    list(D::GridTemplateRows, rows),
                    list(D::GridTemplateColumns, columns),
                    D::GridTemplateAreas(areas),
                ];
                if self == Self::Grid {
                    out.extend([
                        list(D::GridAutoRows, r),
                        list(D::GridAutoColumns, c),
                        D::GridAutoFlow(flow),
                    ])
                }
                Some(out)
            }
            Self::GridRow | Self::GridColumn | Self::GridArea => {
                let ids = self.longhands();
                let a = input.part(ids[0], grid_line)?;
                let b = next_line(input, ids[1], &a)?;
                Some(match self {
                    Self::GridRow => vec![D::GridRowStart(a), D::GridRowEnd(b)],
                    Self::GridColumn => vec![D::GridColumnStart(a), D::GridColumnEnd(b)],
                    _ => {
                        let c = next_line(input, ids[2], &a)?;
                        let d = next_line(input, ids[3], &b)?;
                        vec![
                            D::GridRowStart(a),
                            D::GridColumnStart(b),
                            D::GridRowEnd(c),
                            D::GridColumnEnd(d),
                        ]
                    }
                })
            }
            ShorthandId::Overflow => {
                let x = parse_overflow(input)?;
                let y = if input.is_exhausted() {
                    x
                } else {
                    parse_overflow(input)?
                };
                Some(vec![D::OverflowX(x), D::OverflowY(y)])
            }
            ShorthandId::OverscrollBehavior => {
                let x = parse_overscroll_behavior(input)?;
                let y = if input.is_exhausted() {
                    x
                } else {
                    parse_overscroll_behavior(input)?
                };
                Some(vec![D::OverscrollBehaviorX(x), D::OverscrollBehaviorY(y)])
            }
            ShorthandId::PlaceContent => {
                let (align, first) = input.with_values(parse_align_content)?;
                let (justify, second) = if !input.is_exhausted() {
                    input.with_values(parse_justify_content)?
                } else if matches!(align, Alignment::Baseline | Alignment::LastBaseline) {
                    // CSS Align 3 §5.2: a baseline has no meaning across, so it is `start` there.
                    (Alignment::Start, Default::default())
                } else {
                    (align, first)
                };
                Some(vec![
                    kept(D::AlignContent(align), first),
                    kept(D::JustifyContent(justify), second),
                ])
            }
            // CSS Align 3 §6: place-self copies the first alignment
            // when the second is omitted. Each may span multiple tokens.
            ShorthandId::PlaceSelf => {
                let (align, first) = input.with_values(parse_align_self)?;
                let (justify, second) = if input.is_exhausted() {
                    (align, first)
                } else {
                    input.with_values(parse_align_self)?
                };
                Some(vec![
                    kept(D::AlignSelf(align), first),
                    kept(D::JustifySelf(justify), second),
                ])
            }
            ShorthandId::PlaceItems => {
                let (align, first) = input.with_values(parse_align_items)?;
                let (justify, second) = if input.is_exhausted() {
                    (align, first)
                } else {
                    input.with_values(parse_align_items)?
                };
                Some(vec![
                    kept(D::AlignItems(align), first),
                    kept(D::JustifyItems(justify), second),
                ])
            }
            ShorthandId::Gap => {
                let [row, column] = pair(input, gutter)?;
                noted(
                    input,
                    vec![(D::RowGap(row.0), row.1), (D::ColumnGap(column.0), column.1)],
                )
            }
            ShorthandId::ContainIntrinsicSize => {
                let ((width, first), one) = input.with_range(|p| p.with_values(contain_intrinsic_length))?;
                let ((height, second), other) = if input.is_exhausted() {
                    ((width, first), one.clone())
                } else {
                    input.with_range(|p| p.with_values(contain_intrinsic_length))?
                };
                input.note(L::ContainIntrinsicWidth, Said::Here(one));
                input.note(L::ContainIntrinsicHeight, Said::Here(other));
                Some(vec![
                    kept(D::ContainIntrinsicWidth(width), first),
                    kept(D::ContainIntrinsicHeight(height), second),
                ])
            }
            ShorthandId::ListStyle => {
                // <position> || <image> || <type>, a `none` filling image or type
                if input.is_exhausted() {
                    return None;
                }
                let (mut position, mut kind, mut nones) = (None, None, 0);
                let mut image = None;
                while !input.is_exhausted() {
                    if image.is_none()
                        && let Some(img) = input.part(L::ListStyleImage, |p| {
                            let img = parse_css_image(p)?;
                            matches!(
                                img.0,
                                BackgroundImage::Url(_) | BackgroundImage::ImageFn(_) | BackgroundImage::Slot(_)
                            )
                            .then_some(img)
                        })
                    {
                        image = Some(img);
                        continue;
                    }
                    let ident = input.ident()?;
                    match ident.as_str() {
                        "inside" if position.is_none() => position = Some(ListStylePosition::Inside),
                        "outside" if position.is_none() => position = Some(ListStylePosition::Outside),
                        "inside" | "outside" => return None,
                        "none" => nones += 1,
                        _ if kind.is_none() => {
                            let value = [ComponentValue::Token(Token::Ident(ident.clone()))];
                            kind = Some(kept(D::ListStyleType(list_style_keyword(&ident)), &value));
                        }
                        _ => return None,
                    }
                }
                if nones + usize::from(kind.is_some()) + usize::from(image.is_some()) > 2 {
                    return None;
                }
                Some(vec![
                    kind.unwrap_or(D::ListStyleType(if nones > 0 {
                        ListStyleType::None
                    } else {
                        ListStyleType::Disc
                    })),
                    D::ListStylePosition(position.unwrap_or(ListStylePosition::Outside)),
                    D::ListStyleImage(image.unwrap_or((BackgroundImage::None, 1.))),
                ])
            }
            ShorthandId::Columns => {
                let (mut width, mut count) = (None, None);
                let (mut autos, mut height) = (0, None);
                while !input.is_exhausted() {
                    if input
                        .attempt(|p| matches!(p.next_token()?, Token::Delim('/')).then_some(()))
                        .is_some()
                    {
                        height = Some(input.part(L::ColumnHeight, parse_column_width)?);
                        break;
                    } else if input.keyword("auto") {
                        autos += 1;
                    } else if let Some(c) = count.is_none().then(|| input.attempt(parse_column_count)).flatten() {
                        count = Some(c);
                    } else {
                        let part = |input: &mut ValueParser<'_>| input.part(L::ColumnWidth, parse_column_width);
                        width = Some(width.is_none().then(|| part(input)).flatten()?);
                    }
                }
                let parts = autos + usize::from(width.is_some()) + usize::from(count.is_some());
                if !(1..=2).contains(&parts) {
                    return None;
                }
                Some(vec![
                    D::ColumnWidth(width.unwrap_or(LengthPercentageOrAuto::Auto)),
                    D::ColumnCount(count.unwrap_or(None)),
                    D::ColumnHeight(height.unwrap_or(LengthPercentageOrAuto::Auto)),
                ])
            }
            // CSS Text 3 §6.1: only justify-all and match-parent set an
            // explicit last-line alignment. Other values reset it to auto.
            ShorthandId::TextAlign => {
                let (all, last) = if input.keyword("justify-all") {
                    (TextAlign::Justify, Some(TextAlign::Justify))
                } else {
                    let all = parse_text_align(input)?;
                    (all, (all == TextAlign::MatchParent).then_some(all))
                };
                Some(vec![D::TextAlign(all), D::TextAlignLast(last)])
            }
            ShorthandId::WhiteSpace => {
                use WhiteSpace::*;
                let (collapse, wrap) = if let Some(pair) = input.attempt(|p| {
                    keyword_of(
                        p,
                        &[
                            ("normal", (Collapse, true)),
                            ("pre", (Preserve, false)),
                            ("pre-wrap", (Preserve, true)),
                            ("pre-line", (PreserveBreaks, true)),
                        ],
                    )
                }) {
                    pair
                } else if let Some(mode) = input.attempt(parse_wrap_mode) {
                    (input.attempt(parse_collapse).unwrap_or(Collapse), mode)
                } else {
                    (parse_collapse(input)?, input.attempt(parse_wrap_mode).unwrap_or(true))
                };
                Some(vec![
                    D::WhiteSpaceCollapse(collapse),
                    D::TextWrapMode(wrap),
                    D::WhiteSpaceTrim(WhiteSpaceTrim::default()),
                ])
            }
            // css-text-4 §6.1: <'text-wrap-mode'> || <'text-wrap-style'>
            ShorthandId::TextWrap => {
                let (mut mode, mut style) = (None, None);
                loop {
                    if mode.is_none()
                        && let Some(m) = input.attempt(parse_wrap_mode)
                    {
                        mode = Some(m);
                    } else if style.is_none()
                        && let Some(s) = input.with_values(parse_wrap_style)
                    {
                        style = Some(s);
                    } else {
                        break;
                    }
                }
                if mode.is_none() && style.is_none() {
                    return None;
                }
                Some(vec![
                    D::TextWrapMode(mode.unwrap_or(true)),
                    style.map_or(D::TextWrapStyle(false), |(style, value)| {
                        kept(D::TextWrapStyle(style), value)
                    }),
                ])
            }
            // css-overflow-4 §4.1: both set the same longhands, so the later one wins
            ShorthandId::LineClamp | ShorthandId::WebkitLineClamp => {
                let ellipsis = || Some(Arc::from("\u{2026}"));
                let (lines, clamp, marker) = if input.keyword("none") {
                    (MaxLines::default(), ClampContinue::Auto, None)
                } else if self == ShorthandId::WebkitLineClamp {
                    let count = Some(input.attempt(parse_line_clamp)??);
                    (MaxLines { count, auto: false }, ClampContinue::WebkitLegacy, ellipsis())
                } else {
                    // css-overflow-4 §4.1: [<integer> || auto || <'block-ellipsis'>]
                    // -webkit-legacy?, where a marker alone clamps by height like `auto`
                    let (mut count, mut auto, mut marker) = (None, false, None);
                    loop {
                        if !auto && input.keyword("auto") {
                            auto = true;
                        } else if count.is_none()
                            && let Some(n) = input.attempt(parse_line_clamp)
                        {
                            count = Some(n?);
                        } else if marker.is_none()
                            && let Some(m) = input.attempt(parse_block_ellipsis)
                        {
                            marker = Some(m);
                        } else {
                            break;
                        }
                    }
                    if count.is_none() && !auto && marker.is_none() {
                        return None;
                    }
                    let clamp = if input.keyword("-webkit-legacy") {
                        ClampContinue::WebkitLegacy
                    } else {
                        ClampContinue::Collapse
                    };
                    let auto = auto || count.is_none();
                    (MaxLines { count, auto }, clamp, marker.unwrap_or_else(ellipsis))
                };
                Some(vec![D::MaxLines(lines), D::Continue(clamp), D::BlockEllipsis(marker)])
            }
            ShorthandId::FlexFlow => {
                let mut d = input.attempt(parse_flex_direction);
                let w = input.attempt(parse_flex_wrap);
                if d.is_none() {
                    d = input.attempt(parse_flex_direction);
                }
                if d.is_none() && w.is_none() {
                    return None;
                }
                Some(vec![
                    D::FlexDirection(d.unwrap_or(FlexDirection::Row)),
                    D::FlexWrap(w.unwrap_or(FlexWrap::Nowrap)),
                ])
            }
            ShorthandId::TextEmphasis => {
                let color = input.part(L::TextEmphasisColor, parse_color);
                let style = input.part(L::TextEmphasisStyle, |p| p.with_values(parse_emphasis_style));
                if color.is_none() && style.is_none() {
                    return None;
                }
                Some(vec![
                    style.map_or(D::TextEmphasisStyle(EmphasisStyle::None), |(style, value)| {
                        kept(D::TextEmphasisStyle(style), value)
                    }),
                    D::TextEmphasisColor(
                        color
                            .or_else(|| input.part(L::TextEmphasisColor, parse_color))
                            .unwrap_or(Color::CurrentColor),
                    ),
                ])
            }
            ShorthandId::TextDecoration => {
                let (mut line, mut style, mut color, mut thickness) = (None, None, None, None);
                if input.is_exhausted() {
                    return None;
                }
                while !input.is_exhausted() {
                    if line.is_none()
                        && let Some(v) = input.attempt(parse_decoration_line)
                    {
                        line = Some(v)
                    } else if style.is_none()
                        && let Some(v) = input.attempt(parse_decoration_style)
                    {
                        style = Some(v)
                    } else if thickness.is_none()
                        && let Some(v) = input.part(L::TextDecorationThickness, parse_thickness)
                    {
                        thickness = Some(v)
                    } else if color.is_none() {
                        color = Some(input.part(L::TextDecorationColor, parse_color)?)
                    } else {
                        return None;
                    }
                }
                Some(vec![
                    D::TextDecorationLine(line.unwrap_or_default()),
                    D::TextDecorationStyle(style.unwrap_or(DecorationStyle::Solid)),
                    D::TextDecorationColor(color.unwrap_or(Color::CurrentColor)),
                    D::TextDecorationThickness(thickness.unwrap_or(DecorationThickness::Auto)),
                ])
            }
            ShorthandId::Flex => {
                let (grow, shrink, size) = if input.keyword("none") {
                    (0., 0., D::FlexBasis(LengthPercentageOrAuto::Auto))
                } else {
                    let mut grow = input.part(L::FlexGrow, factor);
                    let mut shrink = grow.and_then(|_| input.part(L::FlexShrink, factor));
                    let size = input.part(L::FlexBasis, |p| p.with_values(basis));
                    if grow.is_none() {
                        size?;
                        grow = input.part(L::FlexGrow, factor);
                        shrink = grow.and_then(|_| input.part(L::FlexShrink, factor));
                    }
                    (
                        grow.unwrap_or(1.),
                        shrink.unwrap_or(1.),
                        size.map_or(
                            D::FlexBasis(LengthPercentageOrAuto::LengthPercentage(LengthPercentage::Percentage(
                                0.,
                            ))),
                            |(size, value)| kept(D::FlexBasis(size), value),
                        ),
                    )
                };
                Some(vec![D::FlexGrow(grow), D::FlexShrink(shrink), size])
            }
            ShorthandId::Font => parse_font(input),
            ShorthandId::FontVariant => variant_shorthand(input),
            ShorthandId::FontSynthesis => synthesis_shorthand(input),
            ShorthandId::MarginInline | ShorthandId::MarginBlock => {
                let [(start, first), (end, second)] = pair(input, parse_length_percentage_or_auto)?;
                let [start, end] = if self == ShorthandId::MarginBlock {
                    [D::MarginBlockStart(start), D::MarginBlockEnd(end)]
                } else {
                    [D::MarginInlineStart(start), D::MarginInlineEnd(end)]
                };
                noted(input, vec![(start, first), (end, second)])
            }
            ShorthandId::Inset => four(
                input,
                parse_length_percentage_or_auto,
                [D::Top, D::Right, D::Bottom, D::Left],
            ),
            ShorthandId::Margin => four(
                input,
                parse_length_percentage_or_auto,
                [D::MarginTop, D::MarginRight, D::MarginBottom, D::MarginLeft],
            ),
            ShorthandId::Padding => four(
                input,
                parse_padding,
                [D::PaddingTop, D::PaddingRight, D::PaddingBottom, D::PaddingLeft],
            ),
            ShorthandId::BorderWidth => four(
                input,
                parse_border_width,
                [
                    D::BorderTopWidth,
                    D::BorderRightWidth,
                    D::BorderBottomWidth,
                    D::BorderLeftWidth,
                ],
            ),
            ShorthandId::BorderStyle => four(
                input,
                parse_border_style,
                [
                    D::BorderTopStyle,
                    D::BorderRightStyle,
                    D::BorderBottomStyle,
                    D::BorderLeftStyle,
                ],
            ),
            ShorthandId::BorderColor => four(
                input,
                parse_color,
                [
                    D::BorderTopColor,
                    D::BorderRightColor,
                    D::BorderBottomColor,
                    D::BorderLeftColor,
                ],
            ),
            ShorthandId::BorderInlineStart => border_sides(input, 4..5),
            ShorthandId::BorderInlineEnd => border_sides(input, 5..6),
            ShorthandId::BorderBlockStart => border_sides(input, 6..7),
            ShorthandId::BorderBlockEnd => border_sides(input, 7..8),
            ShorthandId::BorderInline => border_sides(input, 4..6),
            ShorthandId::BorderBlock => border_sides(input, 6..8),
            ShorthandId::BorderInlineWidth => logical_pair(
                input,
                parse_border_width,
                D::BorderInlineStartWidth,
                D::BorderInlineEndWidth,
            ),
            ShorthandId::BorderInlineStyle => logical_pair(
                input,
                parse_border_style,
                D::BorderInlineStartStyle,
                D::BorderInlineEndStyle,
            ),
            ShorthandId::BorderInlineColor => {
                logical_pair(input, parse_color, D::BorderInlineStartColor, D::BorderInlineEndColor)
            }
            ShorthandId::BorderBlockWidth => logical_pair(
                input,
                parse_border_width,
                D::BorderBlockStartWidth,
                D::BorderBlockEndWidth,
            ),
            ShorthandId::BorderBlockStyle => logical_pair(
                input,
                parse_border_style,
                D::BorderBlockStartStyle,
                D::BorderBlockEndStyle,
            ),
            ShorthandId::BorderBlockColor => {
                logical_pair(input, parse_color, D::BorderBlockStartColor, D::BorderBlockEndColor)
            }
            ShorthandId::BorderTop => border_sides(input, 0..1),
            ShorthandId::BorderRight => border_sides(input, 1..2),
            ShorthandId::BorderBottom => border_sides(input, 2..3),
            ShorthandId::BorderLeft => border_sides(input, 3..4),
            ShorthandId::Outline => parse_outline(input),
            ShorthandId::ColumnRule => parse_rule(input, true, false),
            ShorthandId::RowRule => parse_rule(input, false, true),
            ShorthandId::Rule => parse_rule(input, true, true),
            ShorthandId::Border => border_sides(input, 0..4),
            ShorthandId::BorderRadius => {
                let mut horizontal = Vec::new();
                while let Some(lp) = input.with_values(ValueParser::non_negative_length_percentage) {
                    horizontal.push(lp);
                }
                let mut vertical = Vec::new();
                if input
                    .attempt(|p| matches!(p.next_token()?, Token::Delim('/')).then_some(()))
                    .is_some()
                {
                    while let Some(lp) = input.with_values(ValueParser::non_negative_length_percentage) {
                        vertical.push(lp);
                    }
                    if vertical.is_empty() {
                        return None;
                    }
                }
                let h = expand_four(&horizontal)?;
                let v = if vertical.is_empty() {
                    h
                } else {
                    expand_four(&vertical)?
                };
                let corners = [
                    D::BorderTopLeftRadius,
                    D::BorderTopRightRadius,
                    D::BorderBottomRightRadius,
                    D::BorderBottomLeftRadius,
                ];
                let corners = corners.iter().zip(h).zip(v);
                let corners = corners.map(|((make, (h, first)), (v, second))| {
                    let space = [ComponentValue::Token(Token::Whitespace)];
                    (make(CornerRadius(h, v)), Said::Made([first, &space, second].concat()))
                });
                noted(input, corners.collect())
            }
            ShorthandId::Background => parse_background(input),
            ShorthandId::Animation => parse_animation(input),
            ShorthandId::Transition => parse_transition(input),
        }
    }
}

/// Choose one URL at the engine's 1 CSS px per device pixel. Resolve only
/// that candidate, so a broken or disallowed alternative cannot start a load.
pub(crate) fn image_set(args: &[ComponentValue]) -> Option<(&str, f32)> {
    select_image_set(args, |v| match v {
        ComponentValue::Token(Token::String(s) | Token::Url(s)) => Some(s.as_str()),
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
            Some(string_argument(args)?.as_str())
        }
        _ => None,
    })
}

fn select_image_set<'a, T>(
    args: &'a [ComponentValue],
    parse: impl Fn(&'a ComponentValue) -> Option<T>,
) -> Option<(T, f32)> {
    let mut best = None;
    for candidate in args.split(|v| matches!(v, ComponentValue::Token(Token::Comma))) {
        let mut p = ValueParser::new(candidate);
        let url = parse(p.next_value()?)?;
        let mut resolution = None;
        let mut supported = None;
        while let Some(v) = p.next_value() {
            match v {
                ComponentValue::Token(Token::Dimension { value, unit, .. }) if resolution.is_none() => {
                    let scale = match unit.to_ascii_lowercase().as_str() {
                        "x" | "dppx" => 1.,
                        "dpi" => 1. / 96.,
                        "dpcm" => 2.54 / 96.,
                        _ => return None,
                    };
                    let density = (*value * scale) as f32;
                    if density < 0. || !density.is_finite() {
                        return None;
                    }
                    resolution = Some(density);
                }
                ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("type") && supported.is_none() => {
                    supported = Some(matches!(
                        string_argument(args)?.to_ascii_lowercase().as_str(),
                        "image/png" | "image/gif" | "image/jpeg" | "image/svg+xml"
                    ));
                }
                _ => return None,
            }
        }
        let d = resolution.unwrap_or(1.);
        // At 1 CSS pixel per device pixel prefer the lowest density >= 1,
        // otherwise the largest available density.
        if d > 0.
            && supported != Some(false)
            && best
                .as_ref()
                .is_none_or(|(_, old): &(T, f32)| if *old < 1. { d > *old } else { d >= 1. && d < *old })
        {
            best = Some((url, d));
        }
    }
    best
}

fn string_argument(args: &[ComponentValue]) -> Option<&String> {
    let mut p = ValueParser::new(args);
    let Token::String(s) = p.next_token()? else { return None };
    p.is_exhausted().then_some(s)
}

fn parse_clip(p: &mut ValueParser<'_>) -> Option<BackgroundClip> {
    if p.keyword("text") {
        Some(BackgroundClip::Text)
    } else if p.keyword("border-area") {
        Some(BackgroundClip::BorderArea)
    } else {
        parse_visual_box(p).map(BackgroundClip::Box)
    }
}

fn comma(p: &mut ValueParser<'_>) -> bool {
    p.attempt(|p| matches!(p.next_token()?, Token::Comma).then_some(()))
        .is_some()
}

// Bound both declaration expansion and per-box paint work.
const MAX_BACKGROUND_LAYERS: usize = 128;
fn parse_layers<T>(p: &mut ValueParser<'_>, parse: impl Fn(&mut ValueParser<'_>) -> Option<T>) -> Option<Layers<T>> {
    let mut values = vec![parse(p)?];
    while comma(p) {
        if values.len() >= MAX_BACKGROUND_LAYERS {
            return None;
        }
        values.push(parse(p)?);
    }
    Some(Layers(values.into()))
}
fn parse_position_list(p: &mut ValueParser<'_>) -> Option<Layers<[LengthPercentage; 2]>> {
    parse_layers(p, parse_layer_position)
}
fn compute_position_list(v: &Layers<[LengthPercentage; 2]>, cx: &ComputeContext<'_>) -> Layers<[ComputedLength; 2]> {
    Layers(v.0.iter().map(|x| compute_background_position(x, cx)).collect())
}
fn parse_size_list(p: &mut ValueParser<'_>) -> Option<Layers<BackgroundSize<LengthPercentageOrAuto>>> {
    parse_layers(p, parse_background_size)
}
fn compute_size_list(
    v: &Layers<BackgroundSize<LengthPercentageOrAuto>>,
    cx: &ComputeContext<'_>,
) -> Layers<BackgroundSize<ComputedLengthOrAuto>> {
    Layers(v.0.iter().map(|x| compute_background_size(x, cx)).collect())
}
fn parse_origin_list(p: &mut ValueParser<'_>) -> Option<Layers<VisualBox>> {
    parse_layers(p, parse_visual_box)
}
fn parse_clip_list(p: &mut ValueParser<'_>) -> Option<Layers<BackgroundClip>> {
    parse_layers(p, parse_clip)
}
fn parse_blend_mode_list(p: &mut ValueParser<'_>) -> Option<Layers<MixBlendMode>> {
    parse_layers(p, parse_mix_blend_mode)
}
fn parse_attachment_list(p: &mut ValueParser<'_>) -> Option<Layers<BackgroundAttachment>> {
    parse_layers(p, parse_background_attachment)
}
fn parse_repeat_list(p: &mut ValueParser<'_>) -> Option<Layers<BackgroundRepeat>> {
    parse_layers(p, parse_background_repeat)
}

fn image_declarations(images: Layers<(BackgroundImage, f32)>) -> Vec<PropertyDeclaration> {
    let slots: Arc<[LayerSlot]> = if images.0.len() == 1 {
        Arc::from([])
    } else {
        images
            .0
            .iter()
            .map(|(image, density)| LayerSlot {
                density: *density,
                source: match image {
                    BackgroundImage::Gradient(_) | BackgroundImage::ContextGradient(_) => OnceLock::from(image.clone()),
                    _ => OnceLock::new(),
                },
            })
            .collect()
    };
    images
        .0
        .iter()
        .enumerate()
        .map(|(index, (image, density))| {
            PropertyDeclaration::BackgroundImage((
                image.clone(),
                ImageSequence {
                    density: *density,
                    index,
                    slots: slots.clone(),
                },
            ))
        })
        .collect()
}
fn parse_mask_image(p: &mut ValueParser<'_>) -> Option<SpecifiedImage> {
    let layer = parse_background_layers(p)?;
    matches!(
        layer.0,
        BackgroundImage::None | BackgroundImage::Gradient(_) | BackgroundImage::ContextGradient(_)
    )
    .then_some(layer)
}

fn parse_background_layers(p: &mut ValueParser<'_>) -> Option<SpecifiedImage> {
    let (image, density) = parse_background_source(p)?;
    Some((
        image,
        ImageSequence {
            density,
            index: 0,
            slots: Arc::from([]),
        },
    ))
}
fn compute_background_layers((image, seq): &SpecifiedImage, cx: &ComputeContext<'_>) -> BackgroundLayers {
    let compute = |image: &BackgroundImage, density| match image {
        BackgroundImage::Gradient(g) => Some(BackgroundSource::Gradient(Arc::new(
            g.compute_in(&cx.lengths, cx.color_scheme),
        ))),
        BackgroundImage::ContextGradient(v) => Some(BackgroundSource::ContextGradient(v.clone())),
        BackgroundImage::ImageFn(image) => compute_image_function(image, density, cx),
        _ => compute_background_image(image, cx).map(|id| BackgroundSource::Image(id, density)),
    };
    if seq.slots.is_empty() {
        return Layers::one(compute(image, seq.density));
    }
    Layers(seq.slots.iter().map(|s| compute(s.source.get()?, s.density)).collect())
}

fn compute_transform_functions(functions: &SpecifiedTransform, cx: &ComputeContext<'_>) -> Vec<TransformFunction> {
    compute_transform(functions, &cx.lengths)
}
fn compute_origin(origin: &SpecifiedOrigin, cx: &ComputeContext<'_>) -> TransformOrigin {
    compute_transform_origin(origin, &cx.lengths)
}

fn parse_x(p: &mut ValueParser<'_>) -> Option<LengthPercentage> {
    parse_axis(p, "left", "right")
}
fn parse_y(p: &mut ValueParser<'_>) -> Option<LengthPercentage> {
    parse_axis(p, "top", "bottom")
}
fn parse_axis(p: &mut ValueParser<'_>, start: &str, end: &str) -> Option<LengthPercentage> {
    use LengthPercentage::*;
    if p.keyword("center") {
        return Some(Percentage(0.5));
    }
    if p.keyword(start) {
        return Some(p.length_percentage().unwrap_or(Percentage(0.)));
    }
    if !p.keyword(end) {
        return p.length_percentage();
    }
    Some(match p.length_percentage().unwrap_or(Percentage(0.)) {
        Percentage(v) => Percentage(1. - v),
        Length(mut l) => {
            l.value *= -1.;
            Calc {
                length: l,
                percent: 1.,
                non_negative: false,
            }
        }
        Calc {
            mut length, percent, ..
        } => {
            length.value *= -1.;
            Calc {
                length,
                percent: 1. - percent,
                non_negative: false,
            }
        }
        LengthPair(..) | LengthPercentage::Sum(..) => return None,
    })
}

fn parse_container_type(p: &mut ValueParser<'_>) -> Option<u8> {
    match p.ident()?.as_str() {
        "normal" => Some(0),
        "inline-size" => Some(1),
        "size" => Some(2),
        _ => None,
    }
}

fn gradient_source(input: &mut ValueParser<'_>) -> Option<BackgroundImage> {
    use crate::values::{parse_gradient, resolve_gradient_tokens};
    let v = input.next_value()?;
    let ComponentValue::Function { name, args } = v else {
        return None;
    };
    let name = name.to_ascii_lowercase();
    if name.ends_with("-gradient") {
        let mut value = v.clone();
        let dynamic = resolve_gradient_tokens(&mut value, None);
        let g = parse_gradient(&mut ValueParser::new(&[value]))?;
        if dynamic {
            return Some(BackgroundImage::ContextGradient(Arc::new(v.clone())));
        }
        return Some(BackgroundImage::Gradient(Arc::new(g)));
    }
    if name == "image-set" {
        let (value, _) = select_image_set(args, |v| parse_gradient(&mut ValueParser::new(std::slice::from_ref(v))))?;
        return Some(BackgroundImage::Gradient(Arc::new(value)));
    }
    if name == "cross-fade" {
        // Identical images with explicit weights reduce to one image with
        // scaled alpha, including the transparent remainder below 100%.
        let mut total = 0.;
        let mut gradient = None;
        for item in args.split(|v| matches!(v, ComponentValue::Token(Token::Comma))) {
            let mut p = ValueParser::new(item);
            let weight = |p: &mut ValueParser<'_>| {
                p.attempt(|q| match q.next_token()? {
                    Token::Percentage(n) if (0. ..=100.).contains(n) => Some(*n / 100.),
                    _ => None,
                })
            };
            let before = weight(&mut p);
            let g = parse_gradient(&mut p)?;
            total += before.or_else(|| weight(&mut p))?;
            if !p.is_exhausted() || gradient.as_ref().is_some_and(|prev| prev != &g) {
                return None;
            }
            gradient = Some(g);
        }
        let mut g = gradient?;
        for (c, _) in &mut g.stops {
            match c {
                Some(Color::Rgba(r)) => r.a = (r.a as f64 * total.min(1.)).round() as u8,
                Some(Color::CurrentColor | Color::CurrentMix(_) | Color::LightDark(_)) => return None,
                None => {}
            }
        }
        return Some(BackgroundImage::Gradient(Arc::new(g)));
    }
    None
}

fn parse_background_source(input: &mut ValueParser<'_>) -> Option<(BackgroundImage, f32)> {
    if let Some(g) = input.attempt(gradient_source) {
        return Some((g, 1.));
    }
    parse_css_image(input)
}

fn parse_css_image(input: &mut ValueParser<'_>) -> Option<(BackgroundImage, f32)> {
    if let Some(image) = input.attempt(parse_image_function_value) {
        return Some((image, 1.));
    }
    if let Some(pair) = input.attempt(|p| {
        let ComponentValue::Function { name, args } = p.next_value()? else {
            return None;
        };
        if !name.eq_ignore_ascii_case("image-set") {
            return None;
        }
        let (url, d) = image_set(args)?;
        (url.len() <= crate::stylesheet::MAX_URL_BYTES).then(|| (BackgroundImage::Url(url.to_owned()), d))
    }) {
        return Some(pair);
    }
    Some((parse_background_image(input)?, 1.))
}

fn compute_css_image(image: &(BackgroundImage, f32), cx: &ComputeContext<'_>) -> Option<(Arc<[usize]>, f32)> {
    match &image.0 {
        BackgroundImage::ImageFn(function) => {
            let slots: Arc<[usize]> = function.slots.iter().filter_map(|slot| slot.get().copied()).collect();
            (!slots.is_empty()).then_some((slots, image.1))
        }
        _ => Some((Arc::from([compute_background_image(&image.0, cx)?]), image.1)),
    }
}

fn parse_image_function_value(input: &mut ValueParser<'_>) -> Option<BackgroundImage> {
    let ComponentValue::Function { name, args } = input.next_value()? else {
        return None;
    };
    if !name.eq_ignore_ascii_case("image") {
        return None;
    }
    parse_image_function(args)
}

fn parse_image_src(input: &mut ValueParser<'_>) -> Option<String> {
    let url = match input.next_value()? {
        ComponentValue::Token(Token::String(url) | Token::Url(url)) => url.clone(),
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
            let mut inner = ValueParser::new(args);
            let Token::String(url) = inner.next_token()? else {
                return None;
            };
            if !inner.is_exhausted() {
                return None;
            }
            url.clone()
        }
        _ => return None,
    };
    (url.len() <= crate::stylesheet::MAX_URL_BYTES).then_some(url)
}

/// `image()`: optional `ltr`/`rtl`, then sources, then at most one colour.
fn parse_image_function(args: &[ComponentValue]) -> Option<BackgroundImage> {
    let mut input = ValueParser::new(args);
    let tag = if input.keyword("ltr") {
        Some(Direction::Ltr)
    } else if input.keyword("rtl") {
        Some(Direction::Rtl)
    } else {
        None
    };
    let mut urls = Vec::new();
    let mut color = None;
    while !input.is_exhausted() {
        if color.is_some() {
            return None;
        }
        if let Some(url) = input.attempt(parse_image_src) {
            urls.push(url);
        } else {
            color = Some(input.attempt(|p| p.color())?);
        }
        if input.is_exhausted() {
            break;
        }
        if !comma(&mut input) {
            return None;
        }
        if input.is_exhausted() {
            return None;
        }
    }
    if urls.is_empty() {
        return color_as_gradient(after_image_tag(args));
    }
    if urls.len() == 1 && color.is_none() && tag.is_none() {
        return Some(BackgroundImage::Url(urls.pop()?));
    }
    Some(BackgroundImage::ImageFn(ImageFunction {
        urls: urls.into(),
        slots: Arc::from([]),
        color,
        tag,
    }))
}

fn after_image_tag(args: &[ComponentValue]) -> &[ComponentValue] {
    let mut i = 0;
    while args.get(i).is_some_and(ComponentValue::is_whitespace) {
        i += 1;
    }
    if let Some(ComponentValue::Token(Token::Ident(name))) = args.get(i)
        && (name.eq_ignore_ascii_case("ltr") || name.eq_ignore_ascii_case("rtl"))
    {
        i += 1;
        while args.get(i).is_some_and(ComponentValue::is_whitespace) {
            i += 1;
        }
    }
    &args[i..]
}

fn color_as_gradient(args: &[ComponentValue]) -> Option<BackgroundImage> {
    let value = ComponentValue::Function {
        name: "linear-gradient".into(),
        args: args.to_vec(),
    };
    crate::values::parse_gradient(&mut ValueParser::new(std::slice::from_ref(&value)))
        .map(|g| BackgroundImage::Gradient(Arc::new(g)))
}

fn solid_image_gradient(color: Color) -> crate::values::Gradient<LengthPercentage> {
    use crate::values::{Gradient, GradientKind, Hue, Space};
    Gradient {
        kind: GradientKind::Linear(0.5),
        center: [LengthPercentage::Percentage(0.5); 2],
        radii: None,
        repeating: false,
        space: Space::Srgb,
        hue: Hue::Shorter,
        stops: vec![(Some(color), None)],
        written: Arc::new(ComponentValue::Function {
            name: "linear-gradient".into(),
            args: Vec::new(),
        }),
    }
}

fn compute_image_function(image: &ImageFunction, density: f32, cx: &ComputeContext<'_>) -> Option<BackgroundSource> {
    let slots: Arc<[usize]> = image.slots.iter().filter_map(|slot| slot.get().copied()).collect();
    let color = image.color.map(|color| {
        Arc::new(solid_image_gradient(color.for_scheme(cx.color_scheme)).compute_in(&cx.lengths, cx.color_scheme))
    });
    if slots.is_empty() {
        return color.map(BackgroundSource::Gradient);
    }
    if color.is_none() && slots.len() == 1 {
        return Some(BackgroundSource::Image(slots[0], density));
    }
    Some(BackgroundSource::Fallbacks { slots, density, color })
}

fn parse_background_image(input: &mut ValueParser<'_>) -> Option<BackgroundImage> {
    if input.keyword("none") {
        return Some(BackgroundImage::None);
    }
    let url = match input.next_value()? {
        ComponentValue::Token(Token::Url(url)) => url,
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("url") => {
            let mut args = ValueParser::new(args);
            let Token::String(url) = args.next_token()? else {
                return None;
            };
            if !args.is_exhausted() {
                return None;
            }
            url
        }
        _ => return None,
    };
    (url.len() <= crate::stylesheet::MAX_URL_BYTES).then(|| BackgroundImage::Url(url.clone()))
}

fn compute_background_image(image: &BackgroundImage, _: &ComputeContext<'_>) -> Option<usize> {
    match image {
        BackgroundImage::Slot(slot) => slot.get().copied(),
        // A style attribute or a var() substitution cannot initiate a load.
        BackgroundImage::None
        | BackgroundImage::Url(_)
        | BackgroundImage::ImageFn(_)
        | BackgroundImage::Gradient(_)
        | BackgroundImage::ContextGradient(_) => None,
    }
}

impl Keyword for BackgroundAttachment {
    const WORDS: &'static [(&'static str, BackgroundAttachment)] = &[
        ("scroll", BackgroundAttachment::Scroll),
        ("fixed", BackgroundAttachment::Fixed),
        ("local", BackgroundAttachment::Local),
    ];
}
fn parse_background_attachment(input: &mut ValueParser<'_>) -> Option<BackgroundAttachment> {
    keyword_of(input, BackgroundAttachment::WORDS)
}

fn parse_background_repeat(input: &mut ValueParser<'_>) -> Option<BackgroundRepeat> {
    use RepeatMode::*;
    if input.keyword("repeat-x") {
        return Some(BackgroundRepeat { x: Repeat, y: NoRepeat });
    }
    if input.keyword("repeat-y") {
        return Some(BackgroundRepeat { x: NoRepeat, y: Repeat });
    }
    let axis = |p: &mut ValueParser<'_>| {
        p.attempt(|p| {
            keyword_of(
                p,
                &[
                    ("repeat", Repeat),
                    ("no-repeat", NoRepeat),
                    ("round", Round),
                    ("space", Space),
                ],
            )
        })
    };
    let x = axis(input)?;
    Some(BackgroundRepeat {
        x,
        y: axis(input).unwrap_or(x),
    })
}

/// The one- and two-component forms of background-position. Each percentage
/// resolves against the area left over after subtracting the image size.
fn parse_background_position(input: &mut ValueParser<'_>) -> Option<[LengthPercentage; 2]> {
    use LengthPercentage::Percentage;
    let center = Percentage(0.5);
    let horizontal = |p: &mut ValueParser<'_>| {
        if p.keyword("left") {
            Some(Percentage(0.))
        } else {
            p.keyword("right").then_some(Percentage(1.))
        }
    };
    let vertical = |p: &mut ValueParser<'_>| {
        if p.keyword("top") {
            Some(Percentage(0.))
        } else {
            p.keyword("bottom").then_some(Percentage(1.))
        }
    };
    if let Some(y) = vertical(input) {
        let x = horizontal(input).or_else(|| input.keyword("center").then_some(center));
        return Some([x.unwrap_or(center), y]);
    }
    let x = if input.keyword("center") {
        if let Some(x) = horizontal(input) {
            return Some([x, center]);
        }
        center
    } else {
        horizontal(input).or_else(|| input.length_percentage())?
    };
    let y = vertical(input)
        .or_else(|| input.length_percentage())
        .or_else(|| input.keyword("center").then_some(center));
    Some([x, y.unwrap_or(center)])
}

fn compute_background_position(position: &[LengthPercentage; 2], cx: &ComputeContext<'_>) -> [ComputedLength; 2] {
    position.map(|v| v.compute(&cx.lengths))
}

impl Keyword for ObjectFit {
    const WORDS: &'static [(&'static str, ObjectFit)] = &[
        ("fill", ObjectFit::Fill),
        ("contain", ObjectFit::Contain),
        ("cover", ObjectFit::Cover),
        ("none", ObjectFit::None),
        ("scale-down", ObjectFit::ScaleDown),
    ];
}
fn parse_object_fit(input: &mut ValueParser<'_>) -> Option<ObjectFit> {
    keyword_of(input, ObjectFit::WORDS)
}

pub(crate) fn parse_object_position(input: &mut ValueParser<'_>) -> Option<[LengthPercentage; 2]> {
    parse_position_offsets(input, false)
}

/// `none | <basic-shape-rect>` (css-images-5, css-shapes-1): `clip-path`'s three functions,
/// whose `round <'border-radius'>` is consumed and dropped here, because radii do not change
/// the rectangular view box.
fn parse_object_view_box(input: &mut ValueParser<'_>) -> Option<Box<ObjectViewBox<LengthPercentage>>> {
    if input.keyword("none") {
        return input.is_exhausted().then_some(Box::new(ObjectViewBox::None));
    }
    let ComponentValue::Function { name, args } = input.next_value()? else {
        return None;
    };
    let mut p = ValueParser::new(args);
    let shape = match name.to_ascii_lowercase().as_str() {
        "inset" => ObjectViewBox::Inset(parse_inset_args(&mut p)?),
        "rect" => ObjectViewBox::Rect(parse_rect_args(&mut p)?),
        "xywh" => ObjectViewBox::Xywh(parse_xywh_args(&mut p)?),
        _ => return None,
    };
    input.is_exhausted().then_some(Box::new(shape))
}

fn parse_inset_args(input: &mut ValueParser<'_>) -> Option<[LengthPercentage; 4]> {
    let mut edges = Vec::new();
    while edges.len() < 4 {
        let Some(value) = input.attempt(ValueParser::length_percentage) else {
            break;
        };
        edges.push(value);
    }
    let edges = match edges.as_slice() {
        [a] => [*a, *a, *a, *a],
        [a, b] => [*a, *b, *a, *b],
        [a, b, c] => [*a, *b, *c, *b],
        [a, b, c, d] => [*a, *b, *c, *d],
        _ => return None,
    };
    parse_shape_round(input)?;
    Some(edges)
}

fn parse_rect_args(input: &mut ValueParser<'_>) -> Option<[Option<LengthPercentage>; 4]> {
    let edges = parse_rect_edges(input)?;
    parse_shape_round(input)?;
    Some(edges)
}

fn parse_rect_edges(input: &mut ValueParser<'_>) -> Option<[Option<LengthPercentage>; 4]> {
    let mut edges = [None; 4];
    for edge in &mut edges {
        *edge = if input.keyword("auto") {
            None
        } else {
            Some(input.length_percentage()?)
        };
    }
    Some(edges)
}

fn parse_xywh_args(input: &mut ValueParser<'_>) -> Option<[LengthPercentage; 4]> {
    let place = parse_xywh_place(input)?;
    parse_shape_round(input)?;
    Some(place)
}

fn parse_xywh_place(input: &mut ValueParser<'_>) -> Option<[LengthPercentage; 4]> {
    let x = input.length_percentage()?;
    let y = input.length_percentage()?;
    let w = input.non_negative_length_percentage()?;
    let h = input.non_negative_length_percentage()?;
    Some([x, y, w, h])
}

fn parse_shape_round(input: &mut ValueParser<'_>) -> Option<()> {
    if input.is_exhausted() {
        return Some(());
    }
    if !input.keyword("round") {
        return None;
    }
    let mut n = 0;
    while n < 4 && input.attempt(ValueParser::non_negative_length_percentage).is_some() {
        n += 1;
    }
    if n == 0 {
        return None;
    }
    if input
        .attempt(|p| match p.next_token()? {
            Token::Delim('/') => Some(()),
            _ => None,
        })
        .is_some()
    {
        let mut m = 0;
        while m < 4 && input.attempt(ValueParser::non_negative_length_percentage).is_some() {
            m += 1;
        }
        if m == 0 {
            return None;
        }
    }
    input.is_exhausted().then_some(())
}

#[allow(clippy::borrowed_box)]
fn compute_object_view_box(value: &Box<ObjectViewBox<LengthPercentage>>, cx: &ComputeContext<'_>) -> ObjectViewBox {
    let length = |v: &LengthPercentage| v.compute(&cx.lengths);
    match **value {
        ObjectViewBox::None => ObjectViewBox::None,
        ObjectViewBox::Inset(edges) => ObjectViewBox::Inset(edges.map(|v| length(&v))),
        ObjectViewBox::Rect(edges) => ObjectViewBox::Rect(edges.map(|v| v.as_ref().map(length))),
        ObjectViewBox::Xywh(edges) => ObjectViewBox::Xywh(edges.map(|v| length(&v))),
    }
}
fn parse_layer_position(input: &mut ValueParser<'_>) -> Option<[LengthPercentage; 2]> {
    parse_position_offsets(input, true)
}
/// Background-position additionally admits three components. Fall back
/// atomically so a shorthand still sees the following repeat or color.
fn parse_position_offsets(input: &mut ValueParser<'_>, allow_three: bool) -> Option<[LengthPercentage; 2]> {
    input
        .attempt(|p| {
            let mut axes = [None, None];
            let mut centered = false;
            let mut offsets = 0;
            for _ in 0..2 {
                let (axis, end) = match p.ident()?.as_str() {
                    "center" if allow_three && !centered => {
                        centered = true;
                        continue;
                    }
                    "left" => (0, false),
                    "right" => (0, true),
                    "top" => (1, false),
                    "bottom" => (1, true),
                    _ => return None,
                };
                use LengthPercentage::*;
                if axes[axis].is_some() {
                    return None;
                }
                let v = if let Some(v) = p.length_percentage() {
                    offsets += 1;
                    v
                } else if allow_three {
                    Percentage(0.)
                } else {
                    return None;
                };
                axes[axis] = Some(if !end {
                    v
                } else {
                    match v {
                        Percentage(x) => Percentage(1. - x),
                        // End-relative offsets need a percentage plus both lengths.
                        LengthPercentage::LengthPair(..) | LengthPercentage::Sum(..) => return None,
                        Length(mut length) => {
                            length.value *= -1.;
                            Calc {
                                length,
                                percent: 1.,
                                non_negative: false,
                            }
                        }
                        Calc {
                            mut length, percent, ..
                        } => {
                            length.value *= -1.;
                            Calc {
                                length,
                                percent: 1. - percent,
                                non_negative: false,
                            }
                        }
                    }
                });
            }
            if offsets == 0 {
                return None;
            }
            Some(axes.map(|v| v.unwrap_or(LengthPercentage::Percentage(0.5))))
        })
        .or_else(|| parse_background_position(input))
}

fn parse_background_size(input: &mut ValueParser<'_>) -> Option<BackgroundSize<LengthPercentageOrAuto>> {
    if input.keyword("contain") {
        return Some(BackgroundSize::Contain);
    }
    if input.keyword("cover") {
        return Some(BackgroundSize::Cover);
    }
    Some(BackgroundSize::Explicit([
        parse_size(input)?,
        input.attempt(parse_size).unwrap_or(LengthPercentageOrAuto::Auto),
    ]))
}
fn compute_background_size(
    value: &BackgroundSize<LengthPercentageOrAuto>,
    cx: &ComputeContext<'_>,
) -> BackgroundSize<ComputedLengthOrAuto> {
    match value {
        BackgroundSize::Contain => BackgroundSize::Contain,
        BackgroundSize::Cover => BackgroundSize::Cover,
        BackgroundSize::Explicit(v) => BackgroundSize::Explicit(v.map(|v| compute_or_auto(&v, cx))),
    }
}

fn parse_background(input: &mut ValueParser<'_>) -> Option<Vec<PropertyDeclaration>> {
    use PropertyDeclaration as D;
    let mut images = Vec::new();
    let mut positions = Vec::new();
    let mut sizes = Vec::new();
    let mut repeats = Vec::new();
    let mut attachments = Vec::new();
    let mut origins = Vec::new();
    let mut clips = Vec::new();
    let color = loop {
        let mut size = None;
        let (mut color, mut image, mut position, mut repeat) = (None, None, None, None);
        let mut attachment = None;
        let (mut origin, mut clip) = (None, None);
        if input.is_exhausted() || images.len() >= MAX_BACKGROUND_LAYERS {
            return None;
        }
        let mut first = true;
        let more = loop {
            if input.is_exhausted() {
                break false;
            }
            if comma(input) {
                if first {
                    return None;
                }
                break true;
            }
            first = false;
            if color.is_none()
                && let Some(v) = input.part(L::BackgroundColor, ValueParser::color)
            {
                color = Some(v);
            } else if image.is_none()
                && let Some(v) = input.part(L::BackgroundImage, parse_background_source)
            {
                image = Some(v);
            } else if repeat.is_none()
                && let Some(v) = parse_background_repeat(input)
            {
                repeat = Some(v);
            } else if attachment.is_none()
                && let Some(v) = input.attempt(parse_background_attachment)
            {
                attachment = Some(v);
            } else if clip.is_none() && input.keyword("text") {
                clip = Some(BackgroundClip::Text);
            } else if clip.is_none() && input.keyword("border-area") {
                clip = Some(BackgroundClip::BorderArea);
            } else if (origin.is_none() || clip.is_none())
                && let Some(edge) = input.attempt(parse_visual_box)
            {
                if origin.is_none() {
                    origin = Some(edge);
                } else {
                    clip = Some(BackgroundClip::Box(edge));
                }
            } else if position.is_none()
                && let Some(v) = input.part(L::BackgroundPosition, parse_layer_position)
            {
                position = Some(v);
                if input
                    .attempt(|p| matches!(p.next_token()?, Token::Delim('/')).then_some(()))
                    .is_some()
                {
                    size = Some(input.part(L::BackgroundSize, parse_background_size)?);
                }
            } else {
                return None;
            }
        };
        for (said, id) in [
            (image.is_some(), L::BackgroundImage),
            (position.is_some(), L::BackgroundPosition),
            (size.is_some(), L::BackgroundSize),
        ] {
            if !said {
                input.note(id, Said::Omitted);
            }
        }
        images.push(image.unwrap_or((BackgroundImage::None, 1.)));
        positions.push(position.unwrap_or([LengthPercentage::zero(); 2]));
        sizes.push(size.unwrap_or(BackgroundSize::Explicit([LengthPercentageOrAuto::Auto; 2])));
        repeats.push(repeat.unwrap_or(BackgroundRepeat::BOTH));
        attachments.push(attachment.unwrap_or(BackgroundAttachment::Scroll));
        origins.push(origin.unwrap_or(VisualBox::PaddingBox));
        clips.push(clip.unwrap_or(BackgroundClip::Box(origin.unwrap_or(VisualBox::BorderBox))));
        if !more {
            break color;
        }
        if color.is_some() {
            return None;
        }
    };
    let mut out = image_declarations(Layers(images.into()));
    out.extend([
        D::BackgroundColor(color.unwrap_or(Color::Rgba(Rgba::TRANSPARENT))),
        D::BackgroundPosition(Layers(positions.into())),
        D::BackgroundSize(Layers(sizes.into())),
        D::BackgroundRepeat(Layers(repeats.into())),
        D::BackgroundAttachment(Layers(attachments.into())),
        D::BackgroundOrigin(Layers(origins.into())),
        D::BackgroundClip(Layers(clips.into())),
    ]);
    Some(out)
}

/// CSS Fonts 4 §2.7, for the registered longhands. An omitted component resets
/// its longhand. Optical sizing and variation settings are always reset.
fn parse_font(input: &mut ValueParser<'_>) -> Option<Vec<PropertyDeclaration>> {
    use PropertyDeclaration as D;
    let (mut style, mut weight) = (None, None);
    let mut caps = FontVariantCaps::Normal;
    // "normal" can fill any unused style, weight, variant or width slot.
    // Leave it unassigned so an explicit component can follow in any order.
    for _ in 0..4 {
        if input.keyword("normal") {
            continue;
        }
        if caps == FontVariantCaps::Normal && input.keyword("small-caps") {
            caps = FontVariantCaps::SmallCaps;
            continue;
        }
        if style.is_none()
            && let Some(value) = input.part(L::FontStyle, parse_font_style)
        {
            style = Some(value);
            continue;
        }
        if weight.is_none()
            && let Some(value) = input.part(L::FontWeight, parse_font_weight)
        {
            weight = Some(value);
            continue;
        }
        break;
    }
    let size = input.part(L::FontSize, parse_font_size)?;
    let line_height = if input
        .attempt(|p| matches!(p.next_token()?, Token::Delim('/')).then_some(()))
        .is_some()
    {
        input.part(L::LineHeight, parse_line_height)?
    } else {
        LineHeight::Normal
    };
    let families = parse_font_family(input)?;
    Some(vec![
        D::FontStyle(style.unwrap_or(FontStyle::Normal)),
        D::FontVariantCaps(caps),
        D::FontVariantNumeric(FontVariantNumeric::NORMAL),
        D::FontWeight(weight.unwrap_or(FontWeight::Absolute(400))),
        D::FontSize(size),
        D::FontSizeAdjust(FontSizeAdjust::None),
        D::LineHeight(line_height),
        D::FontFamily(families),
        D::CssWide(L::FontOpticalSizing, CssWideKeyword::Initial),
        D::CssWide(L::FontVariationSettings, CssWideKeyword::Initial),
        D::CssWide(L::FontVariantLigatures, CssWideKeyword::Initial),
        D::CssWide(L::FontVariantEastAsian, CssWideKeyword::Initial),
        D::CssWide(L::FontVariantAlternates, CssWideKeyword::Initial),
        D::CssWide(L::FontVariantPosition, CssWideKeyword::Initial),
        D::CssWide(L::FontVariantEmoji, CssWideKeyword::Initial),
        D::CssWide(L::FontFeatureSettings, CssWideKeyword::Initial),
        D::CssWide(L::FontKerning, CssWideKeyword::Initial),
        D::CssWide(L::FontLanguageOverride, CssWideKeyword::Initial),
    ])
}

/// 1 to 4 values in CSS's top, right, bottom, left pattern.
fn expand_four<T: Copy>(values: &[T]) -> Option<[T; 4]> {
    Some(match *values {
        [a] => [a, a, a, a],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    })
}

fn four<T: Copy>(
    input: &mut ValueParser<'_>,
    parse: fn(&mut ValueParser<'_>) -> Option<T>,
    make: [fn(T) -> PropertyDeclaration; 4],
) -> Option<Vec<PropertyDeclaration>> {
    let mut values = Vec::new();
    while let Some((value, range)) = input.with_range(parse) {
        values.push((value, (range.start, range.end)));
    }
    let sides = make.iter().zip(expand_four(&values)?);
    noted(
        input,
        sides
            .map(|(make, (value, (start, end)))| (make(value), Said::Here(start..end)))
            .collect(),
    )
}

/// One or two values: one stands for both.
fn pair<T: Copy>(input: &mut ValueParser<'_>, parse: fn(&mut ValueParser<'_>) -> Option<T>) -> Option<[(T, Said); 2]> {
    let (first, at) = input.with_range(parse)?;
    let (second, then) = if input.is_exhausted() {
        (first, at.clone())
    } else {
        input.with_range(parse)?
    };
    Some([(first, Said::Here(at)), (second, Said::Here(then))])
}

fn logical_pair<T: Copy>(
    input: &mut ValueParser<'_>,
    parse: fn(&mut ValueParser<'_>) -> Option<T>,
    start: fn(T) -> PropertyDeclaration,
    end: fn(T) -> PropertyDeclaration,
) -> Option<Vec<PropertyDeclaration>> {
    let [(a, first), (b, second)] = pair(input, parse)?;
    noted(input, vec![(start(a), first), (end(b), second)])
}

/// The declarations, with what each was read from noted.
fn noted(input: &mut ValueParser<'_>, values: Vec<(PropertyDeclaration, Said)>) -> Option<Vec<PropertyDeclaration>> {
    Some(
        values
            .into_iter()
            .map(|(declaration, said)| {
                if let Some(id) = declaration.id() {
                    input.note(id, said);
                }
                declaration
            })
            .collect(),
    )
}

fn parse_outline(input: &mut ValueParser<'_>) -> Option<Vec<PropertyDeclaration>> {
    use PropertyDeclaration as D;
    let (mut width, mut style, mut color) = (None, None, None);
    // A lone auto selects the style before the color.
    loop {
        if style.is_none()
            && let Some(s) = input.attempt(parse_outline_style)
        {
            style = Some(s);
        } else if width.is_none()
            && let Some(w) = input.part(L::OutlineWidth, parse_outline_width)
        {
            width = Some(w);
        } else if color.is_none()
            && let Some(c) = input.part(L::OutlineColor, parse_auto_color)
        {
            color = Some(c);
        } else if style == Some(OutlineStyle::Auto)
            && color.is_none()
            && let Some(line) = input.attempt(parse_outline_style)
        {
            // In "auto solid", auto must be the color.
            color = Some(None);
            style = Some(line);
        } else {
            break;
        }
    }
    if width.is_none() && style.is_none() && color.is_none() {
        return None;
    }
    Some(vec![
        D::OutlineWidth(width.unwrap_or_else(|| Length::px(3.0).into())),
        D::OutlineStyle(style.unwrap_or(OutlineStyle::Line(BorderStyle::None))),
        D::OutlineColor(color.flatten()),
    ])
}

/// `column-rule`, `row-rule` and `rule`: width, style and colour in any order.
fn parse_rule(input: &mut ValueParser<'_>, columns: bool, rows: bool) -> Option<Vec<PropertyDeclaration>> {
    use PropertyDeclaration as D;
    let (mut width, mut style, mut color) = (None, None, None);
    let id = |column, row| if columns { column } else { row };
    loop {
        if style.is_none()
            && let Some(s) = input.attempt(parse_border_style)
        {
            style = Some(s);
        } else if width.is_none()
            && let Some(w) = input.part(id(L::ColumnRuleWidth, L::RowRuleWidth), parse_outline_width)
        {
            width = Some(w);
        } else if color.is_none()
            && let Some(c) = input.part(id(L::ColumnRuleColor, L::RowRuleColor), parse_color)
        {
            color = Some(c);
        } else {
            break;
        }
    }
    if width.is_none() && style.is_none() && color.is_none() {
        return None;
    }
    let width = width.unwrap_or_else(|| Length::px(3.0).into());
    let style = style.unwrap_or(BorderStyle::None);
    let color = color.unwrap_or(Color::CurrentColor);
    let mut out = Vec::new();
    if columns {
        out.extend([
            D::ColumnRuleWidth(width),
            D::ColumnRuleStyle(style),
            D::ColumnRuleColor(color),
        ]);
    }
    if rows {
        out.extend([D::RowRuleWidth(width), D::RowRuleStyle(style), D::RowRuleColor(color)]);
    }
    Some(out)
}

/// `border` and its sides: width, style and colour in any order, each at most once, the others
/// back at their initial values, for each side. Physical sides are in clockwise order from top,
/// then inline start/end and block start/end (CSS Logical Properties §4.5).
fn border_sides(input: &mut ValueParser<'_>, sides: std::ops::Range<usize>) -> Option<Vec<PropertyDeclaration>> {
    use PropertyDeclaration as D;
    const WIDTHS: [fn(Length) -> PropertyDeclaration; 8] = [
        D::BorderTopWidth,
        D::BorderRightWidth,
        D::BorderBottomWidth,
        D::BorderLeftWidth,
        D::BorderInlineStartWidth,
        D::BorderInlineEndWidth,
        D::BorderBlockStartWidth,
        D::BorderBlockEndWidth,
    ];
    const STYLES: [fn(BorderStyle) -> PropertyDeclaration; 8] = [
        D::BorderTopStyle,
        D::BorderRightStyle,
        D::BorderBottomStyle,
        D::BorderLeftStyle,
        D::BorderInlineStartStyle,
        D::BorderInlineEndStyle,
        D::BorderBlockStartStyle,
        D::BorderBlockEndStyle,
    ];
    const COLORS: [fn(Color) -> PropertyDeclaration; 8] = [
        D::BorderTopColor,
        D::BorderRightColor,
        D::BorderBottomColor,
        D::BorderLeftColor,
        D::BorderInlineStartColor,
        D::BorderInlineEndColor,
        D::BorderBlockStartColor,
        D::BorderBlockEndColor,
    ];
    let (mut width, mut style, mut color) = (None, None, None);
    loop {
        if width.is_none()
            && let Some(w) = input.with_range(parse_border_width)
        {
            width = Some(w);
        } else if style.is_none()
            && let Some(s) = input.attempt(parse_border_style)
        {
            style = Some(s);
        } else if color.is_none()
            && let Some(c) = input.with_range(parse_color)
        {
            color = Some(c);
        } else {
            break;
        }
    }
    if width.is_none() && style.is_none() && color.is_none() {
        return None;
    }
    let said = |at: Option<std::ops::Range<usize>>| at.map_or(Said::Omitted, Said::Here);
    let (width, width_at) = width.map_or((Length::px(3.0), None), |(w, at)| (w, Some(at)));
    let (color, color_at) = color.map_or((Color::CurrentColor, None), |(c, at)| (c, Some(at)));
    let (width_said, color_said) = (said(width_at), said(color_at));
    let mut out = noted(
        input,
        WIDTHS[sides.clone()]
            .iter()
            .map(|make| (make(width), width_said.clone()))
            .collect(),
    )?;
    out.extend(
        STYLES[sides.clone()]
            .iter()
            .map(|make| make(style.unwrap_or(BorderStyle::None))),
    );
    out.extend(noted(
        input,
        COLORS[sides]
            .iter()
            .map(|make| (make(color), color_said.clone()))
            .collect(),
    )?);
    Some(out)
}

// ---- declarations ----

/// Why a declaration was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclarationError {
    /// The property is not in the registry (yet).
    UnknownProperty,
    /// The value did not parse for the property.
    InvalidValue,
}

/// The name a property is kept under, for those that are another one here or an older name of
/// one; a vendor prefix goes when the property without it is meant.
pub fn canonical_name(name: &str) -> &str {
    match name {
        "grid-gap" => "gap",
        "grid-row-gap" => "row-gap",
        "grid-column-gap" => "column-gap",
        _ => name
            .strip_prefix("-webkit-")
            .filter(|x| x.starts_with("flex") || x.starts_with("align-") || matches!(*x, "justify-content" | "order"))
            .unwrap_or(name),
    }
}

/// The properties the quirks-mode unitless length quirk applies to, among those the
/// registry has (the Quirks Mode standard, 3.3).
fn takes_unitless_lengths(id: LonghandId) -> bool {
    !matches!(
        id,
        L::FlexBasis
            | L::RowGap
            | L::ColumnGap
            | L::FitTolerance
            | L::BorderTopLeftRadius
            | L::BorderTopRightRadius
            | L::BorderBottomRightRadius
            | L::BorderBottomLeftRadius
            | L::LineHeight
            | L::Opacity
            | L::CounterReset
            | L::CounterIncrement
            | L::CounterSet
            | L::FontWeight
            | L::AnimationName
            | L::AnimationDuration
            | L::AnimationTimingFunction
            | L::AnimationIterationCount
            | L::AnimationDirection
            | L::AnimationDelay
            | L::AnimationPlayState
            | L::AnimationFillMode
            | L::TransitionProperty
            | L::TransitionDuration
            | L::TransitionTimingFunction
            | L::TransitionDelay
    )
}

/// The declaration with its text beside it when the fields of [`ComputedValues`] cannot tell
/// what the computed value is.
fn kept(declaration: PropertyDeclaration, value: &[ComponentValue]) -> PropertyDeclaration {
    use PropertyDeclaration as D;
    let word = || {
        let mut input = ValueParser::new(value);
        input.ident().filter(|_| input.is_exhausted())
    };
    let keep = match &declaration {
        D::BreakBefore(_)
        | D::BreakAfter(_)
        | D::BreakInside(_)
        | D::Contain(_)
        | D::ContainIntrinsicWidth(_)
        | D::ContainIntrinsicHeight(_)
        | D::ContainIntrinsicInlineSize(_)
        | D::ContainIntrinsicBlockSize(_)
        | D::WillChange(_)
        | D::TextWrapStyle(_)
        | D::TextJustify(_)
        | D::TextAutospace(_)
        | D::TextDecorationSkipInk(_)
        | D::CaptionSide(_)
        | D::AspectRatio(_)
        | D::GridTemplateColumns(_)
        | D::GridTemplateRows(_)
        | D::GridAutoColumns(_)
        | D::GridAutoRows(_)
        | D::AlignContent(_)
        | D::AlignItems(_)
        | D::AlignSelf(_)
        | D::JustifyContent(_)
        | D::JustifyItems(_)
        | D::JustifySelf(_)
        | D::TextEmphasisStyle(_)
        | D::Translate(_)
        | D::Rotate(_)
        | D::Scale(_) => true,
        D::FlexBasis(_) => word().is_some_and(|w| w == "content"),
        D::Content(None) => word().is_some_and(|w| w == "none"),
        D::ListStyleType(kind) => word().is_some_and(|w| w != kind.name()),
        D::Filter(list) => has_spatial(list),
        D::BackdropFilter(backdrop) => backdrop.reference.is_some() || has_spatial(&backdrop.functions),
        _ => false,
    };
    if keep {
        D::Written(Box::new(declaration), value.into())
    } else {
        declaration
    }
}

fn has_spatial(list: &[FilterFunction]) -> bool {
    list.iter()
        .any(|f| matches!(f, FilterFunction::Blur | FilterFunction::DropShadow))
}

/// Parses one declaration into the longhand declarations it stands for.
pub fn parse_declaration(
    name: &str,
    value: &[ComponentValue],
    quirks_mode: QuirksMode,
) -> Result<Vec<PropertyDeclaration>, DeclarationError> {
    if let Some(custom) = name.strip_prefix("--") {
        if custom.is_empty() || !valid_vars(value) {
            return Err(DeclarationError::InvalidValue);
        }
        return Ok(vec![PropertyDeclaration::Custom(
            format!("--{custom}"),
            Arc::new(value.to_vec()),
        )]);
    }
    let lower = name.to_ascii_lowercase();
    let name = canonical_name(&lower);
    let longhand = LonghandId::from_name(name);
    let shorthand = ShorthandId::from_name(name);
    if longhand.is_none() && shorthand.is_none() {
        return Err(DeclarationError::UnknownProperty);
    }
    let mut input = ValueParser::new(value);
    if let Some(keyword) = input.ident().and_then(|i| CssWideKeyword::from_ident(&i))
        && input.is_exhausted()
    {
        let ids: Vec<LonghandId> = match (longhand, shorthand) {
            (Some(id), _) => vec![id],
            (None, Some(s)) => s.longhands().to_vec(),
            (None, None) => Vec::new(),
        };
        return Ok(ids
            .into_iter()
            .map(|id| PropertyDeclaration::CssWide(id, keyword))
            .collect());
    }
    if contains_var(value) {
        if !valid_vars(value) {
            return Err(DeclarationError::InvalidValue);
        }
        let value = Arc::new(value.to_vec());
        return Ok(match (longhand, shorthand) {
            (Some(id), _) => vec![PropertyDeclaration::WithVariables {
                id,
                shorthand: None,
                value,
            }],
            (None, Some(s)) => s
                .longhands()
                .iter()
                .map(|&id| PropertyDeclaration::WithVariables {
                    id,
                    shorthand: Some(s),
                    value: value.clone(),
                })
                .collect(),
            (None, None) => Vec::new(),
        });
    }
    parse_known(longhand, shorthand, value, quirks_mode, &mut ValueParser::new(value))
}

/// As [`parse_declaration`] for a value without CSS-wide keywords and `var()`, with where the
/// longhands of a shorthand have their values.
pub(crate) fn parse_parts(
    name: &str,
    value: &[ComponentValue],
    quirks_mode: QuirksMode,
) -> Result<(Vec<PropertyDeclaration>, Vec<Part>), DeclarationError> {
    let name = canonical_name(name);
    let (longhand, shorthand) = (LonghandId::from_name(name), ShorthandId::from_name(name));
    let mut input = ValueParser::new(value);
    input.note_parts();
    let declarations = parse_known(longhand, shorthand, value, quirks_mode, &mut input)?;
    Ok((declarations, input.take_parts()))
}

fn parse_known(
    longhand: Option<LonghandId>,
    shorthand: Option<ShorthandId>,
    value: &[ComponentValue],
    quirks_mode: QuirksMode,
    input: &mut ValueParser<'_>,
) -> Result<Vec<PropertyDeclaration>, DeclarationError> {
    let parsed = match (longhand, shorthand) {
        (Some(LonghandId::BackgroundImage), _) => parse_layers(input, parse_background_source).map(image_declarations),
        (Some(id), _) => {
            input.unitless_lengths = quirks_mode == QuirksMode::Quirks && takes_unitless_lengths(id);
            id.parse_specified(input).map(|d| vec![kept(d, value)])
        }
        (None, Some(s)) => {
            input.unitless_lengths = quirks_mode == QuirksMode::Quirks
                && !matches!(
                    s,
                    ShorthandId::BorderRadius
                        | ShorthandId::Font
                        | ShorthandId::Flex
                        | ShorthandId::Gap
                        | ShorthandId::ContainIntrinsicSize
                        | ShorthandId::Animation
                        | ShorthandId::Transition
                );
            s.parse(input)
        }
        (None, None) => None,
    };
    match parsed {
        Some(declarations) if input.is_exhausted() => Ok(declarations),
        _ => Err(DeclarationError::InvalidValue),
    }
}

/// Whether a value has `var()` anywhere in it.
pub fn contains_var(value: &[ComponentValue]) -> bool {
    value.iter().any(|v| match v {
        ComponentValue::Function { name, args } => name.eq_ignore_ascii_case("var") || contains_var(args),
        ComponentValue::Block { contents, .. } => contains_var(contents),
        ComponentValue::Token(_) => false,
    })
}

fn var_parts(args: &[ComponentValue]) -> Option<(&str, Option<&[ComponentValue]>)> {
    let mut parts = args.splitn(2, |a| a.token() == Some(&Token::Comma));
    let mut first = ValueParser::new(parts.next()?);
    let Token::Ident(name) = first.next_token()? else {
        return None;
    };
    (name.starts_with("--") && name.len() > 2 && first.is_exhausted()).then(|| (name.as_str(), parts.next()))
}

/// Check the references before deferring the value, including those inside an unused fallback.
pub(crate) fn valid_vars(values: &[ComponentValue]) -> bool {
    values.iter().all(|v| match v {
        ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("var") => {
            var_parts(args).is_some_and(|(_, fallback)| fallback.is_none_or(valid_vars))
        }
        ComponentValue::Function { args, .. } => valid_vars(args),
        ComponentValue::Block { contents, .. } => valid_vars(contents),
        ComponentValue::Token(_) => true,
    })
}

/// The most component values one `var()` substitution makes. Past it the declaration is
/// invalid at computed-value time, as with a missing reference: custom properties that each
/// use the one before twice (`--b: var(--a) var(--a); --c: var(--b) var(--b)` ...) would
/// otherwise grow one value exponentially until memory runs out and the process aborts.
pub const MAX_SUBSTITUTED_VALUES: usize = 1 << 16;

/// Logical bytes per declaration. Each visited component
/// costs its slot and UTF-8 payload. This counts work even in failed
/// substitutions and does not try to predict allocator overhead.
pub const MAX_SUBSTITUTED_BYTES: usize = 4 << 20;
/// Shared by custom map copies, substitutions and owned font lists in a style map.
pub const MAX_DOCUMENT_SUBSTITUTED_BYTES: usize = 32 << 20;

#[derive(Clone, Debug)]
pub(crate) struct SubstitutionBudget {
    pub(crate) remaining: usize,
}

impl Default for SubstitutionBudget {
    fn default() -> Self {
        Self {
            remaining: MAX_DOCUMENT_SUBSTITUTED_BYTES,
        }
    }
}

impl SubstitutionBudget {
    // A substituted font-family is an owned list, unlike the other
    // inherited longhands (fixed size or shared). Its names may be large.
    pub(crate) fn reserve_families(&mut self, families: &[FontFamily]) -> bool {
        if matches!(families, [FontFamily::Generic(_)]) {
            return true; // Same storage as the initial value.
        }
        let Some(mut left) = self.remaining.checked_sub(size_of_val(families)) else {
            return false;
        };
        for family in families {
            if let FontFamily::Named(name) = family {
                let Some(next) = left.checked_sub(name.len()) else {
                    return false;
                };
                left = next;
            }
        }
        self.remaining = left;
        true
    }

    // Map copies share the values, but allocate new keys and entry slots.
    pub(crate) fn reserve_keys<'a>(&mut self, names: impl Iterator<Item = &'a String>) -> bool {
        for name in names {
            let entry = size_of::<(String, Arc<Vec<ComponentValue>>)>();
            let Some(left) = self.remaining.checked_sub(entry + name.len()) else {
                return false;
            };
            self.remaining = left;
        }
        true
    }

    pub(crate) fn substitute(
        &mut self,
        value: &[ComponentValue],
        custom: &BTreeMap<String, Arc<Vec<ComponentValue>>>,
        depth: usize,
    ) -> Option<Vec<ComponentValue>> {
        let allowance = self.remaining.min(MAX_SUBSTITUTED_BYTES);
        let mut budget = ValueBudget {
            values: MAX_SUBSTITUTED_VALUES,
            bytes: allowance,
        };
        let mut out = Vec::new();
        let result = substitute(value, custom, depth, &mut budget, &mut out);
        self.remaining -= allowance - budget.bytes;
        result.map(|()| out)
    }

    pub(crate) fn resolve(
        &mut self,
        id: LonghandId,
        shorthand: Option<ShorthandId>,
        value: &[ComponentValue],
        custom: &BTreeMap<String, Arc<Vec<ComponentValue>>>,
        quirks_mode: QuirksMode,
    ) -> Option<PropertyDeclaration> {
        let substituted = self.substitute(value, custom, 0)?;
        let name = match shorthand {
            Some(s) => s.name(),
            None => id.name(),
        };
        parse_declaration(name, &substituted, quirks_mode)
            .ok()?
            .into_iter()
            .find(|d| d.id() == Some(id))
    }
}

struct ValueBudget {
    values: usize,
    bytes: usize,
}

fn payload_bytes(value: &ComponentValue) -> usize {
    match value {
        ComponentValue::Function { name, .. } => name.len(),
        ComponentValue::Block { .. } => 0,
        ComponentValue::Token(token) => match token {
            Token::Ident(s)
            | Token::Function(s)
            | Token::AtKeyword(s)
            | Token::String(s)
            | Token::Url(s)
            | Token::Hash { value: s, .. }
            | Token::Dimension { unit: s, .. } => s.len(),
            Token::BadString
            | Token::BadUrl
            | Token::Delim(_)
            | Token::Number { .. }
            | Token::Percentage(_)
            | Token::Whitespace
            | Token::Cdo
            | Token::Cdc
            | Token::Colon
            | Token::Semicolon
            | Token::Comma
            | Token::LeftBracket
            | Token::RightBracket
            | Token::LeftParen
            | Token::RightParen
            | Token::LeftBrace
            | Token::RightBrace => 0,
        },
    }
}

/// Replaces each `var(--name[, fallback])` in a value with the custom property's value, or
/// its fallback. Missing values and expansions beyond [`MAX_SUBSTITUTED_VALUES`]
/// or [`MAX_SUBSTITUTED_BYTES`] are invalid at computed-value time.
pub fn substitute_variables(
    value: &[ComponentValue],
    custom: &BTreeMap<String, Arc<Vec<ComponentValue>>>,
    depth: usize,
) -> Option<Vec<ComponentValue>> {
    SubstitutionBudget::default().substitute(value, custom, depth)
}

fn substitute(
    value: &[ComponentValue],
    custom: &BTreeMap<String, Arc<Vec<ComponentValue>>>,
    depth: usize,
    budget: &mut ValueBudget,
    out: &mut Vec<ComponentValue>,
) -> Option<()> {
    if depth > 32 {
        return None;
    }
    for v in value {
        // Charge before cloning. Expand directly into the caller's output,
        // without reserving a whole input vector for each nested var().
        budget.values = budget.values.checked_sub(1)?;
        budget.bytes = budget
            .bytes
            .checked_sub(size_of::<ComponentValue>() + payload_bytes(v))?;
        match v {
            ComponentValue::Function { name, args } if name.eq_ignore_ascii_case("var") => {
                let (name, fallback) = var_parts(args)?;
                // A name can itself be long and repeatedly looked up.
                budget.bytes = budget.bytes.checked_sub(name.len())?;
                let replacement = match custom.get(name) {
                    Some(found) => found.as_slice(),
                    None => fallback?,
                };
                substitute(replacement, custom, depth + 1, budget, out)?;
            }
            ComponentValue::Function { name, args } => {
                let mut nested = Vec::new();
                substitute(args, custom, depth + 1, budget, &mut nested)?;
                out.push(ComponentValue::Function {
                    name: name.clone(),
                    args: nested,
                });
            }
            ComponentValue::Block { kind, contents } => {
                let mut nested = Vec::new();
                substitute(contents, custom, depth + 1, budget, &mut nested)?;
                out.push(ComponentValue::Block {
                    kind: *kind,
                    contents: nested,
                });
            }
            token => out.push(token.clone()),
        }
    }
    Some(())
}

/// A `WithVariables` declaration once its variables are known: the declaration of its
/// longhand, or `None` when the substituted value does not parse (it then acts as `unset`).
pub fn resolve_with_variables(
    id: LonghandId,
    shorthand: Option<ShorthandId>,
    value: &[ComponentValue],
    custom: &BTreeMap<String, Arc<Vec<ComponentValue>>>,
    quirks_mode: QuirksMode,
) -> Option<PropertyDeclaration> {
    SubstitutionBudget::default().resolve(id, shorthand, value, custom, quirks_mode)
}
