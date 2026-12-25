//! The host: the scheme chosen, run inside Xiu's frame. Each frame Xiu hands it the surface's size
//! and the animation's time (none while the animation is off); the host tells the scheme of a new
//! size, moves it on by the time since the frame before ([`Clock`]), lets it write its buffers,
//! and draws it in the frame's first pass. Choosing another scheme makes it at once; the one
//! before is dropped with its GPU work.

use crate::{Event, Gpu, Registry, Scheme, Theme, Viewport};

/// The longest step one frame moves a scheme on by after the frame before it, in seconds: a longer
/// gap (the window hidden or minimised, the animation off, a stall) pauses the scene instead of
/// making it jump.
pub const MAX_STEP: f64 = 0.1;

/// The longest a scheme catches up at its first frame, in seconds: a snapshot's `--time` is that
/// much motion from the start, drawn in one step of that length.
pub const MAX_CATCH_UP: f64 = 3600.0;

/// A scheme's time: what each frame's animation time moves it on by.
///
/// A scheme made before Xiu's first frame catches up to that frame's time (so a snapshot drawn
/// `--time 5` seconds in shows five seconds of motion, the same each time); after that each frame
/// moves it on by the time since the frame before, no more than [`MAX_STEP`]. A scheme chosen
/// later starts at the time it was chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Clock {
    last: Option<f64>,
    /// A frame with the animation off came before the first tick: that tick starts the clock.
    waited: bool,
}

impl Clock {
    /// A clock that catches up from 0 at its first tick.
    pub fn new() -> Self {
        Clock {
            last: None,
            waited: false,
        }
    }

    /// A clock that starts at `t`: its first tick moves on by the time since then.
    pub fn starting_at(t: f64) -> Self {
        Clock {
            last: Some(t),
            waited: false,
        }
    }

    /// The clock for a scheme made now: from the start before any frame was drawn (none drawn:
    /// `last` is none), else from the last frame's time.
    pub fn for_new_scheme(last: Option<f64>) -> Self {
        Clock {
            last,
            waited: false,
        }
    }

    /// A frame drawn with the animation off: before the first tick, the scene waits for the
    /// animation instead of catching up on the time it was off.
    pub fn wait(&mut self) {
        self.last = None;
        self.waited = true;
    }

    /// The step to move on by for a frame at `t` seconds (0 for a time that is not a number, or
    /// earlier than the last).
    pub fn tick(&mut self, t: f64) -> f64 {
        if !t.is_finite() {
            return 0.0;
        }
        let dt = match self.last {
            None if self.waited => 0.0,
            None => t.clamp(0.0, MAX_CATCH_UP),
            Some(last) => (t - last).clamp(0.0, MAX_STEP),
        };
        self.last = Some(t);
        dt
    }
}

/// The scheme running, made from the registry's entry at `entry`.
struct Running {
    entry: usize,
    scheme: Box<dyn Scheme>,
    clock: Clock,
    viewport: Option<Viewport>,
}

/// The registry, the scheme chosen from it, and what it was last told.
pub struct Host {
    registry: Registry,
    seed: u64,
    theme: Theme,
    running: Option<Running>,
    /// The animation's time at the last frame drawn with a scheme (none before the first).
    last: Option<f64>,
    /// Whether the last frame had the animation on: only then is the scheme drawn.
    drawing: bool,
}

impl Host {
    /// A host with no demo selected until the app supplies a choice.
    pub fn new(gpu: &Gpu<'_>, registry: Registry, seed: u64, theme: Theme) -> Self {
        let mut host = Host {
            registry,
            seed,
            theme,
            running: None,
            last: None,
            drawing: false,
        };
        if let Some(name) = host.registry.default_name() {
            host.select(gpu, name);
        }
        host
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// The name of the scheme running.
    pub fn current(&self) -> Option<&'static str> {
        let running = self.running.as_ref()?;
        Some(self.registry.entries()[running.entry].name)
    }

    pub fn clear(&mut self) {
        self.running = None;
        self.last = None;
        self.drawing = false;
    }

    pub fn pause(&mut self) {
        self.drawing = false;
        if let Some(running) = &mut self.running {
            running.clock.wait();
        }
    }

    /// Runs the scheme called `name` (the one running already stays as it is); whether one by
    /// that name is there.
    pub fn select(&mut self, gpu: &Gpu<'_>, name: &str) -> bool {
        if self.current() == Some(name) {
            return true;
        }
        let Some((entry, found)) = self.registry.find(name) else {
            log::warn!("no scheme called {name:?}: the one running stays");
            return false;
        };
        let mut scheme = (found.make)(self.seed);
        scheme.init(gpu, &self.theme);
        log::info!("the scheme behind the text: {}", found.name);
        self.running = Some(Running {
            entry,
            scheme,
            clock: Clock::for_new_scheme(self.last),
            viewport: None,
        });
        true
    }

    /// Readies a frame on a surface of `viewport`, the animation `time` seconds in, or off
    /// (`None`: nothing is moved, prepared or drawn, and the scene waits where it is).
    pub fn frame(&mut self, gpu: &Gpu<'_>, viewport: Viewport, time: Option<f64>) {
        if let Err(reason) = self.try_frame(gpu, viewport, time) {
            log::warn!("scheme {:?} stopped: {reason}", self.current());
            self.clear();
        }
    }

    pub fn try_frame(
        &mut self,
        gpu: &Gpu<'_>,
        viewport: Viewport,
        time: Option<f64>,
    ) -> Result<(), &'static str> {
        self.drawing = false;
        let Some(running) = self.running.as_mut() else {
            return Ok(());
        };
        let Some(t) = time else {
            running.clock.wait();
            return Ok(());
        };
        if !t.is_finite() || !viewport.scale.is_finite() || viewport.scale <= 0.0 {
            return Err("non-finite time or invalid surface scale");
        }
        if running.viewport != Some(viewport) {
            running.scheme.resize(viewport);
            running.viewport = Some(viewport);
        }
        let dt = running.clock.tick(t);
        running.scheme.update(dt);
        running.scheme.frame_status()?;
        running.scheme.prepare(gpu);
        running.scheme.frame_status()?;
        self.last = Some(t);
        self.drawing = true;
        Ok(())
    }

    /// Draws what the last frame readied, if the animation was on for it.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if let (true, Some(running)) = (self.drawing, &self.running) {
            running.scheme.draw(pass);
        }
    }

    /// Hands an event to the scheme running; whether it used it.
    pub fn event(&mut self, event: &Event) -> bool {
        self.running
            .as_mut()
            .is_some_and(|running| running.scheme.event(event))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_tick_catches_up_from_the_start() {
        let mut c = Clock::new();
        assert_eq!(
            c.tick(5.0),
            5.0,
            "a snapshot's --time 5 is five seconds of motion"
        );
        assert!((c.tick(5.016) - 0.016).abs() < 1e-12);
        let mut late = Clock::new();
        assert_eq!(late.tick(1.0e9), MAX_CATCH_UP);
        assert_eq!(Clock::new().tick(-3.0), 0.0);
    }

    #[test]
    fn after_the_first_a_gap_pauses_instead_of_jumping() {
        let mut c = Clock::new();
        c.tick(0.05);
        // a frame at 60 Hz moves on by its time, a long gap (hidden, off) by no more than a step
        assert!((c.tick(0.05 + 1.0 / 60.0) - 1.0 / 60.0).abs() < 1e-12);
        assert_eq!(c.tick(600.0), MAX_STEP);
        assert!((c.tick(600.02) - 0.02).abs() < 1e-9);
        // time that goes back, or is not a number, moves nothing
        assert_eq!(c.tick(599.0), 0.0);
        assert_eq!(c.tick(f64::NAN), 0.0);
        assert_eq!(c.tick(599.5), MAX_STEP);
    }

    #[test]
    fn a_scheme_chosen_after_the_first_frame_starts_where_the_time_is() {
        // chosen before any frame: it catches up, as the first scheme does
        let mut before = Clock::for_new_scheme(None);
        assert_eq!(before.tick(2.5), 2.5);
        // chosen at 1000 s: no catching up on a thousand seconds
        let mut later = Clock::for_new_scheme(Some(1000.0));
        assert!((later.tick(1000.016) - 0.016).abs() < 1e-9);
        assert_eq!(Clock::starting_at(3.0), Clock::for_new_scheme(Some(3.0)));
    }

    #[test]
    fn a_scheme_waiting_on_the_animation_off_does_not_catch_up() {
        let mut c = Clock::new();
        c.wait();
        assert_eq!(
            c.tick(1800.0),
            0.0,
            "off at the start, turned on 30 minutes in"
        );
        assert!((c.tick(1800.016) - 0.016).abs() < 1e-9);
        // Pausing an already running scene also discards the hidden interval.
        c.wait();
        assert_eq!(c.tick(2400.0), 0.0);
    }
}
