use super::Xiu;

pub(super) struct FrameVisuals {
    pub animation: Option<f64>,
    pub flash_at: Option<u64>,
    pub high_contrast: bool,
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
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
}
