//! The native terminal cursor's blink clock, in milliseconds on the window's clock.
use std::num::NonZeroU64;

use xiu_render::CellLook;
use xiu_term::{CursorShape, Term};

use super::{Front, Surfaces, Xiu, os};

const DEFAULT_INTERVAL: NonZeroU64 = NonZeroU64::new(530).unwrap();
const IDLE: u64 = 10_000;

#[cfg(windows)]
fn caret_interval(value: u32) -> Option<NonZeroU64> {
    match value {
        0 => Some(DEFAULT_INTERVAL), // GetCaretBlinkTime failed.
        u32::MAX => None,            // Windows INFINITE.
        ms => NonZeroU64::new(ms.into()),
    }
}

fn interval(reduced_motion: bool) -> Option<NonZeroU64> {
    if reduced_motion {
        return None;
    }
    #[cfg(windows)]
    {
        // SAFETY: The getter has no arguments and reads the system caret preference.
        caret_interval(unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCaretBlinkTime() })
    }
    #[cfg(not(windows))]
    Some(DEFAULT_INTERVAL)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Cursor {
    tab: u64,
    row: usize,
    col: usize,
    shape: CursorShape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Phase {
    pub(super) on: bool,
    next: Option<u64>,
}

impl Phase {
    const STEADY: Self = Self {
        on: true,
        next: None,
    };
}

#[derive(Default)]
pub(super) struct Blink {
    interval: Option<NonZeroU64>,
    cursor: Option<Cursor>,
    since: u64,
    /// Phase of the last prepared terminal frame. A wake alone does not change it.
    drawn_off: bool,
}

impl Blink {
    pub(super) fn restart(&mut self) {
        self.cursor = None;
    }

    pub(super) fn key(&mut self, pressed: bool) {
        if pressed {
            self.restart();
        }
    }

    pub(super) fn retain_tab(&mut self, id: Option<u64>) {
        if self.cursor.is_some_and(|cursor| Some(cursor.tab) != id) {
            self.restart();
        }
    }

    pub(super) fn set_interval(&mut self, interval: Option<NonZeroU64>) {
        if self.interval != interval {
            self.interval = interval;
            self.restart();
        }
    }

    fn phase(&mut self, now: u64, cursor: Option<Cursor>) -> Phase {
        if self.cursor != cursor {
            self.cursor = cursor;
            self.since = now;
        }
        let Some(interval) = self.interval.filter(|_| cursor.is_some()) else {
            return Phase::STEADY;
        };
        let elapsed = now.saturating_sub(self.since);
        if elapsed >= IDLE {
            return Phase::STEADY;
        }
        let interval = interval.get();
        let on = (elapsed / interval).is_multiple_of(2);
        let next = (elapsed - elapsed % interval).saturating_add(interval);
        Phase {
            on,
            // The idle cutoff needs a wake only if it must turn the cursor back on.
            next: (next < IDLE || !on).then(|| self.since.saturating_add(next.min(IDLE))),
        }
    }

    pub(super) fn sample(
        &mut self,
        now: u64,
        id: u64,
        term: &Term,
        scroll_top: Option<u64>,
        eligible: bool,
    ) -> Phase {
        let (shape, blinks) = term.cursor_style();
        let cursor = term.cursor();
        let target = (eligible
            && self.interval.is_some()
            && blinks
            && term.modes().cursor_visible
            && CellLook::cursor_in_view(term, scroll_top))
        .then_some(Cursor {
            tab: id,
            row: cursor.row,
            col: cursor.col,
            shape,
        });
        self.phase(now, target)
    }

    pub(super) fn drew(&mut self, phase: Phase) {
        self.drawn_off = !phase.on;
    }
}

impl Surfaces {
    fn blink_deadline(&mut self, now: u64, visible: bool, focused: bool) -> (bool, Option<u64>) {
        if !visible || self.front != Front::Tab {
            self.blink.restart();
            return (false, None);
        }
        let Some(tab) = self.tabs.as_mut().filter(|tab| !tab.undrawable()) else {
            self.blink.restart();
            return (false, None);
        };
        tab.state.with(|s| {
            if tab.io.held(now, s.term.synchronized_update()) {
                self.blink.restart();
                return (false, None);
            }
            let phase = self
                .blink
                .sample(now, tab.id, &s.term, s.scroll.anchor, focused);
            let off = !phase.on;
            (self.blink.drawn_off != off, phase.next)
        })
    }

    fn blink_wait(
        &mut self,
        now: u64,
        deadline: Option<u64>,
        visible: bool,
        focused: bool,
    ) -> (bool, Option<u64>) {
        let (redraw, blink) = self.blink_deadline(now, visible, focused);
        (redraw, deadline.into_iter().chain(blink).min())
    }
}

fn window_visible(occluded: bool, visible: bool, minimised: bool, size: (u32, u32)) -> bool {
    !occluded && visible && super::should_draw(size, minimised)
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(super) fn window_seen(&self) -> bool {
        self.window.as_ref().is_some_and(|window| {
            let size = window.inner_size();
            window_visible(
                self.occluded,
                window.is_visible().unwrap_or(true),
                window.is_minimized().unwrap_or(false),
                (size.width, size.height),
            )
        })
    }

    pub(super) fn set_blink_interval(&mut self, preferences: os::VisualPreferences) {
        let visible = self.tab_visible() && self.window_seen();
        self.configure_blink(preferences, visible);
    }

    fn configure_blink(&mut self, preferences: os::VisualPreferences, visible: bool) {
        let interval = if visible && self.focused {
            interval(preferences.reduced_motion)
        } else {
            None
        };
        self.surfaces.blink.set_interval(interval);
    }

    pub(super) fn blink_wait(&mut self, now: u64, deadline: Option<u64>) -> (bool, Option<u64>) {
        let visible = self.tab_visible() && self.window_seen();
        self.configure_blink(self.visuals.visual_preferences(), visible);
        self.surfaces
            .blink_wait(now, deadline, visible, self.focused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Harness;
    use crate::window::{FrameInput, ROOT, tests::ui};
    use winit::event::Ime;
    use xiu_pty::lifecycle::Kind;
    use xiu_term::Config;

    fn term(profile_blinks: bool) -> Term {
        Term::new(Config {
            rows: 3,
            cols: 10,
            cursor_blink: profile_blinks,
            programs_may_blink: true,
            ..Default::default()
        })
    }

    fn start(harness: &Harness, profile_blinks: bool) {
        harness.tab.state.with(|s| s.term = term(profile_blinks));
    }

    fn frame(x: &mut Xiu<()>, now: u64) -> FrameInput<CellLook> {
        x.surfaces.frame(
            x.shown() && !x.keyboard.page.active(),
            x.focused,
            now,
            &mut (),
            |_, _, look, _| look,
            |_, look, _| look,
        )
    }

    fn on(x: &mut Xiu<()>, now: u64) -> bool {
        let FrameInput::Tab(look) = frame(x, now) else {
            panic!("expected a terminal frame");
        };
        look.blink_on
    }

    fn write(x: &Xiu<()>, bytes: &[u8]) {
        x.surfaces
            .tabs
            .as_ref()
            .unwrap()
            .state
            .with(|s| s.term.advance(bytes));
    }

    #[test]
    fn frame_and_wait_use_the_same_phase_and_sleep_when_idle() {
        let h = Harness::new(Kind::Linux);
        start(&h, true);
        let mut x = ui(h.tab);
        x.surfaces.blink.set_interval(Some(DEFAULT_INTERVAL));
        assert!(on(&mut x, 100));
        assert_eq!(
            x.surfaces.blink_wait(629, Some(800), true, true),
            (false, Some(630))
        );
        assert_eq!(
            x.surfaces.blink_wait(629, Some(629), true, true),
            (false, Some(629))
        );
        assert_eq!(
            x.surfaces.blink_wait(630, None, true, true),
            (true, Some(1160))
        );
        assert!(!on(&mut x, 630));
        assert_eq!(
            x.surfaces.blink_wait(631, None, true, true),
            (false, Some(1160))
        );
        assert_eq!(
            x.surfaces.blink_wait(1160, None, true, true),
            (true, Some(1690))
        );
        assert!(on(&mut x, 1160));
        let _ = frame(&mut x, 9110);
        assert_eq!(x.surfaces.blink_wait(9640, None, true, true), (true, None));
        assert!(on(&mut x, 9640));
        assert_eq!(
            x.surfaces.blink_wait(10_100, None, true, true),
            (false, None)
        );
        assert_eq!(
            x.surfaces.blink_wait(20_000, Some(25_000), true, true),
            (false, Some(25_000))
        );
        x.surfaces.blink.key(true);
        assert_eq!(
            x.surfaces.blink_wait(20_001, None, true, true),
            (false, Some(20_531))
        );
        assert!(!on(&mut x, 20_531));
    }

    #[test]
    fn an_idle_off_phase_turns_visible_at_the_pause() {
        let mut clock = Blink::default();
        clock.set_interval(NonZeroU64::new(600));
        let term = term(true);
        assert_eq!(
            clock.sample(10, 1, &term, None, true),
            Phase {
                on: true,
                next: Some(610)
            }
        );
        assert_eq!(
            clock.sample(9610, 1, &term, None, true),
            Phase {
                on: true,
                next: None
            }
        );
        clock.set_interval(NonZeroU64::new(640));
        assert!(clock.sample(10_010, 1, &term, None, true).on);
        assert_eq!(
            clock.sample(19_999, 1, &term, None, true),
            Phase {
                on: false,
                next: Some(20_010)
            }
        );
        assert_eq!(clock.sample(20_010, 1, &term, None, true), Phase::STEADY);
    }

    #[test]
    fn key_input_composition_cursor_motion_and_style_restart_the_visible_phase() {
        let h = Harness::new(Kind::Linux);
        start(&h, true);
        let mut x = ui(h.tab);
        x.surfaces.blink.set_interval(Some(DEFAULT_INTERVAL));
        assert!(on(&mut x, 0));
        assert!(!on(&mut x, 530));
        x.surfaces.blink.key(false);
        assert!(!on(&mut x, 531));
        x.surfaces.blink.key(true);
        assert!(on(&mut x, 532));
        assert!(!on(&mut x, 1062));

        x.ime_event(Ime::Preedit("仮".into(), Some((0, 3))));
        assert!(on(&mut x, 1063));
        assert!(!on(&mut x, 1593));
        x.ime_event(Ime::Commit("仮".into()));
        assert!(on(&mut x, 1594));
        assert!(!on(&mut x, 2124));

        write(&x, b"\x1b[2;3H");
        assert!(on(&mut x, 2125));
        assert!(!on(&mut x, 2655));
        write(&x, b"\x1b[5 q");
        assert!(on(&mut x, 2656));
        assert!(!on(&mut x, 3186));
        write(&x, b"\x1b[?12l");
        assert!(on(&mut x, 3187));
        assert_eq!(x.surfaces.blink_wait(3187, None, true, true), (false, None));
        write(&x, b"\x1b[?12h");
        assert!(on(&mut x, 3188));
        assert!(!on(&mut x, 3718));
        write(&x, b"\x1b[?25l");
        assert!(on(&mut x, 3719));
        assert_eq!(x.surfaces.blink_wait(3719, None, true, true), (false, None));
    }

    #[test]
    fn focus_tab_and_root_changes_leave_only_the_front_terminal_blinking() {
        let first = Harness::new(Kind::Linux);
        let second = Harness::numbered(2, Kind::Linux);
        start(&first, true);
        start(&second, false);
        let mut x = ui(first.tab);
        assert_eq!(x.surfaces.tabs.push("shell://", "Shell"), 2);
        x.surfaces.attach(second.tab);
        x.select_id(1);
        x.surfaces.blink.set_interval(Some(DEFAULT_INTERVAL));
        assert!(on(&mut x, 0));
        assert!(!on(&mut x, 530));
        x.focus_lost();
        assert!(on(&mut x, 531));
        assert_eq!(x.surfaces.blink_wait(531, None, true, false), (false, None));
        x.focused = true;
        assert!(on(&mut x, 532));
        assert!(!on(&mut x, 1062));

        x.select_id(2);
        assert!(on(&mut x, 1063));
        assert_eq!(x.surfaces.blink_wait(1063, None, true, true), (false, None));
        write(&x, b"\x1b[5 q");
        assert!(on(&mut x, 1064));
        assert!(!on(&mut x, 1594));
        x.select_id(1);
        assert!(on(&mut x, 1595));
        // Away and back before a frame starts the visible phase again too.
        assert!(!on(&mut x, 2125));
        x.select_id(2);
        x.select_id(1);
        assert!(on(&mut x, 2126));
        x.select_id(ROOT);
        assert_eq!(frame(&mut x, 2125), FrameInput::Root);
        assert_eq!(x.surfaces.blink_wait(2125, None, true, true), (false, None));
    }

    #[test]
    fn hidden_minimised_or_reduced_motion_windows_have_no_blink_deadline() {
        let h = Harness::new(Kind::Linux);
        start(&h, true);
        let mut x = ui(h.tab);
        let size = (640, 480);
        assert!(window_visible(false, true, false, size));
        for (occluded, visible, minimised, size) in [
            (true, true, false, size),
            (false, false, false, size),
            (false, true, true, size),
            (false, true, false, (0, 0)),
        ] {
            x.surfaces.blink.set_interval(Some(DEFAULT_INTERVAL));
            assert!(on(&mut x, 0));
            assert!(!on(&mut x, 530));
            let visible = window_visible(occluded, visible, minimised, size);
            x.configure_blink(os::VisualPreferences::default(), visible);
            assert_eq!(
                x.surfaces.blink_wait(531, None, visible, true),
                (false, None)
            );
        }
        x.surfaces.blink.set_interval(Some(DEFAULT_INTERVAL));
        assert!(on(&mut x, 1000));
        assert!(!on(&mut x, 1530));
        x.configure_blink(
            os::VisualPreferences {
                reduced_motion: true,
                ..Default::default()
            },
            true,
        );
        assert_eq!(x.surfaces.blink_wait(1531, None, true, true), (true, None));
        assert!(on(&mut x, 1531));
        assert_eq!(x.surfaces.blink_wait(1532, None, true, true), (false, None));
    }

    #[test]
    fn a_scrolled_out_cursor_and_a_synchronized_frame_have_no_blink_deadline() {
        let h = Harness::new(Kind::Linux);
        start(&h, true);
        let mut x = ui(h.tab);
        x.surfaces.blink.set_interval(Some(DEFAULT_INTERVAL));
        write(&x, b"a\r\nb\r\nc\r\nd");
        assert!(on(&mut x, 0));
        assert!(!on(&mut x, 530));
        let tab = x.surfaces.tabs.as_ref().unwrap();
        tab.state
            .with(|s| s.scroll.anchor = Some(s.term.scrollback().first_abs()));
        assert!(on(&mut x, 531));
        assert_eq!(x.surfaces.blink_wait(531, None, true, true), (false, None));

        // The top live row is still visible below the history row.
        write(&x, b"\x1b[H");
        assert!(on(&mut x, 532));
        assert_eq!(
            x.surfaces.blink_wait(532, None, true, true),
            (false, Some(1062))
        );
        assert!(!on(&mut x, 1062));
        write(&x, b"\x1b[?2026h");
        assert_eq!(
            x.surfaces.blink_wait(1063, Some(1213), true, true),
            (false, Some(1213))
        );
        assert_eq!(frame(&mut x, 1063), FrameInput::Hold);
        write(&x, b"\x1b[?2026l");
        assert!(on(&mut x, 1064));
    }

    #[cfg(windows)]
    #[test]
    fn windows_caret_preference_preserves_custom_time_and_never() {
        assert_eq!(caret_interval(0), Some(DEFAULT_INTERVAL));
        assert_eq!(caret_interval(875), NonZeroU64::new(875));
        assert_eq!(caret_interval(u32::MAX), None);
    }

    #[test]
    fn classic_passes_shape_and_blink_to_the_host() {
        let mut term = term(false);
        let mut renderer = xiu_classic::Renderer::new(xiu_classic::Depth::Mono);
        for (input, expected) in [
            (b"\x1b[5 q".as_slice(), "\x1b[5 q"),
            (b"\x1b[?12l", "\x1b[6 q"),
            (b"\x1b[?12h", "\x1b[5 q"),
        ] {
            term.advance(input);
            let bytes = renderer.draw(&xiu_classic::Frame::from_term(&term));
            assert!(std::str::from_utf8(&bytes).unwrap().contains(expected));
        }
    }
}
