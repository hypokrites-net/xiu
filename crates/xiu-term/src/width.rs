//! How many columns a character takes, per kind of tab.
//!
//! - **Linux tabs** count as the program counts, glibc's wcwidth as zsh, readline and vim see it:
//!   `unicode-width` per character; 0 joins the cell before, 2 is wide, 1 otherwise. East Asian Ambiguous characters
//!   are narrow unless the profile makes them wide.
//! - **Inbox ConPTY tabs** count as conhost does: per code point, and a zero-width
//!   character still takes a cell.
//!
//! **Plane 16's private use area is pinned**: one column, two only with the profile's wide setting. Its width can never
//! follow a table that changes (an icon font's, say). Both ConPTYs give it one column.
//!
//! **glibc's own cases** ([`glibc_override`]): on Linux tabs a small table gives glibc's width where glibc decides a
//! character on purpose and `unicode-width` answers otherwise. Measured against glibc 2.39's `wcwidth` in C.UTF-8
//! (every code point): 231 code points differ, and these 16 are glibc's own rules (its `utf8_gen.py`):
//! - U+00AD SOFT HYPHEN: 1 (glibc keeps it visible), 0 in `unicode-width`;
//! - U+3164 HANGUL FILLER: 2 (a wide letter), and U+FFA0 HALFWIDTH HANGUL FILLER: 1; `unicode-width` gives both 0 as
//!   default ignorables;
//! - the prepended concatenation marks U+0605, U+070F, U+0890, U+0891 and U+08E2: 1 (glibc's rule for them), 0;
//! - U+3248 to U+324F, circled numbers on black squares: 2 (glibc takes these ambiguous ones as wide), 1.
//!
//! **Marks with a column of their own** (`spacing_mark`): 64 marks and signs join a grapheme, for which
//! `unicode-width` gives them 0, and yet glibc gives them 1, among them the vowel signs of Bengali, Tamil, Kannada,
//! Malayalam and Sinhala. bash and zsh step over them as cells, so without mode 2027 they are cells here.
//!
//! Left to `unicode-width`, though glibc answers otherwise: Unicode 16's new wide symbols that glibc 2.39 (Unicode 15)
//! does not have yet (124: U+2630 to U+2637, U+268A to U+268F, U+1D300 to U+1D376); the rare marks U+302E, U+302F,
//! U+16FF0 and U+16FF1 that join a wide letter, 0 here and 2 in glibc; 21 that glibc gives 0 and `unicode-width` 1: the
//! marks U+2D7F and U+1171E, and the format controls U+FFF9 to U+FFFB and U+13430 to U+1343F; U+17A4 and U+17D8 (1 in
//! glibc, 2 here). Inbox ConPTY tabs keep conhost's count.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// glibc's width where glibc decides a character on purpose and `unicode-width` answers otherwise (the module's list).
/// Linux tabs only, before `unicode-width` is asked; `None` for every other character.
#[inline]
pub fn glibc_override(c: char) -> Option<usize> {
    match c as u32 {
        0x00AD | 0x0605 | 0x070F | 0x0890 | 0x0891 | 0x08E2 | 0xFFA0 => Some(1),
        0x3164 | 0x3248..=0x324F => Some(2),
        _ => None,
    }
}

/// Whether glibc gives one column to a character that `unicode-width` counts as 0 because it joins a grapheme: all 64
/// of glibc 2.39.
fn spacing_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x09BE
        | 0x09D7
        | 0x0B3E
        | 0x0B57
        | 0x0BBE
        | 0x0BD7
        | 0x0CC0
        | 0x0CC2
        | 0x0CC7..=0x0CC8
        | 0x0CCA..=0x0CCB
        | 0x0CD5..=0x0CD6
        | 0x0D3E
        | 0x0D4E
        | 0x0D57
        | 0x0DCF
        | 0x0DDF
        | 0x1715
        | 0x1734
        | 0x1B35
        | 0x1B3B
        | 0x1B3D
        | 0x1B43..=0x1B44
        | 0x1BAA
        | 0x1BF2..=0x1BF3
        | 0xA8FA
        | 0xA953
        | 0xA9C0
        | 0x111C0
        | 0x111C2..=0x111C3
        | 0x11235
        | 0x1133E
        | 0x1134D
        | 0x11357
        | 0x114B0
        | 0x114BD
        | 0x115AF
        | 0x116B6
        | 0x11930
        | 0x1193D
        | 0x1193F
        | 0x11941
        | 0x11A84..=0x11A89
        | 0x11D46
        | 0x11F02
        | 0x11F41
        | 0x1D165..=0x1D166
        | 0x1D16D..=0x1D172
    )
}

/// Who decides a width in this tab.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Widths {
    /// As the program counts (Linux): zero-width characters join the cell before them.
    Program {
        /// East Asian Ambiguous characters (and plane 16) take two columns: a profile's CJK setting.
        ambiguous_wide: bool,
    },
    /// As inbox conhost counts: per code point, a zero-width character one cell, ambiguous narrow.
    Conhost,
}

impl Default for Widths {
    fn default() -> Self {
        Widths::Program {
            ambiguous_wide: false,
        }
    }
}

/// Plane 16's private use area: U+100000 to U+10FFFD.
pub fn is_plane16_private(c: char) -> bool {
    matches!(c as u32, 0x10_0000..=0x10_FFFD)
}

fn is_regional_indicator(c: char) -> bool {
    matches!(c as u32, 0x1F1E6..=0x1F1FF)
}

impl Widths {
    /// Columns occupied by one extended grapheme in DEC mode 2027. Keep the profile's scalar
    /// overrides, and measure sequences together (emoji presentation, ZWJ, Hangul and flags).
    /// An isolated zero-width grapheme occupies one cell, as in the shell's text layout.
    pub fn cluster_width(self, grapheme: &str) -> usize {
        let mut chars = grapheme.chars();
        if let Some(base) = chars.next()
            && chars.next().is_none()
        {
            return self.width(base).max(1);
        }
        // Measuring the whole string would lose glibc's two-column overrides as
        // soon as a mark joins the base. A prepended mark can precede it too.
        if matches!(self, Self::Program { .. })
            && grapheme.chars().any(|c| glibc_override(c) == Some(2))
        {
            return 2;
        }
        // An explicit text presentation of a pictograph is narrow even in a wide-ambiguous
        // profile. UAX #29's GB11 identifies Extended_Pictographic using the same Unicode tables
        // as the print path. An unrelated ideograph followed by VS15 retains its normal width.
        if let Some((before, after)) = grapheme.split_once('\u{fe0e}')
            && !after.contains('\u{200d}')
            && let Some(base) = before.chars().next_back()
        {
            let mut probe = String::from(base);
            probe.push_str("\u{200d}🙂");
            if probe.graphemes(true).nth(1).is_none() {
                return 1;
            }
        }
        let width = match self {
            Self::Program {
                ambiguous_wide: true,
            } => grapheme.width_cjk(),
            _ => grapheme.width(),
        };
        width.clamp(1, 2)
    }

    /// The columns `c` takes: 0 (it joins the cell before), 1 or 2. `c` is never a control: those are executed.
    #[inline]
    pub fn width(self, c: char) -> usize {
        if (c as u32) < 0x7F {
            return 1;
        }
        match self {
            Widths::Program { ambiguous_wide } => {
                // pinned before any table is asked (see the top of this file)
                if is_plane16_private(c) {
                    return if ambiguous_wide { 2 } else { 1 };
                }
                // then glibc's own cases, as the program measures them
                if let Some(w) = glibc_override(c) {
                    return w;
                }
                let w = if ambiguous_wide {
                    c.width_cjk()
                } else {
                    c.width()
                };
                match w {
                    Some(w @ 1..) => w.min(2),
                    _ => usize::from(spacing_mark(c)),
                }
            }
            Widths::Conhost => {
                if is_plane16_private(c) {
                    return 1;
                }
                // conhost: a flag's two indicators are two wide cells each: a flag has 4 columns
                if is_regional_indicator(c) {
                    return 2;
                }
                c.width().unwrap_or(1).clamp(1, 2)
            }
        }
    }

    /// Whether zero-width characters join the cell before (only when the program counts).
    pub fn joins_zero_width(self) -> bool {
        matches!(self, Widths::Program { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NARROW: Widths = Widths::Program {
        ambiguous_wide: false,
    };
    const WIDE: Widths = Widths::Program {
        ambiguous_wide: true,
    };

    /// The private use area of plane 16: where SF Symbols start, the range's two ends, kitty's placeholder.
    #[test]
    fn plane16_is_pinned_one_column_and_two_with_the_wide_setting() {
        for cp in [0x10_0000, 0x10_B000, 0x10_E1FF, 0x10_EEEE] {
            let c = char::from_u32(cp).unwrap();
            assert_eq!(NARROW.width(c), 1, "U+{cp:X}");
            assert_eq!(WIDE.width(c), 2, "U+{cp:X} wide");
            assert_eq!(Widths::Conhost.width(c), 1, "U+{cp:X} conhost");
        }
    }

    #[test]
    fn program_widths_as_glibc_counts() {
        assert_eq!(NARROW.width('a'), 1);
        assert_eq!(NARROW.width('修'), 2);
        assert_eq!(NARROW.width('\u{0301}'), 0);
        assert_eq!(NARROW.width('\u{200D}'), 0);
        assert_eq!(NARROW.width('\u{FE0F}'), 0);
        assert_eq!(NARROW.width('👩'), 2);
        assert_eq!(NARROW.width('±'), 1);
        assert_eq!(WIDE.width('±'), 2);
        assert_eq!(NARROW.width('│'), 1);
    }

    /// On Linux tabs glibc's own cases win over `unicode-width` (measured with glibc 2.39's `wcwidth`), with either
    /// ambiguous setting; inbox ConPTY tabs keep conhost's count.
    #[test]
    fn glibc_overrides_on_linux_tabs() {
        let cases = [
            ('\u{00AD}', 1),
            ('\u{3164}', 2),
            ('\u{FFA0}', 1),
            ('\u{0605}', 1),
            ('\u{070F}', 1),
            ('\u{0890}', 1),
            ('\u{0891}', 1),
            ('\u{08E2}', 1),
        ];
        for (c, w) in cases {
            assert_eq!(NARROW.width(c), w, "U+{:04X}", c as u32);
            assert_eq!(WIDE.width(c), w, "U+{:04X} wide", c as u32);
        }
        // every code point of U+3248 to U+324F, its middle included
        for cp in 0x3248..=0x324F {
            let c = char::from_u32(cp).unwrap();
            assert_eq!(NARROW.width(c), 2, "U+{cp:04X}");
            assert_eq!(WIDE.width(c), 2, "U+{cp:04X} wide");
        }
        // their neighbours, and what glibc 2.39 lacks of Unicode 16, still follow unicode-width
        assert_eq!(NARROW.width('\u{3163}'), 2);
        assert_eq!(NARROW.width('\u{3247}'), 2);
        assert_eq!(NARROW.width('\u{0604}'), 1);
        assert_eq!(NARROW.width('\u{2630}'), 2);
        assert_eq!(NARROW.width('\u{0301}'), 0);
        // inbox ConPTY tabs: conhost's count, untouched
        assert_eq!(Widths::Conhost.width('\u{00AD}'), 1);
        assert_eq!(Widths::Conhost.width('\u{3164}'), 1);
    }

    /// bash and zsh step over these vowel signs and marks as cells of their own. In clusters they stay with their
    /// letter, and a mark that glibc does not count is not counted here either.
    #[test]
    fn spacing_marks_take_the_columns_glibc_gives_them() {
        // Bengali, Oriya, Tamil, Kannada, Malayalam and Sinhala vowel signs, a musical stem
        for c in "\u{9be}\u{b3e}\u{bbe}\u{cc0}\u{d3e}\u{dcf}\u{1d165}".chars() {
            assert_eq!(NARROW.width(c), 1, "U+{:04X}", c as u32);
            assert_eq!(WIDE.width(c), 1, "U+{:04X} wide", c as u32);
        }
        for c in "\u{9c1}\u{9cd}\u{bc0}\u{d4d}\u{302a}\u{200c}".chars() {
            assert_eq!(NARROW.width(c), 0, "U+{:04X}", c as u32);
        }
        assert_eq!(NARROW.cluster_width("ব\u{9be}"), 1);
        // as many as glibc 2.39's `wcwidth` gives, and 8 of the module's own cases
        let more = (' '..=char::MAX).filter(|&c| c.width() == Some(0) && NARROW.width(c) > 0);
        assert_eq!(more.count(), 64 + 8);
    }

    /// conhost's count per code point.
    #[test]
    fn conhost_widths_as_measured() {
        let w = |s: &str| s.chars().map(|c| Widths::Conhost.width(c)).sum::<usize>();
        assert_eq!(w("修"), 2);
        assert_eq!(w("😀"), 2);
        assert_eq!(w("👍🏽"), 4); // a skin tone
        assert_eq!(w("👨\u{200D}👩\u{200D}👧"), 8); // the family
        assert_eq!(w("🇺🇸"), 4); // a flag
        assert_eq!(w("e\u{0301}"), 2);
        assert_eq!(w("⚠\u{FE0F}"), 2);
        assert_eq!(w("\u{200B}"), 1);
        assert_eq!(w("│Ω"), 2);
        assert_eq!(w("ｱ"), 1); // halfwidth kana
        assert_eq!(w("Ａ"), 2); // fullwidth A
        assert_eq!(w("한"), 2);
    }

    #[test]
    fn combining_marks_preserve_program_width_overrides() {
        for widths in [NARROW, WIDE] {
            for base in ['\u{3164}', '\u{3248}', '\u{324f}'] {
                let marked = format!("{base}\u{301}\u{323}");
                assert_eq!(widths.cluster_width(&marked), 2, "{marked:?} {widths:?}");
            }
        }
        assert_eq!(Widths::Conhost.cluster_width("\u{3164}\u{301}"), 1);
        assert_eq!(Widths::Conhost.cluster_width("\u{3248}\u{323}"), 1);
    }

    #[test]
    fn vs15_narrows_pictographs_in_either_width_profile() {
        for widths in [NARROW, WIDE, Widths::Conhost] {
            assert_eq!(widths.cluster_width("⌚︎"), 1);
            assert_eq!(widths.cluster_width("🈚︎"), 1);
            assert_eq!(widths.cluster_width("修︎"), 2);
        }
    }
}
