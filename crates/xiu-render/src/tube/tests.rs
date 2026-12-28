use super::*;

const SIZE: (u32, u32) = (1280, 720);

fn levels() -> impl Iterator<Item = f64> {
    (0..=1000).map(|i| f64::from(i) / 1000.0)
}

#[test]
fn level_0_is_nothing_and_level_1_is_the_picture_as_it_is() {
    for scale in [1.0, 1.5, 2.0] {
        let dark = Look::at(0.0, SIZE, scale);
        assert_eq!((dark.beam, dark.fade), (0.0, 0.0), "{scale}");
        let clear = Look::at(1.0, SIZE, scale);
        assert_eq!(
            clear,
            Look {
                half: (0.5, 0.5),
                gain: 1.0,
                ground: 0.0,
                scan: 0.0,
                band: 0.02 + 1.13,
                band_gain: 0.0,
                glow: 0.0,
                beam: 0.0,
                fade: 1.0,
                picture: 1.0,
                bend: 1.0,
                low: 1.0,
            },
            "{scale}"
        );
    }
    // a level that is no number, or past an end, is an end
    assert_eq!(Look::at(f64::NAN, SIZE, 1.0), Look::at(1.0, SIZE, 1.0));
    assert_eq!(Look::at(7.0, SIZE, 1.0), Look::at(1.0, SIZE, 1.0));
    assert_eq!(Look::at(-1.0, SIZE, 1.0), Look::at(0.0, SIZE, 1.0));
}

#[test]
fn the_beam_stands_alone_then_the_width_grows_evenly_and_the_height_by_a_factor() {
    // the beam: up in the first part of its time, then alone at full, the lit area one dot
    let alone = Look::at(0.8 * BEAM, SIZE, 1.0);
    assert_eq!((alone.beam, alone.fade), (1.0, 1.0));
    assert!((alone.half.0 * 1280.0 - DOT_PX).abs() < 1e-9, "{alone:?}");
    assert!((alone.half.1 * 720.0 - LINE_PX).abs() < 1e-9, "{alone:?}");
    assert_eq!(Look::at(BEAM, SIZE, 1.0).half, alone.half);
    // the opening, in ten equal steps of time: the width by equal amounts, the height by
    // equal factors, both full at the same moment
    let at = |tenth: u32| Look::at(BEAM + (OPEN - BEAM) * f64::from(tenth) / 10.0, SIZE, 1.0).half;
    let (step, factor) = (at(1).0 - at(0).0, at(1).1 / at(0).1);
    assert!(step > 0.04 && factor > 1.5, "{step} {factor}");
    for tenth in 1..10 {
        let (before, now) = (at(tenth - 1), at(tenth));
        assert!((now.0 - before.0 - step).abs() < 1e-12, "{tenth}: width");
        assert!((now.1 / before.1 - factor).abs() < 1e-9, "{tenth}: height");
    }
    let (w, h) = at(10);
    assert!(
        (w - 0.5).abs() < 1e-12 && (h - 0.5).abs() < 1e-12,
        "{w} {h}"
    );
    assert_eq!(Look::at(OPEN, SIZE, 1.0).half, (0.5, 0.5));
    // half-way the width is half open and the height still a thin band: the corners run along
    // a curve, not a straight line
    let (w, h) = at(5);
    assert!((w - 0.25).abs() < 0.003 && h < 0.03, "{w} {h}");
    // the beam is gone before the picture is half open, the glow and the line's ground when
    // it is open
    assert_eq!(Look::at(BEAM + 0.4 * (OPEN - BEAM), SIZE, 1.0).beam, 0.0);
    let open = Look::at(OPEN, SIZE, 1.0);
    assert_eq!((open.glow, open.ground), (0.0, 0.0));
    assert_eq!(alone.ground, GROUND);
    // while the lit area is low it is the light of the picture's columns alone; the picture
    // itself comes through from a twentieth of the height and is alone from a third
    for level in levels() {
        let look = Look::at(level, SIZE, 1.0);
        let share = 2.0 * look.half.1;
        if look.picture == 0.0 {
            assert!(share <= PICTURE_FROM + 1e-12, "{level}: {share}");
        } else if look.picture == 1.0 {
            assert!(share >= PICTURE_BY - 1e-12, "{level}: {share}");
        } else {
            assert!(
                share > PICTURE_FROM && share < PICTURE_BY,
                "{level}: {share}"
            );
        }
    }
    assert_eq!(
        at(5).1 * 2.0 < PICTURE_FROM,
        Look::at(0.49, SIZE, 1.0).picture == 0.0
    );
    // the line is as bright as it gets up to 3 % of the height and has fallen to the light
    // kept at a third; the scale is bent most while all rows are in one line, not at all open
    assert_eq!(alone.low, 0.0);
    let most = 1.0 - BEND * (720.0f64 / 2.5).ln() / 720.0f64.ln();
    assert!((alone.bend - most).abs() < 1e-12, "{}", alone.bend);
    assert!(most > 0.4 && most < 0.5, "{most}");
    for level in levels() {
        let look = Look::at(level, SIZE, 1.0);
        let share = 2.0 * look.half.1;
        assert_eq!(look.low == 0.0, share <= LINE_BRIGHT + 1e-12, "{level}");
        assert_eq!(look.low == 1.0, share >= PICTURE_BY - 1e-12, "{level}");
        assert!((0.4..=1.0).contains(&look.bend), "{level}: {}", look.bend);
    }
    // The line's light is kept: what is left of it, over the area lit, is never more than at
    // its brightest, and evenly less the larger the area (the picture's own light takes over).
    let falling: Vec<(f64, f64)> = levels()
        .map(|level| Look::at(level, SIZE, 1.0))
        .filter(|look| look.low > 0.0 && look.low < 1.0)
        .map(|look| (4.0 * look.half.0 * look.half.1, look.low))
        .collect();
    assert!(falling.len() > 100, "{}", falling.len());
    let left = |&(lit, low): &(f64, f64)| (1.0 - low) * lit;
    let rate = |a: &(f64, f64), b: &(f64, f64)| (left(a) - left(b)) / (b.0 - a.0);
    let first = rate(&falling[0], &falling[1]);
    assert!(first > 0.0 && first < 0.1, "{first}");
    for pair in falling.windows(2) {
        assert!(left(&pair[1]) < left(&pair[0]), "{pair:?}");
        assert!(left(&pair[0]) <= falling[0].0, "{pair:?}");
        assert!((rate(&pair[0], &pair[1]) - first).abs() < 1e-9, "{pair:?}");
    }
    // at twice the scale the dot and the line are twice as many pixels
    let big = Look::at(BEAM, SIZE, 2.0);
    assert!((big.half.0 - 2.0 * alone.half.0).abs() < 1e-12);
    assert!((big.half.1 - 2.0 * alone.half.1).abs() < 1e-12);
}

#[test]
fn it_settles_only_at_the_end_and_no_level_jumps() {
    let early = Look::at(SETTLE, SIZE, 1.0);
    assert_eq!(
        (early.gain, early.scan, early.band_gain),
        (GAIN, SCAN, BAND)
    );
    let mut last = Look::at(0.0, SIZE, 1.0);
    for level in levels().skip(1) {
        let look = Look::at(level, SIZE, 1.0);
        assert!(look.half.0 >= last.half.0, "{level}: narrower");
        assert!(look.half.1 >= last.half.1, "{level}: lower");
        assert!(
            look.gain <= last.gain && look.picture >= last.picture,
            "{level}"
        );
        assert!(look.scan <= last.scan && look.band >= last.band, "{level}");
        // a thousandth of the way never changes anything by more than a little
        for (name, a, b, most) in [
            ("width", look.half.0, last.half.0, 0.002),
            ("height", look.half.1, last.half.1, 0.005),
            ("gain", look.gain, last.gain, 0.005),
            ("ground", look.ground, last.ground, 0.005),
            ("picture", look.picture, last.picture, 0.03),
            ("bend", look.bend, last.bend, 0.005),
            ("low", look.low, last.low, 0.03),
            ("scan", look.scan, last.scan, 0.005),
            ("band", look.band, last.band, 0.005),
            ("band's gain", look.band_gain, last.band_gain, 0.005),
            ("glow", look.glow, last.glow, 0.005),
            ("beam", look.beam, last.beam, 0.03),
            ("fade", look.fade, last.fade, 0.03),
        ] {
            assert!((a - b).abs() <= most, "{level}: {name} from {b} to {a}");
        }
        last = look;
    }
}

/// The relative luminance of an sRGB level.
fn luminance(level: f64) -> f64 {
    if level <= 0.04045 {
        level / 12.92
    } else {
        ((level + 0.055) / 1.055).powf(2.4)
    }
}

#[test]
fn the_light_added_stays_inside_the_limits_for_photosensitive_people() {
    // The ground of the line: far under a tenth of full luminance at every level, so it is
    // no flash however large the lit area is, and gone when that is open.
    for level in levels() {
        let look = Look::at(level, SIZE, 1.0);
        let ground = luminance(look.ground);
        assert!(ground < 0.03, "{level}: {ground}");
        assert!((0.0..=1.0).contains(&look.beam), "{level}");
        assert!((0.0..=1.0).contains(&look.glow), "{level}");
    }
    // The beam: its ring is under a tenth of full luminance everywhere, its core from 4 px
    // on, so what flashes of it is a disc of 8 px.
    assert!(luminance(0.3) < 0.1);
    let bump = |away: f64| (1.0 + away * away).powi(-2);
    let far = bump(4.0 / BEAM_CORE_PX) + 0.3 * bump((4.0 / BEAM_RING_PX).sqrt());
    assert!(luminance(far) < 0.1, "{far}");
}

/// No window surface in tests: these are the places where the renderer's own frame takes the
/// switch in over a page, each of them kept as it is written (the painter's part is drawn and
/// measured in the golden tests).
#[test]
fn the_renderer_s_frame_draws_the_switch_over_a_page() {
    let flat = |s: &str| s.split_whitespace().collect::<String>();
    let renderer = flat(include_str!("../lib.rs"));
    for part in [
        "self.painter.set_tube(moment);",
        "self.painter.tube_over_page=self.page.is_some();",
        // the page is still drawn behind the text while that is switched
        "self.painter.place_page(chrome.overlay);self.errors.step();page.draw(",
        "self.painter.text_covers(chrome.overlay),",
        // and the text after it, before the symbols
        "self.painter.tube_after_page(&self.device,&self.queue,&target);\
         self.painter.symbols_after_page(&self.device,&self.queue,&target);",
    ] {
        assert!(renderer.contains(part), "{part}");
    }
}

#[test]
fn the_uniform_is_what_the_shader_reads() {
    let look = Look::at(0.8, (640, 400), 2.0);
    let u = look.uniform(&Beam::STILL, (640, 400), 2.0, 0.5, true);
    assert_eq!(&u[..2], &[640.0, 400.0]);
    assert_eq!((u[2], u[3]), (look.half.0 as f32, look.half.1 as f32));
    assert_eq!(u[7], (PITCH_PX * 2.0) as f32);
    assert_eq!(u[11], (HALO_PX * 2.0) as f32);
    assert_eq!(&u[13..19], &[5.0, 12.0, 0.5, 1.0, 1.0, 1.0]);
    assert_eq!((u[19], u[20]), (look.bend as f32, look.low as f32));
    // a steady beam: how its shaking would be drawn, and none of it
    assert_eq!(&u[21..24], &[DARKER as f32, HUNT_ROWS as f32, 0.0]);
    assert_eq!(&u[24..], &[0.0; 8]);
    assert_eq!(
        look.uniform(&Beam::STILL, (640, 400), 2.0, 0.5, false)[16..18],
        [0.0, 1.0]
    );
    let sent = bytes(u);
    assert_eq!(&sent[..4], &640f32.to_le_bytes());
    assert_eq!(&sent[60..64], &0.5f32.to_le_bytes());
    assert_eq!(&sent[84..88], &(DARKER as f32).to_le_bytes());
    // the shader's struct is as large as the bytes sent, field for field
    let text = include_str!("../tube.wgsl");
    let body = text
        .split_once("struct Tube {")
        .and_then(|(_, rest)| rest.split_once('}'))
        .map(|(body, _)| body)
        .expect("the struct is in the shader");
    let size: usize = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("//"))
        .filter_map(|line| line.strip_suffix(','))
        .map(|field| match field.rsplit_once(": ").expect("a field").1 {
            "vec2f" => 8,
            "f32" => 4,
            other => panic!("{other}"),
        })
        .sum();
    assert_eq!(size, sent.len());
    // The pairs of the shaking beam begin where the shader's rules put a pair: at a multiple
    // of 8 bytes, the three single numbers before them filling the gap.
    let fields: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("//"))
        .filter_map(|line| line.strip_suffix(','))
        .collect();
    assert_eq!(
        fields[19..],
        [
            "darker: f32",
            "hunt_rows: f32",
            "shapes: f32",
            "off: vec2f",
            "swell: vec2f",
            "hunt: vec2f",
            "hum: vec2f"
        ]
    );
    let before: usize = fields[..22]
        .iter()
        .map(|field| if field.ends_with("vec2f") { 8 } else { 4 })
        .sum();
    assert_eq!((before, before % 8), (96, 0));
}

#[test]
fn the_shaking_beam_is_given_to_the_shader_in_pixels() {
    let beam = Beam {
        off: (0.005, -0.004),
        past: (0.003, -0.002),
        swell: (0.002, 0.004),
        hunt: (0.006, -0.002),
        hum: (-0.001, 0.0015),
    };
    // a wide tab and a tall one: the beam's own place is measured by the smaller side, so the
    // dot is never further off than that share of the height, nor a row than that of the width
    for (size, side) in [((640, 400), 400.0), ((400, 640), 400.0)] {
        let look = Look::at(0.5, size, 1.0);
        let steady = look.uniform(&Beam::STILL, size, 1.0, 0.25, false);
        let u = look.uniform(&beam, size, 1.0, 0.25, false);
        // of the steady look only the lit area's size is touched: its ends and its height
        // past their mark, as shares of the tab
        assert_eq!(u[..2], steady[..2]);
        assert_eq!(u[4..24], steady[4..24]);
        assert_eq!(
            (u[2], u[3]),
            ((look.half.0 + 0.003) as f32, (look.half.1 - 0.002) as f32)
        );
        assert_eq!(
            u[24..28],
            [(0.005 * side) as f32, (-0.004 * side) as f32, 0.002, 0.004]
        );
        // The rows' waves are shares of the sweep, which is as far open as the line is long:
        // all the tab's width when the picture is open, half of that half-way there, and
        // nothing while the dot stands alone, whatever a turned switch has carried into it.
        let w = f64::from(size.0);
        let waves = [0.006 * w, -0.002 * w, -0.001 * w, 0.0015 * w];
        for (level, sweep) in [
            (0.0, 0.0),
            (0.6 * BEAM, 0.0),
            (BEAM, 0.0),
            (BEAM + 0.25 * (OPEN - BEAM), 0.25),
            (BEAM + 0.5 * (OPEN - BEAM), 0.5),
            (OPEN, 1.0),
            (0.95, 1.0),
        ] {
            for scale in [1.0, 2.0] {
                let u = Look::at(level, size, scale).uniform(&beam, size, scale, 0.25, false);
                for (given, wave) in u[28..].iter().zip(waves) {
                    let px = wave * sweep;
                    assert!(
                        (f64::from(*given) - px).abs() < 1e-4,
                        "{size:?} at {level}, scale {scale}: {given}, not {px}"
                    );
                    if sweep == 0.0 || sweep == 1.0 {
                        assert_eq!(*given, px as f32, "{size:?} at {level}");
                    }
                }
            }
        }
    }
    // however far behind its mark, something of the lit area is there: half of what it starts
    // with, at every scale
    for scale in [1.0, 2.0] {
        let thin = Look::at(BEAM, SIZE, scale);
        let behind = Beam {
            past: (-0.4, -0.4),
            ..Beam::STILL
        };
        let u = thin.uniform(&behind, SIZE, scale, 0.0, false);
        assert_eq!(
            (u[2], u[3]),
            (
                (0.5 * DOT_PX * scale / 1280.0) as f32,
                (0.5 * LINE_PX * scale / 720.0) as f32
            )
        );
    }
    // with a steady beam the lit area is the look's own, to the digit
    for level in levels() {
        let look = Look::at(level, SIZE, 1.5);
        let u = look.uniform(&Beam::STILL, SIZE, 1.5, 0.0, false);
        assert_eq!((u[2], u[3]), (look.half.0 as f32, look.half.1 as f32));
    }
}

#[test]
fn the_circuits_reckon_with_the_stages_that_are_drawn_and_stay_inside_the_limits_in_pixels() {
    use xiu_core::overlay::{LINE_FROM, OPEN_FROM, TUBE_OFF_MS, TUBE_ON_MS, Tube, wave};
    // the line opens and the picture is open at the levels the circuits take them to be
    assert_eq!((LINE_FROM, OPEN_FROM), (BEAM, OPEN));
    // darker by under a twentieth, however much light the picture has
    let most = xiu_core::overlay::Beam::at(false, 0.0, 1).swell;
    assert!(DARKER * (most.0 + most.1) < 0.05, "{most:?}");
    // In pixels, as the shader is given them: over whole switches of forty numbers, both ways,
    // and over switches turned round again and again, on a wide tab, a nearly square one, a
    // tall one and a very wide one at a larger scale, the dot is never more than 1 % of the
    // tab's height off its place and nothing of a row more than 1.5 % of its width.
    for (size, scale) in [
        ((1280u32, 720u32), 1.0),
        ((800, 760), 1.0),
        ((500, 900), 1.0),
        ((2560, 1080), 1.5),
    ] {
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let (mut dot, mut row, mut gained) = (0.0f64, 0.0f64, 0.0f64);
        let mut held = |moment: Moment, what: &str| {
            let look = Look::at(moment.level, size, scale);
            let u = look
                .uniform(&moment.beam, size, scale, 0.0, false)
                .map(f64::from);
            // the beam's own place
            let place = u[24].hypot(u[25]);
            assert!(place <= 0.01 * h, "{size:?} {what}: {place}");
            // The dot alone, where the shader draws it: at the beam's place, shifted as the
            // row it stands in is, by the oscillator's wave and by the hum's bend there.
            if moment.level <= BEAM {
                let down = 0.5 + u[25] / h;
                let shifted = u[28] * wave(HUNT_ROWS * down)
                    + u[29] * wave(HUNT_ROWS * down + 0.25)
                    + u[30] * wave(down)
                    + u[31] * wave(down + 0.25);
                let off = (u[24] + shifted).hypot(u[25]);
                dot = dot.max(off / h);
                assert!(off <= 0.01 * h, "{size:?} {what}: the dot {off}");
            }
            // a row: the beam's place, the lit area's end past its mark and too large by
            // what full light adds, and the row's own shift at its worst
            let end = (u[2] - look.half.0).abs() * w;
            let larger = u[2] * (u[26] + u[27]) * w;
            let waves = (u[28].hypot(u[29]) + u[30].hypot(u[31])) * 1.07;
            let shift = u[24].abs() + end + larger + waves;
            row = row.max(shift / w);
            assert!(shift <= 0.015 * w, "{size:?} {what}: {shift}");
            // All the light the shaking adds: what the lit area gains while its ends and its
            // height are past their mark, under four thousandths of the tab.
            let more = 4.0 * (u[2] * u[3] - look.half.0 * look.half.1);
            gained = gained.max(more);
            assert!(more < 0.004, "{size:?} {what}: larger by {more}");
        };
        for number in 1..=40u64 {
            // odd numbers go on, even ones off, as in a window that starts hidden; the numbers
            // before this one were played with nobody looking
            let on = number % 2 == 1;
            let mut tube = Tube::new(false);
            for before in 1..number {
                tube.follow(before % 2 == 1, before * 1000, true);
                assert_eq!(
                    tube.follow(before % 2 == 1, before * 1000 + 450, true),
                    None
                );
            }
            assert_eq!(tube.switch(), number - 1);
            let from = number * 1000;
            for ms in 0..TUBE_ON_MS.max(TUBE_OFF_MS) {
                let Some(moment) = tube.follow(on, from + ms, true) else {
                    panic!("{number} {ms}: at rest early");
                };
                held(moment, &format!("switch {number} at {ms} ms"));
            }
        }
        // Turned round again and again: what one switch leaves the beam with is carried into
        // the next, the rows' waves into the dot's time too.
        for gap in [61u64, 97, 143, 211] {
            for first in [false, true] {
                let mut tube = Tube::new(first);
                let mut moved = 0;
                for now in 0..4000u64 {
                    let presses = now.min(3400) / gap + 1;
                    let shown = first ^ (presses % 2 == 1);
                    if let Some(moment) = tube.follow(shown, now, true) {
                        held(moment, &format!("every {gap} ms from {first}, at {now}"));
                        moved += 1;
                    }
                }
                assert!(!tube.moving() && moved > 2000, "{gap} {first}: {moved}");
            }
        }
        eprintln!(
            "{size:?} at scale {scale}: the dot up to {:.2} % of the height off, a row up to \
             {:.2} % of the width, the lit area up to {:.3} % of the tab larger",
            100.0 * dot,
            100.0 * row,
            100.0 * gained
        );
        assert!(
            dot > 0.003 && row > 0.005 && gained > 0.0,
            "nothing shakes: {dot} {row} {gained}"
        );
    }
}

#[test]
fn the_shader_reckons_no_wave_of_the_graphics_card_s_own() {
    // The rows' wave is made of parabolas (xiu-core's `wave`), as the rest is of sums,
    // products, quotients and square roots: a sine differs from card to card.
    let text = include_str!("../tube.wgsl");
    let code: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for word in [
        "sin(", "cos(", "tan(", "exp(", "exp2(", "pow(", "log(", "log2(",
    ] {
        assert!(!code.contains(word), "{word}");
    }
    let flat: String = code.split_whitespace().collect();
    assert!(
        flat.contains("fnwave(turns:f32)->f32{letu=2.*fract(turns)-1.;return4.*u*(1.-abs(u));}")
    );
    // and the picture is only ever read at places held inside it
    let reads: Vec<&str> = code.matches("textureLoad(console, ").collect();
    assert_eq!(reads.len(), 2);
    let place = "textureLoad(console, vec2i(column, row), 0)";
    assert_eq!(code.matches(place).count(), 2);
    // the pressed picture likewise, at the four places about one
    assert_eq!(code.matches("textureLoad(pressed, ").count(), 4);
    for held in [
        "let column = clamp(i32(at.x), 0, size.x - 1);",
        "for (var row = 0; row < size.y; row++) {",
        "let begin = max(vec2i(floor(first)), vec2i(0));",
        "let end = min(vec2i(ceil(last)), limit + vec2i(1));",
        "for (var row = begin.y; row < end.y; row++) {",
        "for (var column = begin.x; column < end.x; column++) {",
        "let a = clamp(vec2i(whole), vec2i(0), most);",
        "let b = clamp(vec2i(whole) + vec2i(1), vec2i(0), most);",
    ] {
        assert!(code.contains(held), "{held}");
    }
}
