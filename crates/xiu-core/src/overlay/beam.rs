//! What a tube television's circuits do to the beam while they come up, and while the supply
//! falls away: the shaking of the picture as the text is switched on and off ([`super::Tube`]).
//! It is not noise. Four circuits are reckoned, each a term with a meaning, and each a function
//! of the time the switch has run and of one seed, the number of the switch: so no two switches
//! are quite alike, and any moment can be reckoned again exactly.
//!
//! Coming on:
//! - The deflection coils ring ([`Circuit::Coils`]). A coil that gets its current swings the beam
//!   about its place, and the swing dies away: a damped sine for the horizontal coil, a slower
//!   one for the vertical. The dot trembles; when the line opens, its ends and its height swing a
//!   little past their mark and come back.
//! - The high voltage climbs, and sags under the picture's light ([`Circuit::Voltage`]). Under
//!   its mark the beam is bent further and is weaker: the picture is a little too large and a
//!   little too dark, and the more light it has to give, the more.
//! - The horizontal oscillator hunts before it locks ([`Circuit::Oscillator`]): the rows are
//!   shifted sideways by a wave that runs through them and dies out, so the picture's edges are
//!   ragged for a moment.
//! - The mains hum ([`Circuit::Mains`]): one slow, weak bend of the picture, the last to fade.
//!
//! Going off, the supply falls away: the hum and the sag come back, the coils lose their hold
//! (the line's ends and its height waver, the line trembles), and the dot drifts off before it
//! goes out.
//!
//! Everything is small ([`Beam::dot_off`], [`Beam::row_off`]), and coming on all of it is gone
//! when the picture is clear. The numbers here have no unit but the tab's own size; how they are
//! drawn is xiu-render's.

use super::{TUBE_OFF_MS, TUBE_ON_MS};
use std::f64::consts::TAU;

/// The share of a switch's way at which the dot's time ends and the line opens, and the share at
/// which the picture fills the tab, as xiu-render draws the levels (its tests hold both to it).
pub const LINE_FROM: f64 = 0.11;
pub const OPEN_FROM: f64 = 0.87;

/// How far the ringing coils swing the beam at most, across and down, as a share of the tab's
/// smaller side; and how far the line's ends and its height swing past their mark, as shares of
/// the tab's width and height.
pub const DOT_SWING: f64 = 0.0065;
pub const LINE_SWING: (f64, f64) = (0.003, 0.0025);
/// Going off: how far the line's ends and its height waver, how far the line trembles across and
/// down, and how far the dot drifts before it goes out.
pub const LOOSE: (f64, f64) = (0.003, 0.002);
pub const TREMBLE: (f64, f64) = (0.002, 0.003);
pub const DRIFT: f64 = 0.006;
/// How much too large the picture is with the high voltage at its lowest: a dark picture, and
/// what a picture of full light adds.
pub const LOW: f64 = 0.002;
pub const SAG: f64 = 0.004;
/// The wave of the hunting oscillator at its strongest, as a share of the tab's width, and how
/// many of its crests lie between the tab's top and its bottom.
pub const HUNT: f64 = 0.008;
pub const HUNT_ROWS: f64 = 3.0;
/// The hum's bend at its strongest, as a share of the tab's width: one crest over the tab.
pub const HUM: f64 = 0.0015;

/// The four circuits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Circuit {
    Coils,
    Voltage,
    Oscillator,
    Mains,
}

impl Circuit {
    pub const ALL: [Circuit; 4] = [
        Circuit::Coils,
        Circuit::Voltage,
        Circuit::Oscillator,
        Circuit::Mains,
    ];
}

/// Where the circuits have the beam at one moment: all 0 is the steady beam.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beam {
    /// How far the beam stands off its place, across and down: shares of the tab's smaller side.
    pub off: (f64, f64),
    /// How far the lit area's ends and its top and bottom are past their mark: shares of the
    /// tab's width and of its height.
    pub past: (f64, f64),
    /// How much too large the picture is, the high voltage being under its mark: a dark picture,
    /// and what a picture of full light adds. It is darker in the same measure.
    pub swell: (f64, f64),
    /// The wave of the hunting oscillator, which shifts the rows sideways: two waves a quarter
    /// turn apart, as shares of the sweep's width ([`Beam::row`]). The sweep is as far open as
    /// the line is long, the tab's whole width when the picture is open; the dot alone has no
    /// rows, so none of this moves it.
    pub hunt: (f64, f64),
    /// The hum's bend, likewise.
    pub hum: (f64, f64),
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 0 up to `from`, 1 from `to` on, evenly between.
fn rise(t: f64, from: f64, to: f64) -> f64 {
    smooth((t - from) / (to - from))
}

/// 1 up to `from`, 0 from `to` on.
fn fall(t: f64, from: f64, to: f64) -> f64 {
    1.0 - rise(t, from, to)
}

/// The angle a swing of `hz` has turned through after `ms`.
fn turned(hz: f64, ms: f64) -> f64 {
    TAU * hz * ms / 1000.0
}

/// One of a switch's own numbers, evenly between 0 and 1: the same for the same switch and
/// place, on every system (whole numbers only).
fn part(seed: u64, place: u64) -> f64 {
    let mut z = seed
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(place.wrapping_mul(0xD1B5_4A32_D192_ED03));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

/// One wave from -1 to 1 for each 1 of `turns`, made of parabolas: sums and products only, so
/// that every graphics card reckons it to the same digit, which it does not for a sine.
pub fn wave(turns: f64) -> f64 {
    let u = 2.0 * (turns - turns.floor()) - 1.0;
    4.0 * u * (1.0 - u.abs())
}

impl Beam {
    /// The steady beam.
    pub const STILL: Beam = Beam {
        off: (0.0, 0.0),
        past: (0.0, 0.0),
        swell: (0.0, 0.0),
        hunt: (0.0, 0.0),
        hum: (0.0, 0.0),
    };

    /// Where the four circuits together have the beam at `level` of a switch that goes on (or
    /// off), the switch with the number `seed`. A whole switch is at its level after a fixed
    /// time, so this is a function of the time it has run; one turned round half-way is taken
    /// as having run as long as a whole one takes to come there.
    pub fn at(on: bool, level: f64, seed: u64) -> Beam {
        Circuit::ALL
            .into_iter()
            .map(|circuit| Beam::of(circuit, on, level, seed))
            .fold(Beam::STILL, Beam::with)
    }

    /// What one circuit alone does.
    pub fn of(circuit: Circuit, on: bool, level: f64, seed: u64) -> Beam {
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            1.0
        };
        // the time the switch has run, and its whole time
        let (t, whole) = if on {
            (level * TUBE_ON_MS as f64, TUBE_ON_MS as f64)
        } else {
            ((1.0 - level) * TUBE_OFF_MS as f64, TUBE_OFF_MS as f64)
        };
        // this switch's own numbers: a strength from `least` to 1, and a side
        let own = |place: u64| part(seed, place);
        let strength = |place: u64, least: f64| least + (1.0 - least) * own(place);
        let side = |place: u64| if own(place) < 0.5 { -1.0 } else { 1.0 };
        // the coils' own swings a second: the horizontal one, and the slower vertical one
        let across = 15.0 + 5.0 * own(0);
        let down = 7.0 + 3.0 * own(1);
        let mut beam = Beam::STILL;
        match (circuit, on) {
            (Circuit::Coils, true) => {
                let (line, open) = (LINE_FROM * whole, OPEN_FROM * whole);
                // nothing swings any more when the picture is open
                let left = fall(t, 0.5 * open, open);
                // the beam about its place, from the moment the coils get their current
                let (ax, ay) = (
                    strength(2, 0.7) * side(3) * left,
                    strength(4, 0.7) * side(5) * left,
                );
                beam.off = (
                    DOT_SWING * ax * (-t / 55.0).exp() * turned(across, t).sin(),
                    DOT_SWING * ay * (-t / 95.0).exp() * turned(down, t).sin(),
                );
                // the sweep, from the moment the line opens: past its mark first, then back
                let s = (t - line).max(0.0);
                beam.past = (
                    LINE_SWING.0
                        * strength(6, 0.7)
                        * left
                        * (-s / 70.0).exp()
                        * turned(across, s).sin(),
                    LINE_SWING.1
                        * strength(7, 0.7)
                        * left
                        * (-s / 110.0).exp()
                        * turned(down, s).sin(),
                );
            }
            (Circuit::Coils, false) => {
                // the picture begins to close, and at the end only the dot is left
                let (close, dot) = ((1.0 - OPEN_FROM) * whole, (1.0 - LINE_FROM) * whole);
                // the sweep wavers the more the less the coils hold, until there is no sweep
                let s = (t - close).max(0.0);
                let loose = rise(t, close, close + 0.5 * whole) * fall(t, dot - 0.1 * whole, dot);
                beam.past = (
                    LOOSE.0 * strength(6, 0.7) * loose * turned(across, s).sin(),
                    LOOSE.1 * strength(7, 0.7) * loose * turned(down, s).sin(),
                );
                // the line trembles, and the dot after it
                let tremble = rise(t, 0.25 * whole, 0.75 * whole);
                // the dot drifts off before it goes out
                let drift = DRIFT * strength(8, 0.6) * rise(t, dot - 0.07 * whole, whole);
                let way = TAU * own(9);
                beam.off = (
                    TREMBLE.0 * strength(2, 0.7) * side(3) * tremble * turned(across, t).sin()
                        + drift * way.cos(),
                    TREMBLE.1 * strength(4, 0.7) * side(5) * tremble * turned(down, t).sin()
                        + drift * way.sin(),
                );
            }
            (Circuit::Voltage, true) => {
                // it climbs to its mark, there when the picture is open; a picture with light
                // pulls it down again as it opens, until the supply holds
                let climb = (-t / 130.0).exp() * fall(t, 0.5 * whole, OPEN_FROM * whole);
                let pulled =
                    rise(t, 0.44 * whole, 0.75 * whole) * fall(t, 0.75 * whole, 0.93 * whole);
                beam.swell = (
                    LOW * strength(10, 0.8) * climb,
                    SAG * strength(11, 0.8) * pulled,
                );
            }
            (Circuit::Voltage, false) => {
                beam.swell = (
                    LOW * strength(10, 0.8) * rise(t, 0.0, 0.8 * whole),
                    SAG * strength(11, 0.8) * rise(t, 0.0, 0.6 * whole),
                );
            }
            (Circuit::Oscillator, true) => {
                // from the moment the line opens; locked a little before the picture is clear
                let line = LINE_FROM * whole;
                let hunting = HUNT
                    * strength(12, 0.75)
                    * rise(t, line, line + 0.27 * whole)
                    * fall(t, 0.67 * whole, 0.955 * whole);
                let angle = side(13) * turned(5.0 + 3.0 * own(14), t) + TAU * own(15);
                beam.hunt = (hunting * angle.cos(), hunting * angle.sin());
            }
            // it runs on as it is until the supply is gone
            (Circuit::Oscillator, false) => {}
            (Circuit::Mains, on) => {
                let hum = HUM
                    * strength(16, 0.7)
                    * if on {
                        rise(t, 0.2 * whole, 0.55 * whole) * fall(t, 0.84 * whole, whole)
                    } else {
                        rise(t, 0.0, 0.35 * whole)
                    };
                let angle = side(17) * turned(1.0 + own(18), t) + TAU * own(19);
                beam.hum = (hum * angle.cos(), hum * angle.sin());
            }
        }
        beam
    }

    /// Both together: every number added.
    pub fn with(self, other: Beam) -> Beam {
        let add = |a: (f64, f64), b: (f64, f64)| (a.0 + b.0, a.1 + b.1);
        Beam {
            off: add(self.off, other.off),
            past: add(self.past, other.past),
            swell: add(self.swell, other.swell),
            hunt: add(self.hunt, other.hunt),
            hum: add(self.hum, other.hum),
        }
    }

    /// The beam on its way from this one to `other`: `share` 0 is exactly this one, 1 exactly
    /// the other.
    pub fn toward(self, other: Beam, share: f64) -> Beam {
        if share >= 1.0 {
            return other;
        }
        let share = share.max(0.0);
        let mix =
            |a: (f64, f64), b: (f64, f64)| (a.0 + (b.0 - a.0) * share, a.1 + (b.1 - a.1) * share);
        Beam {
            off: mix(self.off, other.off),
            past: mix(self.past, other.past),
            swell: mix(self.swell, other.swell),
            hunt: mix(self.hunt, other.hunt),
            hum: mix(self.hum, other.hum),
        }
    }

    /// How far the oscillator's wave and the hum's bend shift the row at `down` (0 the tab's
    /// top, 1 its bottom) sideways, as a share of the sweep's width: of the tab's width when the
    /// picture is open, of less while the line is shorter.
    pub fn row(&self, down: f64) -> f64 {
        self.hunt.0 * wave(HUNT_ROWS * down)
            + self.hunt.1 * wave(HUNT_ROWS * down + 0.25)
            + self.hum.0 * wave(down)
            + self.hum.1 * wave(down + 0.25)
    }

    /// How far the dot is off its place, as a share of the tab's smaller side: the beam's own
    /// place, which is all that moves a dot.
    pub fn dot_off(&self) -> f64 {
        self.off.0.hypot(self.off.1)
    }

    /// The most that anything of the row at `down` is off sideways, as a share of the tab's
    /// width: the beam's own place, the line's end past its mark, the picture too large by the
    /// most a picture of full light makes it, and the row's own shift.
    pub fn row_off(&self, down: f64) -> f64 {
        self.off.0.abs()
            + self.past.0.abs()
            + 0.5 * (self.swell.0.abs() + self.swell.1.abs())
            + self.row(down).abs()
    }
}

#[cfg(test)]
mod tests;
