//! The background schemes compiled into this Xiu. Each crate's `register` adds its own schemes to
//! xiu-scheme's registry, in the order below. Only an explicit choice starts one. xiu-demos brings
//! two: `ball`, a padded soccer ball bouncing in an invisible cube behind the window that ripples
//! where it hits, and `mystify`, Mystify's lines.

use std::sync::Mutex;
use xiu_demos::{ball_scheme, mystify_scheme};
use xiu_render::paint::Schemes;
use xiu_scheme::{Checked, Registry, Scheme};

/// Every scheme this Xiu has, in listing order. xiu-demos exposes its
/// GPU readiness separately from the Scheme trait.
pub fn registry() -> Registry {
    Registry::new().with(|registry| {
        registry.add(xiu_scheme::Entry {
            make: ball,
            ..ball_scheme::entry()
        });
        registry.add(xiu_scheme::Entry {
            make: mystify,
            ..mystify_scheme::entry()
        });
    })
}

fn ball(seed: u64) -> Box<dyn Scheme> {
    Box::new(Checked {
        scheme: ball_scheme::Scene::new(seed),
        check: check_ball,
    })
}

fn check_ball(scene: &ball_scheme::Scene) -> Result<(), &'static str> {
    if !scene.ready() {
        return Err("the GPU refused the ball pipelines");
    }
    let ball_finite = scene.ball().is_none_or(|ball| {
        ball.centre
            .into_iter()
            .chain(ball.velocity)
            .chain(ball.spin)
            .chain([
                ball.turn.w,
                ball.turn.x,
                ball.turn.y,
                ball.turn.z,
                ball.radius,
            ])
            .all(f64::is_finite)
    });
    if !scene.time().is_finite()
        || !ball_finite
        || !scene
            .light()
            .place()
            .into_iter()
            .flatten()
            .all(f64::is_finite)
        || !scene
            .ripples()
            .iter()
            .all(|ripple| ripple.born.is_finite() && ripple.point.into_iter().all(f64::is_finite))
    {
        return Err("the ball returned non-finite values");
    }
    Ok(())
}

fn mystify(seed: u64) -> Box<dyn Scheme> {
    Box::new(Checked {
        scheme: mystify_scheme::Scene::new(seed),
        check: |scene| {
            if !scene.ready() {
                Err("the GPU refused the line pipeline")
            } else if !scene.time().is_finite() {
                Err("Mystify returned a non-finite time")
            } else {
                Ok(())
            }
        },
    })
}

/// Show the terminal immediately, even when there is no background to animate.
pub fn start(
    shell: &mut xiu_core::shell::Shell,
    registry: &Registry,
    store: &dyn xiu_core::state::PlaceStore,
) -> Option<&'static str> {
    let mut notice = None;
    let selected = match store.load_scheme() {
        Ok(saved) => match registry.saved(saved.as_deref()) {
            Ok(selected) => selected,
            Err(reason) => {
                log::warn!("ignoring saved background scheme: {reason}");
                None
            }
        },
        Err(err) => {
            log::warn!("cannot read background scheme: {err}");
            notice = Some("Could not read background scheme");
            None
        }
    };
    shell.set_schemes(&registry.names(), selected);
    shell.set_overlay(true);
    notice
}

pub fn save(
    shell: &mut xiu_core::shell::Shell,
    store: &dyn xiu_core::state::PlaceStore,
    warned: &mut bool,
) -> Option<&'static str> {
    let name = shell.take_scheme_change()?;
    if let Err(err) = store.save_scheme(name)
        && !std::mem::replace(warned, true)
    {
        log::warn!("cannot save background scheme: {err}");
        return Some("Could not save background scheme");
    }
    None
}

/// A window or page redraw can have terminal work even when its scheme is paused.
pub fn animation_time(
    now: f64,
    visible: bool,
    covered: bool,
    animation: bool,
    reduced_motion: bool,
) -> Option<f64> {
    (visible && !covered && animation && !reduced_motion).then_some(now)
}

pub fn window_exposed(
    size: (u32, u32),
    visible: Option<bool>,
    minimised: bool,
    occluded: bool,
) -> bool {
    !occluded && visible != Some(false) && xiu_core::geometry::should_draw(size, minimised)
}

pub fn tab_covers_scheme(term: &xiu_term::Term) -> bool {
    term.modes().reverse || term.background_override().is_some()
}

/// Both setters are for the whole process. Serialize Xiu's callers and restore
/// the previous values on exit, including when a plug-in unwinds.
fn with_demo_frame(text: bool, refresh: Option<f64>, frame: &mut dyn FnMut()) {
    static DEMOS: Mutex<()> = Mutex::new(());
    struct Restore(bool, Option<f64>);
    impl Drop for Restore {
        fn drop(&mut self) {
            xiu_demos::set_text_shown(self.0);
            xiu_demos::set_refresh(self.1);
        }
    }
    let _lock = DEMOS.lock().unwrap_or_else(|err| err.into_inner());
    let _restore = Restore(xiu_demos::text_shown(), xiu_demos::refresh());
    xiu_demos::set_text_shown(text);
    xiu_demos::set_refresh(refresh);
    frame();
}

/// A display's refresh length in seconds from its rate in millihertz (winit's
/// `MonitorHandle::refresh_rate_millihertz`, the monitor's current video mode's): none when the
/// monitor says none or 0.
pub fn refresh_seconds(millihertz: Option<u32>) -> Option<f64> {
    millihertz
        .filter(|&mhz| mhz > 0)
        .map(|mhz| 1000.0 / f64::from(mhz))
}

/// When the window asks its monitor's rate again. Some systems name the monitor only once the
/// window is on the screen: under Wayland a surface has entered no output until it is mapped, and
/// entering one sends no event (winit has no `Moved` there), so the rate asked at the open is none.
/// While the monitor has said no rate, each of the next [`RefreshAsk::FRAMES`] drawn frames asks
/// again; an event that may change the monitor (the reveal, a move, a resize, a change of scale,
/// the window seen again) starts them over. Once a rate is heard, frames ask no more. A rate is
/// said to the plug-ins only when it changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshAsk {
    /// The rate last said, in millihertz (none: not yet; `Some(None)`: the monitor said none).
    told: Option<Option<u32>>,
    /// The drawn frames that may still ask while no rate is known.
    frames_left: u32,
}

impl Default for RefreshAsk {
    fn default() -> Self {
        RefreshAsk {
            told: None,
            frames_left: Self::FRAMES,
        }
    }
}

impl RefreshAsk {
    /// About two seconds of frames at 60 Hz: long enough for a compositor to say where the
    /// window is, short enough that a monitor with no rate is not asked every frame.
    pub const FRAMES: u32 = 120;

    pub fn seconds(&self) -> Option<f64> {
        refresh_seconds(self.told.flatten())
    }

    /// An event that may have put the window on another monitor: the frames ask again.
    pub fn rearm(&mut self) {
        self.frames_left = Self::FRAMES;
    }

    /// Whether a drawn frame asks the monitor: only while no rate is known, a limited number
    /// of times.
    pub fn after_frame(&mut self) -> bool {
        if matches!(self.told, Some(Some(_))) || self.frames_left == 0 {
            return false;
        }
        self.frames_left -= 1;
        true
    }

    /// Whether the rate just read is news for the plug-ins (none was said yet, or it changed);
    /// remembered.
    pub fn heard(&mut self, rate: Option<u32>) -> bool {
        if self.told == Some(rate) {
            return false;
        }
        self.told = Some(rate);
        true
    }
}

/// What the window, the page and a snapshot hand the painter: the registry and its listeners
/// together, so none of them draws the schemes without telling them about the text.
pub fn compiled() -> Schemes {
    Schemes {
        registry: registry(),
        scope: Some(with_demo_frame),
    }
}
