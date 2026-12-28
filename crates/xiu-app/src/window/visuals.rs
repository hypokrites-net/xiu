use super::Xiu;

pub(super) struct FrameVisuals {
    pub animation: Option<f64>,
    pub flash_at: Option<u64>,
    pub high_contrast: bool,
}

/// How long the console's switch waits at most for the first text of its shell, in milliseconds.
pub(super) const FIRST_TEXT_MS: u64 = 1000;

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// The moment the text is drawn at in the frame at `now` (milliseconds) while the overlay is
    /// switched on or off as a tube television does it, none at rest
    /// (`xiu_core::overlay::Tube`): its level, and where the circuits have the beam, which
    /// shakes while they come up and while the supply falls away, each switch in its own way.
    /// It follows the overlay however that was switched (the circle, its shortcut, the
    /// `overlay` command); the overlay itself, the keys' gate, is switched at once and waits for
    /// nothing here. While the text goes off it is still the frame's picture
    /// ([`super::Surfaces`]' `fading`). Not at all where the system asks for less motion, with
    /// `--no-animation`, or with the window's `effect` kept as off: then the text comes and goes
    /// from one frame to the next, also from half-way, and nothing shakes. Nor while the
    /// keyboard's page is open (it is in the window, not the text), nor going off for a tab that
    /// holds its picture back: the last frame could draw nothing of it, so it is gone at once.
    pub(super) fn tube_level(&mut self, now: u64) -> Option<xiu_core::overlay::Moment> {
        let shown = self.shown();
        let motion = self.plays_tube() && !self.keyboard.page.active();
        let tube = self.tube.get_or_insert(xiu_core::overlay::Tube::new(shown));
        if tube.going_off() && !self.surfaces.fading {
            tube.rest(shown);
        }
        tube.wait(now);
        let moment = tube.follow(shown, now, motion);
        self.surfaces.fading = tube.going_off();
        moment
    }

    /// Whether the window switches its text as a tube television does, or from one frame to the next.
    pub(super) fn plays_tube(&self) -> bool {
        let less = self.visuals.visual_preferences().reduced_motion;
        self.animation && self.tube_effect && !less
    }

    /// A frame is on the screen at `now`, and a switch that began with it goes on from here, however long the frame
    /// took. A shell that has just started has nothing to show yet: the switch waits for its first text.
    pub(super) fn tube_shown(&mut self, now: u64) {
        if !self.awaits_text(now)
            && let Some(tube) = &mut self.tube
        {
            tube.frame_shown(now);
        }
    }

    fn awaits_text(&mut self, now: u64) -> bool {
        let Some(due) = self.surfaces.text_due.filter(|_| self.shown()) else {
            return false;
        };
        let blank = |tab: &crate::tab::Tab| {
            let blank = |term: &xiu_term::Term| (0..term.rows()).all(|i| term.row(i).is_blank());
            !tab.ended() && tab.state.with(|s| blank(&s.term))
        };
        let waits = now < due
            && self.surfaces.front == super::Front::Tab
            && self.surfaces.tabs.as_ref().is_some_and(blank);
        if !waits {
            self.surfaces.text_due = None;
        }
        waits
    }

    /// Before a frame: once a switch over a page is over, or was cut short, everything is that of what is in front.
    pub(super) fn settle_switch(&mut self) {
        if self.surfaces.fading || self.tube.is_some_and(|tube| tube.moving()) {
            return;
        }
        if self.surfaces.leaving.take().is_some() {
            // Letters of another size end what the pointer does, but a press on the row may be half done.
            let press = self.bar_press.take();
            self.sync_console();
            self.bar_press = press;
            self.set_ground();
        }
        self.drop_page_under();
    }

    /// A switch of the text that nobody sees (the window hidden or minimised, a page over the
    /// text) is at its end at once: the next frame that is drawn is the still picture. The
    /// switches stay counted, so the next one that is seen is like none before it.
    pub(super) fn end_tube(&mut self) {
        if let Some(tube) = &mut self.tube {
            tube.end();
        }
        self.surfaces.fading = false;
    }

    pub(super) fn frame_visuals(&self, now: u64) -> FrameVisuals {
        let preferences = self.visuals.visual_preferences();
        FrameVisuals {
            animation: self.animation_time(preferences),
            flash_at: self.motion_allowed(preferences).then_some(now),
            high_contrast: preferences.high_contrast,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::os::VisualPreferences;
    use crate::tab::tests::Harness;
    use crate::window::tests::ui;
    use xiu_core::wake::{UserEvent, WakeSender};
    use xiu_pty::lifecycle::Kind;

    #[test]
    fn desktop_change_repaints_stops_scheme_and_cancels_live_bell() {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        let shell = x.shell.as_mut().unwrap();
        shell.set_schemes(&crate::schemes::registry().names(), Some("ball"));
        shell.set_animation(true);
        let tab = x.surfaces.tabs.as_mut().unwrap();
        tab.ring_bell(0, true);
        assert!(tab.flashing(0));
        let frame = x.frame_visuals(0);
        assert!(frame.animation.is_some());
        assert_eq!(frame.flash_at, Some(0));
        assert!(!frame.high_contrast);

        let source = x.visuals.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let events = WakeSender::new(tx, |tx, event| tx.send(event).is_ok());
        let reduced = VisualPreferences {
            high_contrast: true,
            reduced_motion: true,
            ..Default::default()
        };
        source.publish(reduced, &events);
        source.publish(reduced, &events);
        assert_eq!(rx.try_recv(), Ok(UserEvent::Wake));
        assert!(rx.try_recv().is_err());
        let frame = x.frame_visuals(1);
        assert!(frame.high_contrast);
        assert!(frame.animation.is_none());
        assert!(frame.flash_at.is_none());
        x.poll_tabs(1, &mut false, &mut None);
        assert!(!x.surfaces.tabs.as_mut().unwrap().flashing(1));

        source.publish(VisualPreferences::default(), &events);
        assert_eq!(rx.try_recv(), Ok(UserEvent::Wake));
        let frame = x.frame_visuals(2);
        assert!(!frame.high_contrast);
        assert!(frame.animation.is_some());
        assert_eq!(frame.flash_at, Some(2));
    }

    use crate::window::{FrameInput, Xiu};
    use xiu_core::overlay::{TUBE_OFF_MS, TUBE_ON_MS};

    /// What the frame at `now` is drawn from: the tab (true), or the root's view.
    fn draws_tab(x: &mut Xiu<()>, now: u64) -> bool {
        let shown = x.shown() && !x.keyboard.page.active();
        let frame = x
            .surfaces
            .frame(shown, true, now, &mut (), |_, _, _, _| (), |_, (), _| ());
        frame == FrameInput::Tab(())
    }

    fn shown_ui() -> Xiu<()> {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        x.shell.as_mut().unwrap().set_overlay(true);
        // as a window started without --no-animation
        x.animation = true;
        x
    }

    impl Xiu<()> {
        /// What the window's loop does with the switch for a frame that is on the screen `took` milliseconds after
        /// `now`, when it was begun.
        pub(in crate::window) fn frame_taking(
            &mut self,
            now: u64,
            took: u64,
        ) -> Option<xiu_core::overlay::Moment> {
            let moment = self.tube_level(now);
            self.settle_switch();
            self.tube_shown(now + took);
            moment
        }

        /// The same for one that takes no time.
        pub(in crate::window) fn frame_at(
            &mut self,
            now: u64,
        ) -> Option<xiu_core::overlay::Moment> {
            self.frame_taking(now, 0)
        }

        /// The levels of the frames that move from `now` on, the first one on the screen after `first` milliseconds
        /// and each other one after 16. The clock stands behind the frame that rests again.
        pub(in crate::window) fn moving_frames(&mut self, now: &mut u64, first: u64) -> Vec<f64> {
            let mut levels = Vec::new();
            loop {
                let took = if levels.is_empty() { first } else { 16 };
                let moment = self.frame_taking(*now, took);
                *now += took;
                let Some(moment) = moment else { return levels };
                assert!(self.tube.unwrap().moving(), "the next frame is asked for");
                levels.push(moment.level);
                assert!(levels.len() < 1000, "it never rests");
            }
        }
    }

    /// The driver makes ready what the effect needs in its first frame, and that may take longer than the effect.
    #[test]
    fn the_first_switch_after_the_start_is_seen_as_the_third_however_long_its_first_frame_takes() {
        let mut x = shown_ui();
        x.shell.as_mut().unwrap().set_overlay(false);
        let mut now = 0;
        assert!(x.moving_frames(&mut now, 16).is_empty());
        let mut runs = Vec::new();
        for first in [600, 16, 16, 600] {
            x.shell.as_mut().unwrap().toggle_overlay();
            runs.push(x.moving_frames(&mut now, first));
            now += 5000;
        }
        assert_eq!(runs[0].len(), 1 + TUBE_ON_MS.div_ceil(16) as usize);
        assert_eq!(runs[0], runs[2], "on");
        assert_eq!(runs[1], runs[3], "off");
        // The frames that miss the screen take nothing of it either.
        x.shell.as_mut().unwrap().toggle_overlay();
        for missed in [0, 300, 900] {
            assert_eq!(x.tube_level(now + missed).unwrap().level, 0.0);
        }
        now += 900;
        assert_eq!(x.moving_frames(&mut now, 16), runs[0]);
    }

    /// The level the frame at `now` is drawn at while the text is switched, none at rest.
    fn level(x: &mut Xiu<()>, now: u64) -> Option<f64> {
        x.frame_at(now).map(|moment| moment.level)
    }

    #[test]
    fn the_beam_shakes_in_each_switch_in_its_own_way_and_not_at_all_without_motion() {
        use xiu_core::overlay::Beam;
        let mut x = shown_ui();
        assert_eq!(x.frame_at(0), None);
        // The moments of a switch, every millisecond: what the renderer is given.
        let switch = |x: &mut Xiu<()>, from: u64| {
            x.shell.as_mut().unwrap().toggle_overlay();
            let moments: Vec<_> = (0..TUBE_ON_MS.max(TUBE_OFF_MS))
                .map(|ms| x.frame_at(from + ms).expect("it moves"))
                .collect();
            assert_eq!(x.frame_at(from + 450), None, "at rest: nothing is reckoned");
            moments
        };
        // off, on, off, on: in each the beam is where the circuits have it for that switch's
        // number, off its place for most of the time, and no two switches are alike
        let runs: Vec<_> = (0..4).map(|i| switch(&mut x, 1000 * (i + 1))).collect();
        for (i, moments) in runs.iter().enumerate() {
            let (on, number) = (i % 2 == 1, i as u64 + 1);
            for moment in moments {
                assert_eq!(moment.beam, Beam::at(on, moment.level, number), "{number}");
            }
            let shaking = moments.iter().filter(|m| m.beam != Beam::STILL).count();
            assert!(shaking > 400, "switch {number}: {shaking}");
        }
        assert_eq!(x.tube.unwrap().switch(), 4);
        assert!(runs[0][300].beam != runs[2][300].beam && runs[1][300].beam != runs[3][300].beam);
        // turned round half-way: the beam goes on from where it is
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(level(&mut x, 6000), Some(1.0));
        let before = x.frame_at(6200).unwrap();
        assert!(before.beam != Beam::STILL);
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(x.frame_at(6200), Some(before), "no jump");
        assert_eq!(x.tube.unwrap().switch(), 6);
        assert_eq!(x.frame_at(6200 + 450), None);
        // A window nobody sees ends the switch, and what is switched meanwhile is not played;
        // the switches stay counted all the same, so the next one seen is a new one.
        x.shell.as_mut().unwrap().toggle_overlay();
        assert!(x.frame_at(7000).is_some());
        x.end_tube();
        assert!(!x.tube.unwrap().moving(), "no frame is asked for");
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(x.frame_at(7100), None);
        assert_eq!(x.tube.unwrap().switch(), 7);
        let after = switch(&mut x, 8000);
        assert_eq!(x.tube.unwrap().switch(), 8);
        assert_eq!(after[300].beam, Beam::at(false, after[300].level, 8));
        // Less motion asked for, --no-animation, or the effect kept as off: no moment at all,
        // so no beam and nothing that shakes, at any time of any switch.
        let (tx, _rx) = std::sync::mpsc::channel();
        let events = WakeSender::new(tx, |tx, event| tx.send(event).is_ok());
        for case in 0..3 {
            let mut x = shown_ui();
            match case {
                0 => x.animation = false,
                1 => x.tube_effect = false,
                _ => {
                    let reduced = VisualPreferences {
                        high_contrast: false,
                        reduced_motion: true,
                        effects_off: false,
                    };
                    x.visuals.clone().publish(reduced, &events);
                }
            }
            for now in 0..1200 {
                if now % 300 == 0 {
                    x.shell.as_mut().unwrap().toggle_overlay();
                }
                assert_eq!(x.frame_at(now), None, "{case} {now}");
                assert_eq!(x.tube.unwrap().beam(now), Beam::STILL, "{case} {now}");
                assert!(!x.tube.unwrap().moving(), "{case} {now}");
            }
            assert_eq!(x.tube.unwrap().switch(), 0, "{case}: none was played");
        }
    }

    #[test]
    fn the_circle_switches_the_keys_at_once_and_the_picture_follows_like_a_tube() {
        let mut x = shown_ui();
        // the first frame starts at rest: no effect at the start of the program
        assert_eq!(level(&mut x, 0), None);
        assert!(draws_tab(&mut x, 0));
        // off at 1000: the keys' gate is shut at once, the text is still drawn while it goes
        x.shell.as_mut().unwrap().toggle_overlay();
        assert!(!x.shown(), "nothing waits for the effect");
        assert_eq!(level(&mut x, 1000), Some(1.0));
        assert!(x.surfaces.fading);
        assert!(
            draws_tab(&mut x, 1000),
            "the living text is what is pressed"
        );
        let half = level(&mut x, 1000 + TUBE_OFF_MS / 2).unwrap();
        assert!((half - 0.5).abs() < 1e-9, "{half}");
        assert!(draws_tab(&mut x, 1000 + TUBE_OFF_MS / 2));
        // pressed again half-way: shown at once, and up from the level it has
        x.shell.as_mut().unwrap().toggle_overlay();
        assert!(x.shown());
        assert_eq!(level(&mut x, 1000 + TUBE_OFF_MS / 2), Some(half), "no jump");
        assert!(!x.surfaces.fading);
        assert!(draws_tab(&mut x, 1000 + TUBE_OFF_MS / 2));
        // within one full direction it is at rest: no level, no pass
        assert_eq!(level(&mut x, 1000 + TUBE_OFF_MS / 2 + TUBE_ON_MS), None);
        // off to the end: then the root's empty view is drawn, as before
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(level(&mut x, 5000), Some(1.0));
        assert_eq!(level(&mut x, 5000 + TUBE_OFF_MS), None);
        assert!(!x.surfaces.fading);
        assert!(!draws_tab(&mut x, 5000 + TUBE_OFF_MS));
    }

    #[test]
    fn the_window_reads_the_kept_setting_when_it_is_made() {
        struct Kept(Option<bool>);
        impl xiu_core::state::PlaceStore for Kept {
            fn load(&self) -> std::io::Result<Option<xiu_core::WindowPlace>> {
                Ok(None)
            }
            fn save(&self, _: &xiu_core::WindowPlace) -> std::io::Result<()> {
                Ok(())
            }
            fn load_scheme(&self) -> std::io::Result<Option<String>> {
                Ok(None)
            }
            fn save_scheme(&self, _: &str) -> std::io::Result<()> {
                Ok(())
            }
            fn load_effect(&self) -> std::io::Result<Option<bool>> {
                Ok(self.0)
            }
        }
        for (kept, effect) in [(None, true), (Some(true), true), (Some(false), false)] {
            let wakes = WakeSender::new((), |_, _| true);
            let x = crate::window::Xiu::<()>::new(wakes, Box::new(Kept(kept)), vec![], true);
            assert_eq!(x.tube_effect, effect, "{kept:?}");
        }
    }

    #[test]
    fn less_motion_no_animation_or_the_kept_setting_switch_from_one_frame_to_the_next() {
        // the desktop asks for less motion, also half-way through a switch
        let mut x = shown_ui();
        assert_eq!(level(&mut x, 0), None);
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(level(&mut x, 10), Some(1.0));
        let (tx, _rx) = std::sync::mpsc::channel();
        let events = WakeSender::new(tx, |tx, event| tx.send(event).is_ok());
        let reduced = VisualPreferences {
            reduced_motion: true,
            ..Default::default()
        };
        x.visuals.clone().publish(reduced, &events);
        assert_eq!(level(&mut x, 20), None, "straight to the end");
        assert!(!x.surfaces.fading && !draws_tab(&mut x, 20));
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(level(&mut x, 30), None);
        assert!(draws_tab(&mut x, 30));
        // and with motion allowed again it is back
        x.visuals
            .clone()
            .publish(VisualPreferences::default(), &events);
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(level(&mut x, 40), Some(1.0));
        assert_eq!(level(&mut x, 40 + TUBE_OFF_MS), None);

        // a window nobody sees (hidden, minimised) is at the end at once, from half-way too
        let mut x = shown_ui();
        assert_eq!(level(&mut x, 0), None);
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(level(&mut x, 100), Some(1.0));
        assert!(level(&mut x, 200).is_some_and(|level| level < 1.0) && x.surfaces.fading);
        x.end_tube();
        assert!(!x.surfaces.fading);
        assert_eq!(level(&mut x, 210), None, "seen again: the still picture");
        assert!(!x.surfaces.fading && !draws_tab(&mut x, 210));

        // The keyboard's page is in the window, not the text: the circle pressed with it open
        // closes it and switches at once, in both directions.
        let mut x = shown_ui();
        assert_eq!(level(&mut x, 0), None);
        x.keyboard.page.open_keyboard();
        assert_eq!(level(&mut x, 5), None);
        x.switch_overlay();
        assert!(!x.shown() && !x.keyboard.page.active());
        assert_eq!(level(&mut x, 10), None, "text nobody saw is not played off");
        assert!(!x.surfaces.fading && !draws_tab(&mut x, 10));
        x.keyboard.page.open_keyboard();
        x.switch_overlay();
        assert!(x.shown() && !x.keyboard.page.active());
        assert_eq!(level(&mut x, 20), None);
        // switched from elsewhere while it is open, the page stays: none either
        x.keyboard.page.open_keyboard();
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(level(&mut x, 30), None, "the page is not switched");
        assert!(!x.surfaces.fading);
        // and with it closed, the circle plays again
        x.keyboard.page = Default::default();
        x.switch_overlay();
        assert_eq!(level(&mut x, 40), Some(0.0));

        // --no-animation, and the window's kept `effect = off`
        for (animation, effect) in [(false, true), (true, false)] {
            let mut x = shown_ui();
            x.animation = animation;
            x.tube_effect = effect;
            assert_eq!(level(&mut x, 0), None);
            x.shell.as_mut().unwrap().toggle_overlay();
            assert_eq!(level(&mut x, 10), None, "{animation} {effect}");
            assert!(!x.surfaces.fading && !draws_tab(&mut x, 10));
            x.shell.as_mut().unwrap().toggle_overlay();
            assert_eq!(level(&mut x, 20), None, "{animation} {effect}");
        }
    }

    #[test]
    fn the_root_s_own_text_goes_off_as_it_last_stood_there() {
        let mut x = shown_ui();
        x.surfaces.front = crate::window::Front::Root;
        assert_eq!(level(&mut x, 0), None);
        // what the root shows: its own lines, and a notice above the prompt
        x.keyboard
            .root_notice(&["a scheme was turned off".to_string()]);
        let shown = x.keyboard.view(x.shell.as_ref().unwrap(), 0);
        assert!(
            shown
                .rows
                .iter()
                .any(|row| row.text.contains("a scheme was turned off")),
            "{shown:?}"
        );
        x.surfaces.root_drawn(shown.clone(), true);
        assert_eq!(x.surfaces.root_fading(), None, "shown: nothing goes off");
        // the circle: hidden at once for the keys and for what the root says of itself
        x.switch_overlay();
        let hidden = x.keyboard.view(x.shell.as_ref().unwrap(), 100);
        assert!(hidden.rows.is_empty(), "nothing to read or type at");
        // while the picture that is pressed is the one that stood there, notice and all
        assert_eq!(level(&mut x, 100), Some(1.0));
        assert!(
            x.surfaces.fading && !draws_tab(&mut x, 100),
            "the root, not a tab"
        );
        assert_eq!(x.surfaces.root_fading(), Some(shown.clone()));
        x.surfaces.root_drawn(shown.clone(), false);
        assert_eq!(x.surfaces.root_fading(), Some(shown), "kept while it goes");
        // gone: the hidden root's own view again, and nothing is kept
        assert_eq!(level(&mut x, 100 + TUBE_OFF_MS), None);
        assert_eq!(x.surfaces.root_fading(), None);
        x.surfaces.root_drawn(hidden, false);
        assert!(x.surfaces.root_shown.is_none());
        // a page over the root's text, or a tab in front: not the root's own text, not kept
        x.shell.as_mut().unwrap().toggle_overlay();
        let view = x.keyboard.view(x.shell.as_ref().unwrap(), 2000);
        x.surfaces.root_drawn(view.clone(), false);
        assert!(x.surfaces.root_shown.is_none());
        x.surfaces.front = crate::window::Front::Tab;
        x.surfaces.root_drawn(view, true);
        assert!(x.surfaces.root_shown.is_none());
    }

    /// No window in tests: these are the places where the window's own loop takes the switch
    /// in, each of them kept as it is written.
    #[test]
    fn the_window_s_loop_asks_for_the_switch_and_draws_it() {
        let flat = |s: &str| s.split_whitespace().collect::<String>();
        let window = flat(include_str!("../window.rs"));
        for part in [
            // each frame: the level, given to the renderer before the frame is made
            "lettube=self.tube_level(now);self.set_ground();self.settle_switch();",
            "renderer.set_tube(tube);",
            // its time counts from the frame that is on the screen, by the clock after that
            "ifoutcome==FrameOutcome::Presented{\
             self.tube_shown(self.started.elapsed().as_millis()asu64);",
            // what it needs is made ready once the window is there, if it plays at all
            "letplays=self.plays_tube();\
             ifletSome(renderer)=self.renderer.as_mut().filter(|_|plays){\
             renderer.make_tube_ready();}",
            // a window nobody sees ends it, also one of which only the surface says so
            "renderer.pause_scheme();self.end_tube();log::trace!(\"notdrawn:",
            "renderer.pause_scheme();}self.end_tube();log::debug!(\"thewindowcannotbeseen",
            "ifoccluded{self.end_tube();",
            // the key of the console, over a page as well
            "TabKey::Console=>{self.switch_to(CONSOLE);",
            // the circle and its shortcut
            "ifletSome(effect)=self.switch_overlay(){self.after(event_loop,effect);}",
            // the root's frame: no switch of text that is not drawn, the text as it stood
            // while it goes off, kept when it was drawn, and a reader told of the hidden root
            "if!shown&&!fading{",
            "renderer.set_tube(None);}",
            "}elseifletSome(last)=self.surfaces.root_fading(){last}else{",
            "iffading&&read.is_some(){",
            "read=Some(self.keyboard.view(shell,now));}",
            "self.surfaces.root_drawn(view,shown&&!page);",
            // a tab that holds its picture back: no frame asked for in a loop
            "FrameInput::Hold=>{renderer.pause_scheme();return;}",
            // the next frame while it moves
            "letswitching=self.tube.is_some_and(|tube|tube.moving());\
             ifkeeps_drawing(animating||switching,presented,!self.occluded){",
        ] {
            assert!(window.contains(part), "{part}");
        }
    }

    #[test]
    fn a_tab_that_holds_its_picture_back_goes_off_at_once() {
        let mut x = shown_ui();
        assert_eq!(level(&mut x, 0), None);
        assert!(draws_tab(&mut x, 0));
        // a program in the tab is in the middle of an update of its whole screen
        let tab = x.surfaces.tabs.as_ref().unwrap();
        tab.state.with(|state| state.term.advance(b"\x1b[?2026h"));
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(level(&mut x, 100), Some(1.0));
        assert!(x.surfaces.fading);
        // nothing of it can be drawn: the frame is the hidden root's, and the switch is over
        assert!(!draws_tab(&mut x, 100));
        assert!(!x.surfaces.fading);
        assert_eq!(
            level(&mut x, 116),
            None,
            "no level is left for the next frame"
        );
        assert!(!x.surfaces.fading && !draws_tab(&mut x, 116));
        // coming on while it is held, nothing is drawn until it lets go, as ever
        x.shell.as_mut().unwrap().toggle_overlay();
        assert_eq!(level(&mut x, 130), Some(0.0));
        // the switch that was cut short stays counted: this one is the second, like none before
        assert_eq!(x.tube.unwrap().switch(), 2);
        let frame = x
            .surfaces
            .frame(true, true, 130, &mut (), |_, _, _, _| (), |_, (), _| ());
        assert!(frame == FrameInput::Hold);
    }

    #[test]
    fn a_reader_is_not_read_the_text_again_while_it_goes_off() {
        let mut x = shown_ui();
        x.surfaces.access.connect();
        assert_eq!(level(&mut x, 0), None);
        assert!(draws_tab(&mut x, 0));
        let builds = x.surfaces.access.builds();
        assert!(builds > 0, "shown: the reader has the text");
        x.shell.as_mut().unwrap().toggle_overlay();
        for now in [100, 116, 133] {
            assert!(level(&mut x, now).is_some());
            assert!(draws_tab(&mut x, now), "the picture still is the tab's");
            assert_eq!(x.surfaces.access.builds(), builds, "{now}");
        }
    }
}
