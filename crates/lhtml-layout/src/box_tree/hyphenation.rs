//! English automatic hyphenation, using the US English patterns and exceptions
//! described in hyph-en-us.LICENSE.

use lhtml_css::ComputedValues;
use lhtml_css::properties::{Hyphens, LineBreak, WordBreak};
use lhtml_text::unicode::SOFT_HYPHEN;
use unicode_segmentation::UnicodeSegmentation;

use super::{BoxId, BoxKind, Builder, LayoutBox};

const DATA: &[u8] = include_bytes!("hyph-en-us.hyb");
// Longer tokens are typically identifiers or concatenated text. Keep matching
// bounded independently of the document text limit.
const MAX_WORD: usize = 64;
const MIN_BEFORE: usize = 2;
const MIN_AFTER: usize = 3;

pub(super) fn enabled(style: &ComputedValues) -> bool {
    style.hyphens == Hyphens::Auto
        && super::wraps(style)
        && style.word_break != WordBreak::BreakAll
        && style.line_break != LineBreak::Anywhere
        && english(style)
}

fn english(style: &ComputedValues) -> bool {
    style
        .language
        .as_deref()
        .and_then(|tag| tag.split('-').next())
        .is_some_and(|primary| primary.eq_ignore_ascii_case("en"))
}

impl Builder<'_> {
    pub(super) fn hyphenate_inline_runs(&mut self, children: &[BoxId]) {
        let mut leaves = Vec::new();
        self.inline_leaves(children, &mut leaves);
        leaves.retain(|id| {
            let b = &self.boxes[id.index()];
            !b.is_float() && !b.style.position.is_absolute()
        });
        let mut start = 0;
        for end in 0..=leaves.len() {
            if end == leaves.len() || !matches!(self.boxes[leaves[end].index()].kind, BoxKind::Text(_)) {
                insert_opportunities(&mut self.boxes, &leaves[start..end], &mut self.text_left);
                start = end + 1;
            }
        }
    }
}

fn insert_opportunities(boxes: &mut [LayoutBox], leaves: &[BoxId], extra_bytes: &mut usize) {
    if *extra_bytes < SOFT_HYPHEN.len_utf8() || !leaves.iter().any(|id| enabled(&boxes[id.index()].style)) {
        return;
    }
    // Segment words across text-box boundaries before matching the patterns.
    // Keep each inserted discretionary break in the box whose style paints it.
    let mut text = String::new();
    let mut ends = Vec::with_capacity(leaves.len());
    for &id in leaves {
        let BoxKind::Text(part) = &boxes[id.index()].kind else {
            unreachable!()
        };
        text.push_str(part);
        ends.push(text.len());
    }
    let mut additions = Vec::new();
    for (start, word) in text.split_word_bound_indices() {
        // Punctuation delimits words. A word containing an explicit soft
        // hyphen, a digit or an unsupported letter gets no automatic breaks.
        if !(MIN_BEFORE + MIN_AFTER..=MAX_WORD).contains(&word.len()) || !word.bytes().all(|b| b.is_ascii_alphabetic())
        {
            continue;
        }
        let first = ends.partition_point(|&end| end <= start);
        let last = ends.partition_point(|&end| end < start + word.len());
        if !leaves[first..=last].iter().all(|id| english(&boxes[id.index()].style)) {
            continue;
        }
        for offset in opportunities(word) {
            let leaf = ends.partition_point(|&end| end < start + offset);
            if enabled(&boxes[leaves[leaf].index()].style) {
                let leaf_start = if leaf == 0 { 0 } else { ends[leaf - 1] };
                additions.push((leaf, start + offset - leaf_start));
                *extra_bytes -= SOFT_HYPHEN.len_utf8();
                if *extra_bytes < SOFT_HYPHEN.len_utf8() {
                    break;
                }
            }
        }
        if *extra_bytes < SOFT_HYPHEN.len_utf8() {
            break;
        }
    }
    for group in additions.chunk_by(|a, b| a.0 == b.0) {
        let BoxKind::Text(part) = &mut boxes[leaves[group[0].0].index()].kind else {
            unreachable!()
        };
        let mut expanded = String::with_capacity(part.len() + group.len() * SOFT_HYPHEN.len_utf8());
        let mut start = 0;
        for &(_, end) in group {
            expanded.push_str(&part[start..end]);
            expanded.push(SOFT_HYPHEN);
            start = end;
        }
        expanded.push_str(&part[start..]);
        *part = expanded;
    }
}

fn opportunities(word: &str) -> impl Iterator<Item = usize> + use<> {
    let mut scores = [0u8; MAX_WORD + 3];
    score(word, &mut scores);
    (MIN_BEFORE..=word.len() - MIN_AFTER).filter(move |&i| scores[i + 1] % 2 == 1)
}

fn read_u32(at: usize) -> usize {
    u32::from_le_bytes(DATA[at..at + 4].try_into().unwrap()) as usize
}

// The bundled data uses Minikin's HYB v0 layout. A zero alphabet code
// delimits the word. At every matching trie node, merge the pattern's scores
// by maximum; the final odd scores mark eligible breaks.
fn score(word: &str, scores: &mut [u8; MAX_WORD + 3]) {
    let alphabet = read_u32(8);
    let trie = read_u32(12);
    let patterns = read_u32(16);
    let alphabet_min = read_u32(alphabet + 4);
    let char_mask = read_u32(trie + 4);
    let link_shift = read_u32(trie + 8);
    let link_mask = read_u32(trie + 12);
    let pattern_shift = read_u32(trie + 16);
    let pool = patterns + read_u32(patterns + 8);

    let mut padded = [0u8; MAX_WORD + 2];
    for (index, letter) in word.bytes().enumerate() {
        padded[index + 1] = DATA[alphabet + 12 + usize::from(letter) - alphabet_min];
    }
    let padded = &padded[..word.len() + 2];
    for start in 0..padded.len() {
        let mut node = 0;
        for (i, &letter) in padded.iter().enumerate().skip(start) {
            let letter = usize::from(letter);
            let entry = read_u32(trie + 24 + 4 * (node + letter));
            if entry & char_mask != letter {
                break;
            }
            node = (entry & link_mask) >> link_shift;
            let pattern = read_u32(trie + 24 + 4 * node) >> pattern_shift;
            if pattern != 0 {
                let packed = read_u32(patterns + 16 + 4 * pattern);
                let len = packed >> 26;
                let trailing_zeroes = (packed >> 20) & 63;
                let data_start = pool + (packed & 0xfffff);
                let end = i + 2 - trailing_zeroes;
                for (score, &weight) in scores[end - len..end]
                    .iter_mut()
                    .zip(&DATA[data_start..data_start + len])
                {
                    *score = (*score).max(weight);
                }
            }
        }
    }
}
