//! The see-through window: which opacity a frame has, why the window stays solid where it does,
//! what the system is told of it, and the keys with their small sign.
use super::*;
use xiu_command::{Context, Opacity};
use xiu_render::{Glass, Host, Solid};

/// How long the sign of a key's new value stands, in milliseconds.
pub(super) const SIGN_MS: u64 = 1500;

const NO_BLUR: &str = if cfg!(windows) {
    "Windows does it from Windows 11 22H2 on"
} else {
    "Xiu has none on this system"
};

/// What the window knows of its system, and what it told it last.
#[derive(Default)]
pub(super) struct Ground {
    /// None until the window is there.
    host: Option<Host>,
    can_blur: bool,
    told: Told,
}

/// A window that was told nothing is a solid one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Told {
    see_through: bool,
    blur: bool,
}

/// The ground of one frame.
#[derive(Debug, PartialEq)]
struct Plan {
    glass: Option<Glass>,
    told: Told,
    /// Why the window stays solid whatever is chosen, and why nothing behind it is blurred.
    solid: Option<&'static str>,
    sharp: Option<&'static str>,
}

/// What a person asked of the system comes first: high contrast, then no transparency.
fn why_solid(
    preferences: os::VisualPreferences,
    offered: Result<(), Solid>,
) -> Option<&'static str> {
    if preferences.high_contrast {
        return Some("high contrast is on");
    }
    if preferences.effects_off {
        return Some("transparency effects are off in the settings of the system");
    }
    Some(match offered.err()? {
        Solid::NoMode => {
            "this graphics driver cannot do it (LIMINAL_XIU_BACKEND=gl draws with another)"
        }
        Solid::NoCompositor => "no compositing manager runs on this desktop",
        Solid::NewWindow => "it begins with the next start of Xiu",
    })
}

fn plan(
    wanted: Opacity,
    preferences: os::VisualPreferences,
    offered: Result<(), Solid>,
    can_blur: bool,
) -> Plan {
    let solid = why_solid(preferences, offered);
    // Letters that could not be read on what may be behind them have more ground under them.
    let glass = Glass::new(wanted.percent, wanted.cells, true).filter(|_| solid.is_none());
    Plan {
        told: Told {
            see_through: glass.is_some(),
            blur: glass.is_some() && wanted.blur && can_blur,
        },
        glass,
        solid,
        sharp: (!can_blur).then_some(NO_BLUR),
    }
}

/// Whether anything that was kept asks for a window that is not solid. An X window gets its alpha
/// when it is made, or never.
#[cfg(any(target_os = "linux", test))]
pub(super) fn asked_at_start(
    kept: Option<&str>,
    profiles: Option<&xiu_core::profiles::Profiles>,
) -> bool {
    let window = kept.and_then(Opacity::from_words).unwrap_or_default();
    let mut own = profiles
        .into_iter()
        .flat_map(|p| p.all())
        .filter_map(|p| p.opacity);
    window.percent < 100 || own.any(|percent| percent < 100)
}

impl Surfaces {
    /// The window's opacity, or that of the profile of the tab in front.
    fn opacity(&self, shell: &Shell) -> Opacity {
        let window = shell.opacity();
        let own = self
            .drawn_slot()
            .filter(|_| self.front == Front::Tab)
            .and_then(|slot| slot.opacity);
        Opacity {
            percent: own.unwrap_or(window.percent),
            ..window
        }
    }

    /// Takes the sign away once its time is over. Whether that changed the picture.
    pub(super) fn end_sign(&mut self, now: u64) -> bool {
        self.sign.take_if(|(_, until)| now >= *until).is_some()
    }

    pub(super) fn sign_deadline(&self) -> Option<u64> {
        self.sign.as_ref().map(|(_, until)| *until)
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// Asks the system what it can do for this window: when it is there, and again where that can
    /// change while it runs.
    pub(super) fn ask_ground(&mut self) {
        if let Some(window) = &self.window {
            self.ground.host = Some(os::glass_host(window));
            self.ground.can_blur = os::can_blur(window);
        }
    }

    /// The ground of the next frame, and what the system has to know for it. Nothing is asked of
    /// the renderer's surface or of the system while the same is wanted as for the frame before.
    pub(super) fn set_ground(&mut self) {
        if self.ground.host.is_none() {
            self.ask_ground();
        }
        let (Some(window), Some(renderer), Some(shell), Some(host)) = (
            &self.window,
            &mut self.renderer,
            &mut self.shell,
            self.ground.host,
        ) else {
            return;
        };
        let plan = plan(
            self.surfaces.opacity(shell),
            self.visuals.visual_preferences(),
            renderer.see_through(host),
            self.ground.can_blur,
        );
        shell.set_opacity_limits(plan.solid, plan.sharp);
        if let Err(why) = renderer.set_glass(plan.glass, host) {
            log::warn!("the window stays solid: {why:?}");
        }
        if self.ground.told != plan.told {
            self.ground.told = plan.told;
            os::set_glass(window, plan.told.see_through, plan.told.blur);
        }
    }

    pub(super) fn restore_opacity(&mut self) {
        let kept = self.store.load_opacity().unwrap_or_else(|e| {
            log::warn!("cannot read how see-through the window is: {e}");
            None
        });
        if let Some(shell) = &mut self.shell {
            shell.restore_opacity(kept.as_deref());
        }
    }

    /// A change by the command, the settings or a key is kept beside the window's other settings.
    pub(super) fn keep_opacity(&mut self) {
        let Some(shell) = &mut self.shell else { return };
        if let Some(words) = shell.take_opacity_change()
            && let Err(e) = self.store.save_opacity(&words)
        {
            log::warn!("cannot save how see-through the window is: {e}");
            let notice = "Could not save how see-through the window is";
            self.keyboard.root_notice(&[notice.into()]);
        }
    }

    /// A key makes the window's ground one step stronger or weaker, and says the new value. Where
    /// that is not what is seen, the sign says why.
    pub(super) fn step_opacity(&mut self, more: bool, now: u64) {
        let Some(shell) = &mut self.shell else { return };
        let next = shell.opacity().stepped(more);
        shell.set_opacity(next);
        let mut sign = format!("Opacity {} %", next.percent);
        let used = self.surfaces.opacity(shell).percent;
        if let (Some(why), _) = shell.opacity_limits()
            && used.min(next.percent) < 100
        {
            sign.push_str(&format!(": the window stays solid, {why}"));
        } else if used != next.percent {
            sign.push_str(&format!(" for the window, {used} % in this profile"));
        }
        self.surfaces.sign = Some((sign, now + SIGN_MS));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os::VisualPreferences;
    use crate::tab::tests::Harness;
    use crate::window::tests::ui;
    use xiu_core::shell::Key;
    use xiu_pty::lifecycle::Kind;

    const CALM: VisualPreferences = VisualPreferences {
        high_contrast: false,
        reduced_motion: false,
        effects_off: false,
    };

    fn at(percent: u8) -> Opacity {
        Opacity {
            percent,
            ..Opacity::SOLID
        }
    }

    #[test]
    fn a_solid_window_asks_nothing_and_a_see_through_one_only_what_there_is() {
        for blur in [false, true] {
            let solid = plan(Opacity { blur, ..at(100) }, CALM, Ok(()), true);
            assert_eq!((solid.glass, solid.told), (None, Told::default()));
        }
        let all = Opacity {
            percent: 70,
            cells: true,
            blur: true,
        };
        let open = plan(all, CALM, Ok(()), true);
        assert_eq!(open.glass, Glass::new(70, true, true));
        assert!(open.told.see_through && open.told.blur);
        assert_eq!((open.solid, open.sharp), (None, None));
        // no blur unless it is asked for, and none where the system has none
        assert!(!plan(at(70), CALM, Ok(()), true).told.blur);
        let sharp = plan(all, CALM, Ok(()), false);
        assert!(sharp.told.see_through && !sharp.told.blur);
        assert_eq!(sharp.sharp, Some(NO_BLUR));
        // the letters are looked after whatever is chosen
        for percent in [30, 50, 99] {
            let glass = plan(at(percent), CALM, Ok(()), false).glass.unwrap();
            assert!(glass.readable, "{percent}");
        }
    }

    #[test]
    fn high_contrast_effects_off_or_a_system_without_it_keep_the_window_solid_and_say_so() {
        let high_contrast = VisualPreferences {
            high_contrast: true,
            ..CALM
        };
        let effects_off = VisualPreferences {
            effects_off: true,
            ..CALM
        };
        for (preferences, offered, word) in [
            (high_contrast, Ok(()), "high contrast"),
            (effects_off, Ok(()), "transparency effects"),
            (CALM, Err(Solid::NoMode), "graphics driver"),
            (CALM, Err(Solid::NoCompositor), "compositing manager"),
            (CALM, Err(Solid::NewWindow), "next start"),
            (high_contrast, Err(Solid::NoMode), "high contrast"),
        ] {
            let wanted = Opacity {
                blur: true,
                ..at(50)
            };
            let plan = plan(wanted, preferences, offered, true);
            assert_eq!((plan.glass, plan.told), (None, Told::default()), "{word}");
            assert!(plan.solid.unwrap().contains(word), "{:?}", plan.solid);
        }
        // less motion is no reason
        let still = VisualPreferences {
            reduced_motion: true,
            ..CALM
        };
        assert!(plan(at(50), still, Ok(()), true).glass.is_some());
    }

    #[test]
    fn a_window_is_made_with_alpha_only_if_something_kept_asks_for_it() {
        use xiu_core::profiles::Profiles;
        assert!(!asked_at_start(None, None));
        assert!(!asked_at_start(Some("100 cells blur"), None));
        assert!(!asked_at_start(Some("not a value"), None));
        assert!(asked_at_start(Some("70"), None));
        let mut x = ui(Harness::new(Kind::Linux).tab);
        let shell = x.shell.as_mut().unwrap();
        assert!(!asked_at_start(None, Some(&Profiles::default())));
        for (value, asked) in [("100", false), ("60", true), ("-", false)] {
            let args = ["set", "default", "opacity", value].map(String::from);
            shell.profile_command(&args).unwrap();
            assert_eq!(asked_at_start(None, Some(shell.profiles())), asked);
        }
    }

    #[test]
    fn a_change_is_kept_and_the_next_window_starts_with_it() {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        let enter = |x: &mut Xiu<()>, line: &str| {
            let shell = x.shell.as_mut().unwrap();
            commands::key(&mut x.keyboard, shell, Key::Text(line.into()), 0);
            commands::key(&mut x.keyboard, shell, Key::Enter, 1);
            x.sync_console();
        };
        x.restore_opacity();
        x.sync_console();
        assert_eq!(x.store.load_opacity().unwrap(), None, "nothing was changed");
        enter(&mut x, "opacity 70");
        enter(&mut x, "opacity cells on");
        assert_eq!(x.store.load_opacity().unwrap().as_deref(), Some("70 cells"));
        x.shell.as_mut().unwrap().restore_opacity(None);
        x.restore_opacity();
        let kept = x.shell.as_ref().unwrap().opacity();
        assert_eq!((kept.percent, kept.cells, kept.blur), (70, true, false));
        x.step_opacity(true, 0);
        x.sync_console();
        assert_eq!(x.store.load_opacity().unwrap().as_deref(), Some("75 cells"));
    }

    #[test]
    fn a_profile_has_its_own_opacity_in_its_tabs_and_the_window_s_elsewhere() {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        let seen = |x: &Xiu<()>| x.surfaces.opacity(x.shell.as_ref().unwrap());
        let shell = x.shell.as_mut().unwrap();
        shell.set_opacity(Opacity {
            cells: true,
            ..at(85)
        });
        assert_eq!(seen(&x).percent, 85);
        x.surfaces.tabs.current_mut().unwrap().opacity = Some(50);
        assert_eq!((seen(&x).percent, seen(&x).cells), (50, true));
        x.surfaces.front = Front::Root;
        assert_eq!(seen(&x).percent, 85);
        // The console that goes off over a tab keeps its own until it is gone.
        x.surfaces.front = Front::Tab;
        let console = crate::tab::CONSOLE;
        x.surfaces.tabs.by_id_mut(console).unwrap().opacity = Some(40);
        x.surfaces.leaving = Some(console);
        assert_eq!(seen(&x).percent, 40);
        x.surfaces.leaving = None;
        assert_eq!(seen(&x).percent, 50);
    }

    #[test]
    fn a_key_s_sign_says_the_value_and_what_else_there_is_and_goes_away() {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        let sign = |x: &Xiu<()>| x.surfaces.sign.clone().unwrap().0;
        assert!(!x.surfaces.end_sign(0) && x.surfaces.sign_deadline().is_none());
        x.step_opacity(false, 1000);
        assert_eq!(sign(&x), "Opacity 95 %");
        assert_eq!(x.surfaces.sign_deadline(), Some(1000 + SIGN_MS));
        // a second press begins the time again
        x.step_opacity(false, 2000);
        assert_eq!(sign(&x), "Opacity 90 %");
        assert!(!x.surfaces.end_sign(1000 + SIGN_MS));
        assert!(x.surfaces.end_sign(2000 + SIGN_MS));
        assert!(!x.surfaces.end_sign(2001 + SIGN_MS), "once");
        // it stops at both ends
        x.shell.as_mut().unwrap().set_opacity(at(30));
        x.step_opacity(false, 0);
        assert_eq!(sign(&x), "Opacity 30 %");
        x.shell.as_mut().unwrap().set_opacity(at(100));
        x.step_opacity(true, 0);
        assert_eq!(sign(&x), "Opacity 100 %");
        // a tab whose profile has a value of its own does not change, and the sign says so
        x.surfaces.tabs.current_mut().unwrap().opacity = Some(50);
        x.step_opacity(false, 0);
        assert_eq!(
            sign(&x),
            "Opacity 95 % for the window, 50 % in this profile"
        );
        let why = why_solid(CALM, Err(Solid::NoMode));
        x.shell.as_mut().unwrap().set_opacity_limits(why, None);
        x.step_opacity(false, 0);
        assert_eq!(
            sign(&x),
            format!("Opacity 90 %: the window stays solid, {}", why.unwrap())
        );
        // a window that is meant to be solid needs no reason
        x.surfaces.tabs.current_mut().unwrap().opacity = None;
        x.shell.as_mut().unwrap().set_opacity(at(95));
        x.step_opacity(true, 0);
        assert_eq!(sign(&x), "Opacity 100 %");
    }

    /// No window in tests: the places where the window's own loop takes this in, each kept as it
    /// is written.
    #[test]
    fn the_window_s_loop_sets_the_ground_before_each_frame_and_ends_the_sign() {
        let flat = |s: &str| s.split_whitespace().collect::<String>();
        let window = flat(include_str!("../window.rs"));
        for part in [
            // before the window is seen, and before every frame, also with a new renderer
            "self.size_root();self.set_ground();letSome(shell)=&self.shellelse{return};",
            "lettube=self.tube_level(now);self.set_ground();",
            // the kept value, read when the shell is made
            "self.restore_opacity();self.restore_profiles();",
            "self.keep_row();self.keep_opacity();",
            "TabKey::Opacity{more}=>{self.step_opacity(more,now);self.after(event_loop,Effect::Redraw);}",
            "redraw|=self.surfaces.end_sign(now);",
            ".chain(self.surfaces.sign_deadline())",
        ] {
            assert!(window.contains(part), "{part}");
        }
        // and the frame is given the sign whatever the tab or the window has to say
        let chrome = flat(include_str!("../tab/widget_input.rs"));
        assert!(chrome.contains(",sign:self.sign.as_ref().map(|(sign,_)|sign.as_str()),flash:"));
    }
}
