//! Each picture goes through the production terminal, console and panel pipeline.
mod compare;
mod frames;
mod glass;
mod layout;
mod popups;
mod questions;
mod scene;
mod tabs;
mod tube;
mod viewport;
use super::console_fixture::{TestConsole, term};
use compare::golden;
use std::fmt::Write;
use xiu_core::grid::cell_origin;
use xiu_draw::{HeadlessDevice, headless_device};
use xiu_term::Term;

const WHITE: [u8; 4] = [255; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];

fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = (y as usize * width as usize + x as usize) * 4;
    pixels[i..i + 4].try_into().unwrap()
}

struct Picture<'a> {
    scene: &'a TestConsole,
    pixels: Vec<u8>,
}

impl Picture<'_> {
    fn at(&self, col: usize, row: usize, dx: u32, dy: u32) -> [u8; 4] {
        let (x, y) = cell_origin(
            row,
            col,
            self.scene.painter.cell(),
            self.scene.painter.margins(),
        );
        pixel(&self.pixels, self.scene.size.0, x + dx, y + dy)
    }
    fn probe(&self, col: usize, row: usize, dx: u32, dy: u32, expected: [u8; 4]) {
        assert_eq!(
            self.at(col, row, dx, dy),
            expected,
            "cell ({col}, {row}), pixel ({dx}, {dy})"
        );
    }
    fn compare(&self, gpu: &HeadlessDevice, name: &str) {
        golden(gpu, name, self.scene.size, &self.pixels);
    }
}

fn draw(gpu: &HeadlessDevice, term: &Term, scale: f64) -> TestConsole {
    let mut scene = TestConsole::new(gpu, term, scale, 5 * 512 * 512);
    scene.paint(gpu, term);
    scene
}

fn advance_at(term: &mut Term, row: usize, text: &str) {
    term.advance(format!("\x1b[{};1H{text}", row + 1).as_bytes());
}

fn matrix(term: &mut Term, start: u32, count: usize, first_row: usize) {
    for i in (0..count).step_by(16) {
        let chars: String = (i..i + 16)
            .map(|j| char::from_u32(start + j as u32).unwrap())
            .collect();
        advance_at(term, first_row + i / 16, &chars);
    }
}

fn builtin_term(cols: usize, rows: usize) -> Term {
    let mut grid = term(cols, rows);
    grid.advance(b"\x1b[?25l\x1b[38;2;255;255;255;48;2;0;0;0m");
    grid
}

pub(crate) fn known_grid() -> Term {
    let mut grid = term(16, 4);
    let (mut backgrounds, mut foregrounds) = (String::new(), String::new());
    for colour in 0..16 {
        write!(backgrounds, "\x1b[48;5;{colour}m ").unwrap();
        write!(foregrounds, "\x1b[38;5;{colour}mA").unwrap();
    }
    advance_at(&mut grid, 0, &backgrounds);
    advance_at(&mut grid, 1, &format!("\x1b[0m{foregrounds}"));
    advance_at(
        &mut grid,
        2,
        concat!(
            "\x1b[0mA\x1b[1mA\x1b[0;3mA\x1b[1;3mA",
            "\x1b[0;38;2;113;227;67;48;2;24;96;134mAT",
            "\x1b[0m修\x1b[7mI\x1b[0mQ"
        ),
    );
    let mut decorations = String::new();
    for style in 1..=5 {
        write!(decorations, "\x1b[4:{style};58;2;222;123;17m ").unwrap();
    }
    advance_at(&mut grid, 3, &format!("{decorations}\x1b[0;9m \x1b[0;53m "));
    grid.advance(b"\x1b[3;10H\x1b[2 q");
    grid
}

#[test]
fn console_grid() {
    let Some(gpu) = headless_device() else { return };
    let grid = known_grid();
    let scene = draw(&gpu, &grid, 1.);
    for (is_console, name) in [(true, "console-grid-texture"), (false, "console-grid")] {
        let pic = Picture {
            scene: &scene,
            pixels: scene.pixels(&gpu, is_console),
        };
        let clear = if is_console { [0; 4] } else { BLACK };
        assert_eq!(pixel(&pic.pixels, scene.size.0, 0, 0), clear);
        for i in 0..16 {
            let [r, g, b] = grid.palette(i as u8);
            for row in [0, 1] {
                pic.probe(i, row, 5, 7, [r, g, b, 255]);
            }
        }
        let fg = [196, 196, 196, 255];
        for face in 0..4 {
            for bit in 0..2 {
                pic.probe(
                    face,
                    2,
                    bit + 1,
                    2,
                    if face & (1 << bit) != 0 { fg } else { clear },
                );
            }
        }
        pic.probe(4, 2, 5, 7, [113, 227, 67, 255]);
        pic.probe(5, 2, 0, 0, [24, 96, 134, 255]);
        pic.probe(7, 2, 0, 7, fg); // the centre of the double-width bitmap
        pic.probe(8, 2, 0, 0, fg); // inverse background
        pic.probe(9, 2, 0, 0, [220, 220, 220, 255]); // block cursor
        pic.probe(9, 2, 5, 7, BLACK); // the cursor's inverted glyph
        let underline = [222, 123, 17, 255];
        for (col, dx, dy) in [
            (0, 5, 13),
            (1, 5, 11),
            (1, 5, 13),
            (2, 0, 12),
            (2, 2, 13),
            (3, 0, 13),
            (4, 0, 13),
        ] {
            pic.probe(col, 3, dx, dy, underline);
        }
        pic.probe(3, 3, 1, 13, clear);
        pic.probe(4, 3, 3, 13, clear);
        pic.probe(5, 3, 2, 7, fg);
        pic.probe(6, 3, 2, 0, fg);
        pic.compare(&gpu, name);
    }
}

fn box_grid(scale: f64, name: &str) {
    let Some(gpu) = headless_device() else { return };
    let mut grid = builtin_term(16, 12);
    matrix(&mut grid, 0x2500, 128, 0);
    for (j, line) in ["┌────┐", "│╭──╮│", "│╰──╯│", "└────┘"]
        .into_iter()
        .enumerate()
    {
        advance_at(&mut grid, 8 + j, line);
    }
    let scene = draw(&gpu, &grid, scale);
    let pic = Picture {
        scene: &scene,
        pixels: scene.pixels(&gpu, false),
    };
    let cell = scene.painter.cell();
    // The two horizontal edges at each join must share the complete band, with the
    // expected number of fully covered pixels; likewise where the left-hand verticals join.
    let mut h = 0;
    for y in 0..cell.height {
        let left = pic.at(0, 8, cell.width - 1, y);
        pic.probe(1, 8, 0, y, left);
        assert!(left == WHITE || left == BLACK);
        h += usize::from(left == WHITE);
    }
    let mut v = 0;
    for x in 0..cell.width {
        let top = pic.at(0, 8, x, cell.height - 1);
        pic.probe(0, 9, x, 0, top);
        assert!(top == WHITE || top == BLACK);
        v += usize::from(top == WHITE);
    }
    assert_eq!((h, v), (scale.round() as usize, scale.round() as usize));
    pic.compare(&gpu, name);
}

#[test]
fn builtin_box() {
    box_grid(1., "builtin-box");
}
#[test]
fn builtin_box_fractional() {
    box_grid(1.5, "builtin-box-1.5");
}

#[test]
fn builtin_blocks_braille() {
    let Some(gpu) = headless_device() else { return };
    let mut grid = builtin_term(16, 18);
    matrix(&mut grid, 0x2580, 32, 0);
    matrix(&mut grid, 0x2800, 256, 2);
    let scene = draw(&gpu, &grid, 1.);
    let pic = Picture {
        scene: &scene,
        pixels: scene.pixels(&gpu, false),
    };
    for (col, top, bottom) in [(0, WHITE, BLACK), (4, BLACK, WHITE)] {
        pic.probe(col, 0, 5, 6, top);
        pic.probe(col, 0, 5, 7, bottom);
    }
    let centres = [
        (2, 1),
        (2, 5),
        (2, 8),
        (7, 1),
        (7, 5),
        (7, 8),
        (2, 12),
        (7, 12),
    ];
    for mask in 0..256 {
        for (bit, (x, y)) in centres.into_iter().enumerate() {
            pic.probe(
                mask % 16,
                2 + mask / 16,
                x,
                y,
                if mask & (1 << bit) != 0 { WHITE } else { BLACK },
            );
        }
        pic.probe(mask % 16, 2 + mask / 16, 0, 7, BLACK);
        pic.probe(mask % 16, 2 + mask / 16, 5, 7, BLACK);
    }
    pic.compare(&gpu, "builtin-blocks-braille");
}

#[test]
fn builtin_powerline() {
    let Some(gpu) = headless_device() else { return };
    let mut grid = builtin_term(33, 1);
    let segments = [[249u8, 168, 37], [27, 94, 172], [239, 108, 131]];
    let mut line = String::new();
    for i in 0..16 {
        let [r, g, b] = segments[i % 3];
        let [u, v, w] = segments[(i + 1) % 3];
        let ch = char::from_u32(0xe0b0 + i as u32).unwrap();
        write!(
            line,
            "\x1b[48;2;{r};{g};{b}m \x1b[38;2;{r};{g};{b};48;2;{u};{v};{w}m{ch}"
        )
        .unwrap();
    }
    line.push(' ');
    advance_at(&mut grid, 0, &line);
    let scene = draw(&gpu, &grid, 1.);
    let pic = Picture {
        scene: &scene,
        pixels: scene.pixels(&gpu, false),
    };
    for (i, leftward) in [(0, false), (2, true)] {
        let [r, g, b] = segments[i % 3];
        let [u, v, w] = segments[(i + 1) % 3];
        let fg = [r, g, b, 255];
        let bg = [u, v, w, 255];
        pic.probe(2 * i, 0, 9, 7, fg);
        pic.probe(2 * i + 1, 0, if leftward { 9 } else { 0 }, 7, fg);
        pic.probe(2 * i + 1, 0, if leftward { 0 } else { 9 }, 1, bg);
        pic.probe(2 * i + 2, 0, 0, 7, bg);
    }
    pic.compare(&gpu, "builtin-powerline");
}
