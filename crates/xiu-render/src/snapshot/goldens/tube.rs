//! The text switched on and off as an old tube television does it, drawn through the production
//! console and panel: each moment asked for by its time, none waited for.
use super::*;
use crate::CellLook;
use crate::paint::Painter;
use crate::snapshot::{FORMAT, read_pixels, snapshot_texture};
use crate::tube::{BEAM, LINE_PX, OPEN, PICTURE_BY};
use xiu_core::controls::Chrome;
use xiu_core::overlay::{Beam, Moment, TUBE_OFF_MS, TUBE_ON_MS, Tube};

mod beam;

/// A shell's text of uneven density: long and short lines, some colours, the cursor.
fn shell_text() -> Term {
    let mut text = term(48, 12);
    for (row, line) in [
        "\x1b[38;5;10mada@box\x1b[0m:\x1b[38;5;12m~/work\x1b[0m$ ls -l",
        "total 24",
        "-rw-r--r-- 1 ada ada  1204 Dec 24 09:12 notes.md",
        "-rwxr-xr-x 1 ada ada  8840 Dec 24 09:10 \x1b[38;5;10mbuild\x1b[0m",
        "drwxr-xr-x 2 ada ada  4096 Dec 23 17:41 \x1b[38;5;12msrc\x1b[0m",
        "\x1b[38;5;10mada@box\x1b[0m:\x1b[38;5;12m~/work\x1b[0m$ ./build",
        "\x1b[38;5;11mwarning\x1b[0m: 2 files changed",
        "done",
        "\x1b[38;5;10mada@box\x1b[0m:\x1b[38;5;12m~/work\x1b[0m$ ",
    ]
    .iter()
    .enumerate()
    {
        advance_at(&mut text, row, line);
    }
    text
}

/// The frame at a level with a steady beam; none: at rest.
fn frame(
    scene: &mut TestConsole,
    gpu: &HeadlessDevice,
    text: &Term,
    level: Option<f64>,
) -> Vec<u8> {
    drawn(scene, gpu, text, level.map(Moment::from))
}

/// The frame at a moment: its level, and the beam where the circuits have it.
fn drawn(
    scene: &mut TestConsole,
    gpu: &HeadlessDevice,
    text: &Term,
    moment: Option<Moment>,
) -> Vec<u8> {
    scene.painter.set_tube(moment);
    scene.paint(gpu, text);
    scene.pixels(gpu, false)
}

/// The still pictures at both ends: the text shown, and nothing of it (an empty grid, as a
/// hidden overlay gives).
struct Ends {
    scene: TestConsole,
    text: Term,
    shown: Vec<u8>,
    hidden: Vec<u8>,
}

impl Ends {
    fn new(gpu: &HeadlessDevice) -> Self {
        Self::of(gpu, shell_text())
    }

    /// Of `text`, 48 columns and 12 rows of it.
    fn of(gpu: &HeadlessDevice, text: Term) -> Self {
        let mut empty = term(48, 12);
        empty.advance(b"\x1b[?25l");
        let hidden = draw(gpu, &empty, 1.).pixels(gpu, false);
        let mut scene = TestConsole::new(gpu, &text, 1., 5 * 512 * 512);
        let shown = frame(&mut scene, gpu, &text, None);
        assert!(shown != hidden);
        Self {
            scene,
            text,
            shown,
            hidden,
        }
    }

    /// The picture at `level` (a moment of a switch: the beam is where the circuits have it)
    /// while it moves, else the still one.
    fn at(&mut self, gpu: &HeadlessDevice, level: Option<Moment>, shown: bool) -> Vec<u8> {
        match level {
            Some(level) => drawn(&mut self.scene, gpu, &self.text, Some(level)),
            None if shown => self.shown.clone(),
            None => self.hidden.clone(),
        }
    }
}

#[test]
fn tube_moments() {
    let Some(gpu) = headless_device() else { return };
    let mut ends = Ends::new(&gpu);
    let size = ends.scene.size;
    for (name, on, ms) in [("on", true, TUBE_ON_MS), ("off", false, TUBE_OFF_MS)] {
        for percent in [0, 15, 30, 50, 75, 100] {
            let mut tube = Tube::new(!on);
            let start = tube.follow(on, 0, true);
            let from = start.map(|moment| moment.level);
            assert_eq!(from, Some(if on { 0.0 } else { 1.0 }));
            let level = tube.follow(on, ms * percent / 100, true);
            let pixels = ends.at(&gpu, level, on);
            match percent {
                // The first moment is the picture it starts from, drawn by the pass itself.
                0 if on => assert!(pixels == ends.hidden, "on starts from nothing"),
                0 => assert!(pixels == ends.shown, "off starts from the still picture"),
                // The last one is at rest: no pass, the still picture pixel for pixel.
                100 => assert_eq!(level, None),
                _ => assert!(
                    pixels != ends.shown && pixels != ends.hidden,
                    "{name} {percent}"
                ),
            }
            golden(&gpu, &format!("tube-{name}-{percent:03}"), size, &pixels);
        }
    }
    // the same level is the same picture again: nothing depends on the way there, and
    // nothing in it is random
    let half = frame(&mut ends.scene, &gpu, &ends.text, Some(0.5));
    frame(&mut ends.scene, &gpu, &ends.text, Some(0.2));
    assert!(half == frame(&mut ends.scene, &gpu, &ends.text, Some(0.5)));
}

#[test]
fn at_rest_no_pass_of_the_switch_is_drawn_and_none_is_made() {
    let Some(gpu) = headless_device() else { return };
    let text = shell_text();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    let still = frame(&mut scene, &gpu, &text, None);
    assert_eq!(
        scene.painter.recorded.passes,
        ["console", "background", "panel"]
    );
    assert!(!scene.painter.tube_made(), "made before the first switch");
    // While it moves the columns are added up into one row, and the lit area is drawn in the
    // panel's pass, in the panel's place.
    // (the rows are given once more at a switch's start, as shapes too; at this level only the
    // line of light is there, and no letters are drawn)
    let moving = frame(&mut scene, &gpu, &text, Some(0.3));
    assert_eq!(
        scene.painter.recorded.passes,
        ["console", "background", "columns", "tube"]
    );
    assert!(scene.painter.tube_made());
    assert!(moving != still);
    // Once the picture itself is lit its letters are drawn pressed, from their shapes; open, it
    // is the still picture again.
    frame(&mut scene, &gpu, &text, Some(0.8));
    assert_eq!(
        scene.painter.recorded.passes,
        ["background", "letters", "columns", "tube"]
    );
    frame(&mut scene, &gpu, &text, Some(OPEN));
    assert_eq!(
        scene.painter.recorded.passes,
        ["background", "columns", "tube"]
    );
    // At rest again: the panel as ever, the same pixels as before the switch.
    let after = frame(&mut scene, &gpu, &text, None);
    assert_eq!(scene.painter.recorded.passes, ["background", "panel"]);
    assert!(after == still, "the still picture differs after a switch");
    // The clear picture is the still one, whoever asks for it: the panel, no pass of the switch.
    let clear = frame(&mut scene, &gpu, &text, Some(1.0));
    assert_eq!(scene.painter.recorded.passes, ["background", "panel"]);
    assert!(clear == still);
}

/// What was made ready beside the frames is what the first switch is drawn with, and changes no pixel of it.
#[test]
fn a_switch_takes_what_was_made_ready_for_it_and_looks_the_same() {
    let Some(gpu) = headless_device() else { return };
    let text = shell_text();
    let switch = |ready: bool| {
        let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
        if ready {
            scene.painter.make_tube_ready(&gpu.device);
        }
        frame(&mut scene, &gpu, &text, None);
        assert!(!scene.painter.tube_made());
        assert_eq!(scene.painter.tube_waits(), ready, "at rest nothing asks");
        let moments = [0.3, 0.8].map(|level| frame(&mut scene, &gpu, &text, Some(level)));
        assert!(scene.painter.tube_made() && !scene.painter.tube_waits());
        // Once there is a pass, nothing more is made ready.
        scene.painter.make_tube_ready(&gpu.device);
        assert!(!scene.painter.tube_waits());
        moments
    };
    assert!(switch(true) == switch(false));
}

#[test]
fn over_a_page_the_text_is_drawn_after_it_and_covers_it_only_where_it_is_lit() {
    let Some(gpu) = headless_device() else { return };
    let text = shell_text();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    scene.painter.tube_over_page = true;
    // half-way open: the painter leaves the text out of its own frame
    let before = frame(&mut scene, &gpu, &text, Some(0.6));
    assert_eq!(
        scene.painter.recorded.passes,
        ["console", "background", "letters", "columns"]
    );
    let top = scene.painter.margins().top as usize * scene.size.0 as usize;
    assert!(before.as_chunks::<4>().0[top..].iter().all(|p| *p == BLACK));
    // the page's own commands: here all of it one blue
    let blue = [0, 0, 255, 255];
    let target = scene.target.create_view(&Default::default());
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLUE),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    gpu.queue.submit([encoder.finish()]);
    scene
        .painter
        .tube_after_page(&gpu.device, &gpu.queue, &target);
    assert_eq!(
        scene.painter.recorded.passes,
        ["console", "background", "letters", "columns", "tube"]
    );
    let pixels = scene.pixels(&gpu, false);
    let (w, h) = scene.size;
    // around the lit area the page, in it the terminal's own ground and its text
    for (x, y) in [(2, 2), (w - 3, 2), (2, h - 3), (w - 3, h - 3), (w / 2, 3)] {
        assert_eq!(pixel(&pixels, w, x, y), blue, "{x},{y}");
    }
    let look = crate::tube::Look::at(0.6, scene.size, 1.);
    let (lit_w, lit_h) = (
        (look.half.0 * f64::from(w)) as u32,
        (look.half.1 * f64::from(h)) as u32,
    );
    assert!(lit_w > 20 && lit_h > 8, "{look:?}");
    let mut text_seen = false;
    for y in h / 2 - lit_h + 2..h / 2 + lit_h - 2 {
        for x in w / 2 - lit_w + 2..w / 2 + lit_w - 2 {
            let p = pixel(&pixels, w, x, y);
            // the page's blue alone, or mixed in: more blue than any colour of the text has
            // beside its red
            assert!(
                p[2] < 80 || u16::from(p[0].max(p[1])) * 4 > u16::from(p[2]),
                "the page shows through at {x},{y}: {p:?}"
            );
            text_seen |= p[0] > 60;
        }
    }
    assert!(text_seen, "the text is in the lit area");
    // at rest nothing of it is drawn after the page
    frame(&mut scene, &gpu, &text, None);
    scene
        .painter
        .tube_after_page(&gpu.device, &gpu.queue, &target);
    assert_eq!(scene.painter.recorded.passes, ["background", "panel"]);
}

/// The first moment of going off is the clear picture, with the overlay hidden already: the page would flash there if
/// it were drawn. Then it is seen around the text, where it was, whatever size the letters of the text have.
#[cfg(feature = "page")]
#[test]
fn a_page_neither_flashes_nor_moves_while_the_text_goes_off_and_comes_on() {
    let Some(gpu) = headless_device() else { return };
    let text = shell_text();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    let painter = &mut scene.painter;
    painter.set_tab_bars(true);
    // The page alone, then the console in front of it with another look, which leaves another room.
    painter.place_page(false);
    let room = painter.page_room();
    let large = xiu_core::grid::Console {
        style: xiu_core::grid::ConsoleStyle {
            padding: 60,
            ..Default::default()
        },
        ..Default::default()
    };
    assert!(painter.set_console(&large));
    painter.place_page(true);
    assert!(painter.text_covers(true) && painter.page_room() != room);
    for (level, covers) in [(1.0, true), (0.9, false), (0.0, false)] {
        painter.set_tube(Some(Moment::from(level)));
        painter.place_page(false);
        assert_eq!(painter.text_covers(false), covers, "off, {level}");
        assert_eq!(painter.page_room(), room, "off, {level}");
    }
    painter.set_console(&Default::default());
    painter.set_tube(None);
    painter.place_page(false);
    assert!(!painter.text_covers(false) && painter.page_room() == room);
    painter.set_console(&large);
    for level in [0.0, 0.9] {
        painter.set_tube(Some(Moment::from(level)));
        painter.place_page(true);
        assert!(!painter.text_covers(true) && painter.page_room() == room);
    }
    // A row that goes elsewhere takes the page with it.
    painter.set_row_at(xiu_core::controls::RowAt::Top);
    assert_ne!(painter.page_room(), room);
}

/// The relative luminance of an sRGB pixel, 0 to 1.
fn luminance(pixel: &[u8]) -> f64 {
    let linear = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(pixel[0]) + 0.7152 * linear(pixel[1]) + 0.0722 * linear(pixel[2])
}

#[test]
fn the_line_is_brighter_where_the_picture_is_denser_in_five_clear_steps() {
    let Some(gpu) = headless_device() else { return };
    // Five stretches of columns with 0, 1, 5, 20 and 40 lit rows (white cells), the lit rows
    // spread over the height.
    let lit = [0usize, 1, 5, 20, 40];
    let mut text = term(50, 40);
    for row in 0..40 {
        let mut line = String::new();
        for count in lit {
            // every (40 / count)th row of this stretch is lit
            let on = count != 0 && row % (40 / count) == 0 && row / (40 / count) < count;
            line += if on {
                "\x1b[48;2;255;255;255m      \x1b[0m    "
            } else {
                "          "
            };
        }
        advance_at(&mut text, row, &line);
    }
    text.advance(b"\x1b[?25l");
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    // A fifth of the way open: a thin line a fifth of the tab wide.
    let level = BEAM + 0.2 * (OPEN - BEAM);
    let pixels = frame(&mut scene, &gpu, &text, Some(level));
    let (w, h) = scene.size;
    let look = crate::tube::Look::at(level, scene.size, 1.);
    assert!(look.half.1 * f64::from(h) < 6.0, "a thin line: {look:?}");
    // Where the middle of each stretch is drawn: the picture is pressed into the lit width.
    let cell = scene.painter.cell().width;
    let left = scene.painter.margins().left;
    let mut steps = Vec::new();
    for i in 0..lit.len() as u32 {
        let source = f64::from(left + (i * 10 + 3) * cell);
        let x = f64::from(w) / 2. + (source - f64::from(w) / 2.) * 2. * look.half.0;
        // the light of the line there: over its whole thickness
        let light: f64 = (h / 2 - 8..h / 2 + 8)
            .map(|y| luminance(&pixel(&pixels, w, x.round() as u32, y)))
            .sum();
        steps.push(light);
    }
    eprintln!("the line's light over 0, 1, 5, 20 and 40 lit rows: {steps:?}");
    for pair in steps.windows(2) {
        assert!(
            pair[1] > pair[0] * 1.25 && pair[1] > pair[0] + 0.05,
            "no clear step: {steps:?}"
        );
    }
    // the densest is still not flat white, the empty stretch only the dim ground
    let middle = f64::from(w) / 2.;
    let x = middle + (f64::from(left + 43 * cell) - middle) * 2. * look.half.0;
    let densest = pixel(&pixels, w, x.round() as u32, h / 2);
    assert!(densest[0] < 250 && densest[0] > 150, "{densest:?}");
    let x = middle + (f64::from(left + 3 * cell) - middle) * 2. * look.half.0;
    let ground = pixel(&pixels, w, x.round() as u32, h / 2);
    assert!(ground[0] > 8 && ground[0] < 60, "{ground:?}");
    assert_eq!((ground[0], ground[1]), (ground[1], ground[2]), "{ground:?}");
}

#[test]
fn the_letters_are_squeezed_and_stretched_smoothly_no_stroke_drops_out() {
    let Some(gpu) = headless_device() else { return };
    let mut ends = Ends::new(&gpu);
    // From where the picture alone is lit (a third of the height) to where it is nearly open
    // (the last rows coming apart is where it gets sharp), in 150 small steps: the letters'
    // strokes, many of them one pixel thin, are pressed into fewer pixels than they have. Each
    // pixel takes the mean of all that falls on it, so the light of the whole changes evenly; a
    // stroke that dropped out, or came back, would show as a step that differs from the steps
    // beside it.
    let line = LINE_PX / f64::from(ends.scene.size.1);
    let third = (PICTURE_BY * 0.5 / line).ln() / (0.5 / line).ln();
    let from = BEAM + (OPEN - BEAM) * third + 0.001;
    let light: Vec<f64> = (0..=150)
        .map(|i| from + (OPEN - 0.01 - from) * f64::from(i) / 150.0)
        .map(|level| {
            let pixels = frame(&mut ends.scene, &gpu, &ends.text, Some(level));
            let p = pixels.as_chunks::<4>().0;
            p.iter().map(|p| luminance(p)).sum::<f64>()
        })
        .collect();
    let steps: Vec<f64> = light.windows(2).map(|w| w[1] - w[0]).collect();
    let mean = light.iter().sum::<f64>() / light.len() as f64;
    let roughest = steps
        .windows(2)
        .map(|s| (s[1] - s[0]).abs())
        .fold(0.0, f64::max);
    eprintln!(
        "the letters' light from {:.1} to {:.1}: no step differs from the next by more than \
         {roughest:.2}, {:.4} of the mean light",
        light[0],
        light[150],
        roughest / mean
    );
    assert!(light[150] > 2.0 * light[0], "it opens: more light");
    // Measured: 0.02 of the mean light with the mean over all that falls on a pixel, 0.2 with
    // the nearest row alone (strokes drop out and come back).
    assert!(
        roughest < 0.04 * mean,
        "a step differs from the next by {roughest}, the mean light is {mean}"
    );
}

/// A scene of peaks: letters of one shape, which have an outline or only its bitmap.
fn peaks(gpu: &HeadlessDevice, text: &Term, outlines: bool) -> TestConsole {
    let cache = xiu_glyphs::GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let source = crate::letters::tests::Peaks::source(outlines);
    TestConsole::with_glyphs(gpu, text, 1., cache, source, Default::default())
}

/// The mean and the most two pictures differ, in levels of 255.
fn differ(a: &[u8], b: &[u8]) -> (f64, u8) {
    let sum: u64 = a
        .iter()
        .zip(b)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    let most = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
    (sum as f64 / a.len() as f64, most.unwrap())
}

#[test]
fn a_letter_with_an_outline_is_drawn_from_it_while_the_picture_is_pressed_and_only_then() {
    let Some(gpu) = headless_device() else { return };
    let text = shell_text();
    let [mut shapes, mut bitmaps] = [true, false].map(|outlines| peaks(&gpu, &text, outlines));
    let mut both = |level| {
        let a = frame(&mut shapes, &gpu, &text, level);
        let b = frame(&mut bitmaps, &gpu, &text, level);
        differ(&a, &b)
    };
    for still in [None, Some(OPEN), None] {
        assert_eq!(
            both(still),
            (0., 0),
            "{still:?}: the still text is its bitmaps"
        );
    }
    let (mean, most) = both(Some(0.8));
    eprintln!("pressed, the shapes differ from resized bitmaps by {mean:.3}, at most {most}");
    assert!(most > 8, "{most}");
    // after a moment that is open, where there is no pressed picture, it is shown again
    for open in [None, Some(OPEN)] {
        frame(&mut shapes, &gpu, &text, open);
        let again = frame(&mut shapes, &gpu, &text, Some(0.8));
        let fresh = frame(&mut peaks(&gpu, &text, true), &gpu, &text, Some(0.8));
        assert_eq!(differ(&again, &fresh), (0., 0), "{open:?}");
    }
}

#[test]
fn from_the_still_picture_to_the_shapes_nothing_jumps() {
    let Some(gpu) = headless_device() else { return };
    let text = shell_text();
    // The last of the opening in even steps, onto the open picture, all the way over which the
    // shapes take over (a pixel stands for half as much again at its start): no step is much
    // further than the pressing itself makes it. On a flat tab, and on a panel moved closer,
    // whose picture has more pixels than the tab.
    let mut closer = xiu_core::scene::Scene::default();
    closer.input(
        xiu_core::scene::Input::Wheel(2.),
        xiu_core::scene::Chord::Ctrl,
        false,
    );
    for pose in [xiu_core::scene::Pose::FLAT, closer.pose()] {
        let mut scene = peaks(&gpu, &text, true);
        scene.painter.set_scene(pose, true);
        let mut last: Option<Vec<u8>> = None;
        let mut steps = Vec::new();
        for i in 0..=320 {
            let level = OPEN - 0.0002 * f64::from(320 - i);
            let pixels = frame(&mut scene, &gpu, &text, Some(level));
            if let Some(last) = &last {
                steps.push(differ(&pixels, last).0);
            }
            last = Some(pixels);
        }
        let look = crate::tube::Look::at(OPEN - 0.064, scene.size, 1.);
        assert!(4. * look.half.0 * look.half.1 < 1. / 1.5, "{look:?}");
        let raster = scene.painter.console_texture().width();
        assert_eq!(raster > scene.size.0, pose != xiu_core::scene::Pose::FLAT);
        let mean = steps.iter().sum::<f64>() / steps.len() as f64;
        let most = steps.iter().copied().fold(0., f64::max);
        eprintln!(
            "steps up to {most:.3} levels, {mean:.3} in the mean, the last {:.3}",
            steps[319]
        );
        assert!(most < 3. * mean && most < 2., "{steps:?}");
    }
}

#[test]
fn text_that_changes_or_scrolls_while_it_is_switched_is_drawn_as_it_is() {
    let Some(gpu) = headless_device() else { return };
    let mut text = shell_text();
    let mut scene = peaks(&gpu, &text, true);
    frame(&mut scene, &gpu, &text, Some(0.8));
    for change in [
        "\x1b[3;5Hchanged \x1b[41mrow\x1b[0m",
        "\x1b[12;1Hlast\r\n\r\nscrolled",
    ] {
        text.advance(change.as_bytes());
        let after = frame(&mut scene, &gpu, &text, Some(0.8));
        let fresh = frame(&mut peaks(&gpu, &text, true), &gpu, &text, Some(0.8));
        assert!(
            after == fresh,
            "{change:?}: the switch draws the text before it"
        );
    }
}

/// What a run of frames did to the brightness.
struct Measured {
    /// Each frame's mean luminance.
    mean: Vec<f64>,
    /// The largest share of a frame that was white (every channel from 250).
    white: f64,
    /// The share of the window whose luminance changed by a tenth of full or more at any time
    /// in the run: only there a flash can be.
    flashing: f64,
    /// The largest mean change of a pixel from one frame to the next, in levels of 255.
    step: f64,
}

impl Measured {
    /// How often the mean brightness rose and how often it fell, not counting changes under
    /// 0.002 of full luminance.
    fn rises_and_falls(&self) -> (usize, usize) {
        const NOISE: f64 = 0.002;
        let (mut rises, mut falls) = (0, 0);
        let mut turn = self.mean[0];
        let mut up = None;
        for &m in &self.mean[1..] {
            match up {
                Some(true) if m > turn => turn = m,
                Some(false) if m < turn => turn = m,
                Some(true) | None if m < turn - NOISE => {
                    falls += 1;
                    up = Some(false);
                    turn = m;
                }
                Some(false) | None if m > turn + NOISE => {
                    rises += 1;
                    up = Some(true);
                    turn = m;
                }
                _ => {}
            }
        }
        (rises, falls)
    }
}

/// Draws a run at 60 frames a second: the overlay starts as `first` and is switched at each of
/// `presses` (milliseconds); the run ends when it has come to rest after the last.
fn run(gpu: &HeadlessDevice, ends: &mut Ends, first: bool, presses: &[u64]) -> Measured {
    let mut tube = Tube::new(first);
    let mut measured = Measured {
        mean: Vec::new(),
        white: 0.0,
        flashing: 0.0,
        step: 0.0,
    };
    let (mut lowest, mut highest, mut last): (Vec<f64>, Vec<f64>, Vec<u8>) = Default::default();
    let end = presses.last().copied().unwrap_or(0) + TUBE_ON_MS.max(TUBE_OFF_MS) + 50;
    for frame in 0.. {
        let now = frame * 1000 / 60;
        if now > end {
            break;
        }
        let shown = first ^ (presses.iter().filter(|&&at| at <= now).count() % 2 == 1);
        let level = tube.follow(shown, now, true);
        let pixels = ends.at(gpu, level, shown);
        let lum: Vec<f64> = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| luminance(p))
            .collect();
        let n = lum.len() as f64;
        measured.mean.push(lum.iter().sum::<f64>() / n);
        let white = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[..3].iter().all(|&c| c >= 250))
            .count();
        measured.white = measured.white.max(white as f64 / n);
        if last.is_empty() {
            (lowest, highest) = (lum.clone(), lum);
        } else {
            let moved: u64 = pixels
                .iter()
                .zip(&last)
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum();
            measured.step = measured.step.max(moved as f64 / (3.0 * n));
            for ((low, high), l) in lowest.iter_mut().zip(&mut highest).zip(lum) {
                *low = low.min(l);
                *high = high.max(l);
            }
        }
        last = pixels;
    }
    let flashing = lowest
        .iter()
        .zip(&highest)
        .filter(|(low, high)| *high - *low >= 0.1)
        .count();
    measured.flashing = flashing as f64 / lowest.len() as f64;
    assert!(!tube.moving(), "the run ends at rest");
    measured
}

#[test]
fn a_switch_brightens_once_and_dims_once_and_is_never_a_flash() {
    let Some(gpu) = headless_device() else { return };
    let mut ends = Ends::new(&gpu);
    let on = run(&gpu, &mut ends, false, &[0]);
    let off = run(&gpu, &mut ends, true, &[0]);
    let highest = |m: &Measured| m.mean.iter().copied().fold(0.0, f64::max);
    for (name, m) in [("on", &on), ("off", &off)] {
        eprintln!(
            "{name}: {} frames, white {:.4}, flashing {:.4}, step {:.2}, mean up to {:.4}",
            m.mean.len(),
            m.white,
            m.flashing,
            m.step,
            highest(m),
        );
        // one rise and one fall at most: on rises to the picture (a little past it, then
        // back), off falls to the dark (after a small rise where the picture brightens)
        let (rises, falls) = m.rises_and_falls();
        assert!(rises <= 1 && falls <= 1, "{name}: {:?}", m.mean);
        assert_eq!(if name == "on" { rises } else { falls }, 1, "{name}");
        assert!(m.white <= 0.25, "{name}: white over {}", m.white);
        assert!(m.flashing < 0.25, "{name}: {}", m.flashing);
    }
    // on ends at the still picture's brightness, off at the dark one's
    let mean = |pixels: &[u8]| {
        let p = pixels.as_chunks::<4>().0;
        p.iter().map(|p| luminance(p)).sum::<f64>() / p.len() as f64
    };
    assert_eq!(*on.mean.last().unwrap(), mean(&ends.shown));
    assert_eq!(*off.mean.last().unwrap(), mean(&ends.hidden));
    assert!(
        highest(&on) > mean(&ends.shown),
        "a little too bright before it settles"
    );

    // Pressed again and again: every 250 ms, every 90 ms, and at every second frame, for two
    // seconds each. Never more rises or falls than switches, never a quarter of the window
    // white or flashing, and no frame much further from the one before than in a plain
    // switch (its frames fall on other levels, so not exactly as far).
    let plain = on.step.max(off.step);
    for gap in [250, 90, 33] {
        let presses: Vec<u64> = (0..2000 / gap).map(|i| i * gap).collect();
        for first in [false, true] {
            let m = run(&gpu, &mut ends, first, &presses);
            let (rises, falls) = m.rises_and_falls();
            eprintln!(
                "every {gap} ms from {first}: {} presses, {rises} rises, {falls} falls, white \
                 {:.4}, flashing {:.4}, step {:.2} (plain {plain:.2})",
                presses.len(),
                m.white,
                m.flashing,
                m.step
            );
            assert!(
                rises <= presses.len() && falls <= presses.len(),
                "{gap}: {rises} rises, {falls} falls"
            );
            assert!(m.white <= 0.25, "{gap}: white over {}", m.white);
            assert!(m.flashing < 0.25, "{gap}: {}", m.flashing);
            assert!(m.step <= 1.25 * plain, "{gap}: a jump of {}", m.step);
        }
    }
}

#[test]
fn on_the_thin_line_the_picture_s_own_densest_columns_come_near_white() {
    let Some(gpu) = headless_device() else { return };
    let mut ends = Ends::new(&gpu);
    let (w, h) = ends.scene.size;
    // A fifth of the way open: the lit area is a line, under 3 % of the height. A shell's text
    // lights a small part of each column only; measured against full light the line would be
    // dim. Measured against the picture's own densest column, that one is near white and the
    // sparser ones are clearly darker.
    let level = BEAM + 0.2 * (OPEN - BEAM);
    let look = crate::tube::Look::at(level, (w, h), 1.);
    assert!(2. * look.half.1 < crate::tube::LINE_BRIGHT, "{look:?}");
    let pixels = frame(&mut ends.scene, &gpu, &ends.text, Some(level));
    let lit = (look.half.0 * f64::from(w)) as u32;
    // away from the beam in the middle, which is white of its own
    let line: Vec<u8> = (w / 2 - lit + 2..w / 2 + lit - 2)
        .filter(|x| x.abs_diff(w / 2) > 30)
        .map(|x| *pixel(&pixels, w, x, h / 2)[..3].iter().max().unwrap())
        .collect();
    let (brightest, darkest) = (*line.iter().max().unwrap(), *line.iter().min().unwrap());
    eprintln!("the line over a shell's text: from {darkest} to {brightest} of 255");
    assert!(brightest >= 228, "the densest columns are dim: {brightest}");
    assert!(darkest + 60 < brightest, "no steps left: {darkest}");

    // A tab with next to nothing in it stays dim: one thin stroke is not drawn out to white.
    let mut nearly = term(48, 12);
    advance_at(&mut nearly, 6, "     _");
    nearly.advance(b"\x1b[?25l");
    let mut scene = TestConsole::new(&gpu, &nearly, 1., 5 * 512 * 512);
    let pixels = frame(&mut scene, &gpu, &nearly, Some(level));
    let stroke = (w / 2 - lit + 2..w / 2 + lit - 2)
        .filter(|x| x.abs_diff(w / 2) > 30)
        .map(|x| *pixel(&pixels, w, x, h / 2)[..3].iter().max().unwrap())
        .max()
        .unwrap();
    eprintln!("the line over one thin stroke: up to {stroke} of 255");
    assert!(stroke > 60 && stroke < 200, "{stroke}");
}

#[test]
fn a_tab_resized_while_it_is_switched_shows_its_new_picture() {
    let Some(gpu) = headless_device() else { return };
    // half-way through a switch the tab gets another size and other text
    let mut scene = TestConsole::new(&gpu, &shell_text(), 1., 5 * 512 * 512);
    frame(&mut scene, &gpu, &shell_text(), Some(0.5));
    let mut wider = term(60, 9);
    advance_at(
        &mut wider,
        0,
        "\x1b[38;5;11mother text\x1b[0m, in a wider and lower tab",
    );
    advance_at(
        &mut wider,
        7,
        "its last line but one, as long as the first one is",
    );
    let fresh = {
        let mut scene = TestConsole::new(&gpu, &wider, 1., 5 * 512 * 512);
        frame(&mut scene, &gpu, &wider, Some(0.5))
    };
    let resized = TestConsole::new(&gpu, &wider, 1., 5 * 512 * 512);
    (scene.size, scene.target) = (resized.size, resized.target);
    let after = frame(&mut scene, &gpu, &wider, Some(0.5));
    assert!(
        after == fresh,
        "the switch still draws from the picture before the resize"
    );
}

/// A scheme that fills the frame with one blue, and writes `ALPHA` of 255 as its alpha.
#[derive(Default)]
pub(super) struct Blue<const ALPHA: u8 = 255>(Option<wgpu::RenderPipeline>);

impl<const ALPHA: u8> xiu_scheme::Scheme for Blue<ALPHA> {
    fn name(&self) -> &'static str {
        "blue"
    }

    fn description(&self) -> &'static str {
        "one blue"
    }

    fn init(&mut self, gpu: &xiu_scheme::Gpu<'_>, _: &xiu_scheme::Theme) {
        let alpha = f32::from(ALPHA) / 255.;
        let module = gpu
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(
                    format!(
                        "@vertex fn vertex(@builtin(vertex_index) i: u32)
                             -> @builtin(position) vec4f {{
                             return vec4f(f32(i & 1u) * 4. - 1., f32(i >> 1u) * 4. - 1., 0, 1);
                         }}
                         @fragment fn fragment() -> @location(0) vec4f {{
                             return vec4f(0, 0, 1, {alpha});
                         }}"
                    )
                    .into(),
                ),
            });
        self.0 = Some(
            gpu.device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: None,
                    layout: None,
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("vertex"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("fragment"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: gpu.format,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                }),
        );
    }

    fn resize(&mut self, _: xiu_scheme::Viewport) {}

    fn update(&mut self, _: f64) {}

    fn prepare(&mut self, _: &xiu_scheme::Gpu<'_>) {}

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(self.0.as_ref().unwrap());
        pass.draw(0..3, 0..1);
    }
}

/// The painter of `scene` with a scheme of one blue chosen, its alpha `ALPHA` of 255.
pub(super) fn blue_scheme<const ALPHA: u8>(scene: &mut TestConsole, gpu: &HeadlessDevice) {
    let registry = xiu_scheme::Registry::new().with(|registry| {
        registry.add(xiu_scheme::Entry {
            name: "blue",
            description: "one blue",
            make: |_| Box::<Blue<ALPHA>>::default(),
        });
    });
    let schemes = crate::paint::Schemes {
        registry,
        scope: None,
    };
    scene.painter.set_schemes(&gpu.device, &gpu.queue, schemes);
    assert!(scene.painter.set_scheme("blue"));
}

/// A frame of `text` over the scheme at its start, the overlay shown.
pub(super) fn over_scheme(scene: &mut TestConsole, gpu: &HeadlessDevice, text: &Term) -> Vec<u8> {
    scheme_frame(scene, gpu, text, true)
}

/// As [`over_scheme`], the overlay hidden already: its text is on its way off.
pub(super) fn switched_off_over_scheme(
    scene: &mut TestConsole,
    gpu: &HeadlessDevice,
    text: &Term,
) -> Vec<u8> {
    scheme_frame(scene, gpu, text, false)
}

fn scheme_frame(
    scene: &mut TestConsole,
    gpu: &HeadlessDevice,
    text: &Term,
    shown: bool,
) -> Vec<u8> {
    scene.cache.begin_frame();
    scene.painter.paint_term(
        &gpu.device,
        &gpu.queue,
        &mut scene.cache,
        &scene.target.create_view(&Default::default()),
        scene.size,
        text,
        CellLook {
            identity: 1,
            ..CellLook::LINE_SHELL
        },
        Some(0.0),
        Chrome::at_start(shown),
    );
    scene.pixels(gpu, false)
}

#[test]
fn over_a_scheme_only_the_lit_area_is_dimmed_and_as_much_as_under_still_text() {
    let Some(gpu) = headless_device() else { return };
    let text = shell_text();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    blue_scheme::<255>(&mut scene, &gpu);
    let (w, h) = scene.size;
    let mut paint = |level: Option<f64>| {
        scene.painter.set_tube(level.map(Moment::from));
        over_scheme(&mut scene, &gpu, &text)
    };
    // still text: the whole scheme is dimmed under it
    let still = paint(None);
    let dimmed = pixel(&still, w, w - 3, h - 3);
    assert!(
        dimmed[0] == 0 && dimmed[2] > 20 && dimmed[2] < 100,
        "{dimmed:?}"
    );
    // while it is switched (here the picture, two thirds of the height): the scheme as it is
    // above and below the lit area
    let moving = paint(Some(0.8));
    let look = crate::tube::Look::at(0.8, (w, h), 1.);
    assert!(look.picture == 1. && look.half.1 < 0.4, "{look:?}");
    for x in [2, w / 2, w - 3] {
        assert_eq!(pixel(&moving, w, x, h - 3), [0, 0, 255, 255], "{x}");
    }
    // and in it, where the picture has no text (its last lines), dimmed as much
    let x = f64::from(w) * (0.5 + 0.8 * look.half.0);
    let y = f64::from(h) * (0.5 + 0.8 * look.half.1);
    let ground = pixel(&moving, w, x as u32, y as u32);
    assert!(
        ground[2].abs_diff(dimmed[2]) < 4 && ground[0] < 4,
        "{ground:?} against {dimmed:?}"
    );
}

/// The strip of the title, also above a row of tabs at the top, is part of what the effect dims, so that it does not
/// change at once when the effect ends. The lines of the row are not, at either end of the window.
#[test]
fn over_a_scheme_the_effect_dims_the_strip_and_not_the_row() {
    use xiu_core::controls::RowAt;
    let Some(gpu) = headless_device() else { return };
    let text = shell_text();
    for at in [RowAt::Bottom, RowAt::Top] {
        let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
        blue_scheme::<255>(&mut scene, &gpu);
        scene.painter.set_tab_bars(true);
        scene.painter.set_row_at(at);
        let (w, h) = scene.size;
        let strip = scene.painter.header_margins().top;
        let cell = scene.painter.cell().height;
        let row = match at {
            RowAt::Bottom => h - cell,
            RowAt::Top => strip,
        };
        let mut paint = |level: Option<f64>| {
            scene.painter.set_tube(level.map(Moment::from));
            over_scheme(&mut scene, &gpu, &text)
        };
        let still = paint(None);
        let moving = paint(Some(0.999));
        let (rest, last) = (
            pixel(&still, w, w / 2, strip - 3),
            pixel(&moving, w, w / 2, strip - 3),
        );
        assert!(rest[2] < 100, "{at:?}: {rest:?}");
        assert!(last[2].abs_diff(rest[2]) < 12, "{at:?}: {last:?}, {rest:?}");
        for y in [row, row + cell / 2, row + cell - 1] {
            assert_eq!(pixel(&moving, w, w / 2, y), [0, 0, 255, 255], "{at:?} {y}");
        }
    }
}

#[test]
fn a_tab_with_a_light_ground_is_not_driven_to_white() {
    let Some(gpu) = headless_device() else { return };
    // every cell a light grey with dark letters, as a light colour scheme gives
    let mut text = term(48, 12);
    for row in 0..12 {
        let line = format!("\x1b[48;2;225;225;225;38;2;40;40;40m{:48}\x1b[0m", "light");
        advance_at(&mut text, row, &line);
    }
    text.advance(b"\x1b[?25l");
    let mut ends = Ends::of(&gpu, text);
    // white in the still picture: only the symbols at the top
    let pixels = ends.shown.as_chunks::<4>().0;
    let whites = pixels.iter().filter(|p| p[..3].iter().all(|&c| c >= 250));
    let still = whites.count() as f64 / pixels.len() as f64;
    assert!(still < 0.01, "{still}");
    for (name, first) in [("on", false), ("off", true)] {
        let m = run(&gpu, &mut ends, first, &[0]);
        let (rises, falls) = m.rises_and_falls();
        let highest = m.mean.iter().copied().fold(0.0, f64::max);
        let rest = m.mean[if first { 0 } else { m.mean.len() - 1 }];
        eprintln!(
            "a light tab {name}: white {:.4} (still {still:.4}), {rises} rises, {falls} \
             falls, mean up to {highest:.4}, at rest {rest:.4}",
            m.white
        );
        // The picture is light, so the whole window changes once. What the switch adds on
        // top never makes white of what is not (but the beam's dot), and never a tenth of
        // full brightness more than the picture has: its settling is no flash.
        assert!(m.white <= still + 0.01, "{name}: white over {}", m.white);
        assert!(rises <= 1 && falls <= 1, "{name}: {:?}", m.mean);
        assert!(highest < rest + 0.1, "{name}: {highest} over {rest}");
    }
}

#[test]
fn on_a_target_that_takes_linear_light_the_line_s_ground_is_as_dim() {
    let Some(gpu) = headless_device() else { return };
    let level = BEAM + 0.2 * (OPEN - BEAM);
    let size = (480, 240);
    // the ground of the line over an empty tab, well away from the beam in its middle
    let ground = |format: wgpu::TextureFormat| {
        let mut cache = xiu_glyphs::GlyphCache::for_renderer(&gpu.device, &gpu.queue);
        let glyphs = Box::new(crate::glyphs::MissingBoxes::new(1.0));
        let mut painter = Painter::new(&gpu.device, &gpu.queue, &cache, format, glyphs, 1.);
        let (cols, rows) = painter.grid(size);
        let mut empty = term(cols, rows);
        empty.advance(b"\x1b[?25l");
        let target = snapshot_texture(&gpu.device, format, size.0, size.1);
        painter.set_tube(Some(level.into()));
        cache.begin_frame();
        painter.paint_term(
            &gpu.device,
            &gpu.queue,
            &mut cache,
            &target.create_view(&Default::default()),
            size,
            &empty,
            CellLook {
                identity: 1,
                ..CellLook::LINE_SHELL
            },
            None,
            Chrome::at_start(true),
        );
        let pixels = read_pixels(
            &gpu.device,
            &gpu.queue,
            &target,
            size.0,
            size.1,
            gpu.backend,
        )
        .unwrap();
        let look = crate::tube::Look::at(level, size, 1.);
        let x = size.0 / 2 + (0.8 * look.half.0 * f64::from(size.0)) as u32;
        pixel(&pixels, size.0, x, size.1 / 2)
    };
    let plain = ground(FORMAT);
    let linear = ground(wgpu::TextureFormat::Rgba8UnormSrgb);
    assert!(
        !FORMAT.is_srgb() && plain[0] > 8 && plain[0] < 60,
        "{plain:?}"
    );
    assert!(
        linear[0].abs_diff(plain[0]) <= 8,
        "{linear:?} against {plain:?}"
    );
}

/// For people to look at: with `XIU_TUBE_PICTURES` naming a folder, the switch over a shell's
/// text in the system's font is written there, the beam shaking as in a window's first switch:
/// 24 moments of each direction, every 18 ms (`on-018ms.png` to `on-432ms.png`, and `off-`
/// likewise), and eight of them side by side (`tv-on.png`, `tv-off.png`).
#[test]
fn pictures_of_the_switch() {
    let Some(folder) = std::env::var_os("XIU_TUBE_PICTURES") else {
        return;
    };
    let Some(gpu) = headless_device() else { return };
    let folder = std::path::PathBuf::from(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let size = (960, 540);
    let mut cache = xiu_glyphs::GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let glyphs = Box::new(crate::fonts::system_glyphs(1.));
    let mut painter = Painter::new(&gpu.device, &gpu.queue, &cache, FORMAT, glyphs, 1.);
    let (cols, rows) = painter.grid(size);
    let mut text = term(cols, rows);
    let prompt = "\x1b[1;38;5;10mada@box\x1b[0m:\x1b[1;38;5;12m~/work\x1b[0m$ ";
    let lines = [
        format!("{prompt}ls -l"),
        "total 24".into(),
        "-rw-r--r-- 1 ada ada  1204 Dec 24 09:12 notes.md".into(),
        "-rwxr-xr-x 1 ada ada  8840 Dec 24 09:10 \x1b[1;38;5;10mbuild\x1b[0m".into(),
        "drwxr-xr-x 2 ada ada  4096 Dec 23 17:41 \x1b[1;38;5;12msrc\x1b[0m".into(),
        format!("{prompt}git status --short"),
        " \x1b[38;5;9mM\x1b[0m src/main.rs".into(),
        "\x1b[38;5;9m??\x1b[0m notes.md".into(),
        format!("{prompt}cargo test"),
        "\x1b[1;38;5;10m   Compiling\x1b[0m work v0.3.1 (a long line that runs on to the right side of the window, word after word)".into(),
        "\x1b[1;38;5;10m    Finished\x1b[0m test profile in 4.21s".into(),
        "running 12 tests".into(),
        "\x1b[38;5;11mwarning\x1b[0m: unused variable".into(),
        "ok".into(),
        "test result: \x1b[38;5;10mok\x1b[0m. 12 passed; 0 failed; 0 ignored; finished in 0.31s".into(),
        prompt.to_string(),
    ];
    for (row, line) in lines.iter().enumerate() {
        advance_at(&mut text, row, line);
    }
    let empty = term(cols, rows);
    let target = snapshot_texture(&gpu.device, FORMAT, size.0, size.1);
    let view = target.create_view(&Default::default());
    let mut draw = |level: Option<Moment>, shown: bool| {
        let with_text = level.is_some() || shown;
        painter.set_tube(level);
        cache.begin_frame();
        painter.paint_term(
            &gpu.device,
            &gpu.queue,
            &mut cache,
            &view,
            size,
            if with_text { &text } else { &empty },
            CellLook {
                identity: if with_text { 1 } else { 2 },
                ..CellLook::LINE_SHELL
            },
            None,
            Chrome::at_start(shown),
        );
        read_pixels(
            &gpu.device,
            &gpu.queue,
            &target,
            size.0,
            size.1,
            gpu.backend,
        )
        .unwrap()
    };
    let write = |name: &str, (w, h): (u32, u32), pixels: &[u8]| {
        let file = std::fs::File::create(folder.join(name)).unwrap();
        let mut png = png::Encoder::new(file, w, h);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        png.write_header()
            .unwrap()
            .write_image_data(pixels)
            .unwrap();
    };
    for (name, on, ms) in [("on", true, TUBE_ON_MS), ("off", false, TUBE_OFF_MS)] {
        // the first switch of a window: the beam shakes as its number has it
        let mut tube = Tube::new(!on);
        tube.follow(on, 0, true);
        let mut frames = Vec::new();
        for moment in 1..=24 {
            let now = ms * moment / 25;
            let level = tube.follow(on, now, true);
            let pixels = draw(level, on);
            write(&format!("{name}-{now:03}ms.png"), size, &pixels);
            frames.push(pixels);
        }
        // eight moments: the beam alone, the line growing (three), the picture ballooning
        // (two), open and settling, nearly clear; backwards for off
        let shares = [0.08f64, 0.20, 0.38, 0.56, 0.70, 0.80, 0.90, 1.0];
        let mut strip = vec![0; (size.0 * 8 * size.1 * 4) as usize];
        for i in 0..8 {
            let share = if on { shares[i] } else { 1.0 - shares[7 - i] };
            let share = if !on && i == 7 { 0.92 } else { share };
            let at = ((share * 25.0).round() as usize).clamp(1, 24) - 1;
            let pixels = &frames[at];
            let wide = size.0 as usize * 4;
            for y in 0..size.1 as usize {
                let to = y * wide * 8 + i * wide;
                strip[to..to + wide].copy_from_slice(&pixels[y * wide..(y + 1) * wide]);
            }
        }
        write(&format!("tv-{name}.png"), (size.0 * 8, size.1), &strip);
    }
}
