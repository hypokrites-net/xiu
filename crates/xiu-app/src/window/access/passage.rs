//! The text of a document or of a field as a screen reader walks it: units, moves, search and
//! places. The same on every system, so that every provider counts alike. Offsets and half-open
//! ranges count Unicode scalars, as in [`xiu_term::access::Text`].
mod ranges;
use super::tree::{Area, Node};
use crate::tab::access::Snapshot;
use std::ops::Range;
use xiu_core::scene::Point;
use xiu_core::text::cells;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unit {
    /// What is drawn as one: a letter with its marks.
    Character,
    /// A run of letters and digits, or of other marks, with the blanks after it.
    Word,
    /// A row of the screen.
    Line,
    /// Up to a line break: rows that wrap are one.
    Paragraph,
    /// Everything. Nothing is told of colours, so all of it looks alike.
    Document,
}

pub(super) struct Passage<'a> {
    node: &'a Node,
    text: &'a str,
    /// The characters in it.
    pub len: usize,
    /// Where the rows start. One row for a field.
    rows: Vec<usize>,
    pub caret: Option<usize>,
    selection: Vec<Range<usize>>,
    drawn: Option<&'a Snapshot>,
    area: Option<Area>,
}

#[derive(PartialEq)]
enum Class {
    Blank,
    Break,
    Letter,
    Mark,
}

fn class(cluster: &str) -> Class {
    match cluster.chars().next() {
        Some('\n') => Class::Break,
        Some(c) if c.is_whitespace() => Class::Blank,
        Some(c) if c.is_alphanumeric() || c == '_' => Class::Letter,
        _ => Class::Mark,
    }
}

impl<'a> Passage<'a> {
    /// None for a node without text, or while its text is withheld.
    pub fn of(node: &'a Node) -> Option<Self> {
        if let Some(drawn) = &node.text {
            let text = &drawn.content;
            return Some(Self {
                node,
                text: &text.text,
                len: text.text.chars().count(),
                rows: text.row_starts().collect(),
                caret: text.caret,
                selection: text.selection.clone(),
                drawn: Some(drawn),
                area: node.area,
            });
        }
        let line = node.line.as_ref()?;
        let text = node.value.as_deref().unwrap_or_default();
        let selected = !line.selection.is_empty();
        Some(Self {
            node,
            text,
            len: text.chars().count(),
            rows: vec![0],
            caret: Some(line.caret),
            selection: selected
                .then(|| line.selection.clone())
                .into_iter()
                .collect(),
            drawn: None,
            area: node.area,
        })
    }

    pub fn clamp(&self, range: &Range<usize>) -> Range<usize> {
        let start = range.start.min(self.len);
        start..range.end.clamp(start, self.len)
    }

    /// What is selected, or else the place of the caret.
    pub fn selection(&self) -> Vec<Range<usize>> {
        if self.selection.is_empty() {
            self.caret.map(|c| c..c).into_iter().collect()
        } else {
            self.selection.clone()
        }
    }

    pub fn slice(&self, range: &Range<usize>) -> &'a str {
        let range = self.clamp(range);
        let mut at = self.text.char_indices().map(|(i, _)| i);
        let mut byte = |n: Option<usize>| n.and_then(|n| at.nth(n)).unwrap_or(self.text.len());
        let start = byte(Some(range.start));
        // The iterator stands after the start.
        let end = match range.len() {
            0 => start,
            n => byte(Some(n - 1)),
        };
        &self.text[start..end]
    }

    /// As [`Self::slice`], cut before it is longer than `max` UTF-16 units.
    pub fn slice_utf16(&self, range: &Range<usize>, max: usize) -> &'a str {
        let text = self.slice(range);
        let mut units = 0;
        let end = text.char_indices().find(|(_, c)| {
            units += c.len_utf16();
            units > max
        });
        &text[..end.map_or(text.len(), |(i, _)| i)]
    }

    /// The glyphs: where each starts, and its text.
    fn clusters(&self) -> impl Iterator<Item = (usize, &'a str)> {
        let mut at = 0;
        self.text
            .split_inclusive('\n')
            .flat_map(|line| {
                let (line, end) = line
                    .strip_suffix('\n')
                    .map_or((line, None), |l| (l, Some("\n")));
                cells(line).map(|(_, label, _)| label).chain(end)
            })
            .map(move |label| {
                let start = at;
                at += label.chars().count();
                (start, label)
            })
    }

    /// Where the units start, in order and never empty. An empty last line is a unit at the end.
    fn starts(&self, unit: Unit) -> Vec<usize> {
        let mut starts = match unit {
            Unit::Character => self.clusters().map(|(at, _)| at).collect(),
            Unit::Word => {
                let mut before = Class::Break;
                self.clusters()
                    .filter_map(|(at, label)| {
                        let is = class(label);
                        // Blanks belong to the word before them, but not over a line break.
                        let starts = before == Class::Break || is != before && is != Class::Blank;
                        before = is;
                        starts.then_some(at)
                    })
                    .collect()
            }
            Unit::Line => self.rows.clone(),
            Unit::Paragraph => {
                let breaks = self.text.chars().enumerate().filter(|(_, c)| *c == '\n');
                [0].into_iter().chain(breaks.map(|(i, _)| i + 1)).collect()
            }
            Unit::Document => vec![0],
        };
        if starts.is_empty() {
            starts.push(0);
        }
        starts
    }

    /// The unit around the start of `range`. After the last character there is no other one, so
    /// that a caret there reads as nothing and not as the character before it.
    pub fn expand(&self, range: &Range<usize>, unit: Unit) -> Range<usize> {
        let at = range.start.min(self.len);
        if at == self.len && matches!(unit, Unit::Character | Unit::Word) {
            return at..at;
        }
        let starts = self.starts(unit);
        self.unit(&starts, starts.partition_point(|&s| s <= at) - 1)
    }

    fn unit(&self, starts: &[usize], index: usize) -> Range<usize> {
        starts[index]..starts.get(index + 1).copied().unwrap_or(self.len)
    }

    /// Moves a place over `count` bounds of units, as far as there are any. The place, and how
    /// many it was.
    pub fn step(&self, at: usize, unit: Unit, count: i32) -> (usize, i32) {
        let mut bounds = self.starts(unit);
        if bounds.last() != Some(&self.len) {
            bounds.push(self.len);
        }
        let at = at.min(self.len);
        let wanted = usize::try_from(count.unsigned_abs()).unwrap_or(usize::MAX);
        let (index, moved) = if count > 0 {
            let next = bounds.partition_point(|&b| b <= at);
            (next, wanted.min(bounds.len() - next))
        } else {
            let before = bounds.partition_point(|&b| b < at);
            (before, wanted.min(before))
        };
        if moved == 0 {
            return (at, 0);
        }
        if count > 0 {
            (bounds[index + moved - 1], moved as i32)
        } else {
            (bounds[index - moved], -(moved as i32))
        }
    }

    /// Moves a whole range. A place stays a place. Anything else becomes the unit it comes to.
    pub fn shift(&self, range: &Range<usize>, unit: Unit, count: i32) -> (Range<usize>, i32) {
        let range = self.clamp(range);
        if count == 0 {
            return (range, 0);
        }
        if range.is_empty() {
            let (at, moved) = self.step(range.start, unit, count);
            return (at..at, moved);
        }
        let starts = self.starts(unit);
        let from = starts.partition_point(|&s| s <= range.start) - 1;
        let to = from
            .saturating_add_signed(count as isize)
            .min(starts.len() - 1);
        (self.unit(&starts, to), to as i32 - from as i32)
    }

    /// The first `words` in `range`, or the last.
    pub fn find(
        &self,
        range: &Range<usize>,
        words: &str,
        backward: bool,
        any_case: bool,
    ) -> Option<Range<usize>> {
        let range = self.clamp(range);
        let text: Vec<char> = self.slice(&range).chars().collect();
        let words: Vec<char> = words.chars().collect();
        if words.is_empty() {
            return None;
        }
        let same = |a: &char, b: &char| a == b || any_case && a.to_lowercase().eq(b.to_lowercase());
        let mut found = text
            .windows(words.len())
            .enumerate()
            .filter(|(_, w)| w.iter().zip(&words).all(|(a, b)| same(a, b)))
            .map(|(i, _)| range.start + i);
        let start = if backward {
            found.next_back()
        } else {
            found.next()
        }?;
        Some(start..start + words.len())
    }

    /// The place of each row of `range` in physical window pixels, none for a place without
    /// width. Hidden glyphs have no rectangle.
    pub fn areas(&self, range: &Range<usize>) -> Vec<Area> {
        let range = self.clamp(range);
        if range.is_empty() {
            return Vec::new();
        }
        let Some(drawn) = self.drawn else {
            let mut rows: Vec<Area> = Vec::new();
            for (r, area) in &self.node.glyphs {
                let ((x, y), (right, bottom)) = *area;
                if r.end <= range.start || r.start >= range.end {
                    continue;
                }
                if let Some((_, (edge, _))) = rows
                    .last_mut()
                    .filter(|((_, top), (_, base))| *top == y && *base == bottom)
                {
                    *edge = right;
                } else {
                    rows.push(((x, y), (right, bottom)));
                }
            }
            return rows;
        };
        let mut areas = Vec::new();
        for i in 0..self.rows.len() {
            let row = self.unit(&self.rows, i);
            let part = row.start.max(range.start)..row.end.min(range.end);
            if part.is_empty() {
                continue;
            }
            // A line break has a place only where nothing else has: on an empty row.
            let last = part.end - 1;
            let breaks = self.slice(&(last..part.end)) == "\n" && last > part.start;
            let last = if breaks { last - 1 } else { last };
            if let (Some((a, b)), Some((c, d))) =
                (drawn.rectangle(part.start), drawn.rectangle(last))
            {
                areas.push(((a.0.min(c.0), a.1.min(c.1)), (b.0.max(d.0), b.1.max(d.1))));
            }
        }
        areas
    }

    /// The character at a point, or at the nearest point that has text.
    pub fn at(&self, (x, y): Point) -> usize {
        if self.drawn.is_none() {
            let distance = |a: &Area| {
                let ((l, t), (r, b)) = *a;
                (x - x.clamp(l, r)).hypot(y - y.clamp(t, b))
            };
            for (r, a) in &self.node.glyphs {
                let ((l, t), (u, b)) = *a;
                if l <= x && x < u && t <= y && y < b {
                    return r.start;
                }
            }
            return self
                .node
                .glyphs
                .iter()
                .min_by(|a, b| distance(&a.1).total_cmp(&distance(&b.1)))
                .map_or(0, |(r, _)| r.start);
        }
        let (Some(drawn), Some(((left, top), (right, bottom)))) = (self.drawn, self.area) else {
            return 0;
        };
        // Within the text by half a pixel, where a cell is.
        let inside = |n: f64, from: f64, to: f64| n.max(from + 0.5).min(to - 0.5);
        drawn
            .hit((x, y))
            .or_else(|| drawn.hit((inside(x, left, right), inside(y, top, bottom))))
            .unwrap_or(0)
    }

    /// The text that a part of the window covers.
    pub fn within(&self, ((left, top), (right, bottom)): Area) -> Range<usize> {
        let start = self.at((left + 0.5, top + 0.5));
        let last = self.at((right - 0.5, bottom - 0.5));
        let end = match self.slice(&(last..last + 1)) {
            "\n" => last,
            _ => self.expand(&(last..last), Unit::Character).end,
        };
        start..end.max(start)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tree::{Line, Role};
    use super::*;
    use std::sync::Arc;
    use xiu_core::grid::{CellSize, Margins};
    use xiu_core::scene::{Camera, Grid, Pose};
    use xiu_term::{Config, Term};

    /// A terminal of ten columns in cells of 8 by 16.
    fn screen(rows: usize, output: &str) -> Node {
        let mut term = Term::new(Config {
            cols: 10,
            rows,
            ..Default::default()
        });
        term.advance(output.as_bytes());
        let (cell, size) = (
            CellSize {
                width: 8,
                height: 16,
            },
            (100, 16 * rows as u32 + 20),
        );
        let mut node = Node::new(Role::Document, "one");
        node.area = Some(((10., 10.), (90., 10. + 16. * rows as f64)));
        node.text = Some(Arc::new(Snapshot {
            id: 1,
            title: String::new(),
            content: term.accessible(term.line_of(0, 0)),
            reach: None,
            camera: Camera::new(size, Pose::FLAT).unwrap(),
            grid: Grid {
                cell,
                margins: Margins::even(10),
                cols: 10,
                rows,
            },
        }));
        node
    }

    fn field(value: &str, caret: usize, selection: Range<usize>) -> Node {
        let mut node = Node::new(Role::Field, "Find");
        node.value = Some(value.into());
        node.line = Some(Line { caret, selection });
        node.area = Some(((1., 2.), (30., 40.)));
        node
    }

    /// The first row wraps inside a word, after a wide and before a combined letter.
    const MIXED: &str = "ls 界界 a.txe\u{301} b\r\n\r\n  _x9=--ok";

    const UNITS: [(Unit, &[&str]); 5] = [
        (
            Unit::Character,
            &[
                "l", "s", " ", "界", "界", " ", "a", ".", "t", "x", "e\u{301}", " ", "b", "\n",
                "\n", " ", " ", "_", "x", "9", "=", "-", "-", "o", "k",
            ],
        ),
        (
            Unit::Word,
            &[
                "ls ",
                "界界 ",
                "a",
                ".",
                "txe\u{301} ",
                "b",
                "\n",
                "\n",
                "  ",
                "_x9",
                "=--",
                "ok",
            ],
        ),
        (
            Unit::Line,
            &["ls 界界 a.", "txe\u{301} b\n", "\n", "  _x9=--ok"],
        ),
        (
            Unit::Paragraph,
            &["ls 界界 a.txe\u{301} b\n", "\n", "  _x9=--ok"],
        ),
        (Unit::Document, &["ls 界界 a.txe\u{301} b\n\n  _x9=--ok"]),
    ];

    #[test]
    fn every_unit_is_walked_forward_and_backward_over_wide_combined_and_wrapped_text() {
        let node = screen(4, MIXED);
        let p = Passage::of(&node).unwrap();
        assert_eq!(p.len, p.text.chars().count());
        for (unit, words) in UNITS {
            // Whole units.
            let mut at = p.expand(&(0..0), unit);
            let mut seen = vec![p.slice(&at)];
            loop {
                let (next, moved) = p.shift(&at, unit, 1);
                if moved == 0 {
                    assert_eq!(next, at, "{unit:?}");
                    break;
                }
                assert_eq!((moved, next.start), (1, at.end), "{unit:?}");
                at = next;
                seen.push(p.slice(&at));
            }
            assert_eq!(seen, words, "{unit:?}");
            let mut back = vec![p.slice(&at)];
            while let (next, -1) = p.shift(&at, unit, -1) {
                at = next;
                back.push(p.slice(&at));
            }
            back.reverse();
            assert_eq!(back, words, "{unit:?}");
            // Places: over each start, and to the end.
            let mut starts = vec![0];
            for word in words {
                starts.push(starts.last().unwrap() + word.chars().count());
            }
            for pair in starts.windows(2) {
                assert_eq!(p.step(pair[0], unit, 1), (pair[1], 1), "{unit:?}");
                assert_eq!(p.step(pair[1], unit, -1), (pair[0], -1), "{unit:?}");
                // From within a unit to its own bounds.
                for inside in pair[0] + 1..pair[1] {
                    assert_eq!(p.step(inside, unit, 1), (pair[1], 1));
                    assert_eq!(p.step(inside, unit, -1), (pair[0], -1));
                    assert_eq!(p.expand(&(inside..inside), unit), pair[0]..pair[1]);
                }
            }
            let all = words.len() as i32;
            assert_eq!(p.step(0, unit, i32::MAX), (p.len, all));
            assert_eq!(p.step(p.len, unit, i32::MIN), (0, -all));
            assert_eq!(p.step(p.len, unit, 1), (p.len, 0));
            assert_eq!(p.step(0, unit, -1), (0, 0));
            let first = p.expand(&(0..0), unit);
            assert_eq!(p.shift(&first, unit, i32::MAX).1, all - 1);
            assert_eq!(p.shift(&(3..3), unit, 0), (3..3, 0));
        }
        // A place moves as a place.
        assert_eq!(p.shift(&(3..3), Unit::Character, 2), (5..5, 2));
    }

    #[test]
    fn after_the_last_character_there_is_none_but_there_is_a_line() {
        let node = field("ls -l", 5, 0..0);
        let p = Passage::of(&node).unwrap();
        assert_eq!(p.expand(&(5..5), Unit::Character), 5..5);
        assert_eq!(p.expand(&(5..5), Unit::Word), 5..5);
        assert_eq!(p.expand(&(5..5), Unit::Line), 0..5);
        // An empty last line is one of its own, and can be reached.
        let node = screen(3, "ab\r\n\r\n");
        let p = Passage::of(&node).unwrap();
        assert_eq!(p.text, "ab\n\n");
        assert_eq!(p.expand(&(4..4), Unit::Line), 4..4);
        assert_eq!(p.shift(&(0..3), Unit::Line, 9), (4..4, 2));
        let node = field("", 0, 0..0);
        let p = Passage::of(&node).unwrap();
        for (unit, _) in UNITS {
            assert_eq!(p.expand(&(0..0), unit), 0..0);
            assert_eq!(p.shift(&(0..0), unit, 1), (0..0, 0));
        }
    }

    #[test]
    fn a_range_is_cut_to_the_text_there_is() {
        let node = field("a𝕏b", 1, 1..2);
        let p = Passage::of(&node).unwrap();
        assert_eq!(p.clamp(&(2..90)), 2..3);
        assert_eq!(p.clamp(&(70..90)), 3..3);
        assert_eq!(p.slice(&(1..90)), "𝕏b");
        assert_eq!(p.slice(&(70..90)), "");
        assert_eq!(p.step(70, Unit::Character, -1), (2, -1));
        assert_eq!(p.expand(&(70..90), Unit::Line), 0..3);
        // Never half of a character that takes two units.
        assert_eq!(p.slice_utf16(&(0..3), 2), "a");
        assert_eq!(p.slice_utf16(&(0..3), 3), "a𝕏");
        assert_eq!(p.slice_utf16(&(0..3), usize::MAX), "a𝕏b");
        assert_eq!(p.selection(), vec![1..2]);
        let node = field("ab", 1, 0..0);
        assert_eq!(Passage::of(&node).unwrap().selection(), vec![1..1]);
        assert!(Passage::of(&Node::new(Role::Document, "")).is_none());
    }

    #[test]
    fn words_are_found_from_either_end_and_inside_the_range() {
        let node = screen(2, "Ab ab Äb äb");
        let p = Passage::of(&node).unwrap();
        let all = 0..p.len;
        assert_eq!(p.find(&all, "ab", false, false), Some(3..5));
        assert_eq!(p.find(&all, "ab", false, true), Some(0..2));
        assert_eq!(p.find(&all, "ab", true, true), Some(3..5));
        assert_eq!(p.find(&all, "ÄB", true, true), Some(9..11));
        assert_eq!(p.find(&(1..4), "ab", false, true), None);
        assert_eq!(p.find(&all, "", false, true), None);
        assert_eq!(p.find(&all, "no", false, true), None);
    }

    #[test]
    fn each_row_has_its_place_and_each_place_its_character() {
        let node = screen(4, MIXED);
        let p = Passage::of(&node).unwrap();
        // Of the whole text: a full row, a row without its padding, an empty one, the last.
        assert_eq!(
            p.areas(&(0..p.len)),
            [
                ((10., 10.), (90., 26.)),
                ((10., 26.), (50., 42.)),
                ((10., 42.), (18., 58.)),
                ((10., 58.), (90., 74.)),
            ]
        );
        // One wide letter, and a letter with its mark.
        assert_eq!(p.areas(&(3..4)), [((34., 10.), (50., 26.))]);
        let marked = p.find(&(0..p.len), "e\u{301}", false, false).unwrap();
        assert_eq!(p.areas(&marked), [((26., 26.), (34., 42.))]);
        assert!(p.areas(&(3..3)).is_empty());
        for at in [0, 3, 6, marked.start] {
            let ((left, top), (right, bottom)) = p.areas(&(at..at + 1))[0];
            assert_eq!(p.at((left, top)), at);
            assert_eq!(p.at((right - 1., bottom - 1.)), at);
        }
        // Outside: the nearest.
        assert_eq!(p.at((-50., 0.)), 0);
        assert_eq!(p.at((5000., 5000.)), p.len - 1);
        // The second row, as a field in it would lie.
        assert_eq!(p.slice(&p.within(((10., 26.), (90., 42.)))), "txe\u{301} b");
        let node = field("abc", 0, 0..0);
        let p = Passage::of(&node).unwrap();
        assert!(p.areas(&(1..2)).is_empty());
        assert!(p.areas(&(1..1)).is_empty());
        assert_eq!(p.at((9., 9.)), 0);
    }
}
