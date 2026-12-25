//! Continue segmenting a grapheme after its cell can store no more scalars.

use unicode_segmentation::UnicodeSegmentation;

use crate::tables::CLUSTER_MAX;
use crate::term::Core;

impl Core {
    /// `text` includes the first scalar dropped by the per-cell or table cap.
    pub(crate) fn remember_dropped_grapheme(&mut self, text: &str) {
        self.grapheme_tail.clear();
        self.grapheme_tail.push_str(text);
        bound_tail(&mut self.grapheme_tail);
    }

    pub(crate) fn extend_dropped_grapheme(&mut self, c: char) -> bool {
        self.grapheme_tail.push(c);
        if self.grapheme_tail.graphemes(true).nth(1).is_some() {
            self.grapheme_tail.clear();
            return false;
        }
        self.counts.marks_dropped += 1;
        bound_tail(&mut self.grapheme_tail);
        true
    }
}

/// Preserve the last scalar for all adjacent-pair rules. Only GB9c, GB11 and GB12/13 need
/// earlier context. Keep a representative prefix for the matching rule, using the segmenter's
/// own Unicode properties to distinguish Extend, Linker, Consonant and Extended_Pictographic.
/// The next reduction is due after another cell's worth of UTF-8 has accumulated.
fn bound_tail(tail: &mut String) {
    if tail.len() <= 4 * CLUSTER_MAX {
        return;
    }
    let mut chars = tail.chars().rev();
    let last = chars.next().expect("nonempty overflow context");
    let ri = |ch: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&ch);
    let mut prefix = "";
    if ri(last) && chars.next().is_some_and(ri) {
        // A single grapheme contains at most two consecutive regional indicators.
        prefix = "🇦";
    } else {
        // Each probe tests the suffix of the current grapheme. If the last scalar alone
        // makes the same join, it already supplies the required context.
        let mut single = last.to_string();
        for (suffix, keep) in [
            ("👩", "👩"),         // GB11: pictograph Extend* ZWJ
            ("\u{200d}👩", "👩"), // GB11: pictograph Extend*
            ("क", "क्"),           // GB9c: consonant and a linker
            ("्क", "क"),           // GB9c: consonant, linker still to come
        ] {
            if !joins(&mut single, suffix) && joins(tail, suffix) {
                prefix = keep;
                break;
            }
        }
    }
    tail.clear();
    tail.push_str(prefix);
    tail.push(last);
}

fn joins(text: &mut String, suffix: &str) -> bool {
    let len = text.len();
    text.push_str(suffix);
    let joined = text.graphemes(true).nth(1).is_none();
    text.truncate(len);
    joined
}
