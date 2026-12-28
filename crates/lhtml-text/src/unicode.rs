//! Unicode below layout, in our own types: where lines may break (UAX #14), bidi levels and
//! reordering (UAX #9), script runs (UAX #24) and grapheme clusters (UAX #29), over the
//! unicode-linebreak, unicode-bidi, unicode-script and unicode-segmentation crates.

use std::ops::Range;

use unicode_bidi::{BidiInfo, Level};
use unicode_script::UnicodeScript;
use unicode_segmentation::UnicodeSegmentation;

use crate::Direction;

/// Keep Bengali ya-phala attached even when the shaper splits it from
/// an independent vowel. ZWJ preserves the conjunct, ZWNJ prevents it.
pub fn suppress_tracking(text: &str, cluster: Range<usize>) -> bool {
    let end = cluster.end;
    let Some(unit) = text.get(cluster) else {
        return false;
    };
    if text[end..].starts_with('\u{9af}')
        && (text[..end].ends_with('\u{9cd}') || text[..end].ends_with("\u{9cd}\u{200d}"))
    {
        return true;
    }
    unit.starts_with(cursive_letter)
}

/// Tracking cursive letters would pull joined forms apart. Test the cluster's
/// base, since digits and spaces can share a script run with the letters.
pub fn cursive_letter(c: char) -> bool {
    use unicode_script::Script::*;
    !c.is_ascii()
        && c.is_alphabetic()
        && (matches!(
            c.script(),
            Arabic | Syriac | Mandaic | Mongolian | Nko | Adlam | Hanifi_Rohingya | Manichaean | Phags_Pa
        ) || c == '\u{640}') // Arabic tatweel has Script=Common.
}

/// A Unicode Private Use Area code point (BMP, plane 15 or plane 16).
pub fn private_use(c: char) -> bool {
    matches!(c as u32, 0xe000..=0xf8ff | 0xf0000..=0xffffd | 0x100000..=0x10fffd)
}

/// Formatting controls and tabs have no advance of their own.
pub fn zero_width_control(c: char) -> bool {
    // Unicode §13.5: MONGOLIAN VOWEL SEPARATOR selects a final vowel
    // form. Its GL line-break class does not imply a spacing glyph.
    matches!(c, '\t' | '\n' | '\r')
        || matches!(
            c,
            '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}'
        )
}

/// The discretionary hyphen in source text.
pub const SOFT_HYPHEN: char = '\u{ad}';

/// Align a shaper's byte offsets in text with soft hyphens removed to the
/// original text. Each pair gives the byte offset of a surviving character.
pub fn soft_hyphen_cluster_map(text: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    text.char_indices()
        .filter(|&(_, c)| c != SOFT_HYPHEN)
        .scan(0, |offset, (source, c)| {
            let shaped = *offset;
            *offset += c.len_utf8();
            Some((shaped, source))
        })
}

/// A place a line may break.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BreakOpportunity {
    /// The line must break here (after a newline, at the end of the text).
    Mandatory,
    /// The line may break here.
    Allowed,
}

/// Every line breaking opportunity in `text` by UAX #14's default rules, as the byte offset
/// the next line would start at, in order. The end of the text is always mandatory.
pub fn line_breaks(text: &str) -> Vec<(usize, BreakOpportunity)> {
    unicode_linebreak::linebreaks(text)
        .map(|(offset, opportunity)| {
            let opportunity = match opportunity {
                unicode_linebreak::BreakOpportunity::Mandatory => BreakOpportunity::Mandatory,
                unicode_linebreak::BreakOpportunity::Allowed => BreakOpportunity::Allowed,
            };
            (offset, opportunity)
        })
        .collect()
}

/// CSS Text's `word-break: break-all`. Treat line-break classes AL, NU, and SA, and
/// Hebrew letters (HL: they are letter units), as ID, then let UAX #14 keep its
/// punctuation and space rules. Ambiguous (AI) and Unknown (XX) stay out of that
/// set: the default breaker resolves them like AL, and AL does not break against
/// itself. unicode-linebreak accepts only text. The parallel offsets map its answer
/// back to the original UTF-8, and admit breaks only between typographic units.
pub fn break_all_opportunities(text: &str) -> Vec<(usize, BreakOpportunity)> {
    tailored_opportunities(text, false)
}

/// CSS Text keep-hangul treats Hangul as alphabetic, leaving other scripts alone.
pub fn keep_hangul_opportunities(text: &str) -> Vec<(usize, BreakOpportunity)> {
    tailored_opportunities(text, true)
}

fn tailored_opportunities(text: &str, keep_hangul: bool) -> Vec<(usize, BreakOpportunity)> {
    use unicode_linebreak::{BreakClass, break_property};

    let mut proxy = String::with_capacity(text.len());
    let mut boundaries = Vec::new();
    for (start, unit) in typographic_units(text) {
        boundaries.push((proxy.len(), start));
        let mut chars = unit.chars();
        let first = chars.next().unwrap();
        if keep_hangul {
            if first.script() == unicode_script::Script::Hangul && first.is_alphabetic() {
                proxy.push('a');
                if unit.ends_with('\u{200d}') {
                    proxy.push('\u{200d}');
                }
            } else {
                proxy.push_str(unit);
            }
            continue;
        }
        match break_property(first as u32) {
            BreakClass::Alphabetic | BreakClass::Numeric | BreakClass::ComplexContext | BreakClass::HebrewLetter => {
                proxy.push('田')
            }
            _ => proxy.push(first),
        }
        proxy.extend(chars);
    }
    boundaries.push((proxy.len(), text.len()));
    let mut boundaries = boundaries.into_iter().peekable();
    let opportunities = if keep_hangul {
        normal_opportunities(&proxy)
    } else {
        line_breaks(&proxy)
    };
    opportunities
        .into_iter()
        .filter_map(|(offset, kind)| {
            while boundaries.next_if(|&(pos, _)| pos < offset).is_some() {}
            boundaries
                .next_if(|&(pos, _)| pos == offset)
                .map(|(_, start)| (start, kind))
        })
        .collect()
}

/// CSS break-spaces adds opportunities after preserved tabs and space
/// separators, excluding non-breaking glue. Keep any combining marks attached.
pub fn preserved_space_ends(text: &str) -> impl DoubleEndedIterator<Item = usize> + '_ {
    text.grapheme_indices(true)
        .filter(|(_, unit)| unit.starts_with(breakable_space))
        .map(|(start, unit)| start + unit.len())
}

pub fn breakable_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{1680}' | '\u{2000}'..='\u{2006}' | '\u{2008}'..='\u{200a}' | '\u{205f}' | '\u{3000}')
}

/// UAX #29 groups a leading ZWJ/ZWNJ with the preceding space. Allow
/// UAX #14's break immediately after that space so it can collapse at
/// line end and the controls stay with the word they shape. Keep actual
/// combining marks and join controls within words attached as usual.
fn typographic_units(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.grapheme_indices(true).flat_map(|(start, unit)| {
        let split =
            unit.len() > 1 && unit.starts_with(' ') && unit[1..].chars().all(|c| matches!(c, '\u{200c}' | '\u{200d}'));
        let first = if split { " " } else { unit };
        std::iter::once((start, first)).chain(split.then(|| (start + 1, &unit[1..])))
    })
}

/// UAX #14 opportunities between CSS typographic character units. UAX #14 alone
/// can offer a break inside a grapheme, such as a space followed by a combining mark.
/// Scripts needing lexical analysis use a per-unit fallback.
pub fn normal_opportunities(text: &str) -> Vec<(usize, BreakOpportunity)> {
    word_opportunities(text, false, true)
}

/// CSS Text 4 `word-break: manual`: as normal, without word boundaries found in
/// scripts that need lexical analysis.
pub fn manual_opportunities(text: &str) -> Vec<(usize, BreakOpportunity)> {
    word_opportunities(text, false, false)
}

/// CSS Text's `word-break: keep-all` suppresses an implicit break only when both
/// typographic units are letter units or of class NU, AL, AI, ID, SA, or HL.
/// Mandatory breaks stay, as do breaks beside a space or any other class.
pub fn keep_all_opportunities(text: &str) -> Vec<(usize, BreakOpportunity)> {
    word_opportunities(text, true, false)
}

/// Sticky for `word-break: keep-all`: a CSS letter unit, or line-break class NU, AL,
/// AI, ID, SA, or HL. The class check covers ideographs that are not letters (U+3012).
fn keep_all_sticky(unit: &str) -> bool {
    let Some(first) = unit.chars().next() else {
        return false;
    };
    first.is_alphanumeric()
        || matches!(
            unicode_linebreak::break_property(first as u32),
            unicode_linebreak::BreakClass::Numeric
                | unicode_linebreak::BreakClass::Alphabetic
                | unicode_linebreak::BreakClass::Ambiguous
                | unicode_linebreak::BreakClass::Ideographic
                | unicode_linebreak::BreakClass::ComplexContext
                | unicode_linebreak::BreakClass::HebrewLetter
        )
}

// CSS Text §5.1: without a dictionary, allow wrapping between letter units
// in runs that need lexical analysis. UAX #14 defaults SA to alphabetic,
// and the break table classifies Javanese letters as alphabetic directly.
fn fallback_script(first: char) -> Option<unicode_script::Script> {
    use unicode_linebreak::{BreakClass, break_property};
    if first.is_ascii() || !first.is_alphabetic() {
        return None;
    }
    let script = first.script();
    (break_property(first as u32) == BreakClass::ComplexContext || script == unicode_script::Script::Javanese)
        .then_some(script)
}

fn word_opportunities(text: &str, keep_all: bool, fallback: bool) -> Vec<(usize, BreakOpportunity)> {
    let mut boundaries = line_breaks(text).into_iter().peekable();
    let mut retained = Vec::new();
    let mut previous_sticky = false;
    let mut previous_script = None;
    for (start, unit) in typographic_units(text) {
        let sticky = keep_all && keep_all_sticky(unit);
        let first = unit.chars().next().unwrap();
        let script = if fallback { fallback_script(first) } else { None };
        while boundaries.next_if(|&(pos, _)| pos < start).is_some() {}
        if let Some((pos, kind)) = boundaries.next_if(|&(pos, _)| pos == start) {
            if kind == BreakOpportunity::Mandatory || !(previous_sticky && sticky) {
                retained.push((pos, kind));
            }
        } else if script.is_some() && script == previous_script {
            retained.push((start, BreakOpportunity::Allowed));
        }
        // Thai and Lao preposed vowels belong to the following consonant.
        previous_script = script
            .filter(|_| !matches!(first, '\u{e40}'..='\u{e44}' | '\u{ec0}'..='\u{ec4}') && !unit.ends_with('\u{200d}'));
        previous_sticky = sticky;
    }
    // The final grapheme can also contain an unwanted opportunity before end of text.
    retained.extend(boundaries.find(|&(pos, _)| pos == text.len()));
    retained
}

/// A run of text at one bidi embedding level, in logical order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BidiRun {
    /// Byte offsets in the text.
    pub range: Range<usize>,
    /// The embedding level: even is left to right, odd right to left.
    pub level: u8,
}

impl BidiRun {
    pub fn direction(&self) -> Direction {
        if self.level & 1 == 1 {
            Direction::Rtl
        } else {
            Direction::Ltr
        }
    }
}

/// The bidi runs of `text`, in logical order, with their resolved levels (UAX #9 up to rule
/// I2, before line breaking; [`reorder_line`] reorders one line). `base` is the paragraph's
/// direction (CSS `direction` on the block), or `None` to find it from the text (rules P2
/// and P3).
pub fn bidi_runs(text: &str, base: Option<Direction>) -> Vec<BidiRun> {
    if text.is_empty() {
        return Vec::new();
    }
    let base = base.map(|d| match d {
        Direction::Ltr => Level::ltr(),
        Direction::Rtl => Level::rtl(),
    });
    let info = BidiInfo::new(text, base);
    let mut runs: Vec<BidiRun> = Vec::new();
    for (offset, c) in text.char_indices() {
        let level = info.levels[offset].number();
        match runs.last_mut() {
            Some(run) if run.level == level => run.range.end = offset + c.len_utf8(),
            _ => runs.push(BidiRun {
                range: offset..offset + c.len_utf8(),
                level,
            }),
        }
    }
    runs
}

/// The paragraph direction UAX #9 finds for `text` (rules P2 and P3: its first strong
/// character), or `None` when it has none.
pub fn paragraph_direction(text: &str) -> Option<Direction> {
    match unicode_bidi::get_base_direction(text) {
        unicode_bidi::Direction::Ltr => Some(Direction::Ltr),
        unicode_bidi::Direction::Rtl => Some(Direction::Rtl),
        unicode_bidi::Direction::Mixed => None,
    }
}

/// The visual order of one line's items given their levels (UAX #9 rule L2): the result's
/// first entry is the index of the item drawn leftmost.
pub fn reorder_line(levels: &[u8]) -> Vec<usize> {
    let levels: Vec<Level> = levels
        .iter()
        .map(|&l| Level::new(l).unwrap_or_else(|_| Level::ltr()))
        .collect();
    BidiInfo::reorder_visual(&levels)
}

/// An ISO 15924 script code (`Latn`, `Arab`, `Hani`), as shaping takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Script(pub [u8; 4]);

impl Script {
    pub const COMMON: Script = Script(*b"Zyyy");
    pub const INHERITED: Script = Script(*b"Zinh");
    pub const UNKNOWN: Script = Script(*b"Zzzz");

    /// A character's script property.
    pub fn of(c: char) -> Script {
        <[u8; 4]>::try_from(c.script().short_name().as_bytes())
            .map(Script)
            .unwrap_or(Script::UNKNOWN)
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("Zzzz")
    }

    /// OpenType assigns both Japanese syllabaries the same script tag, kana.
    pub fn is_kana(self) -> bool {
        matches!(&self.0, b"Hira" | b"Kana")
    }

    /// Common and Inherited: characters that take the script of the text around them.
    pub fn is_shared(self) -> bool {
        self == Script::COMMON || self == Script::INHERITED
    }
}

/// `text` split into runs of one script: Common and Inherited characters (spaces,
/// punctuation, combining marks) join the run around them, and leading ones join the first
/// run with a real script. Paired brackets are not matched yet.
pub fn script_runs(text: &str) -> Vec<(Range<usize>, Script)> {
    let mut runs: Vec<(Range<usize>, Script)> = Vec::new();
    for (offset, c) in text.char_indices() {
        let end = offset + c.len_utf8();
        let script = Script::of(c);
        match runs.last_mut() {
            Some((range, run_script))
                if script.is_shared() || *run_script == script || (script.is_kana() && run_script.is_kana()) =>
            {
                range.end = end
            }
            Some((range, run_script)) if run_script.is_shared() => {
                range.end = end;
                *run_script = script;
            }
            _ => runs.push((offset..end, script)),
        }
    }
    runs
}

/// The byte offsets where `text`'s extended grapheme clusters start (UAX #29), followed by
/// the text's length: the places a caret may stop or text may be cut.
pub fn grapheme_boundaries(text: &str) -> Vec<usize> {
    text.grapheme_indices(true)
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()))
        .collect()
}
