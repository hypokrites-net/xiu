//! The `ball` scheme: behind the window an invisible cube whose front face is the
//! window itself, with a padded soccer ball bouncing about inside it under a light that moves in
//! the cube, on black. The cube shows only where the ball hits it: the grid of lines its faces are
//! made of lights up there in waves, as a drop of water lights a pond.
//!
//! Its own scene: its numbers from a fork of the seed's stream of its own ([`numbers`]), the ball's
//! and the grid's pipelines and uniforms, the ball's quality controller. Nothing of Mystify's lines
//! is made, moved or drawn here.
//!
//! Drawn back to front in the frame's first pass, so no depth buffer is needed: the waves on the
//! five faces behind the ball, the ball, then the waves on the front face (the window, which is in
//! front of it). The box is convex and the camera looks in through its front, so every point of
//! the five faces behind is where a ray leaves the box: always behind the ball.

use xiu_scheme::{Entry, Gpu, Rng, Scheme, Theme, Viewport};

use crate::ball::{Ball, Impact, Start};
use crate::gpu::{self, Growing, OnGpu};
use crate::light::{self, Light};
use crate::math::V3;
use crate::quality::{self, Quality};
use crate::ripple::{self, Ripple, Ripples};
use crate::shape;
use crate::space::{EYE, Space};
use crate::telstar::{self, Panel};
use crate::trace;

/// The scheme's name, as `scheme set` takes it.
pub const NAME: &str = "ball";

/// What `scheme list` says of it.
pub const DESCRIPTION: &str = "A padded soccer ball bouncing in an invisible cube that ripples where it hits, lit by a light moving inside it";

/// How bright the ball and the cube's ripples are drawn: as lit while nothing is over them, and
/// dimmed while the shell's text is shown over them, so the text stays easy to read (at 0.55,
/// Mystify's lines' brightest, the text has only 2.4 to 2.9:1 against the ball).
pub const BRIGHTNESS_FULL: f32 = 1.0;
pub const BRIGHTNESS_UNDER_TEXT: f32 = 0.4;

/// Stitches along a seam.
pub const STITCHES: f64 = 10.0;

/// The grid's lines: half their width in pixels at scale 1 (each a little over a pixel wide).
pub const GRID_HALF_PX: f64 = 0.65;

/// Floats in the ball's uniform: 13 vectors (9 of the ball and its view, then the light, the lamp,
/// the quality's counts and its weights), then the 32 panels: 720 bytes.
pub const BALL_FLOATS: usize = (13 + telstar::PANELS) * 4;

/// Where the panels start in the ball's uniform, in floats.
pub const BALL_PANELS_AT: usize = 13 * 4;
/// Floats in the grid's uniform: 4 vectors.
pub const GRID_FLOATS: usize = 16;

pub const GRID_SHADER: &str = include_str!("shaders/grid.wgsl");
pub const BALL_SHADER: &str = include_str!("shaders/ball.wgsl");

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

/// The scheme's own numbers for `seed`: a fork of the seed's stream (so nothing it draws is a
/// number Mystify draws from the seed itself), from which the ball's start and then the light's
/// phases are forked in turn ([`Scene::new`]).
pub fn numbers(seed: u64) -> Rng {
    Rng::new(seed).fork()
}

/// How bright the ball is drawn with the shell's text shown over it or not.
pub fn brightness(text_shown: bool) -> f32 {
    if text_shown {
        BRIGHTNESS_UNDER_TEXT
    } else {
        BRIGHTNESS_FULL
    }
}

/// How strong the cube's ripples are with the shell's text shown over them or not: dimmed as the
/// ball is ([`ripple::STRENGTH`] times [`brightness`]).
pub fn ripple_strength(text_shown: bool) -> f64 {
    ripple::STRENGTH * f64::from(brightness(text_shown))
}

/// What a frame writes to the GPU, all made on the CPU ([`Scene::written`]): testable without one.
pub struct Written {
    /// The ripples' grid, the five faces behind the ball first.
    pub grid: Vec<f32>,
    /// How many of `grid`'s vertices are behind the ball.
    pub behind: u32,
    /// The ball's uniform.
    pub ball: Vec<f32>,
    /// The grid's uniform.
    pub grid_uniform: Vec<f32>,
}

/// The scene: its motion (pure, testable without a GPU) and what it draws with once given one.
pub struct Scene {
    start: Start,
    ball: Option<Ball>,
    /// The light moving in the box.
    light: Light,
    /// The ball's quality, stepped down when frames run late.
    quality: Quality,
    ripples: Ripples,
    impacts: Vec<Impact>,
    /// The scheme's own time: the sum of the steps it was given.
    time: f64,
    viewport: Viewport,
    space: Space,
    theme: Theme,
    panels: Vec<Panel>,
    half_seam: f64,
    /// Whether the shell's text was shown over the scheme at the last frame.
    text_shown: bool,
    gpu: OnGpu<Parts>,
}

impl Scene {
    /// The scene for `seed`: the ball's start, then the light's phases, each from a fork of the
    /// scheme's own numbers ([`numbers`]).
    pub fn new(seed: u64) -> Scene {
        let mut rng = numbers(seed);
        let start = Start::new(&mut rng.fork());
        let light = Light::new(&mut rng.fork());
        Scene {
            start,
            ball: None,
            light,
            quality: Quality::new(),
            ripples: Ripples::default(),
            impacts: Vec::new(),
            time: 0.0,
            viewport: Viewport {
                size: (1, 1),
                scale: 1.0,
            },
            space: Space::new(1.0),
            theme: Theme {
                background: [0, 0, 0],
                text: [196, 196, 196],
                accent: [126, 200, 255],
            },
            panels: telstar::panels(),
            half_seam: telstar::half_seam(&telstar::corners()),
            text_shown: crate::text_shown(),
            gpu: OnGpu::new(NAME),
        }
    }

    pub fn time(&self) -> f64 {
        self.time
    }

    pub fn space(&self) -> &Space {
        &self.space
    }

    /// The ball, once the scene has a size.
    pub fn ball(&self) -> Option<&Ball> {
        self.ball.as_ref()
    }

    /// The ball to move or turn by hand (pictures of it from chosen sides).
    pub fn ball_mut(&mut self) -> Option<&mut Ball> {
        self.ball.as_mut()
    }

    /// The light (its place: [`Light::place`]).
    pub fn light(&self) -> &Light {
        &self.light
    }

    /// Pins the light at a place in the box (window heights; pictures lit from chosen sides), or
    /// lets it move again (`None`).
    pub fn pin_light(&mut self, place: Option<V3>) {
        self.light.pin(place);
    }

    /// The ball's quality now.
    pub fn quality(&self) -> &Quality {
        &self.quality
    }

    /// Pins the ball's quality at a level (L0 the best; pictures, the bench), or lets it adapt
    /// to the frames again (`None`, the default).
    pub fn set_quality(&mut self, level: Option<usize>) {
        self.quality.pin(level);
    }

    pub fn ripples(&self) -> &[Ripple] {
        self.ripples.list()
    }

    /// Whether the scheme can draw: made on the GPU, and nothing failed there.
    pub fn ready(&self) -> bool {
        self.gpu.ready()
    }

    /// The ball's uniform for a target (sRGB or not), with the shell's text shown over it or not:
    /// see `ball.wgsl`'s `Ball`.
    pub fn ball_uniform(&self, srgb: bool, text_shown: bool) -> Vec<f32> {
        let mut out = Vec::with_capacity(BALL_FLOATS);
        let Some(ball) = &self.ball else {
            out.resize(BALL_FLOATS, 0.0);
            return out;
        };
        let s = &self.space;
        let (w, h) = (
            f64::from(self.viewport.size.0.max(1)),
            f64::from(self.viewport.size.1.max(1)),
        );
        let [x0, y0, x1, y1] = s.ball_bounds(ball.centre, ball.radius * shape::OUTER);
        // two pixels more each way, for the anti-aliased edge
        let (px, py) = (4.0 / w, 4.0 / h);
        let eye = s.eye();
        let mut push = |v: [f64; 4]| out.extend(v.map(|x| x as f32));
        push([eye[0], eye[1], eye[2], s.tan_half()]);
        push([
            s.aspect,
            2.0 / h,
            if srgb { 1.0 } else { 0.0 },
            f64::from(brightness(text_shown)),
        ]);
        push([
            ball.centre[0],
            ball.centre[1],
            ball.centre[2],
            ball.radius * shape::OUTER,
        ]);
        push([x0 - px, y0 - py, x1 + px, y1 + py]);
        for column in ball.turn.columns() {
            push([column[0], column[1], column[2], 0.0]);
        }
        push([self.half_seam, shape::GROOVE, STITCHES, shape::SOFT]);
        push([
            shape::PILLOW,
            shape::PILLOW_REACH,
            shape::GROOVE_DEPTH,
            shape::INNER,
        ]);
        let at = self.light.place().unwrap_or(ball.centre);
        push([at[0], at[1], at[2], light::STRENGTH]);
        push([
            light::BULB * ball.radius * shape::OUTER,
            light::GLOW,
            light::FALLOFF,
            light::ROOM,
        ]);
        let counts = self.quality.counts();
        let most = quality::MOST;
        push([
            f64::from(counts.march.min(most.march)),
            f64::from(counts.halvings.min(most.halvings)),
            f64::from(counts.shadow.min(most.shadow)),
            f64::from(counts.horizon.min(most.horizon)),
        ]);
        let blend = self.quality.blend();
        push([blend.shadow, blend.occlusion, blend.outer, trace::K]);
        // each panel's unit normal over its plane's distance (what the shader's search takes),
        // and the distance
        for p in &self.panels {
            push([
                p.normal[0] / p.distance,
                p.normal[1] / p.distance,
                p.normal[2] / p.distance,
                p.distance,
            ]);
        }
        out
    }

    /// The grid's uniform for a target, with the shell's text shown over it or not: see
    /// `grid.wgsl`'s `Grid`.
    pub fn grid_uniform(&self, srgb: bool, text_shown: bool) -> Vec<f32> {
        let s = &self.space;
        let [r, g, b] = Theme::colour(self.theme.accent, srgb);
        let scale = self.viewport.scale.clamp(1.0, 4.0);
        [
            [s.tan_half(), s.aspect, EYE, GRID_HALF_PX * scale],
            [
                f64::from(r),
                f64::from(g),
                f64::from(b),
                ripple_strength(text_shown),
            ],
            [
                ripple::SPEED,
                ripple::WAVELENGTH.0,
                ripple::WAVELENGTH.1,
                ripple::REACH,
            ],
            [ripple::LIFE, ripple::START, ripple::DECAY, ripple::CRESTS],
        ]
        .iter()
        .flatten()
        .map(|&x| x as f32)
        .collect()
    }

    /// What the next frame writes for a target (sRGB or not), the CPU half of
    /// [`Scheme::prepare`]: the ripples, and the uniforms with what Xiu said last of its text
    /// ([`crate::text_shown`], read here at every frame).
    pub fn written(&mut self, srgb: bool) -> Written {
        self.text_shown = crate::text_shown();
        let (grid, behind) = self.ripples.vertices(self.time, &self.space);
        Written {
            grid,
            behind,
            ball: self.ball_uniform(srgb, self.text_shown),
            grid_uniform: self.grid_uniform(srgb, self.text_shown),
        }
    }
}

impl Scheme for Scene {
    fn name(&self) -> &'static str {
        NAME
    }

    fn description(&self) -> &'static str {
        DESCRIPTION
    }

    fn init(&mut self, gpu: &Gpu<'_>, theme: &Theme) {
        self.theme = *theme;
        self.gpu.make(gpu, Parts::new);
    }

    fn resize(&mut self, viewport: Viewport) {
        self.viewport = viewport;
        self.space = Space::new(viewport.aspect());
        match &mut self.ball {
            Some(ball) => ball.refit(&self.space),
            None => self.ball = Some(Ball::place(&self.start, &self.space)),
        }
        if let Some(ball) = &self.ball {
            self.light.place_in(ball, &self.space, self.time);
        }
        self.quality.resized();
    }

    fn update(&mut self, dt: f64) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let before = self.time;
        if let Some(ball) = &mut self.ball {
            ball.step(dt, &self.space, &mut self.impacts);
        }
        for impact in self.impacts.drain(..) {
            self.ripples.add(Ripple {
                face: impact.face,
                point: impact.point,
                born: before + impact.after,
            });
        }
        self.time = before + dt;
        self.ripples.expire(self.time);
        self.light.advance(self.time, &self.space);
        self.quality.set_refresh(crate::refresh());
        self.quality.step(dt);
    }

    fn prepare(&mut self, gpu: &Gpu<'_>) {
        self.gpu.check();
        let Some(srgb) = self.gpu.get().map(|parts| parts.srgb) else {
            return;
        };
        let written = self.written(srgb);
        if let Some(parts) = self.gpu.get_mut() {
            parts.write(gpu, &written);
        }
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(parts) = self.gpu.get() {
            parts.draw(pass, self.ball.is_some());
        }
    }
}

/// What the scene draws with on the GPU: the grid's and the ball's pipelines and uniforms.
struct Parts {
    srgb: bool,
    grid: wgpu::RenderPipeline,
    grid_buffer: Growing,
    grid_uniform: wgpu::Buffer,
    grid_group: wgpu::BindGroup,
    grid_behind: u32,
    grid_vertices: u32,
    ball: wgpu::RenderPipeline,
    ball_uniform: wgpu::Buffer,
    ball_group: wgpu::BindGroup,
}

impl Parts {
    fn new(gpu: &Gpu<'_>) -> Parts {
        let device = gpu.device;
        let (grid_uniform, grid_layout, grid_group) =
            gpu::uniform(device, "xiu-demos grid", GRID_FLOATS);
        let (ball_uniform, ball_layout, ball_group) =
            gpu::uniform(device, "xiu-demos ball", BALL_FLOATS);
        let grid_attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x2, 2 => Float32x2, 3 => Float32
        ];
        let grid = gpu::pipeline(
            gpu,
            "xiu-demos grid",
            GRID_SHADER,
            &grid_layout,
            &[Some(wgpu::VertexBufferLayout {
                array_stride: (ripple::VERTEX_FLOATS * 4) as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &grid_attributes,
            })],
        );
        let ball = gpu::pipeline(gpu, "xiu-demos ball", BALL_SHADER, &ball_layout, &[]);
        Parts {
            srgb: gpu.format.is_srgb(),
            grid,
            grid_buffer: Growing::new(device, "xiu-demos grid", 4 * 1024),
            grid_uniform,
            grid_group,
            grid_behind: 0,
            grid_vertices: 0,
            ball,
            ball_uniform,
            ball_group,
        }
    }

    fn write(&mut self, gpu: &Gpu<'_>, written: &Written) {
        self.grid_buffer.write(gpu, &written.grid);
        self.grid_vertices = (written.grid.len() / ripple::VERTEX_FLOATS) as u32;
        self.grid_behind = written.behind;
        gpu.queue
            .write_buffer(&self.ball_uniform, 0, &gpu::as_bytes(&written.ball));
        gpu.queue
            .write_buffer(&self.grid_uniform, 0, &gpu::as_bytes(&written.grid_uniform));
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, ball: bool) {
        let grid = |pass: &mut wgpu::RenderPass<'_>, range: std::ops::Range<u32>| {
            if range.is_empty() {
                return;
            }
            pass.set_pipeline(&self.grid);
            pass.set_bind_group(0, &self.grid_group, &[]);
            pass.set_vertex_buffer(0, self.grid_buffer.buffer.slice(..));
            pass.draw(range, 0..1);
        };
        grid(pass, 0..self.grid_behind);
        if ball {
            pass.set_pipeline(&self.ball);
            pass.set_bind_group(0, &self.ball_group, &[]);
            pass.draw(0..6, 0..1);
        }
        grid(pass, self.grid_behind..self.grid_vertices);
    }
}
