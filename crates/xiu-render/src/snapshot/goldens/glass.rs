//! The ground of the window let through to what is behind it, drawn through the production
//! console and panel. A frame holds colour premultiplied by its alpha, as a system composes it
//! with the desktop.
use super::tube::{blue_scheme, over_scheme, switched_off_over_scheme};
use super::*;
use crate::contrast::{TEXT, luminance, ratio};
use crate::{Glass, Place, TabBars, TabLabel, TermExtras};
use xiu_core::overlay::Moment;

/// The usual text of a terminal, and a colour too dim to be read on less than the whole ground.
const INK: [u8; 3] = [196; 3];
const DIM: [u8; 3] = [85; 3];
/// A colour a program gave to its cells.
const OWN: [u8; 4] = [24, 96, 134, 255];

/// A pixel of the frame over a desktop of one grey.
fn over(pixel: [u8; 4], behind: u8) -> [u8; 3] {
    std::array::from_fn(|i| {
        let through = (u32::from(behind) * u32::from(255 - pixel[3]) + 127) / 255;
        (u32::from(pixel[i]) + through).min(255) as u8
    })
}

/// Whether `ink` is read on the ground `pixel` over desktops from black to white.
fn read(ink: [u8; 3], pixel: [u8; 4]) -> bool {
    [0, 64, 128, 192, 255]
        .into_iter()
        .all(|behind| ratio(luminance(ink), luminance(over(pixel, behind))) >= TEXT - 0.1)
}

/// Words with one and with three empty cells between them, cells with a colour of their own
/// (empty, and under a letter), dim words, and room around all of it. No cursor.
fn words() -> Term {
    let mut text = term(24, 6);
    advance_at(&mut text, 1, "  one two   three");
    advance_at(&mut text, 2, "  \x1b[48;2;24;96;134m  A \x1b[0m");
    advance_at(&mut text, 3, "  \x1b[38;2;85;85;85mdim\x1b[0m");
    text.advance(b"\x1b[?25l");
    text
}

/// A frame and the scene that drew it.
struct Frame {
    scene: TestConsole,
    pixels: Vec<u8>,
}

impl Frame {
    fn at(&self, col: usize, row: usize, dx: u32, dy: u32) -> [u8; 4] {
        let painter = &self.scene.painter;
        let (x, y) = cell_origin(row, col, painter.cell(), painter.margins());
        pixel(&self.pixels, self.scene.size.0, x + dx, y + dy)
    }

    fn probe(&self, col: usize, row: usize, dx: u32, dy: u32, expected: [u8; 4]) {
        assert_eq!(
            self.at(col, row, dx, dy),
            expected,
            "cell ({col}, {row}), pixel ({dx}, {dy})"
        );
    }
}

fn drawn(gpu: &HeadlessDevice, text: &Term, glass: Option<Glass>) -> Frame {
    let mut scene = TestConsole::new(gpu, text, 1., 5 * 512 * 512);
    scene.painter.set_glass(glass);
    scene.paint(gpu, text);
    let pixels = scene.pixels(gpu, false);
    Frame { scene, pixels }
}

#[test]
fn only_the_ground_is_weaker_and_no_pass_is_added() {
    let Some(gpu) = headless_device() else { return };
    let text = words();
    let solid = drawn(&gpu, &text, None);
    let passes = ["console", "background", "panel"];
    assert_eq!(solid.scene.painter.recorded.passes, passes);
    let half = drawn(&gpu, &text, Glass::new(50, false, false));
    assert_eq!(half.scene.painter.recorded.passes, passes);
    // the ground is black, half of it: in a cell, between the rows, in the margins
    let (w, h) = half.scene.size;
    half.probe(20, 5, 0, 0, [0, 0, 0, 128]);
    half.probe(0, 1, 9, 13, [0, 0, 0, 128]);
    assert_eq!(pixel(&half.pixels, w, 1, h - 1), [0, 0, 0, 128]);
    assert_eq!(pixel(&solid.pixels, w, 1, h - 1), BLACK);
    // a letter and a cell with a colour of its own: all there
    half.probe(2, 1, 5, 7, [196, 196, 196, 255]);
    half.probe(2, 2, 0, 0, OWN);
    half.probe(4, 2, 5, 7, [196, 196, 196, 255]);
    // without the readable ground nothing is laid under a letter
    half.probe(2, 1, 0, 0, [0, 0, 0, 128]);
    // The ground is black in both: over a black desktop the window is the solid one, pixel
    // for pixel, and nothing of it is weaker than the ground.
    let (was, is) = (
        solid.pixels.as_chunks::<4>().0,
        half.pixels.as_chunks::<4>().0,
    );
    let mut open = 0;
    for (i, (was, is)) in was.iter().zip(is).enumerate() {
        assert_eq!(was[..3], is[..3], "pixel {i}");
        assert!(is[3] >= 128, "pixel {i}: {is:?}");
        open += usize::from(is[3] == 128);
    }
    assert!(open > is.len() / 2, "{open} of {}", is.len());
}

#[test]
fn a_solid_window_is_drawn_as_ever_whatever_was_chosen_before() {
    let Some(gpu) = headless_device() else { return };
    let text = words();
    let solid = drawn(&gpu, &text, None);
    assert!(solid.pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    // 100 percent is no see-through ground at all
    assert_eq!(Glass::new(100, true, true), None);
    // see-through, then solid again: the same pixels as a window that never was
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    scene.painter.set_glass(Glass::new(50, true, true));
    scene.paint(&gpu, &text);
    assert!(scene.pixels(&gpu, false) != solid.pixels);
    scene.painter.set_glass(None);
    scene.paint(&gpu, &text);
    assert!(scene.pixels(&gpu, false) == solid.pixels);
    // a window the system composes by its alpha in any case: all of the ground, the same picture
    let full = drawn(&gpu, &text, Some(Glass::FULL));
    assert!(full.pixels == solid.pixels);
}

#[test]
fn under_letters_the_ground_is_as_strong_as_they_need() {
    let Some(gpu) = headless_device() else { return };
    let text = words();
    let half = drawn(&gpu, &text, Glass::new(50, false, true));
    assert_eq!(
        half.scene.painter.recorded.passes,
        ["console", "background", "panel"]
    );
    // the usual text on half a ground: lost on a white desktop, read with what is laid under it
    assert!(!read(INK, [0, 0, 0, 128]));
    let plate = half.at(2, 1, 0, 0);
    assert_eq!(plate[..3], [0; 3]);
    assert!(plate[3] > 160 && plate[3] < 185, "{plate:?}");
    assert!(read(INK, plate));
    // one ground for a line of words: the single empty cell between two of them has it too
    for col in 2..9 {
        half.probe(col, 1, 0, 0, plate);
        half.probe(col, 1, 9, 13, plate);
    }
    // and no more than that: wider room, the cells before a line, an empty row
    for (col, row) in [(1, 1), (9, 1), (10, 1), (11, 1), (17, 1), (0, 4), (12, 4)] {
        half.probe(col, row, 0, 0, [0, 0, 0, 128]);
    }
    half.probe(12, 1, 0, 0, plate);
    // text that is dim on the whole ground gets all of it
    half.probe(2, 3, 0, 0, BLACK);
    half.probe(2, 3, 5, 7, [DIM[0], DIM[1], DIM[2], 255]);
    half.probe(5, 3, 0, 0, [0, 0, 0, 128]);
    // a cell with a colour of its own keeps it
    half.probe(2, 2, 0, 0, OWN);
    // a ground strong enough for its text is left as chosen
    let most = drawn(&gpu, &text, Glass::new(85, false, true));
    assert!(read(INK, [0, 0, 0, 217]));
    most.probe(2, 1, 0, 0, [0, 0, 0, 217]);
    most.probe(20, 5, 0, 0, [0, 0, 0, 217]);
    most.probe(2, 3, 0, 0, BLACK);
    // the weaker the ground, the more is laid under the text: what is seen under it is the same
    let least = drawn(&gpu, &text, Glass::new(30, false, true));
    least.probe(20, 5, 0, 0, [0, 0, 0, 77]);
    let under = least.at(2, 1, 0, 0);
    assert!(
        under[3].abs_diff(plate[3]) <= 1,
        "{under:?} against {plate:?}"
    );
}

#[test]
fn a_cursor_among_empty_cells_and_a_line_without_letters_are_found_on_white() {
    let Some(gpu) = headless_device() else { return };
    for (shape, inside) in [("2", None), ("6", Some(6))] {
        let mut text = term(24, 6);
        advance_at(&mut text, 1, "  \x1b[4m   \x1b[0m");
        // a block, then a bar, in an empty row
        text.advance(format!("\x1b[4;11H\x1b[{shape} q").as_bytes());
        let half = drawn(&gpu, &text, Glass::new(30, false, true));
        let cursor = half.at(10, 3, 0, 5);
        assert_eq!(cursor[3], 255);
        let ink = [cursor[0], cursor[1], cursor[2]];
        let mut grounds = vec![half.at(9, 3, 5, 5), half.at(11, 3, 5, 5)];
        grounds.extend(inside.map(|x| half.at(10, 3, x, 5)));
        for ground in grounds {
            assert!(read(ink, ground), "{shape}: {ink:?} on {ground:?}");
        }
        for col in [8, 12] {
            half.probe(col, 3, 5, 5, [0, 0, 0, 77]);
        }
        assert!(read(INK, half.at(3, 1, 5, 0)), "the underlined cells");
        // a solid window has nothing beside its cursor
        let solid = drawn(&gpu, &text, None);
        solid.probe(9, 3, 5, 5, BLACK);
    }
}

#[test]
fn cells_with_a_colour_of_their_own_are_let_through_only_when_asked() {
    let Some(gpu) = headless_device() else { return };
    let text = words();
    let kept = drawn(&gpu, &text, Glass::new(50, false, true));
    for col in 2..6 {
        kept.probe(col, 2, 0, 0, OWN);
    }
    let through = drawn(&gpu, &text, Glass::new(50, true, true));
    // an empty cell of the colour: half of it on half the ground
    let empty = through.at(2, 2, 0, 0);
    assert!(empty[3] > 180 && empty[3] < 200, "{empty:?}");
    for (channel, own) in empty[..3].iter().zip(OWN) {
        assert!(channel.abs_diff(own / 2) <= 1, "{empty:?}");
    }
    through.probe(5, 2, 0, 0, empty);
    // under its letter the colour is as strong as the letter needs: here all of it, to a level
    let under = through.at(4, 2, 0, 0);
    assert!(
        under.iter().zip(OWN).all(|(is, own)| is.abs_diff(own) <= 1),
        "{under:?}"
    );
    through.probe(4, 2, 5, 7, [196, 196, 196, 255]);
    // without the readable ground the letter's cell is let through as the others
    let plain = drawn(&gpu, &text, Glass::new(50, true, false));
    plain.probe(4, 2, 0, 0, empty);
    plain.probe(4, 2, 5, 7, [196, 196, 196, 255]);
}

/// Every pixel of `cells` (column and row) in `frame`.
fn cells_of<'a>(
    frame: &'a Frame,
    cells: impl IntoIterator<Item = (usize, usize)> + 'a,
) -> impl Iterator<Item = ((usize, usize), [u8; 4])> + 'a {
    let cell = frame.scene.painter.cell();
    cells.into_iter().flat_map(move |(col, row)| {
        (0..cell.height)
            .flat_map(move |y| (0..cell.width).map(move |x| ((col, row), frame.at(col, row, x, y))))
    })
}

#[test]
fn a_selection_and_the_matches_of_a_search_look_as_in_a_solid_window() {
    use xiu_term::select::{Point, SelKind};

    let Some(gpu) = headless_device() else { return };
    let mut text = words();
    let matches = text.find_all("three");
    assert_eq!(matches.len(), 1);
    // from the "n" of "one" over the row's end to the letter on its own colour
    let start = text.selection_point(text.first_line() + 1, 3).unwrap();
    text.select_start(start, SelKind::Chars);
    text.select_extend(Point {
        line: start.line + 1,
        col: 4,
    });
    let extras = TermExtras {
        matches: &matches,
        current_match: Some(matches[0]),
        ..Default::default()
    };
    let frame = |glass| {
        let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
        scene.painter.set_glass(glass);
        scene.viewport_frame(&gpu, &text, &extras, Default::default());
        let pixels = scene.pixels(&gpu, false);
        Frame { scene, pixels }
    };
    let solid = frame(None);
    let half = frame(Glass::new(50, true, true));
    let marked = (3..24)
        .map(|col| (col, 1))
        .chain((0..5).map(|col| (col, 2)));
    let found = (12..17).map(|col| (col, 1));
    let mut seen = 0;
    for ((cell, was), (_, is)) in cells_of(&solid, marked.clone().chain(found.clone()))
        .zip(cells_of(&half, marked.chain(found)))
    {
        assert_eq!(was, is, "cell {cell:?}");
        seen += usize::from(was != BLACK);
    }
    assert!(seen > 1000, "{seen}");
    // beside them the ground as chosen, and a plate under the letter left out
    half.probe(0, 1, 0, 0, [0, 0, 0, 128]);
    half.probe(10, 3, 0, 0, [0, 0, 0, 128]);
    assert!(read(INK, half.at(2, 1, 0, 0)));
    // taken back, the cells are let through again
    text.clear_selection();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    scene.painter.set_glass(Glass::new(50, true, true));
    scene.viewport_frame(&gpu, &text, &Default::default(), Default::default());
    let pixels = scene.pixels(&gpu, false);
    let after = Frame { scene, pixels };
    after.probe(20, 1, 0, 0, [0, 0, 0, 128]);
    assert!(after.at(3, 1, 0, 0)[3] < 255);
}

/// Two tabs, as the row of a window shows them.
const TABS: [TabLabel<'static>; 2] = [
    TabLabel {
        id: 1,
        title: "zsh",
        url: "shell://",
        state: "running",
        place: Place::Here,
    },
    TabLabel {
        id: 2,
        title: "vim",
        url: "shell://",
        state: "running",
        place: Place::Here,
    },
];

#[test]
fn the_sign_of_a_key_is_seen_beside_a_question_with_the_row_of_tabs_and_without() {
    let Some(gpu) = headless_device() else { return };
    // the row takes a line of the window
    let text = term(60, 5);
    let frame = |row: bool, asks: Option<&str>, sign: Option<&str>| {
        let mut scene = TestConsole::new(&gpu, &term(60, 6), 1., 5 * 512 * 512);
        scene.painter.set_glass(Glass::new(50, false, true));
        scene.painter.set_tab_bars(row);
        let bars = TabBars {
            tabs: &TABS,
            active: 1,
            ..Default::default()
        };
        let widgets = crate::Widgets {
            tabs: row.then_some(bars),
            status: asks,
            sign,
            ..Default::default()
        };
        scene.full_frame(&gpu, &text, widgets);
        let pixels = scene.pixels(&gpu, false);
        Frame { scene, pixels }
    };
    let sign = Some("Opacity 50 %");
    let asks = Some("paste waiting for room");
    for row in [true, false] {
        let (w, h) = frame(row, None, None).scene.size;
        // the letters on the line that is `n` lines away from the last, all of it there or none
        let line = |frame: &Frame, n: u32| {
            let cell = frame.scene.painter.cell().height;
            let y = h - (n + 1) * cell;
            let from = (y * w * 4) as usize;
            let pixels = frame.pixels[from..from + (cell * w * 4) as usize].to_vec();
            let ink = pixels.as_chunks::<4>().0.iter();
            (ink.filter(|p| p[0] > 200 && p[3] == 255).count(), pixels)
        };
        let first = u32::from(row);
        let nothing = frame(row, None, None);
        assert_eq!(line(&nothing, first).0, 0, "{row}");
        // a tab that has nothing to say: the sign is where its words would be
        assert!(line(&frame(row, None, sign), first).0 > 10, "{row}");
        // with a question the sign is above it, and the question as it is without the sign
        let (alone, both) = (frame(row, asks, None), frame(row, asks, sign));
        let edge = (w * 4) as usize;
        let (alone, with) = (line(&alone, first), line(&both, first));
        assert!(alone.0 > 10, "{row}");
        assert!(alone.1[edge..] == with.1[edge..], "{row}: the question");
        assert!(line(&both, first + 1).0 > 10, "{row}: the sign");
        // the row itself is as ever
        if row {
            assert!(line(&nothing, 0).1 == line(&both, 0).1);
            let all_there = |p: &[u8; 4]| p[3] == 255;
            assert!(line(&both, 0).1.as_chunks::<4>().0.iter().all(all_there));
        }
    }
}

#[test]
fn what_xiu_lays_on_the_text_keeps_its_own_ground() {
    let Some(gpu) = headless_device() else { return };
    let text = words();
    let frame = |glass| {
        let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
        scene.painter.set_glass(glass);
        let widgets = crate::Widgets {
            sign: Some("Opacity 50 %"),
            flash: true,
            ..Default::default()
        };
        scene.full_frame(&gpu, &text, widgets);
        let pixels = scene.pixels(&gpu, false);
        Frame { scene, pixels }
    };
    let (solid, half) = (frame(None), frame(Glass::new(50, false, true)));
    let (w, h) = half.scene.size;
    let painter = &half.scene.painter;
    // the line of the sign: every pixel as in the solid window, all there
    let band = crate::status_band((w, h), painter.cell(), painter.header_margins().top);
    assert!(band.width > 50 && band.height >= painter.cell().height);
    let mut ink = 0;
    for y in band.y..band.y + band.height {
        for x in band.x..band.x + band.width {
            let is = pixel(&half.pixels, w, x, y);
            assert_eq!(is, pixel(&solid.pixels, w, x, y), "{x},{y}");
            assert_eq!(is[3], 255, "{x},{y}");
            ink += usize::from(is[0] > 150);
        }
    }
    assert!(ink > 20, "the sign's letters: {ink}");
    // the window's own symbols and the word beside them stand on their ground as ever
    for (x, y) in [(0, 0), (3, 3), (40, 2)] {
        let is = pixel(&half.pixels, w, x, y);
        assert_eq!(is, pixel(&solid.pixels, w, x, y), "{x},{y}");
        assert_eq!(is[3], 255, "{x},{y}");
    }
    // a flash over the whole tab is light laid on the ground: it takes none of it away
    let flashed = half.at(20, 4, 0, 0);
    assert!(flashed[0] > 30 && flashed[3] >= 128, "{flashed:?}");
}

#[test]
fn a_scheme_is_seen_through_as_the_ground_is_and_gets_its_alpha() {
    let Some(gpu) = headless_device() else { return };
    let text = words();
    // a scheme that leaves its alpha open, as one may
    let frame = |glass| {
        let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
        blue_scheme::<0>(&mut scene, &gpu);
        scene.painter.set_glass(glass);
        let pixels = over_scheme(&mut scene, &gpu, &text);
        Frame { scene, pixels }
    };
    // solid: dimmed under the text; its alpha is nobody's business
    let solid = frame(None);
    let dimmed = solid.at(20, 5, 0, 0);
    assert_eq!(dimmed[..3], [0, 0, 56]);
    assert!(!solid.scene.painter.recorded.passes.contains(&"veil"));
    // half a ground: half of that light, half the alpha
    let half = frame(Glass::new(50, false, false));
    half.probe(20, 5, 0, 0, [0, 0, 28, 128]);
    half.probe(2, 1, 5, 7, [196, 196, 196, 255]);
    half.probe(2, 2, 0, 0, OWN);
    assert!(half.scene.painter.recorded.passes.contains(&"veil"));
    // its light counts for what the letters need: more ground under them than without it
    let lit = frame(Glass::new(50, false, true)).at(2, 1, 0, 0);
    let unlit = drawn(&gpu, &text, Glass::new(50, false, true)).at(2, 1, 0, 0);
    assert!(lit[3] > unlit[3] + 4, "{lit:?} against {unlit:?}");
    let seen = over(lit, 255);
    assert!(
        ratio(luminance(INK), luminance(seen)) >= TEXT - 0.1,
        "{seen:?}"
    );
    // and for a letter on a dark colour of its own that is let through
    let mut own = term(24, 6);
    advance_at(&mut own, 2, "  \x1b[48;2;10;10;10m A \x1b[0m");
    own.advance(b"\x1b[?25l");
    let mut scene = TestConsole::new(&gpu, &own, 1., 5 * 512 * 512);
    blue_scheme::<0>(&mut scene, &gpu);
    scene.painter.set_glass(Glass::new(50, true, true));
    let pixels = over_scheme(&mut scene, &gpu, &own);
    let lit = Frame { scene, pixels }.at(3, 2, 0, 0);
    let unlit = drawn(&gpu, &own, Glass::new(50, true, true)).at(3, 2, 0, 0);
    assert!(lit[3] > unlit[3], "{lit:?} against {unlit:?}");
    // a window composed by its alpha in any case: the solid picture, every pixel all there,
    // with the text at rest and while it is switched
    for level in [None, Some(0.8), Some(0.3)] {
        let frame = |glass| {
            let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
            blue_scheme::<255>(&mut scene, &gpu);
            scene.painter.set_glass(glass);
            scene.painter.set_tube(level.map(Moment::from));
            over_scheme(&mut scene, &gpu, &text)
        };
        let (solid, full) = (frame(None), frame(Some(Glass::FULL)));
        let (was, is) = (solid.as_chunks::<4>().0, full.as_chunks::<4>().0);
        for (i, (was, is)) in was.iter().zip(is).enumerate() {
            assert_eq!(is[3], 255, "pixel {i}");
            assert!(
                (0..3).all(|c| was[c].abs_diff(is[c]) <= 1),
                "{level:?}, pixel {i}: {was:?} {is:?}"
            );
        }
    }
}

#[test]
fn the_dark_of_the_switch_is_the_see_through_ground() {
    let Some(gpu) = headless_device() else { return };
    let text = words();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    scene.painter.set_glass(Glass::new(50, false, true));
    let (w, h) = scene.size;
    // the thin line, the picture opening, nearly open: around the lit area the ground as chosen
    for level in [0.15, 0.5, 0.8] {
        scene.painter.set_tube(Some(Moment::from(level)));
        scene.paint(&gpu, &text);
        assert_eq!(
            scene.painter.recorded.passes.last(),
            Some(&"tube"),
            "{level}"
        );
        let pixels = scene.pixels(&gpu, false);
        let look = crate::tube::Look::at(level, (w, h), 1.);
        assert!(look.half.1 < 0.4, "{look:?}");
        // every row from the lit area's glow down to the window's edge
        for y in h * 19 / 20..h {
            for x in 0..w {
                assert_eq!(pixel(&pixels, w, x, y), [0, 0, 0, 128], "{level}: {x},{y}");
            }
        }
        // and nothing is weaker than the ground
        assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] >= 127));
    }
    // in the lit area, where the picture has no text (its last rows): the same ground, with the
    // little light the tube has there, and not the black of a solid window
    let look = crate::tube::Look::at(0.8, (w, h), 1.);
    let x = (f64::from(w) * (0.5 + 0.8 * look.half.0)) as u32;
    let y = (f64::from(h) * (0.5 + 0.8 * look.half.1)) as u32;
    let ground = pixel(&scene.pixels(&gpu, false), w, x, y);
    assert!(ground[3].abs_diff(128) <= 1 && ground[0] < 60, "{ground:?}");
    // Over a scheme the whole of it is see-through while the text is switched, and dimmed as far
    // as the text is there, on the way off as on the way on: no jump at either end.
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    blue_scheme::<255>(&mut scene, &gpu);
    scene.painter.set_glass(Glass::new(50, false, true));
    let mut pixels = Vec::new();
    for (level, light) in [(0.999, 28), (0.01, 127), (0.8, 48)] {
        scene.painter.set_tube(Some(Moment::from(level)));
        let on = over_scheme(&mut scene, &gpu, &text);
        pixels = switched_off_over_scheme(&mut scene, &gpu, &text);
        // but for the circle at the top left, which is grey then
        let below = on.len() / 4;
        assert!(on[below..] == pixels[below..], "{level}: off looks as on");
        if level < 0.9 {
            for (x, y) in [(2, h - 3), (w - 3, h - 3), (w / 2, h - 2)] {
                let [r, g, b, a] = pixel(&pixels, w, x, y);
                assert_eq!((r, g, a), (0, 0, 128), "{x},{y}");
                assert!(b.abs_diff(light) <= 1, "{level}: {b} for {light}");
            }
        }
    }
    let look = crate::tube::Look::at(0.8, (w, h), 1.);
    let x = f64::from(w) * (0.5 + 0.8 * look.half.0);
    let y = f64::from(h) * (0.5 + 0.8 * look.half.1);
    let ground = pixel(&pixels, w, x as u32, y as u32);
    assert!(ground[3] < 200 && ground[2] < 60, "{ground:?}");
}

/// Run by hand (`--ignored`): what a frame costs at 4K with a solid and with a see-through
/// ground, while nothing changes and while every row does.
#[test]
#[ignore = "wall-clock measure; what is drawn is asserted by the tests above"]
fn the_cost_of_a_see_through_ground_at_4k() {
    use std::time::Instant;

    let Some(gpu) = headless_device() else { return };
    let (cols, rows) = (190, 75);
    let mut text = term(cols, rows);
    for row in 0..rows {
        let line = format!(
            "{row:>3} the quick brown fox \x1b[38;5;8m# dim\x1b[0m \x1b[48;5;4m own \x1b[0m \
             jumps over the lazy dog, and over the next one, and the one after that"
        );
        advance_at(&mut text, row, &line);
    }
    let mut scene = TestConsole::new(&gpu, &text, 2., 5 * 512 * 512);
    assert!(
        scene.size.0 >= 3800 && scene.size.1 >= 2100,
        "{:?}",
        scene.size
    );
    let wait = |gpu: &HeadlessDevice| {
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    };
    let mut measure = |name: &str, glass: Option<Glass>| {
        scene.painter.set_glass(glass);
        for _ in 0..5 {
            scene.paint(&gpu, &text);
            wait(&gpu);
        }
        let began = Instant::now();
        for _ in 0..200 {
            scene.paint(&gpu, &text);
            wait(&gpu);
        }
        let still = began.elapsed().as_secs_f64() * 1000. / 200.;
        let began = Instant::now();
        for turn in 0..60 {
            for row in 0..rows {
                advance_at(&mut text, row, if turn % 2 == 0 { "x" } else { "y" });
            }
            scene.paint(&gpu, &text);
            wait(&gpu);
        }
        let changed = began.elapsed().as_secs_f64() * 1000. / 60.;
        eprintln!("{name}: {still:.3} ms a still frame, {changed:.3} ms with every row changed");
        (still, changed)
    };
    let solid = measure("solid", None);
    let half = measure("50 %, readable", Glass::new(50, false, true));
    let cells = measure("50 %, readable, cells", Glass::new(50, true, true));
    let again = measure("solid again", None);
    eprintln!(
        "see-through adds {:.3} ms to a still frame and {:.3} ms to one with every row changed \
         ({:.3} and {:.3} with the cells); solid measured twice differs by {:.3} and {:.3}",
        half.0 - solid.0,
        half.1 - solid.1,
        cells.0 - solid.0,
        cells.1 - solid.1,
        again.0 - solid.0,
        again.1 - solid.1,
    );
}

/// A made-up desktop: an evening sky, a white page with lines of writing at the left, a dark
/// picture at the right, and shapes of strong colour between them.
fn desktop((w, h): (u32, u32)) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut rgb = [90. + 150. * fy, 150. + 40. * fy, 235. - 120. * fy];
            if (0.05..0.43).contains(&fx) && (0.08..0.94).contains(&fy) {
                rgb = [250.; 3];
                let line = (fy - 0.08) * h as f32 / 26.;
                let long = 0.12 + 0.22 * (line.floor() * 0.37).sin().abs();
                if line.fract() < 0.3 && fx > 0.08 && fx < 0.08 + long {
                    rgb = [60.; 3];
                }
            }
            if (0.56..0.96).contains(&fx) && (0.16..0.84).contains(&fy) {
                let wave = ((fx * 38.).sin() * (fy * 29.).cos()).abs();
                rgb = [14. + 26. * wave, 16. + 30. * wave, 24. + 46. * wave];
            }
            let (dx, dy) = (x as f32 - 0.49 * w as f32, y as f32 - 0.3 * h as f32);
            if dx * dx + dy * dy < (0.1 * h as f32).powi(2) {
                rgb = [232., 44., 52.];
            }
            if (0.45..0.54).contains(&fx) && (0.6..0.9).contains(&fy) {
                rgb = [40., 200., 96.];
            }
            if (0.3..0.7).contains(&fx) && (0.47..0.5).contains(&fy) {
                rgb = [250., 214., 40.];
            }
            pixels.extend(rgb.map(|c| c.clamp(0., 255.) as u8));
            pixels.push(255);
        }
    }
    pixels
}

/// For people to look at: with `XIU_GLASS_PICTURES` naming a folder, a window of a shell's text
/// in the system's font at 200 % is written there as a system would compose it over a made-up
/// desktop: solid (`see-through-1.png`), then at 85, 70 and 50 percent, each with the readable
/// ground and without it (`-2` to `-7`), and at 50 percent with the cells that have a colour of
/// their own let through too (`-8`). The last (`-9`) is 70 percent with a tab that asks something
/// while the sign is there.
#[test]
#[ignore = "writes pictures for people; what is drawn is asserted by the tests above"]
fn pictures_of_the_see_through_window() {
    use crate::paint::Painter;
    use crate::snapshot::{FORMAT, read_pixels, snapshot_texture};
    use crate::{CellLook, Widgets};
    use xiu_core::controls::Chrome;

    let Some(folder) = std::env::var_os("XIU_GLASS_PICTURES") else {
        return;
    };
    let Some(gpu) = headless_device() else { return };
    let folder = std::path::PathBuf::from(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let (size, edge) = ((1600u32, 900u32), (96u32, 72u32));
    let whole = (size.0 + 2 * edge.0, size.1 + 2 * edge.1);
    let behind = desktop(whole);
    let mut cache = xiu_glyphs::GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let glyphs = Box::new(crate::fonts::system_glyphs(2.));
    let mut painter = Painter::new(&gpu.device, &gpu.queue, &cache, FORMAT, glyphs, 2.);
    painter.set_tab_bars(true);
    let (cols, rows) = painter.grid(size);
    let mut text = term(cols, rows);
    let prompt = "\x1b[1;38;5;10mada@box\x1b[0m:\x1b[1;38;5;12m~/work\x1b[0m$ ";
    let lines = [
        format!("{prompt}ls -l"),
        "total 24".into(),
        "-rw-r--r-- 1 ada ada  1204 Dec 24 09:12 notes.md".into(),
        "-rwxr-xr-x 1 ada ada  8840 Dec 24 09:10 \x1b[1;38;5;10mbuild\x1b[0m".into(),
        "drwxr-xr-x 2 ada ada  4096 Dec 23 17:41 \x1b[1;38;5;12msrc\x1b[0m".into(),
        format!("{prompt}git status --short \x1b[38;5;8m# what is not committed yet\x1b[0m"),
        " \x1b[38;5;9mM\x1b[0m src/main.rs".into(),
        "\x1b[38;5;9m??\x1b[0m notes.md".into(),
        format!("{prompt}cargo test"),
        "\x1b[1;38;5;10m   Compiling\x1b[0m work v0.3.1".into(),
        "\x1b[38;5;11mwarning\x1b[0m: unused variable: `rows`".into(),
        "test result: \x1b[38;5;10mok\x1b[0m. 12 passed; 0 failed; finished in 0.31s".into(),
        String::new(),
        "\x1b[48;5;4;38;5;15m NORMAL \x1b[48;5;238;38;5;250m notes.md \x1b[0m  \
         \x1b[48;5;11;38;5;0m 2 changes \x1b[0m  \x1b[7m marked \x1b[0m"
            .into(),
        String::new(),
        "a line of words         with room between them      and at its end".into(),
        prompt.to_string(),
    ];
    for (row, line) in lines.iter().enumerate().take(rows) {
        advance_at(&mut text, row, line);
    }
    let target = snapshot_texture(&gpu.device, FORMAT, size.0, size.1);
    let view = target.create_view(&Default::default());
    let mut draw = |glass: Option<Glass>, sign: Option<&str>, asks: Option<&str>| {
        painter.set_glass(glass);
        cache.begin_frame();
        painter.paint_term(
            &gpu.device,
            &gpu.queue,
            &mut cache,
            &view,
            size,
            &text,
            CellLook {
                identity: 1,
                ..CellLook::LINE_SHELL
            },
            None,
            Chrome::at_start(true),
        );
        let widgets = Widgets {
            tabs: Some(TabBars {
                tabs: &TABS,
                active: 1,
                ..Default::default()
            }),
            status: asks,
            sign,
            ..Default::default()
        };
        painter.paint_widgets(&gpu.device, &gpu.queue, &mut cache, &view, size, widgets);
        let frame = read_pixels(
            &gpu.device,
            &gpu.queue,
            &target,
            size.0,
            size.1,
            gpu.backend,
        )
        .unwrap();
        // the window on the desktop, as a system composes premultiplied colour
        let mut composed = behind.clone();
        for y in 0..size.1 {
            for x in 0..size.0 {
                let from = pixel(&frame, size.0, x, y);
                let to = (((y + edge.1) * whole.0 + x + edge.0) * 4) as usize;
                for channel in 0..3 {
                    let under = u32::from(composed[to + channel]) * u32::from(255 - from[3]);
                    let sum = u32::from(from[channel]) + (under + 127) / 255;
                    composed[to + channel] = sum.min(255) as u8;
                }
            }
        }
        composed
    };
    let pictures = [
        (100, false, true),
        (85, false, true),
        (85, false, false),
        (70, false, true),
        (70, false, false),
        (50, false, true),
        (50, false, false),
        (50, true, true),
        (70, false, true),
    ];
    for (i, (percent, cells, readable)) in pictures.into_iter().enumerate() {
        let sign = format!("Opacity {percent} %");
        let glass = Glass::new(percent, cells, readable);
        let asks = (i == 8).then_some("paste waiting for room · Ctrl+C cancels");
        let pixels = draw(glass, glass.is_some().then_some(sign.as_str()), asks);
        let name = format!("see-through-{}.png", i + 1);
        let file = std::fs::File::create(folder.join(&name)).unwrap();
        let mut png = png::Encoder::new(file, whole.0, whole.1);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        png.write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
        eprintln!("{name}: {percent} %, readable ground {readable}, cells let through {cells}");
    }
}
