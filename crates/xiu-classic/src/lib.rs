//! Liminal Xiu's Classic mode, the fallback that always works: when Xiu runs inside another terminal (a Linux text
//! console, SSH, a serial line, Windows Terminal) it draws its emulator's screen as standard terminal text and colour
//! codes instead of with the GPU.
//!
//! - [`frame`]: a snapshot of a [`xiu_term::Term`]'s visible screen, cell by cell, with its cursor;
//! - [`caps`]: the host's colour depth (`COLORTERM`, `TERM`, ...) and the downgrade of a colour to it;
//! - [`render`]: a frame as ANSI/VT bytes, a full repaint or only the cells that changed since the last frame;
//! - [`input`]: the host's input bytes made the inner program's (paste and focus through `xiu_term::input`), and the
//!   host's input modes kept in step with the inner program's;
//! - [`session`]: the host's alternate screen entered at start and everything restored when it is dropped;
//! - [`host`]: the only I/O here: raw mode, the host's size and its resizes, the panic hook that restores the host.

pub mod caps;
pub mod frame;
pub mod host;
pub mod input;
pub mod render;
pub mod session;

pub use caps::Depth;
pub use frame::Frame;
pub use render::Renderer;
pub use session::Session;

#[cfg(test)]
mod tests;
