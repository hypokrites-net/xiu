//! Background schemes for Liminal Xiu, the terminal. Xiu compiles it in (a Cargo dependency of its
//! executable, no JavaScript and nothing loaded at run time) and adds its schemes to its registry
//! with [`register`]; the shell lists them (`scheme list`) and switches between them (`scheme set
//! <name>`).
//!
//! Two schemes, each its own scene, made, moved and drawn only while it is the one chosen:
//!
//! - `ball` ([`ball_scheme`], the first), a soccer ball that bounces in a cube
//!   bounded by the window: the cube and its camera ([`space`]), the ball's flight, bounces and
//!   spin ([`ball`]), its panels ([`telstar`]), its padded shape ([`shape`]), the light moving in
//!   the cube ([`light`]), the trace's CPU twin ([`trace`]), the quality stepped down when frames
//!   run late ([`quality`]), the cube's grid and the waves that light it where the ball hits
//!   ([`ripple`]), and the shaders `ball.wgsl` and `grid.wgsl`;
//! - `mystify` ([`mystify_scheme`]), Mystify's moving lines ([`mystify`], [`lines`]) and nothing
//!   else.
//!
//! What both draw with on the GPU is [`gpu`].
//!
//! Everything a scheme needs from Xiu comes through the `xiu-scheme` crate (the trait, the
//! registry, the deterministic generator); nothing here knows Xiu's window, text or shell, except
//! whether the shell's text is shown over the scheme, which Xiu tells it with [`set_text_shown`], and
//! the display's refresh when Xiu knows it ([`set_refresh`]).
//!
//! The wgpu version: the schemes draw with the `wgpu` crate xiu-scheme's trait names (its
//! `RenderPass`), so this crate's `wgpu` must be the same version as xiu-scheme's, 30.0 now
//! (Cargo.toml). Cargo then builds one copy; a different version is a second crate whose types do
//! not match the trait's, and the build stops there.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub mod ball;
pub mod ball_scheme;
pub mod gpu;
pub mod light;
pub mod lines;
pub mod math;
pub mod mystify;
pub mod mystify_scheme;
pub mod quality;
pub mod ripple;
pub mod shape;
pub mod space;
pub mod telstar;
pub mod trace;

/// Adds this plug-in's schemes to Xiu's registry: `ball` first, then `mystify`.
pub fn register(registry: &mut xiu_scheme::Registry) {
    registry.add(ball_scheme::entry());
    registry.add(mystify_scheme::entry());
}

/// Whether the shell's text is shown over the schemes before Xiu first says: hidden.
pub const TEXT_SHOWN_AT_START: bool = false;

/// Whether the shell's text is shown over the schemes now.
static TEXT_SHOWN: AtomicBool = AtomicBool::new(TEXT_SHOWN_AT_START);

/// Tells the schemes whether Xiu's text (its terminal overlay) is shown over them: while it is, they keep down what
/// would make it hard to read (the `ball` scheme's ball and its cube's ripples are dimmed,
/// [`ball_scheme::BRIGHTNESS_UNDER_TEXT`]; Mystify's lines are kept dim always); while it is hidden, they are drawn at
/// full brightness. Read at each frame. (xiu-scheme's interface has no word for it: Xiu calls this from its painter
/// before every frame it draws.)
pub fn set_text_shown(shown: bool) {
    TEXT_SHOWN.store(shown, Ordering::Relaxed);
}

/// What [`set_text_shown`] said last (false, the text hidden, until it is called).
pub fn text_shown() -> bool {
    TEXT_SHOWN.load(Ordering::Relaxed)
}

/// The display's refresh length in seconds as the host last said (`f64` bits; 0: not said).
static REFRESH: AtomicU64 = AtomicU64::new(0);

/// Tells the schemes how long the display's refresh is, in seconds, when the host knows it (the monitor's rate); `None`
/// when it does not. The ball's quality judges late frames against it ([`quality::Quality::set_refresh`]): without it,
/// frames over budget from the very first are told apart only by a guess (no display slower than 50 Hz). Read at each
/// step; a value that is not a length is ignored. (Like [`set_text_shown`], outside xiu-scheme's interface.)
pub fn set_refresh(seconds: Option<f64>) {
    let bits = seconds
        .filter(|s| s.is_finite() && *s > 0.0 && *s <= 1.0)
        .map_or(0, f64::to_bits);
    REFRESH.store(bits, Ordering::Relaxed);
}

/// What [`set_refresh`] said last (`None` until it is called).
pub fn refresh() -> Option<f64> {
    match REFRESH.load(Ordering::Relaxed) {
        0 => None,
        bits => Some(f64::from_bits(bits)),
    }
}
