use super::{Picture, TestConsole, compare::pending_reference, headless_device, term};
use crate::TermExtras;

#[test]
fn find_and_times_span_a_wrap_from_history_into_live_cells() {
    let Some(gpu) = headless_device() else { return };
    let mut t = term(12, 5);
    t.advance_at(123, b"abcdefghijkA");
    t.advance_at(
        456,
        "界 sample\r\na界\r\n\r\nfour\r\nfive\x1b[2;1H\x1b[2 q".as_bytes(),
    );
    assert_eq!(t.scrollback().len(), 1);
    let matches = t.find_all("a界");
    assert_eq!(matches.len(), 2);
    // The outer surface fits the 12 terminal columns and 13 for the gutter.
    let mut scene = TestConsole::new(&gpu, &term(25, 5), 1., 5 * 512 * 512);
    let off = TermExtras {
        scroll_top: Some(t.first_line()),
        ..Default::default()
    };
    scene.viewport_frame(&gpu, &t, &off, Default::default());
    let original = scene.pixels(&gpu, false);
    let mut extras = TermExtras {
        times: Some(86_399_700),
        matches: &matches,
        current_match: Some(matches[0]),
        ..off
    };
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    let (camera, grid) = scene.painter.submitted.unwrap();
    let left = f64::from(grid.margins.left);
    let y = f64::from(grid.margins.top) + 1.;
    assert_eq!(camera.cell_at((left - 1., y), grid), None);
    assert_eq!(camera.pixel_at((left, y), grid), Some((1, 0)));
    let pic = Picture {
        scene: &scene,
        pixels: scene.pixels(&gpu, false),
    };
    for row in [0, 1, 2, 4] {
        for col in 0..12 {
            pic.probe(col, row, 5, 7, [164, 169, 177, 255]);
        }
        pic.probe(12, row, 5, 7, super::BLACK);
    }
    pic.probe(0, 3, 5, 7, super::BLACK); // no ink has arrived
    let current = [130, 104, 52, 255];
    pic.probe(23, 0, 0, 0, super::BLACK);
    pic.probe(24, 0, 0, 0, current);
    for col in [13, 14] {
        pic.probe(col, 1, 0, 0, current);
    }
    pic.probe(15, 1, 0, 0, super::BLACK);
    pic.probe(13, 2, 0, 0, [220, 220, 220, 255]); // cursor above find
    for col in [14, 15] {
        pic.probe(col, 2, 0, 0, [50, 40, 20, 255]);
    }
    pending_reference(&gpu, "find-times", scene.size, &pic.pixels);
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    assert_eq!(scene.painter.recorded.row_uploads, 0);
    extras.current_match = Some(matches[1]);
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    assert_eq!(scene.painter.recorded.row_uploads, 9);
    let moved = Picture {
        scene: &scene,
        pixels: scene.pixels(&gpu, false),
    };
    moved.probe(24, 0, 0, 0, [50, 40, 20, 255]);
    moved.probe(15, 2, 0, 0, current);
    scene.viewport_frame(&gpu, &t, &off, Default::default());
    assert!(
        scene.pixels(&gpu, false) == original,
        "stale find or gutter"
    );
}

#[test]
fn selection_highlight_spans_history_and_ink_below_the_cursor_then_clears() {
    use xiu_term::select::{Point, SelKind};

    let Some(gpu) = headless_device() else { return };
    let mut t = term(20, 5);
    // colours whose blends no driver's rounding moves
    t.advance(
        concat!(
            "\x1b[?2027hbefore\r\n   👩‍💻 history\r\n",
            "\x1b[4;38;2;251;200;150;48;2;9;19;29mlive row\x1b[0m\r\n",
            "after\r\nfour\r\nfive\r\nsix\x1b[1;5H\x1b[2 q",
        )
        .as_bytes(),
    );
    assert_eq!(t.scrollback().len(), 2);
    let extras = TermExtras {
        scroll_top: Some(t.first_line()),
        ..Default::default()
    };
    let mut scene = TestConsole::new(&gpu, &t, 1., 5 * 512 * 512);
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    let original = scene.pixels(&gpu, false);
    let start = t.selection_point(t.first_line() + 1, 4).unwrap();
    assert_eq!(start.col, 3);
    t.select_start(start, SelKind::Chars);
    t.select_extend(Point {
        line: start.line + 2,
        col: 2,
    });
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    assert_eq!(scene.painter.recorded.row_uploads, 3 * 3);
    let pic = Picture {
        scene: &scene,
        pixels: scene.pixels(&gpu, false),
    };
    let accent = [58, 93, 118, 255];
    pic.probe(2, 1, 0, 0, super::BLACK);
    for col in [3, 4, 19] {
        pic.probe(col, 1, 0, 0, accent);
    }
    pic.probe(0, 2, 0, 0, [63, 103, 134, 255]); // coloured background
    for y in [7, 13] {
        // glyph and underline
        pic.probe(0, 2, 5, y, [193, 200, 199, 255]);
    }
    pic.probe(4, 2, 0, 0, [220, 220, 220, 255]); // block cursor
    pic.probe(2, 3, 0, 0, accent);
    pic.probe(3, 3, 0, 0, super::BLACK);
    pending_reference(&gpu, "selection-highlight", scene.size, &pic.pixels);

    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    assert_eq!(scene.painter.recorded.row_uploads, 0);
    t.clear_selection();
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    assert_eq!(scene.painter.recorded.row_uploads, 3 * 3);
    assert!(scene.pixels(&gpu, false) == original, "stale highlight");
}

#[test]
fn every_cursor_is_seen_on_ink_that_a_selection_draws_again() {
    use xiu_term::select::{Point, SelKind};

    let Some(gpu) = headless_device() else { return };
    let mut t = term(3, 1);
    t.advance("\x1b[34m█\x1b[H".as_bytes());
    t.select_start(Point { line: 0, col: 0 }, SelKind::Lines);
    let mut scene = TestConsole::new(&gpu, &t, 1., 5 * 512 * 512);
    for (shape, focused, at) in [
        ("\x1b[2 q", true, (5, 7)),
        ("\x1b[4 q", true, (5, 13)),
        ("\x1b[6 q", true, (0, 7)),
        ("\x1b[2 q", false, (0, 7)),
    ] {
        let mut drawn = |cursor: &str| {
            t.advance(cursor.as_bytes());
            let extras = TermExtras {
                focused,
                ..Default::default()
            };
            scene.viewport_frame(&gpu, &t, &extras, Default::default());
            scene.pixels(&gpu, false)
        };
        let hidden = drawn("\x1b[?25l");
        let shown = drawn(&format!("{shape}\x1b[?25h"));
        let (scene, (x, y)) = (&scene, at);
        // blue again, light enough for the selection
        Picture {
            scene,
            pixels: hidden,
        }
        .probe(0, 0, x, y, [139, 180, 226, 255]);
        let block = shape == "\x1b[2 q" && focused;
        let colour = if block {
            super::BLACK
        } else {
            [220, 220, 220, 255]
        };
        Picture {
            scene,
            pixels: shown,
        }
        .probe(0, 0, x, y, colour);
    }
}

#[test]
fn absolute_history_preserves_its_colours_as_output_arrives() {
    let Some(gpu) = headless_device() else { return };
    let mut t = term(8, 3);
    t.advance(b"\x1b[?25l\x1b[48;2;11;99;133m     \x1b[0m\r\n2\r\n3\r\n4\r\n5\r\n6");
    let mut scene = TestConsole::new(&gpu, &t, 1., 5 * 512 * 512);
    let mut extras = TermExtras {
        scroll_top: Some(t.scrollback().first_abs()),
        ..Default::default()
    };
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    let pixels = scene.pixels(&gpu, false);
    let picture = Picture {
        scene: &scene,
        pixels,
    };
    picture.probe(0, 0, 5, 5, [11, 99, 133, 255]);
    let baseline = picture.pixels;
    let grid_before = scene.pixels(&gpu, true);
    let top = scene.painter.margins().top;
    let x = scene.size.0 - 1;
    let at = |pixels: &[u8], width, y| super::pixel(pixels, width, x, y);
    assert_eq!(at(&baseline, scene.size.0, top + 10), [164, 169, 177, 255]);
    for _ in 0..50 {
        t.advance(b"more\r\n");
    }
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    assert_eq!(scene.painter.recorded.draws, 0);
    assert_eq!(scene.pixels(&gpu, true), grid_before);
    let resized_thumb = scene.pixels(&gpu, false);
    assert_eq!(
        at(&resized_thumb, scene.size.0, top + 1),
        [164, 169, 177, 255]
    );
    assert_eq!(at(&resized_thumb, scene.size.0, top + 10), [0, 0, 0, 255]);
    extras.new_output = true;
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    let with_mark = scene.pixels(&gpu, false);
    assert_ne!(with_mark, resized_thumb);
    pending_reference(&gpu, "scrollback-view", scene.size, &with_mark);
    extras.scroll_top = Some(t.scrollback().first_abs() + t.scrollback().len() as u64 - 1);
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    let near_bottom = scene.pixels(&gpu, false);
    let height = (t.rows() as u32) * scene.painter.cell().height;
    assert_eq!(at(&near_bottom, scene.size.0, top + 1), [0, 0, 0, 255]);
    assert_eq!(
        at(&near_bottom, scene.size.0, top + height - 3),
        [164, 169, 177, 255]
    );
}

#[test]
fn the_hollow_cursor_and_clipped_preedit_are_drawn_without_changing_cells() {
    let Some(gpu) = headless_device() else { return };
    let mut t = term(6, 2);
    t.advance(b"\x1b]12;#8899aa\x07\x1b[48;2;17;28;39;38;2;201;209;219m      \x1b[1;2H");
    t.advance(b"\x1b[1;3H\x1b[48;2;71;82;93m \x1b[1;2H");
    let original = t.row_cells(0).to_vec();
    let mut scene = TestConsole::new(&gpu, &t, 1., 5 * 512 * 512);
    let mut extras = TermExtras::default();
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    Picture {
        scene: &scene,
        pixels: scene.pixels(&gpu, false),
    }
    .probe(1, 0, 5, 7, [136, 153, 170, 255]);
    extras.focused = false;
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    let picture = Picture {
        scene: &scene,
        pixels: scene.pixels(&gpu, false),
    };
    picture.probe(1, 0, 5, 7, [17, 28, 39, 255]);
    picture.probe(1, 0, 0, 7, [136, 153, 170, 255]);
    extras.focused = true;
    extras.preedit = "界a界X";
    scene.viewport_frame(&gpu, &t, &extras, Default::default());
    let picture = Picture {
        scene: &scene,
        pixels: scene.pixels(&gpu, false),
    };
    for col in 1..6 {
        picture.probe(col, 0, 5, 13, [201, 209, 219, 255]);
    }
    picture.probe(1, 0, 0, 0, [17, 28, 39, 255]);
    picture.probe(2, 0, 0, 0, [71, 82, 93, 255]);
    picture.probe(0, 1, 5, 13, [0, 0, 0, 255]);
    assert_eq!(t.row_cells(0), original);
    pending_reference(&gpu, "ime-preedit", scene.size, &picture.pixels);
}
