//! The page renderer's display list: what a page draws, as a flat list of paint commands in
//! painting order, which Xiu draws with wgpu.
//!
//! # What this crate owns
//!
//! - The format: [`DisplayList`] with its items ([`DisplayItem`]), its font and image
//!   tables, the canvas background, and its [`FormatVersion`], with the rules by which it
//!   may change (on [`FormatVersion`]): a later minor version only appends.
//! - Its two encodings: JSON ([`DisplayList::to_json`], for people, tests and fixtures) and
//!   binary ([`DisplayList::to_bytes`]: the magic `LHDL`, the version as two little-endian
//!   `u16`s, then the list's parts in postcard), each read back version first, then
//!   validated. Every later reader must read the lists of 0.1. 0.3 appends scroll frames and
//!   sticky boxes, 0.4 fixed boxes, 0.5 groups cut by a polygon.
//! - Identity ([`Fingerprint`]): fonts and images are named by the SHA-256 of their bytes.
//! - Validation ([`DisplayList::validate`]): pushes and pops balanced and nested, indexes
//!   inside their tables, numbers finite and bounded, and the limits a drawer allocates by
//!   ([`MAX_ITEMS`], [`MAX_GLYPHS`], [`MAX_RUN_GLYPHS`], [`MAX_TEXT_SIZE`], [`MAX_LAYERS`],
//!   [`MAX_DEPTH`], [`MAX_POLYGON_POINTS`], [`MAX_POINTS`]). A receiver validates before drawing.
//! - What a polygon covers ([`polygon_coverage`]), so that every drawer cuts the same pixels, and
//!   [`DisplayList::draw_polygon_groups`] for a drawer that has no such cut.
//!
//! # What it must not do
//!
//! - Depend on the rest of the engine: it is the boundary. It needs serde, postcard and sha2 alone.
//! - Carry pixels or font files: the tables name fonts and images by fingerprint; how the drawer
//!   gets their bytes is not the list's matter.
//! - Carry anything that does not draw: no DOM, no styles, no script.
//! - Vouch for its bytes: neither form has a checksum, and a flipped bit can still decode
//!   to a list that validates and draws something else. Integrity and authenticity are the
//!   transport's (a file system's own checks, say).
//!
//! Units are CSS px as `f32`, y down, with the document's top left at the origin; colours
//! are sRGB, RGBA8 with straight alpha. Items draw in list order, later over earlier.

#![forbid(unsafe_code)]

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

mod mesh;
mod polygon;
pub use polygon::{Picture, polygon_coverage};

/// The binary form's first four bytes.
pub const MAGIC: [u8; 4] = *b"LHDL";

/// The most pushes open at once (clips, transforms and stacking contexts together).
pub const MAX_DEPTH: usize = 1024;

/// The most stacking contexts with an opacity below 1 and groups cut by a polygon open at once:
/// each is a layer the drawer composites, an offscreen target as large as what it covers.
pub const MAX_LAYERS: usize = 32;

/// The most items in a list. The binary reader checks the count before it reads an item,
/// so a short list cannot claim a large allocation.
pub const MAX_ITEMS: usize = 1 << 20;

/// The most glyphs in all the runs together.
pub const MAX_GLYPHS: usize = 1 << 22;

/// The most glyphs in one run.
pub const MAX_RUN_GLYPHS: usize = 1 << 16;

/// The most points of one polygon.
pub const MAX_POLYGON_POINTS: usize = 256;

/// The most points of all the polygons together.
pub const MAX_POINTS: usize = 1 << 20;

/// The largest text, in px: a glyph costs its size squared to rasterize.
pub const MAX_TEXT_SIZE: f32 = 10_000.0;

/// The largest magnitude of any number but opacity and text size (coordinates, sizes,
/// widths, radii, matrix entries): 2^30, so that a drawer's arithmetic on them stays
/// finite.
pub const MAX_COORDINATE: f32 = 1_073_741_824.0;

/// The most entries in the font table, and in the image table.
pub const MAX_FONTS: usize = 1 << 16;
pub const MAX_IMAGES: usize = 1 << 16;

/// The most variation axes a font table entry sets (OpenType fonts have a handful).
pub const MAX_VARIATIONS: usize = 64;

/// The roles an [`AccessibleRegion`] may have: the elements' and their parts' (0.2), then
/// the page's own form controls' (0.3, appended).
pub const ROLES: &[&str] = &[
    "button",
    "complementary",
    "img",
    "link",
    "list",
    "menu",
    "menuitem",
    "status",
    "tab",
    "tablist",
    "tabpanel",
    "checkbox",
    "combobox",
    "listbox",
    "radio",
    "slider",
    "textbox",
];

/// The roles of 0.2, the first of [`ROLES`].
pub const ROLES_0_2: &[&str] = ROLES.split_at(11).0;

/// The most bytes of one [`AccessibleRegion`]'s name.
pub const MAX_NAME_BYTES: usize = 4096;

/// The most bytes of all the regions' names together.
pub const MAX_NAMES_BYTES: usize = 1 << 24;

/// The format's version. A reader reads its own major version, at its own minor version or
/// below.
///
/// # How the format may change
///
/// postcard, the binary form, is not self-describing: a reader decodes by the shape it
/// knows, so a field added to an existing struct would make every older list decode into
/// garbage. So a minor version (0.1 to 0.2) only appends:
///
/// - new variants at the end of [`DisplayItem`], or of any other enum of the format;
/// - new top-level tables at the end of the list: in JSON with `#[serde(default)]`, in the
///   binary form as parts after the last one, read only from lists of the minor version
///   that added them ([`DisplayList::from_bytes`]).
///
/// It never adds a field to an existing struct or variant, and never reorders, removes or
/// retypes anything; a new field is a new item variant, or a table beside the items keyed by
/// item index. Its limits may grow, never shrink. Anything else is a major version. Every
/// later reader of major version 0 reads the lists of 0.1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FormatVersion {
    pub major: u16,
    pub minor: u16,
}

impl FormatVersion {
    pub const CURRENT: FormatVersion = FormatVersion { major: 0, minor: 5 };

    /// Whether a reader of this version reads lists of `other`.
    pub fn reads(self, other: FormatVersion) -> bool {
        self.major == other.major && other.minor <= self.minor
    }
}

impl fmt::Display for FormatVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The SHA-256 of a font file's or an image's bytes: its identity in the tables, which a
/// drawer checks bytes against and keys what it holds by. JSON writes it as 64 lower-case
/// hexadecimal digits, the binary form as its 32 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    /// The fingerprint of these bytes.
    pub fn of(bytes: &[u8]) -> Fingerprint {
        Fingerprint(Sha256::digest(bytes).into())
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Reads 64 hexadecimal digits (either case).
    pub fn from_hex(text: &str) -> Option<Fingerprint> {
        let digits = text.as_bytes();
        if digits.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (byte, pair) in out.iter_mut().zip(digits.chunks(2)) {
            let pair = std::str::from_utf8(pair).ok()?;
            *byte = u8::from_str_radix(pair, 16).ok()?;
        }
        Some(Fingerprint(out))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({})", self.to_hex())
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for Fingerprint {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            serializer.serialize_str(&self.to_hex())
        } else {
            self.0.serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for Fingerprint {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            let text = String::deserialize(deserializer)?;
            Fingerprint::from_hex(&text)
                .ok_or_else(|| serde::de::Error::custom("a fingerprint is 64 hexadecimal digits"))
        } else {
            <[u8; 32]>::deserialize(deserializer).map(Fingerprint)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect { x, y, width, height }
    }

    /// Resolve CSS clip: rect() on this border box in the current transform space.
    /// Each specified edge is a coordinate in CSS pixels from the top left. An
    /// automatic edge (None) follows that side of the box. Keep extensions outside
    /// the box so a PushClip can also cover overflowing descendants.
    pub fn clip_rect(self, edges: Sides<Option<f32>>) -> Rect {
        let left = edges.left.unwrap_or(0.);
        let top = edges.top.unwrap_or(0.);
        Rect::new(
            self.x + left,
            self.y + top,
            (edges.right.unwrap_or(self.width) - left).max(0.),
            (edges.bottom.unwrap_or(self.height) - top).max(0.),
        )
    }
}

/// An sRGB colour, RGBA8 with straight alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
    pub const BLACK: Color = Color::rgba(0, 0, 0, 255);
    pub const WHITE: Color = Color::rgba(255, 255, 255, 255);

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }
}

/// The four corners' radii (each horizontal and vertical), clockwise from the top left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Radii {
    pub top_left: Size,
    pub top_right: Size,
    pub bottom_right: Size,
    pub bottom_left: Size,
}

impl Radii {
    pub fn is_zero(&self) -> bool {
        [self.top_left, self.top_right, self.bottom_right, self.bottom_left]
            .iter()
            .all(|r| r.width <= 0.0 || r.height <= 0.0)
    }
}

/// Something per side of a box, clockwise from the top.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sides<T> {
    pub top: T,
    pub right: T,
    pub bottom: T,
    pub left: T,
}

impl<T: Copy> Sides<T> {
    pub fn all(value: T) -> Sides<T> {
        Sides {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }

    pub fn to_array(&self) -> [T; 4] {
        [self.top, self.right, self.bottom, self.left]
    }
}

/// A border side's style (CSS Backgrounds 3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BorderStyle {
    #[default]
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

/// An entry in the list's font table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FontIndex(pub u32);

/// An entry in the list's image table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ImageIndex(pub u32);

/// One glyph of a run: its id in the run's font and its origin from the run's origin.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Glyph {
    pub id: u32,
    pub x: f32,
    pub y: f32,
}

/// Shaped text in one font instance, size and colour.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextRun {
    pub font: FontIndex,
    /// The font size in px, from 0 to [`MAX_TEXT_SIZE`].
    pub size: f32,
    pub color: Color,
    /// Where the run's baseline starts.
    pub origin: Point,
    /// In visual order; at most [`MAX_RUN_GLYPHS`].
    pub glyphs: Vec<Glyph>,
    /// The text the glyphs show, for selection, search and accessibility.
    pub text: String,
    /// Each glyph's cluster: the byte offset in `text` where it starts (one per glyph).
    pub clusters: Vec<u32>,
}

/// How an image is scaled (CSS `image-rendering`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImageRendering {
    #[default]
    Auto,
    Smooth,
    CrispEdges,
    Pixelated,
}

/// Which points a polygon that crosses itself has inside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FillRule {
    /// Those it goes around, more often one way than the other.
    #[default]
    NonZero,
    /// Those it goes around an odd number of times.
    EvenOdd,
}

/// A paint command. Every rectangle, a clip's too, is in the space the transforms pushed
/// before it make: a clip moves with the current transform, and stays where it was put when
/// a later transform is pushed inside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DisplayItem {
    /// A filled rectangle, rounded when `radii` is given (backgrounds).
    Rect {
        rect: Rect,
        color: Color,
        radii: Option<Radii>,
    },
    /// A box's border: `rect` is its border box; the widths go inwards.
    Border {
        rect: Rect,
        widths: Sides<f32>,
        styles: Sides<BorderStyle>,
        colors: Sides<Color>,
        radii: Option<Radii>,
    },
    Text(TextRun),
    /// An image drawn into `rect`.
    Image {
        image: ImageIndex,
        rect: Rect,
        rendering: ImageRendering,
    },
    /// Clips what follows, up to the matching pop, to `rect` (rounded when `radii` is given),
    /// intersected with the clips open around it.
    PushClip {
        rect: Rect,
        radii: Option<Radii>,
    },
    PopClip,
    /// Transforms what follows, up to the matching pop, by the 2D affine matrix
    /// `[a, b, c, d, e, f]`: x' = a x + c y + e, y' = b x + d y + f, after the transforms
    /// open around it. 2D only: CSS's 3D transforms will be an item of their own (a 4x4
    /// matrix) in a later minor version.
    PushTransform {
        matrix: [f32; 6],
    },
    PopTransform,
    /// What follows, up to the matching pop, is one stacking context, composited as a group
    /// with `opacity` (below 1, a layer: at most [`MAX_LAYERS`] open at once). Items are
    /// already in painting order: `z_index` is for inspection.
    PushStackingContext {
        z_index: i32,
        opacity: f32,
    },
    PopStackingContext,
    /// Since 0.3. What follows, up to the matching pop, is the content of scroll container
    /// `id` (painting order may open the same frame several times, never inside itself, with
    /// the same values each time), clipped to `clip` (its padding box). The items are written
    /// already scrolled to `offset`, the engine's scroll position for it; `content` is the size
    /// of its scrollable overflow from `clip`'s top left, so an offset runs from 0 to
    /// `content - clip`. A drawer that scrolls the frame itself to another offset moves the
    /// items by the difference (clamped to that range); one that does not just clips.
    PushScrollFrame {
        id: u32,
        clip: Rect,
        content: Size,
        offset: Point,
    },
    PopScrollFrame,
    /// Since 0.3. What follows, up to the matching pop, is a `position: sticky` box whose
    /// border box, before sticking, is `rect`, with `bounds` its containing block (both in
    /// the items' space). The engine wrote it already stuck by [`sticky_offset`] against
    /// frame `frame`'s scrollport at its offset (an open [`DisplayItem::PushScrollFrame`]'s
    /// id; `None`: the viewport at scroll position zero), by the `insets` that are not
    /// `auto`. A drawer that scrolls moves it by the difference of [`sticky_offset`] at the
    /// new and the written positions.
    PushSticky {
        frame: Option<u32>,
        rect: Rect,
        insets: Sides<Option<f32>>,
        bounds: Rect,
    },
    PopSticky,
    /// Since 0.4. What follows, up to the matching pop, stays in place when the page is scrolled:
    /// a `position: fixed` box that the viewport holds, whose border box is `rect` before any
    /// transform of its own. The items are written for the page's scroll position zero, so a
    /// drawer that scrolls the page draws them where they are written in the window, whatever
    /// sticky box they are in. It is never inside itself, and what sticks to the page inside it
    /// is not marked, since it does not move either. A fixed box that a transformed ancestor
    /// holds scrolls with the page and is not marked.
    PushFixed {
        rect: Rect,
    },
    PopFixed,
    /// Since 0.5. What follows, up to the matching pop, is composited as one group (a layer: at
    /// most [`MAX_LAYERS`] open at once) whose coverage is multiplied by the polygon's
    /// ([`polygon_coverage`]): the polygon cuts the finished group, not each item, so an edge that
    /// several items share is blended once. The last point is joined to the first; a polygon
    /// without an area leaves nothing. The clips open around it cut the group as well.
    ///
    /// The polygon moves with what is open around it. With `frame`, it also belongs to that
    /// scroll frame, which is not open here because an item of the group may lie outside it:
    /// a drawer that scrolls the frame itself moves the polygon as the frame's items.
    PushPolygonClip {
        points: Vec<Point>,
        rule: FillRule,
        frame: Option<u32>,
    },
    PopPolygonClip,
}

/// How far a sticky box moves (css-position-3 §3.4): `rect` its border box and `bounds`
/// its containing block, unshifted; `scrollport` the visible part of its scroll container
/// in the same space (the frame's clip moved by its offset, or the viewport moved by the
/// document's scroll position).
pub fn sticky_offset(rect: Rect, insets: &Sides<Option<f32>>, bounds: Rect, scrollport: Rect) -> Point {
    fn axis(start: f32, len: f32, lo: Option<f32>, hi: Option<f32>, port: (f32, f32), cb: (f32, f32)) -> f32 {
        let end = start + len;
        let mut shift = 0.0f32;
        if let Some(lo) = lo {
            let edge = port.0 + lo;
            if start < edge {
                // pushed forward, never past the containing block's end
                shift = (edge - start).min((cb.1 - end).max(0.0));
            }
        }
        // the start inset wins when both apply
        if let Some(hi) = hi
            && shift == 0.0
        {
            // CSS Position 3 §3.4: reduce the end inset (even below zero)
            // until the sticky view rectangle fits the entire border box.
            let edge = (port.1 - hi).max(port.0 + lo.unwrap_or_default() + len);
            if end > edge {
                // pushed back, never before the containing block's start
                shift = (edge - end).max((cb.0 - start).min(0.0));
            }
        }
        shift
    }
    Point {
        x: axis(
            rect.x,
            rect.width,
            insets.left,
            insets.right,
            (scrollport.x, scrollport.x + scrollport.width),
            (bounds.x, bounds.x + bounds.width),
        ),
        y: axis(
            rect.y,
            rect.height,
            insets.top,
            insets.bottom,
            (scrollport.y, scrollport.y + scrollport.height),
            (bounds.y, bounds.y + bounds.height),
        ),
    }
}

/// Where a font comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FontSource {
    /// Installed where the list was made: the drawer finds it by its names and checks the
    /// fingerprint.
    Local,
    /// Font data the engine was handed (a web font, a font that the host brings): the drawer needs
    /// the same bytes, found by fingerprint, however it gets them.
    Data,
    /// One the engine makes up (the fixed test face): the name says which.
    Builtin(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FontStyle {
    #[default]
    Normal,
    Italic,
    Oblique,
}

/// A variation axis of a font and its value, in the axis's own units, as OpenType and CSS's
/// `font-variation-settings` write it (`wght` 700).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FontVariation {
    /// The axis's tag: four characters from U+0020 to U+007E (`wght`).
    pub tag: String,
    pub value: f32,
}

/// What the drawer synthesizes for a face that lacks the weight or slant the runs ask for
/// (CSS Fonts 4's `font-synthesis`). Layout measured the glyphs without it: synthesis
/// changes outlines, not advances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FontSynthesis {
    /// Thicken the outlines. By `size / 24` in all, as FreeType's synthetic bold does, is a good
    /// measure.
    pub bold: bool,
    /// Skew the outlines by this angle in degrees, their tops to the right (14 for an italic
    /// asked of an upright face); 0 upright. Within -90 and 90.
    pub oblique_degrees: f32,
}

/// A font table entry: the face instance the runs naming it were shaped with, and are drawn
/// with. The names, weight, style, stretch, index and fingerprint find the face; the
/// variations and the synthesis make the instance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FontDescriptor {
    pub family: String,
    pub postscript_name: String,
    /// The face's own weight, 1 to 1000 (the instance's is in `variations`).
    pub weight: u16,
    pub style: FontStyle,
    /// A percentage of the normal width, above 0.
    pub stretch: f32,
    /// The face's index in its font file.
    pub face_index: u32,
    /// The font file's: glyph ids mean something only in that file.
    pub fingerprint: Fingerprint,
    pub source: FontSource,
    /// The instance's axis coordinates for drawing, including any requested optical size.
    /// Empty for a face without axes. At most [`MAX_VARIATIONS`].
    pub variations: Vec<FontVariation>,
    pub synthesis: FontSynthesis,
}

/// An image table entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageDescriptor {
    pub url: String,
    pub media_type: Option<String>,
    /// Natural bitmap size or concrete SVG viewport in pixels.
    pub width: u32,
    pub height: u32,
    /// The image's bytes' (as fetched, before decoding), when the engine had them.
    pub fingerprint: Option<Fingerprint>,
}

/// Semantic regions in document coordinates. A wrapped control may have several regions.
/// Its role is one of [`ROLES`]; its name at most [`MAX_NAME_BYTES`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccessibleRegion {
    pub node: u32,
    pub role: String,
    pub name: String,
    pub bounds: Rect,
    pub focused: bool,
    pub selected: Option<bool>,
    pub expanded: Option<bool>,
}

/// A page's paint commands, ready to draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayList {
    pub version: FormatVersion,
    /// The viewport the list was laid out for.
    pub viewport: Size,
    /// The document's size: its scrollable area, at least the viewport.
    pub size: Size,
    /// The canvas's colour, under everything across the whole canvas (the root's or the
    /// body's background, CSS Backgrounds 3, 2.11.2). It may be transparent: what shows
    /// through is the drawer's (a browser's white; whatever is behind the page in Xiu's scene).
    pub background: Color,
    pub fonts: Vec<FontDescriptor>,
    pub images: Vec<ImageDescriptor>,
    pub items: Vec<DisplayItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accessibility: Vec<AccessibleRegion>,
}

/// Why a list could not be read.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum FormatError {
    /// The binary form does not start with [`MAGIC`].
    BadMagic,
    /// A version this reader does not read.
    Version(FormatVersion),
    Json(String),
    Binary(String),
    Invalid(ValidationError),
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::BadMagic => f.write_str("not a display list (no LHDL magic)"),
            FormatError::Version(v) => write!(
                f,
                "display list version {v}; this reader reads {}",
                FormatVersion::CURRENT
            ),
            FormatError::Json(why) => write!(f, "display list JSON: {why}"),
            FormatError::Binary(why) => write!(f, "display list binary form: {why}"),
            FormatError::Invalid(why) => write!(f, "invalid display list: {why}"),
        }
    }
}

impl std::error::Error for FormatError {}

/// What [`DisplayList::validate`] finds; the numbers are item indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValidationError {
    /// A pop with nothing of its kind open on top.
    UnbalancedPop(usize),
    /// Pushes still open at the end (how many).
    Unclosed(usize),
    /// More than [`MAX_DEPTH`] pushes open.
    TooDeep(usize),
    /// More than [`MAX_LAYERS`] stacking contexts with an opacity below 1 and groups cut by a
    /// polygon open.
    TooManyLayers(usize),
    /// A font or image index past its table.
    IndexOutOfRange(usize),
    /// A number not finite or out of its range: a coordinate or size past
    /// [`MAX_COORDINATE`], a size or width below 0, text above [`MAX_TEXT_SIZE`], an opacity
    /// outside 0 to 1 (`None`: the list's header).
    BadNumber(Option<usize>),
    /// A run whose glyphs and clusters differ in number, or a cluster past its text.
    BadClusters(usize),
    /// A font table entry out of range: its weight, stretch, variations or synthesis (the
    /// number is the entry's index in the font table).
    BadFont(usize),
    /// Past a size limit: more than [`MAX_ITEMS`] items, [`MAX_FONTS`] fonts or
    /// [`MAX_IMAGES`] images (`None`), or a run past [`MAX_RUN_GLYPHS`] or the glyphs past
    /// [`MAX_GLYPHS`], or a polygon past [`MAX_POLYGON_POINTS`] or the points past
    /// [`MAX_POINTS`] (the item).
    TooLarge(Option<usize>),
    /// An accessible region (the number is its index) whose role is not one of [`ROLES`],
    /// whose name is longer than [`MAX_NAME_BYTES`], or past [`MAX_NAMES_BYTES`] of names.
    BadRegion(usize),
    /// A scroll frame or sticky item (the number is the item) in a list before 0.3, a
    /// frame opened inside itself or again with other values, or a sticky box naming a
    /// frame that is not open, or an offset outside the scrollable range. Or a fixed item in a
    /// list before 0.4, or inside another.
    BadFrame(usize),
    /// A group cut by a polygon (the number is the item) in a list before 0.5.
    TooNew(usize),
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValidationError::UnbalancedPop(i) => write!(f, "item {i} pops what is not open"),
            ValidationError::Unclosed(n) => write!(f, "{n} pushes left open"),
            ValidationError::TooDeep(i) => write!(f, "item {i} opens more than {MAX_DEPTH} levels"),
            ValidationError::TooManyLayers(i) => write!(f, "item {i} opens more than {MAX_LAYERS} layers"),
            ValidationError::IndexOutOfRange(i) => write!(f, "item {i} names a font or image past its table"),
            ValidationError::BadNumber(Some(i)) => write!(f, "item {i} has a number out of range"),
            ValidationError::BadNumber(None) => f.write_str("the header has a number out of range"),
            ValidationError::BadClusters(i) => write!(f, "item {i}'s clusters do not match its glyphs"),
            ValidationError::BadFont(i) => write!(f, "font table entry {i} is out of range"),
            ValidationError::TooLarge(Some(i)) => write!(f, "item {i} passes the limits for glyphs or points"),
            ValidationError::TooLarge(None) => f.write_str("too many items, fonts or images"),
            ValidationError::BadFrame(i) => write!(f, "item {i} names a scroll frame wrongly or is fixed twice"),
            ValidationError::TooNew(i) => write!(f, "item {i} is newer than the list's version"),
            ValidationError::BadRegion(i) => write!(f, "accessible region {i} has an unknown role or a name too long"),
        }
    }
}

impl std::error::Error for ValidationError {}

/// Every number finite and within [`MAX_COORDINATE`].
fn bounded(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() <= MAX_COORDINATE)
}

fn size_ok(s: &Size) -> bool {
    bounded(&[s.width, s.height]) && s.width >= 0.0 && s.height >= 0.0
}

fn rect_ok(r: &Rect) -> bool {
    bounded(&[r.x, r.y, r.width, r.height]) && r.width >= 0.0 && r.height >= 0.0
}

fn font_ok(font: &FontDescriptor) -> bool {
    let tag_ok = |tag: &str| tag.len() == 4 && tag.bytes().all(|b| (0x20..=0x7e).contains(&b));
    (1..=1000).contains(&font.weight)
        && font.stretch.is_finite()
        && font.stretch > 0.0
        && font.variations.len() <= MAX_VARIATIONS
        && font.variations.iter().all(|v| tag_ok(&v.tag) && v.value.is_finite())
        && font.synthesis.oblique_degrees.is_finite()
        && font.synthesis.oblique_degrees.abs() < 90.0
}

fn radii_ok(r: &Option<Radii>) -> bool {
    r.as_ref().is_none_or(|r| {
        [r.top_left, r.top_right, r.bottom_right, r.bottom_left]
            .iter()
            .all(size_ok)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Clip,
    Transform,
    /// Whether it is a layer (an opacity below 1).
    StackingContext(bool),
    ScrollFrame(u32),
    Sticky,
    Fixed,
    Polygon,
}

impl Open {
    fn is_layer(self) -> bool {
        matches!(self, Open::StackingContext(true) | Open::Polygon)
    }
}

/// A reader of the binary form's parts, in order.
struct Parts<'a> {
    bytes: &'a [u8],
}

impl<'a> Parts<'a> {
    fn take<T: Deserialize<'a>>(&mut self, what: &str) -> Result<T, FormatError> {
        let (value, rest) =
            postcard::take_from_bytes(self.bytes).map_err(|e| FormatError::Binary(format!("{what}: {e}")))?;
        self.bytes = rest;
        Ok(value)
    }

    /// A sequence's length (postcard's: LEB128), refused past `limit` before anything is
    /// allocated for it.
    fn length(&mut self, what: &str, limit: usize) -> Result<usize, FormatError> {
        let mut value: u64 = 0;
        for i in 0..10 {
            let Some((&byte, rest)) = self.bytes.split_first() else {
                break;
            };
            self.bytes = rest;
            value |= u64::from(byte & 0x7f) << (7 * i);
            if byte & 0x80 == 0 {
                return match usize::try_from(value) {
                    Ok(n) if n <= limit => Ok(n),
                    _ => Err(FormatError::Invalid(ValidationError::TooLarge(None))),
                };
            }
        }
        Err(FormatError::Binary(format!("{what}: a bad length")))
    }

    fn finish(self) -> Result<(), FormatError> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(FormatError::Binary(format!(
                "{} bytes after the last part",
                self.bytes.len()
            )))
        }
    }
}

/// A filter group during display-list construction. Lower to ordinary paint
/// commands before serialization so existing drawers can consume the list.
/// Alpha scaling belongs on the enclosing stacking context, once per group.
#[derive(Default)]
pub struct FilterGroup {
    /// Rows map straight sRGB (red, green, blue, constant 1) to RGB.
    pub matrices: Vec<[[f64; 4]; 3]>,
}

impl FilterGroup {
    pub fn pixel(&self, color: Color) -> Color {
        self.transform([color.r, color.g, color.b].map(|v| f64::from(v) / 255.), color.a)
    }

    fn transform(&self, mut rgb: [f64; 3], alpha: u8) -> Color {
        for matrix in &self.matrices {
            let [r, g, b] = rgb;
            rgb = matrix.map(|[x, y, z, k]| (x * r + y * g + z * b + k).clamp(0., 1.));
        }
        let [r, g, b] = rgb.map(|v| (v * 255.).round() as u8);
        Color::rgba(r, g, b, alpha)
    }

    /// Partition flat fills at their edges. Each cell is a constant pixel,
    /// so source-over can run before channel clipping without a viewport-sized
    /// buffer. Bound work by distinct cells times fills, so many coincident
    /// edges are cheap even when more than sixteen sources overlap.
    fn composite(&self, items: &[DisplayItem], budget: usize) -> Option<Vec<DisplayItem>> {
        if !(2..=1024).contains(&items.len()) {
            return None;
        }
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        let mut fills = Vec::new();
        for item in items {
            let DisplayItem::Rect {
                rect: r,
                color,
                radii: None,
            } = item
            else {
                return None;
            };
            xs.extend([r.x, r.x + r.width]);
            ys.extend([r.y, r.y + r.height]);
            fills.push((r, color));
        }
        for edges in [&mut xs, &mut ys] {
            edges.sort_unstable_by(f32::total_cmp);
            edges.dedup();
        }
        if (xs.len() - 1) * (ys.len() - 1) > 16384 / fills.len() {
            return None;
        }
        let mut result = Vec::new();
        for y in ys.windows(2) {
            for x in xs.windows(2) {
                let mut rgb = [0.; 3];
                let mut alpha = 0.;
                for (r, c) in &fills {
                    if x[0] < r.x || x[0] >= r.x + r.width || y[0] < r.y || y[0] >= r.y + r.height {
                        continue;
                    }
                    let a = f64::from(c.a) / 255.;
                    alpha = a + alpha * (1. - a);
                    for (dst, src) in rgb.iter_mut().zip([c.r, c.g, c.b]) {
                        *dst = f64::from(src) / 255. * a + *dst * (1. - a);
                    }
                }
                if alpha > 0. {
                    if result.len() >= budget {
                        return None;
                    }
                    result.push(DisplayItem::Rect {
                        rect: Rect::new(x[0], y[0], x[1] - x[0], y[1] - y[0]),
                        color: self.transform(rgb.map(|v| v / alpha), (alpha * 255.).round() as u8),
                        radii: None,
                    });
                }
            }
        }
        Some(result)
    }

    /// A matrix commutes with source-over only if no channel can clip.
    /// Test each row's extrema on the unit RGB cube before changing any ink.
    pub fn lower(&self, items: &mut Vec<DisplayItem>, first: usize, budget: usize) -> bool {
        let group = &items[first..];
        if group.iter().any(|i| matches!(i, DisplayItem::Image { .. })) {
            return false;
        }
        let clips = self.matrices.iter().flatten().any(|row| {
            let [r, g, b, k] = *row;
            k + r.min(0.) + g.min(0.) + b.min(0.) < -1e-12 || k + r.max(0.) + g.max(0.) + b.max(0.) > 1. + 1e-12
        });
        let opaque_overlay =
            |item: &DisplayItem| matches!(item, DisplayItem::Rect { color, radii: None, .. } if color.a == 255);
        if clips && !group.iter().skip(1).all(opaque_overlay) {
            let Some(cells) = self.composite(group, budget) else {
                return false;
            };
            items.truncate(first);
            items.extend(cells);
            return true;
        }
        self.apply(&mut items[first..]);
        true
    }

    fn apply(&self, items: &mut [DisplayItem]) {
        for item in items {
            match item {
                DisplayItem::Rect { color, .. } => *color = self.pixel(*color),
                DisplayItem::Text(run) => run.color = self.pixel(run.color),
                DisplayItem::Border { colors, .. } => {
                    for c in [&mut colors.top, &mut colors.right, &mut colors.bottom, &mut colors.left] {
                        *c = self.pixel(*c);
                    }
                }
                _ => {}
            }
        }
    }
}

impl DisplayList {
    /// An empty list for a viewport, at the current version, its canvas transparent.
    pub fn new(viewport: Size) -> DisplayList {
        DisplayList {
            version: FormatVersion::CURRENT,
            viewport,
            size: viewport,
            background: Color::TRANSPARENT,
            fonts: Vec::new(),
            images: Vec::new(),
            items: Vec::new(),
            accessibility: Vec::new(),
        }
    }

    /// The oldest version from 0.2 that holds what the list carries: 0.5 with a group cut by a
    /// polygon, 0.4 with a fixed box, 0.3 with a scroll frame, a sticky item or a form control's role, 0.2 otherwise. A writer that labels
    /// its lists with it keeps pages without them readable by 0.2 drawers.
    pub fn least_version(&self) -> FormatVersion {
        let scrolls = self
            .items
            .iter()
            .any(|i| matches!(i, DisplayItem::PushScrollFrame { .. } | DisplayItem::PushSticky { .. }))
            || self.accessibility.iter().any(|r| !ROLES_0_2.contains(&r.role.as_str()));
        let fixed = self.items.iter().any(|i| matches!(i, DisplayItem::PushFixed { .. }));
        let polygon = self
            .items
            .iter()
            .any(|i| matches!(i, DisplayItem::PushPolygonClip { .. }));
        FormatVersion {
            major: 0,
            minor: if polygon {
                5
            } else if fixed {
                4
            } else if scrolls {
                3
            } else {
                2
            },
        }
    }

    /// Append a command, adjusting the preceding image layer's clips when
    /// another clip or an opaque border would cover the same edge twice.
    pub fn push(&mut self, item: DisplayItem) {
        match item {
            DisplayItem::PopClip => self.snap_image_bounds(),
            DisplayItem::Border {
                rect,
                widths,
                styles,
                colors,
                radii: Some(radii),
            } if styles == Sides::all(BorderStyle::Solid)
                && colors.top.a == 255
                && colors == Sides::all(colors.top) =>
            {
                self.clip_background_images(rect, widths, radii);
            }
            _ => {}
        }
        self.items.push(item);
    }

    /// Commands immediately before a just-closed run of image tiles. Stop
    /// at any other draw, transform, layer or scroll frame.
    fn before_images(items: &mut [DisplayItem]) -> &mut [DisplayItem] {
        let [prefix @ .., DisplayItem::Image { .. }, DisplayItem::PopClip] = items else {
            return &mut [];
        };
        let mut prefix = prefix;
        while let [rest @ .., DisplayItem::Image { .. }] = prefix {
            prefix = rest;
        }
        prefix
    }

    /// A rounded clip already cuts the tile to its bounds. If its enclosing
    /// clip has exactly the same bounds and lifetime, let the outer clip be
    /// a pixel scissor so fractional edges don't multiply their coverage.
    fn snap_image_bounds(&mut self) {
        let [
            ..,
            DisplayItem::PushClip { rect, radii: None },
            DisplayItem::PushClip {
                rect: curve,
                radii: Some(_),
            },
        ] = Self::before_images(&mut self.items)
        else {
            return;
        };
        if rect == curve && rect_ok(rect) {
            let (x, y) = (rect.x.floor(), rect.y.floor());
            let bounds = Rect::new(
                x,
                y,
                (rect.x - x + rect.width).ceil(),
                (rect.y - y + rect.height).ceil(),
            );
            if rect_ok(&bounds) {
                *rect = bounds;
            }
        }
    }

    /// Avoid blending the same antialiased outer edge twice. When a solid,
    /// opaque ring has a square inner edge, only the image inside that edge
    /// can show through. Keep the tile origins, sizes and paint order intact.
    fn clip_background_images(&mut self, rect: Rect, widths: Sides<f32>, r: Radii) {
        if r.is_zero() || widths.to_array().iter().any(|&w| w <= 0. || w.fract() != 0.) {
            return;
        }
        let square = |corner: Size, x, y| corner.width <= x || corner.height <= y;
        if !square(r.top_left, widths.left, widths.top)
            || !square(r.top_right, widths.right, widths.top)
            || !square(r.bottom_left, widths.left, widths.bottom)
            || !square(r.bottom_right, widths.right, widths.bottom)
        {
            return;
        }
        let inner = Rect::new(
            rect.x + widths.left,
            rect.y + widths.top,
            rect.width - widths.left - widths.right,
            rect.height - widths.top - widths.bottom,
        );
        if !rect_ok(&inner)
            || [inner.x, inner.y, inner.width, inner.height]
                .iter()
                .any(|v| v.fract() != 0.)
        {
            return;
        }

        let mut items = self.items.as_mut_slice();
        while matches!(items, [.., DisplayItem::PopClip, DisplayItem::PopClip]) {
            let len = items.len();
            items = &mut items[..len - 1];
        }
        if let [.., DisplayItem::PushClip { rect: clip, radii }] = Self::before_images(items)
            && *clip == rect
            && *radii == Some(r)
        {
            *clip = inner;
            *radii = None;
        }
    }

    /// Freeze the list at its current scroll offsets for a static drawer.
    /// Paint already applied scrolling and sticky displacement to the items.
    /// Only the scrollport clip remains necessary at those coordinates.
    /// Invalid lists are reported unchanged, before removing frame references
    /// or turning a mismatched frame and clip into a balanced clip pair.
    pub fn freeze_scroll_offsets(&mut self) -> Result<(), ValidationError> {
        self.validate()?;
        self.items.retain_mut(|item| {
            *item = match item {
                DisplayItem::PushScrollFrame { clip, .. } => DisplayItem::PushClip {
                    rect: *clip,
                    radii: None,
                },
                DisplayItem::PopScrollFrame => DisplayItem::PopClip,
                DisplayItem::PushSticky { .. }
                | DisplayItem::PopSticky
                | DisplayItem::PushFixed { .. }
                | DisplayItem::PopFixed => return false,
                DisplayItem::PushPolygonClip { frame, .. } => {
                    *frame = None;
                    return true;
                }
                _ => return true,
            };
            true
        });
        Ok(())
    }

    /// The font's index, adding it to the table when it is not there yet.
    pub fn add_font(&mut self, font: FontDescriptor) -> FontIndex {
        if let Some(i) = self.fonts.iter().position(|f| *f == font) {
            return FontIndex(i as u32);
        }
        self.fonts.push(font);
        FontIndex((self.fonts.len() - 1) as u32)
    }

    /// The image's index, adding it to the table when it is not there yet.
    pub fn add_image(&mut self, image: ImageDescriptor) -> ImageIndex {
        if let Some(i) = self.images.iter().position(|m| *m == image) {
            return ImageIndex(i as u32);
        }
        self.images.push(image);
        ImageIndex((self.images.len() - 1) as u32)
    }

    /// Checks what a drawer relies on: balanced, nested pushes and pops no deeper than
    /// [`MAX_DEPTH`], layers no deeper than [`MAX_LAYERS`]; table indexes in range; numbers
    /// finite and within [`MAX_COORDINATE`], sizes not negative, opacity in 0 to 1, text no
    /// larger than [`MAX_TEXT_SIZE`]; one cluster per glyph, each inside its text; font table
    /// entries in range; no more items, glyphs, fonts or images than the limits.
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.accessibility.len() > MAX_ITEMS || (self.version.minor < 2 && !self.accessibility.is_empty()) {
            return Err(ValidationError::TooLarge(None));
        }
        if self.accessibility.iter().any(|a| !rect_ok(&a.bounds)) {
            return Err(ValidationError::BadNumber(None));
        }
        let mut names = 0;
        for (i, region) in self.accessibility.iter().enumerate() {
            names += region.name.len();
            if !ROLES.contains(&region.role.as_str()) || region.name.len() > MAX_NAME_BYTES || names > MAX_NAMES_BYTES {
                return Err(ValidationError::BadRegion(i));
            }
        }
        if !size_ok(&self.viewport) || !size_ok(&self.size) {
            return Err(ValidationError::BadNumber(None));
        }
        if self.items.len() > MAX_ITEMS || self.fonts.len() > MAX_FONTS || self.images.len() > MAX_IMAGES {
            return Err(ValidationError::TooLarge(None));
        }
        if let Some(i) = self.fonts.iter().position(|f| !font_ok(f)) {
            return Err(ValidationError::BadFont(i));
        }
        let mut open: Vec<Open> = Vec::new();
        // a frame may be opened again (its content is painted in several runs), never inside
        // itself, and always with the same values
        let mut frames: std::collections::HashMap<u32, (&Rect, &Size, &Point)> = std::collections::HashMap::new();
        let mut layers = 0;
        let mut glyphs = 0;
        let mut points = 0;
        for (i, item) in self.items.iter().enumerate() {
            let bad = ValidationError::BadNumber(Some(i));
            let pushed = match item {
                DisplayItem::Rect { rect, radii, .. } => {
                    if !rect_ok(rect) || !radii_ok(radii) {
                        return Err(bad);
                    }
                    None
                }
                DisplayItem::Border {
                    rect, widths, radii, ..
                } => {
                    let w = widths.to_array();
                    if !rect_ok(rect) || !radii_ok(radii) || !bounded(&w) || w.iter().any(|v| *v < 0.0) {
                        return Err(bad);
                    }
                    None
                }
                DisplayItem::Text(run) => {
                    if run.font.0 as usize >= self.fonts.len() {
                        return Err(ValidationError::IndexOutOfRange(i));
                    }
                    glyphs += run.glyphs.len();
                    if run.glyphs.len() > MAX_RUN_GLYPHS || glyphs > MAX_GLYPHS {
                        return Err(ValidationError::TooLarge(Some(i)));
                    }
                    let positions = run.glyphs.iter().all(|g| bounded(&[g.x, g.y]));
                    if !(0.0..=MAX_TEXT_SIZE).contains(&run.size)
                        || !bounded(&[run.origin.x, run.origin.y])
                        || !positions
                    {
                        return Err(bad);
                    }
                    if run.clusters.len() != run.glyphs.len()
                        || run.clusters.iter().any(|&c| !run.text.is_char_boundary(c as usize))
                    {
                        return Err(ValidationError::BadClusters(i));
                    }
                    None
                }
                DisplayItem::Image { image, rect, .. } => {
                    if image.0 as usize >= self.images.len() {
                        return Err(ValidationError::IndexOutOfRange(i));
                    }
                    if !rect_ok(rect) {
                        return Err(bad);
                    }
                    None
                }
                DisplayItem::PushClip { rect, radii } => {
                    if !rect_ok(rect) || !radii_ok(radii) {
                        return Err(bad);
                    }
                    Some(Open::Clip)
                }
                DisplayItem::PushTransform { matrix } => {
                    if !bounded(matrix) {
                        return Err(bad);
                    }
                    Some(Open::Transform)
                }
                DisplayItem::PushStackingContext { opacity, .. } => {
                    if !(0.0..=1.0).contains(opacity) {
                        return Err(bad);
                    }
                    Some(Open::StackingContext(*opacity < 1.0))
                }
                DisplayItem::PushScrollFrame {
                    id,
                    clip,
                    content,
                    offset,
                } => {
                    let same = frames
                        .insert(*id, (clip, content, offset))
                        .is_none_or(|v| v == (clip, content, offset));
                    if self.version.minor < 3 || !same || open.contains(&Open::ScrollFrame(*id)) {
                        return Err(ValidationError::BadFrame(i));
                    }
                    if !rect_ok(clip) || !size_ok(content) || !bounded(&[offset.x, offset.y]) {
                        return Err(bad);
                    }
                    // A static drawer drops the offset when freezing the frame into a clip.
                    // Reject invalid offsets before that information is lost. Allow rounding
                    // from computing the range and the padded content size independently.
                    let fits = |offset: f32, size: f32, port: f32| {
                        offset >= 0. && offset <= (size - port).max(0.) + 4. * f32::EPSILON * size.max(port)
                    };
                    if !fits(offset.x, content.width, clip.width) || !fits(offset.y, content.height, clip.height) {
                        return Err(ValidationError::BadFrame(i));
                    }
                    Some(Open::ScrollFrame(*id))
                }
                DisplayItem::PushSticky {
                    frame,
                    rect,
                    insets,
                    bounds,
                } => {
                    let named = frame.is_none_or(|f| open.contains(&Open::ScrollFrame(f)));
                    if self.version.minor < 3 || !named {
                        return Err(ValidationError::BadFrame(i));
                    }
                    let insets = insets.to_array().map(|v| v.unwrap_or(0.0));
                    if !rect_ok(rect) || !rect_ok(bounds) || !bounded(&insets) {
                        return Err(bad);
                    }
                    Some(Open::Sticky)
                }
                DisplayItem::PushFixed { rect } => {
                    if self.version.minor < 4 || open.contains(&Open::Fixed) {
                        return Err(ValidationError::BadFrame(i));
                    }
                    if !rect_ok(rect) {
                        return Err(bad);
                    }
                    Some(Open::Fixed)
                }
                DisplayItem::PushPolygonClip { points: own, .. } => {
                    if self.version.minor < 5 {
                        return Err(ValidationError::TooNew(i));
                    }
                    points += own.len();
                    if own.len() > MAX_POLYGON_POINTS || points > MAX_POINTS {
                        return Err(ValidationError::TooLarge(Some(i)));
                    }
                    if !own.iter().all(|p| bounded(&[p.x, p.y])) {
                        return Err(bad);
                    }
                    Some(Open::Polygon)
                }
                DisplayItem::PopClip
                | DisplayItem::PopTransform
                | DisplayItem::PopStackingContext
                | DisplayItem::PopScrollFrame
                | DisplayItem::PopSticky
                | DisplayItem::PopPolygonClip
                | DisplayItem::PopFixed => {
                    let top = open.pop();
                    let matched = matches!(
                        (item, top),
                        (DisplayItem::PopClip, Some(Open::Clip))
                            | (DisplayItem::PopTransform, Some(Open::Transform))
                            | (DisplayItem::PopStackingContext, Some(Open::StackingContext(_)))
                            | (DisplayItem::PopScrollFrame, Some(Open::ScrollFrame(_)))
                            | (DisplayItem::PopSticky, Some(Open::Sticky))
                            | (DisplayItem::PopFixed, Some(Open::Fixed))
                            | (DisplayItem::PopPolygonClip, Some(Open::Polygon))
                    );
                    if !matched {
                        return Err(ValidationError::UnbalancedPop(i));
                    }
                    if top.is_some_and(Open::is_layer) {
                        layers -= 1;
                    }
                    None
                }
            };
            if let Some(kind) = pushed {
                if open.len() >= MAX_DEPTH {
                    return Err(ValidationError::TooDeep(i));
                }
                if kind.is_layer() {
                    layers += 1;
                    if layers > MAX_LAYERS {
                        return Err(ValidationError::TooManyLayers(i));
                    }
                }
                open.push(kind);
            }
        }
        if open.is_empty() {
            Ok(())
        } else {
            Err(ValidationError::Unclosed(open.len()))
        }
    }

    /// The JSON form, indented.
    pub fn to_json(&self) -> String {
        // every field serializes; only a map with non-string keys could fail, and there is none
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Reads the JSON form: the version first (a newer list's new items are refused as a
    /// version, not as bad JSON), then the list, then validated.
    pub fn from_json(json: &str) -> Result<DisplayList, FormatError> {
        #[derive(Deserialize)]
        struct Header {
            version: FormatVersion,
        }
        let header: Header = serde_json::from_str(json).map_err(|e| FormatError::Json(e.to_string()))?;
        if !FormatVersion::CURRENT.reads(header.version) {
            return Err(FormatError::Version(header.version));
        }
        let list: DisplayList = serde_json::from_str(json).map_err(|e| FormatError::Json(e.to_string()))?;
        list.checked()
    }

    /// The binary form: [`MAGIC`], the version (major then minor, little-endian `u16`s),
    /// then the list's parts in postcard, one after another: the viewport, the size, the
    /// background, the font table, the image table and the items (the version is the
    /// header's alone). A later minor version appends its parts after these.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&self.version.major.to_le_bytes());
        out.extend_from_slice(&self.version.minor.to_le_bytes());
        // postcard fails only on types it cannot represent (maps of unknown length,
        // deserialize_any), and the format has none
        let mut part = |bytes: postcard::Result<Vec<u8>>| out.extend(bytes.unwrap_or_default());
        part(postcard::to_allocvec(&self.viewport));
        part(postcard::to_allocvec(&self.size));
        part(postcard::to_allocvec(&self.background));
        part(postcard::to_allocvec(&self.fonts));
        part(postcard::to_allocvec(&self.images));
        part(postcard::to_allocvec(&self.items));
        if self.version.minor >= 2 {
            part(postcard::to_allocvec(&self.accessibility));
        }
        out
    }

    /// Reads the binary form: magic and version checked before anything else is read; then
    /// the parts of that version, the items' count checked against [`MAX_ITEMS`] before
    /// any is read; nothing may be left over; then validated.
    pub fn from_bytes(bytes: &[u8]) -> Result<DisplayList, FormatError> {
        if bytes.len() < 8 || bytes[..4] != MAGIC {
            return Err(FormatError::BadMagic);
        }
        let version = FormatVersion {
            major: u16::from_le_bytes([bytes[4], bytes[5]]),
            minor: u16::from_le_bytes([bytes[6], bytes[7]]),
        };
        if !FormatVersion::CURRENT.reads(version) {
            return Err(FormatError::Version(version));
        }
        let mut parts = Parts { bytes: &bytes[8..] };
        let viewport = parts.take("the viewport")?;
        let size = parts.take("the size")?;
        let background = parts.take("the background")?;
        // the tables' counts are checked before any entry is decoded, as the items'
        let count = parts.length("the font table", MAX_FONTS)?;
        let mut fonts = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            fonts.push(parts.take("a font")?);
        }
        let count = parts.length("the image table", MAX_IMAGES)?;
        let mut images = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            images.push(parts.take("an image")?);
        }
        let count = parts.length("the items", MAX_ITEMS)?;
        let mut items = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            items.push(parts.take("an item")?);
        }
        let mut accessibility = Vec::new();
        if version.minor >= 2 {
            for _ in 0..parts.length("accessible regions", MAX_ITEMS)? {
                accessibility.push(parts.take("an accessible region")?);
            }
        }
        parts.finish()?;
        DisplayList {
            version,
            viewport,
            size,
            background,
            fonts,
            images,
            items,
            accessibility,
        }
        .checked()
    }

    fn checked(self) -> Result<DisplayList, FormatError> {
        if !FormatVersion::CURRENT.reads(self.version) {
            return Err(FormatError::Version(self.version));
        }
        self.validate().map_err(FormatError::Invalid)?;
        Ok(self)
    }
}
