use super::{TestConsole, compare::pending_reference, headless_device, pixel, term};
use crate::{
    Caret, Ground, Ink, Place, RowBlock, RowItem, RowLook, Shown, TabBars, TabLabel, Widgets,
};
use xiu_core::controls::menu_target;

#[test]
fn the_row_and_the_address_in_its_place_share_presented_ids_and_leave_find_and_cells_clear() {
    use xiu_core::controls::{RowAt, Stop};
    let Some(gpu) = headless_device() else { return };
    let mut scene = TestConsole::new(&gpu, &term(84, 6), 1., 5 * 512 * 512);
    let size @ (width, height) = scene.size;
    let mut grid = term(84, 5);
    grid.advance(b"\x1b[?25l\x1b[48;2;14;60;63m \x1b[5;84H ");
    let tabs = [
        TabLabel {
            id: 17,
            title: "Long title clipped before it hides the state",
            url: "shell://",
            state: "running",
            place: Place::Here,
        },
        TabLabel {
            id: 45,
            title: "修",
            url: "shell://",
            state: "ended",
            place: Place::Here,
        },
        TabLabel {
            id: 88,
            title: "WSL",
            url: "wsl://",
            state: "failed start",
            place: Place::Here,
        },
    ];
    // The row has room for the plug-in that is ranked highest, and for no other.
    let host = [RowItem {
        shown: Shown::Text("box"),
        ink: Ink::Bright,
        bold: true,
        rank: 5,
    }];
    let time = [RowItem {
        shown: Shown::Text("19:36"),
        ink: Ink::Bright,
        bold: true,
        rank: 4,
    }];
    let right = [
        RowBlock {
            ground: Ground::Slab,
            items: &time,
        },
        RowBlock {
            ground: Ground::Tag,
            items: &host,
        },
    ];
    let mut bars = TabBars {
        tabs: &tabs,
        active: 17,
        right: &right,
        ..Default::default()
    };
    scene.painter.set_tab_bars(true);
    // One line of the window is the row's, at either end of the text.
    assert_eq!(scene.painter.grid(size), (84, 5));
    let margins = scene.painter.margins();
    assert_eq!((margins.top, margins.bottom), (35, 14));
    assert!(scene.painter.set_row_at(RowAt::Top));
    let margins = scene.painter.margins();
    assert!(margins.top == 49 && margins.bottom < 14, "{margins:?}");
    assert!(scene.painter.set_row_at(RowAt::Bottom) && !scene.painter.set_row_at(RowAt::Bottom));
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
    let ink = [240, 241, 244, 255];
    let dim = [164, 169, 177, 255];
    // The row's own colours, in its first set.
    let bar = [28, 28, 28, 255];
    let edge = [238, 238, 238, 255];
    let select = [0, 118, 156, 255];
    let number = [148, 148, 148, 255];
    let name = [175, 175, 0, 255];
    let warn = [255, 110, 100, 255];
    let (camera, presented) = scene.painter.submitted.unwrap();
    assert_eq!((presented.margins.top, presented.margins.bottom), (35, 14));
    assert_eq!(camera.cell_at((10., 34.), presented), None);
    assert_eq!(camera.cell_at((10., 35.), presented), Some((0, 0)));
    assert_eq!(camera.cell_at((10., (height - 14) as f64), presented), None);
    assert_eq!(height, 125);
    assert_eq!(at(6, 35), [14, 60, 63, 255]);
    assert_eq!(at(width - 7, 104), [14, 60, 63, 255]);
    // The stand-in puts an opaque pixel at each glyph's centre and
    // encodes the bold number in the first bit of scanline two.
    let hits = &scene.painter.tab_hits;
    // λ on its block, whose arrow points onto the bar.
    assert_eq!(hits.tab_hit(15., 110.), None);
    assert_eq!(hits.tab_hit(15., 118.), Some(0));
    assert_eq!(at(15, 118), bar);
    assert_eq!(at(29, 118), edge);
    assert_eq!(at(31, 118), edge);
    assert_eq!(at(39, 112), bar);
    assert_eq!(hits.tab_hit(39., 124.), Some(0));
    // The selected tab: the bar's arrow into its block, a light number, a white name of twenty cells at most,
    // and its own arrow out onto the bar.
    assert_eq!(hits.tab_hit(40., 118.), Some(17));
    assert_eq!(at(41, 118), bar);
    assert_eq!(at(49, 112), select);
    assert_eq!(at(65, 118), [225, 243, 255, 255]);
    assert_eq!(at(105, 118), [255; 4]);
    assert_eq!(at(295, 118), [255; 4]);
    assert_eq!(at(305, 118), select);
    assert_eq!(at(311, 118), select);
    assert_eq!(at(319, 112), bar);
    assert_eq!(hits.tab_hit(319., 118.), Some(17));
    // The others stand on the bar: a grey number, the name in its colour, and a state that is not running with
    // its sign.
    assert_eq!(hits.tab_hit(320., 118.), Some(45));
    assert_eq!(at(321, 118), bar);
    assert_eq!(at(345, 118), number);
    assert_eq!(at(390, 118), name);
    assert_eq!((at(415, 118), at(425, 118)), (number, bar));
    assert_eq!(at(435, 118), number);
    assert_eq!(hits.tab_hit(499., 118.), Some(45));
    assert_eq!(hits.tab_hit(500., 118.), Some(88));
    assert_eq!(at(525, 118), number);
    assert_eq!(at(565, 118), name);
    assert_eq!((at(605, 118), at(615, 118)), (warn, bar));
    assert_eq!((at(625, 118), at(735, 118)), (warn, warn));
    assert_eq!(hits.tab_hit(759., 118.), Some(88));
    assert_eq!(hits.tab_hit(760., 118.), None);
    // The button for a new tab behind the last one.
    assert!(hits.new_tab_hit(760., 118.) && !hits.new_tab_hit(790., 118.));
    assert_eq!((at(765, 118), at(775, 118)), (bar, number));
    // At the right the host's block alone, against the end of the row: the time gave way to the tabs.
    assert_eq!(hits.right().map(|r| (r.x, r.width)), Some((792, 60)));
    assert!(hits.keeps(5) && !hits.keeps(4));
    assert_eq!(at(787, 118), bar);
    assert_eq!(at(793, 112), bar);
    assert_eq!(at(801, 118), edge);
    assert_eq!(at(817, 118), bar);
    assert_eq!(at(847, 118), edge);
    assert_eq!(hits.tab_hit(817., 118.), None);
    assert!(!hits.address_hit(10., 118.));
    pending_reference(&gpu, "tab-strip", size, &pixels);

    bars.active = 88;
    bars.address = Some("New tab  wsl://|");
    bars.suggestions = &["default", "wsl"];
    bars.chosen = Some(1);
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
    assert_eq!(at(menu_target(1.).2.ceil() as u32 + 15, 17), ink);
    // The line covers the whole row, and the text stands where it stood.
    let (_, presented) = scene.painter.submitted.unwrap();
    assert_eq!((presented.margins.top, presented.margins.bottom), (35, 14));
    assert_eq!(at(15, 118), ink);
    assert_eq!(at(45, 118), panel); // prompt's space, not preview or address
    assert_eq!(at(165, 118), ink); // prompt caret
    for x in [175, 489, 625, 775, 801, 851] {
        assert_eq!(at(x, 118), panel, "{x}");
    }
    // The suggestions above it, the chosen one on its own ground, and the text beside them as it was.
    assert_eq!((at(15, 90), at(115, 90)), (dim, panel));
    assert_eq!((at(15, 104), at(115, 104)), (ink, [30, 44, 66, 255]));
    assert_eq!(at(width - 7, 104), [14, 60, 63, 255]);
    let hits = &scene.painter.tab_hits;
    assert_eq!(hits.suggestion_hit(115., 104.), Some(1));
    assert_eq!(hits.suggestion_hit(115., 90.), Some(0));
    pending_reference(&gpu, "tab-address", size, &pixels);

    bars.address = None;
    bars.active = 0;
    bars.hint = Some((Stop::Tab(17), "shell://  ·  running"));
    widgets.tabs = Some(bars);
    widgets.find = None;
    widgets.title = Some("page.html");
    scene.full_frame(&gpu, &grid, widgets);
    let pixels = scene.pixels(&gpu, false);
    let at = |x, y| pixel(&pixels, width, x, y);
    // The console in front: λ and its arrow are red, the letter is white, and no tab has a block.
    let red = [190, 18, 24, 255];
    assert_eq!((at(0, 118), at(29, 118), at(31, 118)), (red, red, red));
    assert_eq!((at(15, 118), at(39, 112)), ([255; 4], bar));
    assert_eq!(at(501, 112), bar);
    // The preview against the right end and the hint at its block, each on a line above the row.
    assert_eq!((at(523, 104), at(537, 104)), (panel, ink));
    assert_eq!((at(41, 104), at(55, 104)), (panel, ink));
    // The title is in the middle of the window and in the quiet colour, with nothing beside the word Menu.
    let title = (width - 9 * 10) / 2;
    assert_eq!((at(title + 5, 17), at(title + 85, 17)), (dim, dim));
    for x in [
        menu_target(1.).2.ceil() as u32 + 15,
        title - 5,
        title + 9 * 10 + 5,
    ] {
        assert_eq!(at(x, 17), super::BLACK, "{x}");
    }
    pending_reference(&gpu, "tab-messages", size, &pixels);
    // The search field takes the strip from it.
    widgets.find = Some("");
    scene.full_frame(&gpu, &grid, widgets);
    let pixels = scene.pixels(&gpu, false);
    assert_eq!(pixel(&pixels, width, title + 5, 17), [30, 44, 66, 255]);
    scene.full_frame(&gpu, &grid, Widgets::default());
    assert_eq!(scene.painter.tab_hits.tab_hit(15., 118.), None);
    assert!(!scene.painter.tab_hits.row_hit(10., 118.));
    scene.painter.set_tab_bars(false);
    assert_eq!(scene.painter.grid(size), (84, 6));
}

/// The window while its text is hidden, with the row at either end: the row is pixel for pixel the one that stands
/// there with the text, λ is not red, and between the title strip and the row there is nothing. While the text is
/// switched on or off its picture ends where the row begins, so that the row's lines are the hidden window's.
#[test]
fn the_row_stays_as_it_is_while_the_text_is_hidden_and_while_it_is_switched() {
    use xiu_core::controls::RowAt;
    let Some(gpu) = headless_device() else { return };
    let mut hidden = term(48, 7);
    hidden.advance(b"\x1b[?25l");
    let mut text = term(48, 7);
    text.advance(b"\x1b[?25l");
    for row in 1..=7 {
        text.advance(format!("\x1b[{row};1H\x1b[48;2;225;225;225m{:48}", "text").as_bytes());
    }
    let tabs = [(17, "vim"), (45, "zsh")].map(|(id, title)| TabLabel {
        id,
        title,
        url: "shell://",
        state: "running",
        place: Place::Here,
    });
    let time = [RowItem {
        shown: Shown::Text("19:36"),
        ink: Ink::Bright,
        bold: true,
        rank: 4,
    }];
    let right = [RowBlock {
        ground: Ground::Slab,
        items: &time,
    }];
    let widgets = Widgets {
        tabs: Some(TabBars {
            tabs: &tabs,
            // The console is behind the hidden text: nothing of the row is in front.
            active: u64::MAX,
            right: &right,
            ..Default::default()
        }),
        title: Some("vim: notes"),
        ..Default::default()
    };
    for (at, name) in [
        (RowAt::Bottom, "row-hidden-bottom"),
        (RowAt::Top, "row-hidden-top"),
    ] {
        let mut scene = TestConsole::new(&gpu, &term(48, 8), 1., 5 * 512 * 512);
        scene.painter.set_tab_bars(true);
        scene.painter.set_row_at(at);
        let size @ (width, height) = scene.size;
        // The room of a page: all between the strip and the row, to the last line.
        let cell = scene.painter.cell().height;
        let strip = scene.painter.header_margins().top;
        let (top, bottom) = scene.painter.page_room();
        assert_eq!(
            (top, bottom),
            match at {
                RowAt::Bottom => (strip, cell),
                RowAt::Top => (strip + cell, 0),
            }
        );
        scene.full_frame(&gpu, &hidden, widgets);
        let still = scene.pixels(&gpu, false);
        let row = scene.painter.tab_hits.strip().unwrap();
        assert_eq!(
            (row.y, row.height),
            match at {
                RowAt::Bottom => (height - cell, cell),
                RowAt::Top => (strip, cell),
            }
        );
        let lines = |pixels: &[u8], from: u32, to: u32| {
            pixels[(from * width * 4) as usize..(to * width * 4) as usize].to_vec()
        };
        let between = lines(&still, top, height - bottom);
        assert!(
            between
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == super::BLACK)
        );
        pending_reference(&gpu, name, size, &still);

        let of_row = |pixels: &[u8]| lines(pixels, row.y, row.y + row.height);
        scene.full_frame(&gpu, &text, widgets);
        let shown = scene.pixels(&gpu, false);
        assert!(shown != still && of_row(&shown) == of_row(&still), "{name}");
        // The row left out, so that its lines show what the switch itself draws there.
        scene.full_frame(&gpu, &hidden, Widgets::default());
        let bare = of_row(&scene.pixels(&gpu, false));
        for level in [0.3, 0.7, 0.9, 0.97, 0.999] {
            scene
                .painter
                .set_tube(Some(xiu_core::overlay::Moment::from(level)));
            scene.full_frame(&gpu, &text, Widgets::default());
            let moving = scene.pixels(&gpu, false);
            assert!(moving != shown, "{name} at {level}");
            assert!(of_row(&moving) == bare, "{name} at {level}: over the row");
            scene.full_frame(&gpu, &text, widgets);
            assert!(of_row(&scene.pixels(&gpu, false)) == of_row(&still));
        }
    }
}

#[test]
fn the_title_is_centred_moves_aside_is_cut_and_goes_before_the_symbols() {
    use xiu_core::grid::CellSize;
    let cell = CellSize {
        width: 10,
        height: 14,
    };
    let place = |width, text: &'static str| {
        crate::title_place(width, cell, 35, 1., text, Default::default())
    };
    let left = menu_target(1.).2.ceil() as u32 + 10;
    // In the middle of the window, whatever stands at its left, and of a wide letter's two cells too.
    for (text, cells) in [("notes", 5), ("修 notes", 8)] {
        let (r, shown) = place(800, text).unwrap();
        assert_eq!((r.x, r.width), ((800 - cells * 10) / 2, cells * 10));
        assert_eq!((r.y, r.height, &*shown), (10, 14, text));
    }
    // Where it would touch the symbols it begins beside them, whole as long as there is room.
    let long = "a title of thirty cells, whole";
    let width = left + 30 * 10 + 10;
    let (r, shown) = place(width, long).unwrap();
    assert_eq!((r.x, r.width, &*shown), (left, 300, long));
    // Then it is cut, and never reaches the end of the window.
    for less in 1..=240 {
        let (r, shown) = place(width - less, long).unwrap();
        assert!(shown.ends_with('…') && shown.chars().count() >= 6, "{less}");
        assert!(r.x == left && r.x + r.width + 10 <= width - less, "{less}");
    }
    // With less room there is none, however narrow the window is, but a short one that still fits.
    for narrow in 0..=width - 241 {
        assert_eq!(place(narrow, long), None, "{narrow}");
    }
    assert_eq!(place(left + 30 + 10, "vim").unwrap().1, "vim");
    assert_eq!(place(left + 30 + 9, "vim"), None);
    assert_eq!(place(800, ""), None);
}

/// The figure covers nothing of a page or a terminal, and the title makes room for it: on top of each other neither could
/// be read.
#[test]
fn the_frames_a_second_stand_in_the_title_strip_beside_the_title() {
    use xiu_core::grid::CellSize;
    let cell = CellSize {
        width: 10,
        height: 14,
    };
    let left = menu_target(1.).2.ceil() as u32 + 10;
    let long = "a title of thirty cells, whole";
    let end = crate::StripEnd {
        frames: Some(" 60 fps  4.1 ms"),
        version: None,
    };
    let shown = |width, title| crate::title_place(width, cell, 35, 1., title, end);
    // With room it stays in the middle.
    assert_eq!(shown(800, "notes").unwrap().0.x, 375);
    for width in left..900 {
        let Some((title, _)) = shown(width, long) else {
            continue;
        };
        let end = title.x + title.width;
        let free = width >= left + 160;
        assert!(
            end + if free { 170 } else { 10 } <= width,
            "{width}: {title:?}"
        );
    }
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
        let grid = term(84, 5);
        let tabs = [17, 45].map(|id| TabLabel {
            id,
            title: "Shell",
            url: "shell://",
            state: "running",
            place: Place::Here,
        });
        let stops = [Stop::Tab(0), Stop::NewTab].into_iter().chain(
            [17, 45]
                .into_iter()
                .flat_map(|id| [Stop::Tab(id), Stop::CloseTab(id)]),
        );
        // The frame has the first of three colours that is told apart from what it stands on.
        let (ring, white, dark) = ([120, 170, 230, 255], [255; 4], [28, 28, 28, 255]);
        let colours = [dark, ring, white, white, ring, ring];
        let mut frames = Vec::new();
        let width = scene.size.0;
        let mut draw = |focus| {
            let bars = TabBars {
                tabs: &tabs,
                active: 17,
                focus,
                ..Default::default()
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
                _ => hits.new_tab().unwrap(),
            };
            frames.push((place, pixels));
        }
        let (plain, _) = draw(None);
        let framed = |r: xiu_core::menu::Rect, pixels: &[u8], colour: [u8; 4]| {
            let (x, y) = (r.x + r.width / 2, r.y + r.height / 2);
            let (right, bottom) = (r.x + r.width - 1, r.y + r.height - 1);
            [(r.x, y), (right, y), (x, r.y), (x, bottom)]
                .iter()
                .all(|&(x, y)| pixel(pixels, width, x, y) == colour)
        };
        assert_eq!(frames.len(), colours.len());
        for (i, ((place, _), colour)) in frames.iter().zip(colours).enumerate() {
            assert!(!framed(*place, &plain, colour), "{scale} {i}");
            for (j, (_, pixels)) in frames.iter().enumerate() {
                assert_eq!(framed(*place, pixels, colour), i == j, "{scale} {i} {j}");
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
        let grid = term(84, 5);
        let tabs = [TabLabel {
            id: 17,
            title: "Shell",
            url: "shell://",
            state: "running",
            place: Place::Here,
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
                        address: address.then_some(text),
                        ..Default::default()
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
                    address: Some(&long),
                    ..Default::default()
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

/// The colours of one set, as the row is meant to show them.
struct Set {
    bar: [u8; 3],
    edge: [u8; 3],
    edge_ink: [u8; 3],
    number: [u8; 3],
    name: [u8; 3],
    select: [u8; 3],
    select_number: [u8; 3],
    select_name: [u8; 3],
    remote_name: [u8; 3],
    remote: [u8; 3],
    remote_ink: [u8; 3],
    well: [u8; 3],
    heat: [[u8; 3]; 3],
    slab: [u8; 3],
    date: [u8; 3],
    time: [u8; 3],
    tag: [u8; 3],
    tag_ink: [u8; 3],
}

const CLASSIC: Set = Set {
    bar: [28, 28, 28],
    edge: [238, 238, 238],
    edge_ink: [28, 28, 28],
    number: [148, 148, 148],
    name: [175, 175, 0],
    select: [0, 118, 156],
    select_number: [225, 243, 255],
    select_name: [255, 255, 255],
    remote_name: [175, 135, 255],
    remote: [120, 90, 200],
    remote_ink: [255, 255, 255],
    well: [18, 18, 18],
    heat: [[135, 175, 0], [215, 175, 0], [255, 110, 100]],
    slab: [48, 48, 48],
    date: [164, 164, 164],
    time: [255, 255, 255],
    tag: [238, 238, 238],
    tag_ink: [28, 28, 28],
};

const VIVID: Set = Set {
    bar: [0, 43, 54],
    edge: [175, 215, 0],
    edge_ink: [0, 0, 0],
    number: [147, 161, 161],
    name: [95, 215, 215],
    select: [0, 112, 235],
    select_number: [255, 255, 255],
    select_name: [255, 255, 255],
    remote_name: [255, 95, 215],
    remote: [215, 0, 135],
    remote_ink: [255, 255, 255],
    well: [0, 30, 38],
    heat: [[0, 215, 0], [255, 215, 0], [255, 70, 70]],
    slab: [255, 135, 0],
    date: [40, 20, 0],
    time: [0, 0, 0],
    tag: [0, 122, 160],
    tag_ink: [255, 255, 255],
};

const CONTRAST: Set = Set {
    bar: [0; 3],
    edge: [205; 3],
    edge_ink: [0; 3],
    number: [255; 3],
    name: [255; 3],
    select: [255; 3],
    select_number: [0; 3],
    select_name: [0; 3],
    remote_name: [255; 3],
    remote: [255; 3],
    remote_ink: [0; 3],
    well: [0; 3],
    heat: [[255; 3]; 3],
    slab: [32; 3],
    date: [205; 3],
    time: [255; 3],
    tag: [205; 3],
    tag_ink: [0; 3],
};

/// The whole row in both sets of colours and under high contrast, at each scale: λ, a tab on the bar, the
/// selected tab on its block, a tab on another computer in the colour that only it has, and at the right the
/// blocks of the plug-ins with their arrows, bars and texts.
#[test]
fn the_row_shows_tabs_at_the_left_and_the_plug_ins_at_the_right_in_each_set() {
    let Some(gpu) = headless_device() else { return };
    for (scale, look, high_contrast, set, name) in [
        (1., RowLook::Classic, false, CLASSIC, "tab-row-classic"),
        (1.5, RowLook::Vivid, false, VIVID, "tab-row-vivid"),
        (2., RowLook::Vivid, true, CONTRAST, "tab-row-contrast"),
    ] {
        let mut scene = TestConsole::new(&gpu, &term(120, 6), scale, 5 * 512 * 512);
        scene.painter.set_tab_bars(true);
        scene.painter.row_look = look;
        scene.painter.high_contrast = high_contrast;
        let cell = scene.painter.cell();
        let size @ (width, _) = scene.size;
        let grid = term(120, 5);
        let local = |id, title| TabLabel {
            id,
            title,
            url: "shell://",
            state: "running",
            place: Place::Here,
        };
        let tabs = [
            local(1, "vim"),
            local(2, "zsh"),
            TabLabel {
                url: "ssh://reader@example.test",
                place: Place::Remote,
                ..local(3, "reader@example")
            },
        ];
        let samples: Vec<(u8, Ink)> = [0, 10, 40, 75, 100, 96, 30, 5, 0, 0, 20, 71, 69, 50, 8, 2]
            .into_iter()
            .map(|p: u8| (p, Ink::heat(p.into(), 95.)))
            .collect();
        let item = |shown, ink, bold, rank| RowItem {
            shown,
            ink,
            bold,
            rank,
        };
        let load = [
            item(Shown::Bars(&samples), Ink::Calm, false, 1),
            item(Shown::Text("3.5%"), Ink::Warm, false, 2),
            item(Shown::Text("0.50 0.33 0.33"), Ink::Calm, false, 0),
        ];
        let date = [item(Shown::Text("2026-12-24"), Ink::Quiet, false, 3)];
        let time = [item(Shown::Text("19:36"), Ink::Bright, true, 4)];
        let host = [item(Shown::Text("example"), Ink::Bright, true, 5)];
        let block = |ground, items| RowBlock { ground, items };
        for (active, host_ground, name) in [
            (2, Ground::Tag, name.to_string()),
            (3, Ground::Remote, format!("{name}-remote")),
        ] {
            let right = [
                block(Ground::Well, &load[..]),
                block(Ground::Slab, &date[..]),
                block(Ground::Slab, &time[..]),
                block(host_ground, &host[..]),
            ];
            let bars = TabBars {
                tabs: &tabs,
                active,
                right: &right,
                ..Default::default()
            };
            scene.full_frame(
                &gpu,
                &grid,
                Widgets {
                    tabs: Some(bars),
                    ..Default::default()
                },
            );
            let pixels = scene.pixels(&gpu, false);
            let strip = scene.painter.tab_hits.strip().unwrap();
            let (w, h) = (cell.width, cell.height);
            let at = |x, y| {
                let [r, g, b, _] = pixel(&pixels, width, x, strip.y + y);
                [r, g, b]
            };
            // The stand-in's glyphs are opaque at their centre and leave their first row and column to the
            // ground. An arrow's cell is its colour at the middle of the side it comes from.
            let ink = |col: u32| at(col * w + w / 2, h / 2);
            let ground = |col: u32| at(col * w, 0);
            let from_left = |col: u32| at(col * w, h / 2);
            let corner = |col: u32, right: bool| at(col * w + if right { w - 1 } else { 0 }, 0);
            let what = format!("{name} at {scale}");
            // λ, and its arrow onto the bar.
            assert_eq!((ground(1), ink(1)), (set.edge, set.edge_ink), "{what}");
            assert_eq!((from_left(3), corner(3, true)), (set.edge, set.bar));
            // A tab that is not selected stands on the bar.
            assert_eq!(
                (ground(6), ink(6), ink(10)),
                (set.bar, set.number, set.name)
            );
            let hits = &scene.painter.tab_hits;
            assert_eq!(
                hits.button(1).map(|r| (r.x, r.width)),
                Some((4 * w, 11 * w))
            );
            assert_eq!(
                hits.button(2).map(|r| (r.x, r.width)),
                Some((15 * w, 11 * w))
            );
            assert_eq!(
                hits.button(3).map(|r| (r.x, r.width)),
                Some((26 * w, 22 * w))
            );
            if active == 2 {
                // The selected tab has its block, between the bar's arrow in and its own arrow out.
                assert_eq!((from_left(15), corner(15, true)), (set.bar, set.select));
                assert_eq!((ground(16), ink(17)), (set.select, set.select_number));
                assert_eq!((ground(21), ink(21)), (set.select, set.select_name));
                assert_eq!((from_left(25), corner(25, true)), (set.select, set.bar));
                // The tab on another computer has its own colour in its name.
                assert_eq!((ground(32), ink(28)), (set.bar, set.number));
                assert_eq!(ink(32), set.remote_name, "{what}");
            } else {
                assert_eq!(
                    (ground(16), ink(17), ink(21)),
                    (set.bar, set.number, set.name)
                );
                // Selected, its whole block has that colour, and so has the host's block at the right.
                assert_eq!((from_left(26), corner(26, true)), (set.bar, set.remote));
                assert_eq!(
                    (ground(27), ink(32)),
                    (set.remote, set.remote_ink),
                    "{what}"
                );
                assert_eq!((from_left(47), corner(47, true)), (set.remote, set.bar));
            }
            assert_eq!(ground(50), set.bar);
            // The right side stands against the end of the row: 62 cells, counted here from its first.
            let right = hits.right().unwrap();
            assert_eq!((right.x, right.width), (width - 62 * w, 62 * w), "{what}");
            let ink = |col: u32| at(right.x + col * w + w / 2, h / 2);
            let ground = |col: u32| at(right.x + col * w, 0);
            let from_right = |col: u32| at(right.x + col * w + w - 1, h / 2);
            // The load on its well: an arrow in from the bar, bars from rectangles in the colour of each
            // sample, the share and the three numbers.
            assert_eq!((from_right(0), ground(0)), (set.well, set.bar));
            let pad = h / 6;
            let floor = pad + h.saturating_sub(2 * pad).max(1) - 1;
            for (i, &(percent, _)) in samples.iter().enumerate() {
                let x = right.x + 2 * w + 8 * w * i as u32 / 16;
                let heat = match percent {
                    95.. => 2,
                    70.. => 1,
                    _ => 0,
                };
                assert_eq!(at(x, floor), set.heat[heat], "{what}: bar {i}");
                // A bar ends where its sample does: above all but the highest there is the well.
                assert_eq!(at(x, pad) == set.well, percent < 95, "{what}: bar {i}");
            }
            assert_eq!(at(right.x + 2 * w, floor + 1), set.well);
            assert_eq!((ground(11), ink(11)), (set.well, set.heat[1]));
            assert_eq!(ink(16), set.heat[0]);
            // The day and the time share a block, parted by a thin arrow.
            assert_eq!((from_right(31), ground(31)), (set.slab, set.well));
            assert_eq!((ground(33), ink(33)), (set.slab, set.date));
            assert_eq!((ground(44), ground(45)), (set.slab, set.slab));
            assert_eq!((ground(46), ink(46)), (set.slab, set.time));
            // The host's name on its tag, to the end of the row.
            let (tag, tag_ink) = if active == 2 {
                (set.tag, set.tag_ink)
            } else {
                (set.remote, set.remote_ink)
            };
            assert_eq!((from_right(52), ground(52)), (tag, set.slab));
            assert_eq!((ground(54), ink(54), ground(61)), (tag, tag_ink, tag));
            pending_reference(&gpu, &name, size, &pixels);
        }
    }
}
