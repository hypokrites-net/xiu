//! What a program prints, down to its last pixel. The display list is laid on a frame here as the painter does it on
//! the graphics card: grounds, ink, then what goes over the ink, each blended with its own cover. No card is needed.
use xiu_core::grid::font_px;
use xiu_core::profiles::{PALETTES, Profile};
use xiu_term::select::{Point, SelKind};
use xiu_term::{Config, TabKind, Theme};

use super::*;
use crate::glyphs::{FontSource, GlyphSource, Layered, MissingBoxes, missing_box, missing_line};
use crate::snapshot::{console_fixture::StandIn, goldens::known_grid};

struct Frame {
    width: usize,
    pixels: Vec<Rgb>,
}

impl Frame {
    fn draw(
        term: &Term,
        look: CellLook,
        focused: bool,
        source: &mut dyn GlyphSource,
        scale: f64,
    ) -> Self {
        let cell = source.cell();
        let width = term.cols() * cell.width as usize;
        let height = term.rows() * cell.height as usize;
        let mut frame = Self {
            width,
            pixels: vec![term.default_colors().1; width * height],
        };
        let extras = TermExtras {
            focused,
            ..Default::default()
        };
        let view = Viewport::new(term, extras);
        let (mut layers, mut text) = (CellLayers::default(), String::new());
        for row in 0..term.rows() {
            let cells = Row::screen(term, row);
            Grid::flat(cell, scale).prepare(term, row, look, view, cells, &mut text, &mut layers);
            for quad in layers.back.iter().chain(&layers.text).chain(&layers.front) {
                let mask = quad.glyph.map(|g| {
                    assert_eq!(g.size, LineSize::Single, "this frame stretches no glyph");
                    let label = g.visible_text(term, Some(cells), "", &mut text);
                    let [w, h] = [quad.rect[2] as u16, quad.rect[3] as u16];
                    source.rasterize_for(label, w, h, g.face)
                });
                frame.lay(quad, mask.as_deref());
            }
        }
        frame
    }

    fn lay(&mut self, quad: &CellInstance, mask: Option<&[u8]>) {
        let [x, y, w, h] = quad.rect.map(|v| v as usize);
        let tint = quad.tint.map(|v| (v * 255.).round() as u32);
        for at in 0..w * h {
            let cover = mask.map_or(tint[3], |mask| mask[at].into());
            let point = &mut self.pixels[(y + at / w) * self.width + x + at % w];
            for (under, over) in point.iter_mut().zip(tint) {
                *under = ((over * cover + u32::from(*under) * (255 - cover) + 127) / 255) as u8;
            }
        }
    }
}

const CELL: CellSize = CellSize {
    width: 8,
    height: 10,
};

/// The frame of these tests is the picture that the graphics card drew.
#[test]
fn a_frame_laid_here_is_the_picture_of_the_card() {
    let mut font = Layered::new(Some(StandIn(1.)), MissingBoxes::new(1.));
    let look = CellLook {
        identity: 1,
        ..CellLook::LINE_SHELL
    };
    let term = known_grid();
    let frame = Frame::draw(&term, look, true, &mut font, 1.);
    let picture: &[u8] = include_bytes!("../../tests/goldens/console-grid.png");
    let mut reader = png::Decoder::new(std::io::Cursor::new(picture))
        .read_info()
        .unwrap();
    let mut drawn = vec![0; reader.output_buffer_size().unwrap()];
    let width = reader.next_frame(&mut drawn).unwrap().width as usize;
    let margins = xiu_core::grid::margins(1.);
    assert_eq!((frame.width, frame.pixels.len()), (160, 160 * 4 * 14));
    for (y, line) in frame.pixels.chunks(frame.width).enumerate() {
        for (x, pixel) in line.iter().enumerate() {
            let at = 4 * ((y + margins.top as usize) * width + x + margins.left as usize);
            let theirs: Rgb = drawn[at..at + 3].try_into().unwrap();
            let same = pixel.iter().zip(theirs).all(|(a, b)| a.abs_diff(b) <= 2);
            assert!(same, "({x}, {y}): {pixel:?}, the card drew {theirs:?}");
        }
    }
}

/// A selection lies half through over grounds and ink. The colours are those that the card drew for the picture
/// `selection-highlight.png`, where `snapshot::goldens::viewport` probes them.
#[test]
fn a_selection_laid_here_has_the_colours_of_the_card() {
    let mut font = Layered::new(Some(StandIn(1.)), MissingBoxes::new(1.));
    let mut term = Term::new(Config {
        cols: 20,
        rows: 2,
        ..Default::default()
    });
    term.advance(b"\x1b[4;38;2;251;200;150;48;2;9;19;29mlive row\x1b[0m\x1b[2;5H\x1b[2 q");
    let all = term.selection_point(term.line_of(0, 0), 0).unwrap();
    term.select_start(all, SelKind::Lines);
    let frame = Frame::draw(&term, CellLook::LINE_SHELL, true, &mut font, 1.);
    let at = |col: usize, x: usize, y: usize| frame.pixels[y * frame.width + col * 10 + x];
    for (point, card) in [
        (at(19, 0, 0), [58, 93, 118]),
        (at(0, 0, 0), [63, 103, 134]),
        (at(0, 5, 7), [193, 200, 199]),
        (at(0, 5, 13), [193, 200, 199]),
    ] {
        let same = point
            .iter()
            .zip(card)
            .all(|(a, b): (_, u8)| a.abs_diff(b) <= 1);
        assert!(same, "{point:?}, the card drew {card:?}");
    }
}

/// Every glyph is a solid block inside its cell, its first column half covered.
struct Blocks;

impl GlyphSource for Blocks {
    fn cell(&self) -> CellSize {
        CELL
    }
    fn set_scale(&mut self, _: f64) {}
    fn describe(&self) -> String {
        "blocks".into()
    }
    fn rasterize(&mut self, _: &str, w: u16, h: u16) -> Vec<u8> {
        let mut mask = vec![0; usize::from(w) * usize::from(h)];
        for line in mask.chunks_mut(w.into()).take(7).skip(3) {
            line[2..6].copy_from_slice(&[128, 255, 255, 255]);
        }
        mask
    }
}

/// Points of a cell in the last frame.
const GROUND: (u32, u32) = (7, 1);
const EDGE: (u32, u32) = (2, 5);
const INK: (u32, u32) = (4, 5);

struct Screen {
    term: Term,
    frame: Frame,
}

impl Screen {
    fn new(cols: usize, rows: usize, theme: Theme) -> Self {
        let config = Config {
            cols,
            rows,
            theme,
            cursor_blink: false,
            ..Default::default()
        };
        let term = Term::new(config);
        let frame = Frame::draw(&term, CellLook::LINE_SHELL, true, &mut Blocks, 1.);
        Self { term, frame }
    }

    fn draw(&mut self, focused: bool) {
        self.frame = Frame::draw(&self.term, CellLook::LINE_SHELL, focused, &mut Blocks, 1.);
    }

    fn pixel(&self, row: usize, col: usize, (x, y): (u32, u32)) -> Rgb {
        let x = col * CELL.width as usize + x as usize;
        let y = row * CELL.height as usize + y as usize;
        self.frame.pixels[y * self.frame.width + x]
    }

    /// The ink and the ground of each cell in the display list.
    fn listed(&self) -> Vec<(Option<Rgb>, Option<Rgb>)> {
        let term = &self.term;
        let (mut out, mut layers) = (Vec::new(), CellLayers::default());
        let view = Viewport::new(term, Default::default());
        for row in 0..term.rows() {
            Grid::flat(CELL, 1.).prepare(
                term,
                row,
                CellLook::LINE_SHELL,
                view,
                Row::screen(term, row),
                &mut String::new(),
                &mut layers,
            );
            assert!(layers.front.is_empty());
            for col in 0..term.cols() {
                let x = (col * CELL.width as usize) as f32;
                let here = |q: &&CellInstance| (q.rect[0]..q.rect[0] + q.rect[2]).contains(&x);
                let colour = |q: &CellInstance| {
                    assert_eq!(q.tint[3], 1.);
                    [q.tint[0], q.tint[1], q.tint[2]].map(|c| (c * 255.).round() as u8)
                };
                out.push((
                    layers.text.iter().find(here).map(colour),
                    layers.back.iter().find(here).map(colour),
                ));
            }
        }
        out
    }
}

/// The least a selection and a cursor differ from what they are drawn on (WCAG 2.2, relative luminance).
fn contrast(a: Rgb, b: Rgb) -> f64 {
    let luminance = |rgb: Rgb| {
        let [r, g, b] = rgb.map(|c| {
            let c = f64::from(c) / 255.;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (luminance(a), luminance(b));
    a.max(b) / a.min(b)
}

fn near(a: Rgb, b: Rgb) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1)
}

const COLS: usize = 16;

/// What a program sends before each `M`, and the ink and ground the cell must have. `fg`, `bg`, `red` (1) and
/// `green` (46) are the colours that a program changes; all others are written out.
fn cells(fg: Rgb, bg: Rgb, red: Rgb, green: Rgb) -> Vec<(&'static str, Rgb, Rgb)> {
    let half =
        |a: Rgb, b: Rgb| std::array::from_fn(|i| ((u16::from(a[i]) + u16::from(b[i])) / 2) as u8);
    vec![
        ("", fg, bg),
        // RGB in both separators, with and without the colour space
        ("\x1b[38;2;10;200;30m", [10, 200, 30], bg),
        ("\x1b[48:2::40:50:160m", [10, 200, 30], [40, 50, 160]),
        ("\x1b[38:2:250:240:230m", [250, 240, 230], [40, 50, 160]),
        ("\x1b[39m", fg, [40, 50, 160]),
        ("\x1b[49m", fg, bg),
        // 0 to 15 as ink, by either name, and as ground
        ("\x1b[30m", [0, 0, 0], bg),
        ("\x1b[31m", red, bg),
        ("\x1b[38;5;2m", [13, 188, 121], bg),
        ("\x1b[33m", [229, 229, 16], bg),
        ("\x1b[38:5:4m", [36, 114, 200], bg),
        ("\x1b[35m", [188, 63, 188], bg),
        ("\x1b[36m", [17, 168, 205], bg),
        ("\x1b[37m", [229, 229, 229], bg),
        ("\x1b[90m", [102, 102, 102], bg),
        ("\x1b[38;5;9m", [241, 76, 76], bg),
        ("\x1b[92m", [35, 209, 139], bg),
        ("\x1b[93m", [245, 245, 67], bg),
        ("\x1b[94m", [59, 142, 234], bg),
        ("\x1b[95m", [214, 112, 214], bg),
        ("\x1b[96m", [41, 184, 219], bg),
        ("\x1b[97m", [255, 255, 255], bg),
        ("\x1b[0;41m", fg, red),
        ("\x1b[44m", fg, [36, 114, 200]),
        ("\x1b[107m", fg, [255, 255, 255]),
        ("\x1b[48;5;8m", fg, [102, 102, 102]),
        // the cube and the greys
        ("\x1b[0;38;5;16m", [0, 0, 0], bg),
        ("\x1b[38;5;17m", [0, 0, 95], bg),
        ("\x1b[38;5;46m", green, bg),
        ("\x1b[38;5;110;48:5:67m", [135, 175, 215], [95, 135, 175]),
        ("\x1b[38;5;231;48;5;196m", [255, 255, 255], [255, 0, 0]),
        ("\x1b[38;5;232;48;5;255m", [8, 8, 8], [238, 238, 238]),
        ("\x1b[38;5;244;48;5;46m", [128, 128, 128], green),
        // bold does not brighten; bright does, bold or not
        ("\x1b[0;1;31m", red, bg),
        ("\x1b[91m", [241, 76, 76], bg),
        ("\x1b[22m", [241, 76, 76], bg),
        ("\x1b[0;1m", fg, bg),
        // faint goes half way to the ground
        ("\x1b[0;2m", half(fg, bg), bg),
        (
            "\x1b[38;2;200;100;50;48;2;0;20;40m",
            [100, 60, 45],
            [0, 20, 40],
        ),
        ("\x1b[7m", [100, 60, 45], [200, 100, 50]),
        ("\x1b[22m", [0, 20, 40], [200, 100, 50]),
        ("\x1b[27m", [200, 100, 50], [0, 20, 40]),
        ("\x1b[0;7m", bg, fg),
        ("\x1b[31m", bg, red),
        ("\x1b[39;44m", [36, 114, 200], fg),
        // concealed: only the ground is seen
        ("\x1b[0;8;31;44m", [36, 114, 200], [36, 114, 200]),
        ("\x1b[7m", red, red),
        ("\x1b[28m", [36, 114, 200], red),
        // a reset ends all of it, in the middle of the line, in either form
        ("\x1b[0m", fg, bg),
        ("\x1b[1;2;7;8;38;2;1;2;3;48;5;200m", [1, 2, 3], [1, 2, 3]),
        ("\x1b[m", fg, bg),
    ]
}

fn check(screen: &mut Screen, expected: &[(&str, Rgb, Rgb)]) {
    screen.draw(true);
    let clear = screen.term.default_colors().1;
    let listed = screen.listed();
    for (i, &(sgr, ink, ground)) in expected.iter().enumerate() {
        let (row, col) = (i / COLS, i % COLS);
        let (text, back) = listed[i];
        assert_eq!(back.unwrap_or(clear), ground, "listed ground of {sgr:?}");
        // concealed ink is not in the list at all
        assert_eq!(text.unwrap_or(ground), ink, "listed ink of {sgr:?}");
        let half = std::array::from_fn(|i| u8::midpoint(ink[i], ground[i]));
        for (at, colour) in [(GROUND, ground), (INK, ink), (EDGE, half)] {
            let drawn = screen.pixel(row, col, at);
            assert!(
                near(drawn, colour),
                "{sgr:?} {at:?}: {drawn:?}, not {colour:?}"
            );
        }
    }
}

#[test]
fn known_colours_reach_the_last_frame() {
    const FG: Rgb = [196; 3];
    const BG: Rgb = [0; 3];
    const RED: Rgb = [205, 49, 49];
    const GREEN: Rgb = [0, 255, 0];
    let at_first = cells(FG, BG, RED, GREEN);
    let mut screen = Screen::new(COLS, at_first.len().div_ceil(COLS), Theme::default());
    screen.term.advance(b"\x1b[?25l");
    for (sgr, ..) in &at_first {
        screen.term.advance(format!("{sgr}M").as_bytes());
    }
    check(&mut screen, &at_first);
    let first = screen.frame.pixels.clone();

    // what is on the screen follows the palette and the defaults
    let (fg, bg, red, green) = ([17, 34, 51], [230, 220, 210], [1, 2, 3], [70, 80, 90]);
    let changes = [
        (
            "\x1b]4;1;#010203;46;rgb:46/50/5a\x07",
            cells(FG, BG, red, green),
        ),
        ("\x1b]10;#112233\x1b\\", cells(fg, BG, red, green)),
        ("\x1b]11;#e6dcd2\x07", cells(fg, bg, red, green)),
        ("\x1b]104;1\x07", cells(fg, bg, RED, green)),
        ("\x1b]110\x07", cells(FG, bg, RED, green)),
        ("\x1b]104\x07", cells(FG, bg, RED, GREEN)),
        ("\x1b]111\x07", at_first),
    ];
    for (osc, expected) in changes {
        screen.term.advance(osc.as_bytes());
        check(&mut screen, &expected);
    }
    assert!(screen.frame.pixels == first);

    // the cursor's own colour, on a plain cell
    screen.term.advance(b"\x1b[H\x1b[?25h");
    for (osc, colour) in [
        ("", [220; 3]),
        ("\x1b]12;#aabbcc\x07", [170, 187, 204]),
        ("\x1b]112\x07", [220; 3]),
    ] {
        screen.term.advance(osc.as_bytes());
        screen.draw(true);
        assert_eq!(screen.pixel(0, 0, GROUND), colour, "{osc:?}");
        assert_eq!(screen.pixel(0, 0, INK), BG, "{osc:?}");
    }
}

/// The colours a cell may have when it is selected or the cursor comes to it.
fn pens() -> Vec<String> {
    let mut pens: Vec<String> = (0..16)
        .flat_map(|i| {
            [
                format!("38;5;{i}"),
                format!("48;5;{i}"),
                format!("7;38;5;{i}"),
            ]
        })
        .collect();
    for pen in [
        "0",
        "2",
        "7",
        "2;7",
        "30;47",
        "37;44",
        "38;5;244;48;5;242",
        "38;2;120;120;120;48;2;124;124;124",
        "38;2;0;0;0;48;2;126;200;255",
        "38;2;255;255;255;48;2;0;0;128",
    ] {
        pens.push(pen.into());
    }
    pens
}

/// The palettes of a profile, and a scheme's text and ground that are nearly the same.
fn themes() -> Vec<Theme> {
    let scheme = |name: &str| Profile {
        scheme: name.into(),
        ..Default::default()
    };
    let mut themes = vec![Theme::default()];
    themes.extend(PALETTES.map(|name| scheme(name).theme()));
    themes.push(Theme {
        fg: [122; 3],
        bg: [124; 3],
        cursor: [123; 3],
        ..Default::default()
    });
    themes
}

/// What a program changes while a selection and a cursor are shown, each from the state before.
const CHANGES: [&str; 7] = [
    "",
    // a light screen whose cursor is its ground
    "\x1b]10;#000000\x07\x1b]11;#ffffff\x07\x1b]12;#ffffff\x07",
    // the ground is the selection's own accent
    "\x1b]11;#7ec8ff\x07\x1b]12;#7ec8ff\x07",
    // text and ground nearly the same
    "\x1b]10;#404244\x07\x1b]11;#424446\x07\x1b]12;#434343\x07",
    "\x1b]10;#7a7c7a\x07\x1b]11;#7c7a7c\x07\x1b]12;#7b7b7b\x07",
    // and the palette with them
    "\x1b]4;0;#707070;1;#747474;2;#787878;3;#7c7c7c;4;#808080;5;#848484;6;#888888;7;#8c8c8c\x07",
    "\x1b]104\x07\x1b]110\x07\x1b]111\x07\x1b]112\x07",
];

#[test]
fn a_selection_stays_readable_whatever_the_colours_become() {
    let pens = pens();
    for theme in themes() {
        // the same cells twice, the second time selected; concealed text last
        let mut screen = Screen::new(pens.len() + 1, 2, theme.clone());
        for row in 1..=2 {
            screen.term.advance(format!("\x1b[{row}H").as_bytes());
            for pen in &pens {
                screen.term.advance(format!("\x1b[0;{pen}mM").as_bytes());
            }
            screen.term.advance(b"\x1b[0;8mM");
        }
        screen.term.advance(b"\x1b[?25l");
        screen
            .term
            .select_start(Point { line: 1, col: 0 }, SelKind::Lines);
        for change in CHANGES {
            screen.term.advance(change.as_bytes());
            screen.draw(true);
            for (col, pen) in pens.iter().enumerate() {
                let what = format!("{pen} of {theme:?} after {change:?}");
                let [plain, ground] = [0, 1].map(|row| screen.pixel(row, col, GROUND));
                let ink = screen.pixel(1, col, INK);
                let seen = contrast(ground, plain);
                assert!(seen >= 3., "{seen:.2} {ground:?} on {plain:?}: {what}");
                let read = contrast(ink, ground);
                assert!(read >= 3., "{read:.2} {ink:?} in {ground:?}: {what}");
            }
            let hidden = [GROUND, INK].map(|at| screen.pixel(1, pens.len(), at));
            assert_eq!(hidden[0], hidden[1], "a selection shows concealed text");
        }
    }
}

#[test]
fn a_cursor_stays_readable_whatever_the_colours_become() {
    // shape, focus, a point that only the cursor covers
    let shapes = [
        ("\x1b[2 q", true, GROUND),
        ("\x1b[4 q", true, (7, 9)),
        ("\x1b[6 q", true, (0, 1)),
        ("\x1b[2 q", false, (0, 1)),
    ];
    for (theme, pen) in themes()
        .iter()
        .flat_map(|theme| pens().into_iter().map(move |pen| (theme, pen)))
    {
        // the same cell twice, the second time selected
        let mut screen = Screen::new(2, 2, theme.clone());
        for row in 1..=2 {
            let cell = format!("\x1b[{row}H\x1b[0;{pen}mM");
            screen.term.advance(cell.as_bytes());
        }
        screen
            .term
            .select_start(Point { line: 1, col: 0 }, SelKind::Lines);
        for change in CHANGES {
            screen.term.advance(change.as_bytes());
            screen.term.advance(b"\x1b[?25l");
            screen.draw(true);
            let grounds = [0, 1].map(|row| screen.pixel(row, 0, GROUND));
            screen.term.advance(b"\x1b[?25h");
            for (shape, focused, at) in shapes {
                for (row, ground) in grounds.into_iter().enumerate() {
                    let place = format!("{shape}\x1b[{}H", row + 1);
                    screen.term.advance(place.as_bytes());
                    screen.draw(focused);
                    let what = || format!("{shape:?} on {row} {pen} of {theme:?} after {change:?}");
                    let cursor = screen.pixel(row, 0, at);
                    let seen = contrast(cursor, ground);
                    assert!(seen >= 3., "{seen:.2} {cursor:?} on {ground:?}: {}", what());
                    if at == GROUND {
                        let ink = screen.pixel(row, 0, INK);
                        let read = contrast(ink, cursor);
                        assert!(read >= 3., "{read:.2} {ink:?} in {cursor:?}: {}", what());
                    }
                }
            }
        }
    }
}

/// A font that has nothing but the letter `a`, which fills its cell.
struct OnlyA(StandIn);

impl FontSource for OnlyA {
    fn cell(&self) -> CellSize {
        self.0.cell()
    }
    fn set_scale(&mut self, scale: f64) {
        self.0.set_scale(scale);
    }
    fn grid_face(&self) -> ([u8; 32], u32) {
        self.0.grid_face()
    }
    fn source(&mut self, label: &str) -> Option<[u8; 32]> {
        (label == "a").then(|| self.0.source(label)).flatten()
    }
    fn baseline(&self) -> i32 {
        self.0.baseline()
    }
    fn draw(&mut self, label: &str, w: u16, h: u16) -> Option<Vec<u8>> {
        (label == "a").then(|| vec![255; usize::from(w) * usize::from(h)])
    }
    fn describe(&self) -> String {
        "one letter".into()
    }
}

/// Rules: what no font has is one hollow box in the cells it owns, in every cell that holds a sign, and leaves its
/// neighbours alone. A joiner or a selector that conhost gives a cell is no sign. The line still holds the text.
#[test]
fn a_sign_that_no_font_has_is_one_box_in_its_own_cells() {
    // each cell's columns, 0 for one with nothing to see: clustered, by scalars on Linux and in conhost
    let signs: [(&str, [&[usize]; 3]); 9] = [
        ("\u{378}", [&[1], &[1], &[1]]),
        ("\u{f8ff}", [&[1], &[1], &[1]]),
        ("\u{10eeee}", [&[1], &[1], &[1]]),
        ("\u{fffd}", [&[1], &[1], &[1]]),
        ("修", [&[2], &[2], &[2]]),
        ("e\u{301}", [&[1], &[1], &[1, 1]]),
        ("❤\u{fe0f}", [&[2], &[1], &[1, 0]]),
        ("🇺🇸", [&[2], &[1, 1], &[2, 2]]),
        ("👨\u{200d}👩", [&[2], &[2, 2], &[2, 0, 2]]),
    ];
    let look = CellLook {
        cursor_visible: false,
        ..CellLook::LINE_SHELL
    };
    for scale in [0.5, 1., 1.25, 1.5, 3.] {
        for (sign, [clustered, linux, conhost]) in signs {
            for (kind, negotiated, cells) in [
                (TabKind::Program, true, clustered),
                (TabKind::ConptyInbox, true, clustered),
                (TabKind::Program, false, linux),
                (TabKind::ConptyInbox, false, conhost),
            ] {
                // a letter on either side, the second in the last column, and a row to tell the background from
                let cols = 2 + cells.iter().map(|&n| n.max(1)).sum::<usize>();
                let mut t = Term::new(Config {
                    cols,
                    rows: 2,
                    kind,
                    ..Config::default()
                });
                if negotiated {
                    t.advance(b"\x1b[?2027h");
                }
                t.advance(format!("a{sign}a").as_bytes());
                assert_eq!(t.screen_lines()[0], format!("a{sign}a"));
                let mut source =
                    Layered::new(Some(OnlyA(StandIn(scale))), MissingBoxes::new(scale));
                let Frame { pixels, .. } = Frame::draw(&t, look, true, &mut source, scale);
                let CellSize { width, height } = OnlyA(StandIn(scale)).cell();
                let (w, h) = (width as usize, height as usize);
                let (ink, ground) = (pixels[0], pixels[pixels.len() - 1]);
                assert_ne!(ink, ground);
                let mut col = 0;
                for &span in [1].iter().chain(cells).chain(&[1]) {
                    let columns = span.max(1);
                    let wide = columns * w;
                    let mask = match (col, span) {
                        (0, _) => vec![255; wide * h],
                        (_, 0) => vec![0; wide * h],
                        (c, _) if c + 1 == cols => vec![255; wide * h],
                        _ => missing_box(wide as u16, h as u16, missing_line(font_px(scale))),
                    };
                    assert!(span == 0 || mask.contains(&255), "{sign} {scale}: no box");
                    for (i, &m) in mask.iter().enumerate() {
                        let at = i / wide * cols * w + col * w + i % wide;
                        let want = if m == 255 { ink } else { ground };
                        assert_eq!(
                            pixels[at], want,
                            "{sign} {kind:?} 2027={negotiated} scale {scale} column {col}"
                        );
                    }
                    col += columns;
                }
            }
        }
    }
}
