//! The host for the length of Classic mode: entered once, drawn to, and left as it was when dropped.

use crate::caps::Depth;
use crate::frame::Frame;
use crate::input::mode_sync;
use crate::render::{ENTER, LEAVE, Renderer};
use std::io::{self, Write};
use xiu_term::input::InputModes;

/// The host's output with Classic mode on it. Dropping it writes [`LEAVE`], on every exit path that unwinds; the
/// panic hook of [`crate::host`] writes the same when a panic aborts instead.
pub struct Session<W: Write> {
    out: W,
    renderer: Renderer,
    modes: Option<InputModes>,
}

impl<W: Write> Session<W> {
    /// Enters the host's alternate screen.
    pub fn new(out: W, depth: Depth) -> io::Result<Session<W>> {
        // before a byte is written: an entry that fails half way is left like any other
        let mut session = Session {
            out,
            renderer: Renderer::new(depth),
            modes: None,
        };
        session.out.write_all(ENTER)?;
        session.out.flush()?;
        Ok(session)
    }

    /// Draws `frame` (only what changed since the last one) and keeps the host's input modes the inner program's.
    pub fn draw(&mut self, frame: &Frame, modes: &InputModes) -> io::Result<()> {
        let mut bytes = mode_sync(self.modes.as_ref(), modes);
        self.modes = Some(*modes);
        bytes.extend(self.renderer.draw(frame));
        if !bytes.is_empty() {
            self.out.write_all(&bytes)?;
            self.out.flush()?;
        }
        Ok(())
    }

    /// The next draw repaints the whole screen (the host's size changed).
    pub fn invalidate(&mut self) {
        self.renderer.invalidate();
    }

    /// The host window's title (OSC 2), from the inner program's (already cleaned by the emulator).
    pub fn title(&mut self, title: &str) -> io::Result<()> {
        let clean: String = title.chars().filter(|c| !c.is_control()).collect();
        write!(self.out, "\x1b]2;{clean}\x1b\\")?;
        self.out.flush()
    }

    pub fn bell(&mut self) -> io::Result<()> {
        self.out.write_all(b"\x07")?;
        self.out.flush()
    }
}

impl<W: Write> Drop for Session<W> {
    fn drop(&mut self) {
        let _ = self.out.write_all(LEAVE);
        let _ = self.out.flush();
    }
}
