//! The `mystify` scheme: Mystify's lines across the window and nothing else ([`crate::mystify`],
//! [`crate::lines`]).
//!
//! Its own scene: the polygons from the seed's first numbers, one pipeline and one vertex buffer.
//! Nothing of the ball is made, moved or drawn here.
//!
//! The lines are kept dim whatever is over them (a capped brightness and alpha,
//! [`crate::mystify::BRIGHTNESS`], [`crate::mystify::ALPHA`]): only the ball
//! ([`crate::ball_scheme`]) is dimmed under the text.

use xiu_scheme::{Entry, Gpu, Rng, Scheme, Theme, Viewport};

use crate::gpu::{Growing, OnGpu};
use crate::lines::{self, Segment};
use crate::mystify::{LINE_PX, Mystify};

/// The scheme's name, as `scheme set` takes it.
pub const NAME: &str = "mystify";

/// What `scheme list` says of it.
pub const DESCRIPTION: &str = "Mystify's lines: polygons bouncing off the window's edges, trailing and turning through the hues";

/// The scheme's entry for the registry.
pub fn entry() -> Entry {
    Entry {
        name: NAME,
        description: DESCRIPTION,
        make,
    }
}

fn make(seed: u64) -> Box<dyn Scheme> {
    Box::new(Scene::new(seed))
}

/// The scene: Mystify's polygons (their motion a closed form of time, testable without a GPU) and
/// what it draws them with once given one.
pub struct Scene {
    mystify: Mystify,
    /// The scheme's own time: the sum of the steps it was given.
    time: f64,
    viewport: Viewport,
    gpu: OnGpu<Parts>,
}

impl Scene {
    /// The scene for `seed`: Mystify's polygons from the seed's first numbers.
    pub fn new(seed: u64) -> Scene {
        Scene {
            mystify: Mystify::new(&mut Rng::new(seed)),
            time: 0.0,
            viewport: Viewport {
                size: (1, 1),
                scale: 1.0,
            },
            gpu: OnGpu::new(NAME),
        }
    }

    pub fn time(&self) -> f64 {
        self.time
    }

    /// Whether the scheme can draw: made on the GPU, and nothing failed there.
    pub fn ready(&self) -> bool {
        self.gpu.ready()
    }

    /// The lines drawn now, in pixels of the surface the scene was last given.
    pub fn segments(&self) -> Vec<Segment> {
        self.mystify.frame(self.time, self.viewport.size)
    }

    /// What the next frame writes for a target (sRGB or not), the CPU half of
    /// [`Scheme::prepare`]: the lines as triangles in clip space, mapped on the scene's own
    /// viewport (the surface's physical size, so they reach every edge of it).
    pub fn written(&self, srgb: bool) -> Vec<f32> {
        let scale = self.viewport.scale.clamp(1.0, 4.0) as f32;
        lines::triangles(&self.segments(), LINE_PX * scale, self.viewport.size, srgb)
    }
}

impl Scheme for Scene {
    fn name(&self) -> &'static str {
        NAME
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn init(&mut self, gpu: &Gpu<'_>, _theme: &Theme) {
        self.gpu.make(gpu, |gpu| Parts {
            srgb: gpu.format.is_srgb(),
            lines: lines::pipeline(gpu.device, gpu.format),
            buffer: Growing::new(gpu.device, "xiu-demos lines", 32 * 1024),
            vertices: 0,
        });
    }

    fn resize(&mut self, viewport: Viewport) {
        self.viewport = viewport;
    }

    fn update(&mut self, dt: f64) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.time += dt;
    }

    fn prepare(&mut self, gpu: &Gpu<'_>) {
        self.gpu.check();
        let Some(srgb) = self.gpu.get().map(|parts| parts.srgb) else {
            return;
        };
        let written = self.written(srgb);
        if let Some(parts) = self.gpu.get_mut() {
            parts.buffer.write(gpu, &written);
            parts.vertices = (written.len() / lines::VERTEX_FLOATS) as u32;
        }
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(parts) = self.gpu.get()
            && parts.vertices > 0
        {
            pass.set_pipeline(&parts.lines);
            pass.set_vertex_buffer(0, parts.buffer.buffer.slice(..));
            pass.draw(0..parts.vertices, 0..1);
        }
    }
}

/// What the lines are drawn with on the GPU: one pipeline, one buffer.
struct Parts {
    srgb: bool,
    lines: wgpu::RenderPipeline,
    buffer: Growing,
    vertices: u32,
}
