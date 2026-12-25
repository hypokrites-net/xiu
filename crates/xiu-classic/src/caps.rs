//! The host terminal's colour depth and the downgrade of a cell's colour to it.

use xiu_term::cell::{Color, ColorKind};

/// How many colours the host shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Depth {
    /// No colour at all (`TERM=dumb`, a VT100, `NO_COLOR`): the style only.
    Mono,
    /// The 16 ANSI colours (the Linux console, a plain `xterm`).
    Ansi16,
    /// xterm's 256 (`*-256color`).
    Ansi256,
    /// 24-bit (`COLORTERM=truecolor`, Windows Terminal).
    Truecolor,
}

impl Depth {
    /// The depth this process's environment names.
    pub fn detect() -> Depth {
        Self::detect_with(|k| std::env::var(k).ok(), cfg!(windows))
    }

    /// The depth from the variables `var` reads; `windows`: a console host with no `TERM` (its VT mode takes 256).
    pub fn detect_with(var: impl Fn(&str) -> Option<String>, windows: bool) -> Depth {
        let term = var("TERM").map(|t| t.to_ascii_lowercase());
        let term = term.as_deref().filter(|t| !t.is_empty());
        if var("NO_COLOR").is_some_and(|v| !v.is_empty()) || term == Some("dumb") {
            return Depth::Mono;
        }
        let colorterm = var("COLORTERM").unwrap_or_default().to_ascii_lowercase();
        if colorterm == "truecolor" || colorterm == "24bit" {
            return Depth::Truecolor;
        }
        if term.is_some_and(|t| t.ends_with("-direct")) || var("WT_SESSION").is_some() {
            return Depth::Truecolor;
        }
        match term {
            Some(t) if t.contains("256color") => Depth::Ansi256,
            Some(t) if t.starts_with("vt") && !t.contains("color") => Depth::Mono,
            Some(_) => Depth::Ansi16,
            None if windows => Depth::Ansi256,
            None => Depth::Ansi16,
        }
    }
}

const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

fn dist(a: [u8; 3], b: [u8; 3]) -> u32 {
    a.iter()
        .zip(b)
        .map(|(&x, y)| (x as i32 - y as i32).pow(2) as u32)
        .sum()
}

fn cube_level(v: u8) -> usize {
    (0..6)
        .min_by_key(|&i| (CUBE[i] as i32 - v as i32).abs())
        .unwrap_or(0)
}

/// The nearest of xterm's 256 colours from 16 up (the 6×6×6 cube and the 24 greys).
pub fn rgb_to_256(rgb: [u8; 3]) -> u8 {
    let [r, g, b] = rgb.map(cube_level);
    let cube = [CUBE[r], CUBE[g], CUBE[b]];
    let cube_index = 16 + 36 * r + 6 * g + b;
    // Minimize squared RGB distance to the grey ramp by rounding the mean
    // channel to its nearest step, with ties at the lower index.
    let sum = rgb.iter().map(|&v| i32::from(v)).sum::<i32>();
    let grey_i = ((sum - 3 * 8 + 14) / 30).clamp(0, 23) as u8;
    let grey = 8 + 10 * grey_i;
    if dist(rgb, [grey; 3]) < dist(rgb, cube) {
        232 + grey_i
    } else {
        cube_index as u8
    }
}

/// The nearest of the 16 ANSI colours, as `palette` shows them.
pub fn nearest_16(rgb: [u8; 3], palette: &[[u8; 3]; 256]) -> u8 {
    (0..16u8)
        .min_by_key(|&i| dist(rgb, palette[i as usize]))
        .unwrap_or(7)
}

/// Appends the SGR parameters of a colour at `depth` (`;`-led), nothing for the default or in [`Depth::Mono`].
pub fn push_sgr(out: &mut String, c: Color, fg: bool, depth: Depth, palette: &[[u8; 3]; 256]) {
    use std::fmt::Write;
    if depth == Depth::Mono {
        return;
    }
    let (base, bright, ext) = if fg { (30, 90, 38) } else { (40, 100, 48) };
    let sixteen = |out: &mut String, i: u8| {
        let _ = if i < 8 {
            write!(out, ";{}", base + i as u32)
        } else {
            write!(out, ";{}", bright + (i as u32 - 8))
        };
    };
    match c.kind() {
        ColorKind::Default => {}
        ColorKind::Indexed(i) if i < 16 => sixteen(out, i),
        ColorKind::Indexed(i) => match depth {
            Depth::Ansi16 => sixteen(out, nearest_16(palette[i as usize], palette)),
            _ => {
                let _ = write!(out, ";{ext};5;{i}");
            }
        },
        ColorKind::Rgb(rgb) => match depth {
            Depth::Truecolor => {
                let _ = write!(out, ";{ext};2;{};{};{}", rgb[0], rgb[1], rgb[2]);
            }
            Depth::Ansi256 => {
                let _ = write!(out, ";{ext};5;{}", rgb_to_256(rgb));
            }
            _ => sixteen(out, nearest_16(rgb, palette)),
        },
    }
}
