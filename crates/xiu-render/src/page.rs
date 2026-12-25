//! A local page shares the terminal's device and glyph cache. Its white canvas occupies
//! the window below the symbols while the shell text is hidden.
//!
//! The shared renderer atlas can grow to 80 MiB. In `xiu-glyphs/src/atlas.rs`,
//! `DEFAULT_GPU_BYTES` budgets 1.25 MiB for a pair of 512 × 512 mask and colour
//! textures (R8 and RGBA8), and `MAX_RENDER_PAGES` allows 64 such pairs.
//! Allocated pages stay in the cache for its lifetime.

use std::sync::{Arc, Mutex};

pub use lhtml_display_list as display_list;
use lhtml_display_list::{Color, DisplayList};
use xiu_draw::{DrawError, DrawReport, Drawer, Target};
pub use xiu_draw::{ImageSource, PageGlyph, PageRasterizer, Rgba8Image, Stuck, stuck};
pub use xiu_glyphs as glyphs;
use xiu_glyphs::{GlyphCache, SharedDevice};

/// The host owns the document, fonts and resource policy. Layout and scrolling use CSS
/// pixels. Lending all three paint inputs together keeps the rasterizer and image source
/// paired with the list they serve.
pub trait PageSource: Send {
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
    fn parts(&mut self) -> (&DisplayList, &mut dyn PageRasterizer, &mut dyn ImageSource);
}

// Snapshot callers transfer an owned source. Windows share one with the input router.
impl PageSource for Box<dyn PageSource> {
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

pub(crate) struct Page {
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

    pub(crate) fn shared(
        source: SharedSource,
        scroll_y: f32,
        device: &SharedDevice,
        queue: &wgpu::Queue,
    ) -> Self {
        Self {
            source,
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
    pub(crate) fn draw(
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
        let (list, rasterizer, images) = source.parts();
        let result = self.drawer.draw(
            list,
            scale,
            cache,
            rasterizer,
            images,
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
        if source.failed() {
            return None;
        }
        drop(source);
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
