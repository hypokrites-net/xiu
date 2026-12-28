//! The frames a second at the right end of the title strip, beside what the window shows and never over it.
use super::{TestConsole, headless_device, pixel, term};
use crate::{Place, TabBars, TabLabel, Widgets};
use xiu_core::controls::RowAt;
use xiu_core::menu::Rect;

const FIGURE: &str = " 60 fps  4.1 ms";

/// The smallest rectangle around all that differs between the two pictures.
fn changed(before: &[u8], after: &[u8], (width, height): (u32, u32)) -> Option<Rect> {
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for y in 0..height {
        for x in 0..width {
            if pixel(before, width, x, y) != pixel(after, width, x, y) {
                let (l, t, r, b) = found.unwrap_or((x, y, x, y));
                found = Some((l.min(x), t.min(y), r.max(x), b.max(y)));
            }
        }
    }
    found.map(|(l, t, r, b)| Rect {
        x: l,
        y: t,
        width: r - l + 1,
        height: b - t + 1,
    })
}

/// Over a page the figure would hide what one came to read. It is in the title strip, and the same whatever is below.
#[test]
fn the_figure_stands_in_the_title_strip_and_covers_nothing_of_the_page() {
    let Some(gpu) = headless_device() else { return };
    let tabs = [TabLabel {
        id: 1,
        title: "a shell",
        url: "shell://",
        state: "running",
        place: Place::Here,
    }];
    for scale in [1., 2.] {
        for at in [RowAt::Bottom, RowAt::Top] {
            let mut figures = Vec::new();
            for ground in ["255;255;255", "0;0;0"] {
                let mut scene = TestConsole::new(&gpu, &term(60, 9), scale, 5 * 1024 * 1024);
                scene.painter.set_tab_bars(true);
                scene.painter.set_row_at(at);
                let mut grid = term(60, 8);
                grid.advance(format!("\x1b[?25l\x1b[48;2;{ground}m\x1b[2J").as_bytes());
                let mut shown = |frames| {
                    let widgets = Widgets {
                        tabs: Some(TabBars {
                            tabs: &tabs,
                            active: 1,
                            ..Default::default()
                        }),
                        frames,
                        ..Default::default()
                    };
                    scene.full_frame(&gpu, &grid, widgets);
                    scene.pixels(&gpu, false)
                };
                let without = shown(None);
                let with = shown(Some(FIGURE));
                let more = shown(Some("144 fps 12.3 ms"));
                let size = scene.size;
                let cell = scene.painter.cell();
                let place = changed(&without, &with, size).expect("a figure");
                // Another number takes the same cells: nothing jumps while it runs.
                let left = size.0 - (FIGURE.len() as u32 + 1) * cell.width;
                for place in [place, changed(&without, &more, size).expect("a figure")] {
                    assert!(place.x >= left, "{place:?} starts before {left}");
                    assert!(place.x + place.width <= size.0 - cell.width, "{place:?}");
                }
                let row_of_tabs = if at == RowAt::Top { cell.height } else { 0 };
                let strip = scene.painter.margins().top - row_of_tabs;
                assert!(
                    place.y + place.height <= strip,
                    "{place:?} is below the strip"
                );
                let row = |pixels: &[u8]| -> Vec<_> {
                    (place.x..place.x + place.width)
                        .map(|x| pixel(pixels, size.0, x, place.y + place.height / 2))
                        .collect()
                };
                // Light on black, at every point the same: that is what makes it readable.
                assert_eq!(pixel(&with, size.0, place.x - 1, place.y), [0, 0, 0, 255]);
                assert!(row(&with).iter().any(|dot| dot[0] > 100), "no text");
                figures.push(row(&with));
            }
            assert_eq!(figures[0], figures[1], "what is behind shines through");
        }
    }
}

/// No surface in tests: where the renderer stops and ends the time of a frame, kept as it is written. With the wait for
/// the screen in it, or with the hand-over, every frame would seem to take as long as the screen shows one.
#[test]
fn the_time_of_a_frame_leaves_out_the_screen_and_ends_before_the_hand_over() {
    let source: String = include_str!("../../lib.rs").split_whitespace().collect();
    for part in [
        "self.renderer.waits(true);letacquired=self.next_texture();self.renderer.waits(false);acquired",
        "(now,making.spent(now))});self.errors.step();present_frame(||{self.queue.present(frame);",
    ] {
        assert!(source.contains(part), "{part}");
    }
}

/// Half a figure would be a wrong one, so a window without room for all of it has none, and draws the rest as ever.
#[test]
fn a_narrow_window_has_no_figure_at_all() {
    let Some(gpu) = headless_device() else { return };
    for (cols, rows, there) in [(60, 6, true), (60, 1, true), (15, 6, false), (3, 6, false)] {
        for scale in [1., 2.] {
            let grid = term(cols, rows);
            let mut scene = TestConsole::new(&gpu, &grid, scale, 5 * 1024 * 1024);
            scene.painter.set_tab_bars(true);
            let mut shown = |frames| {
                let widgets = Widgets {
                    tabs: Some(TabBars::default()),
                    frames,
                    ..Default::default()
                };
                scene.full_frame(&gpu, &grid, widgets);
                scene.pixels(&gpu, false)
            };
            let (without, with) = (shown(None), shown(Some(FIGURE)));
            let place = changed(&without, &with, scene.size);
            assert_eq!(
                place.is_some(),
                there,
                "{cols}x{rows} at {scale}: {place:?}"
            );
        }
    }
}

/// The chrome is left out of a frame that has none. The figure is reason enough to draw it.
#[test]
fn the_figure_is_drawn_when_the_window_has_nothing_else_to_say() {
    let Some(gpu) = headless_device() else { return };
    let grid = term(40, 6);
    let mut scene = TestConsole::new(&gpu, &grid, 1., 5 * 512 * 512);
    let mut shown = |frames| {
        let widgets = Widgets {
            frames,
            ..Default::default()
        };
        scene.full_frame(&gpu, &grid, widgets);
        scene.pixels(&gpu, false)
    };
    assert_ne!(shown(None), shown(Some(FIGURE)));
}

/// The search field takes the whole strip. Both in one place could not be read.
#[test]
fn the_search_field_covers_the_figure() {
    let Some(gpu) = headless_device() else { return };
    let grid = term(60, 6);
    let mut scene = TestConsole::new(&gpu, &grid, 1., 5 * 512 * 512);
    let mut shown = |frames| {
        let widgets = Widgets {
            find: Some("Find: a word"),
            frames,
            ..Default::default()
        };
        scene.full_frame(&gpu, &grid, widgets);
        scene.pixels(&gpu, false)
    };
    assert!(shown(None) == shown(Some(FIGURE)));
}

/// Which Xiu it is stands last in the strip, in the corner, and the figure before it. Where both have no room it is the
/// version that goes: `xiu version` says it too.
#[test]
fn the_version_is_the_last_text_at_the_right_and_gives_way_to_the_figure() {
    let Some(gpu) = headless_device() else { return };
    let version = "1.0.15.12a";
    for scale in [1., 2.] {
        for (cols, both) in [(60, true), (30, false)] {
            let grid = term(cols, 6);
            let mut scene = TestConsole::new(&gpu, &grid, scale, 5 * 1024 * 1024);
            let mut shown = |frames, version| {
                let widgets = Widgets {
                    frames,
                    version,
                    ..Default::default()
                };
                scene.full_frame(&gpu, &grid, widgets);
                scene.pixels(&gpu, false)
            };
            let none = shown(None, None);
            let alone = shown(None, Some(version));
            let figure = shown(Some(FIGURE), None);
            let all = shown(Some(FIGURE), Some(version));
            let (size, cell) = (scene.size, scene.painter.cell());
            let place = changed(&none, &alone, size).expect("a version");
            let end = size.0 - cell.width;
            assert!(place.x + place.width <= end && place.x + place.width + cell.width > end);
            assert!(place.y + place.height <= scene.painter.margins().top);
            if !both {
                assert!(all == figure, "{cols} cells at {scale}");
                continue;
            }
            // The version is where it was, and the figure ends before it.
            let before = changed(&alone, &all, size).expect("a figure");
            assert!(
                before.x + before.width + cell.width <= place.x,
                "{before:?} {place:?}"
            );
            assert!(before.width + cell.width > FIGURE.trim().len() as u32 * cell.width);
        }
    }
}
