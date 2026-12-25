//! Where the window opens: the place it was last left, while that is still on a connected
//! monitor's work area; otherwise 2/3 of the work area of the monitor it opens on (the taskbar
//! excluded), centred. All values are physical pixels; a monitor's DPI enters through its
//! scale factor (the smallest window Xiu opens is a logical size, so it grows with the DPI).

/// A rectangle in physical pixels (virtual-desktop coordinates; x and y may be negative).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Rect { x, y, w, h }
    }

    pub fn area(&self) -> u64 {
        u64::from(self.w) * u64::from(self.h)
    }

    /// The area two rectangles share (0 when they do not overlap).
    pub fn overlap(&self, other: &Rect) -> u64 {
        let left = i64::from(self.x).max(i64::from(other.x));
        let top = i64::from(self.y).max(i64::from(other.y));
        let right =
            (i64::from(self.x) + i64::from(self.w)).min(i64::from(other.x) + i64::from(other.w));
        let bottom =
            (i64::from(self.y) + i64::from(self.h)).min(i64::from(other.y) + i64::from(other.h));
        if right <= left || bottom <= top {
            0
        } else {
            ((right - left) * (bottom - top)) as u64
        }
    }
}

/// A connected monitor's work area (its rectangle less the taskbar and docked bars) and its
/// scale factor (1.0 at 96 DPI, 1.5 at 144 DPI, 2.0 at 192 DPI).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkArea {
    pub rect: Rect,
    pub scale: f64,
}

/// How much the OS's frame (borders, title bar) adds to the drawing surface, in physical pixels:
/// the outer size less the inner size. It grows with the monitor's DPI, so it is measured for the
/// monitor the window is placed on (on Windows, AdjustWindowRectExForDpi at that monitor's DPI).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
}

/// A frame measured at one scale, as it would be at another (where the OS cannot measure it).
pub fn scale_frame(frame: Frame, from: f64, to: f64) -> Frame {
    let (from, to) = (scale_of(dpi_of(from)), scale_of(dpi_of(to)));
    let at = |len: u32| (f64::from(len) * to / from).round() as u32;
    Frame {
        w: at(frame.w),
        h: at(frame.h),
    }
}

/// The window's place: its outer top-left corner, its inner (drawing surface) size, whether it
/// was maximised, and the DPI of the monitor it was on (96 at 100 %), which its physical size
/// was measured at. When maximised, x/y/w/h are the place it returns to when restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub maximised: bool,
    pub dpi: u32,
}

/// The DPI of a monitor at 100 % (a scale factor of 1.0).
pub const BASE_DPI: u32 = 96;

/// A scale factor as a DPI (1.5 is 144); a scale that is not a positive number is 100 %.
pub fn dpi_of(scale: f64) -> u32 {
    if scale.is_finite() && scale > 0.0 {
        (scale * f64::from(BASE_DPI)).round().max(1.0) as u32
    } else {
        BASE_DPI
    }
}

/// A DPI as a scale factor (144 is 1.5).
pub fn scale_of(dpi: u32) -> f64 {
    f64::from(dpi.max(1)) / f64::from(BASE_DPI)
}

impl WindowPlace {
    /// The outer rectangle the window covers with this frame.
    pub fn outer(&self, frame: Frame) -> Rect {
        Rect::new(
            self.x,
            self.y,
            self.w.saturating_add(frame.w),
            self.h.saturating_add(frame.h),
        )
    }
}

/// The smallest drawing surface Xiu opens with, in logical pixels (scaled by the monitor's DPI).
pub const MIN_LOGICAL: (f64, f64) = (640.0, 400.0);

/// The share of the work area the window takes the first time.
pub const FIRST_SHARE: (u32, u32) = (2, 3);

/// The place the first time: the outer window 2/3 of the work area each way, centred in it.
/// The surface is never smaller than [`MIN_LOGICAL`] at the monitor's scale, nor larger than the
/// work area allows. `frame` is the frame at this monitor's DPI.
pub fn first_place(work: WorkArea, frame: Frame) -> WindowPlace {
    let (num, den) = FIRST_SHARE;
    let share = |len: u32| (u64::from(len) * u64::from(num) / u64::from(den)) as u32;
    let scale = if work.scale.is_finite() && work.scale > 0.0 {
        work.scale
    } else {
        1.0
    };
    let floor_w = (MIN_LOGICAL.0 * scale).round() as u32;
    let floor_h = (MIN_LOGICAL.1 * scale).round() as u32;
    let room_w = work.rect.w.saturating_sub(frame.w).max(1);
    let room_h = work.rect.h.saturating_sub(frame.h).max(1);
    let w = share(work.rect.w)
        .saturating_sub(frame.w)
        .max(floor_w)
        .min(room_w);
    let h = share(work.rect.h)
        .saturating_sub(frame.h)
        .max(floor_h)
        .min(room_h);
    let outer_w = i64::from(w + frame.w);
    let outer_h = i64::from(h + frame.h);
    let x = i64::from(work.rect.x) + (i64::from(work.rect.w) - outer_w) / 2;
    let y = i64::from(work.rect.y) + (i64::from(work.rect.h) - outer_h) / 2;
    WindowPlace {
        x: x as i32,
        y: y as i32,
        w,
        h,
        maximised: false,
        dpi: dpi_of(work.scale),
    }
}

/// The work area holding most of `outer` (`None` when it is on none).
pub fn holding_most(outer: &Rect, works: &[WorkArea]) -> Option<WorkArea> {
    works
        .iter()
        .map(|w| (outer.overlap(&w.rect), *w))
        .filter(|(on, _)| *on > 0)
        .max_by_key(|(on, _)| *on)
        .map(|(_, w)| w)
}

/// A kept place on the monitor it is on now: when that monitor's DPI is no longer the one the
/// place was measured at (its scale was changed since), the size is scaled by the change, so the
/// window keeps its size as seen; the corner stays where it was.
pub fn rescaled(
    place: WindowPlace,
    works: &[WorkArea],
    frame_for: impl Fn(f64) -> Frame,
) -> WindowPlace {
    let outer = place.outer(frame_for(scale_of(place.dpi)));
    let Some(now) = holding_most(&outer, works).map(|w| dpi_of(w.scale)) else {
        return place;
    };
    if now == place.dpi || place.dpi == 0 {
        return place;
    }
    let at = |len: u32| (u64::from(len) * u64::from(now) / u64::from(place.dpi)) as u32;
    log::info!(
        "the kept place was measured at {} DPI; its monitor is at {now} now: rescaled",
        place.dpi
    );
    WindowPlace {
        w: at(place.w),
        h: at(place.h),
        dpi: now,
        ..place
    }
}

/// Whether a kept place can be used again: it has a size, and at least half of the window lies
/// on the work areas of monitors connected now (a monitor unplugged or moved since leaves it
/// mostly off screen, and it opens afresh instead).
pub fn restorable(place: &WindowPlace, works: &[WorkArea], frame: Frame) -> bool {
    if place.w == 0 || place.h == 0 {
        return false;
    }
    let outer = place.outer(frame);
    let on_screen: u64 = works.iter().map(|w| outer.overlap(&w.rect)).sum();
    on_screen * 2 >= outer.area()
}

/// The place Xiu opens at: the kept one, [`rescaled`] to its monitor's DPI now, if
/// [`restorable`]; else [`first_place`] on `opening_on` (the monitor the new window appeared on).
/// `frame_for` gives the OS's frame at a scale factor, so each monitor's place is measured with
/// its own frame. `None` when there is no monitor to measure.
pub fn opening_place(
    kept: Option<WindowPlace>,
    works: &[WorkArea],
    opening_on: Option<WorkArea>,
    frame_for: impl Fn(f64) -> Frame,
) -> Option<WindowPlace> {
    if let Some(kept) = kept {
        let place = rescaled(kept, works, &frame_for);
        if restorable(&place, works, frame_for(scale_of(place.dpi))) {
            return Some(place);
        }
        log::info!("the kept window place {kept:?} is no longer on a monitor: opening afresh");
    }
    opening_on
        .or_else(|| works.first().copied())
        .map(|work| first_place(work, frame_for(work.scale)))
}

/// What to remember as the window's normal place after it moved or resized: nothing while it is
/// minimised or maximised (Windows reports a minimised window at -32000, -32000 with no size, and
/// a maximised one covering the work area; neither is where it should come back to).
pub fn normal_place(
    position: (i32, i32),
    size: (u32, u32),
    minimised: bool,
    maximised: bool,
    scale: f64,
) -> Option<WindowPlace> {
    if minimised || maximised || size.0 == 0 || size.1 == 0 {
        return None;
    }
    Some(WindowPlace {
        x: position.0,
        y: position.1,
        w: size.0,
        h: size.1,
        maximised: false,
        dpi: dpi_of(scale),
    })
}

/// The window as the OS reports it after a move or a resize.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Observed {
    pub position: (i32, i32),
    pub size: (u32, u32),
    pub minimised: bool,
    pub maximised: bool,
    pub scale: f64,
}

/// What the window's place to keep is, followed as it moves, resizes, maximises and minimises:
/// its last normal place, and whether it was maximised when last not minimised. A window
/// minimised from maximised comes back maximised, so it is kept so, although the OS no longer
/// reports it maximised while it is minimised.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaceTracker {
    normal: Option<WindowPlace>,
    maximised: bool,
}

impl PlaceTracker {
    /// Following from the place the window opened at.
    pub fn new(opened_at: Option<WindowPlace>) -> Self {
        PlaceTracker {
            normal: opened_at.map(|p| WindowPlace {
                maximised: false,
                ..p
            }),
            maximised: opened_at.is_some_and(|p| p.maximised),
        }
    }

    /// The window as it is now. A window with no size is minimised.
    pub fn observe(&mut self, now: Observed) {
        let minimised = now.minimised || now.size.0 == 0 || now.size.1 == 0;
        if !minimised {
            self.maximised = now.maximised;
        }
        if let Some(p) = normal_place(now.position, now.size, minimised, now.maximised, now.scale) {
            self.normal = Some(p);
        }
    }

    /// The place to keep: the normal place, maximised as it was last seen while not minimised.
    pub fn to_keep(&self) -> Option<WindowPlace> {
        self.normal.map(|n| WindowPlace {
            maximised: self.maximised,
            ..n
        })
    }
}

/// Whether to draw now: never while the window is minimised or has no size (there is nothing to
/// draw on; it is drawn again when it is restored).
pub fn should_draw(size: (u32, u32), minimised: bool) -> bool {
    !minimised && size.0 > 0 && size.1 > 0
}

/// How the window comes on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RevealPlan {
    /// Maximised while still off the screen, so its first frame is drawn at the maximised size
    /// and it never jumps from its normal size.
    pub maximise_before_first_frame: bool,
    /// Shown to the OS while cloaked, before the first frame: on Windows a hidden window cannot
    /// be maximised without being shown, and a cloaked one is shown to the OS but not drawn on
    /// the screen until it is uncloaked.
    pub show_cloaked_before_first_frame: bool,
    /// X11 needs a managed (mapped) window before an EWMH maximise request.
    pub maximise_after_map: bool,
}

impl RevealPlan {
    /// The plan for a window opening `maximised` or not, on an OS that `can_cloak` (Windows) or not.
    pub fn new(maximised: bool, can_cloak: bool) -> Self {
        RevealPlan {
            maximise_before_first_frame: maximised,
            show_cloaked_before_first_frame: maximised && can_cloak,
            maximise_after_map: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Frame = Frame { w: 16, h: 39 };

    fn work(x: i32, y: i32, w: u32, h: u32, scale: f64) -> WorkArea {
        WorkArea {
            rect: Rect::new(x, y, w, h),
            scale,
        }
    }

    #[test]
    fn the_first_window_is_two_thirds_of_the_work_area_centred() {
        // 2560x1440 with a 48 px taskbar at the bottom: the work area is 2560x1392
        let w = work(0, 0, 2560, 1392, 1.0);
        let p = first_place(w, FRAME);
        let outer = p.outer(FRAME);
        assert_eq!((outer.w, outer.h), (2560 * 2 / 3, 1392 * 2 / 3));
        assert_eq!((p.w, p.h), (1706 - 16, 928 - 39));
        // centred: the same space left and right, above and below (to the pixel)
        let (left, right) = (outer.x - w.rect.x, (w.rect.w - outer.w) as i32 - outer.x);
        let (top, bottom) = (outer.y - w.rect.y, (w.rect.h - outer.h) as i32 - outer.y);
        assert!((left - right).abs() <= 1, "{left} {right}");
        assert!((top - bottom).abs() <= 1, "{top} {bottom}");
        assert!(!p.maximised);
    }

    #[test]
    fn the_first_window_is_smaller_than_the_screen() {
        let w = work(0, 0, 1920, 1032, 1.0);
        let outer = first_place(w, FRAME).outer(FRAME);
        assert!(outer.w < 1920 && outer.h < 1032);
    }

    #[test]
    fn the_first_window_is_centred_on_a_monitor_left_of_the_main_one() {
        // a second monitor at negative x, with its taskbar on the left (work area starts at -1872)
        let w = work(-1872, 0, 1872, 1080, 1.0);
        let p = first_place(w, FRAME);
        let outer = p.outer(FRAME);
        assert_eq!(outer.w, 1248);
        assert_eq!(outer.x, -1872 + (1872 - 1248) / 2);
        assert!(outer.x + outer.w as i32 <= 0, "stays on the left monitor");
    }

    #[test]
    fn the_smallest_first_window_grows_with_the_monitors_dpi() {
        // the same physical work area at 100 % and at 200 %: at 200 % 2/3 would be under
        // 640x400 logical (1280x800 physical), so the floor takes over
        let at_100 = first_place(work(0, 0, 1500, 960, 1.0), FRAME);
        assert_eq!((at_100.w, at_100.h), (1000 - 16, 640 - 39));
        let at_200 = first_place(work(0, 0, 1500, 960, 2.0), FRAME);
        assert_eq!((at_200.w, at_200.h), (1280, 800));
        // and centred still
        let outer = at_200.outer(FRAME);
        assert_eq!(outer.x, (1500 - outer.w as i32) / 2);
    }

    #[test]
    fn the_first_window_never_outgrows_a_small_work_area() {
        let p = first_place(work(0, 0, 800, 500, 2.0), FRAME);
        let outer = p.outer(FRAME);
        assert!(outer.w <= 800 && outer.h <= 500, "{outer:?}");
        assert!(outer.x >= 0 && outer.y >= 0);
    }

    #[test]
    fn a_place_on_a_connected_monitor_is_restored() {
        let works = [work(0, 0, 1920, 1032, 1.0)];
        let kept = WindowPlace {
            x: 100,
            y: 80,
            w: 1000,
            h: 700,
            maximised: true,
            dpi: 96,
        };
        assert!(restorable(&kept, &works, FRAME));
        assert_eq!(
            opening_place(Some(kept), &works, Some(works[0]), |_| FRAME),
            Some(kept)
        );
    }

    #[test]
    fn a_place_on_a_monitor_no_longer_connected_opens_afresh() {
        // left on a second monitor to the right, which is now unplugged
        let works = [work(0, 0, 1920, 1032, 1.0)];
        let kept = WindowPlace {
            x: 2200,
            y: 100,
            w: 1200,
            h: 800,
            maximised: false,
            dpi: 96,
        };
        assert!(!restorable(&kept, &works, FRAME));
        assert_eq!(
            opening_place(Some(kept), &works, Some(works[0]), |_| FRAME),
            Some(first_place(works[0], FRAME))
        );
    }

    #[test]
    fn a_place_mostly_off_the_work_areas_opens_afresh_and_half_on_is_kept() {
        let works = [work(0, 0, 1920, 1032, 1.0)];
        // three quarters of it off the right edge
        let mostly_off = WindowPlace {
            x: 1920 - 250,
            y: 0,
            w: 1000 - FRAME.w,
            h: 500 - FRAME.h,
            maximised: false,
            dpi: 96,
        };
        assert!(!restorable(&mostly_off, &works, FRAME));
        // exactly half on
        let half_on = WindowPlace {
            x: 1920 - 500,
            ..mostly_off
        };
        assert!(restorable(&half_on, &works, FRAME));
    }

    #[test]
    fn a_place_across_two_monitors_counts_both() {
        // side by side; the window (outer 1200x1000) is 40 % on the left monitor, 60 % on the right,
        // and its lower 40 % below both: 24 % + 36 % on screen, neither monitor holding half alone
        let works = [work(0, 0, 1920, 1032, 1.0), work(1920, 0, 1920, 1032, 1.5)];
        let across = WindowPlace {
            x: 1440,
            y: 432,
            w: 1200 - FRAME.w,
            h: 1000 - FRAME.h,
            maximised: false,
            dpi: 96,
        };
        let outer = across.outer(FRAME);
        assert!(outer.overlap(&works[0].rect) * 2 < outer.area());
        assert!(outer.overlap(&works[1].rect) * 2 < outer.area());
        assert!(restorable(&across, &works, FRAME));
        assert!(!restorable(&across, &works[..0], FRAME), "no monitors");
    }

    #[test]
    fn a_place_without_a_size_is_not_restored() {
        let works = [work(0, 0, 1920, 1032, 1.0)];
        let empty = WindowPlace {
            x: 10,
            y: 10,
            w: 0,
            h: 600,
            maximised: false,
            dpi: 96,
        };
        assert!(!restorable(&empty, &works, FRAME));
    }

    #[test]
    fn without_a_kept_place_it_opens_on_the_monitor_it_appeared_on() {
        let works = [work(0, 0, 1920, 1032, 1.0), work(1920, 0, 2560, 1392, 1.5)];
        assert_eq!(
            opening_place(None, &works, Some(works[1]), |_| FRAME),
            Some(first_place(works[1], FRAME))
        );
        assert_eq!(
            opening_place(None, &works, None, |_| FRAME),
            Some(first_place(works[0], FRAME))
        );
        assert_eq!(opening_place(None, &[], None, |_| FRAME), None);
    }

    #[test]
    fn a_minimised_or_maximised_window_is_not_its_normal_place() {
        assert_eq!(
            normal_place((-32000, -32000), (0, 0), true, false, 1.0),
            None
        );
        assert_eq!(normal_place((0, 0), (1920, 1009), false, true, 1.0), None);
        assert_eq!(normal_place((5, 5), (0, 10), false, false, 1.0), None);
        assert_eq!(
            normal_place((-5, 7), (800, 600), false, false, 1.5),
            Some(WindowPlace {
                x: -5,
                y: 7,
                w: 800,
                h: 600,
                maximised: false,
                dpi: 144,
            })
        );
    }

    /// The frame as Windows gives it at a scale: borders and title bar grow with the DPI.
    fn frame_at(scale: f64) -> Frame {
        scale_frame(FRAME, 1.0, scale)
    }

    #[test]
    fn the_frame_is_measured_at_the_scale_of_the_monitor_the_window_opens_on() {
        // opening on a 200 % monitor: its frame is twice the 100 % one
        let works = [work(0, 0, 1920, 1032, 1.0), work(1920, 0, 3840, 2080, 2.0)];
        let p = opening_place(None, &works, Some(works[1]), frame_at).unwrap();
        assert_eq!(frame_at(2.0), Frame { w: 32, h: 78 });
        assert_eq!(p, first_place(works[1], frame_at(2.0)));
        let outer = p.outer(frame_at(2.0));
        assert_eq!((outer.w, outer.h), (3840 * 2 / 3, 2080 * 2 / 3));
        assert_eq!(p.dpi, 192);
    }

    #[test]
    fn a_kept_place_is_rescaled_when_its_monitors_scale_changed() {
        // kept at 100 %; the monitor is at 150 % now: the same size as seen, the corner kept
        let works = [work(0, 0, 2560, 1392, 1.5)];
        let kept = WindowPlace {
            x: 100,
            y: 50,
            w: 1000,
            h: 600,
            maximised: true,
            dpi: 96,
        };
        let p = opening_place(Some(kept), &works, Some(works[0]), frame_at).unwrap();
        assert_eq!(
            p,
            WindowPlace {
                w: 1500,
                h: 900,
                dpi: 144,
                ..kept
            }
        );
        // on a monitor whose scale did not change it is as kept
        let same = WindowPlace { dpi: 144, ..kept };
        assert_eq!(
            opening_place(Some(same), &works, None, frame_at),
            Some(same)
        );
    }

    #[test]
    fn a_window_minimised_from_maximised_is_kept_maximised() {
        let normal = WindowPlace {
            x: 10,
            y: 20,
            w: 800,
            h: 600,
            maximised: false,
            dpi: 96,
        };
        let mut t = PlaceTracker::new(Some(normal));
        let seen = |position, size, minimised, maximised| Observed {
            position,
            size,
            minimised,
            maximised,
            scale: 1.0,
        };
        // maximised, then minimised (Windows: -32000,-32000, 0x0, no longer maximised), then closed
        t.observe(seen((-8, -8), (1920, 1009), false, true));
        t.observe(seen((-32000, -32000), (0, 0), true, false));
        t.observe(seen((-32000, -32000), (0, 0), false, false));
        assert_eq!(
            t.to_keep(),
            Some(WindowPlace {
                maximised: true,
                ..normal
            })
        );
        // restored to normal and moved: kept normal, where it was moved to
        t.observe(seen((30, 40), (800, 600), false, false));
        assert_eq!(
            t.to_keep(),
            Some(WindowPlace {
                x: 30,
                y: 40,
                ..normal
            })
        );
        // a window opened maximised from a kept place is kept maximised until seen otherwise
        let opened = PlaceTracker::new(Some(WindowPlace {
            maximised: true,
            ..normal
        }));
        assert_eq!(opened.to_keep().map(|p| p.maximised), Some(true));
    }

    #[test]
    fn nothing_is_drawn_while_minimised_or_without_a_size() {
        assert!(!should_draw((0, 0), false));
        assert!(!should_draw((800, 0), false));
        assert!(!should_draw((800, 600), true));
        assert!(should_draw((800, 600), false));
    }

    #[test]
    fn a_maximised_window_is_maximised_before_its_first_frame() {
        let on_windows = RevealPlan::new(true, true);
        assert!(on_windows.maximise_before_first_frame);
        assert!(on_windows.show_cloaked_before_first_frame);
        let elsewhere = RevealPlan::new(true, false);
        assert!(elsewhere.maximise_before_first_frame);
        assert!(!elsewhere.show_cloaked_before_first_frame);
        let normal = RevealPlan::new(false, true);
        assert!(!normal.maximise_before_first_frame && !normal.show_cloaked_before_first_frame);
    }

    #[test]
    fn scales_are_dpis() {
        assert_eq!((dpi_of(1.0), dpi_of(1.25), dpi_of(1.5)), (96, 120, 144));
        assert_eq!((dpi_of(0.0), dpi_of(f64::NAN)), (96, 96));
        assert_eq!(scale_of(144), 1.5);
    }
}
