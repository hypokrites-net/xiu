//! One local document session. The engine keeps at most 64 MiB per file and admits
//! 256 MiB of source/reply bytes per load. Separate host-side budgets cover the
//! decoded RGBA images (64 MiB) and the font/image lookup tables (8 MiB).
mod clock;
mod files;
mod glide;
pub(crate) mod input;
pub(crate) mod loading;
pub(crate) mod own;
#[cfg(test)]
pub(crate) mod page_set;
mod places;
pub(crate) mod reading;
mod select;
pub(crate) mod web;
pub(crate) use glide::Bar;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::{collections::HashMap, path::Path};

use lhtml_engine::{
    DocumentInput, DocumentSession, Engine, Viewport,
    display_list::{
        Color, DisplayList, Fingerprint, FontDescriptor, FontSource, FontStyle as ListStyle,
        FormatVersion, ImageDescriptor, ImageIndex, MAX_VARIATIONS, Rect,
    },
};
use lhtml_image::{BuiltinDecoder, ImageFormat};
use lhtml_resource::{MemoryResolver, Resource, ResourceResolver};
use lhtml_text::{
    CosmicTextSystem, Direction, Family, FontId, FontQuery, FontStyle, FontSynthesis,
    FontVariation, GlyphContent, GlyphRasterizer, ShapeRequest, TextSystem,
};
use read_fonts::TableProvider;
use xiu_render::page::{
    ImageSource, PageGlyph, PageRasterizer, PageSource, Rgba8Image,
    glyphs::{Bitmap, Glyph, GlyphKey, Kind},
};

const IMAGE_BYTES: usize = 64 << 20;
const INDEX_BYTES: usize = 8 << 20;

const PAGE_STOPPED: &str = "the HTML page stopped";
const INVALID_LIST: &str = "Cannot display this page. Invalid display list.";
const UNKNOWN_LIST: &str = "Cannot display this page. Unknown display list version.";

/// Of a page that is a still, until a host says that it may move.
pub(crate) fn viewport(width: f32, height: f32, scale: f32) -> Viewport {
    Viewport {
        device_pixel_ratio: scale,
        reduced_motion: true,
        ..Viewport::new(width, height)
    }
}

// Never continue using a session which unwound. The engine propagates its
// worker's panic back to the caller, so this covers both stacks.
fn attempt<R>(work: impl FnOnce() -> R) -> Result<R, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
        .map_err(|_| PAGE_STOPPED.to_owned())
}

pub(crate) type Shared = Arc<Mutex<dyn input::Interactive>>;

fn system_page(path: &Path) -> Result<LocalPage<CosmicTextSystem>, String> {
    let _time = xiu_core::timed::Timed::new("load HTML page and fonts");
    LocalPage::load(
        path,
        attempt(Engine::with_system_fonts)?,
        CosmicTextSystem::font_file,
    )
}

pub(crate) fn load(path: &Path) -> Result<Box<dyn PageSource>, String> {
    // For a snapshot, which has no window and reads no preferences: nobody has named a site.
    if path.to_str().is_some_and(|p| p.starts_with("https://")) {
        return Err("a snapshot shows no page of the web".into());
    }
    Ok(Box::new(system_page(path)?))
}

struct LocalPage<T: TextSystem> {
    revision: u64,
    navigation: input::Navigation,
    selection: Option<select::Selection>,
    widths: select::Widths,
    /// The list with the selection in it and the outline of what has the focus where that is seen,
    /// drawn in place of the session's.
    painted: Option<DisplayList>,
    /// What an input method has in the focused field and has not committed.
    composed: String,
    strict: bool,
    /// Xiu wrote it, so its buttons are the window's.
    own: bool,
    /// Where a page of the web came from, also when Xiu wrote in its place why it is not shown. A page from a file has
    /// none, and so no way to the web.
    site: Option<web::Site>,
    origin: [f32; 2],
    /// Where the page is going, while it is on the way.
    way: Option<glide::Way>,
    /// Whether it lets the window show a scroll bar, and whether somebody has hold of that.
    bar: bool,
    bar_held: bool,
    places: places::Places,
    clock: clock::Clock,
    session: DocumentSession,
    fonts: Fonts<T>,
    images: Images,
    decode: Decode,
}

fn check_list(list: &DisplayList, limited: bool) -> Result<(), &'static str> {
    if !FormatVersion::CURRENT.reads(list.version) {
        return Err(UNKNOWN_LIST);
    }
    // Reject as well any partial list emitted after a limit was reached.
    if limited || list.validate().is_err() {
        return Err(INVALID_LIST);
    }
    // Validation bounds both lengths before multiplication. Reserve room for
    // the decoded map (including slack), coordinates and one face's colour IDs.
    let indexes = list.fonts.len()
        * (size_of::<(usize, Option<Instance>)>() + MAX_VARIATIONS * size_of::<i16>())
        + list.images.len() * size_of::<Option<ImageKey>>()
        + lhtml_engine::MAX_IMAGES * 4 * size_of::<(ImageKey, Option<Rgba8Image>)>()
        + (1 << 17);
    if indexes > INDEX_BYTES {
        return Err("Page resource tables exceed 8 MiB.");
    }
    Ok(())
}

impl<T: TextSystem + GlyphRasterizer + Send> LocalPage<T> {
    fn load(path: &Path, engine: Engine<T>, font_file: FontFile<T>) -> Result<Self, String> {
        attempt(|| Self::open(path, engine, font_file))?
    }

    fn open(path: &Path, mut engine: Engine<T>, font_file: FontFile<T>) -> Result<Self, String> {
        let (files, url, size) = files::PageFiles::open(path)?;
        let (input, resolver) = files.document(url, size)?;
        let session = engine
            .load(&input, viewport(960., 540., 1.), &resolver)
            .map_err(|e| e.to_string())?;
        Self::from_session(session, engine, font_file, false)
    }

    fn from_session(
        session: DocumentSession,
        engine: Engine<T>,
        font_file: FontFile<T>,
        strict: bool,
    ) -> Result<Self, String> {
        let mut page = Self {
            revision: 0,
            navigation: input::Navigation::default(),
            selection: None,
            widths: select::Widths::default(),
            painted: None,
            composed: String::new(),
            strict,
            own: false,
            site: None,
            origin: [0.; 2],
            way: None,
            bar: false,
            bar_held: false,
            places: places::Places::default(),
            clock: clock::Clock::default(),
            session,
            fonts: Fonts {
                engine,
                mapped: Vec::new(),
                font_file,
                last_color_face: None,
                failed: false,
            },
            images: Images::default(),
            decode: decode_image,
        };
        page.sync_tables()?;
        Ok(page)
    }

    fn sync_tables(&mut self) -> Result<(), String> {
        let rendered = self.session.rendered();
        if let Err(reason) = check_list(
            &rendered.display_list,
            !rendered.diagnostics.limits.is_empty(),
        ) {
            if self.strict {
                return Err(reason.into());
            }
            self.show_error(reason)?;
        }
        self.ask_bar();
        let list = &self.session.rendered().display_list;
        self.fonts.last_color_face = None;
        self.fonts.mapped = Vec::new();
        self.fonts.mapped = list
            .fonts
            .iter()
            .map(|face| {
                // The descriptor is lent from this exact font table until relayout. Its
                // address is just a lookup key, never dereferenced or held across layouts.
                (
                    std::ptr::from_ref(face).addr(),
                    match_face(self.fonts.engine.text_mut(), self.fonts.font_file, face),
                )
            })
            .collect();
        self.images.update(&self.session, IMAGE_BYTES, self.decode);
        let list = &self.session.rendered().display_list;
        if self.selection.as_ref().is_some_and(|s| !s.holds(list)) {
            self.selection = None;
        }
        self.widths.clear();
        self.clock.forget();
        self.find_fixed();
        self.find_moved();
        self.paint_selection();
        Ok(())
    }

    /// Puts the selection into the list that is drawn. The faces are looked up by where they are
    /// in that list, so they are found there from now on.
    fn paint_selection(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        if self.selection.is_some() {
            self.measure();
        }
        let list = &self.session.rendered().display_list;
        let painted = |s: &select::Selection| s.painted(list, &self.widths);
        self.painted = self.selection.as_ref().and_then(painted);
        self.hold_outline();
        self.paint_fields();
        let list = &self.session.rendered().display_list;
        let faces = &self.painted.as_ref().unwrap_or(list).fonts;
        self.fonts.bind_faces(faces);
    }

    fn measure(&mut self) {
        let text = self.fonts.engine.text_mut();
        let list = &self.session.rendered().display_list;
        self.widths.measure(list, |face, size, last| {
            let request = ShapeRequest {
                text: last,
                font: &query(face),
                size,
                direction: Direction::Ltr,
                script: None,
                language: None,
                features: &[],
                letter_spacing: 0.,
                context: [""; 2],
                size_adjust: None,
            };
            text.shape(&request).width
        });
    }

    // Only host literals, with no author styles or resources. Check the
    // replacement too, without ever recursively trying another error page.
    fn show_error(&mut self, reason: &'static str) -> Result<(), String> {
        let input = DocumentInput::html(reason, self.session.document().url().clone());
        self.session = self
            .fonts
            .engine
            .load(&input, self.session.viewport(), &MemoryResolver::new())
            .map_err(|_| reason)?;
        let rendered = self.session.rendered();
        check_list(
            &rendered.display_list,
            !rendered.diagnostics.limits.is_empty(),
        )?;
        Ok(())
    }

    fn repaint(
        &mut self,
        change: impl FnOnce(&mut Engine<T>, &mut DocumentSession) -> bool,
    ) -> Result<(), String> {
        if self.failed() {
            return Err(PAGE_STOPPED.into());
        }
        let result = attempt(|| {
            if change(&mut self.fonts.engine, &mut self.session) {
                self.sync_tables()?;
            }
            Ok(())
        })
        .and_then(|r| r);
        self.fonts.failed = result.is_err();
        result
    }
}

impl<T: TextSystem + GlyphRasterizer + Send> PageSource for LocalPage<T> {
    fn paint_revision(&self) -> Option<u64> {
        Some(self.revision)
    }

    fn failed(&self) -> bool {
        self.fonts.failed
    }

    fn layout(&mut self, [width, height]: [f32; 2], scale: f32) -> Result<(), String> {
        let mut viewport = viewport(width, height, scale);
        viewport.reduced_motion = self.session.viewport().reduced_motion;
        self.repaint(|engine, session| {
            if session.viewport() == viewport {
                return false;
            }
            engine.set_viewport(session, viewport);
            true
        })?;
        self.pan(self.origin);
        if self.failed() {
            Err(PAGE_STOPPED.into())
        } else {
            Ok(())
        }
    }

    fn origin(&self) -> Option<[f32; 2]> {
        Some(self.origin)
    }
    fn document_size(&self) -> [f32; 2] {
        let size = self.session.rendered().document_size;
        [size.width, size.height]
    }

    fn set_scroll(&mut self, [x, y]: [f32; 2]) {
        self.origin = [x, y];
        if let Err(why) = self.repaint(|engine, session| engine.set_scroll(session, x, y)) {
            log::warn!("{why}");
        }
        self.find_moved();
    }

    fn thumb(&self) -> Option<(Rect, Color)> {
        let bar = self.bar_now()?;
        Some((bar.thumb, glide::Bar::colour(self.bar_held)))
    }

    fn parts(&mut self) -> (&DisplayList, &mut dyn PageRasterizer, &mut dyn ImageSource) {
        let list = &self.session.rendered().display_list;
        (
            self.painted.as_ref().unwrap_or(list),
            &mut self.fonts,
            &mut self.images,
        )
    }
}

type Decode = fn(&[u8], &ImageDescriptor, usize) -> Option<Rgba8Image>;

fn decode_image(bytes: &[u8], desc: &ImageDescriptor, allowance: usize) -> Option<Rgba8Image> {
    let decoder = BuiltinDecoder {
        max_pixels: (allowance / 4) as u64,
    };
    let img = decoder
        .decode_at(bytes, desc.width, desc.height, &desc.url)
        .ok()?;
    (img.pixels.len() == allowance).then_some(Rgba8Image {
        width: img.width,
        height: img.height,
        pixels: img.pixels,
    })
}

/// The file, and for an SVG also the size and the part of it: each is a picture of its own.
type ImageKey = (Fingerprint, Option<(u32, u32, Box<str>)>);

fn image_key(desc: &ImageDescriptor, reply: &Resource) -> Option<ImageKey> {
    let svg = lhtml_image::sniff(&reply.bytes) == Some(ImageFormat::Svg);
    let part = || desc.url.split_once('#').map_or("", |(_, part)| part);
    Some((
        desc.fingerprint?,
        svg.then(|| (desc.width, desc.height, part().into())),
    ))
}

#[derive(Default)]
struct Images {
    index: Vec<Option<ImageKey>>,
    decoded: HashMap<ImageKey, Option<Decoded>>,
    bytes: usize,
}

struct Decoded {
    /// Never given again, so the drawer knows these pixels by it.
    name: u64,
    image: Rgba8Image,
}

impl Decoded {
    fn new(image: Rgba8Image) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = NEXT.fetch_add(1, Ordering::Relaxed);
        Self { name, image }
    }
}

impl Images {
    fn update(&mut self, session: &DocumentSession, budget: usize, decode: Decode) {
        // Rebuild in display order from zero, moving retained pixels instead
        // of cloning them. Old buffers also count until moved or released.
        let mut old = std::mem::take(&mut self.decoded);
        let mut live = std::mem::take(&mut self.bytes);
        self.index = session
            .rendered()
            .display_list
            .images
            .iter()
            .map(|desc| {
                let reply = session.image(&desc.url)?;
                let key = image_key(desc, reply)?;
                let bytes = decoded_bytes(desc, reply)?;
                if self.decoded.contains_key(&key) {
                    return Some(key);
                }
                if self.decoded.len() >= lhtml_engine::MAX_IMAGES || bytes > budget - self.bytes {
                    return None;
                }
                let image = old.remove(&key).unwrap_or_else(|| {
                    if bytes > budget.saturating_sub(live) {
                        old.clear();
                        live = self.bytes;
                    }
                    let img = decode(&reply.bytes, desc, bytes)?;
                    live += img.pixels.len();
                    Some(Decoded::new(img))
                });
                if let Some(decoded) = &image {
                    self.bytes += decoded.image.pixels.len();
                }
                self.decoded.insert(key.clone(), image);
                Some(key)
            })
            .collect();
    }
}

/// The size of the pixels, known before anything is decoded.
fn decoded_bytes(desc: &ImageDescriptor, reply: &Resource) -> Option<usize> {
    // Check each URL before looking up a shared fingerprint.
    let format = lhtml_image::sniff(&reply.bytes)?;
    let declared = reply.media_type.as_deref().map(|m| {
        let essence = m.split(';').next().unwrap_or_default();
        essence.trim().eq_ignore_ascii_case(format.media_type())
    });
    if declared == Some(false) {
        return None;
    }
    let (width, height) = match format {
        ImageFormat::Svg => (desc.width, desc.height),
        // next_frame alone can succeed on a PNG which was cut before its final chunk
        ImageFormat::Png if !ends_whole(&reply.bytes) => return None,
        ImageFormat::Png | ImageFormat::Gif | ImageFormat::Jpeg => {
            let size = lhtml_image::intrinsic_size(&reply.bytes)?;
            (size.width, size.height)
        }
        _ => return None,
    };
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)
}

/// Whether the chunks of a PNG go on to its last one. Bytes after that chunk do no
/// harm: some programs append their own.
fn ends_whole(png: &[u8]) -> bool {
    let mut rest = png.get(8..).unwrap_or_default();
    while let Some((head, tail)) = rest.split_at_checked(8) {
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let Some(next) = len.checked_add(4).and_then(|len| tail.get(len..)) else {
            return false;
        };
        if &head[4..] == b"IEND" {
            return true;
        }
        rest = next;
    }
    false
}

impl Images {
    fn decoded(&self, index: ImageIndex) -> Option<&Decoded> {
        self.decoded
            .get(self.index.get(index.0 as usize)?.as_ref()?)?
            .as_ref()
    }
}

impl ImageSource for Images {
    fn name(&self, index: ImageIndex) -> Option<u64> {
        Some(self.decoded(index)?.name)
    }

    fn image(&mut self, index: ImageIndex) -> Option<Rgba8Image> {
        Some(self.decoded(index)?.image.clone())
    }
}

type FontFile<T> = fn(&T, FontId) -> Option<Vec<u8>>;

struct Instance {
    id: FontId,
    coords: Box<[i16]>,
}

fn query(face: &FontDescriptor) -> FontQuery {
    FontQuery {
        families: vec![Family::Named(face.family.clone())],
        weight: face.weight,
        style: match face.style {
            ListStyle::Normal => FontStyle::Normal,
            ListStyle::Italic => FontStyle::Italic,
            ListStyle::Oblique => FontStyle::Oblique,
        },
        stretch: face.stretch,
        ..FontQuery::default()
    }
}

fn match_face<T: TextSystem>(
    text: &mut T,
    font_file: FontFile<T>,
    face: &FontDescriptor,
) -> Option<Instance> {
    let id = text.match_font(&query(face));
    let same = |text: &T, id| {
        text.face(id)
            .is_some_and(|f| f.fingerprint == face.fingerprint.0 && f.face_index == face.face_index)
    };
    // A page's own font may not be the one its family name leads to.
    let id = id
        .filter(|&id| same(text, id))
        .or_else(|| text.face_by_fingerprint(&face.fingerprint.0, face.face_index))
        .filter(|&id| same(text, id))?;
    let variations = face
        .variations
        .iter()
        .map(|v| {
            Some(FontVariation::new(
                v.tag.as_bytes().try_into().ok()?,
                v.value,
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    let id = text.instance(
        id,
        &variations,
        FontSynthesis {
            bold: face.synthesis.bold,
            oblique_degrees: face.synthesis.oblique_degrees,
        },
    )?;
    // Match the scaler in lhtml-text's cosmic.rs, `rasterize`. Swash applies fvar
    // and avar in font axis order, including zeroes for unspecified axes.
    // Compute the coordinates once per descriptor at layout.
    // A face without axes needs none, and its whole file is not read for them.
    let coords = if matches!(face.source, FontSource::Builtin(_)) || face.variations.is_empty() {
        Box::default()
    } else {
        let data = font_file(text, id)?;
        let font = swash::FontRef::from_index(&data, face.face_index as usize)?;
        font.variations()
            .normalized_coords(
                variations
                    .iter()
                    .map(|v| (swash::Tag::from_be_bytes(v.tag), v.value)),
            )
            .collect()
    };
    Some(Instance { id, coords })
}

struct Fonts<T: TextSystem> {
    failed: bool,
    engine: Engine<T>,
    mapped: Vec<(usize, Option<Instance>)>,
    font_file: FontFile<T>,
    last_color_face: Option<(FontId, Vec<u16>)>,
}

impl<T: TextSystem> Fonts<T> {
    fn instance(&self, face: &FontDescriptor) -> Option<&Instance> {
        let address = std::ptr::from_ref(face).addr();
        let i = self.mapped.binary_search_by_key(&address, |v| v.0).ok()?;
        self.mapped[i].1.as_ref()
    }
}

// Swash 0.2.10 tries COLR v0 layers before embedded PNG strikes. bitmap::blit
// composites the former onto transparent black (premultiplied); its PNG decoder
// preserves straight RGBA. CosmicTextSystem drops that source tag. Read the same
// base glyph records from the matched face; bitmap-only glyphs need no correction.
fn color_outlines(data: &[u8], index: u32) -> Vec<u16> {
    read_fonts::FontRef::from_index(data, index)
        .ok()
        .and_then(|font| font.colr().ok())
        .and_then(|colr| colr.base_glyph_records()?.ok())
        .map(|records| records.iter().map(|r| r.glyph_id().to_u16()).collect())
        .unwrap_or_default()
}

fn straighten_color(pixels: &mut [u8], glyph: u32, outline_ids: &[u16]) {
    if !u16::try_from(glyph).is_ok_and(|g| outline_ids.binary_search(&g).is_ok()) {
        return;
    }
    for p in pixels.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

impl<T: TextSystem + GlyphRasterizer> PageRasterizer for Fonts<T> {
    fn bind_faces(&mut self, faces: &[FontDescriptor]) {
        for ((address, _), face) in self.mapped.iter_mut().zip(faces) {
            *address = std::ptr::from_ref(face).addr();
        }
    }

    fn normalized_variations(&mut self, face: &FontDescriptor) -> Option<Box<[i16]>> {
        if self.failed {
            return None;
        }
        Some(self.instance(face)?.coords.clone())
    }

    fn rasterize(&mut self, face: &FontDescriptor, key: &GlyphKey) -> PageGlyph {
        if self.failed {
            return PageGlyph::Empty;
        }
        attempt(|| self.glyph(face, key)).unwrap_or_else(|why| {
            log::warn!("{why}");
            self.failed = true;
            PageGlyph::Empty
        })
    }
}

impl<T: TextSystem + GlyphRasterizer> Fonts<T> {
    fn glyph(&mut self, face: &FontDescriptor, key: &GlyphKey) -> PageGlyph {
        let Some(&Instance { id, .. }) = self.instance(face) else {
            return PageGlyph::MissingFace;
        };
        let Glyph::Font(glyph) = key.glyph else {
            return PageGlyph::Empty;
        };
        let size = f32::from_bits(key.strike.pixel_size_bits);
        let Some(image) =
            self.engine
                .text_mut()
                .rasterize(id, glyph, size, (f32::from(key.subpixel_x) / 4., 0.))
        else {
            return PageGlyph::Empty;
        };
        let (Ok(width), Ok(height)) = (image.width.try_into(), image.height.try_into()) else {
            return PageGlyph::Empty;
        };
        let (kind, pixels) = match image.content {
            GlyphContent::Mask(pixels) => (Kind::Mask, pixels),
            GlyphContent::Color(mut pixels) => {
                if self
                    .last_color_face
                    .as_ref()
                    .is_none_or(|(font, _)| *font != id)
                {
                    let ids = (self.font_file)(self.engine.text(), id)
                        .map(|data| color_outlines(&data, face.face_index))
                        .unwrap_or_default();
                    self.last_color_face = Some((id, ids));
                }
                if let Some((_, ids)) = &self.last_color_face {
                    straighten_color(&mut pixels, glyph, ids);
                }
                (Kind::Colour, pixels)
            }
        };
        PageGlyph::Bitmap(
            kind,
            Bitmap {
                width,
                height,
                left: image.left,
                top: image.top,
                pixels: pixels.into_boxed_slice(),
            },
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use lhtml_engine::display_list::{DisplayItem, TextRun};
    use lhtml_text::FixedTextSystem;
    use std::{fs, path::PathBuf, sync::atomic::AtomicU32};
    use url::Url;
    use xiu_render::page::{
        glyphs::{PAGE_RASTER_VERSION, RasterVersion, Strike},
        open_at_start, take_at_start,
    };

    const PNG: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../xiu-draw/tests/fixtures/marker.png"
    ));

    pub(crate) struct Folder(pub(crate) PathBuf);

    impl Folder {
        pub(crate) fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let scratch = Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .unwrap()
                .join("target/T32D2-scratch/tmp");
            fs::create_dir_all(&scratch).unwrap();
            loop {
                let dir = scratch.join(format!(
                    "local-page-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&dir) {
                    Ok(()) => return Self(dir),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("creating page test folder: {e}"),
                }
            }
        }

        pub(crate) fn page(&self, html: &str) -> PathBuf {
            let sub = self.0.join("site");
            fs::create_dir_all(&sub).unwrap();
            let page = sub.join("index.html");
            fs::write(&page, html).unwrap();
            page
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn fixed(path: &Path) -> LocalPage<FixedTextSystem> {
        LocalPage::load(path, Engine::with_fixed_font(), |_, _| None).unwrap()
    }

    pub(crate) fn written(path: &Path) -> Shared {
        Arc::new(Mutex::new(fixed(path)))
    }

    fn refusal(path: &Path) -> String {
        LocalPage::load(path, Engine::with_fixed_font(), |_, _| None)
            .err()
            .expect("page should be refused")
    }

    #[test]
    fn invalid_documents_have_stable_errors_and_can_be_replaced() {
        let tmp = Folder::new();
        let path = tmp.page("");
        assert_eq!(refusal(&path), "the page is empty");
        fs::write(&path, [0xff]).unwrap();
        assert_eq!(refusal(&path), "the page is not UTF-8");
        fs::File::create(&path)
            .unwrap()
            .set_len(lhtml_resource::MAX_FILE_BYTES + 1)
            .unwrap();
        assert_eq!(refusal(&path), "the page exceeds 64 MiB");
        fs::remove_file(&path).unwrap();
        assert_eq!(refusal(&path), "cannot read the local page");
        assert_eq!(
            refusal(path.parent().unwrap()),
            "cannot read the local page"
        );
        assert!(
            !fixed(&tmp.page("<p>Recovered</p>"))
                .session
                .rendered()
                .display_list
                .items
                .is_empty()
        );
    }

    #[test]
    fn the_faces_of_a_page_are_found_with_and_without_a_selection() {
        use input::{Command, Interactive};
        let tmp = Folder::new();
        let mut page = fixed(&tmp.page("<p>One</p><p style='font-weight:700'>Two</p>"));
        let mut previous = None;
        let mut found = |command| {
            page.send(command);
            let revision = page.paint_revision().unwrap();
            assert_ne!(previous.replace(revision), Some(revision));
            let (list, faces, _) = page.parts();
            let marks = list.items.len();
            assert!(!list.fonts.is_empty());
            for face in &list.fonts {
                assert!(faces.normalized_variations(face).is_some());
            }
            let copy = list.clone();
            faces.bind_faces(&copy.fonts);
            for face in &copy.fonts {
                assert!(faces.normalized_variations(face).is_some());
            }
            faces.bind_faces(&list.fonts);
            assert_eq!(page.paint_revision(), Some(revision));
            marks
        };
        let plain = found(Command::Hover(None));
        assert_eq!(found(Command::SelectAll), plain + 2);
        let escape = lhtml_engine::elements::Input::Key(lhtml_engine::elements::Key::Escape);
        assert_eq!(found(Command::Engine(escape)), plain);
    }

    #[test]
    fn wrong_extension_and_truncated_images_do_not_borrow_good_pixels() {
        let tmp = Folder::new();
        let path =
            tmp.page("<p>Visible</p><img src='ok.png'><img src='fake.jpg'><img src='cut.png'>");
        fs::write(path.with_file_name("ok.png"), PNG).unwrap();
        fs::write(path.with_file_name("fake.jpg"), PNG).unwrap();
        fs::write(path.with_file_name("cut.png"), &PNG[..PNG.len() - 12]).unwrap();
        let mut page = fixed(&path);
        let pixels = page.images.image(ImageIndex(0)).unwrap();
        assert!(page.images.image(ImageIndex(1)).is_none());
        assert!(page.images.image(ImageIndex(2)).is_none());
        assert_eq!(page.images.bytes, pixels.pixels.len());
    }

    #[test]
    fn bytes_after_the_last_chunk_of_a_png_do_no_harm() {
        let tmp = Folder::new();
        let path = tmp.page("<img src='tail.png'>");
        fs::write(
            path.with_file_name("tail.png"),
            [PNG, b"appended by a camera"].concat(),
        )
        .unwrap();
        assert!(fixed(&path).images.image(ImageIndex(0)).is_some());
        for cut in [0, 8, 20, PNG.len() - 12, PNG.len() - 1] {
            assert!(!ends_whole(&PNG[..cut]), "{cut}");
        }
    }

    #[test]
    fn jpeg_gif_and_svg_are_shown_when_whole_and_declared() {
        const JPEG: &[u8] = include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../xiu-draw/tests/fixtures/red.jpg"
        ));
        const GIF: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\x0a\x14\x1e\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
        const SVG: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 4 2'>\
            <rect width='4' height='2' fill='#0a0'/></svg>";
        let tmp = Folder::new();
        let path = tmp.page(
            "<img src=a.jpg><img src=a.gif><img width=4 src=a.svg><img width=8 src=a.svg>
            <img src=cut.jpg><img src=cut.gif><img src=b.gif>",
        );
        for (name, bytes) in [
            ("a.jpg", JPEG),
            ("a.gif", GIF),
            ("a.svg", SVG),
            ("cut.jpg", &JPEG[..JPEG.len() / 2]),
            ("cut.gif", &GIF[..GIF.len() - 6]),
            ("b.gif", JPEG),
        ] {
            fs::write(path.with_file_name(name), bytes).unwrap();
        }
        let mut page = fixed(&path);
        let names: Vec<_> = page
            .session
            .rendered()
            .display_list
            .images
            .iter()
            .map(|i| i.url.rsplit('/').next().unwrap().to_owned())
            .collect();
        let mut shown = Vec::new();
        for (i, name) in names.iter().enumerate() {
            if let Some(image) = page.images.image(ImageIndex(i as u32)) {
                let [r, g, b, a] = image.pixels.as_chunks::<4>().0[0];
                shown.push((name.as_str(), image.width, image.height));
                let want = match name.as_str() {
                    "a.jpg" => [200, 40, 20, 255],
                    "a.gif" => [10, 20, 30, 255],
                    _ => [0, 170, 0, 255],
                };
                assert!(
                    [r, g, b, a]
                        .iter()
                        .zip(want)
                        .all(|(v, w)| v.abs_diff(w) < 4),
                    "{name}: {:?}",
                    [r, g, b, a]
                );
            }
        }
        // One SVG in two sizes is two pictures.
        assert_eq!(
            shown,
            [
                ("a.jpg", 8, 8),
                ("a.gif", 1, 1),
                ("a.svg", 4, 2),
                ("a.svg", 8, 4)
            ],
            "{names:?}"
        );
        assert_eq!(page.images.bytes, 4 * (64 + 1 + 8 + 32));
    }

    #[test]
    fn a_page_is_shown_as_its_animations_leave_it() {
        let tmp = Folder::new();
        let path = tmp.page(
            "<style>@keyframes in {from {opacity:0} to {opacity:1}} p {animation:in 1s}
            @media (prefers-reduced-motion: reduce) {b {display:none}}</style>
            <p>Slowly</p><b>Moving</b>",
        );
        fs::write(path.with_file_name("next.html"), fs::read(&path).unwrap()).unwrap();
        let mut page = fixed(&path);
        let check = |page: &LocalPage<FixedTextSystem>| {
            let items = &page.session.rendered().display_list.items;
            let texts: Vec<_> = items
                .iter()
                .filter_map(|i| match i {
                    DisplayItem::Text(run) => Some(run.text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(texts, ["Slowly"]);
            assert!(!items.iter().any(
                |i| matches!(i, DisplayItem::PushStackingContext { opacity, .. } if *opacity < 1.)
            ));
        };
        check(&page);
        page.layout([300., 200.], 2.).unwrap();
        check(&page);
        let next = Url::from_file_path(path.with_file_name("next.html")).unwrap();
        let mut request = loading::Request::local(next, [0.; 2], vec![], vec![]);
        request.generation = 1;
        let next = request
            .read(Engine::with_fixed_font(), |_, _| None, &Default::default())
            .unwrap();
        assert_eq!(input::Interactive::generation(&next), 1);
        check(&next);
    }

    #[test]
    fn hidden_images_return_their_budget_on_resize() {
        let tmp = Folder::new();
        let path = tmp.page(
            "<style>@media (max-width: 500px) {img {display:none}}</style><img src='marker.png'>",
        );
        fs::write(path.with_file_name("marker.png"), PNG).unwrap();
        let mut page = fixed(&path);
        let bytes = page.images.bytes;
        assert!(bytes > 0);
        fs::remove_file(path.with_file_name("marker.png")).unwrap();
        page.layout([400., 300.], 1.).unwrap();
        assert_eq!(page.images.bytes, 0);
        assert!(page.images.decoded.is_empty());
        page.set_scroll([0., 50.]);
        page.layout([960., 540.], 1.).unwrap();
        assert_eq!(page.images.bytes, bytes);
    }

    #[test]
    fn pixel_allowance_is_exact_per_layout_even_after_decode_failure() {
        assert_eq!(IMAGE_BYTES, 64 << 20);
        let tmp = Folder::new();
        let path = tmp.page("<img src='a.png'><img src='b.png'>");
        for (name, v) in [("a.png", 1), ("b.png", 2)] {
            let output = fs::File::create(path.with_file_name(name)).unwrap();
            let mut encoder = png::Encoder::new(output, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[v, 2, 3, 255])
                .unwrap();
        }
        let mut page = fixed(&path);
        for (budget, expected) in [(3, 0), (4, 4), (7, 4), (8, 8), (7, 4), (8, 8)] {
            page.images.update(&page.session, budget, decode_image);
            assert_eq!(page.images.bytes, expected);
            assert_eq!(page.images.image(ImageIndex(0)).is_some(), expected >= 4);
            assert_eq!(page.images.image(ImageIndex(1)).is_some(), expected == 8);
        }
        let mut broken = fs::read(path.with_file_name("a.png")).unwrap();
        broken[29] ^= 1; // IHDR checksum
        fs::write(path.with_file_name("a.png"), broken).unwrap();
        let mut page = fixed(&path);
        page.images.update(&page.session, 4, decode_image);
        assert!(page.images.image(ImageIndex(0)).is_none());
        assert!(page.images.image(ImageIndex(1)).is_some());
        assert_eq!(page.images.bytes, 4);
    }

    #[test]
    fn oversized_header_never_reaches_the_decoder() {
        let tmp = Folder::new();
        let path = tmp.page("<img width=4 height=4 src='big.png'>");
        let mut huge = PNG.to_vec();
        for side in [4097u32, u32::MAX] {
            huge[16..20].copy_from_slice(&side.to_be_bytes());
            huge[20..24].copy_from_slice(&side.to_be_bytes());
            fs::write(path.with_file_name("big.png"), &huge).unwrap();
            let mut page = fixed(&path);
            assert_eq!(page.images.index, [None]);
            assert!(page.images.decoded.is_empty());
            assert_eq!(page.images.bytes, 0);
            page.layout([500., 400.], 1.).unwrap();
            assert!(page.images.decoded.is_empty());
        }
    }

    #[test]
    fn malformed_lists_are_replaced_as_a_whole() {
        use lhtml_engine::display_list::{FontIndex, ImageRendering, Rect};
        let tmp = Folder::new();
        let path = tmp.page("<p>Original</p>");
        let original = fixed(&path).session.into_rendered().display_list;
        let mut bad = original.clone();
        let DisplayItem::Text(run) = bad
            .items
            .iter_mut()
            .find(|i| matches!(i, DisplayItem::Text(_)))
            .unwrap()
        else {
            unreachable!()
        };
        run.font = FontIndex(u32::MAX);
        assert_eq!(check_list(&bad, false), Err(INVALID_LIST));
        let rect = Rect::new(0., 0., 1., 1.);
        for item in [
            DisplayItem::Image {
                image: ImageIndex(0),
                rect,
                rendering: ImageRendering::Auto,
            },
            DisplayItem::PopClip,
            DisplayItem::PushClip { rect, radii: None },
        ] {
            let mut list = original.clone();
            list.push(item);
            assert_eq!(check_list(&list, false), Err(INVALID_LIST));
        }
        for x in [f32::NAN, f32::INFINITY, 1e30] {
            let mut list = original.clone();
            list.size.width = x;
            assert_eq!(check_list(&list, false), Err(INVALID_LIST));
        }
        // Unknown items cannot be constructed in the typed API. Check the reader and the host's
        // version gate independently.
        let mut list = original.clone();
        for version in [(0, 6), (1, 0), (1, 5)] {
            (list.version.major, list.version.minor) = version;
            assert_eq!(check_list(&list, false), Err(UNKNOWN_LIST), "{version:?}");
        }
        assert_eq!(FormatVersion::CURRENT, FormatVersion { major: 0, minor: 5 });
        let mut wire = DisplayList::new(original.viewport);
        wire.push(DisplayItem::PushClip { rect, radii: None });
        wire.push(DisplayItem::PopClip);
        wire.validate().unwrap();
        let json = wire.to_json().replace("PopClip", "FutureItem");
        assert!(json.contains("FutureItem"));
        assert!(DisplayList::from_json(&json).is_err());
        // The page renderer's painter truncates at MAX_ITEMS and reports the limit.
        assert_eq!(check_list(&original, true), Err(INVALID_LIST));
        // Reach a paint limit with a small document, through the real load path.
        let html = format!(
            "{}Original{}",
            "<div style='opacity:0.5'>".repeat(40),
            "</div>".repeat(40)
        );
        let mut page = fixed(&tmp.page(&html));
        let list = page.parts().0;
        list.validate().unwrap();
        let text: String = list
            .items
            .iter()
            .filter_map(|i| match i {
                DisplayItem::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(text.contains("Invalid"), "{text}");
        assert!(!text.contains("Original"));
    }

    #[test]
    fn excessive_item_count_is_refused_before_item_allocation() {
        use lhtml_engine::display_list::{FormatError, MAX_ITEMS, ValidationError};
        let tmp = Folder::new();
        let mut list = fixed(&tmp.page("<p>Count</p>"))
            .session
            .into_rendered()
            .display_list;
        list.items.clear();
        list.accessibility.clear();
        let mut bytes = list.to_bytes();
        // The last two fields are empty item and accessibility vectors.
        assert_eq!(MAX_ITEMS, 1 << 20);
        assert!(bytes.ends_with(&[0, 0]));
        bytes.truncate(bytes.len() - 2);
        bytes.extend([0x81, 0x80, 0x40]); // unsigned varint for 2^20 + 1
        assert!(matches!(
            DisplayList::from_bytes(&bytes),
            Err(FormatError::Invalid(ValidationError::TooLarge(None)))
        ));
    }

    #[test]
    fn font_table_limit_precedes_face_mapping() {
        use lhtml_engine::display_list::MAX_FONTS;
        let tmp = Folder::new();
        let path = tmp.page("<p>Font</p>");
        let mut list = fixed(&path).session.into_rendered().display_list;
        list.fonts.resize(MAX_FONTS, list.fonts[0].clone());
        assert!(list.validate().is_ok());
        assert_eq!(INDEX_BYTES, 8 << 20);
        assert_eq!(
            check_list(&list, false),
            Err("Page resource tables exceed 8 MiB.")
        );
        assert_eq!(
            check_list(&fixed(&path).session.rendered().display_list, false),
            Ok(())
        );
    }

    struct FaultyText {
        fixed: FixedTextSystem,
        fail_shape: bool,
    }

    pub(crate) fn fail_on_relayout(path: &Path) -> Shared {
        let mut page = LocalPage::load(
            path,
            Engine::new(FaultyText {
                fixed: FixedTextSystem::new(),
                fail_shape: false,
            }),
            |_, _| None,
        )
        .unwrap();
        page.fonts.engine.text_mut().fail_shape = true;
        Arc::new(Mutex::new(page))
    }

    impl TextSystem for FaultyText {
        fn match_font(&mut self, q: &FontQuery) -> Option<FontId> {
            self.fixed.match_font(q)
        }
        fn face(&self, id: FontId) -> Option<&lhtml_text::FaceInfo> {
            self.fixed.face(id)
        }
        fn metrics(&mut self, id: FontId) -> Option<lhtml_text::FontMetrics> {
            self.fixed.metrics(id)
        }
        fn shape(&mut self, req: &lhtml_text::ShapeRequest<'_>) -> lhtml_text::ShapedRun {
            assert!(!self.fail_shape, "shape failure");
            self.fixed.shape(req)
        }
        fn add_font_data(&mut self, data: Vec<u8>) -> Vec<FontId> {
            self.fixed.add_font_data(data)
        }
        fn instance(
            &mut self,
            id: FontId,
            variations: &[FontVariation],
            synthesis: FontSynthesis,
        ) -> Option<FontId> {
            self.fixed.instance(id, variations, synthesis)
        }
    }
    impl GlyphRasterizer for FaultyText {
        fn rasterize(
            &mut self,
            _: FontId,
            _: u32,
            _: f32,
            _: (f32, f32),
        ) -> Option<lhtml_text::GlyphImage> {
            panic!("glyph failure")
        }
    }

    #[test]
    fn engine_and_glyph_panics_end_only_the_failing_session() {
        let tmp = Folder::new();
        let path = tmp.page("<p>Reopen</p>");
        let mut other = fixed(&path);
        let open = |fail_shape| {
            LocalPage::load(
                &path,
                Engine::new(FaultyText {
                    fixed: FixedTextSystem::new(),
                    fail_shape,
                }),
                |_, _| None,
            )
        };
        assert_eq!(open(true).err().as_deref(), Some(PAGE_STOPPED));
        let mut page = open(false).unwrap();
        page.fonts.engine.text_mut().fail_shape = true;
        assert_eq!(page.layout([200., 200.], 1.).unwrap_err(), PAGE_STOPPED);
        assert!(page.failed());
        let mut page = open(false).unwrap();
        let (list, fonts, _) = page.parts();
        let run = list
            .items
            .iter()
            .find_map(|i| match i {
                DisplayItem::Text(t) => Some(t),
                _ => None,
            })
            .unwrap();
        let face = &list.fonts[run.font.0 as usize];
        let k = key(fonts, face, run);
        assert!(matches!(fonts.rasterize(face, &k), PageGlyph::Empty));
        assert!(page.failed());
        assert!(page.layout([200., 200.], 1.).is_err());
        other.layout([300., 200.], 1.).unwrap();
        assert!(!other.failed());
        assert!(!fixed(&path).failed());
    }

    #[test]
    fn decoder_panic_on_relayout_stops_page_and_allows_reopen() {
        let tmp = Folder::new();
        let path = tmp
            .page("<style>@media (min-width:500px) {img {display:none}}</style><img src='a.png'>");
        fs::write(path.with_file_name("a.png"), PNG).unwrap();
        let mut page = fixed(&path);
        page.decode = |_, _, _| panic!("decode failure");
        assert_eq!(page.layout([320., 200.], 1.).unwrap_err(), PAGE_STOPPED);
        assert!(page.failed());
        let mut fresh = fixed(&path);
        fresh.layout([320., 200.], 1.).unwrap();
        assert!(fresh.images.image(ImageIndex(0)).is_some());
    }

    fn key(fonts: &mut dyn PageRasterizer, face: &FontDescriptor, run: &TextRun) -> GlyphKey {
        GlyphKey {
            strike: Strike {
                raster_version: RasterVersion::Page(PAGE_RASTER_VERSION),
                face_hash: face.fingerprint.0,
                face_index: face.face_index,
                pixel_size_bits: run.size.to_bits(),
                scale_bits: 1.0f64.to_bits(),
            },
            glyph: Glyph::Font(run.glyphs[0].id),
            subpixel_x: 1,
            subpixel_y: 0,
            variations: fonts.normalized_variations(face).unwrap(),
            synthetic_bold: face.synthesis.bold,
            oblique_degrees_bits: face.synthesis.oblique_degrees.to_bits(),
            kind: Kind::Mask,
        }
    }

    #[test]
    fn local_page_paints_authored_text_and_denies_outside_images_and_scripts() {
        let tmp = Folder::new();
        let outside = tmp.0.join("outside.png");
        fs::write(&outside, PNG).unwrap();
        let outside = Url::from_file_path(outside).unwrap();
        let html = format!(
            r#"<!doctype html><p>Hello</p><img src="{outside}">
            <script>document.body.appendChild(document.createElement('aside')).textContent = 'injected';</script>"#
        );
        let path = tmp.page(&html);
        let page = fixed(&path);
        let rendered = page.session.rendered();
        assert!(
            rendered
                .display_list
                .items
                .iter()
                .any(|i| matches!(i, DisplayItem::Text(run) if run.text == "Hello"))
        );
        assert!(
            !rendered
                .display_list
                .items
                .iter()
                .any(|i| matches!(i, DisplayItem::Text(run) if run.text.contains("injected")))
        );
        assert!(!page.session.document().dump().contains("<aside>"));
        assert!(
            rendered
                .diagnostics
                .missing
                .iter()
                .any(|m| m.url.contains("outside.png") && m.reason.contains("outside")),
            "{:?}",
            rendered.diagnostics.missing
        );
        assert!(page.session.image(outside.as_str()).is_none());
    }

    #[test]
    fn relayout_reuses_image_reply_and_decoded_pixels() {
        let tmp = Folder::new();
        let path = tmp.page(r#"<!doctype html><img src="marker.png">"#);
        let image_path = path.with_file_name("marker.png");
        fs::write(&image_path, PNG).unwrap();
        let mut page = fixed(&path);
        let first = page.images.image(ImageIndex(0)).unwrap();
        let bytes = page.images.bytes;
        assert_eq!(bytes, first.pixels.len());
        let heap = page
            .images
            .decoded
            .values()
            .next()
            .unwrap()
            .as_ref()
            .unwrap()
            .image
            .pixels
            .as_ptr();
        let name = page.images.name(ImageIndex(0));
        assert!(name.is_some());
        fs::remove_file(&image_path).unwrap();
        page.layout([400., 300.], 2.).unwrap();
        assert_eq!(page.session.viewport().device_pixel_ratio, 2.);
        assert_eq!(page.images.image(ImageIndex(0)).unwrap(), first);
        assert_eq!(page.images.bytes, bytes);
        assert_eq!(
            page.images
                .decoded
                .values()
                .next()
                .unwrap()
                .as_ref()
                .unwrap()
                .image
                .pixels
                .as_ptr(),
            heap
        );
        assert_eq!(page.images.name(ImageIndex(0)), name, "uploaded once");
    }

    #[test]
    fn startup_page_is_taken_once() {
        let tmp = Folder::new();
        open_at_start(Arc::new(Mutex::new(fixed(&tmp.page("<p>Startup</p>")))));
        let source = take_at_start().unwrap();
        let mut first = source.lock().unwrap();
        assert!(
            first
                .parts()
                .0
                .items
                .iter()
                .any(|i| matches!(i, DisplayItem::Text(run) if run.text == "Startup"))
        );
        assert!(take_at_start().is_none());
    }

    #[test]
    fn colour_outline_coverage_is_unassociated_and_png_strikes_keep_straight_colour() {
        let mut outline = [64, 32, 0, 128];
        straighten_color(&mut outline, 42, &[42]);
        assert_eq!(outline, [128, 64, 0, 128]);
        let mut png = [64, 32, 0, 128];
        straighten_color(&mut png, 43, &[42]);
        assert_eq!(png, [64, 32, 0, 128]);
    }

    #[test]
    fn system_face_rasterizes_h_with_coverage() {
        let engine = Engine::with_system_fonts();
        if engine.text().database_len() == 0 {
            eprintln!("no system fonts; skipping the page rasterizer smoke test");
            return;
        }
        let tmp = Folder::new();
        let path = tmp.page("<p style='font:24px sans-serif'>H</p>");
        let mut page = LocalPage::load(&path, engine, CosmicTextSystem::font_file).unwrap();
        let (list, fonts, _) = page.parts();
        let run = list
            .items
            .iter()
            .find_map(|item| match item {
                DisplayItem::Text(run) if run.text == "H" => Some(run),
                _ => None,
            })
            .expect("H text run");
        let face = &list.fonts[run.font.0 as usize];
        let key = key(fonts, face, run);
        match fonts.rasterize(face, &key) {
            PageGlyph::Bitmap(_, bitmap) => assert!(bitmap.pixels.iter().any(|&c| c > 0)),
            _ => panic!("no bitmap for H in {}", face.family),
        }
        let mut mismatched = face.clone();
        mismatched.fingerprint.0[0] ^= 1;
        assert!(
            match_face(
                page.fonts.engine.text_mut(),
                CosmicTextSystem::font_file,
                &mismatched
            )
            .is_none()
        );
    }

    // Isolate an installed font so layout cannot pick a different face for
    // the second weight or italic. Exercise the same mappings as a local page.
    fn h_masks(data: Vec<u8>, styles: &[&str]) -> Vec<(GlyphKey, Bitmap)> {
        let html: String = styles
            .iter()
            .map(|s| format!("<p style='font-size:64px;{s}'>H</p>"))
            .collect();
        let tmp = Folder::new();
        let engine = Engine::new(CosmicTextSystem::with_fonts([data]));
        let mut page =
            LocalPage::load(&tmp.page(&html), engine, CosmicTextSystem::font_file).unwrap();
        let (list, fonts, _) = page.parts();
        list.items
            .iter()
            .filter_map(|item| {
                let DisplayItem::Text(run) = item else {
                    return None;
                };
                let face = &list.fonts[run.font.0 as usize];
                let key = key(fonts, face, run);
                let PageGlyph::Bitmap(Kind::Mask, bitmap) = fonts.rasterize(face, &key) else {
                    panic!("expected outline H in {}", face.family);
                };
                Some((key, bitmap))
            })
            .collect()
    }

    #[test]
    fn variable_weights_have_normalized_keys_and_distinct_masks() {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let sample = db.faces().find_map(|f| {
            db.with_face_data(f.id, |data, index| {
                let font = swash::FontRef::from_index(data, index as usize)?;
                let axis = font
                    .variations()
                    .find_by_tag(swash::tag_from_bytes(b"wght"))?;
                let low = axis.min_value().ceil().max(1.);
                let high = axis.max_value().floor().min(1000.);
                // Isolate the same single face the engine will select. Swash 0.2
                // normalizes the first 32 axes in a font.
                if low >= high
                    || font.charmap().map('H') == 0
                    || swash::FontDataRef::new(data)?.len() != 1
                    || font.variations().len() > 32
                {
                    return None;
                }
                // Include an interior value where avar can remap the weight.
                let weights = [low, (low + (high - low) * 0.75).ceil()];
                let expected = weights.map(|w| {
                    let mut coords = vec![0; font.variations().len()];
                    coords[axis.index()] = axis.normalize(w);
                    coords
                });
                Some((data.to_vec(), weights, expected))
            })?
        });
        let Some((data, weights, expected)) = sample else {
            eprintln!("no installed variable weight face with H, skipping the variation probe");
            return;
        };
        let styles = weights.map(|w| format!("font-weight:{w}"));
        let masks = h_masks(data, &[&styles[0], &styles[1]]);
        let [(light, a), (heavy, b)] = masks.as_slice() else {
            panic!("expected two weights");
        };
        assert_eq!(light.strike, heavy.strike);
        assert_eq!(light.glyph, heavy.glyph);
        assert_eq!(light.variations.as_ref(), expected[0]);
        assert_eq!(heavy.variations.as_ref(), expected[1]);
        assert_ne!(light.variations, heavy.variations);
        assert_ne!(light, heavy);
        assert_ne!(a.pixels, b.pixels);
    }

    #[test]
    fn synthetic_bold_adds_ink_and_oblique_leans_right() {
        let mut text = CosmicTextSystem::with_system_fonts();
        let data = [Family::SansSerif, Family::Serif, Family::Monospace]
            .into_iter()
            .find_map(|family| {
                let id = text.match_font(&FontQuery {
                    families: vec![family],
                    ..FontQuery::default()
                })?;
                let face = text.face(id)?;
                if !face.variations.is_empty()
                    || face.weight >= 600
                    || face.style != FontStyle::Normal
                {
                    return None;
                }
                let data = text.font_file(id)?;
                let fonts = swash::FontDataRef::new(&data)?;
                // A collection could also contain a real bold or italic.
                (fonts.len() == 1 && fonts.get(0)?.charmap().map('H') != 0).then_some(data)
            });
        let Some(data) = data else {
            eprintln!("no regular static system font, skipping the synthesis probes");
            return;
        };
        let masks = h_masks(data, &["", "font-weight:700", "font-style:italic"]);
        let [(_, regular), (bold_key, bold), (italic_key, italic)] = masks.as_slice() else {
            panic!("expected regular, bold and oblique H");
        };
        assert!(bold_key.synthetic_bold);
        assert!(f32::from_bits(italic_key.oblique_degrees_bits) > 0.);
        let ink = |b: &Bitmap| b.pixels.iter().map(|&v| u32::from(v)).sum::<u32>();
        assert!(ink(bold) > ink(regular));
        // Compare the left stem near the top and bottom in baseline coordinates.
        let stem = |b: &Bitmap, quarter: usize| {
            let y = usize::from(b.height) * quarter / 4;
            let row = b.pixels.chunks_exact(usize::from(b.width)).nth(y).unwrap();
            b.left + row.iter().position(|&v| v >= 128).unwrap() as i32
        };
        assert!(stem(italic, 1) - stem(regular, 1) > stem(italic, 3) - stem(regular, 3));
    }

    static FONT_FILE_READS: AtomicU32 = AtomicU32::new(0);

    fn counting_font_file(text: &CosmicTextSystem, id: FontId) -> Option<Vec<u8>> {
        FONT_FILE_READS.fetch_add(1, Ordering::Relaxed);
        CosmicTextSystem::font_file(text, id)
    }

    #[test]
    fn a_static_face_is_not_copied_whole_to_match_it() {
        let tmp = Folder::new();
        let mut page = LocalPage::load(
            &tmp.page("<p style='font:24px serif'>H</p><p style='font:24px sans-serif'>H</p>"),
            Engine::with_system_fonts(),
            counting_font_file,
        )
        .unwrap();
        page.layout([960., 540.], 1.).unwrap();
        let fonts = &page.parts().0.fonts;
        let axes = fonts.iter().filter(|f| !f.variations.is_empty()).count();
        if fonts.len() == axes {
            eprintln!("no static system font, skipping the whole-file match probe");
            return;
        }
        assert!(
            FONT_FILE_READS.load(Ordering::Relaxed) as usize <= axes,
            "matching a static face reread its file"
        );
    }
}
