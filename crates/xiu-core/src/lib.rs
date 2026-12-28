//! Liminal Xiu's logic, kept apart from any window so it can be tested without one: where the
//! window opens the first time ([`geometry`]), whether a kept place is still on a monitor
//! ([`geometry::restorable`]), where the place is kept per OS account ([`state`]), which
//! renderers are tried and in what order ([`backend`]), the window's title ([`title`]), what
//! follows a frame that was not presented ([`frame`]), and the text shell the window shows
//! ([`shell`]: its line editing and history in [`line`], UTF-8 widths and wrapping in [`text`],
//! the grid in pixels in [`grid`]), the lines moving behind it ([`mystify`]), the circle that shows or hides
//! the shell's text ([`overlay`]), the triangle, square and X beside it that are the window's controls ([`controls`]), with the executable's command line ([`cli`]); the logs' line start
//! ([`stamp`]) and a slow step's time (`timed`).
//!
//! Every size and position here is in physical pixels, as the OS gives them to a
//! per-monitor-DPI-aware (v2) process; a monitor's scale factor is carried beside them.

pub mod backend;
pub mod cli;
pub mod controls;
pub mod found;
pub mod frame;
pub mod geometry;
pub mod grid;
pub mod line;
pub mod linux;
pub mod menu;
pub mod mystify;
pub mod overlay;
pub mod profile_store;
pub mod profiles;
pub mod question;
pub mod recent;
pub mod redact;
pub mod scene;
pub mod session_url;
pub mod shares;
pub mod shell;
pub mod sites;
pub mod stamp;
pub mod state;
pub mod telnet;
pub mod text;
pub mod timed;
pub mod title;
pub mod wake;

pub use backend::RenderBackend;
pub use frame::{FrameOutcome, Retry};
pub use geometry::{Frame, Observed, PlaceTracker, Rect, RevealPlan, WindowPlace, WorkArea};
pub use state::{PlaceStore, StateLocation};
pub use xiu_term::recording;
