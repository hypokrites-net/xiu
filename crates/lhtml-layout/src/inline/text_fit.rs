//! `text-fit` (css-text-5): once the lines are broken, the text of a line, or of all lines
//! together, is scaled so that it fills its line box (`grow`) or fits into it (`shrink`).
//!
//! The factor scales the used font size. What does not follow from the font size keeps its
//! width: edges, indents, atomic inlines, letter spacing, and word spacing given as a length.

use std::cell::Cell;

use lhtml_css::MAX_FONT_SIZE;
use lhtml_css::properties::{FitLines, TextFit};

use super::*;

/// What a run over the lines does about `text-fit`.
pub(super) enum Pass<'a> {
    /// Nothing: a trial, whose lines are only counted and compared.
    Off,
    /// Scale each line by its own factor.
    Each(TextFit),
    /// Scale every line by this factor, and find the largest that would have fitted them all.
    Measure(TextFit, f32, &'a Cell<Option<f32>>),
    /// Scale every line by this factor.
    All(f32),
}

/// How often a line whose width is not linear in the factor (tabs, readings) is measured again,
/// and lines whose new heights move them past floats.
const CORRECTIONS: usize = 4;

/// The factor that makes `text` as wide as `room`, within what `fit` and the largest font size
/// (`most`) allow. There is none for a line without text or without a definite width, nor where
/// nothing but a size of zero would fit.
fn factor(fit: TextFit, room: f32, text: f32, most: f32) -> Option<f32> {
    if !(room.is_finite() && text.is_finite() && text > FIT_EPSILON) {
        return None;
    }
    let ratio = (room / text).max(0.);
    let factor = if fit.grow {
        ratio.min(fit.limit.unwrap_or(f32::INFINITY)).max(1.)
    } else {
        ratio.max(fit.limit.unwrap_or(0.)).min(1.)
    };
    (factor > 0.).then_some(factor.min(most))
}

fn resize(glyph: &mut ShapedGlyph, factor: f32) {
    glyph.x *= factor;
    glyph.y *= factor;
    glyph.advance *= factor;
    glyph.size = (glyph.size * factor).min(MAX_FONT_SIZE);
}

/// The shaper has put `spacing` after every character of the hyphen's text.
fn resize_hyphen(hyphen: &Hyphen, spacing: f32, factor: f32) -> Hyphen {
    let mut run = hyphen.run.clone();
    let mut kept = 0.;
    for group in run.glyphs.chunk_by_mut(|a, b| a.cluster == b.cluster) {
        for g in &mut *group {
            g.x -= kept;
            resize(g, factor);
            g.x += kept;
        }
        if let Some(last) = group.last_mut() {
            last.advance += spacing - spacing * factor;
        }
        kept += spacing;
    }
    run.width = (run.width - kept) * factor + kept;
    Hyphen {
        text: hyphen.text.clone(),
        run,
    }
}

impl TextPiece {
    /// This at `factor` times the font size, with the letter and word spacing as wide as before.
    fn resized(
        &self,
        text: &str,
        (style, block): (&ComputedValues, &ComputedValues),
        (bidi, id): (&ParagraphLevels, BoxId),
        factor: f32,
    ) -> TextPiece {
        let slice = &text[self.start..self.end];
        let mut out = self.clone();
        if slice == "\t" {
            // The stops are multiples of the block's space, or lengths.
            let kept = |factor: f32| match style.tab_size {
                TabSize::Spaces(n) => {
                    n * (block.letter_spacing + block.word_spacing.resolve(Some(block.font_size * factor)))
                }
                TabSize::Length(px) => px,
            };
            if self.width > 0. {
                out.width = ((self.width - kept(1.)) * factor + kept(factor)).max(0.);
            }
            if self.trailing != 0. {
                out.trailing = out.width;
            }
            for g in &mut out.glyphs {
                resize(g, factor);
                g.advance = out.width;
            }
            return out;
        }
        let word = |factor: f32| style.word_spacing.resolve(Some(style.font_size * factor));
        let (word_before, word_after) = (word(1.), word(factor));
        let tracked = !bidi.tracking.before.is_empty();
        let base = bidi.starts[&id] + self.start;
        let hangs_from = if self.trailing != 0. {
            slice.trim_end_matches(hanging_space).len()
        } else {
            slice.len()
        };
        // The spacing so far, at the old size and the new one, and what of it hangs.
        let (mut old, mut new) = (0., 0.);
        let (mut old_trailing, mut new_trailing) = (0., 0.);
        let mut previous = None;
        for group in out.glyphs.chunk_by_mut(|a, b| a.cluster == b.cluster) {
            let byte = group[0].cluster as usize;
            let first = slice.get(byte..).and_then(|s| s.chars().next());
            let (old_start, new_start) = (old, new);
            if tracked && first.is_some_and(|c| !lhtml_text::unicode::zero_width_control(c)) {
                let gap = bidi.tracking.gap(base, slice, byte, previous, style.letter_spacing);
                if previous.replace(byte).is_some() {
                    old += gap;
                    new += gap;
                }
            }
            for g in &mut *group {
                g.x -= old;
                resize(g, factor);
                g.x += new;
            }
            if first.is_some_and(word_separator)
                && let Some(last) = group.last_mut()
            {
                last.advance += word_after - word_before * factor;
                old += word_before;
                new += word_after;
            }
            if byte >= hangs_from {
                old_trailing += old - old_start;
                new_trailing += new - new_start;
            }
        }
        out.width = (self.width - old) * factor + new;
        out.trailing = if self.trailing == self.width {
            out.width
        } else {
            (self.trailing - old_trailing) * factor + new_trailing
        };
        out
    }
}

impl LineSpec {
    /// The advance without the white space that hangs at the end.
    fn content_width(&self) -> f32 {
        self.width - self.trailing
    }
}

/// Whether one factor serves all lines, so that they are gone over twice.
pub(super) fn all_together(style: &ComputedValues) -> bool {
    style.text_fit.is_some_and(|fit| fit.lines == FitLines::Consistent)
}

/// The block container of a line, its width, and the paragraph levels of its text.
pub(super) type LineOf<'a> = (BoxId, f32, &'a ParagraphLevels);

impl Layout<'_> {
    /// The lines of a block, broken at the text's own size and then fitted.
    pub(super) fn fitted_lines(&mut self, id: BoxId, cb: ContainingBlock, squeeze: &[f32]) -> Vec<LineFragment> {
        let pass = match self.tree.get(id).style.text_fit {
            None => Pass::Off,
            Some(fit) if fit.lines != FitLines::Consistent => Pass::Each(fit),
            Some(fit) => {
                let mut factor = 1.;
                for round in 0..=CORRECTIONS {
                    let least = Cell::new(None);
                    let placed = self.floats.len();
                    let saved = self.budget.begin_measurement();
                    self.inline_lines(id, cb, squeeze, false, &Pass::Measure(fit, factor, &least));
                    self.budget.end_measurement(saved);
                    // Without floats the height of the lines has no part in where they break.
                    let floats = !self.floats.is_empty();
                    self.floats.truncate(placed);
                    let least = least.get().unwrap_or(1.);
                    if round > 0 && least >= factor {
                        break;
                    }
                    factor = least;
                    if !floats || factor == 1. {
                        break;
                    }
                }
                Pass::All(factor)
            }
        };
        self.inline_lines(id, cb, squeeze, true, &pass)
    }

    /// Lays out the atomic inlines of a block that goes over its lines twice. Laid out anew each
    /// time, nested ones would double the work at every level.
    pub(super) fn measure_atomics(&mut self, id: BoxId, cb: ContainingBlock) -> Vec<BoxId> {
        let mut measured = Vec::new();
        for item in inline_items(self.tree, id).0 {
            if let Item::Atomic { id, .. } = item
                && !self.budget.truncated
            {
                let fragment = self.atomic(id, cb);
                self.float_layouts.insert(id, fragment);
                measured.push(id);
            }
        }
        measured
    }

    /// Scales the text of a finished line as `pass` says, before it is placed.
    pub(super) fn fit_line(
        &mut self,
        pass: &Pass<'_>,
        of: LineOf<'_>,
        spec: &mut LineSpec,
        open: &[BoxId],
        atomics: &[Option<BoxFragment>],
    ) {
        let factor = match *pass {
            Pass::Off => return,
            Pass::All(factor) => factor,
            Pass::Each(fit) => {
                let last = spec.final_line || spec.forced.is_some();
                if last && fit.lines == FitLines::PerLine {
                    return;
                }
                let Some(factor) = self.line_factor(fit, of, spec, atomics) else {
                    return;
                };
                factor
            }
            Pass::Measure(fit, factor, least) => {
                if let Some(own) = self.line_factor(fit, of, spec, atomics) {
                    least.set(Some(least.get().map_or(own, |least| least.min(own))));
                }
                factor
            }
        };
        if factor == 1. {
            return;
        }
        let (line, segments) = self.resized_line(of, spec, atomics, factor);
        let tree = self.tree;
        let mut styles = HashMap::new();
        let pieces = spec.pieces.iter().filter_map(|piece| match *piece {
            Piece::Start(id) | Piece::Text { id, .. } => Some(id),
            _ => None,
        });
        for id in std::iter::once(of.0).chain(open.iter().copied()).chain(pieces) {
            styles
                .entry(id)
                .or_insert_with(|| self.resized_style(spec.style(tree, id), factor));
        }
        for ruby in spec.ruby.values_mut() {
            self.resize_ruby(ruby, factor);
        }
        spec.pieces = line.pieces;
        spec.gaps = line.gaps;
        (spec.indent, spec.hang) = (line.indent, line.hang);
        spec.width = line.width;
        spec.trailing = line.trailing;
        spec.fitted = true;
        spec.first_fonts = Some(Rc::new(FirstLineFonts {
            styles,
            segments: segments.into_iter().map(|(id, s)| (id, Rc::new(s))).collect(),
        }));
    }

    /// The factor for one line. The width is linear in it, but for tabs and readings wider than
    /// their base: the line at a size of zero is what does not scale, and the rest is the text.
    fn line_factor(
        &mut self,
        fit: TextFit,
        of: LineOf<'_>,
        spec: &LineSpec,
        atomics: &[Option<BoxFragment>],
    ) -> Option<f32> {
        let tree = self.tree;
        let (mut largest, mut tabs) = (0f32, false);
        for piece in &spec.pieces {
            if let Piece::Text { id, segment, .. } = *piece {
                largest = largest.max(self.font_info(spec.style(tree, id)).size);
                let whole = &spec.segments(self, id)[segment].whole;
                tabs |= &text_of(tree, id)[whole.start..whole.end] == "\t";
            }
        }
        let most = MAX_FONT_SIZE / largest;
        let rigid = self.resized_line(of, spec, atomics, 0.).0.content_width();
        let room = spec.band.width - rigid;
        let mut found = factor(fit, room, spec.content_width() - rigid, most)?;
        if !tabs && spec.ruby.is_empty() {
            return Some(found);
        }
        let mut best = None;
        for _ in 0..CORRECTIONS {
            let (line, segments) = self.resized_line(of, spec, atomics, found);
            let text = line.content_width() - rigid;
            if text <= room + FIT_EPSILON {
                best = Some(best.map_or(found, |best: f32| best.max(found)));
            }
            // Near this size the last tab ends at the same stop, and only what is after it
            // moves the end of the line. Without room for that, all of the line has to give.
            let tail = self.width_after_tab(tree, &line, &segments);
            let next = if tabs && tail > FIT_EPSILON && tail > text - room {
                factor(fit, (tail + room - text) * found, tail, most)
            } else {
                factor(fit, room * found, text, most)
            };
            let next = next.unwrap_or(found);
            if (text - room).abs() <= FIT_EPSILON || next == found {
                break;
            }
            found = next;
        }
        Some(best.unwrap_or(if fit.grow { 1. } else { found }))
    }

    /// How wide the text after the last tab of a line is.
    fn width_after_tab(&self, tree: &BoxTree, line: &LineSpec, segments: &HashMap<BoxId, Vec<Segment>>) -> f32 {
        let texts = line.pieces.iter().rev().filter_map(|piece| match *piece {
            Piece::Text { id, segment, gap, .. } => Some((id, &segments[&id][segment].whole, gap)),
            _ => None,
        });
        let after = texts.take_while(|(id, whole, _)| &text_of(tree, *id)[whole.start..whole.end] != "\t");
        after
            .map(|(_, whole, gap)| gap + whole.before + whole.width)
            .sum::<f32>()
            - line.trailing
    }

    /// The pieces of a line at `factor` times their size with the widths these add up to, and the
    /// segments the pieces refer to. The walk is that of the line breaking.
    fn resized_line(
        &mut self,
        (root, cb_width, bidi): LineOf<'_>,
        spec: &LineSpec,
        atomics: &[Option<BoxFragment>],
        factor: f32,
    ) -> (LineSpec, HashMap<BoxId, Vec<Segment>>) {
        let tree = self.tree;
        let block = spec.style(tree, root);
        let hang = spec.hang * factor;
        let indent = spec.indent + spec.hang - hang;
        let mut line = LineSpec {
            indent,
            hang,
            width: indent,
            ..LineSpec::default()
        };
        let mut segments: HashMap<BoxId, Vec<Segment>> = HashMap::new();
        let mut ruby_base = 0.;
        for (index, piece) in spec.pieces.iter().enumerate() {
            match *piece {
                Piece::Start(b) => {
                    line.pieces.push(*piece);
                    line.width += inline_edges(tree.get(b), cb_width).0;
                }
                Piece::End(b) => {
                    line.pieces.push(*piece);
                    let edge = inline_edges(tree.get(b), cb_width).1;
                    line.width += edge;
                    if edge != 0. {
                        line.trailing = 0.;
                    }
                }
                Piece::Placeholder(_) => line.pieces.push(*piece),
                Piece::Atomic(i, b) => {
                    line.add_gap(bidi.atomic_gap(b));
                    line.pieces.push(*piece);
                    line.width += atomics[i].as_ref().map_or(0., |f| f.margin_box().width);
                    line.trailing = 0.;
                    line.has_content = true;
                }
                Piece::Text { id, segment, part, gap } => {
                    let text = text_of(tree, id);
                    let style = spec.style(tree, id);
                    let ch = self.font_info(style).ch * factor;
                    let cached = &spec.segments(self, id)[segment];
                    let whole = part.map_or(&cached.whole, |part| &cached.parts[part]).resized(
                        text,
                        (style, block),
                        (bidi, id),
                        factor,
                    );
                    let hyphen = cached
                        .hyphen
                        .as_ref()
                        .filter(|_| spec.hyphen == Some(index))
                        .map(|hyphen| Rc::new(resize_hyphen(hyphen, style.letter_spacing, factor)));
                    let gap = gap * factor;
                    line.width += gap;
                    let before = if line.has_content { whole.before } else { 0. };
                    let placed = whole.at(text, line.width + before, ch);
                    let own = segments.entry(id).or_default();
                    let resized = Piece::Text {
                        id,
                        segment: own.len(),
                        part: None,
                        gap,
                    };
                    line.add_text(resized, &placed);
                    if let Some(ruby) = spec.ruby.get(&id) {
                        // The line is at least as wide as the reading over its base.
                        ruby_base = if own.is_empty() { 0. } else { ruby_base + whole.before } + placed.width;
                        if whole.end == text.len() {
                            line.width += (ruby.width * factor - ruby_base).max(0.);
                        }
                    }
                    if let Some(hyphen) = &hyphen {
                        line.width += hyphen.run.width;
                        line.trailing = 0.;
                    }
                    drop(placed);
                    own.push(Segment {
                        whole,
                        parts: Vec::new(),
                        hyphen,
                        hyphen_fit: 0.,
                    });
                }
            }
        }
        (line, segments)
    }

    /// A copy of `style` at `factor` times its font size. Font metrics are kept by a style's
    /// address, so the layout holds on to the copies.
    fn resized_style(&mut self, style: &Arc<ComputedValues>, factor: f32) -> Arc<ComputedValues> {
        self.fitted_styles
            .entry((Arc::as_ptr(style) as usize, factor.to_bits()))
            .or_insert_with(|| {
                let mut style = style.clone();
                let own = Arc::make_mut(&mut style);
                own.font_size = (own.font_size * factor).min(MAX_FONT_SIZE);
                style
            })
            .clone()
    }

    fn resize_ruby(&mut self, ruby: &mut Ruby, factor: f32) {
        for reading in &mut ruby.levels {
            reading.style = self.resized_style(&reading.style, factor);
            reading.rect.width *= factor;
            reading.rect.height *= factor;
            reading.baseline *= factor;
            reading.font_size = (reading.font_size * factor).min(MAX_FONT_SIZE);
            reading.glyphs.iter_mut().for_each(|g| resize(g, factor));
        }
        ruby.width *= factor;
        ruby.extent = ruby.extent.map(|extent| extent * factor);
    }
}
