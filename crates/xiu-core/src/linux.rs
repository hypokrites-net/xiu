//! Native Linux window policy, independent of the display connection.
pub mod settings;

use crate::{
    Frame, Rect, RevealPlan, WindowPlace, WorkArea,
    geometry::{dpi_of, first_place, opening_place, scale_of},
};

pub const APP_ID: &str = "liminal-xiu";
pub const WINDOW_ENV: &str = "LIMINAL_XIU_WINDOW";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Wayland,
    X11,
}

pub fn requested(value: Option<&str>) -> Option<Backend> {
    match value?.trim().to_ascii_lowercase().as_str() {
        "wayland" => Some(Backend::Wayland),
        "x11" => Some(Backend::X11),
        _ => None,
    }
}

/// Mirror winit's Wayland-first selection. Build the fallback directly so
/// probing Wayland doesn't consume a one-use WAYLAND_SOCKET.
pub fn build_display<T>(
    requested: Option<Backend>,
    wayland: bool,
    x11: bool,
    mut load: impl FnMut(&std::ffi::CStr) -> bool,
    build: impl FnOnce(Option<Backend>) -> Result<T, String>,
    warn: impl FnOnce(&str),
) -> Result<T, String> {
    let selected = requested.or_else(|| {
        if wayland {
            Some(Backend::Wayland)
        } else {
            x11.then_some(Backend::X11)
        }
    });
    if selected == Some(Backend::X11)
        && !load(c"libxkbcommon-x11.so.0")
        && !load(c"libxkbcommon-x11.so")
    {
        let display = build(Some(Backend::Wayland))
            .map_err(|e| format!("libxkbcommon-x11.so unavailable for X11, Wayland failed: {e}"))?;
        warn("libxkbcommon-x11.so unavailable for X11, using Wayland");
        return Ok(display);
    }
    build(selected)
}

impl Backend {
    pub fn position(self, place: WindowPlace) -> Option<(i32, i32)> {
        (self == Self::X11).then_some((place.x, place.y))
    }

    // Wayland maps at the first buffer commit. Only X11 needs an explicit map.
    pub fn map_after_present(self) -> bool {
        self == Self::X11
    }

    pub fn reveal_plan(self, maximised: bool) -> RevealPlan {
        RevealPlan {
            maximise_before_first_frame: maximised && self == Self::Wayland,
            show_cloaked_before_first_frame: false,
            maximise_after_map: maximised && self == Self::X11,
        }
    }

    pub fn opening(
        self,
        kept: Option<WindowPlace>,
        works: &[WorkArea],
        current: Option<WorkArea>,
        scale: f64,
    ) -> Option<WindowPlace> {
        if self == Self::X11 {
            return opening_place(kept, works, current, |_| Frame::default());
        }
        // A surface without an output can start at scale 1. Give winit the
        // intended logical size at its current scale until it enters an output.
        let p = kept.or_else(|| {
            current
                .or_else(|| works.first().copied())
                .map(|work| first_place(work, Frame::default()))
        })?;
        let convert = |n: u32| (f64::from(n) * scale / scale_of(p.dpi)).round().max(1.) as u32;
        Some(WindowPlace {
            x: 0,
            y: 0,
            w: convert(p.w),
            h: convert(p.h),
            maximised: p.maximised,
            dpi: dpi_of(scale),
        })
    }
}

pub struct X11Areas {
    pub root: Rect,
    pub gtk: Vec<Rect>,
    pub desktop: Option<Rect>,
}

impl X11Areas {
    pub fn clip(&self, work: WorkArea) -> WorkArea {
        let m = work.rect;
        let right = |r: Rect| i64::from(r.x) + i64::from(r.w);
        let bottom = |r: Rect| i64::from(r.y) + i64::from(r.h);
        // GTK rectangles are per output and need not be in winit's order.
        if let Some(&rect) = self
            .gtk
            .iter()
            .find(|&&r| r.x >= m.x && r.y >= m.y && right(r) <= right(m) && bottom(r) <= bottom(m))
        {
            return WorkArea { rect, ..work };
        }
        let Some(d) = self.desktop else { return work };
        let x = if m.x == self.root.x {
            m.x.max(d.x)
        } else {
            m.x
        };
        let y = if m.y == self.root.y {
            m.y.max(d.y)
        } else {
            m.y
        };
        let mut end_x = right(m);
        let mut end_y = bottom(m);
        if end_x == right(self.root) {
            end_x = end_x.min(right(d));
        }
        if end_y == bottom(self.root) {
            end_y = end_y.min(bottom(d));
        }
        let w = end_x - i64::from(x);
        let h = end_y - i64::from(y);
        if w <= 0 || h <= 0 {
            return work;
        }
        WorkArea {
            rect: Rect::new(x, y, w as u32, h as u32),
            ..work
        }
    }
}

pub fn desktop_rect(values: &[u32]) -> Option<Rect> {
    let &[x, y, w, h] = values else { return None };
    (w > 0 && h > 0).then(|| Rect::new(x as i32, y as i32, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{FirstFrame, FirstStep, FrameOutcome, Retry};
    #[test]
    fn missing_xkb_tries_wayland_for_explicit_and_automatic_x11() {
        for request in [Some(Backend::X11), None] {
            let mut probes = Vec::new();
            let mut warnings = Vec::new();
            let result = build_display(
                request,
                request.is_some(),
                true,
                |name| {
                    probes.push(name.to_owned());
                    false
                },
                Ok,
                |msg| warnings.push(msg.to_owned()),
            );
            assert_eq!(
                probes,
                [
                    c"libxkbcommon-x11.so.0".to_owned(),
                    c"libxkbcommon-x11.so".to_owned()
                ]
            );
            assert_eq!(result, Ok(Some(Backend::Wayland)));
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains("libxkbcommon-x11"));
            let err = build_display(
                request,
                false,
                true,
                |_| false,
                |backend| {
                    assert_eq!(backend, Some(Backend::Wayland));
                    Err::<(), _>("offline".into())
                },
                |_| panic!(),
            )
            .unwrap_err();
            assert!(err.contains("libxkbcommon-x11") && err.contains("offline"));
        }
        assert_eq!(
            build_display(
                None,
                false,
                true,
                |name| name == c"libxkbcommon-x11.so",
                Ok,
                |_| panic!()
            ),
            Ok(Some(Backend::X11))
        );
        assert_eq!(
            build_display(None, true, true, |_| panic!(), Ok, |_| panic!()),
            Ok(Some(Backend::Wayland))
        );
    }

    #[test]
    fn mixed_height_bottom_panel_prefers_gtk_then_only_root_edges() {
        let left = WorkArea {
            rect: Rect::new(0, 0, 1920, 1080),
            scale: 1.,
        };
        let right = WorkArea {
            rect: Rect::new(1920, 0, 2560, 1440),
            scale: 1.,
        };
        let panel = Rect::new(0, 0, 1920, 1040);
        let mut areas = X11Areas {
            root: Rect::new(0, 0, 4480, 1440),
            gtk: vec![right.rect, panel],
            desktop: desktop_rect(&[0, 0, 4480, 1040]),
        };
        assert_eq!(areas.clip(left).rect, panel);
        assert_eq!(areas.clip(right), right);
        areas.gtk.clear();
        assert_eq!(areas.clip(left), left);
        assert_eq!(areas.clip(right).rect.h, 1040);
        areas.desktop = None;
        assert_eq!(areas.clip(right), right);
    }

    #[test]
    fn selection_and_desktop_identity() {
        assert_eq!(requested(None), None);
        assert_eq!(requested(Some("vulkan")), None);
        assert_eq!(requested(Some(" X11 ")), Some(Backend::X11));
        assert_eq!(requested(Some("wayland")), Some(Backend::Wayland));
        assert_eq!(APP_ID, "liminal-xiu");
        let file = include_str!("../../../packaging/linux/liminal-xiu.desktop");
        for key in ["Icon", "Exec", "StartupWMClass"] {
            assert!(file.lines().any(|line| line == format!("{key}={APP_ID}")));
        }
    }
    #[test]
    fn linux_clipboard_enables_wayland_data_control() {
        let manifest = include_str!("../../xiu-app/Cargo.toml");
        let (_, linux) = manifest
            .split_once(r#"[target.'cfg(target_os = "linux")'.dependencies]"#)
            .unwrap();
        let arboard = linux
            .lines()
            .take_while(|line| !line.starts_with('['))
            .find(|line| line.starts_with("arboard ="))
            .unwrap();
        assert!(arboard.contains("\"wayland-data-control\""));
        assert!(arboard.contains("default-features = false"));
    }

    #[test]
    fn first_size_excludes_the_panel_and_scales_before_wayland_enter() {
        let output = WorkArea {
            rect: Rect::new(1920, 0, 1920, 1440),
            scale: 2.,
        };
        let mut areas = X11Areas {
            root: Rect::new(0, 0, 3840, 1440),
            gtk: vec![],
            desktop: desktop_rect(&[0, 30, 3840, 1410]),
        };
        let work = areas.clip(output);
        areas.desktop = desktop_rect(&[0, 0, 10, 20]);
        assert_eq!(areas.clip(output), output);
        assert_eq!(desktop_rect(&[1, 2, 3]), None);
        let x = Backend::X11.opening(None, &[work], None, 1.).unwrap();
        assert_eq!(
            (Backend::X11.position(x), x.w, x.h, x.dpi),
            (Some((2240, 265)), 1280, 940, 192)
        );
        let w = Backend::Wayland.opening(None, &[output], None, 1.).unwrap();
        assert_eq!((Backend::Wayland.position(w), w.w, w.h), (None, 640, 480));
        let kept = WindowPlace {
            maximised: true,
            ..x
        };
        assert_eq!(
            Backend::X11.opening(Some(kept), &[work], None, 2.),
            Some(kept)
        );
        let w = Backend::Wayland
            .opening(Some(kept), &[], None, 1.5)
            .unwrap();
        assert_eq!((w.x, w.y, w.w, w.h, w.maximised), (0, 0, 960, 705, true));
    }
    #[test]
    fn only_x11_needs_mapping_after_the_first_success() {
        let mut first = FirstFrame::new();
        assert_eq!(
            first.after(FrameOutcome::Missed(Retry::Now)),
            FirstStep::TryAgain
        );
        assert_eq!(first.after(FrameOutcome::Presented), FirstStep::Reveal);
        assert!(Backend::X11.map_after_present());
        assert!(!Backend::Wayland.map_after_present());
        for maximised in [true, false] {
            let x = Backend::X11.reveal_plan(maximised);
            let w = Backend::Wayland.reveal_plan(maximised);
            assert!(!x.show_cloaked_before_first_frame && !w.show_cloaked_before_first_frame);
            assert!(!x.maximise_before_first_frame && !w.maximise_after_map);
            assert_eq!(x.maximise_after_map, maximised);
            assert_eq!(w.maximise_before_first_frame, maximised);
        }
    }
}
