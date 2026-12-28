//! Xiu's drawing surface and the shell drawn on it: wgpu on Vulkan, with wgpu's OpenGL as the
//! fallback. No other wgpu backend is compiled in (xiu-render's Cargo.toml turns wgpu's default
//! features off and names the backends), and each attempt's instance is limited to the one backend
//! it tries.
//!
//! Every frame clears the surface black and draws the shell's view on it ([`paint`]); a resize
//! reconfigures the surface before the next frame, so nothing is stretched. The same painter
//! draws a snapshot off-screen, without a window ([`snapshot`]).
//!
//! Behind the text, in the frame's first pass, the background scheme chosen is drawn: the app hands
//! the renderer its schemes ([`Renderer::set_schemes`], an `xiu_scheme::Registry`), the shell
//! chooses among them (`scheme set`: [`Renderer::set_scheme`]), and xiu-scheme's host runs the one
//! chosen ([`paint`]).

mod builtin;
mod card;
pub use card::{Card, CardId};
pub mod cells;
pub use cells::CellLook;
mod contrast;
pub mod fonts;
pub mod glyphs;
pub mod viewport;
pub use viewport::TermExtras;

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use xiu_draw::device_descriptor;
pub use xiu_draw::wgpu_backends;
use xiu_glyphs::GlyphCache;
mod persistence;

use xiu_core::RenderBackend;
use xiu_core::controls::Chrome;
use xiu_core::frame::{Acquired, FrameOutcome, FrameSurface, Making, present};
use xiu_core::grid::{CellSize, Margins, fit_surface};
use xiu_core::scene::{Camera, Grid, Pose};
use xiu_core::shell::View;

pub mod backdrop;
mod console;
pub mod errors;
pub use errors::{Errors, GraphicsError, GraphicsFault};
pub mod glass;
pub use glass::{Composed, Glass, Host, Solid};
pub mod headless;
mod letters;
#[cfg(feature = "page")]
pub mod page;
pub mod paint;
pub use paint::Prepared;
pub use paint::chrome::{
    Caret, Ground, Ink, Place, RowBlock, RowItem, RowLook, Shown, StripEnd, TabBars, TabHits,
    TabLabel, Widgets, find_band, menu_layout, right_floor, status_band, title_place,
};
pub mod scene;
pub mod snapshot;
pub mod toggle;
pub mod tube;
mod view_term;

use paint::Painter;

/// Why no renderer could start: each one tried, and what failed.
#[derive(Debug)]
pub struct StartError {
    pub failures: Vec<(RenderBackend, String)>,
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self
            .failures
            .iter()
            .map(|(b, why)| format!("{b}: {why}"))
            .collect();
        write!(f, "no renderer started ({})", parts.join("; "))
    }
}

impl std::error::Error for StartError {}

/// A running renderer: the surface on the window, the device and the
/// painter that draws the shell on it.
pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: xiu_glyphs::SharedDevice,
    lost: Arc<AtomicBool>,
    errors: Errors,
    glyph_cache: GlyphCache,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// How the surface can be composed with what is behind the window, and how it is while the
    /// window is solid: as it was configured at the start.
    alpha_modes: Vec<wgpu::CompositeAlphaMode>,
    solid_alpha: wgpu::CompositeAlphaMode,
    backend: RenderBackend,
    adapter: wgpu::AdapterInfo,
    /// To ask again what the surface offers: that can change while the window is there.
    offers: wgpu::Adapter,
    painter: Painter,
    presented: Presented,
    /// The frame in the making while somebody asked for its time ([`Renderer::time_frame`]).
    making: Option<Making>,
    #[cfg(feature = "page")]
    page: Option<page::Page>,
}

/// Publish the panel and the row of tabs together, only after queue.present.
#[derive(Default)]
struct Presented {
    panel: Option<(Camera, Grid)>,
    tabs: TabHits,
    caret: Option<xiu_core::menu::Rect>,
    /// When a timed frame was handed over, and how long it took to make.
    made: Option<(Instant, Duration)>,
}

impl Presented {
    fn update(&mut self, painter: &mut Painter) {
        self.panel = painter.submitted;
        self.caret = painter.caret;
        // Return the old button allocation to the next layout pass.
        std::mem::swap(&mut self.tabs, &mut painter.tab_hits);
    }
}

/// What one renderer attempt gave before its painter is made.
struct Started {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    errors: Errors,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    alpha_modes: Vec<wgpu::CompositeAlphaMode>,
    backend: RenderBackend,
    adapter: wgpu::AdapterInfo,
    offers: wgpu::Adapter,
    anisotropy: u16,
}

/// What a solid window has where its surface is composed by its alpha, `always` or as it is configured: all of it.
fn solid_glass(mode: wgpu::CompositeAlphaMode, always: bool) -> Option<Glass> {
    (always || mode == wgpu::CompositeAlphaMode::PreMultiplied).then_some(Glass::FULL)
}

/// Set once `device` is lost.
fn watch_loss(device: &wgpu::Device) -> Arc<AtomicBool> {
    let lost = Arc::new(AtomicBool::new(false));
    let told = lost.clone();
    device.set_device_lost_callback(move |reason, _| {
        log::debug!("the graphics device is gone: {reason:?}");
        told.store(true, Ordering::Release);
    });
    lost
}

/// Configures `surface` for `adapter` and `device` at `size` (within the device's largest
/// texture), in a format that is not sRGB when the surface offers one, else its first. With it,
/// the ways the surface can be composed with what is behind the window ([`glass::at_start`]).
fn configure(
    surface: &wgpu::Surface<'static>,
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    size: (u32, u32),
) -> Result<(wgpu::SurfaceConfiguration, Vec<wgpu::CompositeAlphaMode>), String> {
    let (w, h) = fit_surface(size, device.limits().max_texture_dimension_2d);
    let mut config = surface
        .get_default_config(adapter, w, h)
        .ok_or_else(|| "the adapter cannot present to this window".to_string())?;
    let offered = surface.get_capabilities(adapter);
    config.format = pick_format(&offered.formats, config.format);
    // Fifo is always there; it paces frames to the display and does not tear
    config.present_mode = wgpu::PresentMode::AutoVsync;
    config.alpha_mode = glass::at_start(&offered.alpha_modes, config.alpha_mode, cfg!(windows));
    surface.configure(device, &config);
    Ok((config, offered.alpha_modes))
}

/// The surface's format: the first the surface offers that is not sRGB, so the text is blended
/// as other terminals blend it (in sRGB, not linear light, which thickens light text
/// on black); else the default.
pub fn pick_format(
    offered: &[wgpu::TextureFormat],
    default: wgpu::TextureFormat,
) -> wgpu::TextureFormat {
    offered
        .iter()
        .copied()
        .find(|f| {
            matches!(
                f,
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
            )
        })
        .unwrap_or(default)
}

impl Renderer {
    /// Use the high contrast palette for window widgets.
    pub fn set_high_contrast(&mut self, enabled: bool) {
        self.painter.high_contrast = enabled;
    }
    /// Which set of colours the row of tabs has.
    pub fn set_row_look(&mut self, look: RowLook) {
        self.painter.row_look = look;
    }
    /// Tries each backend in `order` on the window `target` until one gives a surface, an
    /// adapter that can present to it, and a device; the shell is drawn with `glyphs` at `scale`.
    /// `display` gives the platform's display handle for each attempt (winit's
    /// `OwnedDisplayHandle`); `size` is the surface's size in physical pixels.
    pub fn start<T, D>(
        target: T,
        display: impl Fn() -> D,
        size: (u32, u32),
        order: &[RenderBackend],
        glyphs: Box<dyn glyphs::GlyphSource>,
        scale: f64,
    ) -> Result<Renderer, StartError>
    where
        T: Into<wgpu::SurfaceTarget<'static>> + Clone,
        D: wgpu::rwh::HasDisplayHandle + fmt::Debug + Send + Sync + 'static,
    {
        let preload = persistence::Preload::start(glyphs::strike(glyphs.as_ref(), scale));
        let mut failures = Vec::new();
        for &backend in order {
            match Self::try_backend(target.clone(), display(), size, backend) {
                Ok(started) => return Ok(Self::finish(started, glyphs, scale, preload)),
                Err(why) => {
                    log::warn!("{backend} could not draw: {why}");
                    failures.push((backend, why));
                }
            }
        }
        Err(StartError { failures })
    }

    fn try_backend<T, D>(
        target: T,
        display: D,
        size: (u32, u32),
        backend: RenderBackend,
    ) -> Result<Started, String>
    where
        T: Into<wgpu::SurfaceTarget<'static>>,
        D: wgpu::rwh::HasDisplayHandle + fmt::Debug + Send + Sync + 'static,
    {
        let mut desc = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display));
        desc.backends = wgpu_backends(backend);
        let instance = wgpu::Instance::new(desc);
        let surface = instance
            .create_surface(target)
            .map_err(|e| format!("no surface: {e}"))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("no adapter: {e}"))?;
        let info = adapter.get_info();
        if !wgpu_backends(backend).contains(info.backend.into()) {
            return Err(format!("the adapter is {:?}, not {backend}", info.backend));
        }
        let (device, queue) =
            pollster::block_on(adapter.request_device(&device_descriptor(&adapter)))
                .map_err(|e| format!("no device: {e}"))?;
        let errors = Errors::watch(&device);
        let (config, alpha_modes) = configure(&surface, &adapter, &device, size)?;
        if let Some(error) = errors.take() {
            // The next backend may do it.
            return Err(error.to_string());
        }
        Ok(Started {
            surface,
            device,
            errors,
            queue,
            config,
            alpha_modes,
            backend,
            adapter: info,
            anisotropy: xiu_draw::anisotropy(&adapter),
            offers: adapter,
        })
    }

    fn finish(
        started: Started,
        #[allow(unused_mut)] mut glyphs: Box<dyn glyphs::GlyphSource>,
        scale: f64,
        preload: persistence::Preload,
    ) -> Renderer {
        let Started {
            surface,
            device,
            errors,
            queue,
            config,
            alpha_modes,
            backend,
            adapter,
            offers,
            anisotropy,
        } = started;
        log::info!(
            "drawing with {backend} on {} ({:?}, driver {} {}), {:?} at {}x{}",
            adapter.name,
            adapter.device_type,
            adapter.driver,
            adapter.driver_info,
            config.format,
            config.width,
            config.height
        );
        log::info!(
            "the surface can be composed as {alpha_modes:?}, and is as {:?} while it is solid",
            config.alpha_mode
        );
        let lost = watch_loss(&device);
        errors.step();
        let device = xiu_glyphs::SharedDevice::new(device);
        #[allow(unused_mut)]
        let mut glyph_cache = GlyphCache::for_renderer(&device, &queue);
        #[cfg(feature = "page")]
        #[allow(unused_mut)]
        let mut page =
            page::take_at_start().map(|source| page::Page::shared(source, 0., &device, &queue));
        #[cfg(feature = "page")]
        let preload = preload.with_page(
            page.as_mut(),
            (config.width, config.height),
            scale,
            config.format,
        );
        preload.finish(&device, &mut glyph_cache, glyphs.as_mut());
        let mut painter = Painter::new(&device, &queue, &glyph_cache, config.format, glyphs, scale);
        painter.set_anisotropy(anisotropy);
        painter.set_glass(solid_glass(config.alpha_mode, false));
        Renderer {
            presented: Presented::default(),
            making: None,
            #[cfg(feature = "page")]
            page,
            glyph_cache,
            surface,
            device,
            lost,
            errors,
            queue,
            solid_alpha: config.alpha_mode,
            config,
            alpha_modes,
            backend,
            adapter,
            offers,
            painter,
        }
    }

    /// Whether a window on `host` can be see-through with this renderer, or why not.
    pub fn see_through(&self, host: Host) -> Result<(), Solid> {
        glass::compose(&self.alpha_modes, self.backend, host).map(|_| ())
    }

    /// The ground of the window from the next frame on: see-through as `glass` says, where the
    /// surface of a window on `host` can be composed with what is behind it; else solid, with
    /// why. Nothing is done while what is asked stays the same, and the surface is configured
    /// again only when the way it is composed changes: a solid window keeps the way it had.
    pub fn set_glass(&mut self, glass: Option<Glass>, host: Host) -> Result<(), Solid> {
        let composed = glass
            .map(|_| glass::compose(&self.alpha_modes, self.backend, host))
            .transpose();
        let mode = match composed {
            Ok(Some(Composed::Named(mode))) => mode,
            _ => glass::still_offered(&self.alpha_modes, self.solid_alpha),
        };
        let solid = solid_glass(self.solid_alpha, host.always_by_alpha());
        self.painter
            .set_glass(glass.filter(|_| composed.is_ok()).or(solid));
        if self.config.alpha_mode != mode {
            self.config.alpha_mode = mode;
            self.configure_again();
            log::info!("the surface is composed as {:?}", self.config.alpha_mode);
            if self.config.alpha_mode != mode {
                self.painter.set_glass(solid);
                return composed.and(Err(Solid::NoMode));
            }
        }
        composed.map(|_| ())
    }

    /// Configures the surface as `config` says, but never with a mode that it no longer offers: the window is solid
    /// then, and [`Renderer::see_through`] knows it.
    fn configure_again(&mut self) {
        self.alpha_modes = self.surface.get_capabilities(&self.offers).alpha_modes;
        self.config.alpha_mode = glass::still_offered(&self.alpha_modes, self.config.alpha_mode);
        self.errors.step();
        self.surface.configure(&self.device, &self.config);
    }

    /// Pass the window's transient pose before preparing either shell or tab.
    pub fn set_scene(&mut self, pose: Pose, refresh: bool) {
        self.painter.set_scene(pose, refresh);
    }

    /// A missed frame leaves pointing tied to the image still on screen.
    pub fn last_presented(&self) -> Option<(Camera, Grid)> {
        self.presented.panel
    }

    /// The caret of the search field or the address prompt in the presented frame, in surface
    /// pixels, while one is open.
    pub fn field_caret(&self) -> Option<xiu_core::menu::Rect> {
        self.presented.caret
    }

    /// Reserve the line of the row of tabs beside the native grid, including on root.
    pub fn set_tab_bars(&mut self, shown: bool) {
        self.painter.set_tab_bars(shown);
    }

    /// Where the row of tabs stands. Whether that moved it: the grid is another one then.
    pub fn set_row_at(&mut self, at: xiu_core::controls::RowAt) -> bool {
        self.painter.set_row_at(at)
    }

    pub fn row_at(&self) -> xiu_core::controls::RowAt {
        self.painter.row_at
    }

    /// The row of tabs of the presented frame, with what stands beside it or in its place.
    pub fn tab_hits(&self) -> &TabHits {
        &self.presented.tabs
    }

    /// The scale the window is drawn at.
    pub fn scale(&self) -> f64 {
        self.painter.scale()
    }

    /// The height of the title strip.
    pub fn title_height(&self) -> u32 {
        self.painter.header_margins().top.min(self.size().1)
    }

    pub fn set_post_pass(&mut self, post: Option<Box<dyn scene::PostPass>>) {
        self.painter.set_post_pass(post);
    }

    /// The tab's text as an old tube television shows it while it is switched on or off, at
    /// `moment`: its level (0 dark, 1 the clear picture: [`tube`]) and where the circuits have
    /// the beam. None at rest, then nothing of it is drawn.
    pub fn set_tube(&mut self, moment: Option<xiu_core::overlay::Moment>) {
        self.painter.set_tube(moment);
    }

    /// Makes ready what the first moment given to [`Renderer::set_tube`] needs, on another thread, so that its frame
    /// takes no longer than the next one. Not with OpenGL: two threads would wait for its one context.
    pub fn make_tube_ready(&mut self) {
        if self.backend == RenderBackend::Vulkan {
            self.painter.make_tube_ready(&self.device);
        }
    }

    /// Times the next frame, whose making began at `start`. Without a start no clock is read.
    ///
    /// The time ends where the finished frame is handed to the system, just before `queue.present`, and leaves out the
    /// wait for the screen, which is in `get_current_texture`. What the graphics card does with the frame afterwards
    /// is not in it.
    pub fn time_frame(&mut self, start: Option<Instant>) {
        self.making = start.map(Making::start);
    }

    /// How long the frame took that was asked for with [`Renderer::time_frame`], once it was handed over.
    pub fn frame_time(&mut self) -> Option<(Instant, Duration)> {
        self.presented.made.take()
    }

    fn waits(&mut self, waits: bool) {
        if let Some(making) = &mut self.making {
            making.wait(Instant::now(), waits);
        }
    }

    /// Whether the device is gone (the driver reset, was updated, or ran out of memory). Every
    /// frame is missed from then on, without an error of its own: only a new renderer draws.
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    /// What the graphics library reported without being asked. The frame is not to be trusted then, and only a new
    /// renderer draws.
    pub fn errors(&self) -> &Errors {
        &self.errors
    }

    pub fn backend(&self) -> RenderBackend {
        self.backend
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter.name
    }

    /// The graphics card that draws the window, where the graphics library says which one that is.
    pub fn card(&self) -> Option<Card> {
        Card::of(&self.offers)
    }

    /// The surface's size now, in physical pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// The size of one cell of the grid, in physical pixels.
    pub fn cell(&self) -> CellSize {
        self.painter.cell()
    }

    /// The margins around the grid, in physical pixels (the top one below the overlay's circle).
    pub fn margins(&self) -> Margins {
        self.painter.margins()
    }

    /// What a page leaves free of the window: the title strip, and the row of tabs at the top or at the bottom.
    pub fn page_room(&self) -> (u32, u32) {
        self.painter.page_room()
    }

    /// The grid's columns and rows on the surface as it is now.
    pub fn grid(&self) -> (usize, usize) {
        self.painter.grid(self.size())
    }

    /// The text at the monitor's new scale factor.
    pub fn set_scale(&mut self, scale: f64) {
        self.painter.set_scale(scale);
    }

    /// Rebuild the active grid at the current monitor scale. Hit targets
    /// continue to refer to the previous frame until the new one presents.
    pub fn set_console(&mut self, console: &xiu_core::grid::Console) -> bool {
        self.painter.set_console(console)
    }

    /// Installs the schemes for a live surface. Their clocks start on the first visible frame.
    pub fn set_schemes(&mut self, schemes: paint::Schemes) {
        self.errors.step();
        self.painter.set_schemes(&self.device, &self.queue, schemes);
        self.painter.live_schemes(None);
    }

    /// Selects a registered scheme or `none`. GPU work waits for a visible animated frame.
    pub fn set_scheme(&mut self, name: &str) -> bool {
        self.painter.set_scheme(name)
    }

    pub fn scheme_refresh(&mut self, seconds: Option<f64>) {
        self.painter.live_schemes(seconds);
    }

    pub fn pause_scheme(&mut self) {
        self.painter.pause_scheme();
    }

    pub fn scheme_active(&self) -> bool {
        self.painter.scheme_active()
    }

    pub fn take_scheme_notices(&mut self) -> Vec<String> {
        self.painter.take_scheme_notices()
    }

    /// Fits the surface to the window's new inner size (a minimised window, 0x0, is skipped),
    /// within the largest texture the device holds.
    pub fn resize(&mut self, size: (u32, u32)) {
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let size = fit_surface(size, self.device.limits().max_texture_dimension_2d);
        if size == self.size() {
            return;
        }
        self.config.width = size.0;
        self.config.height = size.1;
        self.configure_again();
    }

    /// Draws a frame of `view` and says whether it was presented: a surface out of date or lost
    /// is reconfigured and asked once more, a timeout asked once more
    /// (`xiu_core::frame::present`); when no frame was presented the caller asks for a redraw
    /// now, or once the window can be seen again.
    /// Behind the text, the animation as it is `animation` seconds in, or none; in the upper-left
    /// corner the four symbols (the overlay's circle, then the window's controls: the triangle,
    /// the square, the X), coloured or grey as `chrome` has them (`xiu_core::controls`).
    pub fn render(&mut self, view: &View, animation: Option<f64>, chrome: Chrome) -> FrameOutcome {
        self.render_with_widgets(view, animation, chrome, Widgets::default())
    }

    pub fn menu_layout(&self, menu: &xiu_core::menu::Menu) -> xiu_core::menu::Layout {
        paint::chrome::menu_layout(menu, self.size(), self.cell(), self.painter.scale())
    }

    /// Root and the hidden-text view can both own a question.
    pub fn render_with_widgets(
        &mut self,
        view: &View,
        animation: Option<f64>,
        chrome: Chrome,
        widgets: Widgets<'_>,
    ) -> FrameOutcome {
        present(&mut WgpuSurface {
            renderer: self,
            input: SurfaceInput::View(view),
            animation,
            chrome,
            widgets,
        })
    }

    /// Record console texture updates while the caller holds the terminal lock.
    pub fn prepare_term(
        &mut self,
        term: &xiu_term::Term,
        look: CellLook,
        extras: &TermExtras,
    ) -> Prepared {
        let size = self.size();
        self.errors.step();
        self.glyph_cache.begin_frame();
        self.painter.prepare_viewport(
            &self.device,
            &self.queue,
            &mut self.glyph_cache,
            size,
            term,
            look,
            extras,
        )
    }

    /// Acquire and present after unlocking. Surface retries reuse the recorded repaint.
    pub fn present_prepared(
        &mut self,
        prepared: Prepared,
        animation: Option<f64>,
        chrome: Chrome,
        widgets: Widgets<'_>,
    ) -> FrameOutcome {
        present(&mut WgpuSurface {
            renderer: self,
            input: SurfaceInput::Prepared(&mut Some(prepared)),
            animation,
            chrome,
            widgets,
        })
    }

    fn draw(
        &mut self,
        frame: wgpu::SurfaceTexture,
        input: &mut SurfaceInput<'_>,
        animation: Option<f64>,
        chrome: Chrome,
        widgets: Widgets<'_>,
    ) {
        let target = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let size = self.size();
        #[cfg(feature = "page")]
        {
            self.painter.defer_symbols = self.page.is_some();
            self.painter.tube_over_page = self.page.is_some();
        }
        match input {
            SurfaceInput::View(view) => {
                self.glyph_cache.begin_frame();
                self.errors.step();
                self.painter.paint(
                    &self.device,
                    &self.queue,
                    &mut self.glyph_cache,
                    &target,
                    size,
                    *view,
                    animation,
                    chrome,
                );
            }
            SurfaceInput::Prepared(slot) => {
                self.errors.step();
                self.painter.paint_prepared(
                    &self.device,
                    &self.queue,
                    &target,
                    size,
                    slot.take().expect("one draw per acquired frame"),
                    animation,
                    chrome,
                );
            }
        }
        #[cfg(feature = "page")]
        if let Some(page) = &mut self.page {
            self.painter.place_page(chrome.overlay);
            self.errors.step();
            page.draw(
                &self.device,
                &self.queue,
                &mut self.glyph_cache,
                &target,
                self.config.format,
                size,
                // A page takes the place of the text. The row of tabs is the window's and stays.
                self.painter.page_room(),
                self.painter.scale() as f32,
                // While the terminal is switched on or off the page is still there behind it.
                self.painter.text_covers(chrome.overlay),
            );
            if page.failed() {
                self.page = None;
            }
            self.errors.step();
            self.painter
                .tube_after_page(&self.device, &self.queue, &target);
            self.painter
                .symbols_after_page(&self.device, &self.queue, &target);
        }
        self.errors.step();
        self.painter.paint_widgets(
            &self.device,
            &self.queue,
            &mut self.glyph_cache,
            &target,
            size,
            widgets,
        );
        self.presented.made = self.making.take().map(|making| {
            let now = Instant::now();
            (now, making.spent(now))
        });
        self.errors.step();
        present_frame(|| {
            self.queue.present(frame);
            self.presented.update(&mut self.painter);
        });
    }
}

fn acquire_frame<T>(acquire: impl FnOnce() -> T) -> T {
    let _wait = xiu_perf::span("gpu.acquire_wait");
    acquire()
}

fn present_frame(present: impl FnOnce()) {
    {
        let _wait = xiu_perf::span("gpu.present");
        present();
    }
    xiu_perf::input::presented();
}

enum SurfaceInput<'a> {
    View(&'a View),
    Prepared(&'a mut Option<Prepared>),
}

/// The renderer's wgpu surface as `xiu_core::frame` asks for one, with the view to draw.
struct WgpuSurface<'a> {
    renderer: &'a mut Renderer,
    input: SurfaceInput<'a>,
    animation: Option<f64>,
    chrome: Chrome,
    widgets: Widgets<'a>,
}

impl FrameSurface for WgpuSurface<'_> {
    type Texture = wgpu::SurfaceTexture;

    fn acquire(&mut self) -> Acquired<wgpu::SurfaceTexture> {
        self.renderer.waits(true);
        let acquired = self.next_texture();
        self.renderer.waits(false);
        acquired
    }

    fn reconfigure(&mut self) {
        self.renderer.configure_again();
    }

    fn draw(&mut self, texture: wgpu::SurfaceTexture) {
        self.renderer.draw(
            texture,
            &mut self.input,
            self.animation,
            self.chrome,
            self.widgets,
        );
    }
}

impl WgpuSurface<'_> {
    fn next_texture(&mut self) -> Acquired<wgpu::SurfaceTexture> {
        self.renderer.errors.step();
        match acquire_frame(|| self.renderer.surface.get_current_texture()) {
            wgpu::CurrentSurfaceTexture::Success(frame) => Acquired::Ready(frame),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Acquired::Suboptimal(frame),
            wgpu::CurrentSurfaceTexture::Outdated => Acquired::Outdated,
            wgpu::CurrentSurfaceTexture::Lost => Acquired::Lost,
            wgpu::CurrentSurfaceTexture::Timeout => Acquired::Timeout,
            wgpu::CurrentSurfaceTexture::Occluded => Acquired::Occluded,
            wgpu::CurrentSurfaceTexture::Validation => Acquired::Validation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_renderer_asks_wgpu_for_exactly_its_own_backend() {
        assert_eq!(wgpu_backends(RenderBackend::Vulkan), wgpu::Backends::VULKAN);
        assert_eq!(wgpu_backends(RenderBackend::Gl), wgpu::Backends::GL);
    }

    #[test]
    fn the_default_order_asks_wgpu_for_vulkan_then_opengl_and_nothing_else() {
        let asked: Vec<wgpu::Backends> = xiu_core::backend::attempt_order(None)
            .into_iter()
            .map(wgpu_backends)
            .collect();
        assert_eq!(asked, vec![wgpu::Backends::VULKAN, wgpu::Backends::GL]);
        let never = wgpu::Backends::DX12 | wgpu::Backends::METAL | wgpu::Backends::BROWSER_WEBGPU;
        for b in asked {
            assert!(!b.intersects(never), "{b:?}");
        }
    }

    #[test]
    fn wgpu_is_built_with_vulkan_and_opengl_only() {
        let built = wgpu::Instance::enabled_backend_features();
        assert!(
            !built.intersects(
                wgpu::Backends::DX12 | wgpu::Backends::METAL | wgpu::Backends::BROWSER_WEBGPU
            ),
            "wgpu was built with {built:?}"
        );
        if cfg!(any(windows, target_os = "linux")) {
            assert!(
                built.contains(wgpu::Backends::VULKAN | wgpu::Backends::GL),
                "{built:?}"
            );
        }
    }

    #[test]
    fn the_surface_is_given_an_8_bit_format_that_is_not_srgb_when_there_is_one() {
        use wgpu::TextureFormat as F;
        let srgb_first = [F::Bgra8UnormSrgb, F::Bgra8Unorm, F::Rgba8UnormSrgb];
        assert_eq!(pick_format(&srgb_first, F::Bgra8UnormSrgb), F::Bgra8Unorm);
        assert_eq!(
            pick_format(&[F::Rgba8UnormSrgb, F::Rgba8Unorm], F::Rgba8UnormSrgb),
            F::Rgba8Unorm
        );
        // only sRGB, or only a wider format: the default
        assert_eq!(
            pick_format(&[F::Bgra8UnormSrgb], F::Bgra8UnormSrgb),
            F::Bgra8UnormSrgb
        );
        assert_eq!(
            pick_format(&[F::Rgba16Float, F::Rgb10a2Unorm], F::Rgba16Float),
            F::Rgba16Float
        );
        assert_eq!(pick_format(&[], F::Bgra8UnormSrgb), F::Bgra8UnormSrgb);
    }

    #[test]
    fn a_lost_device_is_told() {
        let Some(gpu) = xiu_draw::headless_device() else {
            return;
        };
        let lost = watch_loss(&gpu.device);
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        assert!(!lost.load(Ordering::Acquire));
        gpu.device.destroy();
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        assert!(lost.load(Ordering::Acquire));
    }

    #[test]
    fn the_start_error_names_each_renderer_tried() {
        let e = StartError {
            failures: vec![
                (RenderBackend::Vulkan, "no adapter".into()),
                (RenderBackend::Gl, "no surface".into()),
            ],
        };
        assert_eq!(
            e.to_string(),
            "no renderer started (Vulkan: no adapter; OpenGL: no surface)"
        );
    }
}
