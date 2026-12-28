//! A local page shares the terminal's device and glyph cache. Its white canvas occupies
//! the window below the symbols while the shell text is hidden.
//!
//! The shared renderer atlas can grow to 80 MiB. In `xiu-glyphs/src/atlas.rs`,
//! `DEFAULT_GPU_BYTES` budgets 1.25 MiB for a pair of 512 × 512 mask and colour
//! textures (R8 and RGBA8), and `MAX_RENDER_PAGES` allows 64 such pairs.
//! Allocated pages stay in the cache for its lifetime.

use std::sync::{Arc, Mutex};

pub use lhtml_display_list as display_list;
use lhtml_display_list::{Color, DisplayItem, DisplayList, ImageIndex, Radii, Rect, Size};
use xiu_draw::{DrawError, DrawReport, Drawer, Index, Target};
pub use xiu_draw::{ImageSource, PageGlyph, PageRasterizer, Rgba8Image, Stuck, stuck};
pub use xiu_glyphs as glyphs;
use xiu_glyphs::{GlyphCache, SharedDevice};

/// The host owns the document, fonts and resource policy. Layout and scrolling use CSS
/// pixels. Lending all three paint inputs together keeps the rasterizer and image source
/// paired with the list they serve.
pub trait PageSource: Send {
    /// Changes whenever the painted list changes. Sources without a counter
    /// use a structural comparison instead.
    fn paint_revision(&self) -> Option<u64> {
        None
    }

    /// A failed callback invalidates this session, including any pending draw.
    fn failed(&self) -> bool {
        false
    }
    fn layout(&mut self, viewport_css: [f32; 2], scale: f32) -> Result<(), String>;
    /// Interactive sources own their CSS origin between frames.
    fn origin(&self) -> Option<[f32; 2]> {
        None
    }
    fn document_size(&self) -> [f32; 2];
    fn set_scroll(&mut self, origin_css: [f32; 2]);
    /// The thumb of the window's scroll bar, from the upper left corner of what shows the page.
    fn thumb(&self) -> Option<(Rect, Color)> {
        None
    }
    fn parts(&mut self) -> (&DisplayList, &mut dyn PageRasterizer, &mut dyn ImageSource);
}

/// A list of the thumb alone, with round ends.
fn thumb_list((rect, color): (Rect, Color), [width, height]: [f32; 2]) -> DisplayList {
    let round = rect.width.min(rect.height) / 2.;
    let corner = Size {
        width: round,
        height: round,
    };
    let mut list = DisplayList::new(Size { width, height });
    list.push(DisplayItem::Rect {
        rect,
        color,
        radii: Some(Radii {
            top_left: corner,
            top_right: corner,
            bottom_right: corner,
            bottom_left: corner,
        }),
    });
    list
}

// Snapshot callers transfer an owned source. Windows share one with the input router.
impl PageSource for Box<dyn PageSource> {
    fn paint_revision(&self) -> Option<u64> {
        (**self).paint_revision()
    }

    fn failed(&self) -> bool {
        (**self).failed()
    }
    fn layout(&mut self, size: [f32; 2], scale: f32) -> Result<(), String> {
        (**self).layout(size, scale)
    }
    fn document_size(&self) -> [f32; 2] {
        (**self).document_size()
    }
    fn set_scroll(&mut self, origin: [f32; 2]) {
        (**self).set_scroll(origin)
    }
    fn parts(&mut self) -> (&DisplayList, &mut dyn PageRasterizer, &mut dyn ImageSource) {
        (**self).parts()
    }
}

pub type SharedSource = Arc<Mutex<dyn PageSource>>;

static STARTUP: Mutex<Option<SharedSource>> = Mutex::new(None);

/// Pass a loaded page through window startup until the first renderer owns it.
pub fn open_at_start(source: SharedSource) {
    *STARTUP.lock().expect("page startup slot") = Some(source);
}

/// Called by the first successfully started renderer. A later renderer starts empty.
pub fn take_at_start() -> Option<SharedSource> {
    STARTUP.lock().expect("page startup slot").take()
}

impl crate::Renderer {
    /// Release the previous drawer and its source together, including on close.
    pub fn set_page(&mut self, source: Option<SharedSource>) {
        self.page = source.map(|s| Page::shared(s, 0., &self.device, &self.queue));
    }
}

struct Prepared {
    scale: f32,
    revision: Option<u64>,
    original: Option<DisplayList>,
    packed: Option<DisplayList>,
    textures: Vec<wgpu::TextureView>,
    /// Of the list that is drawn. A faulty one has none, and the drawer says what is wrong with it.
    index: Option<Index>,
}

impl Prepared {
    fn matches(&self, list: &DisplayList, scale: f32, revision: Option<u64>) -> bool {
        self.scale == scale
            && self.revision == revision
            && (revision.is_some() || self.original.as_ref() == Some(list))
    }

    fn new(
        drawer: &Drawer,
        list: &DisplayList,
        scale: f32,
        side: u32,
        revision: Option<u64>,
    ) -> Self {
        let mut copy = list.clone();
        // The drawer already composites polygon layers on the GPU. If asked
        // to rasterize one, discard the partial copy and draw the original.
        // Offscreen readback here would also reset the terminal's glyph pins.
        let pictures = copy.prepare_for_draw::<PrepareError>(scale, side, |_, _| Err(PrepareError));
        let textures = pictures
            .ok()
            .and_then(|p| drawer.upload_pictures(p).ok())
            .unwrap_or_default();
        let packed = (!textures.is_empty()).then(|| {
            copy.items.shrink_to_fit();
            copy
        });
        Self {
            scale,
            revision,
            original: revision.is_none().then(|| list.clone()),
            index: Index::new(packed.as_ref().unwrap_or(list), scale).ok(),
            packed,
            textures,
        }
    }
}

struct PrepareError;
impl From<display_list::ValidationError> for PrepareError {
    fn from(_: display_list::ValidationError) -> Self {
        Self
    }
}

struct FrameImages<'a> {
    source: &'a mut dyn ImageSource,
    base: usize,
    textures: &'a [wgpu::TextureView],
}

impl ImageSource for FrameImages<'_> {
    fn uploaded(&self, index: ImageIndex) -> Option<&wgpu::TextureView> {
        match (index.0 as usize).checked_sub(self.base) {
            Some(i) => self.textures.get(i),
            None => self.source.uploaded(index),
        }
    }

    fn name(&self, index: ImageIndex) -> Option<u64> {
        self.source.name(index)
    }

    fn image(&mut self, index: ImageIndex) -> Option<Rgba8Image> {
        self.source.image(index)
    }
}

/// A page in a window, with what is kept of it from frame to frame.
pub struct Page {
    prepared: Option<Prepared>,
    source: SharedSource,
    drawer: Drawer,
    origin: [f32; 2],
    layout: Option<([f32; 2], f32)>,
    // One bit per DrawError kind. Never retain page-provided messages.
    errors: u8,
    warned_layout: bool,
}

impl Page {
    pub(crate) fn failed(&self) -> bool {
        self.source.lock().map_or(true, |s| s.failed())
    }

    /// Snapshot tests own a page. The window path shares one (`shared`).
    pub(crate) fn new(
        source: Box<dyn PageSource>,
        scroll_y: f32,
        device: &SharedDevice,
        queue: &wgpu::Queue,
    ) -> Self {
        Self::shared(Arc::new(Mutex::new(source)), scroll_y, device, queue)
    }

    pub fn shared(
        source: SharedSource,
        scroll_y: f32,
        device: &SharedDevice,
        queue: &wgpu::Queue,
    ) -> Self {
        Self {
            source,
            prepared: None,
            drawer: Drawer::new(device, queue),
            origin: [0., scroll_y],
            layout: None,
            errors: 0,
            warned_layout: false,
        }
    }

    fn warn_once(&mut self, error: DrawError, format: wgpu::TextureFormat) {
        let bit = match error {
            DrawError::InvalidList(_) => 1,
            DrawError::InvalidScale => 2,
            DrawError::InvalidTarget => 4,
            DrawError::TargetTooLarge => 8,
            DrawError::Budget(_) => 16,
            DrawError::Cache(_) => 32,
            DrawError::Readback(_) => 64,
            DrawError::UnknownVersion(_) | DrawError::UnknownItem => 128,
        };
        if self.errors & bit == 0 {
            self.errors |= bit;
            log::warn!("could not draw the page on a {format:?} target: {error}");
        }
    }

    pub(crate) fn preload_strikes(
        &mut self,
        size: (u32, u32),
        scale: f64,
        format: wgpu::TextureFormat,
    ) -> Vec<glyphs::Strike> {
        let room = (xiu_core::grid::margins(scale).top, 0);
        if self
            .layout_viewport(size, room, scale as f32, format)
            .is_none()
        {
            return Vec::new();
        }
        let mut source = self.source.lock().expect("page");
        let (list, rasterizer, _) = source.parts();
        // A failed preload is only a cold start. draw reports invalid lists.
        xiu_draw::page_strikes(list, scale as f32, rasterizer).unwrap_or_default()
    }

    fn layout_viewport(
        &mut self,
        size: (u32, u32),
        (top, bottom): (u32, u32),
        scale: f32,
        format: wgpu::TextureFormat,
    ) -> Option<[u32; 4]> {
        let height = size.1.saturating_sub(top).saturating_sub(bottom);
        let width = size.0;
        if width == 0 || height == 0 {
            return None;
        }
        if !matches!(
            format,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
        ) {
            self.warn_once(DrawError::InvalidTarget, format);
            return None;
        }
        if !scale.is_finite() || scale <= 0. {
            self.warn_once(DrawError::InvalidScale, format);
            return None;
        }
        let viewport = [width as f32 / scale, height as f32 / scale];
        if !viewport.iter().all(|side| side.is_finite()) {
            self.warn_once(DrawError::InvalidScale, format);
            return None;
        }
        let mut source = self.source.lock().ok()?;
        if source.failed() {
            return None;
        }
        if self.layout != Some((viewport, scale)) {
            if let Err(why) = source.layout(viewport, scale) {
                self.layout = None;
                if !self.warned_layout {
                    log::warn!("could not lay out the page: {why}");
                    self.warned_layout = true;
                }
                return None;
            }
            self.layout = Some((viewport, scale));
            self.origin = source.origin().unwrap_or(self.origin);
            let extent = source.document_size();
            for axis in 0..2 {
                self.origin[axis] = self.origin[axis]
                    .max(0.)
                    .min((extent[axis] - viewport[axis]).max(0.));
            }
            source.set_scroll(self.origin);
        }
        self.origin = source.origin().unwrap_or(self.origin);
        (!source.failed()).then_some([0, top, width, height])
    }

    /// Called after Painter::paint submitted the terminal. The frame's pins remain live
    /// through this submit. The caller can still present if layout or drawing failed.
    /// `room` is what the page leaves free of the window at its top and at its bottom.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cache: &mut GlyphCache,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        room: (u32, u32),
        scale: f32,
        overlay: bool,
    ) -> Option<DrawReport> {
        if overlay {
            return None;
        }
        let rect = self.layout_viewport(size, room, scale, format)?;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Xiu page"),
        });
        let mut source = self.source.lock().ok()?;
        let revision = source.paint_revision();
        let (list, rasterizer, images) = source.parts();
        let prepared = self
            .prepared
            .take()
            .filter(|p| p.matches(list, scale, revision));
        let prepared = self.prepared.insert(prepared.unwrap_or_else(|| {
            Prepared::new(
                &self.drawer,
                list,
                scale,
                device.limits().max_texture_dimension_2d,
                revision,
            )
        }));
        let mut images = FrameImages {
            source: images,
            base: list.images.len(),
            textures: &prepared.textures,
        };
        let drawing = prepared.packed.as_ref().unwrap_or(list);
        rasterizer.bind_faces(&drawing.fonts);
        let result = self.drawer.draw_near(
            drawing,
            prepared.index.as_ref(),
            scale,
            cache,
            rasterizer,
            &mut images,
            Target {
                encoder: &mut encoder,
                view,
                format,
                size: [size.0, size.1],
                rect: Some(rect),
                origin: self.origin,
                underlay: Some(Color::rgba(255, 255, 255, 255)),
            },
        );
        rasterizer.bind_faces(&list.fonts);
        if source.failed() {
            return None;
        }
        let thumb = source.thumb();
        drop(source);
        let result = result.and_then(|report| {
            if let Some(thumb) = thumb {
                let shown = [rect[2], rect[3]].map(|side| side as f32 / scale);
                self.drawer.draw_over(
                    &thumb_list(thumb, shown),
                    scale,
                    cache,
                    Target {
                        encoder: &mut encoder,
                        view,
                        format,
                        size: [size.0, size.1],
                        rect: Some(rect),
                        origin: [0.; 2],
                        underlay: None,
                    },
                )?;
            }
            Ok(report)
        });
        match result {
            Ok(report) => {
                {
                    let _submit = xiu_perf::span("gpu.submit");
                    queue.submit([encoder.finish()]);
                }
                Some(report)
            }
            Err(error) => {
                self.warn_once(error, format);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{FORMAT, read_pixels, snapshot_texture};

    /// Where the faces were that it was given.
    #[derive(Default)]
    struct Faces(Vec<usize>);

    impl PageRasterizer for Faces {
        fn bind_faces(&mut self, faces: &[display_list::FontDescriptor]) {
            self.0.push(faces.as_ptr().addr());
        }
        fn rasterize(
            &mut self,
            _: &display_list::FontDescriptor,
            _: &glyphs::GlyphKey,
        ) -> PageGlyph {
            PageGlyph::MissingFace
        }
    }

    struct Cells {
        revision: Option<u64>,
        list: DisplayList,
        fonts: Faces,
        images: (),
    }

    impl PageSource for Cells {
        fn paint_revision(&self) -> Option<u64> {
            self.revision
        }
        fn layout(&mut self, _: [f32; 2], _: f32) -> Result<(), String> {
            Ok(())
        }
        fn document_size(&self) -> [f32; 2] {
            [300., 120.]
        }
        fn set_scroll(&mut self, _: [f32; 2]) {}
        fn parts(&mut self) -> (&DisplayList, &mut dyn PageRasterizer, &mut dyn ImageSource) {
            (&self.list, &mut self.fonts, &mut self.images)
        }
    }

    #[test]
    fn three_dense_grids_reuse_three_uploads_until_a_cell_or_scale_changes() {
        let Some(gpu) = xiu_draw::headless_device() else {
            return;
        };
        let (device, queue) = (&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(device, queue);
        // Keep all three columns visible even at 1.5x.
        let size = (450, 180);
        let texture = snapshot_texture(device, FORMAT, size.0, size.1);
        let view = texture.create_view(&Default::default());
        let mut list = DisplayList::new(Size {
            width: 300.,
            height: 120.,
        });
        // The generated indices must start after the source's image table.
        list.images.push(display_list::ImageDescriptor {
            url: "icon.png".into(),
            width: 1,
            height: 1,
            media_type: None,
            fingerprint: None,
        });
        for left in [0, 100, 200] {
            for y in 0..120 {
                for x in 0..100 {
                    list.push(DisplayItem::Rect {
                        rect: Rect::new(left as f32 + x as f32, y as f32, 1., 1.),
                        color: Color::rgba(left, x, y, 255),
                        radii: None,
                    });
                }
            }
        }
        let source = Arc::new(Mutex::new(Cells {
            revision: None,
            list,
            fonts: Faces::default(),
            images: (),
        }));
        let mut page = Page::shared(source.clone(), 0., device, queue);
        let mut frame = |scale| {
            cache.begin_frame();
            let report = page
                .draw(
                    device,
                    queue,
                    &mut cache,
                    &view,
                    FORMAT,
                    size,
                    (0, 0),
                    scale,
                    false,
                )
                .unwrap();
            assert_eq!(report.skipped, xiu_draw::Skipped::default());
            assert_eq!(report.draws, 4, "white underlay and three images");
            let pixels = read_pixels(device, queue, &texture, size.0, size.1, gpu.backend).unwrap();
            (page.prepared.as_ref().unwrap().textures.clone(), pixels)
        };
        let (first, pixels) = frame(1.);
        assert_eq!(first.len(), 3);
        assert_eq!(&pixels[804..808], &[200, 1, 0, 255]);
        assert_eq!(frame(1.).0, first);
        {
            let mut source = source.lock().unwrap();
            assert_eq!(source.list.items.len(), 36000);
            assert_eq!(source.list.images.len(), 1);
            let DisplayItem::Rect { color, .. } = &mut source.list.items[0] else {
                panic!()
            };
            *color = Color::WHITE;
        }
        let (changed, pixels) = frame(1.);
        assert_ne!(first, changed);
        assert_eq!(&pixels[..4], &[255; 4]);
        let (scaled, _) = frame(1.5);
        assert_eq!(scaled[0].texture().width(), 150);
    }

    /// A page with a counter is not compared: it must be drawn anew when the counter moves, or
    /// it would stand still under the user's hands. Its text comes from the copy's faces, which
    /// the rasterizer knows by their place: it is told of them, and of the page's own after.
    #[test]
    fn a_counter_that_moved_draws_anew_and_the_faces_of_the_copy_are_known() {
        let Some(gpu) = xiu_draw::headless_device() else {
            return;
        };
        let (device, queue) = (&gpu.device, &gpu.queue);
        let mut cache = GlyphCache::for_renderer(device, queue);
        let texture = snapshot_texture(device, FORMAT, 300, 120);
        let view = texture.create_view(&Default::default());
        let mut list =
            DisplayList::from_bytes(include_bytes!("../../xiu-draw/tests/fixtures/hello.lhdl"))
                .unwrap();
        assert!(!list.fonts.is_empty());
        list.items.clear();
        for (x, y) in (0..120).flat_map(|y| (0..100).map(move |x| (x, y))) {
            list.push(DisplayItem::Rect {
                rect: Rect::new(f32::from(x), f32::from(y), 1., 1.),
                color: Color::rgba(0, x, y, 255),
                radii: None,
            });
        }
        let source = Arc::new(Mutex::new(Cells {
            revision: Some(1),
            list,
            fonts: Faces::default(),
            images: (),
        }));
        let mut page = Page::shared(source.clone(), 0., device, queue);
        let mut frame = || {
            cache.begin_frame();
            page.draw(
                device,
                queue,
                &mut cache,
                &view,
                FORMAT,
                (300, 120),
                (0, 0),
                1.,
                false,
            )
            .unwrap();
            let pixels = read_pixels(device, queue, &texture, 300, 120, gpu.backend).unwrap();
            let textures = page.prepared.as_ref().unwrap().textures.clone();
            (textures, <[u8; 4]>::try_from(&pixels[..4]).unwrap())
        };
        let (first, corner) = frame();
        assert_eq!((first.len(), corner), (1, [0, 0, 0, 255]));
        {
            let mut source = source.lock().unwrap();
            let own = source.list.fonts.as_ptr().addr();
            let [copy, after] = source.fonts.0[..] else {
                panic!("{:?}", source.fonts.0)
            };
            assert!(copy != own && after == own);
            let DisplayItem::Rect { color, .. } = &mut source.list.items[0] else {
                panic!()
            };
            *color = Color::WHITE;
        }
        assert_eq!(frame().0, first, "the counter stands still");
        source.lock().unwrap().revision = Some(2);
        let (second, corner) = frame();
        assert_ne!(second, first);
        assert_eq!(corner, [255; 4]);
    }
}
