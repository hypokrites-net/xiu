//! Physical-key layouts shared by the window and the keyboard page.
//! Identifiers use W3C `KeyboardEvent.code` spelling (also winit's `KeyCode` names).
//!
//! The charts in `layouts/` are our own data, written after public descriptions; no file or table of others is in
//! them. A row has what a key gives alone, with Shift, with AltGr and with both, and the levels that Caps Lock
//! changes. `◌` is before a dead accent, `·` is an empty level, `␣` a space and `⍽` a non-breaking space. They follow
//! Microsoft's US (`00000409`), US-International (`00020409`), UK (`00000809`), German (`00000407`), legacy French
//! (`0000040C`), US Dvorak (`00010409`) and Colemak (`00060409`):
//! <https://learn.microsoft.com/en-us/globalization/windows-keyboard-layouts>.

use std::collections::HashMap;
use std::sync::LazyLock;

/// The printable section of an ISO/ANSI keyboard, grouped by physical row.
pub const ROWS: &[&[&str]] = &[
    &[
        "Backquote",
        "Digit1",
        "Digit2",
        "Digit3",
        "Digit4",
        "Digit5",
        "Digit6",
        "Digit7",
        "Digit8",
        "Digit9",
        "Digit0",
        "Minus",
        "Equal",
    ],
    &[
        "KeyQ",
        "KeyW",
        "KeyE",
        "KeyR",
        "KeyT",
        "KeyY",
        "KeyU",
        "KeyI",
        "KeyO",
        "KeyP",
        "BracketLeft",
        "BracketRight",
        "Backslash",
    ],
    &[
        "KeyA",
        "KeyS",
        "KeyD",
        "KeyF",
        "KeyG",
        "KeyH",
        "KeyJ",
        "KeyK",
        "KeyL",
        "Semicolon",
        "Quote",
    ],
    &[
        "IntlBackslash",
        "KeyZ",
        "KeyX",
        "KeyC",
        "KeyV",
        "KeyB",
        "KeyN",
        "KeyM",
        "Comma",
        "Period",
        "Slash",
    ],
    &["Space"],
];

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq, Hash)]
pub enum Layout {
    #[default]
    System,
    Us,
    UsInternational,
    Uk,
    German,
    French,
    Dvorak,
    Colemak,
}

impl Layout {
    pub const ALL: [Self; 8] = [
        Self::System,
        Self::Us,
        Self::UsInternational,
        Self::Uk,
        Self::German,
        Self::French,
        Self::Dvorak,
        Self::Colemak,
    ];

    /// Stable setting / shell command spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Us => "us",
            Self::UsInternational => "us-international",
            Self::Uk => "uk",
            Self::German => "german",
            Self::French => "french",
            Self::Dvorak => "dvorak",
            Self::Colemak => "colemak",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Us => "US",
            Self::UsInternational => "US-International",
            Self::Uk => "UK",
            Self::German => "German",
            Self::French => "French AZERTY",
            Self::Dvorak => "Dvorak",
            Self::Colemak => "Colemak",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|l| l.name().eq_ignore_ascii_case(name) || l.label().eq_ignore_ascii_case(name))
    }

    pub const fn supports_altgr(self) -> bool {
        matches!(
            self,
            Self::UsInternational | Self::Uk | Self::German | Self::French | Self::Colemak
        )
    }

    fn glyph(self, code: &str, mods: LayoutMods) -> Option<Glyph> {
        if self == Self::System {
            return None;
        }
        let key = CHARTS.get(&self)?.get(code)?;
        let plane = usize::from(mods.altgr);
        let shifted = mods.shift ^ (mods.caps && key.caps[plane]);
        Some(key.level[plane * 2 + usize::from(shifted)])
    }

    /// A label for the physical key at the given modifier level. Dead keys show their accent.
    pub fn legend(self, code: &str, mods: LayoutMods) -> Option<char> {
        match self.glyph(code, mods)? {
            Glyph::Text(c) | Glyph::Dead(c) => Some(c),
            Glyph::Empty => None,
        }
    }
}

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
pub struct LayoutMods {
    pub shift: bool,
    pub altgr: bool,
    pub caps: bool,
}

#[derive(Debug, Copy, Clone)]
enum Glyph {
    Empty,
    Text(char),
    Dead(char),
}

#[derive(Debug, Copy, Clone)]
struct KeyLevels {
    level: [Glyph; 4],
    caps: [bool; 2],
}

type Chart = HashMap<&'static str, KeyLevels>;

fn rows(data: &'static str) -> impl Iterator<Item = &'static str> {
    data.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

fn scalar(field: &str) -> char {
    let mut chars = field.chars();
    let c = chars.next().expect("missing layout character");
    assert!(chars.next().is_none(), "extra character in {field}");
    c
}

fn glyph(field: &str) -> Glyph {
    match field {
        "·" => Glyph::Empty,
        "␣" => Glyph::Text(' '),
        "⍽" => Glyph::Text('\u{a0}'),
        dead if dead.starts_with('◌') => Glyph::Dead(scalar(dead.trim_start_matches('◌'))),
        text => Glyph::Text(scalar(text)),
    }
}

fn chart(data: &'static str) -> Chart {
    let mut result = Chart::new();
    for row in rows(data) {
        let mut fields = row.split_whitespace();
        let code = fields.next().expect("missing W3C key");
        let level = std::array::from_fn(|_| glyph(fields.next().expect("missing key level")));
        let caps = match fields.next() {
            Some("-") => [false, false],
            Some("base") => [true, false],
            Some("altgr") => [false, true],
            Some("both") => [true, true],
            _ => panic!("invalid Caps Lock behavior on {code}"),
        };
        assert!(fields.next().is_none(), "extra field on {code}");
        assert!(
            result.insert(code, KeyLevels { level, caps }).is_none(),
            "duplicate {code}"
        );
    }
    result
}

static CHARTS: LazyLock<HashMap<Layout, Chart>> = LazyLock::new(|| {
    [
        (Layout::Us, include_str!("layouts/us.chart")),
        (
            Layout::UsInternational,
            include_str!("layouts/us-international.chart"),
        ),
        (Layout::Uk, include_str!("layouts/uk.chart")),
        (Layout::German, include_str!("layouts/german.chart")),
        (Layout::French, include_str!("layouts/french.chart")),
        (Layout::Dvorak, include_str!("layouts/dvorak.chart")),
        (Layout::Colemak, include_str!("layouts/colemak.chart")),
    ]
    .into_iter()
    .map(|(layout, data)| (layout, chart(data)))
    .collect()
});

static COMBINATIONS: LazyLock<HashMap<(Layout, char, char), char>> = LazyLock::new(|| {
    let mut pairs = HashMap::new();
    for row in rows(include_str!("layouts/compose.chart")) {
        let mut fields = row.split_whitespace();
        let layouts = fields.next().expect("missing layout");
        let dead = scalar(fields.next().expect("missing dead key"));
        let base = fields.next().expect("missing following keys");
        let composed = fields.next().expect("missing composed characters");
        assert!(fields.next().is_none());
        assert_eq!(base.chars().count(), composed.chars().count());
        for layout in layouts.split(',') {
            let layout = Layout::parse(layout).expect("unknown compose layout");
            for (plain, output) in base.chars().zip(composed.chars()) {
                assert!(pairs.insert((layout, dead, plain), output).is_none());
            }
        }
    }
    pairs
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutResult {
    /// Keep the existing OS logical key and text. Covers System and keys outside our chart.
    System,
    Text(String),
    Dead(char),
    /// A known chart position with no character on this level, or a cancelled accent.
    Empty,
}

/// One composition per input owner. Reset on loss of focus, detach or explicit layout selection.
#[derive(Debug, Default)]
pub struct Composer {
    pending: Option<(Layout, char)>,
}

impl Composer {
    pub fn reset(&mut self) {
        self.pending = None;
    }

    /// Call once per real press or repeat. Releases do not advance composition.
    pub fn press(&mut self, layout: Layout, code: &str, mods: LayoutMods) -> LayoutResult {
        if self.pending.is_some_and(|(old, _)| old != layout) {
            self.reset();
        }
        let Some(glyph) = layout.glyph(code, mods) else {
            match code {
                "Backspace" if self.pending.take().is_some() => return LayoutResult::Empty,
                "Escape" | "Enter" | "Tab" => self.reset(),
                _ => {}
            }
            return LayoutResult::System;
        };
        match glyph {
            // An empty level is not a miss: it cancels a pending accent, as Backspace does.
            Glyph::Empty => {
                self.pending.take();
                LayoutResult::Empty
            }
            Glyph::Dead(next) => match self.pending.replace((layout, next)) {
                Some((_, old)) if old == next => {
                    self.reset();
                    LayoutResult::Text(old.to_string())
                }
                Some((_, old)) => LayoutResult::Text(old.to_string()),
                None => LayoutResult::Dead(next),
            },
            Glyph::Text(c) => {
                let text = match self.pending.take() {
                    None => c.to_string(),
                    Some((_, dead)) if c == ' ' => dead.to_string(),
                    Some((_, dead)) => COMBINATIONS
                        .get(&(layout, dead, c))
                        .map_or_else(|| format!("{dead}{c}"), char::to_string),
                };
                LayoutResult::Text(text)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: LayoutMods = LayoutMods {
        shift: false,
        altgr: false,
        caps: false,
    };
    const SHIFT: LayoutMods = LayoutMods {
        shift: true,
        ..PLAIN
    };
    const ALTGR: LayoutMods = LayoutMods {
        altgr: true,
        ..PLAIN
    };

    #[test]
    fn every_position_matches_the_reference_keyboard_at_all_eight_levels() {
        // Fingerprints of the layouts that Windows has installed, made apart from the charts.
        // In ISO physical row order, encode each cell as its character, ◌ + dead accent or ·,
        // followed by NUL. The eight planes vary Shift, AltGr and Caps (low to high bit).
        for (layout, expected) in [
            (Layout::Us, 0x442c54a5),
            (Layout::UsInternational, 0x05300587),
            (Layout::Uk, 0xcc5ca6a5),
            (Layout::German, 0x8494b069),
            (Layout::French, 0x775dc3d9),
            (Layout::Dvorak, 0x1b980ee5),
            (Layout::Colemak, 0xdc3cae5b),
        ] {
            let mut digest = 0x811c9dc5_u32;
            assert_eq!(CHARTS[&layout].len(), 49);
            for plane in 0..8 {
                let mods = LayoutMods {
                    shift: plane & 1 != 0,
                    altgr: plane & 2 != 0,
                    caps: plane & 4 != 0,
                };
                for code in ROWS.iter().flat_map(|row| row.iter()) {
                    let result = Composer::default().press(layout, code, mods);
                    let (cell, legend) = match result {
                        LayoutResult::Empty => ("·".to_owned(), None),
                        LayoutResult::Text(s) => (s.clone(), Some(scalar(&s))),
                        LayoutResult::Dead(c) => (format!("◌{c}"), Some(c)),
                        LayoutResult::System => panic!("missing {layout:?} {code}"),
                    };
                    assert_eq!(layout.legend(code, mods), legend);
                    for c in cell.chars().chain(['\0']) {
                        digest = (digest ^ u32::from(c)).wrapping_mul(0x01000193);
                    }
                }
            }
            assert_eq!(
                digest, expected,
                "{layout:?} character, dead key or Caps level changed"
            );
        }
    }

    #[test]
    fn every_dead_position_types_its_spacing_accent_and_composes_a_letter() {
        for layout in Layout::ALL {
            for code in ROWS.iter().flat_map(|row| row.iter()) {
                for mods in [
                    PLAIN,
                    SHIFT,
                    ALTGR,
                    LayoutMods {
                        shift: true,
                        ..ALTGR
                    },
                ] {
                    let mut composer = Composer::default();
                    let LayoutResult::Dead(accent) = composer.press(layout, code, mods) else {
                        continue;
                    };
                    assert_eq!(
                        composer.press(layout, "Space", PLAIN),
                        LayoutResult::Text(accent.to_string())
                    );
                    let (letter, expected) = match accent {
                        '\'' | '´' => ('a', 'á'),
                        '"' | '¨' => ('a', 'ä'),
                        '`' => ('a', 'à'),
                        '^' => ('a', 'â'),
                        '~' => ('a', 'ã'),
                        'ˇ' => ('c', 'č'),
                        '˘' => ('a', 'ă'),
                        '¯' => ('a', 'ā'),
                        '˛' => ('a', 'ą'),
                        '˚' => ('a', 'å'),
                        '¸' => ('c', 'ç'),
                        '˙' => ('e', 'ė'),
                        '˝' => ('o', 'ő'),
                        '*' => ('c', '©'),
                        _ => panic!("unknown dead key {accent}"),
                    };
                    let physical = ROWS
                        .iter()
                        .flat_map(|row| row.iter())
                        .find(|key| layout.legend(key, PLAIN) == Some(letter))
                        .unwrap();
                    assert_eq!(
                        composer.press(layout, code, mods),
                        LayoutResult::Dead(accent)
                    );
                    assert_eq!(
                        composer.press(layout, physical, PLAIN),
                        LayoutResult::Text(expected.to_string()),
                        "{layout:?} {code} {mods:?} then {physical}"
                    );
                }
            }
        }
    }

    #[test]
    fn accent_state_is_private_to_the_current_layout_and_input_owner() {
        let layout = Layout::UsInternational;
        let mut c = Composer::default();
        assert_eq!(c.press(layout, "Quote", PLAIN), LayoutResult::Dead('\''));
        assert_eq!(c.press(layout, "ShiftLeft", SHIFT), LayoutResult::System);
        assert_eq!(
            c.press(layout, "KeyC", SHIFT),
            LayoutResult::Text("Ç".to_owned())
        );
        c.press(layout, "Quote", PLAIN);
        assert_eq!(
            c.press(layout, "KeyX", PLAIN),
            LayoutResult::Text("'x".to_owned())
        );
        c.press(layout, "Quote", PLAIN);
        assert_eq!(c.press(layout, "Backspace", PLAIN), LayoutResult::Empty);
        assert_eq!(
            c.press(layout, "KeyA", PLAIN),
            LayoutResult::Text("a".to_owned())
        );
        // An empty chart level cancels the accent the same way. AltGr+F is empty
        // on US-International, so the following e is not é.
        c.press(layout, "Quote", PLAIN);
        assert_eq!(c.press(layout, "KeyF", ALTGR), LayoutResult::Empty);
        assert_eq!(
            c.press(layout, "KeyE", PLAIN),
            LayoutResult::Text("e".to_owned())
        );
        let mut german = Composer::default();
        assert_eq!(
            german.press(Layout::German, "Backquote", PLAIN),
            LayoutResult::Dead('^')
        );
        assert_eq!(
            german.press(Layout::German, "KeyW", ALTGR),
            LayoutResult::Empty
        );
        assert_eq!(
            german.press(Layout::German, "KeyA", PLAIN),
            LayoutResult::Text("a".to_owned())
        );
        c.press(layout, "Quote", PLAIN);
        assert_eq!(
            c.press(Layout::Dvorak, "KeyA", PLAIN),
            LayoutResult::Text("a".to_owned())
        );
        c.press(layout, "Quote", PLAIN);
        c.reset();
        assert_eq!(
            c.press(layout, "KeyA", PLAIN),
            LayoutResult::Text("a".to_owned())
        );
        c.press(layout, "Quote", PLAIN);
        for code in ["KeyA", "Space", "Backspace", "Unidentified"] {
            assert_eq!(c.press(Layout::System, code, ALTGR), LayoutResult::System);
        }
        for layout in Layout::ALL {
            assert_eq!(Layout::parse(layout.name()), Some(layout));
            assert_eq!(Layout::parse(layout.label()), Some(layout));
        }
        assert_eq!(Layout::default(), Layout::System);
        assert_eq!(Layout::parse("unknown"), None);
    }

    #[test]
    fn german_caps_lock_shifts_letters_only() {
        let caps = LayoutMods {
            caps: true,
            ..PLAIN
        };
        let caps_shift = LayoutMods {
            shift: true,
            ..caps
        };
        let german = Layout::German;
        assert_eq!(german.legend("Digit2", caps), Some('2'));
        assert_eq!(german.legend("Digit2", caps_shift), Some('"'));
        assert_eq!(german.legend("Minus", caps), Some('ß'));
        assert_eq!(german.legend("Minus", caps_shift), Some('?'));
        assert_eq!(german.legend("BracketRight", caps), Some('+'));
        assert_eq!(german.legend("Comma", caps), Some(','));
        assert_eq!(german.legend("Period", caps), Some('.'));
        assert_eq!(german.legend("Backslash", caps), Some('#'));
        assert_eq!(german.legend("KeyA", caps), Some('A'));
        assert_eq!(german.legend("KeyY", caps), Some('Z'));
        assert_eq!(german.legend("BracketLeft", caps), Some('Ü'));
        assert_eq!(german.legend("Semicolon", caps), Some('Ö'));
        assert_eq!(german.legend("Quote", caps), Some('Ä'));
        // Legacy French AZERTY really is a shift lock on the digit row.
        assert_eq!(Layout::French.legend("Digit2", PLAIN), Some('é'));
        assert_eq!(Layout::French.legend("Digit2", caps), Some('2'));
    }

    #[test]
    fn colemak_iso_key_is_backslash_and_bar() {
        assert_eq!(Layout::Colemak.legend("IntlBackslash", PLAIN), Some('\\'));
        assert_eq!(Layout::Colemak.legend("IntlBackslash", SHIFT), Some('|'));
        assert_eq!(Layout::Colemak.legend("IntlBackslash", ALTGR), None);
    }

    #[test]
    fn diaeresis_then_shift_y_is_capital_y_with_diaeresis() {
        let mut us = Composer::default();
        assert_eq!(
            us.press(Layout::UsInternational, "Quote", SHIFT),
            LayoutResult::Dead('"')
        );
        assert_eq!(
            us.press(Layout::UsInternational, "KeyY", SHIFT),
            LayoutResult::Text("Ÿ".to_owned())
        );
        let mut us_lower = Composer::default();
        us_lower.press(Layout::UsInternational, "Quote", SHIFT);
        assert_eq!(
            us_lower.press(Layout::UsInternational, "KeyY", PLAIN),
            LayoutResult::Text("ÿ".to_owned())
        );
        let mut french = Composer::default();
        assert_eq!(
            french.press(Layout::French, "BracketLeft", SHIFT),
            LayoutResult::Dead('¨')
        );
        assert_eq!(
            french.press(Layout::French, "KeyY", SHIFT),
            LayoutResult::Text("Ÿ".to_owned())
        );
    }
}
