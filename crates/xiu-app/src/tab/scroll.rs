//! A primary-screen viewport. Its top is an absolute scrollback row. History
//! rows are padded or clipped to the current grid width by the renderer.
use super::Tab;
use xiu_term::input::{
    InputModes, Mods, MouseAction, MouseButton, MouseInput, encode_mouse, encode_wheel_as_keys,
};
use xiu_term::{MouseMode, Term};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Motion {
    Lines(isize),
    PageUp,
    PageDown,
    Top,
    Bottom,
}

#[derive(Default)]
pub(crate) struct Scroll {
    pub(crate) anchor: Option<u64>,
    pub(crate) new_output: bool,
    /// Mark mode's view top: output does not move the view while it is held.
    pub(crate) hold: Option<u64>,
    /// Each native notch is three scroll rows. Keep partial notches per axis
    /// when the program asks for discrete mouse-button reports.
    report_remainder: (isize, isize),
}

impl Scroll {
    fn reports(&mut self, (x, y): (isize, isize)) -> (isize, isize) {
        let per_notch = crate::input::ROWS_PER_NOTCH as isize;
        let x = self.report_remainder.0.saturating_add(x);
        let y = self.report_remainder.1.saturating_add(y);
        self.report_remainder = (x % per_notch, y % per_notch);
        (x / per_notch, y / per_notch)
    }

    pub(crate) fn clamp(&mut self, term: &Term) {
        if let Some(top) = self.hold
            && !term.alt_screen()
        {
            let sb = term.scrollback();
            let bottom = sb.first_abs().saturating_add(sb.len() as u64);
            let top = top.max(sb.first_abs());
            self.anchor = (top < bottom).then_some(top);
        }
        if let Some(row) = self.anchor {
            let sb = term.scrollback();
            self.anchor = sb
                .len()
                .checked_sub(1)
                .map(|last| row.clamp(sb.first_abs(), sb.first_abs().saturating_add(last as u64)));
            self.new_output &= self.anchor.is_some();
        }
    }

    pub(crate) fn apply(&mut self, term: &Term, motion: Motion) {
        if term.alt_screen() {
            return;
        }
        let sb = term.scrollback();
        let first = sb.first_abs();
        let bottom = first.saturating_add(sb.len() as u64);
        let top = self.anchor.unwrap_or(bottom).clamp(first, bottom);
        let page = term.rows().saturating_sub(1) as u64;
        let next = match motion {
            Motion::Top => first,
            Motion::Bottom => bottom,
            Motion::PageUp => top.saturating_sub(page),
            Motion::PageDown => top.saturating_add(page),
            Motion::Lines(up) if up > 0 => top.saturating_sub(up as u64),
            Motion::Lines(up) => top.saturating_add(up.unsigned_abs() as u64),
        }
        .clamp(first, bottom);
        self.anchor = (next < bottom).then_some(next);
        self.new_output &= self.anchor.is_some();
    }
}

impl Tab {
    pub(crate) fn scroll(&mut self, motion: Motion) {
        self.state.with(|s| s.scroll.apply(&s.term, motion));
    }

    pub(super) fn bottom_on_input(&mut self) {
        self.chrome_dirty |= self.state.with(|s| {
            let changed = s.scroll.anchor.take().is_some();
            s.scroll.new_output = false;
            changed
        });
    }

    /// Freeze the mode once per event, before deciding who owns it. An ended
    /// tab may still have reporting enabled but only its history is live.
    pub(crate) fn mouse_modes(&self) -> InputModes {
        if self.accepts_input() {
            self.state.with(|s| s.term.input_modes())
        } else {
            InputModes::default()
        }
    }

    pub(crate) fn mouse(&mut self, now: u64, event: MouseInput, modes: InputModes) -> bool {
        let Some(bytes) = encode_mouse(&event, &modes) else {
            return false;
        };
        self.flush_resize();
        self.write_key(now, &bytes);
        true
    }

    pub(crate) fn wheel(
        &mut self,
        now: u64,
        delta: (isize, isize),
        at: Option<(usize, usize)>,
        mods: Mods,
        modes: InputModes,
    ) {
        if delta == (0, 0) {
            return;
        }
        if modes.mouse != MouseMode::Off {
            let Some((row, col)) = at else { return };
            let (x, y) = self.state.with(|s| s.scroll.reports(delta));
            for (n, positive, negative) in [
                (y, MouseButton::WheelUp, MouseButton::WheelDown),
                (x, MouseButton::WheelRight, MouseButton::WheelLeft),
            ] {
                if n == 0 {
                    continue;
                }
                let event = MouseInput {
                    button: if n > 0 { positive } else { negative },
                    action: MouseAction::Press,
                    col,
                    row,
                    mods,
                };
                if let Some(bytes) = encode_mouse(&event, &modes) {
                    self.flush_resize();
                    // A coalesced gesture is one queue item. Keep even a malformed
                    // platform delta bounded: one report past the cap is refused.
                    let count = n
                        .unsigned_abs()
                        .min(xiu_term::input::PASTE_MAX / bytes.len() + 1);
                    self.write_key(now, &bytes.repeat(count));
                }
            }
        } else if !mods.ctrl {
            self.state.with(|s| s.scroll.report_remainder = (0, 0));
            let y = delta.1;
            if y == 0 {
                return;
            }
            if !modes.alt_screen {
                self.scroll(Motion::Lines(y));
            } else if self.accepts_input() {
                // Bound the encoder's allocation to the existing input item limit.
                let rows = y.unsigned_abs().min(xiu_term::input::PASTE_MAX / 3);
                if let Some(bytes) = encode_wheel_as_keys(y > 0, rows, &modes) {
                    self.flush_resize();
                    self.write_key(now, &bytes);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Harness;
    use std::time::Duration;
    use xiu_core::grid::{CellSize, Margins};
    use xiu_core::scene::{Camera, Grid, Pose};
    use xiu_pty::{Size, lifecycle::Kind};
    use xiu_term::Config;

    #[test]
    fn scroll_anchor_survives_output_and_clamps_after_trim_and_reflow() {
        let mut h = Harness::new(Kind::Linux);
        h.tab.state.with(|s| {
            s.term = Term::new(Config {
                rows: 4,
                cols: 6,
                scrollback_rows: 80,
                ..Config::default()
            })
        });
        h.fed(&b"abcd\r\n".repeat(20));
        h.tab.scroll(Motion::PageUp);
        let at = h.tab.state.with(|s| s.scroll.anchor.unwrap());
        h.fed(&b"efgh\r\n".repeat(50));
        h.tab.state.with(|s| {
            assert_eq!(s.scroll.anchor, Some(at));
            assert!(s.scroll.new_output);
        });
        h.fed(b"\x1b[?1049h");
        h.tab.scroll(Motion::Bottom);
        h.fed(b"\x1b[?1049l");
        assert_eq!(h.tab.state.with(|s| s.scroll.anchor), Some(at));
        h.fed(&b"ijkl\r\n".repeat(100));
        h.tab
            .state
            .with(|s| assert_eq!(s.scroll.anchor, Some(s.term.scrollback().first_abs())));
        h.tab.scroll(Motion::Lines(-4));
        let before = h.tab.state.with(|s| s.scroll.anchor.unwrap());
        h.tab.resize(10, Size::cells(2, 3));
        h.tab.state.with(|s| {
            assert_eq!(s.history_epoch, 1);
            let sb = s.term.scrollback();
            let nearest = before.clamp(sb.first_abs(), sb.first_abs() + sb.len() as u64 - 1);
            assert_eq!(s.scroll.anchor, Some(nearest));
        });
        h.tab.scroll(Motion::Bottom);
        h.tab.scroll(Motion::Lines(1));
        assert!(h.tab.state.with(|s| s.scroll.anchor.is_some()));
        h.tab.focus(true);
        assert!(h.tab.state.with(|s| s.scroll.anchor.is_some()));
        h.tab.ime_commit("x");
        assert_eq!(h.writes.recv_timeout(Duration::from_secs(2)).unwrap(), b"x");
        assert!(
            h.tab
                .state
                .with(|s| s.scroll.anchor.is_none() && !s.scroll.new_output)
        );
    }

    #[test]
    fn coalesced_and_fractional_mouse_wheels_report_each_whole_notch() {
        use crate::input::Wheel;
        use winit::{dpi::PhysicalPosition, event::MouseScrollDelta};
        let mut h = Harness::new(Kind::Linux);
        h.fed(b"\x1b[?1000h\x1b[?1006h");
        let modes = h.tab.state.with(|s| s.term.input_modes());
        let bytes = |button| {
            encode_mouse(
                &MouseInput {
                    action: MouseAction::Press,
                    button,
                    col: 1,
                    row: 1,
                    mods: Mods::NONE,
                },
                &modes,
            )
            .unwrap()
        };
        let read = || h.writes.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut horizontal = Wheel::default();
        let mut vertical = Wheel::default();
        for (i, delta) in [
            MouseScrollDelta::LineDelta(-2., 3.),
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(9., 14.)),
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(9., 14.)),
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(6., 8.)),
        ]
        .into_iter()
        .enumerate()
        {
            let movement = (horizontal.columns(delta, 8), vertical.rows(delta, 12));
            h.tab
                .wheel(i as u64, movement, Some((1, 1)), Mods::NONE, modes);
        }
        h.tab.ime_commit("fence");
        assert_eq!(read(), bytes(MouseButton::WheelUp).repeat(3));
        assert_eq!(read(), bytes(MouseButton::WheelLeft).repeat(2));
        assert_eq!(read(), bytes(MouseButton::WheelUp));
        assert_eq!(read(), bytes(MouseButton::WheelRight));
        assert_eq!(read(), b"fence");
    }

    #[test]
    fn horizontal_scrolling_without_reporting_discards_partial_program_notches() {
        let mut h = Harness::new(Kind::Linux);
        h.fed(b"\x1b[?1000h");
        h.tab
            .wheel(1, (1, 2), Some((0, 0)), Mods::NONE, h.tab.mouse_modes());
        h.fed(b"\x1b[?1000l");
        h.tab
            .wheel(2, (3, 0), None, Mods::NONE, h.tab.mouse_modes());
        h.fed(b"\x1b[?1000h");
        h.tab
            .wheel(3, (2, 1), Some((0, 0)), Mods::NONE, h.tab.mouse_modes());
        h.tab.ime_commit("fence");
        assert_eq!(
            h.writes.recv_timeout(Duration::from_secs(2)).unwrap(),
            b"fence"
        );
    }

    #[test]
    fn the_wheel_can_read_an_ended_tabs_history() {
        let mut h = Harness::new(Kind::Linux);
        h.fed(&b"line\r\n".repeat(50));
        h.fed(b"\x1b[?1000h");
        h.wakes.recv_timeout(Duration::from_secs(2)).unwrap();
        h.tab.take_wake(0);
        h.exit.send(xiu_pty::Ended::Exit(0)).unwrap();
        h.wakes.recv_timeout(Duration::from_secs(2)).unwrap();
        h.tab.take_wake(1);
        h.output.send(Vec::new()).unwrap();
        h.wakes.recv_timeout(Duration::from_secs(2)).unwrap();
        h.tab.take_wake(2);
        assert!(h.tab.ended());
        h.tab
            .wheel(3, (0, 3), None, Mods::NONE, h.tab.mouse_modes());
        h.tab.state.with(|s| {
            assert_eq!(
                s.scroll.anchor,
                Some(s.term.scrollback().first_abs() + s.term.scrollback().len() as u64 - 3)
            )
        });
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn wheel_routes_mouse_alternate_and_primary_using_the_program_encoders() {
        let mut h = Harness::new(Kind::Linux);
        let cell = CellSize {
            width: 8,
            height: 16,
        };
        let margins = Margins::even(4);
        let camera = Camera::new((56, 72), Pose::FLAT).unwrap();
        let grid = Grid {
            cell,
            margins,
            cols: 6,
            rows: 4,
        };
        assert_eq!(camera.cell_at((-2., 90.), grid), None);
        let at = camera.cell_at((30., 25.), grid);
        assert_eq!(at, Some((1, 3)));
        h.fed(&b"row\r\n".repeat(50));
        h.tab.wheel(
            1,
            (0, 3),
            at,
            Mods {
                ctrl: true,
                ..Mods::NONE
            },
            h.tab.mouse_modes(),
        );
        assert_eq!(h.tab.state.with(|s| s.scroll.anchor), None);
        h.tab.wheel(2, (0, 3), at, Mods::NONE, h.tab.mouse_modes());
        h.tab.state.with(|s| {
            assert_eq!(
                s.scroll.anchor,
                Some(s.term.scrollback().first_abs() + s.term.scrollback().len() as u64 - 3)
            )
        });
        h.tab.wheel(2, (3, 0), at, Mods::NONE, h.tab.mouse_modes());
        assert!(h.writes.try_recv().is_err());
        for (mode, delta, button) in [
            (b"\x1b[?1000h".as_slice(), (0, 3), MouseButton::WheelUp),
            (b"\x1b[?1006h", (-3, 0), MouseButton::WheelLeft),
        ] {
            h.fed(mode);
            let expected = h.tab.state.with(|s| {
                encode_mouse(
                    &MouseInput {
                        button,
                        action: MouseAction::Press,
                        col: 3,
                        row: 1,
                        mods: Mods::NONE,
                    },
                    &s.term.input_modes(),
                )
                .unwrap()
            });
            h.tab.wheel(3, delta, at, Mods::NONE, h.tab.mouse_modes());
            assert_eq!(
                h.writes.recv_timeout(Duration::from_secs(2)).unwrap(),
                expected
            );
            assert_eq!(h.tab.state.with(|s| s.scroll.anchor), None);
        }
        h.fed(b"\x1b[?1000l\x1b[?1049h\x1b[?1007h");
        let expected = h
            .tab
            .state
            .with(|s| encode_wheel_as_keys(false, 3, &s.term.input_modes()).unwrap());
        h.tab.wheel(4, (0, -3), at, Mods::NONE, h.tab.mouse_modes());
        assert_eq!(
            h.writes.recv_timeout(Duration::from_secs(2)).unwrap(),
            expected
        );
        h.tab.wheel(5, (-3, 0), at, Mods::NONE, h.tab.mouse_modes());
        h.fed(b"\x1b[?1007l");
        h.tab.wheel(6, (0, 3), at, Mods::NONE, h.tab.mouse_modes());
        // The committed fence proves that neither of the preceding gestures wrote bytes.
        h.tab.ime_commit("fence");
        assert_eq!(
            h.writes.recv_timeout(Duration::from_secs(2)).unwrap(),
            b"fence"
        );
    }
}
