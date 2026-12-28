//! The engine: a document, a viewport and a resource resolver in; a display list and the
//! document's size out.
//!
//! # What this crate owns
//!
//! - The pipeline, in separate stages: load (parse; fetch the style sheets and images it
//!   names through the resolver; read the images' sizes), style (the cascade for the
//!   viewport's media), layout (the box tree and the fragment tree) and paint (the display
//!   list).
//! - [`DocumentSession`]: a loaded document kept between renders, and the incremental
//!   relayout hook, [`Engine::set_viewport`]: a new viewport restyles (media queries),
//!   relays out and repaints, without parsing or fetching again.
//! - [`render`]: the pipeline in one call.
//! - [`Diagnostics`]: what could not be fetched or used, parse errors counted, properties
//!   not understood.
//! - The stack the tree walks run on ([`on_engine_stack`], [`ENGINE_STACK_SIZE`]): styling
//!   is iterative, but the box tree builder, layout and paint recurse once per level of the
//!   box tree. The parser nests no deeper than `lhtml_parse::MAX_TREE_DEPTH` and the box
//!   tree builder flattens past `lhtml_layout::MAX_BOX_DEPTH`; every call that styles, lays
//!   out or paints ([`Engine::load`], [`Engine::set_viewport`], [`Loading::paint`] and
//!   [`Loading::step`], [`Engine::set_element_data`], [`Engine::input`],
//!   [`Engine::navigate`], [`Engine::close_menus`]) runs those stages on a thread of its own
//!   with a stack sized for that depth, so a deep page cannot overflow the embedder's thread
//!   (Xiu's main thread, say), which would abort the whole process.
//! - The two-phase load ([`Engine::begin`], [`Loading`]) and the elements that replace
//!   scripts ([`elements`]: lm-theme, lm-tabs, lm-api-cards, lm-icon, lm-side, lm-menu).
//!
//! # What it must not do
//!
//! - Reach anything except through the resolver it is given, so never the network unless
//!   that resolver's policy allows it.
//! - Run script: there is no script engine.
//! - Draw: Xiu draws the display list.
//! - Start processes or listen on ports.

#![forbid(unsafe_code)]

pub mod elements;
mod frames;
mod geometry;
mod loading;
mod markers;
mod reading;
mod resolved;
mod scroll;
mod sheets;
mod states;
mod svg_transform;
mod update;
pub mod viewport_meta;
pub use frames::{MAX_FRAME_DEPTH, MAX_FRAMES};
pub use geometry::{NodeBox, NodeBoxKind, ScrollAlign, ScrollBox};
pub use loading::{Loading, Step};
pub use reading::{Reading, ReadingKind};
pub use resolved::PseudoElement;
pub use sheets::{SheetOwner, SheetSource, sheet_owner, sheet_source};
pub use update::{Update, UpdateError};

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use lhtml_css::animation::KeyframesByName;
pub use lhtml_css::animation::STILL;
use lhtml_css::media::{ColorScheme, MediaContext};
use lhtml_css::stylesheet::MAX_URL_BYTES;
use lhtml_css::syntax::{ComponentValue, parse_component_values};
pub use lhtml_css::{InputDevices, Pointer};
use lhtml_css::{Origin, StyleMap, StyleSheet, Stylist};
use lhtml_display_list::{DisplayList, Size};
use lhtml_dom::{Document, NodeId};
use lhtml_image::{ImageFormat, intrinsic_size, sniff};
use lhtml_layout::{BoxTree, FragmentTree, ImageInfo, IntrinsicSizes, build_box_tree_with_metrics, layout};
use lhtml_parse::ParseOptions;
pub use lhtml_parse::{CheckedHtml, TreeLimit, TreeLimits};
use lhtml_resource::{Destination, Resource, ResourceRequest, ResourceResolver};
use lhtml_text::{FixedTextSystem, TextSystem};
use url::Url;

pub use lhtml_display_list as display_list;
/// A rectangle of the layout, as [`DocumentSession::client_rects`] and its like give it.
pub use lhtml_layout::Rect as Bounds;
pub use lhtml_resource as resource;

/// The most style sheets one document loads (`<style>`, `<link>` and `@import` together).
pub const MAX_STYLE_SHEETS: usize = 256;
/// How deep `@import`s nest.
pub const MAX_IMPORT_DEPTH: usize = 8;
/// The most distinct images one document's image elements and posters load.
pub const MAX_IMAGES: usize = 1024;
/// Style-sheet images have their own budget so they cannot spend the `img`s'.
pub const MAX_STYLE_IMAGES: usize = 256;
/// The document, replies (even refused ones) and URL metadata share this byte limit.
/// Each file also has a separate 64 MiB ceiling.
pub const MAX_LOAD_BYTES: u64 = 256 * 1024 * 1024;
/// The most things not used that [`Diagnostics::missing`] lists; the rest are counted in
/// [`Diagnostics::missing_dropped`].
pub const MAX_MISSING: usize = 1000;

/// The stack the box tree builder, layout and paint run on ([`on_engine_stack`]).
///
/// Measured on Windows with Rust 1.99 on the deepest trees the limits let through, ten thousand
/// nested elements cut to 512 levels by the parser: `inline-block`s need about 2.7 MiB in a debug
/// build and 0.8 MiB in a release build; `div`s, tables and bordered boxes 1.6 and 1.0 MiB; `span`s
/// 1.0 and 0.3 MiB. This is twelve times the most a debug build needed, which leaves room for
/// what was not measured (flex, grid, floats). It is reserved, not committed: a page uses what its
/// depth needs. On wasm32 the engine runs on the module's own stack, which its linker sets (8 MiB
/// is eight times the most a release build needed).
pub const ENGINE_STACK_SIZE: usize = 32 * 1024 * 1024;

/// Runs `work` on a thread of its own with [`ENGINE_STACK_SIZE`] of stack and waits for it,
/// so the caller's thread (1 MiB on Windows' main thread) never holds the engine's tree
/// walks. A panic in `work` is raised again on the caller's thread. Where no thread can be
/// made (wasm32 has none; a system out of threads), `work` runs on the caller's
/// thread, whose stack must then be as large (a module's for wasm32 is set when it is linked).
pub fn on_engine_stack<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    let mut work = Some(work);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let outcome = std::thread::scope(|scope| {
            let slot = &mut work;
            std::thread::Builder::new()
                .name("page renderer engine".to_string())
                .stack_size(ENGINE_STACK_SIZE)
                .spawn_scoped(scope, move || slot.take().map(|work| work()))
                .map(|thread| thread.join())
        });
        match outcome {
            Ok(Ok(Some(value))) => return value,
            Ok(Err(panic)) => std::panic::resume_unwind(panic),
            // no thread was made, so `work` was not taken
            Ok(Ok(None)) | Err(_) => log::warn!("no thread for the engine: it runs on the caller's stack"),
        }
    }
    match work.take() {
        Some(work) => work(),
        None => unreachable!("the engine's work ran on its thread"),
    }
}

/// A document to render: its bytes, its media type (`text/html; charset=utf-8`; the
/// `charset` is the transport layer's encoding) and its URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentInput {
    pub bytes: Vec<u8>,
    pub media_type: String,
    pub base_url: Url,
}

impl DocumentInput {
    /// An HTML document.
    pub fn html(bytes: impl Into<Vec<u8>>, base_url: Url) -> DocumentInput {
        DocumentInput {
            bytes: bytes.into(),
            media_type: "text/html".to_string(),
            base_url,
        }
    }
}

/// The viewport a document is rendered for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    /// In CSS px.
    pub width: f32,
    pub height: f32,
    /// Device pixels per CSS px (Xiu's scale factor), for media queries.
    pub device_pixel_ratio: f32,
    pub color_scheme: ColorScheme,
    /// The host's pointing devices, for `hover`/`pointer` media queries (default: a mouse).
    pub input: InputDevices,
    /// The user asks for less motion (`prefers-reduced-motion: reduce`).
    pub reduced_motion: bool,
    /// Lay out at the size the document's `<meta name="viewport">` asks for (a mobile
    /// host), not at this size; off by default, as desktop browsers ignore the tag.
    pub honor_viewport_meta: bool,
    /// Boxes that scroll show no scroll bar, for a picture of the page that is compared with
    /// another (browsers have `--hide-scrollbars` for it); off by default.
    pub hide_scroll_bars: bool,
}

impl Viewport {
    /// A light viewport of this size at scale 1.
    pub fn new(width: f32, height: f32) -> Viewport {
        Viewport {
            width,
            height,
            device_pixel_ratio: 1.0,
            color_scheme: ColorScheme::Light,
            input: InputDevices::default(),
            reduced_motion: false,
            honor_viewport_meta: false,
            hide_scroll_bars: false,
        }
    }

    /// What media queries are answered from.
    pub fn media(&self) -> MediaContext {
        MediaContext {
            width: self.width,
            height: self.height,
            color_scheme: self.color_scheme,
            device_pixel_ratio: self.device_pixel_ratio,
            input: self.input,
            reduced_motion: self.reduced_motion,
        }
    }
}

/// Whether two styles differ only in values painting reads: colours, backgrounds other
/// than the image, border colours and radii, object fit, opacity and visibility.
fn paints_only(old: &lhtml_css::ComputedValues, new: &lhtml_css::ComputedValues) -> bool {
    use lhtml_css::LonghandId as L;
    const PAINT: [L; 18] = [
        L::ScrollbarColor,
        L::Color,
        L::BackgroundColor,
        L::BackgroundPosition,
        L::BackgroundSize,
        L::BackgroundRepeat,
        L::BorderTopColor,
        L::BorderRightColor,
        L::BorderBottomColor,
        L::BorderLeftColor,
        L::BorderTopLeftRadius,
        L::BorderTopRightRadius,
        L::BorderBottomRightRadius,
        L::BorderBottomLeftRadius,
        L::ObjectFit,
        L::ObjectPosition,
        L::Opacity,
        L::Visibility,
    ];
    let mut probe = new.clone();
    for id in PAINT {
        probe.copy_property(old, id);
    }
    probe.custom = old.custom.clone();
    probe == *old
}

/// Something the document named that could not be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    pub url: String,
    pub reason: String,
}

/// What a render learned on the way.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diagnostics {
    pub parse_errors: usize,
    /// The tree budget that stopped parsing, retained across repaints.
    pub tree_limit: Option<TreeLimit>,
    /// The encoding the document was decoded with.
    pub encoding: String,
    /// `NoQuirks`, `LimitedQuirks` or `Quirks`.
    pub quirks_mode: String,
    pub style_sheets: usize,
    pub images: usize,
    /// The first [`MAX_MISSING`] things not used.
    pub missing: Vec<Missing>,
    /// How many more were not listed.
    pub missing_dropped: usize,
    /// Properties the author's style sheets use that the registry does not have yet.
    pub unknown_properties: Vec<String>,
    /// Selector and layout truncation and display list limits reached by the last render.
    pub limits: Vec<String>,
}

/// A rendered document.
#[derive(Clone, Debug)]
pub struct Rendered {
    pub display_list: DisplayList,
    /// The document's scrollable size, at least the viewport's.
    pub document_size: Size,
    pub diagnostics: Diagnostics,
}

/// Why a document could not be rendered at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderError {
    /// A document format other than HTML or XML.
    UnsupportedMediaType(String),
    DocumentTooLarge,
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenderError::DocumentTooLarge => f.write_str("document exceeds 64 MiB or its URL exceeds 1 MiB"),
            RenderError::UnsupportedMediaType(t) => write!(f, "cannot render a {t} document"),
        }
    }
}

impl std::error::Error for RenderError {}

/// A style sheet and the `media` it applies to.
#[derive(Clone, Debug)]
struct SheetEntry {
    shadow_host: Option<NodeId>,
    initiator: Arc<Url>,
    sheet: Arc<StyleSheet>,
    /// The place of the element, then the number of each `@import` on the way. Imported sheets come
    /// before their importer in the session's list.
    path: Vec<usize>,
    /// All must match (the element's media, then each `@import`'s on the way).
    media: Vec<Arc<[ComponentValue]>>,
}

/// The images a document's image and poster elements show.
#[derive(Clone, Debug, Default)]
struct Images(HashMap<NodeId, ImageInfo>);

impl IntrinsicSizes for Images {
    fn image(&self, element: NodeId) -> Option<ImageInfo> {
        self.0.get(&element).cloned()
    }
}

/// The images and what the page's form controls show (§15.5), for the box tree.
struct Sizes<'a> {
    focus: Option<NodeId>,
    backgrounds: &'a [Option<ImageInfo>],
    images: &'a Images,
    elements: &'a elements::Elements,
    document: &'a Document,
}

impl IntrinsicSizes for Sizes<'_> {
    fn image(&self, element: NodeId) -> Option<ImageInfo> {
        self.images.image(element)
    }
    fn marker_image(&self, slot: usize) -> Option<ImageInfo> {
        self.backgrounds.get(slot)?.clone()
    }
    fn control(&self, element: NodeId) -> Option<lhtml_layout::ControlContent> {
        if let Some(control) = self.elements.permission_content(element) {
            return Some(control);
        }
        let mut content = self.elements.forms.content(self.document, element)?;
        content.editing = content.one_line && self.focus == Some(element);
        Some(content)
    }
}

/// A loaded document, kept between renders.
#[derive(Clone, Debug)]
pub struct DocumentSession {
    elements: elements::Elements,
    measurements: lhtml_layout::BlockMeasurements,
    document: Document,
    sheets: Vec<SheetEntry>,
    source_heights: Arc<HashMap<String, f32>>,
    /// The `@font-face` faces loaded and decoded so far, by discovery order (sheet order,
    /// then rule order).
    web_fonts: Arc<BTreeMap<usize, lhtml_text::WebFont>>,
    images: Images,
    svg_nodes: Vec<(NodeId, lhtml_image::svg::NaturalSize, &'static str)>,
    /// At most MAX_STYLE_IMAGES entries, shared by every use of a sheet image.
    inline_images: Arc<HashMap<String, usize>>,
    backgrounds: Vec<Option<ImageInfo>>,
    /// The address of each of them.
    background_urls: Vec<String>,
    image_resources: HashMap<String, Resource>,
    /// What the load fetched, for the next update.
    loaded: loading::Loaded,
    /// The layout viewport: the host's, or the one its viewport meta resolves to.
    viewport: Viewport,
    /// The viewport the host gave.
    host_viewport: Viewport,
    /// The visual viewport's scale against the layout viewport (1 without a meta).
    viewport_scale: f32,
    styles: StyleMap,
    boxes: BoxTree,
    fragments: FragmentTree,
    rendered: Rendered,
    /// Hover, active and focus, matched by `:hover`, `:active` and `:focus*`.
    states: lhtml_css::ElementStates,
    /// Which of them the rules in effect use, as of the last styling.
    state_use: lhtml_css::StateUse,
    /// The elements for which the pointer matters to a rule.
    state_subjects: lhtml_css::StateSubjects,
    /// The branches whose boxes are still those of the page before the last change, empty for
    /// all of it; `None` when the page is laid out ([`Engine::update_styles`]).
    unlaid: Option<Vec<NodeId>>,
    /// The styles with those of pseudo-elements that make no box, once one was asked for.
    absent: Option<Box<StyleMap>>,
    /// Elements the last update restyled.
    restyled: usize,
    /// Whether the last update laid the page out (not only repainted it).
    laid_out: bool,
    /// Scroll containers' offsets by element, clamped after every layout.
    scroll_offsets: HashMap<NodeId, (f32, f32)>,
    /// Where their contents start, by element, as the offsets count.
    scroll_origins: HashMap<NodeId, (f32, f32)>,
    /// The page's own scroll position when the engine draws one viewport ([`Engine::scroll_page`]).
    page_scroll: (f32, f32),
    /// Where the nodes' boxes are, from the first question after a drawing on.
    geometry: std::sync::OnceLock<geometry::Geometry>,
    /// What the page says, once a host has asked.
    reading: std::sync::OnceLock<Vec<Reading>>,
    /// The scroll container the keyboard scrolls when no control has focus: the last one
    /// wheeled or clicked in.
    scroll_focus: Option<NodeId>,
    /// The time CSS animations are sampled at, in ms since the document loaded, or [`STILL`].
    animation_ms: f32,
    /// The `data-transition="fade"` state switch in progress, if any.
    fade: Option<states::Fade>,
    /// The loaded documents of the page's `frame`s, in tree order.
    frames: Vec<frames::FrameDocument>,
    /// The margins the frame around this document gives its body, as a style sheet.
    frame_margins: String,
}

impl DocumentSession {
    /// A document that has loaded nothing yet, and `bytes` with those of its addresses.
    fn open(
        mut document: Document,
        elements: elements::Elements,
        viewport: Viewport,
        mut diagnostics: Diagnostics,
        mut bytes: u64,
        nest: &frames::Nest,
    ) -> (DocumentSession, u64) {
        let href = document
            .descendants(NodeId::DOCUMENT)
            .filter(|&n| document.is_html_element(n, "base"))
            .find_map(|n| document.attr(n, "href"));
        if document.base_url().as_str().len() > MAX_URL_BYTES || href.is_some_and(|h| h.len() > MAX_URL_BYTES) {
            // As for any invalid base, keep styling and resolve against the
            // document address. Do not expand the oversized reference again.
            missing(&mut diagnostics, "", "base URL too long");
            document.set_base_url(document.url().clone());
        } else if let Some(href) = href
            && let Err(reason) = resource::resolve_reference(document.url(), href)
        {
            let length = href.len().saturating_add(reason.len());
            if length <= MAX_URL_BYTES {
                bytes += length as u64;
                missing(&mut diagnostics, href, reason);
            } else {
                diagnostics.missing_dropped += 1;
            }
            document.set_base_url(document.url().clone());
        }
        bytes += document.base_url().as_str().len() as u64;
        let (layout_viewport, viewport_scale) = viewport_meta::apply(&document, viewport);
        let session = DocumentSession {
            elements,
            measurements: Default::default(),
            document,
            sheets: Vec::new(),
            source_heights: Arc::default(),
            web_fonts: Arc::default(),
            images: Images::default(),
            inline_images: Arc::default(),
            svg_nodes: Vec::new(),
            backgrounds: Vec::new(),
            background_urls: Vec::new(),
            image_resources: HashMap::new(),
            loaded: loading::Loaded::default(),
            viewport: layout_viewport,
            host_viewport: viewport,
            viewport_scale,
            styles: StyleMap::default(),
            boxes: BoxTree::default(),
            fragments: FragmentTree {
                drop_cap_truncated: false,
                truncated: false,
                root: None,
                viewport: lhtml_layout::Size::default(),
                scroll_bars_hidden: false,
                scrollable: lhtml_layout::Size::default(),
                page_scroll: (0., 0.),
                canvas_background: lhtml_css::Rgba::TRANSPARENT,
                canvas_background_node: None,
                columns: Vec::new(),
                grids: HashMap::new(),
            },
            rendered: Rendered {
                display_list: DisplayList::new(Size::default()),
                document_size: Size::default(),
                diagnostics,
            },
            states: Default::default(),
            state_use: Default::default(),
            state_subjects: Default::default(),
            restyled: 0,
            laid_out: false,
            unlaid: None,
            absent: None,
            scroll_offsets: HashMap::new(),
            scroll_origins: HashMap::new(),
            page_scroll: (0., 0.),
            geometry: Default::default(),
            reading: Default::default(),
            scroll_focus: None,
            animation_ms: STILL,
            fade: None,
            frames: Vec::new(),
            frame_margins: nest.margins.clone(),
        };
        (session, bytes)
    }

    /// Hover, active and focus as the session's input last set them.
    pub fn states(&self) -> lhtml_css::ElementStates {
        self.states.clone()
    }

    /// What was typed into this password field. Only for a program that asks for a password on a page that it wrote
    /// itself: [`Session::reading_order`] never has it.
    pub fn password(&self, field: NodeId) -> Option<&str> {
        let control = self.elements.forms.controls.get(&field)?;
        matches!(control.kind, elements::forms::Kind::Text { password: true, .. }).then_some(control.value.as_str())
    }

    /// How many elements the last update restyled (0 when an input changed nothing a
    /// rule can see).
    pub fn restyled(&self) -> usize {
        self.restyled
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn styles(&self) -> &StyleMap {
        &self.styles
    }

    pub fn box_tree(&self) -> &BoxTree {
        &self.boxes
    }

    pub fn fragments(&self) -> &FragmentTree {
        &self.fragments
    }

    pub fn rendered(&self) -> &Rendered {
        &self.rendered
    }

    /// An element's border box after layout, in document coordinates (scroll offsets left
    /// out): its first box fragment's, `None` when it generated none. Each of a slide
    /// deck's sections is one page by it.
    pub fn border_box(&self, node: NodeId) -> Option<lhtml_display_list::Rect> {
        use lhtml_layout::{BoxFragment, Fragment};
        fn walk(list: &[Fragment], ox: f32, oy: f32, node: NodeId) -> Option<lhtml_layout::Rect> {
            list.iter().find_map(|f| match f {
                Fragment::Box(b) => in_box(b, ox, oy, node),
                Fragment::Line(l) => walk(&l.children, ox + l.rect.x, oy + l.rect.y, node),
                Fragment::Text(_) => None,
            })
        }
        fn in_box(b: &BoxFragment, ox: f32, oy: f32, node: NodeId) -> Option<lhtml_layout::Rect> {
            if b.node == Some(node) && !matches!(b.kind, lhtml_layout::FragmentKind::Placeholder(_)) {
                return Some(b.border_box().translate(ox, oy));
            }
            walk(&b.children, ox + b.content.x, oy + b.content.y, node)
        }
        let r = in_box(self.fragments.root.as_ref()?, 0.0, 0.0, node)?;
        Some(lhtml_display_list::Rect::new(r.x, r.y, r.width, r.height))
    }

    pub fn into_rendered(self) -> Rendered {
        self.rendered
    }

    /// The layout viewport: the host's, or the size its viewport meta resolved to when the
    /// host set [`Viewport::honor_viewport_meta`].
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// The viewport the host gave, before any viewport meta.
    pub fn host_viewport(&self) -> Viewport {
        self.host_viewport
    }

    /// The scale the host shows the layout viewport at: the viewport meta's resolved scale,
    /// or 1 when none applies.
    pub fn viewport_scale(&self) -> f32 {
        self.viewport_scale
    }

    /// A scroll container's scroll position (x, y) in CSS px; zero for any other element.
    pub fn scroll_offset(&self, node: NodeId) -> (f32, f32) {
        self.scroll_offsets.get(&node).copied().unwrap_or_default()
    }

    /// The lm-menu whose popup is open.
    pub fn open_menu(&self) -> Option<NodeId> {
        self.elements.open_menu()
    }

    /// An image the document loaded, by the URL in the display list's image table.
    pub fn image(&self, url: &str) -> Option<&Resource> {
        self.image_resources
            .get(url)
            .or_else(|| self.elements.permission_images.get(url))
            .or_else(|| {
                // an inline SVG drawn past its viewport names its reach after the resource's URL
                let (resource, fragment) = url.rsplit_once('#')?;
                lhtml_image::svg::parse_overflow_fragment(fragment)?;
                self.image_resources.get(resource)
            })
            .or_else(|| self.frames.iter().find_map(|f| f.session.image(url)))
    }

    /// The author's style sheets in cascade order, with whether each applies now.
    pub fn style_sheets(&self) -> Vec<(Arc<StyleSheet>, bool)> {
        let media = self.viewport.media();
        self.sheets
            .iter()
            .map(|e| (e.sheet.clone(), applies(e, &media)))
            .collect()
    }
}

fn applies(entry: &SheetEntry, media: &MediaContext) -> bool {
    entry.media.iter().all(|m| lhtml_css::media::evaluate(m, media))
}

/// The sheets that apply, in cascade order, and which `@import` of each loaded which of them
/// ([`lhtml_css::SheetUse::imports`]).
fn applied_sheets<'a>(sheets: &'a [SheetEntry], media: &MediaContext) -> Vec<(&'a SheetEntry, Vec<(usize, usize)>)> {
    let mut loaded: HashMap<&[usize], Vec<(usize, usize)>> = HashMap::new();
    let applied = sheets.iter().filter(|entry| applies(entry, media)).enumerate();
    applied
        .map(|(place, entry)| {
            // the sheet that imports it comes later, and applies too
            if let Some((&number, importer)) = entry.path.split_last()
                && !importer.is_empty()
            {
                loaded.entry(importer).or_default().push((number, place));
            }
            (entry, loaded.remove(entry.path.as_slice()).unwrap_or_default())
        })
        .collect()
}

/// The engine: it keeps a text system (its fonts) between documents.
pub struct Engine<T: TextSystem> {
    text: T,
    tree_limits: TreeLimits,
}

impl<T: TextSystem> std::fmt::Debug for Engine<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine").finish_non_exhaustive()
    }
}

#[cfg(feature = "system-fonts")]
impl Engine<lhtml_text::CosmicTextSystem> {
    /// An engine with the operating system's fonts (loading them takes a while: keep it).
    pub fn with_system_fonts() -> Self {
        Engine::new(lhtml_text::CosmicTextSystem::with_system_fonts())
    }
}

impl Engine<FixedTextSystem> {
    /// An engine whose every glyph is a 1em box: results that do not depend on fonts.
    pub fn with_fixed_font() -> Self {
        Engine::new(FixedTextSystem::new())
    }
}

impl<T: TextSystem> Engine<T> {
    pub fn new(text: T) -> Engine<T> {
        Engine {
            text,
            tree_limits: Default::default(),
        }
    }

    /// Set the parser's node and text budgets for subsequent loads.
    pub fn set_tree_limits(&mut self, limits: TreeLimits) {
        self.tree_limits = limits;
    }

    pub fn text(&self) -> &T {
        &self.text
    }

    pub fn text_mut(&mut self) -> &mut T {
        &mut self.text
    }

    pub fn into_text(self) -> T {
        self.text
    }
}

impl<T: TextSystem + Send> Engine<T> {
    /// Loads a document: parses it, fetches what it names through `resolver` (on the
    /// caller's thread), and renders it for `viewport` (styled, laid out and painted on the
    /// engine's own stack, [`on_engine_stack`]). `data:` URLs go to the resolver too, so its
    /// policy decides them; once [`MAX_LOAD_BYTES`] is spent the resolver is not asked again.
    pub fn load(
        &mut self,
        input: &DocumentInput,
        viewport: Viewport,
        resolver: &dyn ResourceResolver,
    ) -> Result<DocumentSession, RenderError> {
        let mut loading = self.begin_loading(input, viewport, &loading::ResolverPolicy, false, self.page())?;
        loop {
            loading.fetch_pending(resolver);
            if let Step::Done(session) = loading.step(self) {
                return Ok(*session);
            }
        }
    }

    /// Starts a load with the default, local-only policy. No retrieval takes place here.
    pub fn begin(&self, input: &DocumentInput, viewport: Viewport) -> Result<Loading<'static>, RenderError> {
        self.begin_with_policy(input, viewport, &resource::LocalOnly)
    }

    pub fn begin_with_policy<'p>(
        &self,
        input: &DocumentInput,
        viewport: Viewport,
        policy: &'p (dyn resource::ResourcePolicy + Sync),
    ) -> Result<Loading<'p>, RenderError> {
        self.begin_loading(input, viewport, policy, true, self.page())
    }

    /// Where a page's own document stands: in no frame, its budgets whole.
    fn page(&self) -> frames::Nest {
        frames::Nest::page(self.tree_limits)
    }

    /// `decode_data`: whether `data:` URLs are decoded inside the load (a host's load) or
    /// asked of the resolver (the synchronous load, whose resolver holds the policy).
    fn begin_loading<'p>(
        &self,
        input: &DocumentInput,
        viewport: Viewport,
        policy: &'p (dyn resource::ResourcePolicy + Sync),
        decode_data: bool,
        nest: frames::Nest,
    ) -> Result<Loading<'p>, RenderError> {
        if input.bytes.len() as u64 > resource::MAX_FILE_BYTES || input.base_url.as_str().len() > MAX_URL_BYTES {
            return Err(RenderError::DocumentTooLarge);
        }
        let essence = input
            .media_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if !matches!(
            essence.as_str(),
            "" | "text/html" | "application/xhtml+xml" | "application/xml" | "text/xml"
        ) {
            return Err(RenderError::UnsupportedMediaType(essence));
        }
        let parsed = lhtml_parse::parse(
            &input.bytes,
            &input.media_type,
            input.base_url.clone(),
            &ParseOptions {
                tree_limits: TreeLimits {
                    max_nodes: nest.nodes,
                    ..self.tree_limits
                },
                ..Default::default()
            },
        );
        let mut document = parsed.document;
        let diagnostics = Diagnostics {
            tree_limit: parsed.tree_limit,
            parse_errors: parsed.errors.len() + parsed.errors_dropped,
            encoding: parsed.encoding.name().to_string(),
            quirks_mode: format!("{:?}", document.quirks_mode()),
            ..Diagnostics::default()
        };
        document.attach_declarative_roots();
        let elements = elements::Elements::discover(&mut document);
        let bytes = input.bytes.len() as u64 + document.url().as_str().len() as u64;
        let (mut session, bytes) = DocumentSession::open(document, elements, viewport, diagnostics, bytes, &nest);
        // a fragment in the address names the first :target (HTML "scroll to the fragment")
        session.states.target = input
            .base_url
            .fragment()
            .and_then(|f| states::fragment_target(&session.document, f));
        Ok(Loading::new(
            session,
            policy,
            bytes,
            decode_data,
            nest,
            loading::Kept::default(),
        ))
    }

    /// The incremental relayout hook: renders a loaded document for a new viewport without parsing
    /// or fetching again. It restyles (media queries may change), rebuilds the boxes, relays out
    /// and repaints, on the engine's own stack.
    pub fn set_viewport<'s>(&mut self, session: &'s mut DocumentSession, viewport: Viewport) -> &'s Rendered {
        if session.host_viewport != viewport {
            let (layout, scale) = viewport_meta::apply(&session.document, viewport);
            // a new size closes an open menu
            let _ = session.elements.resized(
                &mut session.document,
                session.viewport.width != layout.width,
                session.viewport.height != layout.height,
            );
            session.host_viewport = viewport;
            session.viewport = layout;
            session.viewport_scale = scale;
            on_engine_stack(|| self.restyle_and_render(session));
        }
        &session.rendered
    }

    /// The host's scroll offset of the document, in CSS px (Xiu owns scrolling): an element's
    /// popup is kept inside the part of the document on screen. Call it after every scroll,
    /// by wheel, keyboard, scroll bar or link, before the input that follows. A new offset
    /// closes an open menu unless a finger is still down, and cancels a touch press, as a wheel
    /// does. An offset that is not finite is ignored. Only a closing lays out and paints; true when
    /// a menu closed.
    pub fn set_scroll(&mut self, session: &mut DocumentSession, x: f32, y: f32) -> bool {
        if !x.is_finite() || !y.is_finite() || session.elements.scroll == (x, y) {
            return false;
        }
        let finger = session.elements.finger_down();
        session.elements.scroll = (x, y);
        session.elements.cancel_press();
        !finger && self.close_menus(session)
    }

    /// Restore element scroll positions in CSS pixels, clamping to the current
    /// scroll ranges and repainting once. Non-scroll containers are ignored.
    pub fn set_element_scroll_offsets(&mut self, session: &mut DocumentSession, offsets: &[(NodeId, (f32, f32))]) {
        if !offsets.is_empty() {
            session.scroll_offsets.extend(offsets.iter().copied());
            on_engine_stack(|| self.paint_session(session));
        }
    }

    /// Closes an open menu; false when none was open.
    pub fn close_menus(&mut self, session: &mut DocumentSession) -> bool {
        let mut change = elements::input::Change::default();
        session.elements.close(&mut session.document, &mut change);
        if change.dirty.is_empty() {
            return false;
        }
        on_engine_stack(|| self.update_layout(session, &change.dirty));
        true
    }

    /// Shows the tab an address names, in this form (`#name` for a named
    /// lm-tabs' first tab, `#name/key` for another; the whole address decoded before it is
    /// split): what a host calls on load, Back and Forward. No [`elements::HostEvent`] is
    /// sent; false when no lm-tabs has that name or its tab is shown already.
    pub fn navigate(&mut self, session: &mut DocumentSession, address: &str) -> bool {
        let Some(node) = session.elements.navigate(&mut session.document, address) else {
            return false;
        };
        on_engine_stack(|| self.update_layout(session, &[node]));
        true
    }

    /// Follows a same-document fragment (`#id`): the element it names becomes the `:target`
    /// and the branches whose match changes are restyled. An unknown or empty fragment
    /// clears the target. True when a new frame was made.
    pub fn set_fragment(&mut self, session: &mut DocumentSession, fragment: &str) -> bool {
        let fragment = fragment.strip_prefix('#').unwrap_or(fragment);
        let before = session.states.clone();
        session.states.target = states::fragment_target(&session.document, fragment);
        session.restyled = 0;
        session.laid_out = false;
        if session.states.target != before.target {
            session.fade = states::fade_for(
                &session.document,
                session.states.target,
                session.host_viewport.reduced_motion || session.viewport.reduced_motion,
                session.animation_ms,
            );
        }
        let changed = states::dirty(
            &session.document,
            session.state_use,
            &session.state_subjects,
            &before,
            &session.states,
        );
        if changed.is_empty() {
            if session.fade.is_some() && session.states.target != before.target {
                on_engine_stack(|| self.paint_session(session));
                return true;
            }
            return false;
        }
        on_engine_stack(|| self.restyle_states(session, &changed));
        true
    }

    /// Shows the page as it is `t_ms` after it was loaded. True when a new frame was made.
    ///
    /// A loaded page is a still ([`STILL`]): animations that end have ended, with their fill modes,
    /// and one that never ends is at the start of a turn. A host with a clock starts it by giving
    /// a time here, 0 at the load; [`STILL`] stops it again. Any other time that is not finite is
    /// ignored.
    ///
    /// `opacity`, `filter` and `backdrop-filter` move with the time. Every other property in
    /// `@keyframes` has its value from them before the start and after the end, where the fill
    /// mode says so, and in a paused animation. While the animation runs it has one between two
    /// keyframes with the same value and on a step that is at a keyframe, and the style's own value
    /// elsewhere.
    pub fn set_animation_time(&mut self, session: &mut DocumentSession, t_ms: f32) -> bool {
        if !(t_ms.is_finite() || t_ms == STILL) || session.animation_ms == t_ms {
            return false;
        }
        let before = std::mem::replace(&mut session.animation_ms, t_ms);
        let mut drawn = false;
        for frame in &mut session.frames {
            drawn |= self.set_animation_time(&mut frame.session, t_ms);
        }
        let keyframes = Self::keyframes(session);
        let mut held = Vec::new();
        if !keyframes.is_empty() {
            for (node, styles) in Self::animated_styles(session) {
                let at = |now| -> Vec<_> { styles.iter().map(|s| s.held_animations(&keyframes, now)).collect() };
                drawn = true;
                if at(before) != at(t_ms) {
                    held.push(node);
                }
            }
        }
        drawn |= session.fade.is_some();
        if !held.is_empty() {
            on_engine_stack(|| self.restyle_states(session, &held));
        } else if drawn {
            on_engine_stack(|| self.paint_session(session));
        }
        drawn
    }

    /// The time animations were last sampled at, in ms, or [`STILL`].
    pub fn animation_time(session: &DocumentSession) -> f32 {
        session.animation_ms
    }

    /// The `@keyframes` rules in effect, by name.
    fn keyframes(session: &DocumentSession) -> KeyframesByName<'_> {
        let media = session.viewport.media();
        let sheets: Vec<_> = applied_sheets(&session.sheets, &media)
            .into_iter()
            .map(|(entry, imports)| lhtml_css::SheetUse {
                sheet: &entry.sheet,
                host: entry.shadow_host,
                imports,
            })
            .collect();
        lhtml_css::layers::keyframes_in_effect(session.document(), &sheets, &media)
    }

    /// The elements with an animation, on themselves or on what is generated in them, and the
    /// styles that have it.
    fn animated_styles(session: &DocumentSession) -> impl Iterator<Item = (NodeId, Vec<&lhtml_css::ComputedValues>)> {
        let doc = session.document();
        (0..doc.len()).filter_map(|i| doc.node_id(i)).filter_map(|n| {
            let s = &session.styles;
            let styles: Vec<_> = [s.get(n), s.before(n), s.after(n)]
                .into_iter()
                .flatten()
                .map(|style| &**style)
                .filter(|style| style.animations().next().is_some())
                .collect();
            (!styles.is_empty()).then_some((n, styles))
        })
    }

    /// The first clock time after `after_ms` at which some animated property on the page
    /// differs from its value at `after_ms`, never sooner than `after_ms + frame_ms` (the
    /// frame-rate cap). `None` when nothing animated changes again (no animation, all
    /// paused or finished, or keyframes that hold one value), and for a still: the host can stay
    /// idle. Step boundaries are found to within a millisecond, so a `steps()` blink repaints
    /// at its step and not on every frame.
    pub fn next_animation_change(session: &DocumentSession, after_ms: f32, frame_ms: f32) -> Option<f32> {
        if !after_ms.is_finite() || !frame_ms.is_finite() || frame_ms <= 0.0 {
            return None;
        }
        // a state switch still fading changes on every frame until it ends
        let fading = session
            .fade
            .filter(|f| after_ms < f.start_ms + states::FADE_MS)
            .map(|f| (after_ms + frame_ms).max(f.start_ms));
        let keyframed = Self::next_keyframe_change(session, after_ms, frame_ms);
        let framed = session
            .frames
            .iter()
            .map(|f| Self::next_animation_change(&f.session, after_ms, frame_ms));
        [fading, keyframed].into_iter().chain(framed).flatten().reduce(f32::min)
    }

    fn next_keyframe_change(session: &DocumentSession, after_ms: f32, frame_ms: f32) -> Option<f32> {
        let keyframes = Self::keyframes(session);
        if keyframes.is_empty() {
            return None;
        }
        let animated: Vec<_> = Self::animated_styles(session)
            .flat_map(|(_, styles)| styles)
            .filter(|style| style.animations().any(|a| keyframes.of(&a).is_some()))
            .collect();
        let at = |now: f32| -> Vec<_> {
            animated
                .iter()
                .map(|style| {
                    (
                        style.animated_opacity(&keyframes, now),
                        style.animated_filter(&keyframes, now),
                        style.animated_backdrop(&keyframes, now),
                        style.held_animations(&keyframes, now),
                    )
                })
                .collect()
        };
        let base = at(after_ms);
        let mut next = None;
        // Where one starts or ends, which may be many turns away.
        let mut edges: Vec<f32> = animated
            .iter()
            .flat_map(|style| style.animations())
            .flat_map(|a| [a.delay, a.delay + a.length()])
            .filter(|edge| edge.is_finite() && *edge > after_ms)
            .map(f32::ceil)
            .collect();
        edges.sort_by(f32::total_cmp);
        edges.dedup();
        if let Some(&edge) = edges.iter().find(|&&edge| at(edge) != base) {
            next = Some(edge.max(after_ms + frame_ms));
        }
        // one whole iteration (after any delay still to come) shows every value there is
        let span = animated
            .iter()
            .flat_map(|style| style.animations())
            .map(|a| (a.delay - after_ms).max(0.0) + a.duration.max(0.0))
            .fold(0.0f32, f32::max);
        let horizon = next.unwrap_or(f32::INFINITY).min(after_ms + span + frame_ms);
        let (mut lo, mut t) = (after_ms, after_ms + frame_ms);
        while t <= horizon {
            if at(t) != base {
                let mut hi = t;
                while hi - lo > 0.5 {
                    let mid = (lo + hi) / 2.0;
                    if at(mid) != base { hi = mid } else { lo = mid }
                }
                return Some(hi.ceil().max(after_ms + frame_ms));
            }
            lo = t;
            t += frame_ms;
        }
        next
    }

    /// Two-point SVG component tables in sRGB are affine colour operations.
    /// Only resolve local definitions with a single transfer primitive.
    fn component_transfer(doc: &Document, node: NodeId) -> Option<lhtml_css::properties::FilterFunction> {
        if doc.element(node)?.name.ns != lhtml_dom::Namespace::Svg
            || doc.attr(node, "color-interpolation-filters")? != "sRGB"
        {
            return None;
        }
        let mut primitives = doc.children(node).filter(|&n| doc.is_element(n));
        let primitive = primitives.next()?;
        if primitives.next().is_some() || doc.local_name(primitive)? != "feComponentTransfer" {
            return None;
        }
        let mut channels = [[0., 1.]; 3];
        for child in doc.children(primitive).filter(|&n| doc.is_element(n)) {
            let index = match doc.local_name(child)? {
                "feFuncR" => 0,
                "feFuncG" => 1,
                "feFuncB" => 2,
                _ => return None,
            };
            if doc.attr(child, "type")? != "table" {
                return None;
            }
            let mut values = doc
                .attr(child, "tableValues")?
                .split(|c: char| c.is_ascii_whitespace() || c == ',')
                .filter(|v| !v.is_empty());
            for endpoint in &mut channels[index] {
                *endpoint = values.next()?.parse::<f32>().ok()?;
                if !(0.0..=1.0).contains(endpoint) {
                    return None;
                }
            }
            if values.next().is_some() {
                return None;
            }
        }
        Some(lhtml_css::properties::FilterFunction::ComponentTransfer(channels))
    }

    /// Sample a paint-only copy so missing endpoints always use the cascaded
    /// value, even after seeking backwards or finishing a finite animation.
    fn animate(session: &DocumentSession) -> Option<FragmentTree> {
        let keyframes = Self::keyframes(session);
        let doc = session.document();
        let mut transfers = HashMap::new();
        for node in (0..doc.len()).filter_map(|i| doc.node_id(i)) {
            if doc.local_name(node) == Some("filter")
                && let Some(id) = doc.attr(node, "id")
                && let Some(operation) = Self::component_transfer(doc, node)
            {
                transfers.entry(id).or_insert(operation);
            }
        }
        let fade = session
            .fade
            .and_then(|f| states::fade_alpha(f, session.animation_ms).map(|a| (f.node, a)));
        if keyframes.is_empty() && transfers.is_empty() && fade.is_none() {
            return None;
        }
        let mut tree = session.fragments.clone();
        tree.swap_styles(&|style| {
            let now = session.animation_ms;
            let transfer = style
                .backdrop_filter
                .reference
                .as_deref()
                .and_then(|id| transfers.get(id));
            if transfer.is_none() && !style.animations().any(|a| keyframes.of(&a).is_some()) {
                return None;
            }
            let opacity = style.animated_opacity(&keyframes, now);
            let filter = style.animated_filter(&keyframes, now);
            let mut backdrop = style.animated_backdrop(&keyframes, now);
            if let Some(&operation) = transfer
                && backdrop == style.backdrop_filter.functions
            {
                backdrop = vec![operation];
            }
            if opacity == style.opacity && filter == style.filter && backdrop == style.backdrop_filter.functions {
                return None;
            }
            let mut new = (**style).clone();
            new.opacity = opacity;
            new.filter = filter;
            new.backdrop_filter.functions = backdrop;
            Some(Arc::new(new))
        });
        if let Some((node, alpha)) = fade {
            states::apply_fade(&mut tree, node, alpha);
        }
        Some(tree)
    }

    fn restyle_and_render(&mut self, session: &mut DocumentSession) {
        self.update_layout(session, &[]);
    }

    /// Apply a typed host update. Theme variables are document-wide. Other controls
    /// invalidate their own branch and re-place subsequent blocks in normal flow.
    pub fn set_element_data(
        &mut self,
        session: &mut DocumentSession,
        node: NodeId,
        data: elements::ElementData,
    ) -> bool {
        let theme = matches!(data, elements::ElementData::Theme(_));
        if !session.elements.set(&mut session.document, node, data) {
            return false;
        }
        on_engine_stack(|| self.update_layout(session, if theme { &[] } else { std::slice::from_ref(&node) }));
        true
    }

    /// Route a document-space input event. Host actions run on the caller's thread.
    /// Hover, active and focus are tracked here; a change restyles only the elements whose
    /// state pseudo-classes match differently. True when a new frame was made.
    pub fn input(
        &mut self,
        session: &mut DocumentSession,
        event: elements::Input,
        mut host: impl FnMut(elements::HostEvent),
    ) -> bool {
        use elements::{HostEvent, Input, Key};
        let mut event = event;
        // Scroll containers take a wheel first, innermost first (css-overscroll-1 §3); the document
        // gets what is left.
        let mut scrolled = Vec::new();
        let mut swallow = false;
        let mut frame_scrolled = false;
        match event {
            Input::Wheel { x, y, dx, dy } if [x, y, dx, dy].iter().all(|v| v.is_finite()) => {
                let (chain, at) = session.frames_at(x, y);
                let (mut dx, mut dy) = (dx, dy);
                let given = dx != 0. || dy != 0.;
                if let Some(inner) = chain.last() {
                    session.scroll_focus = Some(inner.node);
                    let node = inner.node;
                    ((dx, dy), frame_scrolled) = on_engine_stack(|| self.wheel_frame(session, node, at, (dx, dy)));
                }
                let (moved, (lx, ly)) = scroll::scroll_chain(&chain, &mut session.scroll_offsets, dx, dy);
                swallow = lx == 0. && ly == 0. && given;
                event = Input::Wheel { x, y, dx: lx, dy: ly };
                scrolled = moved;
            }
            Input::Pointer { x, y, .. } if x.is_finite() && y.is_finite() => {
                session.scroll_focus = session.frames_at(x, y).0.last().map(|f| f.node);
            }
            Input::Key(key @ (Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End))
                if session.elements.focus.is_none() =>
            {
                if let Some(target) = session.scroll_focus {
                    let chain = scroll::frames_to(&session.fragments, target);
                    if let Some(inner) = chain.last() {
                        let page = inner.port.1 * scroll::PAGE;
                        let dy = match key {
                            Key::Up => -scroll::LINE,
                            Key::Down => scroll::LINE,
                            Key::PageUp => -page,
                            Key::PageDown => page,
                            Key::Home => -inner.offset.1,
                            _ => inner.range.1 - inner.offset.1,
                        };
                        let (moved, _) = scroll::scroll_chain(&chain, &mut session.scroll_offsets, 0., dy);
                        scrolled = moved;
                    }
                }
            }
            _ => {}
        }
        if !matches!(
            event,
            Input::PointerMove { .. } | Input::PointerLeave | Input::PointerUp { .. } | Input::Hold { .. }
        ) {
            session.elements.forms.reveal.clear();
        }
        if let Some((list, dy)) = session.elements.bar_scroll(&session.document, &event) {
            let chain = scroll::frames_to(&session.fragments, list);
            let own = &chain[chain.len().saturating_sub(1)..];
            scrolled = scroll::scroll_chain(own, &mut session.scroll_offsets, 0., dy).0;
        }
        if matches!(event, Input::Key(Key::PageUp | Key::PageDown)) {
            session.elements.measure_page(&session.document, &session.fragments);
        }
        if frame_scrolled || !scrolled.is_empty() {
            on_engine_stack(|| self.paint_session(session));
        }
        for &(node, dx, dy) in &scrolled {
            host(HostEvent::Scroll {
                target: Some(node),
                dx,
                dy,
            });
        }
        let focus = session.elements.focus;
        let before = session.states.clone();
        session.restyled = 0;
        session.laid_out = false;
        let change = session.elements.input(
            &mut session.document,
            &session.rendered.display_list.accessibility,
            event.clone(),
        );
        if event.finite() {
            states::track(session, event, focus);
        }
        let mut changed = states::dirty(
            &session.document,
            session.state_use,
            &session.state_subjects,
            &before,
            &session.states,
        );
        // Only ellipsized editors need new line fragments when focus changes.
        let mut editing_changed = false;
        if before.focus != session.states.focus {
            for n in [before.focus, session.states.focus].into_iter().flatten() {
                if session
                    .elements
                    .forms
                    .controls
                    .get(&n)
                    .is_some_and(|c| matches!(c.kind, elements::forms::Kind::Text { .. }))
                    && session
                        .styles
                        .get(n)
                        .is_some_and(|s| s.text_overflow.marker().is_some())
                {
                    editing_changed = true;
                    if !changed.contains(&n) {
                        changed.push(n);
                    }
                }
            }
        }
        let frame = if editing_changed || !change.dirty.is_empty() {
            changed.extend(&change.dirty);
            on_engine_stack(|| self.update_layout(session, &changed));
            true
        } else if !changed.is_empty() {
            on_engine_stack(|| self.restyle_states(session, &changed));
            true
        } else if session.elements.focus != focus {
            on_engine_stack(|| self.paint_session(session));
            true
        } else {
            false
        };
        if let Some(event) = change.event
            && !(swallow && matches!(event, HostEvent::Scroll { .. }))
        {
            host(event)
        }
        frame || frame_scrolled || !scrolled.is_empty()
    }

    /// The stylist for the session's sheets, media and states.
    fn stylist(&mut self, session: &DocumentSession) -> Stylist {
        let media = session.viewport.media();
        let mut stylist = Stylist::new(media);
        let mut states = session.states.clone();
        if !session.elements.forms.is_empty() {
            states.forms = Some(Arc::new(session.elements.forms.states(&session.document)));
        }
        stylist.set_states(states);
        stylist.set_animation_time(session.animation_ms);
        stylist.set_inline_images(session.inline_images.clone());
        stylist.set_source_heights(session.source_heights.clone());
        if !session.elements.is_empty() {
            stylist.add_stylesheet(Arc::new(StyleSheet::parse(
                elements::UA,
                Origin::UserAgent,
                None,
                session.document.quirks_mode(),
            )));
        }
        if !session.frame_margins.is_empty() {
            // under the body's own attributes, which are author presentational hints
            stylist.add_stylesheet(Arc::new(StyleSheet::parse(
                &session.frame_margins,
                Origin::UserAgent,
                None,
                session.document.quirks_mode(),
            )));
        }
        // the first of the author's, so the places of the imported ones are the stylist's
        for (entry, imports) in applied_sheets(&session.sheets, &media) {
            stylist.add_importing_stylesheet(entry.sheet.clone(), entry.shadow_host, imports);
        }
        if !session.elements.theme_css.is_empty() {
            stylist.add_stylesheet(Arc::new(StyleSheet::parse(
                &session.elements.theme_css,
                Origin::Author,
                None,
                session.document.quirks_mode(),
            )));
        }
        // the last rule defined wins a tie, so it comes first
        let web_fonts: Vec<_> = session.web_fonts.values().rev().cloned().collect();
        self.text.set_web_fonts(&web_fonts);
        self.text
            .set_font_substitutes(&mut stylist.author_sheets().iter().flat_map(|sheet| {
                sheet.font_sources.iter().map(|(name, _)| (name.as_str(), None)).chain(
                    sheet
                        .local_fonts
                        .iter()
                        .map(|(name, locals)| (name.as_str(), Some(locals.as_slice()))),
                )
            }));
        stylist
    }

    /// Whether a rule matches across siblings (or `:has`), so one branch's change can
    /// restyle another.
    fn crosses_subtree(stylist: &Stylist) -> bool {
        stylist.author_sheets().iter().any(|sheet| {
            let mut rules = Vec::new();
            sheet.effective_rules(stylist.media(), &mut rules);
            rules.iter().any(|r| r.selectors.iter().any(|s| s.crosses_subtree()))
        })
    }

    /// Restyles the branches whose state pseudo-classes match differently. When only
    /// values painting reads changed, the boxes and fragments keep their places and take
    /// the new styles, and the page is only repainted; otherwise it is laid out again.
    fn restyle_states(&mut self, session: &mut DocumentSession, changed: &[NodeId]) {
        let stylist = self.stylist(session);
        session.absent = None;
        if Self::crosses_subtree(&stylist) {
            return self.update_layout(session, changed);
        }
        let doc = &session.document;
        let mut old = Vec::new();
        for &root in changed {
            for n in std::iter::once(root)
                .chain(doc.shadow_including_descendants(root))
                .filter(|&n| doc.is_element(n))
            {
                let s = &session.styles;
                old.push((
                    n,
                    (s.base_select(n), s.in_base_list(n), s.appearance_none(n)),
                    [
                        s.get(n),
                        s.before(n),
                        s.after(n),
                        s.first_line(n),
                        s.picker_icon(n),
                        s.interest_button(n),
                    ]
                    .map(|v| v.cloned()),
                ));
            }
        }
        let mut font_metrics = |style: &lhtml_css::ComputedValues| {
            let metrics = self
                .text
                .match_font(&lhtml_layout::font_query(style))
                .and_then(|face| self.text.metrics(face));
            lhtml_layout::font_unit_metrics(style, metrics)
        };
        for &n in changed {
            stylist.style_subtree_with_metrics(doc, n, &mut session.styles, &mut font_metrics);
        }
        session.restyled = old.len();
        let canvas = [doc.document_element(), doc.body()];
        let mut swaps = HashMap::new();
        let mut paint_only = true;
        for (n, appearance, before) in &old {
            let s = &session.styles;
            // Regenerate local icon images when a control or its ancestors restyle.
            paint_only &= s.permission_icon(*n).is_none();
            paint_only &= *appearance == (s.base_select(*n), s.in_base_list(*n), s.appearance_none(*n));
            let after = [
                s.get(*n),
                s.before(*n),
                s.after(*n),
                s.first_line(*n),
                s.picker_icon(*n),
                s.interest_button(*n),
            ];
            for (old, new) in before.iter().zip(after) {
                match (old, new) {
                    (None, None) => {}
                    (Some(a), Some(b)) if Arc::ptr_eq(a, b) || **a == **b => {}
                    // the canvas takes the root's or body's background; a first letter
                    // is its own box
                    (Some(a), Some(b))
                        if !canvas.contains(&Some(*n))
                            && !s.has_first_letter(*n)
                            && paints_only(a, b)
                            // an inline SVG is a picture that has its `currentColor` in it
                            && (a.color == b.color
                                || doc.element(*n).is_none_or(|e| e.name.ns != lhtml_dom::Namespace::Svg)) =>
                    {
                        swaps.insert(Arc::as_ptr(a), b.clone());
                    }
                    _ => paint_only = false,
                }
            }
        }
        // a zoomed tree and fitted text hold scaled copies of the styles: none swaps by identity
        if !paint_only || session.boxes.zoomed() || session.boxes.fits_text() {
            // the same elements again, with their boxes
            session.restyled = 0;
            return self.update_layout(session, changed);
        }
        let swap = |style: &Arc<lhtml_css::ComputedValues>| swaps.get(&Arc::as_ptr(style)).cloned();
        let extra = session.boxes.swap_styles(&swap);
        let swap = |style: &Arc<lhtml_css::ComputedValues>| {
            swap(style).or_else(|| {
                extra
                    .iter()
                    .find(|(old, _)| Arc::ptr_eq(old, style))
                    .map(|(_, new)| new.clone())
            })
        };
        session.fragments.swap_styles(&swap);
        self.paint_session(session);
    }

    fn update_layout(&mut self, session: &mut DocumentSession, changed: &[NodeId]) {
        self.lay_out(session, changed);
        self.laid_out(session);
    }

    /// Lays out what [`style`](Self::style) has styled, if anything.
    pub(crate) fn finish_layout(&mut self, session: &mut DocumentSession) {
        if let Some(changed) = session.unlaid.take() {
            on_engine_stack(|| {
                self.place(session, &changed);
                self.laid_out(session);
            });
        }
    }

    /// What follows every layout: marks that depend on it, and drawing.
    fn laid_out(&mut self, session: &mut DocumentSession) {
        // css-overflow-5 §3.3: which markers are current depends on the positions and the
        // scroll offsets layout just gave; styling sees them on a second pass, once.
        scroll::apply(
            &mut session.fragments,
            &mut session.scroll_offsets,
            &mut session.scroll_origins,
        );
        let scroll = markers::scroll_states(&session.document, &session.styles, &session.fragments);
        if scroll != session.states.scroll {
            session.states.scroll = scroll;
            self.lay_out(session, &[]);
        }
        let (doc, tree) = (&session.document, &session.fragments);
        session.elements.reveal(doc, tree, &mut session.scroll_offsets);
        self.paint_session(session);
    }

    fn lay_out(&mut self, session: &mut DocumentSession, changed: &[NodeId]) {
        let unlaid = session.unlaid.take().is_some();
        let changed = self.style(session, changed);
        self.place(session, if unlaid { &[] } else { &changed });
    }

    /// The styles with those of pseudo-elements that make no box.
    pub(crate) fn absent_styles<'s>(&mut self, session: &'s mut DocumentSession) -> &'s StyleMap {
        if session.absent.is_none() {
            let mut stylist = self.stylist(session);
            stylist.style_absent_pseudo_elements();
            let mut styles = StyleMap::default();
            let metrics = &mut |style: &lhtml_css::ComputedValues| self.font_units(style);
            stylist.style_subtree_with_metrics(&session.document, NodeId::DOCUMENT, &mut styles, metrics);
            session.absent = Some(Box::new(styles));
        }
        session.absent.as_ref().expect("made above")
    }

    fn font_units(&mut self, style: &lhtml_css::ComputedValues) -> lhtml_css::values::FontUnitMetrics {
        let metrics = self
            .text
            .match_font(&lhtml_layout::font_query(style))
            .and_then(|face| self.text.metrics(face));
        lhtml_layout::font_unit_metrics(style, metrics)
    }

    /// Styles the changed branches, or all of the page when there are none or a rule reaches past
    /// them. The answer is what was styled.
    fn style(&mut self, session: &mut DocumentSession, changed: &[NodeId]) -> Vec<NodeId> {
        let stylist = self.stylist(session);
        (session.state_use, session.state_subjects) = stylist.state_use();
        session.absent = None;
        // An ancestor or sibling may match differently even when the host
        // changed just one control. Rebuild layout too, so no stale fragments
        // survive a nonlocal restyle.
        let changed = if !changed.is_empty() && Self::crosses_subtree(&stylist) {
            &[][..]
        } else {
            changed
        };
        let mut font_metrics = |style: &lhtml_css::ComputedValues| self.font_units(style);
        if changed.is_empty() {
            session.restyled = session
                .document
                .descendants(NodeId::DOCUMENT)
                .filter(|&n| session.document.is_element(n))
                .count();
            session.styles = StyleMap::default();
            stylist.style_subtree_with_metrics(
                &session.document,
                NodeId::DOCUMENT,
                &mut session.styles,
                &mut font_metrics,
            );
        } else {
            for &n in changed {
                let doc = &session.document;
                session.restyled += std::iter::once(n)
                    .chain(doc.descendants(n))
                    .filter(|&e| doc.is_element(e))
                    .count();
                stylist.style_subtree_with_metrics(&session.document, n, &mut session.styles, &mut font_metrics);
            }
        }
        changed.to_vec()
    }

    /// Makes the boxes and fragments of the changed branches, or of all of the page when there
    /// are none, from its styles.
    fn place(&mut self, session: &mut DocumentSession, changed: &[NodeId]) {
        session.laid_out = true;
        let mut dirty = std::collections::HashSet::new();
        for &n in changed {
            dirty.insert(n);
            dirty.extend(session.document.ancestors(n));
            dirty.extend(session.document.descendants(n));
        }
        let mut font_metrics = |style: &lhtml_css::ComputedValues| self.font_units(style);
        loading::project_images(session);
        session.elements.style_permissions(&session.styles);
        let sizes = Sizes {
            focus: session.states.focus,
            backgrounds: &session.backgrounds,
            images: &session.images,
            elements: &session.elements,
            document: &session.document,
        };
        if changed.is_empty()
            || !changed.iter().all(|&node| {
                session.boxes.rebuild_contents_with_metrics(
                    &session.document,
                    &session.styles,
                    &sizes,
                    node,
                    &mut font_metrics,
                )
            })
        {
            session.boxes = build_box_tree_with_metrics(&session.document, &session.styles, &sizes, font_metrics);
        }
        let viewport = lhtml_layout::Viewport {
            width: session.viewport.width,
            height: session.viewport.height,
        };
        session.fragments = if session.elements.is_empty() {
            layout(&session.boxes, viewport, &mut self.text)
        } else {
            lhtml_layout::layout_changed(
                &session.boxes,
                viewport,
                &mut self.text,
                &mut session.measurements,
                (!changed.is_empty()).then_some((&mut session.fragments, &dirty)),
            )
        };
        self.place_frames(session);
    }

    fn paint_session(&mut self, session: &mut DocumentSession) {
        scroll::apply(
            &mut session.fragments,
            &mut session.scroll_offsets,
            &mut session.scroll_origins,
        );
        let range = session.fragments.page_range();
        session.page_scroll.0 = session.page_scroll.0.min(range.width);
        session.page_scroll.1 = session.page_scroll.1.min(range.height);
        session.fragments.page_scroll = session.page_scroll;
        session.fragments.scroll_bars_hidden = session.host_viewport.hide_scroll_bars;
        session.geometry = Default::default();
        session.reading = Default::default();
        let mut animated = Self::animate(session);
        let (mut display_list, limits) = elements::paint(
            &mut session.elements,
            &session.styles,
            animated.as_mut().unwrap_or(&mut session.fragments),
            &self.text,
            &session.backgrounds,
        );
        session.rendered.diagnostics.limits = limits.iter().map(|l| format!("{l:?}")).collect();
        if session.styles.selectors_truncated() {
            session.rendered.diagnostics.limits.push("SelectorsTruncated".into());
        }
        if session.fragments.drop_cap_truncated {
            session
                .rendered
                .diagnostics
                .limits
                .push("FloatedFirstLetterTruncated".into());
        }
        if session.fragments.truncated {
            session.rendered.diagnostics.limits.push("LayoutTruncated".into());
        }
        if frames::compose(session, &mut display_list) {
            session.rendered.diagnostics.limits.push("FramesLeftOut".into());
        }
        for frame in &session.frames {
            for limit in &frame.session.rendered.diagnostics.limits {
                if !session.rendered.diagnostics.limits.contains(limit) {
                    session.rendered.diagnostics.limits.push(limit.clone());
                }
            }
        }
        session.rendered.document_size = display_list.size;
        session.rendered.display_list = display_list;
    }
}

/// Renders a document in one call. With the `system-fonts` feature (the default) it loads
/// the operating system's fonts each time: keep an [`Engine`] to render more than once.
pub fn render(
    input: &DocumentInput,
    viewport: Viewport,
    resolver: &dyn ResourceResolver,
) -> Result<Rendered, RenderError> {
    #[cfg(feature = "system-fonts")]
    let mut engine = Engine::with_system_fonts();
    #[cfg(not(feature = "system-fonts"))]
    let mut engine = Engine::with_fixed_font();
    Ok(engine.load(input, viewport, resolver)?.into_rendered())
}

fn missing(diagnostics: &mut Diagnostics, url: impl Into<String>, reason: impl Into<String>) {
    if diagnostics.missing.len() >= MAX_MISSING {
        diagnostics.missing_dropped += 1;
        return;
    }
    let (url, reason) = (url.into(), reason.into());
    log::debug!("not used: {url}: {reason}");
    diagnostics.missing.push(Missing { url, reason });
}

type SheetEncoding = &'static encoding_rs::Encoding;

fn encoding_label(label: &str) -> Option<SheetEncoding> {
    encoding_rs::Encoding::for_label(label.as_bytes())
}

// CSS Syntax 3 §3.2. The declaration is a byte signature, before tokenization.
fn css_charset(bytes: &[u8]) -> Option<SheetEncoding> {
    let rest = bytes[..bytes.len().min(1024)].strip_prefix(b"@charset \"")?;
    let end = rest.iter().position(|&b| b == b'"')?;
    if rest.get(end + 1) != Some(&b';') {
        return None;
    }
    let encoding = encoding_rs::Encoding::for_label(&rest[..end])?;
    Some(
        if encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE {
            encoding_rs::UTF_8
        } else {
            encoding
        },
    )
}
