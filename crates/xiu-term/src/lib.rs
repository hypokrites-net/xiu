//! Liminal Xiu's terminal emulator: bytes in, a screen out.
//!
//! No I/O and no threads. The window feeds it a tab's output ([`Term::advance`]), draws its screen, writes its replies
//! to the pty ([`Term::take_replies`]) and shows its events in the chrome ([`Term::take_events`]). The keys, the mouse,
//! paste and focus are encoded by [`input`]; selection, copy and find read rows through [`Term::row_text`].
//!
//! The parser is `vte` 0.15 (default features), with Xiu's own OSC reader in front of it ([`osc`]); CSI, OSC and SGR
//! are decoded here.

pub mod access;
pub mod cell;
mod dispatch;
mod dump;
mod grapheme;
pub mod grid;
pub use grid::LineSize;
pub mod input;
pub mod key_event;
pub mod keyboard;
pub mod layout;
pub mod links;
pub mod osc;
pub mod recording;
mod reflow;
mod screen;
pub mod scrollback;
pub mod select;
pub mod tables;
mod term;
#[doc(hidden)]
pub mod testing;
pub mod width;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_repaired;
#[cfg(test)]
mod tests_screen_wide;

pub use dispatch::{
    DA1, DA2, base64_decode, clean_title, clipboard_clean, default_ignorable, format_color,
    parse_color,
};
pub use osc::Progress;
pub use term::{
    Charset, Config, Counts, Cursor, CursorShape, EVENTS_BYTES_MAX, EVENTS_MAX, Event, MAX_COLS,
    MAX_ROWS, MIN_COLS, MIN_ROWS, Memory, Modes, MouseMode, REP_CELLS_PER_BYTE, REPLIES_MAX, Saved,
    Shape, TabKind, Term, Theme, ViewerAction, palette,
};

impl Term {
    /// A new size: the primary screen and the scrollback reflow at once (by conhost's rules on inbox ConPTY tabs), the
    /// alternate screen is cut or padded. Clamped to 2 × 1 and 1,000 × 500.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.core.damage = self.core.damage.wrapping_add(1).max(1);
        self.core.resize(cols, rows);
    }
}
