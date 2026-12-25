use super::super::{Moment, TUBE_TURN_MS, Tube};
use super::*;

/// Every half millisecond of a switch, as levels.
fn levels() -> impl Iterator<Item = f64> {
    (0..=900).map(|i| f64::from(i) / 900.0)
}

const SEEDS: std::ops::Range<u64> = 0..300;

/// The ten numbers of a beam.
fn numbers(beam: &Beam) -> [f64; 10] {
    [
        beam.off.0,
        beam.off.1,
        beam.past.0,
        beam.past.1,
        beam.swell.0,
        beam.swell.1,
        beam.hunt.0,
        beam.hunt.1,
        beam.hum.0,
        beam.hum.1,
    ]
}

/// The largest of a beam's numbers, whatever its sign.
fn size(beam: &Beam) -> f64 {
    numbers(beam).into_iter().map(f64::abs).fold(0.0, f64::max)
}

/// How far two beams are apart: the largest difference of a number.
fn apart(a: &Beam, b: &Beam) -> f64 {
    let pairs = numbers(a).into_iter().zip(numbers(b));
    pairs.map(|(a, b)| (a - b).abs()).fold(0.0, f64::max)
}

/// The most that any row is off sideways.
fn rows_off(beam: &Beam) -> f64 {
    (0..=96)
        .map(|i| beam.row_off(f64::from(i) / 96.0))
        .fold(0.0, f64::max)
}

#[test]
fn the_wave_is_made_of_parabolas_between_minus_1_and_1() {
    assert_eq!(
        (wave(0.0), wave(0.25), wave(0.5), wave(0.75)),
        (0.0, -1.0, 0.0, 1.0)
    );
    for i in -2000..=2000 {
        let turns = f64::from(i) / 1000.0;
        let here = wave(turns);
        assert!((-1.0..=1.0).contains(&here), "{turns}: {here}");
        // one wave for each 1, the second half the first one upside down
        assert!((here - wave(turns + 1.0)).abs() < 1e-12, "{turns}");
        assert!((here + wave(turns + 0.5)).abs() < 1e-12, "{turns}");
        // no step in it: a thousandth of a turn is never more than 8 thousandths of its height
        assert!(
            (wave(turns + 0.001) - here).abs() <= 0.008 + 1e-12,
            "{turns}"
        );
        // two of them a quarter turn apart, as a wave that runs is drawn: together never more
        // than 1.07 times the one
        let both = here.hypot(wave(turns + 0.25));
        assert!((1.0 - 1e-12..1.07).contains(&both), "{turns}: {both}");
    }
}

#[test]
fn each_circuit_alone_starts_from_nothing_and_coming_on_it_is_gone_at_the_end() {
    for seed in SEEDS {
        for circuit in Circuit::ALL {
            let on = |level: f64| Beam::of(circuit, true, level, seed);
            let off = |level: f64| Beam::of(circuit, false, level, seed);
            // On: at the first moment nothing is lit, and only the high voltage is anywhere but
            // at its mark: at its lowest. At the last moment every circuit is at its mark, to
            // the digit: the next frame is the still picture, and there is no step to it.
            let first = on(0.0);
            if circuit == Circuit::Voltage {
                assert!((0.8 * LOW..=LOW).contains(&first.swell.0), "{seed}");
                assert_eq!(first.swell.1, 0.0, "{seed}");
            } else {
                assert_eq!(first, Beam::STILL, "{circuit:?} {seed}");
            }
            assert_eq!(on(1.0), Beam::STILL, "{circuit:?} {seed}");
            // Off: the first moment is the still picture, to the digit.
            assert_eq!(off(1.0), Beam::STILL, "{circuit:?} {seed}");
            // a level past an end, or one that is no number, is an end
            assert_eq!(on(7.0), on(1.0));
            assert_eq!(on(f64::NAN), on(1.0));
            assert_eq!(off(-1.0), off(0.0));
            // each does its own and nothing else
            for level in levels() {
                for beam in [on(level), off(level)] {
                    let Beam {
                        off,
                        past,
                        swell,
                        hunt,
                        hum,
                    } = beam;
                    let none = (0.0, 0.0);
                    let untouched = match circuit {
                        Circuit::Coils => (swell, hunt, hum) == (none, none, none),
                        Circuit::Voltage => (off, past, hunt, hum) == (none, none, none, none),
                        Circuit::Oscillator => (off, past, swell, hum) == (none, none, none, none),
                        Circuit::Mains => (off, past, swell, hunt) == (none, none, none, none),
                    };
                    assert!(untouched, "{circuit:?} {seed} {level}: {beam:?}");
                }
            }
        }
    }
}

#[test]
fn coming_on_the_coils_ring_and_the_ring_dies_away() {
    for seed in SEEDS {
        let coils = |level: f64| Beam::of(Circuit::Coils, true, level, seed);
        // the dot trembles while it stands alone: it is off its place, both ways
        let dot: Vec<Beam> = levels()
            .filter(|level| *level <= LINE_FROM)
            .map(coils)
            .collect();
        let most = |of: fn(&Beam) -> f64| dot.iter().map(of).fold(0.0, f64::max);
        assert!(most(|b| b.off.0.abs()) > 0.4 * DOT_SWING, "{seed}");
        assert!(most(|b| b.off.1.abs()) > 0.25 * DOT_SWING, "{seed}");
        // while the dot stands alone there is no sweep to swing
        assert!(dot.iter().all(|b| b.past == (0.0, 0.0)), "{seed}");
        // the horizontal coil swings faster than the vertical one: it crosses its place more
        // often before the picture is half open
        let crossings = |of: fn(&Beam) -> f64| {
            let early: Vec<f64> = levels()
                .filter(|level| *level > 0.0 && *level < 0.45)
                .map(|level| of(&coils(level)))
                .collect();
            early.windows(2).filter(|w| w[0] * w[1] < 0.0).count()
        };
        let (across, down) = (crossings(|b| b.off.0), crossings(|b| b.off.1));
        assert!(across > down && down >= 2, "{seed}: {across} {down}");
        // when the line opens, its ends and its height go past their mark first, come back
        // behind it, and each swing is smaller than the one before
        for of in [|b: &Beam| b.past.0, |b: &Beam| b.past.1] {
            let line: Vec<f64> = levels()
                .filter(|level| *level > LINE_FROM)
                .map(|level| of(&coils(level)))
                .collect();
            assert!(line[1] > 0.0, "{seed}: past the mark first");
            let mut swings = vec![0.0f64];
            for pair in line.windows(2) {
                if pair[0] * pair[1] < 0.0 {
                    swings.push(0.0);
                }
                let last = swings.last_mut().unwrap();
                *last = last.max(pair[1].abs());
            }
            assert!(swings.len() >= 3, "{seed}: {swings:?}");
            assert!(swings[0] > 0.4 * LINE_SWING.1, "{seed}: {swings:?}");
            for pair in swings.windows(2) {
                assert!(pair[1] < 0.75 * pair[0], "{seed}: {swings:?}");
            }
        }
        // and nothing swings any more when the picture is open
        for level in levels().filter(|level| *level >= OPEN_FROM) {
            assert_eq!(coils(level), Beam::STILL, "{seed} {level}");
        }
        // the limits of the coils alone
        for level in levels() {
            let beam = coils(level);
            assert!(beam.off.0.abs() <= DOT_SWING && beam.off.1.abs() <= DOT_SWING);
            assert!(beam.past.0.abs() <= LINE_SWING.0 && beam.past.1.abs() <= LINE_SWING.1);
        }
    }
}

#[test]
fn coming_on_the_high_voltage_climbs_and_a_picture_with_light_pulls_it_down_once() {
    for seed in SEEDS {
        let voltage = |level: f64| Beam::of(Circuit::Voltage, true, level, seed).swell;
        let all: Vec<(f64, f64)> = levels().map(voltage).collect();
        // a dark picture: lowest at the start, then only up, at its mark when the picture opens
        for pair in all.windows(2) {
            assert!(pair[1].0 <= pair[0].0, "{seed}: it climbs");
        }
        assert!(all[0].0 >= 0.8 * LOW && all[0].0 <= LOW, "{seed}");
        // what light adds: nothing while the picture is a line, most as it grows tall, gone
        // again before the last of the settling, and never more than once up and once down
        let sag: Vec<f64> = all.iter().map(|swell| swell.1).collect();
        let top = sag.iter().copied().fold(0.0, f64::max);
        assert!((0.8 * SAG..=SAG).contains(&top), "{seed}: {top}");
        let at = sag.iter().position(|s| *s == top).unwrap();
        assert!(sag[..at].windows(2).all(|w| w[1] >= w[0]), "{seed}");
        assert!(sag[at..].windows(2).all(|w| w[1] <= w[0]), "{seed}");
        for (level, swell) in levels().zip(&all) {
            assert!(swell.0 >= 0.0 && swell.1 >= 0.0, "{seed} {level}");
            if level >= OPEN_FROM {
                assert_eq!(swell.0, 0.0, "{seed} {level}");
            }
            if level <= 0.44 || level >= 0.93 {
                assert_eq!(swell.1, 0.0, "{seed} {level}");
            }
        }
    }
}

#[test]
fn coming_on_the_oscillator_hunts_while_the_picture_opens_and_the_hum_fades_last() {
    for seed in SEEDS {
        let strength = |circuit: Circuit, level: f64| {
            let beam = Beam::of(circuit, true, level, seed);
            let (wave, most) = if circuit == Circuit::Oscillator {
                (beam.hunt, HUNT)
            } else {
                (beam.hum, HUM)
            };
            let strength = wave.0.hypot(wave.1);
            assert!(strength <= most + 1e-15, "{circuit:?} {seed} {level}");
            strength
        };
        // the oscillator: nothing while the dot stands alone, strongest while the picture grows
        // tall, locked a little before the picture is clear
        let hunt = |level: f64| strength(Circuit::Oscillator, level);
        for level in levels() {
            let here = hunt(level);
            assert_eq!(
                here == 0.0,
                level <= LINE_FROM || level >= 0.955,
                "{seed} {level}"
            );
            if (0.38..=0.67).contains(&level) {
                assert!(here >= 0.75 * HUNT - 1e-15, "{seed} {level}: {here}");
            }
            // weak when the picture is open: its edges are nearly straight by then
            if level >= OPEN_FROM {
                assert!(here < 0.25 * HUNT, "{seed} {level}: {here}");
            }
            if level >= 0.93 {
                assert!(here < 0.03 * HUNT, "{seed} {level}: {here}");
            }
        }
        // the wave runs through the rows: the row it is highest in moves on with the time
        let crest = |level: f64| {
            let beam = Beam::of(Circuit::Oscillator, true, level, seed);
            let third = |i: i32| f64::from(i) / 300.0 / HUNT_ROWS;
            let highest =
                (0..300).max_by(|a, b| beam.row(third(*a)).total_cmp(&beam.row(third(*b))));
            f64::from(highest.unwrap()) / 300.0
        };
        let moved = (crest(0.5) - crest(0.5 + 20.0 / 450.0)).abs();
        let moved = moved.min(1.0 - moved);
        // 20 ms at 5 to 8 turns a second: a tenth to a sixth of a turn
        assert!((0.08..0.18).contains(&moved), "{seed}: {moved}");
        // the hum: slow to come, and there when everything else is gone
        let hum = |level: f64| strength(Circuit::Mains, level);
        assert_eq!(hum(0.2), 0.0, "{seed}");
        assert!(hum(0.7) >= 0.7 * HUM - 1e-15, "{seed}");
        for level in levels().filter(|level| *level >= 0.955 && *level < 1.0) {
            assert!(hum(level) > 0.0, "{seed} {level}");
            for other in [Circuit::Coils, Circuit::Voltage, Circuit::Oscillator] {
                assert_eq!(Beam::of(other, true, level, seed), Beam::STILL);
            }
        }
        // it fades evenly to nothing
        let last: Vec<f64> = levels().filter(|l| *l >= 0.84).map(hum).collect();
        assert!(last.windows(2).all(|w| w[1] < w[0]), "{seed}");
        assert!(last[last.len() - 2] < 0.001 * HUM, "{seed}");
        // one slow bend: in 20 ms it turns by a twentieth of a turn at most
        let turn = |level: f64| {
            let wave = Beam::of(Circuit::Mains, true, level, seed).hum;
            wave.1.atan2(wave.0) / std::f64::consts::TAU
        };
        let turned = (turn(0.7) - turn(0.7 + 20.0 / 450.0)).abs();
        let turned = turned.min(1.0 - turned);
        assert!((0.019..0.041).contains(&turned), "{seed}: {turned}");
    }
}

#[test]
fn going_off_the_hum_and_the_sag_come_back_the_coils_lose_hold_and_the_dot_drifts() {
    for seed in SEEDS {
        let of = |circuit: Circuit, level: f64| Beam::of(circuit, false, level, seed);
        // the hum and the sag: from nothing, only up, there to the end
        let hum: Vec<f64> = levels()
            .map(|level| of(Circuit::Mains, 1.0 - level).hum)
            .map(|hum| hum.0.hypot(hum.1))
            .collect();
        let swell: Vec<(f64, f64)> = levels()
            .map(|level| of(Circuit::Voltage, 1.0 - level).swell)
            .collect();
        assert!(hum.windows(2).all(|w| w[1] >= w[0] - 1e-15), "{seed}");
        assert!(
            swell
                .windows(2)
                .all(|w| w[1].0 >= w[0].0 && w[1].1 >= w[0].1)
        );
        let (hum, swell) = (hum[900], swell[900]);
        assert!((0.7 * HUM..=HUM + 1e-15).contains(&hum), "{seed}: {hum}");
        assert!((0.8 * LOW..=LOW).contains(&swell.0), "{seed}");
        assert!((0.8 * SAG..=SAG).contains(&swell.1), "{seed}");
        // the oscillator runs on as it is
        for level in levels() {
            assert_eq!(of(Circuit::Oscillator, level), Beam::STILL);
        }
        // the coils: while the picture is open nothing wavers; then the line's ends and its
        // height do, the more the lower it is, and no more when only the dot is left
        let coils = |level: f64| of(Circuit::Coils, level);
        let most = |from: f64, to: f64, of: fn(&Beam) -> f64| {
            levels()
                .filter(|level| (from..=to).contains(level))
                .map(|level| of(&coils(level)))
                .fold(0.0, f64::max)
        };
        assert_eq!(most(OPEN_FROM, 1.0, |b| b.past.0.hypot(b.past.1)), 0.0);
        assert_eq!(most(0.0, LINE_FROM, |b| b.past.0.hypot(b.past.1)), 0.0);
        let early = most(0.7, OPEN_FROM, |b| b.past.0.abs());
        let late = most(0.25, 0.45, |b| b.past.0.abs());
        assert!(late > 0.6 * LOOSE.0 && early < 0.5 * late, "{seed}");
        assert!(
            most(0.25, 0.45, |b| b.past.1.abs()) > 0.6 * LOOSE.1,
            "{seed}"
        );
        // the line trembles, most when it is thin
        assert_eq!(most(0.75, 1.0, |b| b.off.0.hypot(b.off.1)), 0.0, "{seed}");
        assert!(
            most(0.15, 0.4, |b| b.off.1.abs()) > 0.6 * TREMBLE.1,
            "{seed}"
        );
        assert!(
            most(0.15, 0.4, |b| b.off.0.abs()) > 0.6 * TREMBLE.0,
            "{seed}"
        );
        // the dot drifts off before it goes out: one way, further and further
        let tremble = TREMBLE.0.hypot(TREMBLE.1);
        let last = coils(0.0).dot_off();
        assert!(
            last > 0.6 * DRIFT - tremble && last <= DRIFT + tremble,
            "{seed}"
        );
        assert!(coils(LINE_FROM + 0.07).dot_off() <= tremble, "{seed}");
        for circuit in Circuit::ALL {
            for level in levels() {
                let beam = of(circuit, level);
                assert!(beam.past.0.abs() <= LOOSE.0 && beam.past.1.abs() <= LOOSE.1);
                assert!(beam.swell.0 <= LOW && beam.swell.1 <= SAG);
            }
        }
    }
}

#[test]
fn together_the_shifts_stay_small_and_coming_on_they_are_gone_at_the_end() {
    let (mut dot, mut row) = (0.0f64, 0.0f64);
    for seed in SEEDS {
        for on in [true, false] {
            for level in levels() {
                let beam = Beam::at(on, level, seed);
                // the four together are the four added up
                let sum = Circuit::ALL
                    .into_iter()
                    .fold(Beam::STILL, |sum, c| sum.with(Beam::of(c, on, level, seed)));
                assert_eq!(beam, sum, "{on} {seed} {level}");
                // The dot is never more than 1 % of the tab's smaller side off its place, so
                // never more than 1 % of the window's height; nothing of a row more than 1.5 %
                // of the tab's width. The picture is never too small, and too large by 0.6 %
                // at most.
                dot = dot.max(beam.dot_off());
                row = row.max(rows_off(&beam));
                assert!(beam.dot_off() <= 0.01, "{on} {seed} {level}: {beam:?}");
                assert!(rows_off(&beam) <= 0.015, "{on} {seed} {level}: {beam:?}");
                assert!(beam.past.1.abs() <= 0.003, "{on} {seed} {level}");
                assert!(beam.swell.0 >= 0.0 && beam.swell.1 >= 0.0);
                assert!(beam.swell.0 + beam.swell.1 <= LOW + SAG);
            }
        }
        assert_eq!(Beam::at(true, 1.0, seed), Beam::STILL, "{seed}");
        assert_eq!(Beam::at(false, 1.0, seed), Beam::STILL, "{seed}");
        // coming on, the last hundredth is nearly still already: no step to the still picture
        assert!(size(&Beam::at(true, 0.99, seed)) < 0.0001, "{seed}");
    }
    eprintln!(
        "the dot is off by up to {dot:.5} of the smaller side, a row by up to {row:.5} of the width"
    );
    // and they are there: not so small that nothing shakes
    assert!(dot > 0.005 && row > 0.008, "{dot} {row}");
}

#[test]
fn the_same_number_is_the_same_switch_again_and_two_numbers_are_two_switches() {
    for on in [true, false] {
        // the same again, to the digit
        for seed in [0, 1, 2, 77, u64::MAX] {
            for level in levels() {
                assert_eq!(Beam::at(on, level, seed), Beam::at(on, level, seed));
            }
        }
        // any two of the first hundred differ, and clearly: somewhere on the way by more than
        // a pixel of a tab 1000 wide
        for a in 0..100u64 {
            for b in a + 1..100 {
                let most = levels()
                    .step_by(9)
                    .map(|level| apart(&Beam::at(on, level, a), &Beam::at(on, level, b)))
                    .fold(0.0, f64::max);
                assert!(most > 0.001, "{on}: {a} and {b} are apart by {most} only");
            }
        }
    }
    // a switch's own numbers lie evenly between 0 and 1
    let parts: Vec<f64> = (0..4000).map(|i| part(i / 20, i % 20)).collect();
    assert!(parts.iter().all(|p| (0.0..1.0).contains(p)));
    let mean = parts.iter().sum::<f64>() / parts.len() as f64;
    let low = parts.iter().filter(|p| **p < 0.25).count();
    assert!(
        (mean - 0.5).abs() < 0.02 && (900..1100).contains(&low),
        "{mean} {low}"
    );
    assert_eq!(part(3, 4), part(3, 4));
    assert!(part(3, 4) != part(4, 3) && part(3, 4) != part(3, 5));
}

/// A tube switched on (from hidden) or off (from shown) at 0.
fn switched(on: bool) -> Tube {
    let mut tube = Tube::new(!on);
    tube.follow(on, 0, true);
    tube
}

#[test]
fn a_tube_gives_each_switch_the_beam_of_its_own_number() {
    let mut tube = Tube::new(false);
    assert_eq!((tube.switch(), tube.beam(0)), (0, Beam::STILL));
    assert_eq!(tube.follow(false, 5, true), None, "at rest: no beam at all");
    let mut seen = Vec::new();
    let mut now = 1000;
    for number in 1..=12u64 {
        let on = number % 2 == 1;
        // a whole switch: every millisecond is the beam of its number at its level
        for ms in 0..TUBE_ON_MS {
            let moment = tube.follow(on, now + ms, true).unwrap();
            let level = ms as f64 / TUBE_ON_MS as f64;
            let level = if on { level } else { 1.0 - level };
            assert!((moment.level - level).abs() < 1e-12, "{number} {ms}");
            assert_eq!(
                moment.beam,
                Beam::at(on, moment.level, number),
                "{number} {ms}"
            );
            assert_eq!(tube.beam(now + ms), moment.beam);
        }
        assert_eq!(tube.switch(), number);
        seen.push(tube.follow(on, now + 200, true).unwrap().beam);
        assert_eq!(tube.follow(on, now + TUBE_ON_MS, true), None);
        assert_eq!(
            tube.beam(now + TUBE_ON_MS),
            Beam::STILL,
            "at rest it is steady"
        );
        now += 1000;
    }
    // no two switches of the same direction are alike
    for a in 0..seen.len() {
        for b in (a + 2..seen.len()).step_by(2) {
            assert!(apart(&seen[a], &seen[b]) > 0.0005, "{a} and {b}");
        }
    }
    // and the same presses at the same times give the same moments again
    let run = || {
        let mut tube = Tube::new(false);
        let mut moments = Vec::new();
        for now in 0..1500u64 {
            let shown = [0, 300, 380, 700].iter().filter(|at| **at <= now).count() % 2 == 1;
            moments.push(tube.follow(shown, now, true));
        }
        moments
    };
    let (first, again) = (run(), run());
    assert!(first == again);
    assert!(first.iter().flatten().any(|m| m.beam != Beam::STILL));
}

#[test]
fn a_switch_turned_round_goes_on_from_where_the_beam_is() {
    let mut steps = 0.0f64;
    for on in [true, false] {
        // the largest step of a plain switch from one millisecond to the next
        let plain = {
            let mut tube = switched(on);
            let beams: Vec<Beam> = (0..TUBE_ON_MS)
                .map(|ms| tube.follow(on, ms, true).unwrap().beam)
                .collect();
            beams
                .windows(2)
                .map(|w| apart(&w[0], &w[1]))
                .fold(0.0, f64::max)
        };
        assert!(plain > 0.0 && plain < 0.001, "{plain}");
        for turn in 1..TUBE_ON_MS {
            let mut tube = switched(on);
            let before = tube.follow(on, turn, true).unwrap();
            // turned: in that same moment the level and the beam are what they were, to the digit
            let Some(turned) = tube.follow(!on, turn, true) else {
                continue;
            };
            assert_eq!(turned, before, "{on} {turn}");
            assert_eq!(tube.switch(), 2);
            let own = |moment: &Moment| Beam::at(!on, moment.level, 2);
            // In 80 ms it is at the new switch's own beam. Turned to on with less than that
            // left, it is there by the end: the still picture follows. Turned to off, the light
            // is out before.
            let left = (1.0 - before.level) * TUBE_ON_MS as f64;
            let within = if on {
                TUBE_TURN_MS
            } else {
                TUBE_TURN_MS.min(left)
            };
            let mut last = turned;
            for ms in 1..=TUBE_ON_MS {
                // where the beam is at this time, asked before the tube is moved to it
                let coming = tube.beam(turn + ms);
                let Some(moment) = tube.follow(!on, turn + ms, true) else {
                    // Turned to on, the beam is steady in the moment the still picture is
                    // drawn, however little of the way was left: nothing of where it was
                    // turned is carried into the end.
                    if !on {
                        assert!(size(&coming) < 1e-12, "{turn} {ms}: {coming:?}");
                    }
                    break;
                };
                assert_eq!(coming, moment.beam);
                if ms as f64 >= within {
                    // from then on it is the new switch's own beam alone
                    assert_eq!(moment.beam, own(&moment), "{on} {turn} {ms}");
                } else {
                    // on the way there no millisecond is a jump: no further than the old and
                    // the new beam move by themselves, and the way between them in 80 ms
                    let step = apart(&last.beam, &moment.beam);
                    steps = steps.max(step);
                    assert!(step <= 2.0 * plain + 0.0006, "{on} {turn} {ms}: {step}");
                    // and it lies between where the beam was and the new switch's own
                    for ((was, new), here) in numbers(&before.beam)
                        .into_iter()
                        .zip(numbers(&own(&moment)))
                        .zip(numbers(&moment.beam))
                    {
                        let (low, high) = (was.min(new), was.max(new));
                        assert!(
                            (low - 1e-15..=high + 1e-15).contains(&here),
                            "{on} {turn} {ms}"
                        );
                    }
                }
                // the limits hold all the way
                assert!(moment.beam.dot_off() <= 0.01, "{on} {turn} {ms}");
                assert!(rows_off(&moment.beam) <= 0.015, "{on} {turn} {ms}");
                last = moment;
            }
            // turned to on, it ends at the still picture without a step, however short its way
            if !on {
                assert!(size(&last.beam) < 0.0002, "{turn}: {last:?}");
            }
        }
    }
    eprintln!("turned round, the beam moves by up to {steps:.6} in a millisecond");
}

#[test]
fn turned_again_and_again_the_beam_never_jumps_and_stays_inside_its_limits() {
    // pressed every 250 ms, every 90 ms, every 33 ms and every 7 ms, from both ends
    for gap in [250u64, 90, 33, 7] {
        for first in [false, true] {
            let mut tube = Tube::new(first);
            let mut last: Option<Moment> = None;
            let mut moved = 0;
            for now in 0..2600u64 {
                let presses = if now < 2000 {
                    now / gap + 1
                } else {
                    2000 / gap + 1
                };
                let shown = first ^ (presses % 2 == 1);
                let moment = tube.follow(shown, now, true);
                if let (Some(was), Some(moment)) = (last, moment) {
                    let step = apart(&was.beam, &moment.beam);
                    assert!(step < 0.0025, "{gap} {first} {now}: {step}");
                    assert!(moment.beam.dot_off() <= 0.01, "{gap} {first} {now}");
                    assert!(rows_off(&moment.beam) <= 0.015, "{gap} {first} {now}");
                    moved += usize::from(moment.beam != Beam::STILL);
                }
                last = moment;
            }
            assert!(!tube.moving(), "{gap} {first}: it ends at rest");
            assert!(moved > 100, "{gap} {first}: {moved}");
        }
    }
}

#[test]
fn without_motion_or_unseen_nothing_shakes_and_the_switches_stay_counted() {
    let mut tube = Tube::new(false);
    // without motion: no moment, no beam, however often it is switched
    for now in 0..40 {
        assert_eq!(tube.follow(now % 2 == 0, now, false), None);
        assert_eq!(tube.beam(now), Beam::STILL);
        assert!(!tube.moving());
    }
    assert_eq!(tube.switch(), 0, "none was played");
    // two switches played, the second turned to rest half-way by motion taken away
    assert!(tube.follow(true, 100, true).is_some());
    assert!(tube.follow(true, 700, true).is_none());
    assert!(tube.follow(false, 800, true).is_some());
    assert!(tube.follow(false, 900, true).unwrap().beam != Beam::STILL);
    assert_eq!(tube.follow(false, 901, false), None);
    assert_eq!((tube.switch(), tube.beam(901)), (2, Beam::STILL));
    // the next one is the third, like neither before it
    let third = tube.follow(true, 1000, true).unwrap();
    assert_eq!((tube.switch(), third.level), (3, 0.0));
    let half = tube.follow(true, 1200, true).unwrap();
    assert_eq!(half.beam, Beam::at(true, half.level, 3));
    // nobody sees it (the window is hidden): at rest at once, and what is switched meanwhile is
    // not played when it is seen again
    tube.end();
    assert!(!tube.moving() && !tube.going_off());
    assert_eq!(tube.beam(1201), Beam::STILL);
    assert_eq!(
        tube.follow(false, 1300, true),
        None,
        "hidden meanwhile: no switch"
    );
    assert_eq!(tube.level(1300), 0.0);
    assert_eq!(tube.switch(), 3);
    // seen again, the next switch is the fourth
    let fourth = tube.follow(true, 1400, true).unwrap();
    assert_eq!((tube.switch(), fourth.level), (4, 0.0));
    tube.end();
    assert_eq!(
        tube.follow(true, 1500, true),
        None,
        "shown, as it was: at rest"
    );
    assert_eq!(tube.level(1500), 1.0);
    // at rest by itself: set to rest for the other state, the count is kept too
    tube.rest(false);
    assert_eq!((tube.switch(), tube.level(1600)), (4, 0.0));
    assert_eq!(tube.follow(false, 1600, true), None);
}
