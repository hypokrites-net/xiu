//! Liminal Xiu's background schemes: what is drawn behind the shell's text, chosen by name in the
//! shell (`scheme list`, `scheme set`).
//!
//! This crate is the contract between Xiu and the crates that bring schemes (xiu-demos): the
//! [`Scheme`] a scheme implements, the [`Registry`] of the schemes compiled into this Xiu, the
//! [`Host`] that runs the one chosen inside Xiu's frame, and the [`Rng`] every scheme takes its
//! randomness from, so the same seed and the same steps give the same pictures everywhere. It knows
//! wgpu and nothing of Xiu's window, text or shell: a plug-in depends on this crate alone.
//!
//! A scheme draws into the frame's first render pass, after the background is cleared and before
//! the text's pass, so everything it draws is behind the text. It runs wherever Xiu runs: Vulkan
//! and OpenGL, on a device made with WebGL2's limits, which every one of them has
//! (`wgpu::Limits::downlevel_webgl2_defaults`, the largest texture the adapter's own). So its
//! shaders are WGSL that naga turns into GLSL ES 3.0, read uniform and vertex buffers (no storage
//! buffer in a fragment shader), and start every instance range at 0.

mod host;
mod registry;
mod rng;

pub use host::{Clock, Host, MAX_CATCH_UP, MAX_STEP};
pub use registry::{Entry, MAX_NAME_CHARS, Registry, valid_name};
pub use rng::Rng;

/// Adapts a scheme whose state and GPU readiness are exposed by its concrete type.
pub struct Checked<S> {
    pub scheme: S,
    pub check: fn(&S) -> Result<(), &'static str>,
}

impl<S: Scheme> Scheme for Checked<S> {
    fn name(&self) -> &'static str {
        self.scheme.name()
    }

    fn description(&self) -> &'static str {
        self.scheme.description()
    }

    fn init(&mut self, gpu: &Gpu<'_>, theme: &Theme) {
        self.scheme.init(gpu, theme);
    }

    fn resize(&mut self, viewport: Viewport) {
        self.scheme.resize(viewport);
    }

    fn update(&mut self, dt: f64) {
        self.scheme.update(dt);
    }

    fn prepare(&mut self, gpu: &Gpu<'_>) {
        self.scheme.prepare(gpu);
    }

    fn frame_status(&self) -> Result<(), &'static str> {
        (self.check)(&self.scheme)
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.scheme.draw(pass);
    }

    fn event(&mut self, event: &Event) -> bool {
        self.scheme.event(event)
    }
}

/// The seed Xiu gives every scheme: the same motion every time it starts.
pub const SEED: u64 = 0x5849_5500_2026_1202;

/// What a scheme makes its GPU work with: Xiu's device and queue, and the format of the texture it
/// draws on (the window's surface or a snapshot's texture).
#[derive(Clone, Copy, Debug)]
pub struct Gpu<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub format: wgpu::TextureFormat,
}

/// The surface a scheme draws on: its size in physical pixels and the monitor's scale factor
/// (physical pixels per logical pixel), for line widths that look the same at any DPI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub size: (u32, u32),
    pub scale: f64,
}

impl Viewport {
    /// Width over height (1 for a surface with no size).
    pub fn aspect(&self) -> f64 {
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            1.0
        } else {
            f64::from(w) / f64::from(h)
        }
    }
}

/// The colours of Xiu's theme a scheme draws with, as sRGB bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// What the frame is cleared to before the scheme draws.
    pub background: [u8; 3],
    /// The colour of what commands print.
    pub text: [u8; 3],
    /// The accent: the banner's colour.
    pub accent: [u8; 3],
}

impl Theme {
    /// A colour of the theme for a target: its sRGB values on a target that is not sRGB, else in
    /// linear light, so it shows the same on either.
    pub fn colour(rgb: [u8; 3], srgb_target: bool) -> [f32; 3] {
        rgb.map(|c| {
            let c = f32::from(c) / 255.0;
            if srgb_target { linear(c) } else { c }
        })
    }

    /// Relative luminance contrast between two opaque sRGB colours.
    pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
        let luminance = |rgb| {
            let [r, g, b] = Self::colour(rgb, true);
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
}

/// An sRGB-encoded channel (0 to 1) in linear light.
pub fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Something that happened on the surface that a scheme may answer (Xiu's own two answer none).
/// Positions are physical pixels from the surface's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Event {
    /// The pointer moved to (x, y).
    PointerMoved { x: f64, y: f64 },
    /// The pointer's main button went down (`pressed`) or up where the pointer is.
    PointerButton { pressed: bool },
    /// The pointer left the surface.
    PointerLeft,
}

/// A background scheme: made by its [`Entry`]'s `make` with a seed, then (in this order) given
/// the GPU once ([`init`](Scheme::init)), the surface's size ([`resize`](Scheme::resize), at the
/// first frame and whenever it changes), and for each frame a step of time
/// ([`update`](Scheme::update)), a chance to write its buffers ([`prepare`](Scheme::prepare)) and
/// the render pass to draw in ([`draw`](Scheme::draw)).
///
/// Its state is a function of its seed and of the steps it was given: it draws its randomness from
/// an [`Rng`] seeded with the seed, never from the clock or the OS, so the same seed and steps give
/// the same frames everywhere (Xiu's snapshots and tests rely on it).
pub trait Scheme {
    /// Its name, as `scheme set` takes it ([`valid_name`]).
    fn name(&self) -> &'static str;

    /// One line on what it draws, as `scheme list` shows it.
    fn description(&self) -> &'static str;

    /// Makes what it draws with (pipelines, buffers) for targets of `gpu.format`, in the theme's
    /// colours.
    fn init(&mut self, gpu: &Gpu<'_>, theme: &Theme);

    /// The surface's size and scale now.
    fn resize(&mut self, viewport: Viewport);

    /// Moves on by `dt` seconds (0 or more; the host keeps it short between frames: [`Clock`]).
    fn update(&mut self, dt: f64);

    /// Writes what the next [`draw`](Scheme::draw) shows into its buffers, before the frame's
    /// render pass begins.
    fn prepare(&mut self, gpu: &Gpu<'_>);

    /// Checks state after an update and after preparing GPU resources. A scheme can
    /// report invalid output or errors caught by its own device scopes.
    fn frame_status(&self) -> Result<(), &'static str> {
        Ok(())
    }

    /// Draws into the frame's render pass, which is cleared to the theme's background and drawn
    /// before the text.
    fn draw(&self, pass: &mut wgpu::RenderPass<'_>);

    /// Answers an event; whether it used it. None does yet.
    fn event(&mut self, event: &Event) -> bool {
        let _ = event;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_uses_linear_light_and_is_symmetric() {
        assert!((Theme::contrast([255; 3], [0; 3]) - 21.).abs() < 0.000_01);
        assert_eq!(Theme::contrast([128; 3], [128; 3]), 1.);
        let ratio = Theme::contrast([0; 3], [128; 3]);
        assert!((ratio - 5.317).abs() < 0.001);
        assert_eq!(Theme::contrast([128; 3], [0; 3]), ratio);
    }

    #[test]
    fn a_theme_colour_is_given_in_linear_light_only_on_an_srgb_target() {
        let c = [126, 200, 255];
        let plain = Theme::colour(c, false);
        assert_eq!(plain, [126.0 / 255.0, 200.0 / 255.0, 1.0]);
        let srgb = Theme::colour(c, true);
        assert!(srgb[0] < plain[0] && srgb[1] < plain[1]);
        assert_eq!(srgb[2], 1.0);
        assert!((linear(0.5) - 0.214_041_14).abs() < 1e-6);
        assert_eq!(linear(0.0), 0.0);
    }

    #[test]
    fn a_viewport_knows_its_aspect() {
        let v = Viewport {
            size: (1280, 720),
            scale: 1.0,
        };
        assert!((v.aspect() - 16.0 / 9.0).abs() < 1e-12);
        let none = Viewport {
            size: (0, 720),
            scale: 1.0,
        };
        assert_eq!(none.aspect(), 1.0);
    }
}
