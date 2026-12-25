use super::{TestConsole, compare::pending_reference, headless_device, pixel, term};
use crate::{Caret, TabBars, TabLabel, Widgets};
use xiu_core::controls::menu_target;

#[test]
fn tab_strip_and_address_share_presented_ids_and_leave_find_and_cells_clear() {
    let Some(gpu) = headless_device() else { return };
    let mut scene = TestConsole::new(&gpu, &term(84, 6), 1., 5 * 512 * 512);
    let size @ (width, height) = scene.size;
    let mut grid = term(84, 4);
    grid.advance(b"\x1b[?25l\x1b[48;2;14;60;63m \x1b[4;84H ");
    let tabs = [
        TabLabel {
            id: 17,
            title: "Long title clipped before it hides the state",
            url: "shell://",
            state: "running",
        },
        TabLabel {
            id: 45,
            title: "修",
            url: "shell://",
            state: "ended",
        },
        TabLabel {
            id: 88,
            title: "WSL",
            url: "wsl://",
            state: "failed start",
        },
    ];
    let mut bars = TabBars {
        tabs: &tabs,
        active: 17,
        message: None,
        focus: None,
    };
    scene.painter.set_tab_bars(true);
    assert_eq!(scene.painter.grid(size), (84, 4));
    scene.full_frame(
        &gpu,
        &grid,
        Widgets {
            tabs: Some(bars),
            ..Default::default()
        },
    );
    let pixels = scene.pixels(&gpu, false);
    let at = |x, y| pixel(&pixels, width, x, y);
    let panel = [28, 33, 42, 255];
    let focus = [30, 44, 66, 255];
    let ring = [120, 170, 230, 255];
    let ink = [240, 241, 244, 255];
    let dim = [164, 169, 177, 255];
    let mark = [255, 95, 87, 255];
    let running = [117, 222, 175, 255];
    let (camera, presented) = scene.painter.submitted.unwrap();
    assert_eq!((presented.margins.top, presented.margins.bottom), (49, 14));
    assert_eq!(camera.cell_at((10., 48.), presented), None);
    assert_eq!(camera.cell_at((10., 49.), presented), Some((0, 0)));
    assert_eq!(camera.cell_at((10., (height - 14) as f64), presented), None);
    assert_eq!(at(6, 49), [14, 60, 63, 255]);
    assert_eq!(at(width - 7, 104), [14, 60, 63, 255]);
    // The stand-in puts an opaque pixel at each glyph's centre and
    // encodes the bold number in the first bit of scanline two.
    let hits = &scene.painter.tab_hits;
    assert_eq!(hits.tab_hit(15., 42.), Some(0));
    assert_eq!(at(15, 42), mark);
    assert_eq!(at(29, 42), panel);
    assert_eq!(hits.tab_hit(30., 42.), Some(17));
    assert_eq!(at(30, 42), ring);
    assert_eq!(at(41, 37), ink);
    assert_eq!(at(45, 42), ink);
    assert_eq!(at(65, 42), ink);
    assert_eq!(at(215, 42), focus);
    assert_eq!(at(229, 42), running);
    assert_eq!(at(289, 42), running);
    assert_eq!(hits.tab_hit(304., 42.), Some(45));
    assert_eq!(at(304, 42), panel);
    assert_eq!(at(344, 42), ink);
    assert_eq!(at(523, 42), dim);
    assert_eq!(hits.tab_hit(578., 42.), Some(88));
    assert_eq!(at(727, 42), mark);
    assert_eq!(at(837, 42), mark);
    assert!(hits.address_hit(10., 118.));
    assert_eq!(at(15, 118), ink);
    assert_eq!(at(85, 118), ink);
    assert_eq!(at(95, 118), panel);
    assert_eq!(at(777, 118), running);
    pending_reference(&gpu, "tab-strip", size, &pixels);

    bars.active = 88;
    bars.message = Some("New tab  wsl://|");
    let mut widgets = Widgets {
        tabs: Some(bars),
        find: Some("Find  label|"),
        status: Some("https://example.invalid/preview"),
        ..Default::default()
    };
    scene.full_frame(&gpu, &grid, widgets);
    let pixels = scene.pixels(&gpu, false);
    let at = |x, y| pixel(&pixels, width, x, y);
    assert_eq!(scene.painter.recorded.row_uploads, 0);
    assert_eq!(at(30, 42), panel);
    assert_eq!(at(578, 42), ring);
    assert_eq!(at(menu_target(1.).2.ceil() as u32 + 15, 17), ink);
    assert_eq!(at(45, 118), panel); // prompt's space, not preview or address
    assert_eq!(at(165, 118), ink); // prompt caret
    assert_eq!(at(175, 118), panel);
    assert_eq!(at(727, 118), mark);
    pending_reference(&gpu, "tab-address", size, &pixels);

    bars.message = None;
    bars.active = 0;
    widgets.tabs = Some(bars);
    scene.full_frame(&gpu, &grid, widgets);
    let pixels = scene.pixels(&gpu, false);
    assert_eq!(pixel(&pixels, width, 0, 42), ring);
    assert_eq!(pixel(&pixels, width, 175, 118), ink);
    assert_eq!(pixel(&pixels, width, 727, 118), panel);
    scene.full_frame(&gpu, &grid, Widgets::default());
    assert_eq!(scene.painter.tab_hits.tab_hit(15., 42.), None);
    assert!(!scene.painter.tab_hits.address_hit(10., 118.));
    scene.painter.set_tab_bars(false);
    assert_eq!(scene.painter.grid(size), (84, 6));
}

/// What has the keys is told by a frame of its own, also on the tab in front and on its cross.
#[test]
fn each_place_that_has_the_keys_has_a_frame_of_its_own() {
    use xiu_core::controls::Stop;
    let Some(gpu) = headless_device() else { return };
    for scale in [1., 2.] {
        let mut scene = TestConsole::new(&gpu, &term(84, 6), scale, 5 * 512 * 512);
        scene.painter.set_tab_bars(true);
        let cell = scene.painter.cell();
        let grid = term(84, 4);
        let tabs = [17, 45].map(|id| TabLabel {
            id,
            title: "Shell",
            url: "shell://",
            state: "running",
        });
        let stops = [Stop::Tab(0), Stop::NewTab].into_iter().chain(
            [17, 45]
                .into_iter()
                .flat_map(|id| [Stop::Tab(id), Stop::CloseTab(id)]),
        );
        let mut frames = Vec::new();
        let width = scene.size.0;
        let mut draw = |focus| {
            let bars = TabBars {
                tabs: &tabs,
                active: 17,
                message: None,
                focus,
            };
            let widgets = Widgets {
                tabs: Some(bars),
                ..Default::default()
            };
            scene.full_frame(&gpu, &grid, widgets);
            (scene.pixels(&gpu, false), scene.painter.tab_hits.clone())
        };
        for stop in stops {
            let (pixels, hits) = draw(Some(stop));
            let place = match stop {
                Stop::Tab(id) => hits.button(id).unwrap(),
                Stop::CloseTab(id) => hits.cross(id, cell).unwrap(),
                _ => hits.address_rect(),
            };
            frames.push((place, pixels));
        }
        let (plain, _) = draw(None);
        // The tab in front has the left edge without the keys.
        let framed = |r: xiu_core::menu::Rect, pixels: &[u8]| {
            let (x, y) = (r.x + r.width / 2, r.y + r.height / 2);
            let (right, bottom) = (r.x + r.width - 1, r.y + r.height - 1);
            [(r.x, y), (right, y), (x, r.y), (x, bottom)]
                .iter()
                .all(|&(x, y)| pixel(pixels, width, x, y) == [120, 170, 230, 255])
        };
        for (i, (place, _)) in frames.iter().enumerate() {
            assert!(!framed(*place, &plain), "{scale} {i}");
            for (j, (_, pixels)) in frames.iter().enumerate() {
                assert_eq!(framed(*place, pixels), i == j, "{scale} {i} {j}");
            }
        }
    }
}

/// The caret's cell is where the field's bar is drawn: the stand-in glyphs are opaque at their
/// centre. In a window too narrow for the text it stays on the window.
#[test]
fn the_find_and_address_carets_are_the_cells_drawn_at_every_scale() {
    let Some(gpu) = headless_device() else { return };
    for scale in [1., 1.5, 2.] {
        let mut scene = TestConsole::new(&gpu, &term(84, 6), scale, 5 * 512 * 512);
        let high_contrast = scale == 2.;
        scene.painter.high_contrast = high_contrast;
        let (width, height) = scene.size;
        scene.painter.set_tab_bars(true);
        let cell = scene.painter.cell();
        let grid = term(84, 4);
        let tabs = [TabLabel {
            id: 17,
            title: "Shell",
            url: "shell://",
            state: "running",
        }];
        let ink = if high_contrast {
            [255; 4]
        } else {
            [240, 241, 244, 255]
        };
        let ring = if high_contrast {
            [255; 4]
        } else {
            [120, 170, 230, 255]
        };
        for text in ["Find |rest", "Find 修e\u{301}語|x", "Find a修|"] {
            let at = text.find('|').unwrap();
            for address in [false, true] {
                let widgets = Widgets {
                    tabs: Some(TabBars {
                        tabs: &tabs,
                        active: 17,
                        message: address.then_some(text),
                        focus: None,
                    }),
                    find: Some(if address { "Find" } else { text }),
                    caret: Some(if address {
                        Caret::Address(at)
                    } else {
                        Caret::Find(at)
                    }),
                    ..Default::default()
                };
                scene.full_frame(&gpu, &grid, widgets);
                let caret = scene.painter.caret.unwrap();
                assert_eq!((caret.width, caret.height), (cell.width, cell.height));
                let pixels = scene.pixels(&gpu, false);
                let outline_x = if address {
                    0
                } else {
                    menu_target(scale).2.ceil() as u32 + cell.width - 2
                };
                assert_eq!(pixel(&pixels, width, outline_x, caret.y + 2), ring);
                let at = |x: u32| pixel(&pixels, width, x, caret.y + cell.height / 2);
                assert_eq!(
                    at(caret.x + cell.width / 2),
                    ink,
                    "{scale} {text} {address}"
                );
                if address {
                    assert_eq!(caret.y, height - cell.height);
                } else {
                    let left = menu_target(scale).2.ceil() as u32 + cell.width;
                    let cols = xiu_core::text::str_width(&text[..text.find('|').unwrap()]);
                    assert_eq!(caret.x, left + cols as u32 * cell.width);
                }
            }
        }
        let long = format!("Find {}|", "修".repeat(200));
        for caret in [Caret::Find(long.len() - 1), Caret::Address(long.len() - 1)] {
            let widgets = Widgets {
                tabs: Some(TabBars {
                    tabs: &tabs,
                    active: 17,
                    message: Some(&long),
                    focus: None,
                }),
                find: Some(&long),
                caret: Some(caret),
                ..Default::default()
            };
            scene.full_frame(&gpu, &grid, widgets);
            let r = scene.painter.caret.unwrap();
            assert!(r.x > width / 2 && r.x + r.width <= width, "{scale} {r:?}");
        }
        scene.full_frame(&gpu, &grid, Widgets::default());
        assert_eq!(scene.painter.caret, None);
    }
}
