//! `text-transform` (css-text-3 §2.1), with what Unicode's SpecialCasing.txt and the spec's §2.1.1
//! ask for by language: Turkish and Azeri, Lithuanian, Greek and Dutch.

use std::borrow::Cow;

use icu_properties::props::{CanonicalCombiningClass, GeneralCategory, GeneralCategoryGroup, SoftDotted};
use icu_properties::{CodePointMapData, CodePointSetData};
use lhtml_css::ComputedValues;
use lhtml_css::properties::{TextCase, TextTransform};

use crate::inline::is_language;

const DOT_ABOVE: char = '\u{307}';

#[derive(Clone, Copy, PartialEq)]
enum Tailoring {
    None,
    /// `i` and `ı` are two letters.
    Turkic,
    /// A small letter keeps its dot below an accent.
    Lithuanian,
    /// Capitals have no accents.
    Greek,
    /// `ij` is one letter.
    Dutch,
}

impl Tailoring {
    fn of(style: &ComputedValues) -> Self {
        let is = |languages: &[&str], script| is_language(style.language.as_deref(), languages, script);
        match () {
            _ if is(&["tr", "az"], "Latn") => Self::Turkic,
            _ if is(&["lt"], "Latn") => Self::Lithuanian,
            _ if is(&["el"], "Grek") => Self::Greek,
            _ if is(&["nl"], "Latn") => Self::Dutch,
            _ => Self::None,
        }
    }
}

/// Whether `c` is a typographic letter unit: a letter or a number.
fn is_letter(c: char) -> bool {
    let category = CodePointMapData::<GeneralCategory>::new().get(c);
    GeneralCategoryGroup::Letter
        .union(GeneralCategoryGroup::Number)
        .contains(category)
}

/// Whether a letter after `text` would start a word. `start` says it of one before the text.
pub(super) fn starts_word(text: &str, start: bool) -> bool {
    let last = text.chars().rev().find(|&c| c.is_whitespace() || is_letter(c));
    last.map_or(start, char::is_whitespace)
}

/// `word_start` says whether the first letter of the text begins a word.
pub(super) fn transform_case<'a>(text: &'a str, style: &ComputedValues, word_start: bool) -> Cow<'a, str> {
    let tailoring = Tailoring::of(style);
    match style.text_transform.case {
        TextCase::None => text.into(),
        TextCase::MathAuto => math_auto(text),
        TextCase::Uppercase => match tailoring {
            Tailoring::Turkic => text.replace('i', "İ").to_uppercase(),
            Tailoring::Lithuanian => without_soft_dots(text).to_uppercase(),
            Tailoring::Greek => greek_capitals(text),
            _ => text.to_uppercase(),
        }
        .into(),
        TextCase::Lowercase => match tailoring {
            Tailoring::Turkic => turkic_small(text).to_lowercase(),
            Tailoring::Lithuanian => lithuanian_small(text).to_lowercase(),
            _ => text.to_lowercase(),
        }
        .into(),
        TextCase::Capitalize => capitalize(text, tailoring, word_start).into(),
    }
}

/// MathML Core §4.2 and appendix C.1. Only a single character in the
/// original text node is eligible, before whitespace processing splits it.
fn math_auto(text: &str) -> Cow<'_, str> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return text.into();
    };
    let italic = match c {
        'h' => 'ℎ',
        'ı' => '𝚤',
        'ȷ' => '𝚥',
        'A'..='Z' => char::from_u32(0x1d434 + (c as u32 - 'A' as u32)).unwrap(),
        'a'..='z' => char::from_u32(0x1d44e + (c as u32 - 'a' as u32)).unwrap(),
        'Α'..='Ρ' | 'Σ'..='Ω' => char::from_u32(0x1d6e2 + (c as u32 - 'Α' as u32)).unwrap(),
        'α'..='ω' => char::from_u32(0x1d6fc + (c as u32 - 'α' as u32)).unwrap(),
        'ϴ' => '𝛳',
        '∇' => '𝛻',
        '∂' => '𝜕',
        'ϵ' => '𝜖',
        'ϑ' => '𝜗',
        'ϰ' => '𝜘',
        'ϕ' => '𝜙',
        'ϱ' => '𝜚',
        'ϖ' => '𝜛',
        _ => return text.into(),
    };
    italic.to_string().into()
}

fn capitalize(text: &str, tailoring: Tailoring, mut start: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if !start || !is_letter(c) {
            out.push(c);
            start |= c.is_whitespace();
            continue;
        }
        start = false;
        match (tailoring, c) {
            (Tailoring::Turkic, 'i') => out.push('İ'),
            (Tailoring::Dutch, 'i' | 'I') if chars.as_str().starts_with(['j', 'J']) => {
                chars.next();
                out.push_str("IJ");
            }
            (Tailoring::Lithuanian, _) if is_soft_dotted(c) && mark_above(chars.as_str()) == Some(DOT_ABOVE) => {
                TextTransform::push_titlecase(&mut out, c);
                let (below, rest) = chars.as_str().split_once(DOT_ABOVE).unwrap();
                out.push_str(below);
                chars = rest.chars();
            }
            _ => TextTransform::push_titlecase(&mut out, c),
        }
    }
    out
}

fn is_soft_dotted(c: char) -> bool {
    CodePointSetData::new::<SoftDotted>().contains(c)
}

/// The mark next above the letter that `rest` follows. Marks elsewhere on it may come before.
fn mark_above(rest: &str) -> Option<char> {
    use CanonicalCombiningClass as Class;
    let class = |c| CodePointMapData::<Class>::new().get(c);
    rest.chars()
        .find(|&c| matches!(class(c), Class::NotReordered | Class::Above))
        .filter(|&c| class(c) == Class::Above)
}

fn without_soft_dots(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut dotted = false;
    for (at, c) in text.char_indices() {
        if c == DOT_ABOVE && std::mem::take(&mut dotted) {
            continue;
        }
        out.push(c);
        if is_soft_dotted(c) {
            dotted = mark_above(&text[at + c.len_utf8()..]) == Some(DOT_ABOVE);
        }
    }
    out
}

fn turkic_small(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut dotted = false;
    for (at, c) in text.char_indices() {
        match c {
            'İ' => out.push('i'),
            'I' => {
                dotted = mark_above(&text[at + 1..]) == Some(DOT_ABOVE);
                out.push(if dotted { 'i' } else { 'ı' });
            }
            DOT_ABOVE if dotted => dotted = false,
            _ => out.push(c),
        }
    }
    out
}

fn lithuanian_small(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        match c {
            'Ì' => out.push_str("i\u{307}\u{300}"),
            'Í' => out.push_str("i\u{307}\u{301}"),
            'Ĩ' => out.push_str("i\u{307}\u{303}"),
            'I' | 'J' | 'Į' if mark_above(&text[at + c.len_utf8()..]).is_some() => {
                out.push(c);
                out.push(DOT_ABOVE);
            }
            _ => out.push(c),
        }
    }
    out
}

/// What a Greek letter carries besides breathings and marks of length, which capitals do not show.
#[derive(Clone, Copy, Default)]
struct GreekMarks {
    accent: bool,
    dialytika: bool,
    iota: bool,
}

/// The capital of a Greek letter without its marks, and those marks.
fn greek_letter(c: char) -> Option<(char, GreekMarks)> {
    let n = c as u32;
    let low = n & 0xf;
    let of = |letters: &str, i: u32| letters.chars().nth(i as usize);
    let marks = |accent, dialytika, iota| GreekMarks {
        accent,
        dialytika,
        iota,
    };
    let with_iota = matches!(low, 2 | 3 | 4 | 7 | 0xc);
    let (capital, marks) = match n {
        0x391..=0x3a9 | 0x3b1..=0x3c9 => (c.to_uppercase().next(), GreekMarks::default()),
        0x386 | 0x388..=0x38f => (of("ΑΑΕΗΙΙΟΟΥΩ", n - 0x386), marks(true, false, false)),
        0x3ac..=0x3af => (of("ΑΕΗΙ", n - 0x3ac), marks(true, false, false)),
        0x3cc..=0x3ce => (of("ΟΥΩ", n - 0x3cc), marks(true, false, false)),
        0x3aa | 0x3ca => (Some('Ι'), marks(false, true, false)),
        0x3ab | 0x3cb => (Some('Υ'), marks(false, true, false)),
        0x390 => (Some('Ι'), marks(true, true, false)),
        0x3b0 => (Some('Υ'), marks(true, true, false)),
        0x1f00..=0x1f6f => (of("ΑΕΗΙΟΥΩ", (n - 0x1f00) / 16), marks(low & 7 > 1, false, false)),
        0x1f70..=0x1f7d => (of("ΑΕΗΙΟΥΩ", (n - 0x1f70) / 2), marks(true, false, false)),
        0x1f80..=0x1faf => (of("ΑΗΩ", (n - 0x1f80) / 16), marks(low & 7 > 1, false, true)),
        0x1fb0..=0x1fbc => (
            Some('Α'),
            marks(!matches!(low, 0 | 1 | 3 | 8 | 9 | 0xc), false, with_iota),
        ),
        0x1fc8 | 0x1fc9 => (Some('Ε'), marks(true, false, false)),
        0x1fc2..=0x1fcc => (Some('Η'), marks(!matches!(low, 3 | 0xc), false, with_iota)),
        0x1fd0..=0x1fdb => (
            Some('Ι'),
            marks(!matches!(low, 0 | 1 | 8 | 9), matches!(low, 2 | 3 | 7), false),
        ),
        0x1fe4 | 0x1fe5 | 0x1fec => (Some('Ρ'), GreekMarks::default()),
        0x1fe0..=0x1feb => (
            Some('Υ'),
            marks(!matches!(low, 0 | 1 | 8 | 9), matches!(low, 2 | 3 | 7), false),
        ),
        0x1ff8 | 0x1ff9 => (Some('Ο'), marks(true, false, false)),
        0x1ff2..=0x1ffc => (Some('Ω'), marks(!matches!(low, 3 | 0xc), false, with_iota)),
        _ => return None,
    };
    Some((capital?, marks))
}

/// Capitals without accents. A dialytika stays, and stands in for an accent whose loss would make
/// two vowels read as one. The word `ή` (or) keeps its accent; what stands in another element beside
/// it is not looked at.
fn greek_capitals(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_word = false;
    let mut after_accent = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let Some((capital, mut marks)) = greek_letter(c) else {
            out.extend(c.to_uppercase());
            in_word = c.is_alphabetic();
            after_accent = false;
            continue;
        };
        let split = after_accent && matches!(capital, 'Ι' | 'Υ');
        loop {
            match chars.as_str().chars().next() {
                Some('\u{300}'..='\u{303}' | '\u{311}' | '\u{342}') => marks.accent = true,
                Some('\u{308}') => marks.dialytika = true,
                Some('\u{344}') => (marks.accent, marks.dialytika) = (true, true),
                Some('\u{345}') => marks.iota = true,
                Some('\u{304}' | '\u{306}' | '\u{313}' | '\u{314}' | '\u{343}') => {}
                _ => break,
            }
            chars.next();
        }
        let vowel = "ΑΕΗΙΟΥΩ".contains(capital);
        let alone = !in_word && !chars.as_str().starts_with(char::is_alphabetic);
        out.push(match capital {
            'Η' if marks.accent && !marks.iota && alone => 'Ή',
            'Ι' if marks.dialytika || split => 'Ϊ',
            'Υ' if marks.dialytika || split => 'Ϋ',
            _ => capital,
        });
        if marks.iota {
            out.push('Ι');
        }
        in_word = true;
        after_accent = vowel && marks.accent && !marks.dialytika && !split;
    }
    out
}
