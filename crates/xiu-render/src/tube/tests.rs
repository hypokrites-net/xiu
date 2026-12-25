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
        "self.painter.set_tube(level);",
        "self.painter.tube_over_page=self.page.is_some();",
        // the page is still drawn behind the text while that is switched
        "chrome.overlay&&!self.painter.switching(),",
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
    let u = look.uniform((640, 400), 2.0, 0.5, true);
    assert_eq!(&u[..2], &[640.0, 400.0]);
    assert_eq!((u[2], u[3]), (look.half.0 as f32, look.half.1 as f32));
    assert_eq!(u[7], (PITCH_PX * 2.0) as f32);
    assert_eq!(u[11], (HALO_PX * 2.0) as f32);
    assert_eq!(&u[13..19], &[5.0, 12.0, 0.5, 1.0, 1.0, 1.0]);
    assert_eq!((u[19], u[20]), (look.bend as f32, look.low as f32));
    assert_eq!(&u[21..], &[0.0; 3]);
    assert_eq!(
        look.uniform((640, 400), 2.0, 0.5, false)[16..18],
        [0.0, 1.0]
    );
    let sent = bytes(u);
    assert_eq!(&sent[..4], &640f32.to_le_bytes());
    assert_eq!(&sent[60..64], &0.5f32.to_le_bytes());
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
}
