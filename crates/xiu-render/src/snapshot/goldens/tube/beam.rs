//! The shaking of the beam while the circuits come up and while the supply falls away, drawn
//! through the production console and panel: each part of it by itself where it can be measured
//! in pixels, and whole switches of many numbers for the rule of the brightness.
use super::*;

/// Letters in the terminal's own grey on its own ground, every row full.
fn grey_text() -> Term {
    let mut text = term(48, 12);
    for row in 0..12 {
        advance_at(&mut text, row, &"the quick brown fox ".repeat(3)[..48]);
    }
    text.advance(b"\x1b[?25l");
    text
}

/// Every cell a light grey with dark letters, as a light colour scheme gives.
fn light_text() -> Term {
    let mut text = term(48, 12);
    for row in 0..12 {
        let line = format!("\x1b[48;2;225;225;225;38;2;40;40;40m{:48}\x1b[0m", "light");
        advance_at(&mut text, row, &line);
    }
    text.advance(b"\x1b[?25l");
    text
}

/// A tube at rest whose next switch goes `on` and has the number `switch`, and the time from
/// which to follow it: the switches before it were played with nobody looking.
fn before(switch: u64, on: bool) -> (Tube, u64) {
    let played = switch - 1;
    let mut shown = !on ^ (played % 2 == 1);
    let mut tube = Tube::new(shown);
    for i in 0..played {
        shown = !shown;
        tube.follow(shown, i * 1000, true);
        assert_eq!(tube.follow(shown, i * 1000 + 450, true), None);
    }
    assert_eq!((tube.switch(), shown), (played, !on));
    (tube, played * 1000)
}

/// The text at `moment` over a page of one blue, as the renderer's own frame draws it: the page
/// first, then the text where it is lit, covering the page there.
fn over_a_page(
    gpu: &HeadlessDevice,
    scene: &mut TestConsole,
    text: &Term,
    moment: Moment,
) -> Vec<u8> {
    scene.painter.tube_over_page = true;
    drawn(scene, gpu, text, Some(moment));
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
    scene.pixels(gpu, false)
}

/// Whether a pixel is the page's blue, or more of it than of anything drawn on it.
fn page(p: [u8; 4]) -> bool {
    p[2] >= 128 && p[0] < 40 && p[1] < 40
}

/// How many pixels of the row `y` are the page's at its left end and at its right end.
fn bare_ends(pixels: &[u8], (w, _): (u32, u32), y: u32) -> (u32, u32) {
    let is_page = |x: &u32| page(pixel(pixels, w, *x, y));
    (
        (0..w).take_while(is_page).count() as u32,
        (0..w).rev().take_while(is_page).count() as u32,
    )
}

/// How many pixels of the column `x` are the page's at its top and at its bottom.
fn bare_top_and_bottom(pixels: &[u8], (w, h): (u32, u32), x: u32) -> (u32, u32) {
    let is_page = |y: &u32| page(pixel(pixels, w, x, *y));
    (
        (0..h).take_while(is_page).count() as u32,
        (0..h).rev().take_while(is_page).count() as u32,
    )
}

/// The picture is open at this level: with a steady beam it fills the tab.
const OPENED: f64 = 0.9;

#[test]
fn the_rows_are_shifted_by_the_oscillator_s_wave_and_the_hum_s_bend_and_leave_the_tab_bare() {
    let Some(gpu) = headless_device() else { return };
    let text = grey_text();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    let size = scene.size;
    let (w, h) = size;
    // a steady beam: the text's own ground covers the page everywhere
    let steady = over_a_page(&gpu, &mut scene, &text, OPENED.into());
    assert!(steady.as_chunks::<4>().0.iter().all(|p| !page(*p)));
    let px = |pixels: f64| pixels / f64::from(w);
    let still = Beam::STILL;
    for (name, beam, turns) in [
        // the oscillator's wave: three crests between the top and the bottom
        (
            "the wave",
            Beam {
                hunt: (px(9.0), 0.0),
                ..still
            },
            5..=6,
        ),
        (
            "the wave a quarter turn on",
            Beam {
                hunt: (0.0, px(-7.0)),
                ..still
            },
            5..=6,
        ),
        // the hum: one bend
        (
            "the hum",
            Beam {
                hum: (px(6.0), 0.0),
                ..still
            },
            1..=2,
        ),
        (
            "the hum a quarter turn on",
            Beam {
                hum: (0.0, px(8.0)),
                ..still
            },
            1..=2,
        ),
        (
            "both",
            Beam {
                hunt: (px(5.0), px(3.0)),
                hum: (px(-2.0), px(3.0)),
                ..still
            },
            3..=8,
        ),
    ] {
        let moment = Moment {
            level: OPENED,
            beam,
        };
        let pixels = over_a_page(&gpu, &mut scene, &text, moment);
        let (mut most, mut sides, mut last) = (0u32, 0, 0i32);
        for y in 0..h {
            // where the circuits have this row, in pixels: to the right, or to the left
            let shift = beam.row((f64::from(y) + 0.5) / f64::from(h)) * f64::from(w);
            let (left, right) = bare_ends(&pixels, size, y);
            assert!(
                (f64::from(left) - shift.max(0.0)).abs() <= 1.0
                    && (f64::from(right) - (-shift).max(0.0)).abs() <= 1.0,
                "{name}, row {y}: shifted by {shift}, bare {left} and {right}"
            );
            // between its ends the row is the text's: the page nowhere shows through
            assert!(
                (left + 1..w - right - 1).all(|x| !page(pixel(&pixels, w, x, y))),
                "{name}, row {y}"
            );
            most = most.max(left).max(right);
            let side = (left as i32 - right as i32).signum();
            if side != 0 && side != last {
                sides += usize::from(last != 0);
                last = side;
            }
        }
        assert!(most >= 5, "{name}: bare by {most} at the most");
        assert!(turns.contains(&sides), "{name}: {sides} changes of side");
    }
    // A row is shifted by a share of the sweep, and the sweep is as far open as the line is
    // long. Half-way open, the hum that bends the open picture's middle row by 8 pixels moves
    // the line by 4.
    let bend = Beam {
        hum: (0.0, px(8.0)),
        ..still
    };
    let level = BEAM + 0.5 * (OPEN - BEAM);
    let mut ends = |moment: Moment| {
        let pixels = over_a_page(&gpu, &mut scene, &text, moment);
        // covered by the text's own ground: where the page is under half of what is seen
        let covered: Vec<u32> = (0..w)
            .filter(|x| pixel(&pixels, w, *x, h / 2)[2] < 128)
            .collect();
        (covered[0], covered[covered.len() - 1])
    };
    let (line, bent) = (ends(level.into()), ends(Moment { level, beam: bend }));
    assert!(line.0 > 100 && line.1 < w - 100, "{line:?}");
    assert!(
        bent.0.abs_diff(line.0 + 4) <= 1 && bent.1.abs_diff(line.1 + 4) <= 1,
        "{line:?} to {bent:?}"
    );
    // The dot alone has no rows. Whatever waves a turned switch has carried into its time, it
    // is drawn where the beam is, pixel for pixel: nothing but the beam's own place moves it.
    let waves = Beam {
        hunt: (px(9.0), px(-7.0)),
        hum: (px(6.0), px(8.0)),
        ..still
    };
    for level in [0.04, 0.08, BEAM] {
        let dot = over_a_page(&gpu, &mut scene, &text, level.into());
        let shaken = over_a_page(&gpu, &mut scene, &text, Moment { level, beam: waves });
        assert!(dot != steady, "the dot at {level} is not drawn");
        assert!(
            dot == shaken,
            "the dot at {level} is moved by the rows' waves"
        );
    }
}

#[test]
fn the_beam_off_its_place_takes_the_dot_the_line_and_the_picture_with_it() {
    let Some(gpu) = headless_device() else { return };
    let text = grey_text();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    let size = scene.size;
    let (w, h) = size;
    // 5 pixels to the right and 3 down, as shares of the tab's smaller side
    let side = f64::from(w.min(h));
    let beam = Beam {
        off: (5.0 / side, 3.0 / side),
        ..Beam::STILL
    };
    let moved = |level: f64| Moment { level, beam };
    // The open picture: every pixel is the one that was 5 to its left and 3 above it, and
    // where the picture came from the page is bare.
    let steady = over_a_page(&gpu, &mut scene, &text, OPENED.into());
    let pixels = over_a_page(&gpu, &mut scene, &text, moved(OPENED));
    for y in 0..h {
        for x in 0..w {
            let here = pixel(&pixels, w, x, y);
            if x < 4 || y < 2 {
                assert!(page(here), "{x},{y}: {here:?}");
            } else if x >= 5 && y >= 3 {
                let was = pixel(&steady, w, x - 5, y - 3);
                assert!(
                    here.iter().zip(was).all(|(a, b)| a.abs_diff(b) <= 1),
                    "{x},{y}: {here:?}, and {was:?} where it came from"
                );
            }
        }
    }
    // The dot, and the line: where their light is, by its middle (under the row of symbols
    // at the top, which are lit too).
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    let top = scene.painter.margins().top;
    let mut middle = |moment: Moment, least: f64| {
        let pixels = drawn(&mut scene, &gpu, &text, Some(moment));
        let (mut light, mut across, mut down) = (0.0, 0.0, 0.0);
        for y in top..h {
            for x in 0..w {
                let here = luminance(&pixel(&pixels, w, x, y));
                if here >= least {
                    light += here;
                    across += here * f64::from(x);
                    down += here * f64::from(y);
                }
            }
        }
        assert!(light > 1.0, "nothing is lit");
        (across / light, down / light)
    };
    for (name, level, least) in [
        // the beam's white core alone
        ("the dot", 0.08, 0.5),
        // the thin line a fifth of the way open
        ("the line", BEAM + 0.2 * (OPEN - BEAM), 0.02),
    ] {
        let (at, to) = (middle(level.into(), least), middle(moved(level), least));
        assert!(
            (to.0 - at.0 - 5.0).abs() < 0.2 && (to.1 - at.1 - 3.0).abs() < 0.2,
            "{name}: from {at:?} to {to:?}"
        );
    }
}

#[test]
fn the_lit_area_s_ends_and_its_height_are_drawn_past_their_mark() {
    let Some(gpu) = headless_device() else { return };
    let text = grey_text();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    let size = scene.size;
    let (w, h) = size;
    // behind its mark by 6 pixels at each end and by 4 at the top and at the bottom: the open
    // picture leaves that much of the page bare all round
    let behind = Beam {
        past: (-6.0 / f64::from(w), -4.0 / f64::from(h)),
        ..Beam::STILL
    };
    let moment = Moment {
        level: OPENED,
        beam: behind,
    };
    let pixels = over_a_page(&gpu, &mut scene, &text, moment);
    for y in [h / 4, h / 2, 3 * h / 4] {
        let (left, right) = bare_ends(&pixels, size, y);
        assert!(
            left.abs_diff(6) <= 1 && right.abs_diff(6) <= 1,
            "{left} {right}"
        );
    }
    for x in [w / 4, w / 2, 3 * w / 4] {
        let (top, bottom) = bare_top_and_bottom(&pixels, size, x);
        assert!(
            top.abs_diff(4) <= 1 && bottom.abs_diff(4) <= 1,
            "{top} {bottom}"
        );
    }
    // past its mark the open picture is only cut at the tab's edge: no page anywhere
    let past = Beam {
        past: (6.0 / f64::from(w), 4.0 / f64::from(h)),
        ..Beam::STILL
    };
    let moment = Moment {
        level: OPENED,
        beam: past,
    };
    let pixels = over_a_page(&gpu, &mut scene, &text, moment);
    assert!(pixels.as_chunks::<4>().0.iter().all(|p| !page(*p)));
    // The line half-way open: its ends are 8 pixels further out with the beam past its mark
    // by as much, and it is 3 pixels higher above and below.
    let level = BEAM + 0.5 * (OPEN - BEAM);
    let longer = Beam {
        past: (8.0 / f64::from(w), 3.0 / f64::from(h)),
        ..Beam::STILL
    };
    let mut ends = |moment: Moment| {
        let pixels = over_a_page(&gpu, &mut scene, &text, moment);
        // covered by the text's own ground: where the page is under half of what is seen
        let covered = |x: u32, y: u32| pixel(&pixels, w, x, y)[2] < 128;
        let across: Vec<u32> = (0..w).filter(|x| covered(*x, h / 2)).collect();
        let down: Vec<u32> = (0..h).filter(|y| covered(w / 3, *y)).collect();
        (
            (across[0], across[across.len() - 1]),
            (down[0], down[down.len() - 1]),
        )
    };
    let (line, tall) = ends(level.into());
    let (line_past, tall_past) = ends(Moment {
        level,
        beam: longer,
    });
    assert!(
        line.0 > 100 && line.1 < w - 100 && tall.1 - tall.0 < 30,
        "{line:?} {tall:?}"
    );
    assert!(
        (line.0 - line_past.0).abs_diff(8) <= 1 && (line_past.1 - line.1).abs_diff(8) <= 1,
        "{line:?} to {line_past:?}"
    );
    assert!(
        (tall.0 - tall_past.0).abs_diff(3) <= 1 && (tall_past.1 - tall.1).abs_diff(3) <= 1,
        "{tall:?} to {tall_past:?}"
    );
}

#[test]
fn under_its_mark_the_high_voltage_draws_the_picture_larger_and_darker_the_more_light_it_has() {
    let Some(gpu) = headless_device() else { return };
    // the last moment before the clear picture: nothing else is added to it any more
    let level = 0.995;
    let swelled = |swell: (f64, f64)| Moment {
        level,
        beam: Beam {
            swell,
            ..Beam::STILL
        },
    };
    let mean = |pixels: &[u8]| {
        let p = pixels.as_chunks::<4>().0;
        p.iter().map(|p| luminance(p)).sum::<f64>() / p.len() as f64
    };
    let text = light_text();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    let (w, h) = scene.size;
    let cell = scene.painter.cell();
    let margins = scene.painter.margins();
    // a place on the light ground, in no letter: the last column of the seventh row
    let (x, y) = (
        margins.left + 47 * cell.width + 4,
        margins.top + 6 * cell.height + 3,
    );
    // where the light ground begins in that row, and where it begins in the middle column
    let ground = |pixels: &[u8]| {
        let lit = |x: u32, y: u32| pixel(pixels, w, x, y)[0] >= 100;
        (
            (0..w).find(|x| lit(*x, y)).unwrap(),
            (0..h).find(|y| lit(w / 2 + 3, *y)).unwrap(),
        )
    };
    let steady = drawn(&mut scene, &gpu, &text, Some(level.into()));
    let was = f64::from(pixel(&steady, w, x, y)[0]);
    assert!((was - 225.0).abs() <= 2.0, "{was}");
    let edge = ground(&steady);
    assert_eq!(edge, (margins.left, margins.top));
    let (from_middle, from_top) = (
        f64::from(w) / 2.0 - f64::from(edge.0),
        f64::from(h) / 2.0 - f64::from(edge.1),
    );
    assert!(from_middle > 200.0 && from_top > 60.0 && edge.0 >= 6);
    // Under its mark whatever the picture is: larger by 2 %, about its middle, and darker by
    // 8 times as much of its light.
    let low = drawn(&mut scene, &gpu, &text, Some(swelled((0.02, 0.0))));
    let now = f64::from(pixel(&low, w, x - 3, y)[0]);
    let darker = was * (1.0 - crate::tube::DARKER * 0.02).sqrt();
    assert!((now - darker).abs() <= 1.5, "{now}, not {darker}");
    let moved = ground(&low);
    let (out, up) = (
        f64::from(edge.0) - f64::from(moved.0),
        f64::from(edge.1) - f64::from(moved.1),
    );
    assert!(
        (out - 0.02 * from_middle).abs() <= 1.0,
        "{out} of {from_middle}"
    );
    assert!(
        (up - 0.02 * from_top).abs() <= 1.0 && up >= 1.0,
        "{up} of {from_top}"
    );
    // What the picture's light adds: this picture is light, so more than half of it. The
    // size and the brightness go together: as much darker as it is larger.
    let sagging = drawn(&mut scene, &gpu, &text, Some(swelled((0.0, 0.03))));
    let now = f64::from(pixel(&sagging, w, x - 3, y)[0]);
    let larger = (1.0 - (now / was).powi(2)) / crate::tube::DARKER;
    let load = larger / 0.03;
    eprintln!("a light tab: {load:.2} of full light, larger by {larger:.4}");
    assert!((0.35..0.9).contains(&load), "{load}");
    let out = f64::from(edge.0) - f64::from(ground(&sagging).0);
    assert!(
        (out - larger * from_middle).abs() <= 1.0 && out >= 2.0,
        "{out}, {larger}"
    );
    let fall = mean(&sagging) / mean(&steady);
    assert!(fall < 0.92, "a light picture is not darker: {fall}");
    // A shell's text on its dark ground has little light to give: the same sag hardly shows.
    let text = shell_text();
    let mut scene = TestConsole::new(&gpu, &text, 1., 5 * 512 * 512);
    let steady = drawn(&mut scene, &gpu, &text, Some(level.into()));
    let sagging = drawn(&mut scene, &gpu, &text, Some(swelled((0.0, 0.03))));
    let fall = mean(&sagging) / mean(&steady);
    eprintln!("a shell's text: {fall:.4} of its light is left");
    assert!(fall > 0.97 && fall <= 1.0, "{fall}");
}

#[test]
fn at_both_ends_nothing_of_the_shaking_is_drawn_and_no_pass_is_added_for_it() {
    let Some(gpu) = headless_device() else { return };
    let mut ends = Ends::new(&gpu);
    // a beam further off than the circuits ever have it
    let wild = Beam {
        off: (0.05, -0.04),
        past: (0.03, 0.02),
        swell: (0.02, 0.03),
        hunt: (0.02, -0.03),
        hum: (0.01, 0.02),
    };
    let shaken = |level: f64| Moment { level, beam: wild };
    // in between it is drawn: in the pass of the switch itself, and none beside it
    // (the first frame of a switch gives the rows once more, as shapes too)
    frame(&mut ends.scene, &gpu, &ends.text, Some(0.6));
    let steady = frame(&mut ends.scene, &gpu, &ends.text, Some(0.6));
    let passes = ends.scene.painter.recorded.passes.clone();
    let moving = drawn(&mut ends.scene, &gpu, &ends.text, Some(shaken(0.6)));
    assert!(moving != steady && moving != ends.shown && moving != ends.hidden);
    assert_eq!(ends.scene.painter.recorded.passes, passes);
    assert_eq!(passes, ["background", "letters", "columns", "tube"]);
    // the first moment of on: nothing is lit, wherever the beam is
    let first = drawn(&mut ends.scene, &gpu, &ends.text, Some(shaken(0.0)));
    assert!(first == ends.hidden, "something is lit at level 0");
    // the clear picture is at rest: the panel as ever, pixel for pixel, and no pass of the
    // switch, wherever the beam is said to be
    let last = drawn(&mut ends.scene, &gpu, &ends.text, Some(shaken(1.0)));
    assert_eq!(ends.scene.painter.recorded.passes, ["background", "panel"]);
    assert!(
        last == ends.shown,
        "the last frame is not the still picture"
    );
    // Whole switches of several numbers, at 240 frames a second: the frame after the last
    // moment is the still picture, and the last moments before it are next to it already.
    for switch in [1, 2, 3, 8] {
        let (mut tube, from) = before(switch, true);
        let mut last = None;
        for frame in 0.. {
            let now = from + frame * 1000 / 240;
            let Some(moment) = tube.follow(true, now, true) else {
                break;
            };
            last = Some(drawn(&mut ends.scene, &gpu, &ends.text, Some(moment)));
        }
        let last = last.unwrap();
        let apart: u64 = last
            .iter()
            .zip(&ends.shown)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        let step = apart as f64 / (3.0 * last.len() as f64 / 4.0);
        assert!(
            step < 0.5,
            "switch {switch}: a step of {step} to the still picture"
        );
    }
}

#[test]
fn two_switches_are_two_pictures_and_the_same_switch_is_the_same_picture_again() {
    let Some(gpu) = headless_device() else { return };
    let mut ends = Ends::new(&gpu);
    for on in [true, false] {
        // the moment 300 ms into the switch with the number `switch`
        let mut at = |switch: u64| {
            let (mut tube, from) = before(switch, on);
            tube.follow(on, from, true);
            let moment = tube.follow(on, from + 300, true).unwrap();
            (
                moment,
                drawn(&mut ends.scene, &gpu, &ends.text, Some(moment)),
            )
        };
        let (first, picture) = at(if on { 1 } else { 2 });
        let (other, differing) = at(if on { 3 } else { 4 });
        let (again, same) = at(if on { 1 } else { 2 });
        assert_eq!(first.level, other.level);
        assert!(first.beam != other.beam && picture != differing, "{on}");
        assert!(
            first == again && picture == same,
            "{on}: not the same again"
        );
        // and neither is the picture of a steady beam
        let steady = frame(&mut ends.scene, &gpu, &ends.text, Some(first.level));
        assert!(picture != steady && differing != steady, "{on}");
    }
}

/// Draws a tube's frames at 60 a second from `from` and measures them as [`run`] does: the
/// overlay is what `shown` says at each time, and the run ends when the tube has come to rest
/// after `until`.
fn measured(
    gpu: &HeadlessDevice,
    ends: &mut Ends,
    mut tube: Tube,
    from: u64,
    until: u64,
    shown: impl Fn(u64) -> bool,
) -> Measured {
    let mut measured = Measured {
        mean: Vec::new(),
        white: 0.0,
        flashing: 0.0,
        step: 0.0,
    };
    let (mut lowest, mut highest, mut last): (Vec<f64>, Vec<f64>, Vec<u8>) = Default::default();
    for frame in 0.. {
        let passed = frame * 1000 / 60;
        if passed > until + TUBE_ON_MS.max(TUBE_OFF_MS) + 50 {
            break;
        }
        let level = tube.follow(shown(passed), from + passed, true);
        let pixels = ends.at(gpu, level, shown(passed));
        let p = pixels.as_chunks::<4>().0;
        let lum: Vec<f64> = p.iter().map(|p| luminance(p)).collect();
        let n = lum.len() as f64;
        measured.mean.push(lum.iter().sum::<f64>() / n);
        let white = p.iter().filter(|p| p[..3].iter().all(|&c| c >= 250));
        measured.white = measured.white.max(white.count() as f64 / n);
        if last.is_empty() {
            (lowest, highest) = (lum.clone(), lum);
        } else {
            let moved = pixels.iter().zip(&last);
            let moved: u64 = moved.map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
            measured.step = measured.step.max(moved as f64 / (3.0 * n));
            for ((low, high), l) in lowest.iter_mut().zip(&mut highest).zip(lum) {
                *low = low.min(l);
                *high = high.max(l);
            }
        }
        last = pixels;
    }
    let flashing = lowest.iter().zip(&highest);
    let flashing = flashing.filter(|(low, high)| *high - *low >= 0.1).count();
    measured.flashing = flashing as f64 / lowest.len() as f64;
    assert!(!tube.moving(), "the run ends at rest");
    measured
}

#[test]
fn the_rule_of_the_brightness_holds_whatever_the_number_of_the_switch() {
    let Some(gpu) = headless_device() else { return };
    let mean = |pixels: &[u8]| {
        let p = pixels.as_chunks::<4>().0;
        p.iter().map(|p| luminance(p)).sum::<f64>() / p.len() as f64
    };
    let highest = |m: &Measured| m.mean.iter().copied().fold(0.0, f64::max);
    // A shell's text, the switches 2 to 17, each a whole one from rest (the first is measured
    // with the steady rule's own test): one rise and one fall at most, on rises and off falls,
    // never a quarter of the window white or flashing, and the ends are the still pictures.
    let mut ends = Ends::new(&gpu);
    let (mut flashing, mut step) = (0.0f64, 0.0f64);
    for switch in 2..=17u64 {
        for on in [true, false] {
            let (tube, from) = before(switch, on);
            let m = measured(&gpu, &mut ends, tube, from, 0, |_| on);
            let (rises, falls) = m.rises_and_falls();
            assert!(rises <= 1 && falls <= 1, "{switch} {on}: {:?}", m.mean);
            assert_eq!(if on { rises } else { falls }, 1, "{switch} {on}");
            assert!(m.white <= 0.25, "{switch} {on}: white over {}", m.white);
            assert!(m.flashing < 0.25, "{switch} {on}: {}", m.flashing);
            let (first, last) = (m.mean[0], *m.mean.last().unwrap());
            let (dark, still) = (mean(&ends.hidden), mean(&ends.shown));
            assert_eq!(
                (first, last),
                if on { (dark, still) } else { (still, dark) }
            );
            if on {
                assert!(highest(&m) > still, "{switch}: a little too bright first");
            }
            flashing = flashing.max(m.flashing);
            step = step.max(m.step);
        }
    }
    eprintln!("switches 2 to 17 of a shell's text: flashing up to {flashing:.4}, step {step:.2}");
    // Pressed again and again at uneven times, beginning with other numbers: never more rises
    // or falls than presses, never a quarter of the window white or flashing, no frame much
    // further from the one before than in a whole switch.
    for (switch, first, gaps) in [
        (5u64, false, [210u64, 130, 260, 70, 190, 110]),
        (6, true, [240, 90, 150, 300, 60, 170]),
        (11, false, [120, 280, 100, 100, 230, 140]),
        (12, true, [160, 200, 80, 250, 130, 90]),
    ] {
        let mut presses = vec![0u64];
        for gap in gaps {
            presses.push(presses.last().unwrap() + gap);
        }
        let (tube, from) = before(switch, !first);
        let shown = |at: u64| first ^ (presses.iter().filter(|&&p| p <= at).count() % 2 == 1);
        let until = *presses.last().unwrap();
        let m = measured(&gpu, &mut ends, tube, from, until, shown);
        let (rises, falls) = m.rises_and_falls();
        eprintln!(
            "from switch {switch}, {} presses: {rises} rises, {falls} falls, white {:.4}, \
             flashing {:.4}, step {:.2}",
            presses.len(),
            m.white,
            m.flashing,
            m.step
        );
        assert!(
            rises <= presses.len() && falls <= presses.len(),
            "{switch}: {rises} rises, {falls} falls"
        );
        assert!(m.white <= 0.25, "{switch}: white over {}", m.white);
        assert!(m.flashing < 0.25, "{switch}: {}", m.flashing);
        assert!(m.step <= 1.25 * step, "{switch}: a jump of {}", m.step);
    }
    // A tab with a light ground has the most light to give, and so the most sag: the
    // switches 2 to 7. Once up and once down all the same, nothing driven to white, and never
    // a tenth of full brightness over what the picture has.
    let mut ends = Ends::of(&gpu, light_text());
    let pixels = ends.shown.as_chunks::<4>().0;
    let whites = pixels.iter().filter(|p| p[..3].iter().all(|&c| c >= 250));
    let still = whites.count() as f64 / pixels.len() as f64;
    for switch in 2..=7u64 {
        for on in [true, false] {
            let (tube, from) = before(switch, on);
            let m = measured(&gpu, &mut ends, tube, from, 0, |_| on);
            let (rises, falls) = m.rises_and_falls();
            let rest = m.mean[if on { m.mean.len() - 1 } else { 0 }];
            assert!(
                m.white <= still + 0.01,
                "{switch} {on}: white over {}",
                m.white
            );
            assert!(rises <= 1 && falls <= 1, "{switch} {on}: {:?}", m.mean);
            assert!(highest(&m) < rest + 0.1, "{switch} {on}: over {rest}");
        }
    }
}
