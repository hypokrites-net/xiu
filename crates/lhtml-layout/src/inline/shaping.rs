//! Shaping across inline box boundaries (css-text-3 §7.3): an inline element that changes
//! nothing about the glyphs does not part the letters on its two sides. Text of one shaping
//! style is shaped together, ligatures and kerning included. Where only the style parts two
//! joining letters, each keeps the form it takes beside the other.

use std::collections::HashMap;
use std::ops::Range;

use lhtml_css::ComputedValues;
use lhtml_css::properties::{UnicodeBidi, VerticalAlign};
use lhtml_text::unicode::script_runs;
use lhtml_text::{Direction, Script, ShapedRun};

use super::{Boundary, Item, ParagraphLevels, decorated_edge, segment_ends, shape_segment, text_of};
use crate::box_tree::{BoxId, BoxTree};
use crate::flow::Layout;
use crate::font_query;

/// What the neighbours of a text box do to its glyphs.
#[derive(Default)]
pub(crate) struct Joined {
    /// The segments, by where they start, that are shaped with the text next to the box.
    pub(super) runs: HashMap<usize, ShapedRun>,
    /// The text around the box that its outer letters join with.
    pub(super) context: [String; 2],
}

/// A segment that ends or starts at the edge of its text box.
struct Part {
    id: BoxId,
    range: Range<usize>,
    /// What parts it from the segment before.
    boundary: Boundary,
    /// A line can break inside it.
    divided: bool,
}

/// The shaper looks this many characters around a run.
const CONTEXT: usize = 5;

/// Whether the outermost letter of a text, seen from its edge, connects to what is there. Marks
/// and formatting controls are transparent (Unicode 9.2), except the joiners.
fn joins(mut from_edge: impl Iterator<Item = char>) -> bool {
    use icu_properties::{CodePointMapData, props::GeneralCategory as Gc};
    from_edge
        .find(|&c| {
            matches!(c, '\u{200c}' | '\u{200d}')
                || !matches!(
                    CodePointMapData::<Gc>::new().get(c),
                    Gc::NonspacingMark | Gc::EnclosingMark | Gc::Format
                )
        })
        .is_some_and(|c| c == '\u{200d}' || lhtml_text::unicode::cursive_letter(c))
}

/// What the ends of `text[range]` join with: the box's own text, or past it `outer`.
/// An invalid byte range has no joining context.
pub(super) fn context_of<'a>(text: &'a str, range: &Range<usize>, outer: &'a [String; 2]) -> [&'a str; 2] {
    let Some(slice) = text.get(range.clone()) else {
        return [""; 2];
    };
    let before = if range.start > 0 {
        &text[..range.start]
    } else {
        &outer[0]
    };
    let after = if range.end < text.len() {
        &text[range.end..]
    } else {
        &outer[1]
    };
    [
        if joins(before.chars().rev()) && joins(slice.chars()) {
            before
        } else {
            ""
        },
        if joins(after.chars()) && joins(slice.chars().rev()) {
            after
        } else {
            ""
        },
    ]
}

/// §7.3: a boundary breaks shaping when margin, border or padding part the text there, when the
/// box is not on the baseline, or when it is isolated for bidi.
fn breaks_shaping(tree: &BoxTree, item: Item) -> bool {
    let (id, piece) = match item {
        Item::Start(id) => (id, super::Piece::Start(id)),
        Item::End(id) => (id, super::Piece::End(id)),
        Item::Placeholder(_) | Item::Float(_) => return false,
        _ => return true,
    };
    let style = &tree.get(id).style;
    decorated_edge(&piece, tree, 100.)
        || style.vertical_align != VerticalAlign::Baseline
        || matches!(
            style.unicode_bidi,
            UnicodeBidi::Isolate | UnicodeBidi::IsolateOverride | UnicodeBidi::Plaintext
        )
}

/// Whether two styles choose the same glyphs at the same advances.
fn same_shaping(a: &ComputedValues, b: &ComputedValues) -> bool {
    font_query(a) == font_query(b)
        && a.font_size == b.font_size
        && a.font_size_adjust == b.font_size_adjust
        && a.shaping_language() == b.shaping_language()
        && a.open_type_features() == b.open_type_features()
        && a.letter_spacing == b.letter_spacing
        && a.word_spacing == b.word_spacing
        && a.font_variant_emoji == b.font_variant_emoji
        && a.font_variant_numeric == b.font_variant_numeric
}

/// Whether one glyph can stand for text of both styles.
fn same_paint(a: &ComputedValues, b: &ComputedValues) -> bool {
    a.color == b.color
        && a.font_palette == b.font_palette
        && a.text_fill_color == b.text_fill_color
        && a.background_color == b.background_color
        && a.text_shadow == b.text_shadow
        && a.text_decorations == b.text_decorations
        && a.visibility == b.visibility
        && a.opacity == b.opacity
        && a.position == b.position
}

impl Layout<'_> {
    /// Shapes the words that inline elements divide, before their boxes are shaped.
    pub(super) fn join_texts(
        &mut self,
        root: BoxId,
        items: &[Item],
        ruby: &HashMap<BoxId, Vec<BoxId>>,
        bidi: Option<&ParagraphLevels>,
    ) {
        let tree = self.tree;
        let mut pairs = Vec::new();
        let mut kana = Vec::new();
        let mut previous = None;
        for &item in items {
            match item {
                Item::Text(id, boundary) => {
                    // a ruby base keeps its own reading and advance
                    let base = ruby.contains_key(&id);
                    if !base && !self.segments.contains_key(&id) {
                        let text = text_of(tree, id);
                        if !text.is_ascii() && text.chars().any(|c| Script::of(c).is_kana()) {
                            kana.push(id);
                        }
                    }
                    if let Some(left) = previous.filter(|_| !base) {
                        pairs.push((left, id, boundary));
                    }
                    previous = (!base).then_some(id);
                }
                _ if breaks_shaping(tree, item) => previous = None,
                _ => {}
            }
        }
        pairs.retain(|(left, ..)| !self.segments.contains_key(left));
        if pairs.is_empty() && kana.is_empty() {
            return;
        }
        let computed;
        let bidi = match bidi {
            Some(bidi) => bidi,
            None => {
                computed = ParagraphLevels::new(tree, root, items);
                &computed
            }
        };
        for id in kana {
            self.join_kana(id, bidi);
        }
        pairs.retain(|(left, right, _)| {
            let end = bidi.starts[left] + text_of(tree, *left).len();
            bidi.levels[end - 1] == bidi.levels[bidi.starts[right]]
        });
        // Letters also join past a box that holds nothing but marks and controls.
        for (i, &(left, right, _)) in pairs.iter().enumerate() {
            let mut before = String::new();
            if i > 0 && pairs[i - 1].1 == left && text_of(tree, left).chars().count() < CONTEXT {
                before = self.joined[&left].context[0].clone();
            }
            before.push_str(text_of(tree, left));
            if let Some((from, _)) = before.char_indices().rev().nth(CONTEXT - 1) {
                before.drain(..from);
            }
            self.joined.entry(right).or_default().context[0] = before;
        }
        for (i, &(left, right, _)) in pairs.iter().enumerate().rev() {
            let mut after = "";
            if pairs.get(i + 1).is_some_and(|next| next.0 == right) {
                after = &self.joined[&right].context[1];
            }
            let after = text_of(tree, right)
                .chars()
                .chain(after.chars())
                .take(CONTEXT)
                .collect();
            self.joined.entry(left).or_default().context[1] = after;
        }
        let mut chain: Vec<Part> = Vec::new();
        for (left, right, boundary) in pairs {
            let (a, b) = (text_of(tree, left), text_of(tree, right));
            let (left_style, style) = (&tree.get(left).style, &tree.get(right).style);
            if boundary.ordinary()
                || a.ends_with([' ', '\t'])
                || b.starts_with('\t')
                || !same_shaping(left_style, style)
            {
                continue;
            }
            if chain
                .last()
                .is_none_or(|part| part.id != left || part.range.end != a.len())
            {
                self.shape_chain(&std::mem::take(&mut chain), bidi);
                let (ends, divisions) = segment_ends(a, left_style, left_style);
                let start = ends.iter().rev().nth(1).copied().unwrap_or(0);
                chain.push(Part {
                    id: left,
                    range: start..a.len(),
                    boundary: Boundary::None,
                    divided: divisions.iter().any(|&(at, _)| at > start && at < a.len()),
                });
            }
            let (ends, divisions) = segment_ends(b, style, style);
            chain.push(Part {
                id: right,
                range: 0..ends[0],
                boundary,
                divided: divisions.iter().any(|&(at, _)| at > 0 && at < ends[0]),
            });
        }
        self.shape_chain(&chain, bidi);
    }

    // CSS Fonts 4 §6.3: kerning applies between adjacent glyphs. The soft
    // wrap opportunities between kana must not split OpenType pair lookups.
    // Give each segment back its own glyphs, keeping every break available.
    fn join_kana(&mut self, id: BoxId, bidi: &ParagraphLevels) {
        let text = text_of(self.tree, id);
        let style = &self.tree.get(id).style;
        let (ends, _) = segment_ends(text, style, style);
        let mut parts = Vec::new();
        let mut start = 0;
        for end in ends {
            let slice = &text[start..end];
            if slice.starts_with(|c| Script::of(c).is_kana())
                && slice.chars().all(|c| {
                    let script = Script::of(c);
                    script.is_kana() || script.is_shared() && !c.is_whitespace() && !c.is_control() && c != '\u{ad}'
                })
            {
                parts.push(Part {
                    id,
                    range: start..end,
                    boundary: Boundary::Ordinary,
                    divided: false,
                });
            } else if !parts.is_empty() {
                self.shape_parts(&parts, bidi);
                parts.clear();
            }
            start = end;
        }
        // If a glyph crosses a possible break, shape normally instead.
        self.shape_parts(&parts, bidi);
    }

    /// Shapes the parts of one word together and gives each its clusters. A ligature belongs to
    /// the part it starts in, if nothing can tell the parts it covers from each other.
    fn shape_chain(&mut self, parts: &[Part], bidi: &ParagraphLevels) {
        // A page chooses how many elements divide a word: no recursion, and every edge that
        // fails is cut at once, so that the text is not shaped again for each of them.
        let mut chains = vec![parts];
        while let Some(parts) = chains.pop() {
            let edges = self.shape_parts(parts, bidi);
            let mut start = 0;
            for end in edges.iter().copied().chain((!edges.is_empty()).then_some(parts.len())) {
                chains.push(&parts[start..end]);
                start = end;
            }
        }
    }

    /// Shapes `parts` as one text, or returns the edges that no glyph may cross but one does.
    fn shape_parts(&mut self, parts: &[Part], bidi: &ParagraphLevels) -> Vec<usize> {
        let [first, .., last] = parts else { return Vec::new() };
        let tree = self.tree;
        let mut text = String::new();
        let mut levels = Vec::new();
        let mut starts = Vec::with_capacity(parts.len());
        for part in parts {
            starts.push(text.len());
            levels.extend_from_slice(&bidi.levels[bidi.starts[&part.id]..][part.range.clone()]);
            text.push_str(&text_of(tree, part.id)[part.range.clone()]);
        }
        let style = tree.get(first.id).style.clone();
        let size = self.font_info(&style).size;
        let outer = |part: &Part, side: usize| {
            let context = self.joined.get(&part.id).map(|j| &j.context);
            context_of(
                text_of(tree, part.id),
                &part.range,
                context.unwrap_or(&Default::default()),
            )[side]
                .to_owned()
        };
        let context = [outer(first, 0), outer(last, 1)];
        let run = shape_segment(
            self.text,
            (&text, &levels),
            (0..text.len(), Direction::Ltr),
            &script_runs(&text),
            &style,
            &font_query(&style),
            size,
            [&context[0], &context[1]],
        );
        let mut clusters: Vec<_> = run.glyphs.iter().map(|g| g.cluster as usize).collect();
        clusters.sort_unstable();
        let mut edges: Vec<usize> = (1..parts.len()).collect();
        edges.retain(|&i| {
            let (left, right) = (&parts[i - 1], &parts[i]);
            clusters.binary_search(&starts[i]).is_err()
                && (right.boundary != Boundary::None
                    || left.divided
                    || right.divided
                    || !same_paint(&tree.get(left.id).style, &tree.get(right.id).style))
        });
        if !edges.is_empty() {
            return edges;
        }
        let mut runs: Vec<_> = parts
            .iter()
            .map(|_| ShapedRun {
                ascent: run.ascent,
                descent: run.descent,
                ..ShapedRun::default()
            })
            .collect();
        let mut pen = 0.;
        for mut glyph in run.glyphs {
            let index = starts.partition_point(|&start| start <= glyph.cluster as usize) - 1;
            let own = &mut runs[index];
            glyph.x += own.width - pen;
            glyph.cluster -= starts[index] as u32;
            pen += glyph.advance;
            own.width += glyph.advance;
            own.glyphs.push(glyph);
        }
        for (part, run) in parts.iter().zip(runs) {
            self.joined
                .entry(part.id)
                .or_default()
                .runs
                .insert(part.range.start, run);
        }
        Vec::new()
    }
}
