//! Inline layout: a block container's inline content broken into line boxes (CSS 2.1 9.4.2
//! and 10.8) at UAX #14's opportunities, each line's height from the strut and the inline
//! boxes on it, aligned by `text-align`; and inline content's intrinsic widths.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use lhtml_css::ComputedValues;
use lhtml_css::properties::{
    ComputedLineHeight, Direction as CssDirection, Display, EmphasisPosition, EmphasisStyle, Hyphens, LineBreak,
    NumericSpacing, OverflowWrap, TabSize, TextAlign, TextAutospace, TextOrientation, UnicodeBidi, VerticalAlign,
    WhiteSpace, WordBreak, WritingMode,
};
use unicode_segmentation::UnicodeSegmentation;

use lhtml_text::unicode::{
    SOFT_HYPHEN, bidi_runs, break_all_opportunities, breakable_space, grapheme_boundaries, keep_all_opportunities,
    keep_hangul_opportunities, manual_opportunities, normal_opportunities, preserved_space_ends, reorder_line,
    script_runs, soft_hyphen_cluster_map,
};
use lhtml_text::{
    BreakOpportunity, Direction, FontFeature, FontQuery, Script, ShapeRequest, ShapedGlyph, ShapedRun, TextSystem,
    pad_tabular_digits,
};

use crate::Point;
use crate::box_tree::{BoxId, BoxKind, BoxTree, LayoutBox, collapses_spaces, removes_break, wraps};
use crate::flow::{Budget, ContainingBlock, Layout, border, margins_auto_zero, padding};
use crate::fragment::{BoxFragment, Fragment, FragmentKind, LineFragment, TextFragment};
use crate::{Rect, font_query};

mod shaping;
pub(crate) use shaping::Joined;
use shaping::context_of;
mod text_fit;

// CSS Text Decoration excludes punctuation except these symbol-like characters.
fn takes_emphasis(c: char) -> bool {
    use icu_properties::{CodePointMapData, props::GeneralCategory as G};
    if "#%&@§¶؉؊٪‰‱⁊⁋⁓〽﹟﹠﹪﹫＃％＆＠".contains(c) {
        return true;
    }
    !c.is_whitespace()
        && !matches!(
            CodePointMapData::<G>::new().get(c),
            G::Control
                | G::Format
                | G::Unassigned
                | G::OpenPunctuation
                | G::ClosePunctuation
                | G::InitialPunctuation
                | G::FinalPunctuation
                | G::ConnectorPunctuation
                | G::DashPunctuation
                | G::OtherPunctuation
        )
}

fn emphasis_below(style: &ComputedValues) -> bool {
    let vertical = style.writing_mode != WritingMode::HorizontalTb;
    match style.text_emphasis_position {
        EmphasisPosition::Explicit { under, left } => {
            if vertical {
                left
            } else {
                under
            }
        }
        EmphasisPosition::Auto => {
            !vertical
                && style
                    .language
                    .as_deref()
                    .and_then(|tag| tag.split('-').next())
                    .is_some_and(|lang| lang.eq_ignore_ascii_case("zh"))
        }
    }
}

/// A sliced line decoration shares a percentage basis across all of its
/// text fragments. Cloned decorations start afresh on each line.
fn resolve_decoration_insets(lines: &mut [LineFragment]) {
    let mut runs = std::collections::HashMap::new();
    for resolve in [false, true] {
        for (line_index, line) in lines.iter_mut().enumerate() {
            let mut leaves = Vec::new();
            inline_leaves(&mut line.children, 0., &mut leaves);
            let mut texts: Vec<_> = leaves
                .into_iter()
                .filter_map(|(child, origin)| {
                    let Fragment::Text(t) = child else { return None };
                    Some((origin + t.rect.x, t))
                })
                .collect();
            texts.sort_by(|a, b| a.0.total_cmp(&b.0));
            // Accumulate from the decorating element's inline start. Nested
            // decorations may have opposite directions on the same line.
            for rtl in [false, true] {
                if rtl {
                    texts.reverse();
                }
                for (_, t) in &mut texts {
                    if !t.style.text_decorations.iter().any(|d| d.inset.is_some()) {
                        continue;
                    }
                    let width = t.rect.width - t.style.decoration_trim;
                    for d in Arc::make_mut(&mut Arc::make_mut(&mut t.style).text_decorations) {
                        if d.rtl != rtl {
                            continue;
                        }
                        let Some(inset) = &d.inset else { continue };
                        // Computed once per decorating style, shared by its descendants.
                        let key = (Arc::as_ptr(inset), d.clone_per_line.then_some(line_index));
                        let (total, offset) = runs.entry(key).or_insert((0f32, 0f32));
                        if !resolve {
                            *total += width;
                            continue;
                        }
                        let [start, end] = inset.map(|v| v.resolve(Some(*total + d.inset_padding)));
                        let remaining = *total - *offset - width;
                        d.trim = [
                            if *offset == 0. {
                                start
                            } else {
                                (start - *offset).max(0.)
                            },
                            if remaining <= FIT_EPSILON {
                                end
                            } else {
                                (end - remaining).max(0.)
                            },
                        ];
                        if d.rtl {
                            d.trim.swap(0, 1);
                        }
                        *offset += width;
                    }
                }
            }
        }
        if runs.is_empty() {
            break;
        }
    }
}

/// Slack for rounding when deciding whether content fits.
const FIT_EPSILON: f32 = 1e-3;

/// A piece of a text box from one line breaking opportunity to the next, shaped.
#[derive(Clone, Debug)]
pub(crate) struct Segment {
    whole: TextPiece,
    /// Optional subdivisions used only when a whole shaped word would overflow.
    parts: Vec<TextPiece>,
    /// Replacement for a soft hyphen at the end of this segment on a soft wrap.
    hyphen: Option<Rc<Hyphen>>,
    /// Extra width needed to reach a fitting break when the segment ends in a soft hyphen.
    hyphen_fit: f32,
}

#[derive(Debug)]
struct Hyphen {
    text: Arc<str>,
    run: ShapedRun,
}

/// What follows a piece of text up to the first break after it.
#[derive(Clone, Copy, Default)]
struct Continuation {
    /// Its width where the first tab in it takes a whole stop interval.
    width: f32,
    hyphen_fit: f32,
    /// Width across a discretionary hyphen when fitting an intact word.
    unhyphenated: f32,
    /// That tab, and the width before it.
    tab: Option<(f32, Tab)>,
}

impl Continuation {
    /// Its width where it starts at `x` on the line: the first tab ends at the next stop, and
    /// what comes after a stop is as wide at every stop (css-text-3 §4.2).
    fn at(&self, x: f32) -> f32 {
        self.width + self.tab.map_or(0., |(lead, tab)| tab.advance(x + lead) - tab.interval)
    }

    /// This with `width` of text or edges before it.
    fn after(mut self, width: f32) -> Continuation {
        self.width += width;
        if let Some((lead, _)) = &mut self.tab {
            *lead += width;
        }
        self
    }

    /// This after `piece` of `text` in full, in a font whose zero is `ch` wide.
    fn after_piece(self, piece: &TextPiece, text: &str, ch: f32) -> Continuation {
        let next = match piece.tab(text, ch) {
            Some(tab) => Continuation {
                width: tab.interval + self.at(0.),
                tab: Some((0., tab)),
                ..self
            },
            None => self.after(piece.width),
        };
        next.after(piece.before)
    }
}

/// The stops of a preserved tab (css-text-3 §4.2).
#[derive(Clone, Copy)]
struct Tab {
    interval: f32,
    /// A stop nearer than this, half the zero's advance, is passed over for the next.
    least: f32,
}

impl Tab {
    fn advance(self, x: f32) -> f32 {
        let advance = self.interval - x.rem_euclid(self.interval);
        if advance < self.least - FIT_EPSILON {
            advance + self.interval
        } else {
            advance
        }
    }
}

#[derive(Clone, Debug)]
struct TextPiece {
    /// Byte offsets in the box's text.
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) width: f32,
    /// Letter spacing before this piece if it continues a line.
    before: f32,
    /// The advance of its trailing spaces when they hang at a line's end.
    pub(crate) trailing: f32,
    /// Their `x` from the segment's start, clusters from its start.
    pub(crate) glyphs: Vec<ShapedGlyph>,
    /// An ordinary word-break opportunity precedes this piece. Other subdivisions
    /// are emergency opportunities from overflow-wrap.
    regular: bool,
}

fn hangs_at_line_end(style: &ComputedValues) -> bool {
    style.white_space != WhiteSpace::BreakSpaces && (wraps(style) || collapses_spaces(style.white_space))
}

impl TextPiece {
    // Move the shaper's end-of-cell advances into the gaps between
    // clusters. Keep any spacing *inside* an expanded small capital.
    // A break drops only the gap before the first cluster on the new line.
    fn track(&mut self, text: &str, style: &ComputedValues, bidi: &ParagraphLevels, id: BoxId) {
        let slice = &text[self.start..self.end];
        let base = bidi.starts[&id] + self.start;
        let spacing = style.letter_spacing;
        let kept = if hangs_at_line_end(style) {
            slice.trim_end_matches(hanging_space).len()
        } else {
            slice.len()
        };
        let mut shift = 0.;
        let mut trailing = 0.;
        let mut previous = None;
        if !self.glyphs.is_sorted_by_key(|g| g.cluster) {
            self.glyphs.sort_by_key(|g| g.cluster);
        }
        if self.glyphs.is_empty()
            && let Some((i, _)) = slice
                .char_indices()
                .find(|(_, c)| *c != SOFT_HYPHEN && !lhtml_text::unicode::zero_width_control(*c))
        {
            self.before = bidi.tracking.gap(base, slice, i, None, spacing);
        }
        let mut groups = self.glyphs.chunk_by_mut(|a, b| a.cluster == b.cluster).peekable();
        while let Some(group) = groups.next() {
            let byte = group[0].cluster as usize;
            let Some(ch) = slice.get(byte..).and_then(|s| s.chars().next()) else {
                continue;
            };
            if ch != '\t' && lhtml_text::unicode::zero_width_control(ch) {
                continue;
            }
            let gap = bidi.tracking.gap(base, slice, byte, previous, spacing);
            if previous.replace(byte).is_none() {
                self.before = gap;
            } else {
                shift += gap;
                if byte >= kept {
                    trailing += gap;
                }
            }
            for glyph in &mut *group {
                glyph.x += shift;
            }
            let end = groups.peek().map_or(slice.len(), |next| next[0].cluster as usize);
            if spacing != 0.
                && ch != '\t'
                && !lhtml_text::unicode::suppress_tracking(slice, byte..end)
                && let Some(g) = group.iter_mut().rfind(|g| g.advance != 0. || spacing < 0.)
            {
                g.advance -= spacing;
                shift -= spacing;
            }
            if byte >= kept {
                trailing += group.iter().map(|g| g.advance).sum::<f32>();
            }
        }
        self.width += shift;
        self.trailing = trailing;
    }

    fn fit(&self) -> f32 {
        if self.trailing != 0. && self.width == self.trailing {
            0.
        } else {
            self.before + self.width - self.trailing
        }
    }

    /// A cached tab holds the stop interval.
    fn tab(&self, text: &str, ch: f32) -> Option<Tab> {
        (&text[self.start..self.end] == "\t" && self.width > 0.).then_some(Tab {
            interval: self.width,
            least: ch / 2.,
        })
    }

    // Resolve a tab's advance only once the preceding inlines and the actual
    // line start are known.
    fn at<'a>(&'a self, text: &str, x: f32, ch: f32) -> std::borrow::Cow<'a, Self> {
        let Some(stops) = self.tab(text, ch) else {
            return std::borrow::Cow::Borrowed(self);
        };
        let mut tab = self.clone();
        let advance = stops.advance(x);
        tab.width = advance;
        if tab.trailing != 0. {
            tab.trailing = advance;
        }
        if let Some(glyph) = tab.glyphs.first_mut() {
            glyph.advance = advance;
        }
        std::borrow::Cow::Owned(tab)
    }

    fn hanging_width(&self, previous: f32) -> f32 {
        if self.trailing != 0. && self.trailing == self.width {
            previous + self.trailing
        } else {
            self.trailing
        }
    }

    // Only a collapsed ASCII space is removed. Other space separators
    // can hang outside the line and still paint their full advance.
    fn collapsed_width(&self, text: &str) -> f32 {
        let slice = &text[self.start..self.end];
        if !slice.ends_with(' ') {
            return 0.;
        }
        // The separator and its leading gap both disappear. Other
        // hanging separators still belong to the decorated fragment.
        if slice.trim_end_matches(hanging_space).len() + 1 == slice.len() {
            return self.trailing + if slice.len() == 1 { self.before } else { 0. };
        }
        self.glyphs
            .iter()
            .filter(|g| g.cluster as usize == self.end - self.start - 1)
            .map(|g| g.advance)
            .sum()
    }
}

/// An element's first available font's vertical metrics at its size, in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FontInfo {
    size: f32,
    /// The advance of `0`.
    ch: f32,
    x_height: f32,
    pub(crate) ascent: f32,
    pub(crate) descent: f32,
    pub(crate) line_gap: f32,
    underline_offset: f32,
    underline_thickness: f32,
    strikeout_offset: f32,
    strikeout_thickness: f32,
}

/// Inline content, flattened in tree order.
#[derive(Clone, Copy, Debug)]
enum Item {
    Start(BoxId),
    End(BoxId),
    Text(BoxId, Boundary),
    /// The containing inline context controls the break before this box.
    Atomic {
        id: BoxId,
        wrap_before: bool,
    },
    /// CSS 2.2 §9.6. Keep the static position in source order without
    /// introducing an advance, an alignment contribution or a break.
    Placeholder(BoxId),
    /// CSS 2.2 §9.5. A float beside the text of its line, without an advance or a break.
    Float(BoxId),
    Break(BoxId),
}

// A preserved line separator forces layout to start a new line while
// remaining inside the same bidi paragraph (UAX #9 P1).
fn ends_paragraph(tree: &BoxTree, id: BoxId) -> bool {
    matches!(tree.get(id).kind, BoxKind::LineBreak)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boundary {
    None,
    Emergency(OverflowWrap),
    Ordinary,
    Hyphen,
}

impl Boundary {
    fn ordinary(self) -> bool {
        matches!(self, Self::Ordinary | Self::Hyphen)
    }
}

#[derive(Clone, Copy, Debug)]
enum Piece {
    Start(BoxId),
    End(BoxId),
    Text {
        id: BoxId,
        segment: usize,
        part: Option<usize>,
        gap: f32,
    },
    /// An index in the laid-out atomic inlines.
    Atomic(usize, BoxId),
    Placeholder(BoxId),
}

/// Horizontal spacing between Han/kana and non-ideographic letters or digits.
/// Adjacent runs can be in different inline boxes. Keep the preceding
/// character class across transparent inline edges, but never across an
/// atomic box or a line break. The fallback ideographic advance is 1em.
#[derive(Default)]
struct Autospace {
    previous: Option<(SpacingClass, f32, TextAutospace)>,
}

/// What `text-autospace` puts space between (css-text-4 §8.4.1).
#[derive(Clone, Copy, PartialEq)]
enum SpacingClass {
    Ideograph,
    Letter,
    Numeral,
}

impl SpacingClass {
    fn spaced(self, value: TextAutospace) -> bool {
        match self {
            Self::Ideograph => value != TextAutospace::default(),
            Self::Letter => value.alpha,
            Self::Numeral => value.numeric,
        }
    }
}

fn autospace_variation_selector(c: char) -> bool {
    matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

impl Autospace {
    fn before(&mut self, text: &str, style: &ComputedValues) -> f32 {
        use icu_properties::{
            CodePointMapData, CodePointSetData,
            props::{Diacritic, EastAsianWidth, GeneralCategory as Gc, GeneralCategoryGroup as Group, Script},
        };
        let previous = self.previous.take();
        // Vertical upright modes do not insert autospace; sideways-* does (css-text-4).
        let value = style.text_autospace;
        if value == TextAutospace::default()
            || matches!(style.writing_mode, WritingMode::VerticalRl | WritingMode::VerticalLr)
        {
            return 0.;
        }
        let class = |c: char| {
            if matches!(
                CodePointMapData::<Script>::new().get(c),
                Script::Han | Script::Hiragana | Script::Katakana
            ) {
                Some(SpacingClass::Ideograph)
            } else {
                // Letters, marks and decimal digits that are not wide (css-text-4 §8.4.1).
                let category = CodePointMapData::<Gc>::new().get(c);
                let class = if category == Gc::DecimalNumber {
                    SpacingClass::Numeral
                } else if Group::Letter.union(Group::Mark).contains(category) {
                    SpacingClass::Letter
                } else {
                    return None;
                };
                let wide = matches!(
                    CodePointMapData::<EastAsianWidth>::new().get(c),
                    EastAsianWidth::Wide | EastAsianWidth::Fullwidth
                );
                (!wide).then_some(class)
            }
        };
        // Accents and variation selectors belong to their base character.
        let accents = CodePointSetData::new::<Diacritic>();
        let skip = |c: char| accents.contains(c) || autospace_variation_selector(c);
        let Some(last) = text.chars().rev().find(|&c| !skip(c)) else {
            // Nothing but accents: what they belong to is before them, in another box.
            self.previous = previous;
            return 0.;
        };
        self.previous = class(last).map(|class| (class, style.font_size, value));
        let first = text.chars().find(|&c| !skip(c)).and_then(class);
        let Some(((before, size, other), after)) = previous.zip(first) else {
            return 0.;
        };
        if ![before, after].iter().all(|c| c.spaced(value) && c.spaced(other)) {
            return 0.;
        }
        match (before, after) {
            (SpacingClass::Ideograph, SpacingClass::Letter | SpacingClass::Numeral) => size / 8.,
            (SpacingClass::Letter | SpacingClass::Numeral, SpacingClass::Ideograph) => style.font_size / 8.,
            _ => 0.,
        }
    }
}

/// One or more levels of readings share the base's inline advance.
#[derive(Debug, Default)]
struct Ruby {
    levels: Vec<TextFragment>,
    width: f32,
    extent: [f32; 2],
}

#[derive(Debug, Default)]
pub(crate) struct FirstLineFonts {
    styles: HashMap<BoxId, Arc<ComputedValues>>,
    segments: HashMap<BoxId, Rc<Vec<Segment>>>,
}

/// One line's pieces, before they are placed.
#[derive(Debug, Default)]
struct LineSpec {
    pieces: Vec<Piece>,
    /// Insert between the closing and opening edges of adjacent spans.
    gaps: Vec<(usize, f32)>,
    ruby: HashMap<BoxId, Ruby>,
    /// The available band in the block, initially as tall as the strut.
    band: Rect,
    indent: f32,
    /// How much of a first punctuation mark hangs before the line; `indent` is less by it.
    hang: f32,
    /// The advance so far, including hanging trailing spaces.
    width: f32,
    trailing: f32,
    /// It ends at a forced break.
    forced: Option<BoxId>,
    final_line: bool,
    glyphs: usize,
    /// The text piece whose soft hyphen is visible on this line.
    hyphen: Option<usize>,
    /// It holds text or an atomic inline.
    has_content: bool,
    /// Width withheld from wrapping (not from alignment) to balance lines.
    squeeze: f32,
    first_fonts: Option<Rc<FirstLineFonts>>,
    /// `text-fit` has scaled it: `first_fonts` holds the scaled styles and segments.
    fitted: bool,
    /// The `vertical-align` of `::first-line` on the first formatted line.
    first_align: Option<VerticalAlign>,
    /// Floats since the last place where the line could break, each with the offset that its
    /// relatively positioned inline boxes give it.
    pending: Vec<(BoxId, Point)>,
    /// Floats that stand beside this line, and those that go below it.
    beside: Vec<BoxFragment>,
    below: Vec<(BoxFragment, Point)>,
}

// The widest run of glyphs between spaces in one text fragment.
fn widest_word(lines: &[LineFragment]) -> f32 {
    fn walk(items: &[Fragment], widest: &mut f32) {
        for item in items {
            match item {
                Fragment::Text(t) => {
                    let mut start = None;
                    for g in &t.glyphs {
                        let space = t
                            .text
                            .get(g.cluster as usize..)
                            .and_then(|s| s.chars().next())
                            .is_some_and(char::is_whitespace);
                        match (space, start) {
                            (true, Some(x)) => {
                                *widest = widest.max(g.x - x);
                                start = None;
                            }
                            (false, None) => start = Some(g.x),
                            _ => {}
                        }
                    }
                    if let Some(x) = start {
                        *widest = widest.max(t.rect.width - x);
                    }
                }
                Fragment::Box(b) if b.kind == FragmentKind::Inline => walk(&b.children, widest),
                Fragment::Box(b) => *widest = widest.max(b.border_box().width),
                Fragment::Line(l) => walk(&l.children, widest),
            }
        }
    }
    let mut widest = 0f32;
    for line in lines {
        walk(&line.children, &mut widest);
    }
    widest
}

// Glyphs and atomic boxes on the first `kept` in-flow lines. White space does not count:
// what of it hangs at a line's end depends on where the lines break.
fn kept_content(lines: &[LineFragment], kept: usize) -> usize {
    fn count(items: &[Fragment]) -> usize {
        items
            .iter()
            .map(|item| match item {
                Fragment::Text(t) => t
                    .glyphs
                    .iter()
                    .filter(|g| {
                        t.text
                            .get(g.cluster as usize..)
                            .is_none_or(|s| !s.starts_with(char::is_whitespace))
                    })
                    .count(),
                Fragment::Box(b) if b.kind == FragmentKind::Inline => count(&b.children),
                Fragment::Box(_) => 1,
                Fragment::Line(l) => count(&l.children),
            })
            .sum()
    }
    lines
        .iter()
        .filter(|l| !is_placeholder_line(l))
        .take(kept)
        .map(|l| count(&l.children))
        .sum()
}

/// Balancing longer paragraphs costs a layout per step for little visible gain.
const MAX_BALANCED_LINES: usize = 10;

impl LineSpec {
    fn style<'a>(&'a self, tree: &'a BoxTree, id: BoxId) -> &'a Arc<ComputedValues> {
        self.first_fonts
            .as_ref()
            .and_then(|fonts| fonts.styles.get(&id))
            .unwrap_or(&tree.get(id).style)
    }

    fn segments<'a>(&'a self, layout: &'a Layout<'_>, id: BoxId) -> &'a Rc<Vec<Segment>> {
        self.first_fonts
            .as_ref()
            .and_then(|fonts| fonts.segments.get(&id))
            .unwrap_or_else(|| &layout.segments[&id].0)
    }

    fn new(y: f32, width: f32, strut: f32) -> Self {
        Self {
            band: Rect::new(0., y, width, strut),
            ..Self::default()
        }
    }

    /// CSS 2.2 §9.5. If even the first unbreakable unit does not fit,
    /// move the line down until it fits or has cleared the floats.
    fn start(&mut self, cx: &Layout<'_>, min_width: f32, height: f32) {
        if !self.has_content && !cx.floats.is_empty() {
            let (x, y, width) = cx.floats.band(
                self.band.y,
                self.band.height.max(height),
                self.band.width,
                self.width + min_width,
            );
            self.band = Rect::new(x, y, width, self.band.height);
        }
    }

    /// CSS 2.2 §9.5. A float does not break the line: what stands on it is the unbreakable run
    /// around the float, so this waits for the next place where the line could break. If the
    /// float then fits beside the content, the line is shortened and its content moves over.
    /// Otherwise it goes below the line, as do all later ones (§9.5.1 rule 5).
    fn settle_floats(&mut self, cx: &mut Layout<'_>, cb: ContainingBlock) {
        for (id, offset) in std::mem::take(&mut self.pending) {
            if !cx.budget.take(1, 0) {
                return;
            }
            let mut fragment = cx.line_float(id, cb);
            // CSS 2 §9.4.2, §9.5: an inline edge can occupy space beside
            // a float even before there is any text on the line.
            let content = (self.has_content || self.width != self.indent).then_some(self.width - self.trailing);
            let line = Rect::new(0., self.band.y, cb.width, self.band.height);
            if self.below.is_empty()
                && let Some((x, y, width)) = cx.floats.place_beside(&mut fragment, line, content)
            {
                if content.is_some() {
                    self.band = Rect::new(x, y, width, self.band.height);
                }
                fragment.content = fragment.content.translate(offset.x, offset.y);
                self.beside.push(fragment);
            } else {
                self.below.push((fragment, offset));
            }
        }
    }

    fn fits(&self, width: f32) -> bool {
        self.width + width <= self.band.width - self.squeeze + FIT_EPSILON
    }

    /// A soft break before the first word or atomic inline belongs before
    /// its opening edges too. Carry placeholders inside those spans along
    /// so their static positions stay relative to the right fragments.
    fn take_openings(&mut self, tree: &BoxTree, cb_width: f32) -> (Vec<Piece>, f32) {
        let mut start = self.pieces.len();
        let mut width = 0.;
        for (index, piece) in self.pieces.iter().enumerate().rev() {
            match *piece {
                Piece::Start(id) => {
                    start = index;
                    width += inline_edges(tree.get(id), cb_width).0;
                }
                // An anchor after a breakable space and immediately
                // before an opening edge belongs with the following word.
                Piece::Placeholder(_) if start < self.pieces.len() && self.trailing != 0. => start = index,
                Piece::Placeholder(_) => {}
                _ => break,
            }
        }
        self.width -= width;
        (self.pieces.split_off(start), width)
    }

    fn add_gap(&mut self, gap: f32) {
        if gap == 0. || !self.has_content {
            return;
        }
        let mut index = self.pieces.len();
        while index > 0 && matches!(self.pieces[index - 1], Piece::Start(_) | Piece::Placeholder(_)) {
            index -= 1;
        }
        self.gaps.push((index, gap));
        self.width += gap;
        self.trailing += gap;
    }

    fn add_text(&mut self, piece: Piece, text: &TextPiece) {
        self.add_gap(text.before);
        self.pieces.push(piece);
        self.glyphs += text.glyphs.len();
        self.has_content = true;
        self.width += text.width;
        self.trailing = text.hanging_width(self.trailing);
    }

    fn end_with_hyphen(&mut self, cx: &Layout<'_>) {
        for (i, piece) in self.pieces.iter().enumerate().rev() {
            match *piece {
                Piece::Text { id, segment, .. } => {
                    if let Some(hyphen) = self.segments(cx, id)[segment].hyphen.clone() {
                        self.hyphen = Some(i);
                        self.width += hyphen.run.width;
                        self.glyphs += hyphen.run.glyphs.len();
                        self.trailing = 0.;
                    }
                    break;
                }
                Piece::Atomic(..) => break,
                _ => {}
            }
        }
    }

    // Reserve a complete line before alignment or opening any continuations.
    // Count adjacent segments of the same text box once, as build_line does.
    fn reserve(&self, budget: &mut Budget, tree: &BoxTree, open: &[BoxId]) -> bool {
        let mut count = 1;
        let mut last_text = None;
        let mut source = None;
        let mut depth = 0;
        for piece in open
            .iter()
            .copied()
            .map(Piece::Start)
            .chain(self.pieces.iter().copied())
        {
            let id = match piece {
                Piece::Text { id, .. } => {
                    if last_text == Some(id) {
                        continue;
                    }
                    source.get_or_insert((id, depth));
                    id
                }
                Piece::Start(id) => {
                    depth += 1;
                    id
                }
                Piece::End(_) => {
                    depth -= 1;
                    last_text = None;
                    continue;
                }
                Piece::Placeholder(id) => id,
                // Atomic boxes and their children already paid during layout.
                Piece::Atomic(..) => {
                    last_text = None;
                    continue;
                }
            };
            last_text = matches!(piece, Piece::Text { .. }).then_some(id);
            if !budget.take_node(tree.get(id).node, 1) {
                return false;
            }
            count += 1;
        }
        // Charge the line and its enclosing spans to the first text node
        // (or the newline on a blank line). Siblings pay for themselves.
        if let Some((id, ancestors)) = source.or_else(|| self.forced.map(|id| (id, depth)))
            && !budget.take_node(tree.get(id).node, 1 + ancestors)
        {
            return false;
        }
        budget.take(count, self.glyphs)
    }
}

/// What text that does not wrap adds after its first segment, up to the first break after it. The
/// white space at its end hangs if nothing follows.
fn unwrapped_rest(text: &str, segments: &[Segment], next: Continuation, ch: f32) -> Continuation {
    let hangs = segments
        .last()
        .filter(|_| next.width == 0.)
        .map_or(0., |s| s.whole.trailing);
    let next = Continuation {
        width: next.width + next.hyphen_fit - hangs,
        hyphen_fit: 0.,
        ..next
    };
    segments[1..]
        .iter()
        .rfold(next, |next, s| next.after_piece(&s.whole, text, ch))
}

// CSS Text 4, word-break and overflow-wrap: auto-phrase suppresses
// hyphenation until a word would overflow even on a fresh line. At
// ordinary opportunities fit the entire word first. At discretionary
// ones the normal hyphen fit applies. Only a word's first segment
// looks ahead, so consecutive soft hyphens take linear work.
fn unhyphenated_tail(segments: &[Segment], next: Continuation) -> f32 {
    let mut width = 0.;
    for pair in segments.windows(2) {
        if pair[0].hyphen.is_none() {
            return width;
        }
        width += pair[1].whole.fit();
    }
    width + next.width + next.unhyphenated
}

/// Each group begins at a regular opportunity and may contain emergency breaks.
fn regular_groups(mut parts: &[TextPiece]) -> impl Iterator<Item = &[TextPiece]> {
    std::iter::from_fn(move || {
        let (_, tail) = parts.split_first()?;
        let end = tail.iter().position(|part| part.regular).map_or(parts.len(), |i| i + 1);
        let (group, rest) = parts.split_at(end);
        parts = rest;
        Some(group)
    })
}

fn collect(tree: &BoxTree, id: BoxId, out: &mut Vec<Item>, ruby: &mut HashMap<BoxId, Vec<BoxId>>) {
    let mut previous = out.len();
    for &child in &tree.get(id).children {
        let start = out.len();
        let b = tree.get(child);
        match &b.kind {
            // Text and line breaks may carry the positioned parent's style.
            BoxKind::Text(t) if t.is_empty() => {}
            BoxKind::Text(t)
                if t == "\u{2028}"
                    && !matches!(b.style.white_space, WhiteSpace::Collapse | WhiteSpace::PreserveSpaces) =>
            {
                out.push(Item::Break(child))
            }
            BoxKind::Text(_) => out.push(Item::Text(child, Boundary::None)),
            BoxKind::LineBreak => out.push(Item::Break(child)),
            _ if b.style.position.is_absolute() => out.push(Item::Placeholder(child)),
            _ if b.is_float() => out.push(Item::Float(child)),
            BoxKind::Inline | BoxKind::InlinePart { .. } => {
                out.push(Item::Start(child));
                collect(tree, child, out, ruby);
                out.push(Item::End(child));
            }
            // A plain ruby base and its reading form one unbreakable unit.
            // Keep complex annotation subtrees in their own formatting context.
            BoxKind::InlineBlock | BoxKind::Replaced(_) => {
                // A base may be wrapped in rb or other inline boxes, or
                // itself be a ruby with a single annotated base.
                let mut base = &out[previous..];
                while let [Item::Start(left), inner @ .., Item::End(right)] = base {
                    if left != right {
                        break;
                    }
                    base = inner;
                }
                if b.style.display == Display::RubyText
                    && let [reading] = b.children.as_slice()
                    && matches!(tree.get(*reading).kind, BoxKind::Text(_))
                    && let [Item::Text(base, _)] = base
                    && tree.get(*base).node.is_some()
                {
                    ruby.entry(*base).or_default().push(*reading);
                } else {
                    out.push(Item::Atomic {
                        id: child,
                        wrap_before: false,
                    });
                }
            }
            // block-level boxes were wrapped apart from inline content when the tree was built
            BoxKind::Block | BoxKind::AnonymousBlock => {}
        }
        previous = start;
    }
}

/// Inline element boundaries do not create a break by themselves. Check the
/// neighboring text together so a span can bisect a word or a grapheme.
fn inline_items(tree: &BoxTree, id: BoxId) -> (Vec<Item>, HashMap<BoxId, Vec<BoxId>>) {
    // CSS 2 §17.2.1: indentation between internal table boxes generates
    // no lines. Text and preserved newlines carry their parent's display.
    let container = tree.get(id);
    if matches!(container.kind, BoxKind::AnonymousBlock)
        && container.children.iter().all(|&child| {
            let b = tree.get(child);
            matches!(
                b.style.display,
                Display::Table
                    | Display::InlineTable
                    | Display::TableRow
                    | Display::TableRowGroup
                    | Display::TableHeaderGroup
                    | Display::TableFooterGroup
            ) && match &b.kind {
                BoxKind::Text(t) => t.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r')),
                BoxKind::LineBreak => true,
                _ => false,
            }
        })
    {
        return Default::default();
    }
    let mut items = Vec::new();
    let mut ruby = HashMap::new();
    collect(tree, id, &mut items, &mut ruby);
    // CSS 2 §§12.2, 16.6.1 and CSS Break §5.4 (slice). A preserved
    // terminal newline ends the last line. Close its inlines there,
    // without manufacturing a continuation just for their end edges.
    if let Some(last) = items.iter().rposition(|i| !matches!(i, Item::End(_)))
        && matches!(items[last], Item::Break(_))
    {
        items[last..].rotate_left(1);
    }
    // A drop cap is placed before the first line.
    if let Some(cap) = tree.drop_caps.get(&id) {
        items.retain(|item| !matches!(item, Item::Float(b) if b == cap));
    }
    let mut previous = None;
    // CSS Text 3 §5.3. The shallowest ancestor visited between two
    // pieces of content supplies white-space at their shared boundary.
    let mut ancestors = vec![id];
    let mut common = 0;
    for item in &mut items {
        match *item {
            Item::Start(b) => {
                ancestors.push(b);
                continue;
            }
            Item::End(_) => {
                ancestors.pop();
                common = common.min(ancestors.len() - 1);
                continue;
            }
            Item::Placeholder(_) | Item::Float(_) => continue,
            Item::Text(b, ref mut boundary) => {
                if wraps(&tree.get(ancestors[common]).style) {
                    *boundary = match previous {
                        Some(Item::Atomic { .. })
                            if atomic_break(text_of(tree, b).chars().next(), &tree.get(ancestors[common]).style) =>
                        {
                            Boundary::Ordinary
                        }
                        Some(Item::Text(left, _))
                            if tree.get(left).style.white_space == WhiteSpace::BreakSpaces
                                && ends_in_preserved_space(text_of(tree, left)) =>
                        {
                            Boundary::Ordinary
                        }
                        Some(Item::Text(left, _)) => text_boundary(
                            text_of(tree, left),
                            text_of(tree, b),
                            &tree.get(left).style,
                            &tree.get(b).style,
                        ),
                        _ => Boundary::None,
                    };
                }
            }
            Item::Atomic {
                ref mut wrap_before, ..
            } => {
                let style = &tree.get(ancestors[common]).style;
                *wrap_before = wraps(style)
                    && match previous {
                        Some(Item::Text(left, _)) => atomic_break(text_of(tree, left).chars().next_back(), style),
                        _ => true,
                    };
            }
            Item::Break(_) => {}
        }
        previous = Some(*item);
        common = ancestors.len() - 1;
    }
    (items, ruby)
}

// CSS Text §5.1.3: atomic inlines allow breaks even next to NBSP, but
// other GL characters and joiners still bind to the atomic inline.
fn atomic_break(neighbor: Option<char>, style: &ComputedValues) -> bool {
    use icu_properties::{CodePointMapData, props::LineBreak as Lb};
    style.line_break == LineBreak::Anywhere
        || neighbor.is_none_or(|c| {
            c == '\u{a0}'
                || !matches!(
                    CodePointMapData::<Lb>::new().get(c),
                    Lb::Glue | Lb::WordJoiner | Lb::ZWJ
                )
        })
}

fn ends_in_preserved_space(text: &str) -> bool {
    preserved_space_ends(text).next_back() == Some(text.len())
}

fn hanging_space(c: char) -> bool {
    breakable_space(c) || matches!(c, '\u{2007}' | '\u{202f}')
}

// Legacy word-break: break-word implies overflow-wrap: anywhere regardless
// of the cascaded overflow-wrap, including for min-content sizing.
fn effective_overflow_wrap(style: &ComputedValues) -> OverflowWrap {
    if style.word_break == WordBreak::BreakWord {
        OverflowWrap::Anywhere
    } else {
        style.overflow_wrap
    }
}

// CSS Text §5.3.1 tailors the strict Unicode opportunities. Apply the
// same rules at inline boundaries and inside a shaped run.
fn tailored_break(left: char, right: char, style: &ComputedValues) -> bool {
    use icu_properties::{
        CodePointMapData,
        props::{EastAsianWidth as Width, LineBreak as Lb},
    };
    if !matches!(style.line_break, LineBreak::Normal | LineBreak::Loose) {
        return false;
    }
    let classes = CodePointMapData::<Lb>::new();
    let (a, b) = (classes.get(left), classes.get(right));
    if matches!(a, Lb::OpenPunctuation | Lb::WordJoiner | Lb::Glue)
        || matches!(b, Lb::WordJoiner | Lb::Glue | Lb::Space)
    {
        return false;
    }
    let cjk = style.language.as_deref().is_some_and(chinese_or_japanese);
    if b == Lb::ConditionalJapaneseStarter || cjk && matches!(right, '\u{301c}' | '\u{30a0}') {
        return style.word_break != WordBreak::KeepAll;
    }
    if style.line_break != LineBreak::Loose {
        return false;
    }
    // Everywhere: before iteration marks, between leaders, and before a hyphen that follows an
    // ideograph, or a letter that `break-all` treats as one.
    let ideographic =
        |class| class == Lb::Ideographic || style.word_break == WordBreak::BreakAll && breaks_as_ideograph(class);
    if matches!(
        right,
        '\u{3005}' | '\u{303b}' | '\u{309d}' | '\u{309e}' | '\u{30fd}' | '\u{30fe}'
    ) || a == Lb::Inseparable && b == Lb::Inseparable
        || matches!(right, '\u{2010}' | '\u{2013}') && ideographic(a)
    {
        return true;
    }
    // In Chinese and Japanese: before centered punctuation and suffixes, and after prefixes.
    let wide = |c| {
        matches!(
            CodePointMapData::<Width>::new().get(c),
            Width::Ambiguous | Width::Wide | Width::Fullwidth
        )
    };
    cjk && (matches!(
        right,
        '\u{30fb}' | '\u{ff65}' | '\u{ff1a}' | '\u{ff1b}' | '\u{ff01}' | '\u{ff1f}' | '\u{203c}' | '\u{2047}'
            ..='\u{2049}'
    ) || b == Lb::PostfixNumeric && wide(right)
        || a == Lb::PrefixNumeric && wide(left))
}

/// The language of a tag and the script it names, if any. An explicit script overrides the one the
/// language is usually written in (css-text-3 #writing-system).
pub(crate) fn language_and_script(tag: &str) -> (&str, Option<&str>) {
    let mut parts = tag.split('-');
    let language = parts.next().unwrap_or_default();
    let script = parts.find(|part| part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()));
    (language, script)
}

/// Whether a tag names one of `languages` in the script it is usually written in.
pub(crate) fn is_language(tag: Option<&str>, languages: &[&str], usual: &str) -> bool {
    tag.is_some_and(|tag| {
        let (language, script) = language_and_script(tag);
        languages.iter().any(|name| language.eq_ignore_ascii_case(name))
            && script.is_none_or(|script| script.eq_ignore_ascii_case(usual))
    })
}

fn chinese_or_japanese(tag: &str) -> bool {
    let is = |part: &str, names: &[&str]| names.iter().any(|name| part.eq_ignore_ascii_case(name));
    let (language, script) = language_and_script(tag);
    match script {
        Some(script) => is(
            script,
            &["Hani", "Hans", "Hant", "Hanb", "Bopo", "Jpan", "Hrkt", "Hira", "Kana"],
        ),
        None => is(language, &["zh", "ja"]),
    }
}

/// CSS Text §5.2: the classes that `word-break: break-all` treats as ideographs.
fn breaks_as_ideograph(class: icu_properties::props::LineBreak) -> bool {
    use icu_properties::props::LineBreak as Lb;
    matches!(
        class,
        Lb::Alphabetic | Lb::Numeric | Lb::ComplexContext | Lb::Ambiguous | Lb::HebrewLetter
    )
}

// Break-all may split letter units before a numeric prefix, but a
// sequence of prefixes still belongs together.
fn between_prefixes(text: &str, offset: usize) -> bool {
    use icu_properties::{CodePointMapData, props::LineBreak as Lb};
    let prefix = |c| CodePointMapData::<Lb>::new().get(c) == Lb::PrefixNumeric;
    text[..offset].ends_with(prefix) && text[offset..].starts_with(prefix)
}

fn shows_hyphen(style: &ComputedValues) -> bool {
    style.hyphens != Hyphens::None && style.line_break != LineBreak::Anywhere && style.word_break != WordBreak::BreakAll
}

fn text_boundary(left: &str, right: &str, left_style: &ComputedValues, style: &ComputedValues) -> Boundary {
    // Each box's text is scanned at most twice across all adjacent pairs.
    let joined = [left, right].concat();
    if style.line_break == LineBreak::Anywhere
        || left
            .chars()
            .next_back()
            .zip(right.chars().next())
            .is_some_and(|(a, b)| tailored_break(a, b, style))
    {
        return if grapheme_boundaries(&joined).binary_search(&left.len()).is_ok() {
            Boundary::Ordinary
        } else {
            Boundary::None
        };
    }
    if left.ends_with(SOFT_HYPHEN) && shows_hyphen(left_style) && wraps(left_style) {
        return Boundary::Hyphen;
    }
    let opportunities = word_breaks(&joined, style);
    let soft_hyphen = left.ends_with(SOFT_HYPHEN);
    if (!soft_hyphen || left_style.hyphens != Hyphens::None)
        && !(style.word_break == WordBreak::BreakAll && between_prefixes(&joined, left.len()))
        && opportunities
            .binary_search_by_key(&left.len(), |&(offset, _)| offset)
            .is_ok()
    {
        Boundary::Ordinary
    } else {
        // CSS Text 3 §§5.4–5.5 leaves the controlling side at an inline
        // boundary to the UA. Allow either adjacent run to request an
        // emergency break, but only anywhere contributes to min-content.
        let left_wrap = effective_overflow_wrap(left_style);
        let right_wrap = effective_overflow_wrap(style);
        let mode = if left_wrap == OverflowWrap::Anywhere || right_wrap == OverflowWrap::Normal {
            left_wrap
        } else {
            right_wrap
        };
        if mode != OverflowWrap::Normal && grapheme_boundaries(&joined).binary_search(&left.len()).is_ok() {
            Boundary::Emergency(mode)
        } else {
            Boundary::None
        }
    }
}

fn word_breaks(text: &str, style: &ComputedValues) -> Vec<(usize, BreakOpportunity)> {
    match style.word_break {
        // CSS Text 4: without phrase data for the language, use normal
        // word boundaries. Hyphen suppression still applies.
        WordBreak::Normal | WordBreak::BreakWord | WordBreak::AutoPhrase => normal_opportunities(text),
        WordBreak::KeepAll => keep_all_opportunities(text),
        WordBreak::KeepHangul => keep_hangul_opportunities(text),
        WordBreak::Manual => manual_opportunities(text),
        WordBreak::BreakAll => break_all_opportunities(text),
    }
}

// Only displace a word when the marker would overflow. Use ordinary
// opportunities, not the emergency breaks supplied by overflow-wrap.
// Without a fitting opportunity a word that cannot be broken goes whole, and the marker is
// all the line shows. Text that may break anywhere in an emergency, or does not wrap at
// all, is cut cluster by cluster, and so is all text where `text-overflow` cuts the lines.
/// `hyphen` measures what a text shows when it breaks after a soft hyphen, which has to fit
/// as well.
fn clamp_wrap_limit(
    line: &LineFragment,
    block: &ComputedValues,
    limit: f32,
    edge: impl Fn(f32, f32) -> f32,
    mut hyphen: impl FnMut(&TextFragment) -> f32,
) -> f32 {
    // Most clamped lines have room for the marker already. Avoid running
    // Unicode line breaking again unless text actually needs displacing.
    if !line.children.iter().any(
        |child| matches!(child, Fragment::Text(t) if t.glyphs.iter().any(|g| edge(t.rect.x + g.x, g.advance) > limit)),
    ) {
        return limit;
    }
    let mut best = None;
    let mut visible = None;
    let mut previous: Option<&TextFragment> = None;
    let mut fits = |t: &TextFragment, kept: &str, visible: Option<f32>| {
        !(shows_hyphen(&t.style) && kept.ends_with(SOFT_HYPHEN)) || visible.unwrap_or(0.) + hyphen(t) <= limit
    };
    for child in &line.children {
        match child {
            Fragment::Text(t) => {
                if wraps(block)
                    && previous.is_some_and(|s| {
                        text_boundary(&s.text, &t.text, &s.style, &t.style).ordinary() && fits(s, &s.text, visible)
                    })
                {
                    best = visible;
                }
                let style = &t.style;
                let breaks = if wraps(style) {
                    word_breaks(&t.text, style)
                } else {
                    Vec::new()
                };
                let can_break = |at| {
                    let Some((left, right)) = t.text.split_at_checked(at) else {
                        return false;
                    };
                    style.line_break == LineBreak::Anywhere
                        || (style.white_space == WhiteSpace::BreakSpaces && left.ends_with(breakable_space))
                        || left
                            .chars()
                            .next_back()
                            .zip(right.chars().next())
                            .is_some_and(|(a, b)| tailored_break(a, b, style))
                        || (breaks.binary_search_by_key(&at, |&(i, _)| i).is_ok()
                            && (!left.ends_with(SOFT_HYPHEN) || style.hyphens != Hyphens::None)
                            && !(style.word_break == WordBreak::BreakAll && between_prefixes(&t.text, at)))
                };
                // a shaper gives the glyphs of right-to-left text from left to right
                let mut clusters: Vec<_> = t.glyphs.chunk_by(|a, b| a.cluster == b.cluster).collect();
                clusters.sort_by_key(|cluster| cluster[0].cluster);
                for cluster in clusters {
                    let at = cluster[0].cluster as usize;
                    if at > 0 && wraps(style) && can_break(at) && fits(t, &t.text[..at], visible) {
                        best = visible;
                    }
                    if hangs_at_line_end(style) && t.text.get(at..).is_some_and(|s| s.starts_with(hanging_space)) {
                        continue;
                    }
                    for g in cluster {
                        let end = edge(t.rect.x + g.x, g.advance);
                        if end > limit {
                            let whole = wraps(style)
                                && effective_overflow_wrap(style) == OverflowWrap::Normal
                                && !text_overflow_cuts(block);
                            return best.unwrap_or(if whole { f32::NEG_INFINITY } else { limit });
                        }
                        visible = Some(end.max(visible.unwrap_or(end)));
                    }
                }
                previous = Some(t);
            }
            Fragment::Box(b) if b.kind != FragmentKind::Inline && !b.style.position.is_absolute() => {
                let r = b.margin_box();
                let end = edge(r.x, r.width);
                if end > limit {
                    return limit;
                }
                visible = Some(end);
                best = visible;
                previous = None;
            }
            _ => {}
        }
    }
    limit
}

/// A block ellipsis displaces the end of its line in logical order (css-overflow-4 §5), which stands
/// anywhere on a line of both directions. Moves what goes at `limit` behind the rest, and closes the
/// rest up: a suffix taken off leaves the order of what is before it (UAX #9 L2).
fn gather_displaced(
    line: &mut LineFragment,
    block: &ComputedValues,
    limit: f32,
    edge: impl Fn(f32, f32) -> f32,
    hyphen: impl FnMut(&TextFragment) -> f32,
) {
    // each cluster and atomic inline in logical order: its child, cluster, start and width
    let mut cells: Vec<(usize, u32, f32, f32)> = Vec::new();
    for (i, child) in line.children.iter().enumerate() {
        match child {
            Fragment::Text(t) => {
                let own = cells.len();
                for g in &t.glyphs {
                    let end = edge(t.rect.x + g.x, g.advance);
                    cells.push((i, g.cluster, end - g.advance, g.advance));
                }
                cells[own..].sort_by_key(|cell| cell.1);
            }
            Fragment::Box(b) if b.kind != FragmentKind::Inline && !b.style.position.is_absolute() => {
                let r = b.margin_box();
                cells.push((i, 0, edge(r.x, r.width) - r.width, r.width));
            }
            _ => {}
        }
    }
    cells.dedup_by(|next, cell| {
        let same = (next.0, next.1) == (cell.0, cell.1);
        if same {
            cell.2 = cell.2.min(next.2);
            cell.3 += next.3;
        }
        same
    });
    let turned = cells.windows(2).any(|pair| pair[1].2 < pair[0].2 - 0.01);
    if !turned || cells.iter().all(|&(_, _, start, width)| start + width <= limit) {
        return;
    }
    let toward_end = edge(1., 0.) - edge(0., 0.);
    let shift = |line: &mut LineFragment, moves: &[f32]| {
        for (i, child) in line.children.iter_mut().enumerate() {
            let by = |cluster| {
                let at = cells.binary_search_by_key(&(i, cluster), |cell| (cell.0, cell.1));
                at.map_or(0., |at| moves[at] * toward_end)
            };
            match child {
                Fragment::Text(t) => t.glyphs.iter_mut().for_each(|g| g.x += by(g.cluster)),
                Fragment::Box(b) => b.content.x += by(0),
                Fragment::Line(_) => {}
            }
        }
    };
    let mut at = cells.iter().map(|cell| cell.2).fold(f32::INFINITY, f32::min);
    let mut moves = Vec::with_capacity(cells.len());
    for cell in &cells {
        moves.push(at - cell.2);
        at += cell.3;
    }
    let mut straight = line.clone();
    shift(&mut straight, &moves);
    let fit = clamp_wrap_limit(&straight, block, limit, edge, hyphen);
    let ends = |i: usize| cells[i].2 + moves[i] + cells[i].3;
    let kept = (0..cells.len()).find(|&i| ends(i) > fit + 0.01).unwrap_or(cells.len());
    // what goes from before a cluster lets it move up
    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by(|&a, &b| cells[a].2.total_cmp(&cells[b].2));
    let mut gone = 0.;
    for i in order {
        if i < kept {
            moves[i] = -gone;
        } else {
            gone += cells[i].3;
        }
    }
    shift(line, &moves);
    for child in &mut line.children {
        if let Fragment::Text(t) = child
            && let Some(left) = t.glyphs.iter().map(|g| g.x).reduce(f32::min)
        {
            set_left(t, t.rect.x + left);
        }
    }
}

/// Whether `text-overflow` cuts the lines of a block that overflow it.
pub(crate) fn text_overflow_cuts(block: &ComputedValues) -> bool {
    block.text_overflow.marker().is_some() && block.overflow_x.clips()
}

/// Whether `hanging-punctuation: last` lets a character hang (css-text-3 §8.2).
fn closing_mark(c: char) -> bool {
    use icu_properties::{CodePointMapData, props::GeneralCategory as Gc};
    matches!(
        CodePointMapData::<Gc>::new().get(c),
        Gc::ClosePunctuation | Gc::FinalPunctuation | Gc::InitialPunctuation
    ) || matches!(c, '"' | '\'')
}

/// The width a box with `wrap-inside: avoid` takes on a line, with what sticks to its end.
/// `items` and `continuations` start after its opening edge. `None` if the line may not break
/// before the box: css-text-4 §5.2 only chooses among the valid break points.
fn avoided_width(
    cx: &mut Layout<'_>,
    items: &[Item],
    continuations: &[Continuation],
    avoid: BoxId,
    cb_width: f32,
    bidi: &ParagraphLevels,
    line: &LineSpec,
) -> Option<(Boundary, f32)> {
    let tree = cx.tree;
    let mut width = 0.;
    let mut boundary = None;
    // Up to the last content: closing edges and hanging spaces are in its continuation.
    let mut end = 0.;
    let mut autospace = Autospace::default();
    for (&item, next) in items.iter().zip(continuations) {
        match item {
            Item::End(b) if b == avoid => break,
            Item::Start(b) => width += inline_edges(tree.get(b), cb_width).0,
            Item::End(b) => width += inline_edges(tree.get(b), cb_width).1,
            Item::Break(_) => break,
            Item::Placeholder(_) | Item::Float(_) => {}
            Item::Atomic { id, wrap_before } => {
                let before = if wrap_before {
                    Boundary::Ordinary
                } else {
                    Boundary::None
                };
                if !boundary.get_or_insert(before).ordinary() {
                    return None;
                }
                autospace = Autospace::default();
                width += bidi.atomic_gap(id) + cx.outer_intrinsic_widths(id).1;
                end = width + next.at(line.width + width);
            }
            Item::Text(b, before) => {
                if !boundary.get_or_insert(before).ordinary() {
                    return None;
                }
                let style = line.style(tree, b);
                let text = text_of(tree, b);
                let ch = cx.font_info(style).ch;
                let mut trailing = 0.;
                for segment in line.segments(cx, b).iter() {
                    let whole = &segment.whole;
                    width += autospace.before(&text[whole.start..whole.end], style) + whole.before;
                    let whole = whole.at(text, line.width + width, ch);
                    width += whole.width;
                    trailing = whole.trailing;
                }
                end = width + next.at(line.width + width) - trailing;
            }
        }
    }
    Some((boundary?, end))
}

/// Takes a line's items out of the positioned inline boxes that hold them, into the
/// line's coordinates, each with how many such boxes it was in.
fn unnest(children: &mut Vec<Fragment>) -> Vec<usize> {
    fn walk(items: impl Iterator<Item = Fragment>, at: (f32, f32), depth: usize, out: &mut Vec<(Fragment, usize)>) {
        for mut item in items {
            let mut inside = None;
            match &mut item {
                Fragment::Text(t) => {
                    t.rect.x += at.0;
                    t.rect.y += at.1;
                    t.baseline += at.1;
                }
                Fragment::Box(b) => {
                    b.content.x += at.0;
                    b.content.y += at.1;
                    if b.kind == FragmentKind::Inline && !b.children.is_empty() {
                        inside = Some(((b.content.x, b.content.y), std::mem::take(&mut b.children)));
                    }
                }
                Fragment::Line(_) => {}
            }
            out.push((item, depth));
            if let Some((at, items)) = inside {
                walk(items.iter().cloned(), at, depth + 1, out);
            }
        }
    }
    let nested =
        |c: &Fragment| matches!(c, Fragment::Box(b) if b.kind == FragmentKind::Inline && !b.children.is_empty());
    if !children.iter().any(nested) {
        return Vec::new();
    }
    let mut out = Vec::new();
    walk(std::mem::take(children).into_iter(), (0., 0.), 0, &mut out);
    let (items, depths) = out.into_iter().unzip();
    *children = items;
    depths
}

/// Undoes [`unnest`]. What was added to the line since belongs to no inline box.
fn renest(children: &mut Vec<Fragment>, depths: &[usize]) {
    for index in (0..depths.len()).rev() {
        let end = (index + 1..depths.len())
            .find(|&i| depths[i] <= depths[index])
            .unwrap_or(depths.len());
        if end == index + 1 {
            continue;
        }
        // Deeper boxes are complete: they already took their items from the list.
        let count = depths[index + 1..end]
            .iter()
            .filter(|&&d| d == depths[index] + 1)
            .count();
        let mut items: Vec<_> = children.drain(index + 1..index + 1 + count).collect();
        if let Fragment::Box(b) = &mut children[index] {
            for item in &mut items {
                match item {
                    Fragment::Text(t) => {
                        t.rect.x -= b.content.x;
                        t.rect.y -= b.content.y;
                        t.baseline -= b.content.y;
                    }
                    Fragment::Box(c) => {
                        c.content.x -= b.content.x;
                        c.content.y -= b.content.y;
                    }
                    Fragment::Line(_) => {}
                }
            }
            b.children = items.into();
        }
    }
}

/// The absolutely positioned boxes on the placeholder lines `after` a clamp go when no
/// piece of the inline box that contains them is on the lines `kept`.
pub(crate) fn drop_orphans<'a>(
    kept: impl Iterator<Item = &'a LineFragment>,
    after: impl Iterator<Item = &'a mut LineFragment>,
) {
    use std::collections::HashSet;
    fn collect(children: &[Fragment], nodes: &mut HashSet<lhtml_dom::NodeId>) {
        for child in children {
            if let Fragment::Box(b) = child
                && b.kind == FragmentKind::Inline
            {
                nodes.extend(b.node);
                collect(&b.children, nodes);
            }
        }
    }
    let mut nodes = HashSet::new();
    kept.for_each(|l| collect(&l.children, &mut nodes));
    for line in after {
        line.children.retain(|c| {
            !matches!(c, Fragment::Box(b)
                if b.kind == FragmentKind::Inline
                    && b.style.position != lhtml_css::properties::Position::Static
                    && b.node.is_some_and(|n| !nodes.contains(&n)))
        });
    }
}

/// Drops the inline boxes whose whole content went with the displaced end of the line,
/// `past` telling a box that starts there. An absolutely positioned box goes with the
/// box that contains it.
fn drop_displaced_inlines(children: &mut Vec<Fragment>, depths: &mut Vec<usize>, past: impl Fn(Rect) -> bool) {
    let mut within = None;
    let mut index = 0;
    let nested = std::mem::take(depths);
    let mut depths_kept = Vec::with_capacity(nested.len());
    children.retain(|c| {
        let depth = nested.get(index).copied().unwrap_or(0);
        index += 1;
        within = within.filter(|&d| depth > d);
        let keep = match (c, within) {
            (Fragment::Box(b), Some(_)) => b.style.position == lhtml_css::properties::Position::Fixed,
            (_, Some(_)) => false,
            (Fragment::Box(b), None) if b.kind == FragmentKind::Inline => {
                let r = b.margin_box();
                let drop = r.width > 0. && past(r);
                if drop && nested.get(index).is_some_and(|&d| d > depth) {
                    within = Some(depth);
                }
                !drop
            }
            _ => true,
        };
        if keep && !nested.is_empty() {
            depths_kept.push(within.unwrap_or(depth));
        }
        keep
    });
    *depths = depths_kept;
}

/// Keeps the line's items `keep` accepts, with their depths.
fn retain_items(children: &mut Vec<Fragment>, depths: &mut Vec<usize>, mut keep: impl FnMut(&mut Fragment) -> bool) {
    let mut index = 0;
    let mut kept = Vec::with_capacity(children.len());
    children.retain_mut(|c| {
        kept.push(keep(c));
        kept[kept.len() - 1]
    });
    depths.retain(|_| {
        index += 1;
        kept[index - 1]
    });
}

/// CSS Writing Modes 4 §6. The line builder measures along x even for
/// columns. In sideways-lr that axis points up, before applying direction.
fn inline_box_edges(style: &ComputedValues, width: f32) -> [crate::Edges; 3] {
    let edges = [padding(style, width), border(style), margins_auto_zero(style, width)];
    if style.writing_mode == WritingMode::HorizontalTb {
        return edges;
    }
    edges.map(|edge| {
        let mut edge = crate::flow::vertical::transpose_edges(edge);
        if style.writing_mode == WritingMode::SidewaysLr {
            std::mem::swap(&mut edge.left, &mut edge.right);
        }
        edge
    })
}

/// Logical advances. A block split can suppress an edge before line breaking.
pub(crate) fn inline_edges(b: &LayoutBox, cb_width: f32) -> (f32, f32) {
    let [padding, border, margin] = inline_box_edges(&b.style, cb_width);
    let left = margin.left + border.left + padding.left;
    let right = margin.right + border.right + padding.right;
    let (start, end) = match b.style.direction {
        CssDirection::Ltr => (left, right),
        CssDirection::Rtl => (right, left),
    };
    let (first, last) = b.inline_ends();
    (if first { start } else { 0. }, if last { end } else { 0. })
}

/// A line with a decorated inline edge is not empty (§9.4.2), even if
/// a negative margin cancels that edge's advance.
fn decorated_edge(piece: &Piece, tree: &BoxTree, width: f32) -> bool {
    let (id, start) = match *piece {
        Piece::Start(id) => (id, true),
        Piece::End(id) => (id, false),
        _ => return false,
    };
    let b = tree.get(id);
    let (first, last) = b.inline_ends();
    if (start && !first) || (!start && !last) {
        return false;
    }
    let [padding, border, margin] = inline_box_edges(&b.style, width);
    if start == (b.style.direction == CssDirection::Ltr) {
        margin.left != 0. || border.left != 0. || padding.left != 0.
    } else {
        margin.right != 0. || border.right != 0. || padding.right != 0.
    }
}

fn text_of(tree: &BoxTree, id: BoxId) -> &str {
    match &tree.get(id).kind {
        BoxKind::Text(text) => text,
        _ => "",
    }
}

// Insert implicit selectors without disturbing explicit presentation sequences
// or the byte offsets used by line breaking and hit testing.
fn emoji_selectors(text: &str, mode: &str) -> Option<(String, Vec<u32>)> {
    use icu_properties::{
        CodePointSetData,
        props::{Emoji, EmojiPresentation},
    };
    if mode == "normal" {
        return None;
    }
    let mut output = String::new();
    let mut offsets = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        output.push(c);
        if CodePointSetData::new::<Emoji>().contains(c) && !matches!(chars.peek(), Some((_, '\u{fe0e}' | '\u{fe0f}'))) {
            let color =
                mode == "emoji" || mode == "unicode" && CodePointSetData::new::<EmojiPresentation>().contains(c);
            output.push(if color { '\u{fe0f}' } else { '\u{fe0e}' });
        }
        offsets.resize(output.len(), i as u32);
    }
    (output.len() != text.len()).then_some((output, offsets))
}

fn is_mirrored(c: char) -> bool {
    use icu_properties::{CodePointMapData, props::BidiMirroringGlyph};
    !c.is_ascii_alphanumeric()
        && CodePointMapData::<BidiMirroringGlyph>::new()
            .get(c)
            .mirroring_glyph
            .is_some()
}

/// Parts `text[range]` at the mirrored characters (UAX #9 L4) that a text system would turn the
/// wrong way. It finds the levels from the text of the request, the paragraph from all of its own.
fn mirrored_apart(
    text: &str,
    range: Range<usize>,
    direction: Direction,
    levels: &[u8],
) -> Vec<(Range<usize>, Direction)> {
    let mut parts = Vec::new();
    let mut start = range.start;
    if levels
        .get(range.clone())
        .is_some_and(|levels| levels.iter().any(|&level| level != 0))
    {
        for run in bidi_runs(&text[range.clone()], Some(direction)) {
            for (offset, c) in text[range.start + run.range.start..range.start + run.range.end].char_indices() {
                let at = range.start + run.range.start + offset;
                if (levels[at] ^ run.level) & 1 == 0 || !is_mirrored(c) {
                    continue;
                }
                if start < at {
                    parts.push((start..at, direction));
                }
                // with the marks on it
                let cluster = text[at..range.end].graphemes(true).next();
                start = at + cluster.map_or(c.len_utf8(), str::len);
                let turned = [Direction::Ltr, Direction::Rtl][usize::from(levels[at] & 1)];
                parts.push((at..start, turned));
            }
        }
    }
    if start < range.end {
        parts.push((start..range.end, direction));
    }
    parts
}

/// Intersect a line-break segment with the text box's script runs. Each request
/// has one script and language, while glyph clusters remain relative to the segment.
/// `levels` are the bidi levels of the text where its paragraph has given them.
#[allow(clippy::too_many_arguments)]
fn shape_segment(
    system: &mut dyn TextSystem,
    (text, levels): (&str, &[u8]),
    (range, direction): (Range<usize>, Direction),
    scripts: &[(Range<usize>, Script)],
    style: &ComputedValues,
    query: &FontQuery,
    size: f32,
    context: [&str; 2],
) -> ShapedRun {
    let mut segment = ShapedRun {
        direction,
        ..ShapedRun::default()
    };
    let spacing = style.word_spacing.resolve(Some(style.font_size));
    let settings = style.open_type_features();
    let tabular =
        style.font_variant_numeric.spacing == Some(NumericSpacing::TabularNums) && settings.get(b"tnum") != Some(&0);
    let features: &[_] = &settings
        .into_iter()
        .map(|(tag, value)| FontFeature { tag, value })
        .collect::<Vec<_>>();
    let first = scripts.partition_point(|(r, _)| r.end <= range.start);
    let end = scripts.partition_point(|(r, _)| r.start < range.end);
    let runs = (0..end.saturating_sub(first)).flat_map(|i| {
        let (r, script) = &scripts[match direction {
            Direction::Rtl => end - 1 - i,
            Direction::Ltr => first + i,
        }];
        let run = r.start.max(range.start)..r.end.min(range.end);
        mirrored_apart(text, run, direction, levels)
            .into_iter()
            .map(move |(run, direction)| (run, direction, script))
    });
    for (r, direction, script) in runs {
        let start = r.start;
        let source = &text[r.clone()];
        let filtered;
        let slice = if source.contains(SOFT_HYPHEN) {
            filtered = source.replace(SOFT_HYPHEN, "");
            if filtered.is_empty() {
                continue;
            }
            &filtered
        } else {
            source
        };
        let presentation = emoji_selectors(slice, style.font_variant_emoji);
        let mut run = system.shape(&ShapeRequest {
            text: presentation.as_ref().map_or(slice, |(text, _)| text),
            font: query,
            size,
            direction,
            script: Some(*script),
            language: style.shaping_language(),
            features,
            letter_spacing: style.letter_spacing,
            context: [
                if start == range.start { context[0] } else { "" },
                if r.end == range.end { context[1] } else { "" },
            ],
            size_adjust: crate::size_adjust(style),
        });
        if let Some((_, offsets)) = presentation {
            for g in &mut run.glyphs {
                if let Some(&offset) = offsets.get(g.cluster as usize) {
                    g.cluster = offset;
                }
            }
        }
        if !slice.is_ascii() {
            pad_wide_cells(system, &mut run, slice, size, style.letter_spacing);
        }
        if tabular && slice.bytes().any(|b| b.is_ascii_digit()) {
            // The face may lack `tnum`: pad digits to the widest digit's advance.
            let widest = ('0'..='9')
                .map(|d| {
                    let digit = d.to_string();
                    system
                        .shape(&ShapeRequest {
                            text: &digit,
                            font: query,
                            size,
                            direction,
                            script: Some(*script),
                            language: style.shaping_language(),
                            features,
                            letter_spacing: style.letter_spacing,
                            context: [""; 2],
                            size_adjust: crate::size_adjust(style),
                        })
                        .width
                })
                .fold(0.0, f32::max);
            pad_tabular_digits(&mut run, slice, widest);
        }
        if spacing != 0.0 {
            apply_word_spacing(&mut run, slice, spacing);
        }
        if slice.len() != source.len() {
            let clusters: Vec<_> = soft_hyphen_cluster_map(source).collect();
            for glyph in &mut run.glyphs {
                let i = clusters.partition_point(|&(byte, _)| byte <= glyph.cluster as usize);
                glyph.cluster = clusters[i - 1].1 as u32;
            }
        }
        for g in &mut run.glyphs {
            g.x += segment.width;
            g.cluster += (start - range.start) as u32;
        }
        segment.width += run.width;
        segment.ascent = segment.ascent.max(run.ascent);
        segment.descent = segment.descent.max(run.descent);
        if segment.glyphs.is_empty() {
            segment.glyphs = run.glyphs;
        } else {
            segment.glyphs.append(&mut run.glyphs);
        }
    }
    segment
}

impl TextFragment {
    /// Shows `hyphen` in place of the soft hyphen that ends the text, `x` from its start. The
    /// source position and bidi level are the soft hyphen's for the full replacement string,
    /// including when it has several glyphs.
    fn append_hyphen(&mut self, hyphen: &Hyphen, x: f32) {
        let start = self.text.len() - SOFT_HYPHEN.len_utf8();
        self.text.truncate(start);
        self.text.push_str(&hyphen.text);
        let x = x + self.style.letter_spacing;
        self.glyphs.extend(hyphen.run.glyphs.iter().map(|glyph| ShapedGlyph {
            cluster: start as u32,
            x: x + glyph.x,
            ..*glyph
        }));
        if self.style.letter_spacing != 0.
            && !hyphen.run.glyphs.is_empty()
            && let Some(glyph) = self.glyphs.last_mut()
        {
            glyph.advance -= self.style.letter_spacing;
        }
        self.rect.width += hyphen.run.width;
    }
}

fn shape_hyphen(
    system: &mut dyn TextSystem,
    style: &ComputedValues,
    query: &FontQuery,
    size: f32,
    font: Option<lhtml_text::FontId>,
) -> Hyphen {
    let shape = |system: &mut dyn TextSystem, text: &str| {
        shape_segment(
            system,
            (text, &[]),
            (0..text.len(), Direction::Ltr),
            &script_runs(text),
            style,
            query,
            size,
            [""; 2],
        )
    };
    if let Some(text) = &style.hyphenate_character {
        return Hyphen {
            run: shape(system, text),
            text: text.clone(),
        };
    }
    // css-text-4 `hyphenate-character: auto`: the hyphen of the language. Uyghur lengthens the letter before it.
    let is = |language, script| is_language(style.language.as_deref(), &[language], script);
    let mut text = match () {
        _ if is("ug", "Arab") => "\u{640}",
        _ if is("cr", "Cans") => "\u{1400}",
        _ => "\u{2010}",
    };
    let mut run = shape(system, text);
    if run.glyphs.is_empty()
        || run
            .glyphs
            .iter()
            .any(|g| g.glyph_id == 0 || font.is_some_and(|f| g.font != f))
    {
        text = "-";
        run = shape(system, text);
    }
    Hyphen {
        text: Arc::from(text),
        run,
    }
}

// Built-in generic faces use narrow Latin cells even for East Asian
// fullwidth and wide characters. Give these a full em of inline advance
// while leaving actual font metrics and zero-width controls alone.
fn pad_wide_cells(system: &dyn TextSystem, run: &mut ShapedRun, text: &str, size: f32, spacing: f32) {
    use icu_properties::{CodePointMapData, props::EastAsianWidth as Width};
    let mut shift = 0.;
    for glyph in &mut run.glyphs {
        glyph.x += shift;
        if glyph.advance > spacing
            && glyph.advance < size + spacing
            && system
                .face(glyph.font)
                .is_some_and(|face| matches!(face.source, lhtml_text::FaceSource::Builtin(_)))
            && let Some(c) = text.get(glyph.cluster as usize..).and_then(|s| s.chars().next())
            && matches!(CodePointMapData::<Width>::new().get(c), Width::Wide | Width::Fullwidth)
        {
            shift += size + spacing - glyph.advance;
            glyph.advance = size + spacing;
        }
    }
    run.width += shift;
}

fn word_separator(ch: char) -> bool {
    // CSS Text word separators: U+0020, U+00A0, U+1361, U+10100, U+10101, U+1039F, U+103D0, U+1091F.
    matches!(
        ch,
        ' ' | '\u{00a0}' | '\u{1361}' | '\u{10100}' | '\u{10101}' | '\u{1039f}' | '\u{103d0}' | '\u{1091f}'
    )
}

fn apply_word_spacing(run: &mut ShapedRun, text: &str, spacing: f32) {
    run.width += space_clusters(&mut run.glyphs, text, false, || spacing);
}

/// Insert space after the entire shaped cluster so combining marks keep their
/// placement. The shaper has already applied letter spacing to its advances.
fn space_clusters(
    glyphs: &mut [ShapedGlyph],
    text: &str,
    characters: bool,
    mut next_spacing: impl FnMut() -> f32,
) -> f32 {
    let mut shift = 0.0;
    for cluster in glyphs.chunk_by_mut(|a, b| a.cluster == b.cluster) {
        for glyph in &mut *cluster {
            glyph.x += shift;
        }
        let last = cluster.last_mut().unwrap();
        let first_char = text.get(last.cluster as usize..).and_then(|s| s.chars().next());
        if characters || first_char.is_some_and(word_separator) {
            let spacing = next_spacing();
            last.advance += spacing;
            shift += spacing;
        }
    }
    shift
}

/// The additional boundaries inside a normally shaped segment, with ordinary breaks
/// taking precedence over emergency ones at the same byte offset.
fn additional_breaks(text: &str, style: &ComputedValues) -> Vec<(usize, bool)> {
    if !wraps(style) {
        return Vec::new();
    }
    if style.line_break == LineBreak::Anywhere {
        return grapheme_boundaries(text).into_iter().map(|end| (end, true)).collect();
    }
    let ordinary = if style.word_break == WordBreak::BreakAll {
        break_all_opportunities(text)
            .into_iter()
            .filter(|&(offset, _)| {
                !between_prefixes(text, offset)
                    && (!text[..offset].ends_with(SOFT_HYPHEN) || style.hyphens != Hyphens::None)
            })
            .collect()
    } else {
        Vec::new()
    };
    if effective_overflow_wrap(style) == OverflowWrap::Normal {
        return ordinary.into_iter().map(|(end, _)| (end, true)).collect();
    }
    let mut ordinary = ordinary.into_iter().peekable();
    grapheme_boundaries(text)
        .into_iter()
        .map(|end| {
            let regular = ordinary.next_if(|&(offset, _)| offset == end).is_some();
            (end, regular)
        })
        .collect()
}

/// Where the segments of a box's text end, and the breaks inside them that serve only when a
/// whole segment does not fit. What the font can do with a space is asked of `normal`, so that
/// the first line and the others number their segments alike.
fn segment_ends(text: &str, style: &ComputedValues, normal: &ComputedValues) -> (Vec<usize>, Vec<(usize, bool)>) {
    let opportunities = if style.word_break == WordBreak::KeepAll && wraps(style) {
        keep_all_opportunities(text)
    } else if style.word_break == WordBreak::KeepHangul && wraps(style) {
        keep_hangul_opportunities(text)
    } else if style.word_break == WordBreak::Manual && wraps(style) {
        manual_opportunities(text)
    } else {
        normal_opportunities(text)
    };
    let mut subdivisions = additional_breaks(text, style);
    let mut ends: Vec<usize> = opportunities
        .into_iter()
        .filter(|&(offset, opportunity)| {
            opportunity == BreakOpportunity::Allowed
                && offset > 0
                && offset < text.len()
                && (!text[..offset].ends_with(SOFT_HYPHEN) || style.hyphens != Hyphens::None)
                && !(style.word_break == WordBreak::BreakAll && between_prefixes(text, offset))
        })
        .map(|(offset, _)| offset)
        .collect();
    // A discretionary hyphen is an explicit opportunity even after
    // a Hebrew letter (where UAX #14 suppresses an ordinary break).
    if shows_hyphen(style) && wraps(style) {
        ends.extend(
            text.match_indices(SOFT_HYPHEN)
                .map(|(start, _)| start + SOFT_HYPHEN.len_utf8()),
        );
    }
    // A liga lookup may consume a space. Position synthesis likewise depends
    // on coverage of the entire run. Keep the ordinary breaks available to
    // split_at_breaks if a line actually needs to wrap.
    if text.contains(' ')
        && (normal.font_synthesis_position && normal.font_variant_position != "normal"
            || normal.font_feature_settings.values().any(|&v| v != 0)
            || crate::web_settings(normal)
                .iter()
                .any(|s| s.features.iter().any(|f| f.value != 0))
            || normal
                .font_variant_ligatures
                .iter()
                .any(|k| *k != "none" && !k.starts_with("no-")))
        && collapses_spaces(style.white_space)
    {
        ends.retain(|&end| {
            if text[..end].ends_with(' ') {
                if wraps(style) {
                    subdivisions.push((end, true));
                }
                false
            } else {
                true
            }
        });
        subdivisions.sort_unstable_by_key(|&(offset, regular)| (offset, !regular));
        subdivisions.dedup_by_key(|p| p.0);
    }
    // Isolate tabs for position-dependent measurement. A cut before
    // a tab is not by itself a soft break.
    let break_spaces = style.white_space == WhiteSpace::BreakSpaces;
    if matches!(style.line_break, LineBreak::Normal | LineBreak::Loose) && wraps(style) {
        for offset in grapheme_boundaries(text) {
            if let Some((a, b)) = text[..offset].chars().next_back().zip(text[offset..].chars().next())
                && tailored_break(a, b, style)
            {
                ends.push(offset);
            }
        }
    }
    for (i, c) in text.char_indices() {
        if c == '\t' {
            if i > 0 {
                ends.push(i);
            }
            ends.push(i + 1);
        }
    }
    if break_spaces {
        ends.extend(preserved_space_ends(text));
    }
    ends.push(text.len());
    ends.sort_unstable();
    ends.dedup();
    (ends, subdivisions)
}

/// Subdivide a shaped word at the available breaks, keeping its original kerning and
/// joining forms. Only a cut through a shaper cluster (e.g. a ligature) needs new glyphs.
fn split_at_breaks(
    whole: &TextPiece,
    breaks: &[(usize, bool)],
    text: &str,
    hangs: bool,
    mut shape: impl FnMut(std::ops::Range<usize>) -> lhtml_text::ShapedRun,
) -> Vec<TextPiece> {
    if breaks.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::with_capacity(breaks.len() + 1);
    let mut start = whole.start;
    let mut regular = true;
    for &(end, next_regular) in breaks.iter().chain(std::iter::once(&(whole.end, true))) {
        parts.push(TextPiece {
            start,
            end,
            width: 0.0,
            before: 0.,
            trailing: 0.0,
            glyphs: Vec::new(),
            regular,
        });
        regular = next_regular;
        start = end;
    }
    let mut pen = 0.0;
    for glyph in &whole.glyphs {
        let offset = whole.start + glyph.cluster as usize;
        let index = breaks.partition_point(|&(end, _)| end <= offset);
        let part = &mut parts[index];
        part.glyphs.push(ShapedGlyph {
            x: glyph.x - pen + part.width,
            cluster: (offset - part.start) as u32,
            ..*glyph
        });
        pen += glyph.advance;
        part.width += glyph.advance;
    }
    // A piece without a cluster starting at its boundary shares a glyph with its
    // predecessor. Re-shape both sides for the split form, leaving the whole run intact.
    let mut through_cluster = false;
    for part in parts.iter_mut().rev() {
        let starts_cluster = part.glyphs.iter().any(|glyph| glyph.cluster == 0);
        if !starts_cluster || through_cluster {
            let split = shape(part.start..part.end);
            part.glyphs = split.glyphs;
            part.width = split.width;
        }
        through_cluster = !starts_cluster;
        if hangs {
            let kept = text[part.start..part.end].trim_end_matches(hanging_space).len();
            part.trailing = part
                .glyphs
                .iter()
                .filter(|glyph| glyph.cluster as usize >= kept)
                .map(|g| g.advance)
                .sum();
        }
    }
    parts
}

impl Layout<'_> {
    pub(crate) fn font_info(&mut self, style: &Arc<ComputedValues>) -> FontInfo {
        let key = Arc::as_ptr(style) as usize;
        if let Some(info) = self.fonts.get(&key) {
            return *info;
        }

        let primary = self.text.match_font(&font_query(style));
        let metrics = primary.and_then(|font| self.text.metrics(font));
        let size = crate::used_font_size(style, metrics);
        let info = match metrics {
            Some(m) => FontInfo {
                size,
                ch: m.zero_advance.unwrap_or(0.5) * size,
                x_height: m.x_height * size,
                // whole pixels, as browsers have them: a line's height counts on it
                ascent: (m.ascent * size).round(),
                descent: (m.descent * size).round(),
                line_gap: crate::whole_line_gap(m.line_gap * size),
                underline_offset: m.underline_offset * size,
                underline_thickness: m.underline_thickness * size,
                strikeout_offset: m.strikeout_offset * size,
                strikeout_thickness: m.strikeout_thickness * size,
            },
            // no font at all: the fixed system's proportions
            None => FontInfo {
                size,
                ch: 0.5 * size,
                x_height: 0.5 * size,
                ascent: (0.8 * size).round(),
                descent: (0.2 * size).round(),
                line_gap: 0.0,
                underline_offset: 0.1 * size,
                underline_thickness: 0.05 * size,
                strikeout_offset: 0.3 * size,
                strikeout_thickness: 0.05 * size,
            },
        };
        self.fonts.insert(key, info);
        info
    }

    /// An inline box's (or the strut's) extent above and below the baseline: its font's
    /// ascent and descent with half the leading on each side (CSS 2.1 10.8.1). An odd or broken
    /// half goes below, as in browsers, so the baseline stands on a whole pixel of its line.
    pub(crate) fn line_parts(&mut self, style: &Arc<ComputedValues>) -> (f32, f32) {
        let font = self.font_info(style);
        let line_height = match style.line_height {
            ComputedLineHeight::Normal => font.ascent + font.descent + font.line_gap,
            ComputedLineHeight::Number(n) => lhtml_css::clamp_length(n * style.font_size),
            ComputedLineHeight::Px(px) => px,
        };
        let half_leading = (line_height - (font.ascent + font.descent)) / 2.0;
        let above = font.ascent + half_leading.floor();
        (above, line_height - above)
    }

    /// A text box's segments, shaped once per layout run.
    fn segments(&mut self, id: BoxId, block: &ComputedValues, bidi: Option<&ParagraphLevels>) -> Rc<Vec<Segment>> {
        if let Some((segments, truncated)) = self.segments.get(&id) {
            // The measurement that shaped this prefix may have been discarded.
            self.budget.truncated |= *truncated;
            return segments.clone();
        }
        let (segments, truncated) = self.shape_segments(id, block, &self.tree.get(id).style, bidi);
        self.segments.insert(id, (segments.clone(), truncated));
        segments
    }

    fn shape_segments(
        &mut self,
        id: BoxId,
        block: &ComputedValues,
        style: &Arc<ComputedValues>,
        bidi: Option<&ParagraphLevels>,
    ) -> (Rc<Vec<Segment>>, bool) {
        let tree = self.tree;
        let text = text_of(tree, id);
        let levels = bidi.map_or(&[][..], |bidi| &bidi.levels[bidi.starts[&id]..]);
        let normal = &tree.get(id).style;
        let query = font_query(style);
        let size = self.font_info(style).size;
        let scripts = script_runs(text);
        // preserved spaces at a line's end hang except under break-spaces and pre
        let hangs = hangs_at_line_end(style);
        let (ends, subdivisions) = segment_ends(text, style, normal);
        let break_spaces = style.white_space == WhiteSpace::BreakSpaces;
        let mut after_space = false;
        let mut joined = self.joined.remove(&id).unwrap_or_default();
        let mut segments = Vec::with_capacity(ends.len());
        let mut start = 0;
        let mut tab_run = None;
        let mut hyphens = HashMap::new();
        for end in ends {
            let slice = &text[start..end];
            let run = if slice == "\t" {
                // The inline supplies tab-size, but its unit space comes from
                // the block container, including letter and word spacing.
                tab_run
                    .get_or_insert_with(|| {
                        let font = font_query(block);
                        let metrics = self.text.match_font(&font).and_then(|id| self.text.metrics(id));
                        let mut space = shape_segment(
                            self.text,
                            (" ", &[]),
                            (0..1, Direction::Ltr),
                            &script_runs(" "),
                            block,
                            &font,
                            crate::used_font_size(block, metrics),
                            [""; 2],
                        );
                        space.width = match style.tab_size {
                            TabSize::Spaces(n) => lhtml_css::clamp_length(n * space.width).max(0.),
                            TabSize::Length(px) => px,
                        };
                        if let Some(glyph) = space.glyphs.first_mut() {
                            glyph.advance = space.width;
                        }
                        space
                    })
                    .clone()
            } else if let Some(run) = joined.runs.remove(&start) {
                run
            } else {
                let context = context_of(text, &(start..end), &joined.context);
                shape_segment(
                    self.text,
                    (text, levels),
                    (start..end, Direction::Ltr),
                    &scripts,
                    style,
                    &query,
                    size,
                    context,
                )
            };
            let kept = slice.trim_end_matches(hanging_space).len();
            let trailing = if hangs {
                run.glyphs
                    .iter()
                    .filter(|g| g.cluster as usize >= kept)
                    .map(|g| g.advance)
                    .sum()
            } else {
                0.0
            };
            let mut whole = TextPiece {
                before: 0.,
                start,
                end,
                width: run.width,
                trailing,
                glyphs: run.glyphs,
                regular: !slice.starts_with([' ', '\t']) || style.line_break == LineBreak::Anywhere || after_space,
            };
            after_space = break_spaces && ends_in_preserved_space(slice);
            let first = subdivisions.partition_point(|&(offset, _)| offset <= start);
            // Anywhere also allows breaks within preserved whitespace.
            let limit = if hangs && (style.line_break != LineBreak::Anywhere || collapses_spaces(style.white_space)) {
                start + kept
            } else {
                end
            };
            let last = subdivisions[first..].partition_point(|&(offset, _)| offset < limit);
            let mut parts = split_at_breaks(&whole, &subdivisions[first..first + last], text, hangs, |range| {
                let context = context_of(text, &range, &joined.context);
                shape_segment(
                    self.text,
                    (text, levels),
                    (range, Direction::Ltr),
                    &scripts,
                    style,
                    &query,
                    size,
                    context,
                )
            });
            if let Some(bidi) = bidi.filter(|b| !b.tracking.before.is_empty()) {
                whole.track(text, style, bidi, id);
                for part in &mut parts {
                    part.track(text, style, bidi, id);
                }
            }
            let hyphen = (wraps(style) && shows_hyphen(style) && slice.ends_with(SOFT_HYPHEN)).then(|| {
                let font = whole.glyphs.last().map(|g| g.font);
                hyphens
                    .entry(font)
                    .or_insert_with(|| Rc::new(shape_hyphen(self.text, style, &query, size, font)))
                    .clone()
            });
            if !self.budget.cache(
                whole.glyphs.len()
                    + parts.iter().map(|p| p.glyphs.len()).sum::<usize>()
                    + hyphen.as_ref().map_or(0, |h| h.run.glyphs.len()),
            ) {
                break;
            }
            segments.push(Segment {
                whole,
                parts,
                hyphen,
                hyphen_fit: 0.,
            });
            start = end;
        }
        let mut next_width = None;
        for segment in segments.iter_mut().rev() {
            if let Some((hyphen, width)) = segment.hyphen.as_ref().zip(next_width) {
                segment.hyphen_fit = hyphen.run.width.min(width);
            }
            next_width = segment
                .whole
                .regular
                .then_some(segment.whole.fit() + segment.hyphen_fit);
        }
        (Rc::new(segments), start < text.len())
    }

    fn first_line_fonts(
        &mut self,
        root: BoxId,
        first: &Arc<ComputedValues>,
        items: &[Item],
        bidi: &ParagraphLevels,
    ) -> Option<Rc<FirstLineFonts>> {
        if let Some(cached) = self.first_line_fonts.get(&root) {
            return Some(cached.clone());
        }
        let tree = self.tree;
        let block = &tree.get(root).style;
        let strut = Arc::new(block.with_first_line_font(block, first, false)?);
        let mut fonts = FirstLineFonts::default();
        fonts.styles.insert(root, strut.clone());
        // CSS Pseudo 4 §2.1. The first line's inherited font takes part in
        // shaping and wrapping, through the inline boxes that begin on it.
        let mut stack = vec![(block, strut.clone())];
        for item in items {
            let id = match *item {
                Item::Start(id) | Item::Text(id, _) => id,
                Item::End(_) => {
                    stack.pop();
                    continue;
                }
                Item::Break(_) => break,
                _ => continue,
            };
            let (parent, inherited) = stack.last().unwrap();
            let normal = &tree.get(id).style;
            let inline = matches!(*item, Item::Start(_));
            let styled = normal.with_first_line_font(parent, inherited, inline).map(Arc::new);
            if inline {
                stack.push((normal, styled.as_ref().unwrap_or(normal).clone()));
            }
            if let Some(style) = styled {
                if !inline {
                    let (segments, truncated) = self.shape_segments(id, &strut, &style, Some(bidi));
                    if truncated && segments.len() != self.segments[&id].0.len() {
                        self.budget.truncated = true;
                        continue;
                    }
                    fonts.segments.insert(id, segments);
                }
                fonts.styles.insert(id, style);
            }
        }
        let fonts = Rc::new(fonts);
        self.first_line_fonts.insert(root, fonts.clone());
        Some(fonts)
    }

    // Use the same start edge for breaking, intrinsic measurement and
    // positioning. A non-empty inline edge prevents punctuation hanging.
    fn indents(
        &mut self,
        style: &ComputedValues,
        items: &[Item],
        basis: Option<f32>,
        bidi: Option<&ParagraphLevels>,
    ) -> (f32, f32, f32) {
        use icu_properties::{CodePointMapData, props::GeneralCategory as G};
        // CSS Text 3 §8.1: each-line repeats the first indent after forced breaks only.
        let indent = style.text_indent;
        let mut first = indent.resolve(basis, true);
        let rest = indent.resolve(basis, false);
        let forced = if indent.each_line { first } else { rest };
        if style.hanging_punctuation.first {
            for item in items {
                match *item {
                    Item::Placeholder(_) | Item::Float(_) => continue,
                    Item::Start(id) if inline_edges(self.tree.get(id), basis.unwrap_or(0.)).0 == 0. => continue,
                    Item::Text(id, _) => {
                        let Some(c) = text_of(self.tree, id).chars().next() else {
                            continue;
                        };
                        let opening = matches!(
                            CodePointMapData::<G>::new().get(c),
                            G::OpenPunctuation | G::InitialPunctuation | G::FinalPunctuation
                        ) || matches!(c, '"' | '\'' | '\u{3000}');
                        if opening && let Some(segment) = self.segments(id, style, bidi).first() {
                            first -= segment
                                .whole
                                .glyphs
                                .iter()
                                .filter(|g| g.cluster == 0)
                                .map(|g| g.advance)
                                .sum::<f32>();
                        }
                    }
                    _ => {}
                }
                break;
            }
        }
        (first, forced, rest)
    }

    /// Shape the reading as one run, independently of the base's
    /// decorations and shaping direction.
    fn ruby_text(&mut self, reading: BoxId) -> TextFragment {
        let b = self.tree.get(reading);
        let text = text_of(self.tree, reading);
        let size = self.font_info(&b.style).size;
        let mut run = self.text.shape(&ShapeRequest {
            text,
            font: &font_query(&b.style),
            size,
            direction: if b.style.direction == CssDirection::Rtl {
                Direction::Rtl
            } else {
                Direction::Ltr
            },
            script: None,
            language: b.style.language.as_deref(),
            features: &[],
            letter_spacing: b.style.letter_spacing,
            context: [""; 2],
            size_adjust: crate::size_adjust(&b.style),
        });
        // The reading has no following cell. Center its ink on the base
        // without counting a gap beyond its final letter.
        if b.style.letter_spacing != 0.
            && let Some(g) = run.glyphs.iter_mut().rfind(|g| g.advance != 0.)
            && !lhtml_text::unicode::suppress_tracking(text, g.cluster as usize..text.len())
        {
            g.advance -= b.style.letter_spacing;
            run.width -= b.style.letter_spacing;
        }
        TextFragment {
            node: b.node,
            style: b.style.clone(),
            rect: Rect::new(0., 0., run.width, run.ascent + run.descent),
            baseline: run.ascent,
            font_size: size,
            text: text.to_owned(),
            glyphs: run.glyphs,
            emphasis: None,
        }
    }

    fn measure_ruby(&mut self, readings: &[BoxId]) -> Ruby {
        let mut ruby = Ruby::default();
        for &id in readings {
            let rt = self.ruby_text(id);
            ruby.width = ruby.width.max(rt.rect.width);
            ruby.extent[rt.style.ruby_under as usize] += rt.rect.height;
            ruby.levels.push(rt);
        }
        ruby
    }

    /// Break greedily at allowed opportunities, using each completed line's
    /// actual height to find the available width beside floats on the next.
    pub(crate) fn inline_content(&mut self, id: BoxId, cb: ContainingBlock) -> Vec<LineFragment> {
        let style = &self.tree.get(id).style;
        let balanced = style.text_wrap_balance && style.text_wrap_mode;
        let together = text_fit::all_together(style);
        if !balanced && !together {
            return self.fitted_lines(id, cb, &[]);
        }
        // Every attempt places the floats anew, but they are laid out once.
        let mut kept = self.measure_line_floats(id, cb);
        if together {
            kept.extend(self.measure_atomics(id, cb));
        }
        let lines = if balanced {
            self.balanced_lines(id, cb)
        } else {
            self.fitted_lines(id, cb, &[])
        };
        for id in kept {
            self.float_layouts.remove(&id);
        }
        lines
    }

    fn balanced_lines(&mut self, id: BoxId, cb: ContainingBlock) -> Vec<LineFragment> {
        let style = &self.tree.get(id).style;
        let placed = self.floats.len();
        let clamp = self.clamp_for(id, style);
        if clamp.is_some_and(|(n, ..)| n >= crate::flow::CLAMP_PROBE / 2) {
            // A `line-clamp: auto` container is choosing its clamp: balance once it has.
            self.balance_deferred = true;
            return self.fitted_lines(id, cb, &[]);
        }
        // css-text-4 §6.1 `balance`, after the clamp (css-overflow-4 §4.3): the
        // narrowest wrap width that keeps the kept lines' content on as many lines,
        // with room for the marker. Floats narrow the lines beside them first. A forced break
        // starts a group of lines with a wrap width of its own.
        let budget = self.budget.clone();
        let mut marker_style = style.clone();
        if let Some((_, owner, _)) = clamp.filter(|&(_, owner, _)| owner != id) {
            Arc::make_mut(&mut marker_style).block_ellipsis = self.tree.get(owner).style.block_ellipsis.clone();
        }
        let reference = self.inline_lines(id, cb, &[], false, &text_fit::Pass::Off);
        let lines_wanted = reference.iter().filter(|l| !is_placeholder_line(l)).count();
        let kept = clamp.map_or(lines_wanted, |(n, ..)| lines_wanted.min(n as usize));
        let groups: Vec<_> = reference
            .split_inclusive(|l| l.forced_break)
            .map(|group| group.iter().filter(|l| !is_placeholder_line(l)).count())
            .collect();
        let content = |cx: &mut Self, mut lines: Vec<LineFragment>, squeeze: &[f32]| {
            let count = lines.iter().filter(|l| !is_placeholder_line(l)).count();
            if let Some((n, _, follows)) = clamp
                && (count > n as usize || (count == n as usize && follows))
                && let kept = lines
                    .iter()
                    .filter(|l| !is_placeholder_line(l))
                    .take(n.saturating_sub(1) as usize)
                && let group = kept.filter(|l| l.forced_break).count()
                && let Some(last) = lines
                    .iter_mut()
                    .filter(|l| !is_placeholder_line(l))
                    .nth((n as usize).saturating_sub(1))
            {
                let direction = last.direction;
                let width = cb.width - squeeze.get(group).copied().unwrap_or(0.);
                cx.clamp_marker(last, width, &marker_style, direction);
                // the marker, at the line's end, is no content that a wrap could keep
                if marker_style.block_ellipsis.as_deref().is_some_and(|m| !m.is_empty()) {
                    last.children.pop();
                }
            }
            // An added line may push out one that is empty: its content is not missed.
            (clamp.is_some() || count <= lines_wanted).then(|| kept_content(&lines, kept))
        };
        // Balancing never breaks inside a word that greedy wrapping kept whole.
        let narrowest = if effective_overflow_wrap(style) == OverflowWrap::Normal {
            0.
        } else {
            widest_word(&reference)
        };
        let target = content(self, reference, &[]);
        let mut squeeze = vec![0.; groups.len()];
        for group in (0..groups.len()).filter(|&i| groups[i] > 1 && kept <= MAX_BALANCED_LINES) {
            let (mut fits, mut over) = (0., (cb.width - narrowest).max(0.) + 0.01);
            while over - fits > 0.25 {
                let mid = (fits + over) / 2.;
                squeeze[group] = mid;
                self.floats.truncate(placed);
                let lines = self.inline_lines(id, cb, &squeeze, false, &text_fit::Pass::Off);
                if content(self, lines, &squeeze) == target {
                    fits = mid;
                } else {
                    over = mid;
                }
            }
            squeeze[group] = fits;
        }
        self.budget = budget;
        self.floats.truncate(placed);
        self.fitted_lines(id, cb, &squeeze)
    }

    /// `squeeze` is what is withheld from the wrap width in each group of lines that a forced
    /// break ends, to balance it. `fit` is what `text-fit` does to a line once it is broken.
    fn inline_lines(
        &mut self,
        id: BoxId,
        cb: ContainingBlock,
        squeeze: &[f32],
        clamp: bool,
        fit: &text_fit::Pass<'_>,
    ) -> Vec<LineFragment> {
        let tree = self.tree;
        let (items, ruby) = inline_items(tree, id);
        let block_style = &tree.get(id).style;
        let bidi = ParagraphLevels::new(tree, id, &items);
        self.join_texts(id, &items, &ruby, Some(&bidi));
        // Shape in document order, including when a font is first seen in a later span.
        for item in &items {
            if let Item::Text(b, _) = item {
                self.segments(*b, block_style, Some(&bidi));
            }
        }
        let continuations = self.word_continuations(&items, cb.width, None);
        let mut first_line = tree.first_lines.get(&id);
        let first_fonts = first_line.and_then(|first| self.first_line_fonts(id, first, &items, &bidi));
        let first_continuations = first_fonts
            .as_deref()
            .map(|fonts| self.word_continuations(&items, cb.width, Some(fonts)));
        let continuations_for = |line: &LineSpec| {
            if line.first_fonts.is_some() {
                first_continuations.as_ref().unwrap()
            } else {
                &continuations
            }
        };
        let floating = items.iter().any(|item| matches!(item, Item::Float(_)));
        let strut = if self.floats.is_empty() && !floating {
            0.0
        } else {
            let (above, below) = self.line_parts(block_style);
            above + below
        };
        let mut atomics = Vec::new();
        let mut open = Vec::new();
        let mut lines = Vec::new();
        let new_line = |y: f32, group: usize| LineSpec {
            squeeze: squeeze.get(group).copied().unwrap_or(0.),
            ..LineSpec::new(y, cb.width, strut)
        };
        let mut line = new_line(0., 0);
        let mut group = 0;
        line.first_fonts = first_fonts;
        if line.first_fonts.is_some() && (floating || !self.floats.is_empty()) {
            let (above, below) = self.line_parts(line.style(tree, id));
            line.band.height = above + below;
        }
        let (first_indent, forced_indent, rest_indent) = self.indents(block_style, &items, Some(cb.width), Some(&bidi));
        line.indent = first_indent;
        line.width = line.indent;
        if block_style.hanging_punctuation.first {
            line.hang = block_style.text_indent.resolve(Some(cb.width), true) - first_indent;
        }
        // P2/P3 apply once per hard-break-delimited paragraph, including
        // when its first strong character is beyond the first soft wrap.
        let mut paragraphs = items.split(|i| matches!(i, Item::Break(b) if ends_paragraph(tree, *b)));
        let mut paragraph_direction = block_style.direction;
        let mut next_direction = || {
            if block_style.unicode_bidi == UnicodeBidi::Plaintext {
                let strong = strong_direction(tree, paragraphs.next().unwrap_or_default());
                paragraph_direction = strong.unwrap_or(paragraph_direction);
            }
            paragraph_direction
        };
        // Each float comes before the line with this index.
        let placed = self.floats.len();
        let mut line_floats: Vec<(usize, BoxFragment)> = Vec::new();
        let mut line_offsets = Vec::new();
        let mut readings = HashMap::new();
        let mut direction = next_direction();
        let mut clamp_direction = direction;
        let mut remaining = if clamp { self.clamp_limit(id, block_style) } else { None };
        let mut finish = |cx: &mut Self, spec: &mut LineSpec, atomics: &mut Vec<Option<BoxFragment>>| {
            spec.settle_floats(cx, cb);
            line_floats.extend(spec.beside.drain(..).map(|b| (lines.len(), b)));
            // CSS 2.2 §9.4.2. Preserve the static positions and their inline
            // containing blocks even when there is no in-flow line box.
            let empty = !spec.has_content
                && !spec
                    .pieces
                    .iter()
                    .any(|p| matches!(p,Piece::Placeholder(id) if tree.get(*id).is_outside_marker()))
                && spec.forced.is_none()
                && !spec.pieces.iter().any(|p| decorated_edge(p, tree, cb.width));
            if empty && !spec.pieces.iter().any(|p| matches!(p, Piece::Placeholder(_))) {
                open = carried_over(&open, spec);
                *spec = LineSpec {
                    first_fonts: spec.first_fonts.take(),
                    ..new_line(spec.band.y, group)
                };
                return true;
            }
            let openings = if spec.forced.is_none() {
                spec.take_openings(tree, cb.width)
            } else {
                (Vec::new(), 0.)
            };
            if !spec.reserve(&mut cx.budget, tree, &open) {
                return false;
            }
            if !empty {
                cx.fit_line(fit, (id, cb.width, &bidi), spec, &open, atomics);
            }
            spec.first_align = first_line.map(|s| s.vertical_align);
            let line_style = spec.style(tree, id);
            let mut directed;
            let line_style = if direction != line_style.direction {
                directed = line_style.clone();
                Arc::make_mut(&mut directed).direction = direction;
                &directed
            } else {
                line_style
            };
            if !empty && let Some(n) = &mut remaining {
                *n -= 1;
                if *n == 0 {
                    clamp_direction = direction;
                }
            }
            if spec.forced.is_some_and(|b| ends_paragraph(tree, b)) {
                direction = next_direction();
            }
            let (mut fragment, offsets) = cx.build_line(
                &bidi,
                line_style,
                spec,
                &mut open,
                atomics,
                cb.width,
                first_line.filter(|s| !s.inherits_color).map(|s| s.color),
                remaining == Some(0) && !empty,
            );
            if !empty && let Some(style) = first_line.take() {
                // Apply paint properties only to the actual first line, after
                // wrapping. Preserve descendant colors and shaped advances.
                let mut start = f32::INFINITY;
                let mut end = f32::NEG_INFINITY;
                for child in fragment.children.iter() {
                    if let Fragment::Text(text) = child {
                        start = start.min(text.rect.x);
                        end = end.max(text.rect.right());
                    }
                }
                if start < end
                    && style.background_color != lhtml_css::Color::Rgba(lhtml_css::Rgba::TRANSPARENT)
                    && cx.budget.take(1, 0)
                {
                    let font = cx.font_info(line_style);
                    fragment.children.insert(
                        0,
                        Fragment::Box(BoxFragment {
                            kind: FragmentKind::Inline,
                            node: None,
                            style: style.clone(),
                            content: Rect::new(
                                start,
                                fragment.baseline - font.ascent,
                                end - start,
                                font.ascent + font.descent,
                            ),
                            padding: Default::default(),
                            border: Default::default(),
                            margin: Default::default(),
                            children: Default::default(),
                            image: None,
                            scrollable_overflow: None,
                            scroll_offset: (0., 0.),
                            scroll_origin: (0., 0.),
                            border_gap: None,
                            flex_baselines: [None; 2],
                        }),
                    );
                }
            }
            if !Arc::ptr_eq(line_style, spec.style(tree, id)) {
                // The copy goes with this line, and another style can get its address.
                cx.fonts.remove(&(Arc::as_ptr(line_style) as usize));
            }
            for (mut b, offset) in spec.below.drain(..) {
                let line = Rect::new(0., fragment.rect.bottom(), cb.width, 0.);
                cx.floats.place_beside(&mut b, line, None);
                b.content = b.content.translate(offset.x, offset.y);
                line_floats.push((lines.len() + 1, b));
            }
            if let Some(id) = spec.forced {
                // A clearing br advances the next line below matching
                // floats, including when it is alone on the line.
                let floor = cx.floats.clear(tree.get(id).style.clear);
                let height = fragment.rect.height;
                fragment.rect.height = height.max(floor - fragment.rect.y);
                fragment.cleared = fragment.rect.height - height;
            }
            if empty {
                fragment.rect.height = 0.0;
                fragment.cleared = 0.0;
                fragment.baseline = 0.0;
            }
            // Attach after bidi and clamping. A reading has no independent
            // advance or bidi level and must follow its base if reordered.
            for (base, reading) in spec.ruby.drain() {
                if let Some(node) = tree.get(base).node {
                    readings.insert(node, reading);
                }
            }
            let forced = spec.forced.is_some();
            group += usize::from(forced);
            let first_fonts = empty.then(|| spec.first_fonts.take()).flatten();
            *spec = LineSpec {
                first_fonts,
                ..new_line(fragment.rect.bottom(), group)
            };
            (spec.pieces, spec.width) = openings;
            spec.indent = if forced { forced_indent } else { rest_indent };
            spec.width += spec.indent;
            atomics.clear();
            line_offsets.push(offsets);
            lines.push(fragment);
            true
        };
        let mut autospace = Autospace::default();
        let mut relative: Vec<(BoxId, Point)> = Vec::new();
        for (item_index, &item) in items.iter().enumerate() {
            if matches!(item, Item::Atomic { .. } | Item::Break(_)) {
                autospace = Autospace::default();
            }
            match item {
                Item::Start(b) => {
                    let edge = inline_edges(tree.get(b), cb.width).0;
                    // Break before a box that must not wrap if the rest of the line is too
                    // short for it. On a fresh line its own break points are the last resort.
                    if tree.get(b).style.avoid_wrap_inside
                        && line.has_content
                        && let after = item_index + 1
                        && let Some((before, width)) = avoided_width(
                            self,
                            &items[after..],
                            &continuations_for(&line)[after..],
                            b,
                            cb.width,
                            &bidi,
                            &line,
                        )
                        && !line.fits(edge + width)
                    {
                        if before == Boundary::Hyphen {
                            line.end_with_hyphen(self);
                        }
                        if !finish(self, &mut line, &mut atomics) {
                            return lines;
                        }
                    }
                    line.pieces.push(Piece::Start(b));
                    line.width += edge;
                    let style = &tree.get(b).style;
                    if floating && style.position == lhtml_css::properties::Position::Relative {
                        let (dx, dy) = crate::positioned::relative_offset(style, cb, block_style.direction);
                        let outer = relative.last().map_or(Point::default(), |r| r.1);
                        relative.push((
                            b,
                            Point {
                                x: outer.x + dx,
                                y: outer.y + dy,
                            },
                        ));
                    }
                }
                Item::End(b) => {
                    line.pieces.push(Piece::End(b));
                    relative.pop_if(|r| r.0 == b);
                    let edge = inline_edges(tree.get(b), cb.width).1;
                    line.width += edge;
                    // CSS Text §4.1.3: preserved spaces still end the line (and hang)
                    // when only an end tag without padding, border or margin follows.
                    if edge != 0.0 {
                        line.trailing = 0.0;
                    }
                }
                Item::Break(b) => {
                    line.start(self, 0., 0.);
                    line.forced = Some(b);
                    if !finish(self, &mut line, &mut atomics) {
                        return lines;
                    }
                }
                Item::Placeholder(b) => line.pieces.push(Piece::Placeholder(b)),
                Item::Float(b) => {
                    line.pending
                        .push((b, relative.last().map_or(Point::default(), |r| r.1)));
                    if !line.has_content {
                        line.settle_floats(self, cb);
                    }
                }
                Item::Atomic { id: b, wrap_before } => {
                    if !self.budget.take(1, 0) {
                        return lines;
                    }
                    let measured = self.float_layouts.get(&b).cloned();
                    let fragment = measured.unwrap_or_else(|| self.atomic(b, cb));
                    let margin = fragment.margin_box();
                    let gap = bidi.atomic_gap(b);
                    let advance = gap + margin.width;
                    let next = continuations_for(&line)[item_index];
                    let advance = advance + next.at(line.width + advance);
                    if wrap_before {
                        line.settle_floats(self, cb);
                    }
                    if wrap_before && line.has_content && !line.fits(advance) && !finish(self, &mut line, &mut atomics)
                    {
                        return lines;
                    }
                    line.start(self, advance - gap, margin.height);
                    line.add_gap(gap);
                    line.pieces.push(Piece::Atomic(atomics.len(), b));
                    atomics.push(Some(fragment));
                    line.has_content = true;
                    line.width += margin.width;
                    line.trailing = 0.0;
                }
                Item::Text(b, before) => {
                    let wrap = wraps(&tree.get(b).style);
                    let normal = self.segments[&b].0.clone();
                    let styled = line.segments(self, b).clone();
                    let segments_for = |line: &LineSpec| if line.first_fonts.is_some() { &styled } else { &normal };
                    if let Some(ids) = ruby.get(&b) {
                        let rt = self.measure_ruby(ids);
                        if rt
                            .levels
                            .iter()
                            .any(|r| !self.budget.take_node(r.node, 1) || !self.budget.take(1, r.glyphs.len()))
                        {
                            return lines;
                        }
                        let base_width = |segments: &[Segment]| {
                            let before = segments.first().map_or(0., |s| s.whole.before);
                            let base = segments.iter().map(|s| s.whole.width + s.whole.before).sum::<f32>() - before;
                            (before, base)
                        };
                        let (before_gap, base) = base_width(segments_for(&line));
                        let gap = autospace.before(text_of(tree, b), line.style(tree, b));
                        if before != Boundary::None {
                            line.settle_floats(self, cb);
                        }
                        let width = before_gap + gap + base.max(rt.width);
                        let next = continuations_for(&line)[item_index];
                        if line.has_content
                            && before != Boundary::None
                            && !line.fits(width + next.at(line.width + width))
                        {
                            if before == Boundary::Hyphen {
                                line.end_with_hyphen(self);
                            }
                            if !finish(self, &mut line, &mut atomics) {
                                return lines;
                            }
                        }
                        let segments = segments_for(&line);
                        let (_, base) = base_width(segments);
                        let width = base.max(rt.width);
                        line.start(self, width, 0.);
                        let gap = if line.has_content { gap } else { 0. };
                        line.width += gap + width - base;
                        for (segment, s) in segments.iter().enumerate() {
                            line.add_text(
                                Piece::Text {
                                    id: b,
                                    segment,
                                    part: None,
                                    gap: if segment == 0 { gap } else { 0. },
                                },
                                &s.whole,
                            );
                        }
                        line.ruby.insert(b, rt);
                        continue;
                    }
                    for i in 0..normal.len() {
                        let ch = self.font_info(line.style(tree, b)).ch;
                        let segment = &segments_for(&line)[i];
                        let may_break = if i == 0 {
                            before.ordinary()
                        } else {
                            wrap && segment.whole.regular
                        };
                        if may_break && !line.pending.is_empty() {
                            line.settle_floats(self, cb);
                        }
                        let segment = &segments_for(&line)[i];
                        let whole = segment.whole.at(
                            text_of(tree, b),
                            line.width + if line.has_content { segment.whole.before } else { 0. },
                            ch,
                        );
                        let gap = autospace.before(&text_of(tree, b)[whole.start..whole.end], line.style(tree, b));
                        let width = whole.fit() + gap;
                        let continuation = |line: &LineSpec, ch: f32| {
                            let next = continuations_for(line)[item_index];
                            if i + 1 == normal.len() {
                                next
                            } else if i == 0 && !wrap {
                                let segments = segments_for(line);
                                unwrapped_rest(text_of(tree, b), segments, next, ch).after(segments[0].whole.trailing)
                            } else {
                                Continuation::default()
                            }
                        };
                        let next = continuation(&line, ch);
                        let tail = next.at(line.width + width);
                        let after_hyphen = if i == 0 {
                            before == Boundary::Hyphen
                        } else {
                            segments_for(&line)[i - 1].hyphen.is_some()
                        };
                        let fit_width = if may_break
                            && !after_hyphen
                            && segment.hyphen.is_some()
                            && line.style(tree, b).word_break == WordBreak::AutoPhrase
                        {
                            width + unhyphenated_tail(&segments_for(&line)[i..], continuations_for(&line)[item_index])
                        } else {
                            width + segment.hyphen_fit + next.hyphen_fit + tail
                        };
                        let has_regular_break = segment.parts.iter().skip(1).any(|part| part.regular);
                        // Only hanging spaces add nothing: they stay at the end of
                        // a line that already overflows instead of wrapping alone.
                        let ordinary_overflow =
                            may_break && !has_regular_break && fit_width > 0. && !line.fits(fit_width);
                        let emergency_overflow = i == 0
                            && matches!(before, Boundary::Emergency(_))
                            && segment.parts.is_empty()
                            && !line.fits(width);
                        if line.has_content && (ordinary_overflow || emergency_overflow) {
                            if ordinary_overflow && after_hyphen {
                                line.end_with_hyphen(self);
                            }
                            if !finish(self, &mut line, &mut atomics) {
                                return lines;
                            }
                        }
                        let segment = &segments_for(&line)[i];
                        let ch = self.font_info(line.style(tree, b)).ch;
                        let whole = segment.whole.at(
                            text_of(tree, b),
                            line.width + if line.has_content { segment.whole.before } else { 0. },
                            ch,
                        );
                        let width = whole.fit() + gap;
                        let next = continuation(&line, ch);
                        let tail = next.at(line.width + width);
                        let first = segment.parts.first().map_or(
                            whole.fit() + tail + segment.hyphen_fit + next.hyphen_fit - whole.before,
                            |p| p.width - p.trailing,
                        );
                        // CSS 2.2 §9.5: the line moves below a float if no content fits beside it.
                        // Text that does not wrap overflows its line anyway: its start is content.
                        let first = match whole.glyphs.first() {
                            Some(glyph) if !wrap => first.min(glyph.advance),
                            _ => first,
                        };
                        line.start(self, first, 0.);
                        let piece = |part, gap| Piece::Text {
                            id: b,
                            segment: i,
                            part,
                            gap,
                        };
                        // A waiting float gets its place where the segment could break first.
                        let floats_wait = has_regular_break && !line.pending.is_empty();
                        if segment.parts.is_empty()
                            || !floats_wait
                                && line.fits(width + tail - if line.has_content { 0. } else { whole.before + gap })
                        {
                            let whole = segment.whole.at(
                                text_of(tree, b),
                                line.width + if line.has_content { segment.whole.before } else { 0. },
                                ch,
                            );
                            let gap = if line.has_content { gap } else { 0. };
                            line.width += gap;
                            line.add_text(piece(None, gap), &whole);
                            continue;
                        }
                        let mut index = 0;
                        for group in regular_groups(&segment.parts) {
                            let group = &segments_for(&line)[i].parts[index..index + group.len()];
                            let count = group.len();
                            let width =
                                group.iter().map(|p| p.before + p.width).sum::<f32>() - group[group.len() - 1].trailing;
                            let width = if index + group.len() == segment.parts.len() {
                                width + continuation(&line, ch).at(line.width + width)
                            } else {
                                width
                            };
                            if index != 0 {
                                line.settle_floats(self, cb);
                            }
                            if (index != 0 || may_break) && line.has_content && !line.fits(width) {
                                if index == 0 && (i != 0 || before == Boundary::Hyphen) {
                                    line.end_with_hyphen(self);
                                }
                                if !finish(self, &mut line, &mut atomics) {
                                    return lines;
                                }
                                let segment = &segments_for(&line)[i].parts[index];
                                line.start(self, segment.width - segment.trailing, 0.);
                            }
                            for _ in 0..count {
                                let part = &segments_for(&line)[i].parts[index];
                                if line.has_content
                                    && !line.fits(part.fit())
                                    && (index != 0 || i == 0 && matches!(before, Boundary::Emergency(_)))
                                {
                                    if !finish(self, &mut line, &mut atomics) {
                                        return lines;
                                    }
                                    let part = &segments_for(&line)[i].parts[index];
                                    line.start(self, part.width - part.trailing, 0.);
                                }
                                let part = &segments_for(&line)[i].parts[index];
                                let gap = if index == 0 && line.has_content { gap } else { 0. };
                                line.width += gap;
                                line.add_text(piece(Some(index), gap), part);
                                index += 1;
                            }
                        }
                    }
                }
            }
        }
        if !line.pieces.is_empty() {
            line.final_line = true;
            finish(self, &mut line, &mut atomics);
        }
        line_floats.extend(line.beside.drain(..).map(|b| (lines.len(), b)));
        // UAX #9: the levels are the paragraph's (P2 to L1), the reordering is each line's (L2).
        if bidi.levels.iter().any(|&level| level != 0) {
            let mut continuation = false;
            for (line, offsets) in lines.iter_mut().zip(&line_offsets) {
                place_line(&mut line.children, offsets, &bidi, continuation);
                continuation = !line.forced_break;
            }
        }
        if clamp {
            // The floats past the clamp point go with their lines (css-overflow-4 §4).
            if let Some(cut) = self.line_clamp(id, &mut lines, cb.width, clamp_direction) {
                let kept = line_floats.iter().take_while(|(line, _)| *line < cut).count();
                line_floats.truncate(kept);
                self.floats.truncate(placed + kept);
                if line_floats.last().is_none_or(|(line, _)| line + 1 < cut) {
                    self.raise_marker_line(&mut lines, cb.width);
                }
            }
        }
        resolve_decoration_insets(&mut lines);
        for line in &mut lines {
            self.annotate(&mut line.children, &mut readings);
        }
        self.line_floats = line_floats;
        lines
    }

    /// css-overflow-4 #block-ellipsis: the block overflow ellipsis can displace everything else on
    /// its line, which then holds a strut and the ellipsis. Such a line stands as high as the
    /// ellipsis fits beside the floats, not where the displaced word would have had room.
    fn raise_marker_line(&self, lines: &mut [LineFragment], width: f32) {
        let Some(index) = lines.iter().rposition(|l| !is_placeholder_line(l)) else {
            return;
        };
        let top = lines[..index].last().map_or(0., |l| l.rect.bottom());
        let line = &mut lines[index];
        let mut leaves = Vec::new();
        inline_leaves(&mut line.children, 0., &mut leaves);
        let [(Fragment::Text(marker), _)] = leaves.as_mut_slice() else {
            return;
        };
        if marker.node.is_some() || line.rect.y <= top {
            return;
        }
        let (x, y, room) = self.floats.band(top, line.rect.height, width, marker.rect.width);
        if y < line.rect.y {
            let free = line.rect.width - marker.rect.width;
            if free > 0. {
                marker.rect.x *= ((room - marker.rect.width) / free).max(0.);
            }
            line.rect = Rect::new(x, y, room, line.rect.height);
        }
    }

    /// The lines of a block and the floats among them, in the order of their places.
    pub(crate) fn with_line_floats(&mut self, lines: Vec<LineFragment>) -> Vec<Fragment> {
        let mut floats = std::mem::take(&mut self.line_floats).into_iter().peekable();
        let mut out = Vec::with_capacity(lines.len() + floats.len());
        for (index, line) in lines.into_iter().enumerate() {
            while let Some((_, b)) = floats.next_if(|(at, _)| *at <= index) {
                out.push(Fragment::Box(b));
            }
            out.push(Fragment::Line(line));
        }
        out.extend(floats.map(|(_, b)| Fragment::Box(b)));
        out
    }

    /// Like an inline-block, a float has auto margins of zero, shrink-to-fit width and an
    /// independent formatting context.
    fn line_float(&mut self, id: BoxId, cb: ContainingBlock) -> BoxFragment {
        if let Some(b) = self.float_layouts.get(&id) {
            return b.clone();
        }
        let mut b = self.atomic(id, cb);
        if b.kind == FragmentKind::InlineBlock {
            b.kind = FragmentKind::Block;
        }
        b
    }

    /// Lays out the floats among a block's inline content and keeps them until it is balanced.
    fn measure_line_floats(&mut self, id: BoxId, cb: ContainingBlock) -> Vec<BoxId> {
        let mut measured = Vec::new();
        let mut pending = self.tree.get(id).children.clone();
        while let Some(child) = pending.pop() {
            let b = self.tree.get(child);
            if b.style.position.is_absolute() {
                continue;
            }
            if b.is_float() && self.tree.drop_caps.get(&id) != Some(&child) {
                let fragment = self.line_float(child, cb);
                self.float_layouts.insert(child, fragment);
                measured.push(child);
            } else if matches!(b.kind, BoxKind::Inline | BoxKind::InlinePart { .. }) {
                pending.extend(&b.children);
            }
        }
        measured
    }

    fn annotate(&mut self, children: &mut Vec<Fragment>, readings: &mut HashMap<lhtml_dom::NodeId, Ruby>) {
        let mut annotations = Vec::new();
        for child in children.iter_mut() {
            match child {
                Fragment::Text(t) => {
                    let mut extent = [0., 0.];
                    if let Some(ruby) = t.node.and_then(|node| readings.remove(&node)) {
                        let upright = t.upright_vertical();
                        // Line-over is on the right of every column, and `vertical_column`
                        // mirrors those of `vertical-rl` afterwards.
                        let mirrored = self.vertical_line && t.style.writing_mode == WritingMode::VerticalRl;
                        let downwards = self.vertical_line && t.style.writing_mode == WritingMode::VerticalLr;
                        for mut rt in ruby.levels {
                            // A mixed-orientation reading shares the base's
                            // inline axis even when its first glyph differs.
                            if rt.style.text_orientation == TextOrientation::Mixed && rt.upright_vertical() != upright {
                                Arc::make_mut(&mut rt.style).text_orientation = if upright {
                                    TextOrientation::Upright
                                } else {
                                    TextOrientation::Sideways
                                };
                            }
                            let under = rt.style.ruby_under;
                            let offset = &mut extent[under as usize];
                            rt.rect.x = t.rect.x + (t.rect.width - rt.rect.width) * 0.5;
                            rt.rect.y = if upright {
                                let right = if under {
                                    -rt.font_size - *offset
                                } else {
                                    t.font_size + *offset
                                };
                                if mirrored {
                                    t.rect.bottom() - rt.rect.height - right
                                } else {
                                    t.rect.y + right
                                }
                            } else if under != downwards {
                                t.rect.bottom() + *offset
                            } else {
                                t.rect.y - rt.rect.height - *offset
                            };
                            *offset += rt.rect.height;
                            rt.baseline += rt.rect.y;
                            annotations.push(Fragment::Text(rt));
                        }
                    }
                    t.emphasis = self.emphasis(t, extent);
                }
                Fragment::Box(b) if b.kind == FragmentKind::Inline && !b.children.is_empty() => {
                    self.annotate(Arc::make_mut(&mut b.children), readings);
                }
                _ => {}
            }
        }
        children.extend(annotations);
    }

    /// Shape once per fragment, after wrapping and bidi placement. A ligature's
    /// advance is shared between its constituent typographic characters.
    fn emphasis(&mut self, t: &TextFragment, ruby: [f32; 2]) -> Option<Box<TextFragment>> {
        let style = &t.style;
        let vertical = style.writing_mode != WritingMode::HorizontalTb;
        let mark = match &style.text_emphasis_style {
            EmphasisStyle::None => return None,
            // Bound repeated text even for pathological combining sequences.
            EmphasisStyle::Mark(s) => {
                let end = s.char_indices().nth(32).map_or(s.len(), |(index, _)| index);
                s[..end].graphemes(true).next()?
            }
            EmphasisStyle::Auto { open } => match (vertical, open) {
                (false, false) => "●",
                (false, true) => "○",
                (true, false) => "﹅",
                (true, true) => "﹆",
            },
        };
        let size = t.font_size * 0.5;
        let run = self.text.shape(&ShapeRequest {
            text: mark,
            font: &font_query(style),
            size,
            direction: Direction::Ltr,
            script: None,
            language: style.language.as_deref(),
            features: &[],
            letter_spacing: 0.,
            context: [""; 2],
            size_adjust: None,
        });
        if run.glyphs.is_empty() {
            return None;
        }
        let below = emphasis_below(style);
        let offset = ruby[below as usize];
        // Both coordinates are relative to the base's paint origin. In
        // upright text the inline baseline uses the actual mark ascent,
        // even for a face whose ascent + descent exceeds one em.
        let (dx, baseline) = if t.upright_vertical() {
            (
                if below { -size - offset } else { t.font_size + offset },
                run.ascent - (t.baseline - t.rect.y),
            )
        } else if below {
            (0., t.rect.bottom() - t.baseline + run.ascent + offset)
        } else {
            (0., t.rect.y - t.baseline - run.descent - offset)
        };
        let mut marks = TextFragment {
            emphasis: None,
            node: t.node,
            style: style.clone(),
            rect: Rect::new(dx, 0., t.rect.width, run.ascent + run.descent),
            baseline,
            font_size: size,
            text: String::new(),
            glyphs: Vec::new(),
        };
        let boundaries = grapheme_boundaries(&t.text);
        let mut cells = vec![None; boundaries.len()];
        for g in &t.glyphs {
            let index = boundaries.partition_point(|&b| b <= g.cluster as usize) - 1;
            let (x, width) = cells[index].get_or_insert((g.x, 0.));
            *x = x.min(g.x);
            *width += g.advance;
        }
        let mut clusters = cells
            .iter()
            .enumerate()
            .filter_map(|(i, cell)| cell.map(|c| (i, c)))
            .peekable();
        while let Some((i, (x, width))) = clusters.next() {
            let end = clusters.peek().map_or(boundaries.len() - 1, |(index, _)| *index);
            if end <= i {
                continue;
            }
            let step = width / (end - i) as f32;
            for (j, &byte) in boundaries[i..end].iter().enumerate() {
                if !takes_emphasis(t.text[byte..].chars().next()?) {
                    continue;
                }
                if !self.budget.take(0, run.glyphs.len()) {
                    return None;
                }
                // Tracking belongs between cells, outside the character's own advance.
                let offset = x + j as f32 * step + (step - run.width) * 0.5;
                let start = marks.text.len() as u32;
                marks.text.push_str(mark);
                marks.glyphs.extend(run.glyphs.iter().map(|g| ShapedGlyph {
                    x: offset + g.x,
                    cluster: start + g.cluster,
                    ..*g
                }));
            }
        }
        (!marks.glyphs.is_empty()).then(|| Box::new(marks))
    }

    /// `line-clamp` (css-overflow-4 §4), and `-webkit-line-clamp` under
    /// `-webkit-box-orient: vertical`: the lines after the Nth are dropped, so the
    /// block's height ends at the clamp, and the last kept line ends in an ellipsis.
    fn line_clamp(
        &mut self,
        id: BoxId,
        lines: &mut Vec<LineFragment>,
        width: f32,
        direction: CssDirection,
    ) -> Option<usize> {
        let style = &self.tree.get(id).style;
        let max = self.clamp_limit(id, style)?;
        let mut kept = 0;
        let cut = lines.iter().position(|l| {
            if is_placeholder_line(l) {
                return false;
            }
            kept += 1;
            kept > max
        })?;
        // out-of-flow boxes past the clamp still lay out and paint: only their
        // placeholder lines stay
        let mut index = 0;
        lines.retain(|l| {
            index += 1;
            index <= cut || is_placeholder_line(l)
        });
        if let Some(last) = lines.iter_mut().rev().find(|l| !is_placeholder_line(l)) {
            self.clamp_marker(last, width, style, direction);
        }
        let (kept, after) = lines.split_at_mut(cut);
        drop_orphans(kept.iter(), after.iter_mut());
        lines.retain(|l| l.rect.height > 0. || !l.children.is_empty());
        Some(cut)
    }

    pub(crate) fn clamp_marker(
        &mut self,
        last: &mut LineFragment,
        width: f32,
        style: &Arc<ComputedValues>,
        direction: CssDirection,
    ) {
        if let Some(marker) = style.block_ellipsis.as_deref().filter(|m| !m.is_empty()) {
            let mut depths = unnest(&mut last.children);
            // Alignment excludes collapsed and hanging spaces, but the source
            // runs still contain them. They must not advance the marker.
            for child in last.children.iter_mut().rev() {
                match child {
                    Fragment::Box(b) if b.kind == FragmentKind::Inline || b.style.position.is_absolute() => continue,
                    Fragment::Text(t) if hangs_at_line_end(&t.style) => {
                        let end = t.text.trim_end_matches(hanging_space).len();
                        t.text.truncate(end);
                        t.glyphs.retain(|g| (g.cluster as usize) < end);
                        if end == 0 {
                            continue;
                        }
                    }
                    _ => {}
                }
                break;
            }
            self.ellipsize_line(
                last,
                width.min(last.rect.right()),
                direction,
                Some((style.clone(), marker)),
                (style, "\u{2026}"),
                &mut depths,
            );
            renest(&mut last.children, &depths);
        }
    }

    /// What `t` shows when its line breaks after its last soft hyphen.
    fn hyphen(&mut self, t: &TextFragment) -> Hyphen {
        let size = self.font_info(&t.style).size;
        let font = t.glyphs.last().map(|g| g.font);
        shape_hyphen(self.text, &t.style, &font_query(&t.style), size, font)
    }

    fn shape_ellipsis<'a>(
        &mut self,
        style: &Arc<ComputedValues>,
        marker: &'a str,
        direction: CssDirection,
    ) -> (Cow<'a, str>, ShapedRun) {
        // CSS Overflow 4 §4.3 and §5.1: forced breaks in an overflow string
        // are collapsible segment breaks, regardless of white-space.
        let forced = ['\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'];
        let marker = if marker.contains(forced) {
            let mut normalized = String::with_capacity(marker.len());
            let mut chars = marker.chars().peekable();
            while let Some(c) = chars.next() {
                if forced.contains(&c) {
                    while normalized.ends_with([' ', '\t']) {
                        normalized.pop();
                    }
                    while chars
                        .next_if(|c| forced.contains(c) || matches!(c, ' ' | '\t'))
                        .is_some()
                    {}
                    if !removes_break(normalized.chars().next_back(), chars.peek().copied()) {
                        normalized.push(' ');
                    }
                } else {
                    normalized.push(c);
                }
            }
            Cow::Owned(normalized)
        } else {
            Cow::Borrowed(marker)
        };
        let size = self.font_info(style).size;
        let font = crate::font_query(style);
        let scripts = script_runs(&marker);
        // The marker is isolated in the line's direction (css-overflow-4 §5.1): its
        // bidi runs are shaped like inline text and drawn in visual order.
        let base = match direction {
            CssDirection::Rtl => Direction::Rtl,
            CssDirection::Ltr => Direction::Ltr,
        };
        let bidi = bidi_runs(&marker, Some(base));
        if bidi.iter().all(|r| r.level == 0) {
            let run = shape_segment(
                self.text,
                (&marker, &[]),
                (0..marker.len(), Direction::Ltr),
                &scripts,
                style,
                &font,
                size,
                [""; 2],
            );
            return (marker, run);
        }
        let levels: Vec<u8> = bidi.iter().map(|r| r.level).collect();
        let mut run = ShapedRun {
            glyphs: Vec::new(),
            width: 0.,
            ascent: 0.,
            descent: 0.,
            direction: Direction::Ltr,
        };
        for i in lhtml_text::unicode::reorder_line(&levels) {
            let piece = &bidi[i];
            let shaped = shape_segment(
                self.text,
                (&marker, &[]),
                (piece.range.clone(), piece.direction()),
                &scripts,
                style,
                &font,
                size,
                [""; 2],
            );
            run.glyphs.extend(shaped.glyphs.into_iter().map(|mut g| {
                g.x += run.width;
                g.cluster += piece.range.start as u32;
                g
            }));
            run.width += shaped.width;
            run.ascent = run.ascent.max(shaped.ascent);
            run.descent = run.descent.max(shaped.descent);
        }
        (marker, run)
    }

    /// `text-overflow: ellipsis` (css-overflow-3 §5.1) on a block whose inline overflow is
    /// clipped: each line passing the content box's end loses the glyphs and atomic inlines
    /// that would cross the ellipsis, which follows the last glyph kept in that text's
    /// style. The marker (`…` or a `<string>`) is styled by the block (css-overflow-3 §5.1).
    /// CSS Overflow 3 §5.1. The room reserved for the marker uses the
    /// block's font, including when the first formatted line has its own font.
    pub(crate) fn ellipsize(
        &mut self,
        lines: &mut [LineFragment],
        width: f32,
        block: &Arc<ComputedValues>,
        first_line: Option<&Arc<ComputedValues>>,
        marker: &str,
    ) {
        let mut first_marker = first_line.filter(|first| first.color != block.color).map(|first| {
            let mut style = block.clone();
            Arc::make_mut(&mut style).color = first.color;
            style
        });
        for line in lines {
            let placeholder = is_placeholder_line(line);
            let style = (!placeholder).then(|| first_marker.take()).flatten();
            let direction = if placeholder { block.direction } else { line.direction };
            let mut depths = unnest(&mut line.children);
            // The content is cut where it overflows its line box, which a float makes shorter
            // than the block (css-overflow-3 §5.1).
            self.ellipsize_line(
                line,
                width.min(line.rect.right()),
                direction,
                None,
                (style.as_ref().unwrap_or(block), marker),
                &mut depths,
            );
            renest(&mut line.children, &depths);
        }
    }

    /// A block ellipsis uses the block font, even on a line without text.
    fn ellipsize_line(
        &mut self,
        line: &mut LineFragment,
        width: f32,
        direction: CssDirection,
        clamp: Option<(Arc<ComputedValues>, &str)>,
        (block, inline_marker): (&Arc<ComputedValues>, &str),
        depths: &mut Vec<usize>,
    ) {
        let limit_line = width - line.rect.x;
        let rtl = direction == CssDirection::Rtl;
        // Measure visual edges from inline-start, regardless of the direction
        // of the individual run. The same transform maps the marker back.
        let edge = |x: f32, advance: f32| if rtl { limit_line - x } else { x + advance };
        let (style, marker, cut) = if let Some((style, marker)) = clamp {
            (style, marker, None)
        } else {
            // The mark that ends a block ellipsis hangs, and what hangs does not overflow
            // (css-overflow-4 §5, css-text-3 §8.2).
            let last = line.children.len().checked_sub(1);
            let hanging = last.and_then(|last| match &line.children[last] {
                Fragment::Text(t)
                    if t.node.is_none() && t.style.hanging_punctuation.last && t.text.ends_with(closing_mark) =>
                {
                    let (at, _) = t.text.char_indices().next_back()?;
                    Some((last, at as u32))
                }
                _ => None,
            });
            // the text the cut falls in gives the ellipsis its style
            let crossing = line.children.iter().enumerate().position(|(i, c)| match c {
                Fragment::Text(t) => t
                    .glyphs
                    .iter()
                    .any(|g| edge(t.rect.x + g.x, g.advance) > limit_line + 0.01 && hanging != Some((i, g.cluster))),
                _ => false,
            });
            let Some(cut) = crossing else {
                return;
            };
            let Fragment::Text(t) = &line.children[cut] else {
                return;
            };
            // a cut through a block ellipsis keeps that marker's style
            let style = if t.node.is_none() {
                t.style.clone()
            } else {
                block.clone()
            };
            (style, inline_marker, Some(cut))
        };
        let font = self.font_info(&style);
        let (marker, run) = self.shape_ellipsis(&style, marker, direction);
        if cut.is_none() && !self.budget.take(1, run.glyphs.len()) {
            return;
        }
        // The original alignment did not include the block marker. Reclaim
        // that space before fitting, then align the surviving group as a unit.
        let align = style
            .text_align_last
            .filter(|_| line.forced_break)
            .unwrap_or(style.text_align);
        let factor = match align {
            TextAlign::Center => 0.5,
            TextAlign::End => 1.,
            TextAlign::Left if rtl => 1.,
            TextAlign::Right if !rtl => 1.,
            _ => 0.,
        };
        let mut start = 0.;
        if cut.is_none() && (rtl || factor != 0.) {
            start = line
                .children
                .iter()
                .filter_map(|child| match child {
                    Fragment::Text(t) => t
                        .glyphs
                        .iter()
                        .map(|g| edge(t.rect.x + g.x, g.advance) - g.advance)
                        .reduce(f32::min),
                    Fragment::Box(b) if b.kind != FragmentKind::Inline && !b.style.position.is_absolute() => {
                        let r = b.margin_box();
                        Some(edge(r.x, r.width) - r.width)
                    }
                    _ => None,
                })
                .reduce(f32::min)
                .unwrap_or(0.);
        }
        // The marker ends the last line, where its closing mark can hang.
        let hanging = if cut.is_none() && style.hanging_punctuation.last && marker.ends_with(closing_mark) {
            run.glyphs.last().map_or(0., |g| g.advance)
        } else {
            0.
        };
        let limit = limit_line - (run.width - hanging) + start;
        if cut.is_none() {
            gather_displaced(line, &style, limit, edge, |t| self.hyphen(t).run.width);
        }
        let fit = if cut.is_none() {
            clamp_wrap_limit(line, &style, limit, edge, |t| self.hyphen(t).run.width)
        } else {
            // The first character or atomic inline on a line is clipped rather than
            // ellipsed (css-overflow-3 §5.1): the cut never falls before its end.
            let first = line
                .children
                .iter()
                .filter_map(|child| match child {
                    Fragment::Text(t) => t
                        .glyphs
                        .iter()
                        .map(|g| {
                            (
                                edge(t.rect.x + g.x, g.advance) - g.advance,
                                edge(t.rect.x + g.x, g.advance),
                            )
                        })
                        .reduce(|a, b| if b.0 < a.0 { b } else { a }),
                    Fragment::Box(b) if b.kind != FragmentKind::Inline && !b.style.position.is_absolute() => {
                        let r = b.margin_box();
                        Some((edge(r.x, r.width) - r.width, edge(r.x, r.width)))
                    }
                    _ => None,
                })
                .reduce(|a, b| if b.0 < a.0 { b } else { a });
            first.map_or(limit, |(_, end)| limit.max(end))
        };
        let mut end = start;
        let mut displaced = false;
        let mut content = false;
        let full = if cut.is_none() {
            self.extent(line, &style, true)
        } else {
            (0., 0.)
        };
        retain_items(&mut line.children, depths, |c| match c {
            Fragment::Text(t) => {
                let x = t.rect.x;
                // A cluster may have several glyphs. Drop it as a unit even
                // when only one glyph crosses the visual cut.
                let removed: std::collections::HashSet<_> = t
                    .glyphs
                    .iter()
                    .filter(|g| edge(x + g.x, g.advance) > fit)
                    .map(|g| g.cluster)
                    .collect();
                if let Some(&first) = removed.iter().min() {
                    displaced = true;
                    let marks = t.emphasis.take();
                    t.glyphs.retain(|g| !removed.contains(&g.cluster));
                    if t.glyphs.iter().all(|g| g.cluster < first) && t.text.is_char_boundary(first as usize) {
                        t.text.truncate(first as usize);
                    } else if let Some(kept) = t.glyphs.iter().map(|g| g.cluster).min()
                        && removed.iter().all(|&c| c < kept)
                        && t.text.is_char_boundary(kept as usize)
                    {
                        // Opposite-direction text can lose a logical prefix.
                        t.text.drain(..kept as usize);
                        for g in &mut t.glyphs {
                            g.cluster -= kept;
                        }
                    }
                    // Emphasis marks go with their characters (css-text-decor-3 §3.4).
                    if let Some(old) = marks {
                        t.emphasis = self.emphasis(t, [0.; 2]).map(|mut marks| {
                            marks.rect.x = old.rect.x;
                            marks.baseline = old.baseline;
                            marks
                        });
                    }
                }
                if cut.is_none() {
                    let Some(left) = t.glyphs.iter().map(|g| g.x).reduce(f32::min) else {
                        return false;
                    };
                    if !removed.is_empty() {
                        set_left(t, x + left);
                    }
                    t.rect.width = t.glyphs.iter().map(|g| g.x + g.advance).fold(0., f32::max);
                    content = true;
                }
                for g in &t.glyphs {
                    end = end.max(edge(t.rect.x + g.x, g.advance));
                }
                true
            }
            Fragment::Box(b) if b.style.position.is_absolute() => true,
            Fragment::Box(b) if b.kind != FragmentKind::Inline => {
                let r = b.margin_box();
                let right = edge(r.x, r.width);
                if right > fit {
                    displaced = true;
                    return false;
                }
                if cut.is_none() {
                    end = end.max(right);
                    content = true;
                }
                true
            }
            _ => true,
        });
        let Some(cut) = cut else {
            // The line now breaks after a soft hyphen, which shows before the marker
            // (css-text-3 §5.3) where it was given room.
            if displaced
                && !rtl
                && let Some(Fragment::Text(t)) = line.children.iter_mut().rfind(|c| matches!(c, Fragment::Text(_)))
                && wraps(&t.style)
                && shows_hyphen(&t.style)
                && t.text.ends_with(SOFT_HYPHEN)
            {
                let hyphen = self.hyphen(t);
                if end + hyphen.run.width <= limit && self.budget.take(0, hyphen.run.glyphs.len()) {
                    t.append_hyphen(&hyphen, end - t.rect.x);
                    end += hyphen.run.width;
                }
            }
            if displaced {
                drop_displaced_inlines(&mut line.children, depths, |r| edge(r.x, r.width) - r.width >= end);
            }
            // Static inlines precede their text in the flat fragment list.
            // Trim displaced backgrounds and count a retained closing edge.
            for child in &mut line.children {
                if let Fragment::Box(b) = child
                    && b.kind == FragmentKind::Inline
                    && b.children.is_empty()
                {
                    let r = b.content;
                    let excess = (edge(r.x, r.width) - end).max(0.).min(r.width);
                    if excess > 0. {
                        b.content.width -= excess;
                        if rtl {
                            b.content.x += excess;
                            b.margin.left = 0.;
                            b.border.left = 0.;
                            b.padding.left = 0.;
                        } else {
                            b.margin.right = 0.;
                            b.border.right = 0.;
                            b.padding.right = 0.;
                        }
                    } else {
                        let r = b.margin_box();
                        let right = edge(r.x, r.width);
                        // The word break ends at the last glyph. Its closing
                        // edge can still use the space before the marker.
                        if right <= limit {
                            end = end.max(right);
                        }
                    }
                }
            }
            if displaced {
                self.shrink_line(line, &style, full, content);
            }
            if rtl || factor != 0. {
                let offset = factor * (limit - end).max(0.) - start;
                let dx = if rtl { -offset } else { offset };
                for child in &mut line.children {
                    match child {
                        Fragment::Text(t) => t.rect.x += dx,
                        Fragment::Box(b) if !b.style.position.is_absolute() => b.content.x += dx,
                        _ => {}
                    }
                }
                end += offset;
            }
            let x = if rtl { limit_line - end - run.width } else { end };
            line.children.push(Fragment::Text(TextFragment {
                node: None,
                rect: Rect::new(x, line.baseline - font.ascent, run.width, font.ascent + font.descent),
                baseline: line.baseline,
                font_size: font.size,
                style,
                emphasis: None,
                glyphs: run.glyphs,
                text: marker.into_owned(),
            }));
            return;
        };
        // the ellipsis joins the last text that keeps a glyph, or the one cut whole
        let cut_text = line
            .children
            .iter()
            .rposition(|c| matches!(c, Fragment::Text(t) if !t.glyphs.is_empty()))
            .unwrap_or(cut.min(line.children.len().saturating_sub(1)));
        let i = cut_text;
        let Fragment::Text(t) = &mut line.children[i] else {
            return;
        };
        let (a, b) = (&t.style, &style);
        if !Arc::ptr_eq(a, b)
            && (a.font_family != b.font_family
                || a.font_size != b.font_size
                || a.font_weight != b.font_weight
                || a.font_style != b.font_style
                || a.color != b.color
                || a.visibility != b.visibility)
        {
            // in the block's font: its own fragment after the kept content
            let x = if rtl { limit_line - end - run.width } else { end };
            line.children.push(Fragment::Text(TextFragment {
                node: None,
                rect: Rect::new(x, line.baseline - font.ascent, run.width, font.ascent + font.descent),
                baseline: line.baseline,
                font_size: font.size,
                style,
                emphasis: None,
                glyphs: run.glyphs,
                text: marker.into_owned(),
            }));
            return;
        }
        let start = if rtl {
            limit_line - end - run.width
        } else {
            end.max(t.rect.x)
        } - t.rect.x;
        let cluster = t.text.len() as u32;
        t.text.push_str(&marker);
        t.glyphs.extend(run.glyphs.iter().map(|g| ShapedGlyph {
            x: start + g.x,
            cluster: cluster + g.cluster,
            ..*g
        }));
        t.rect.width = t.rect.width.max(start + run.width);
    }

    /// The top and bottom of what makes `line`'s height: its block's strut, and with
    /// `content` the text, the inline boxes around it and the atomic boxes it holds.
    fn extent(&mut self, line: &LineFragment, block: &Arc<ComputedValues>, content: bool) -> (f32, f32) {
        let (above, below) = self.line_parts(block);
        let mut extent = (line.baseline - above, line.baseline + below);
        for child in line.children.iter().filter(|_| content) {
            let (top, bottom) = match child {
                Fragment::Text(t) => {
                    let (above, below) = self.line_parts(&t.style);
                    (t.baseline - above, t.baseline + below)
                }
                Fragment::Box(b) if b.kind == FragmentKind::Inline => {
                    if b.margin_box().width == 0. {
                        continue;
                    }
                    let (above, below) = self.line_parts(&b.style);
                    let baseline = b.content.y + self.font_info(&b.style).ascent;
                    (baseline - above, baseline + below)
                }
                Fragment::Box(b) if !b.style.position.is_absolute() => {
                    let r = b.margin_box();
                    (r.y, r.bottom())
                }
                _ => continue,
            };
            extent = (extent.0.min(top), extent.1.max(bottom));
        }
        extent
    }

    /// A line loses the height only displaced content gave it (css-overflow-4 §5): what is
    /// left makes the line box, or the block's strut when nothing is. An edge that `full`,
    /// the extent before, does not explain (a ruby annotation's) stays.
    fn shrink_line(&mut self, line: &mut LineFragment, block: &Arc<ComputedValues>, full: (f32, f32), content: bool) {
        let kept = self.extent(line, block, content);
        let height = line.rect.height;
        let top = if !content || full.0.abs() < 0.01 { kept.0 } else { 0. };
        let bottom = if !content || (full.1 - height).abs() < 0.01 {
            kept.1
        } else {
            height
        };
        line.rect.height = bottom - top;
        line.baseline -= top;
        for child in &mut line.children {
            match child {
                Fragment::Text(t) => {
                    t.rect.y -= top;
                    t.baseline -= top;
                }
                Fragment::Box(b) if !b.style.position.is_absolute() => b.content.y -= top,
                _ => {}
            }
        }
    }

    /// The following width up to an ordinary break when a word continues in the
    /// next inline box. Without this lookahead an emergency break late in the word
    /// could hide a space earlier on the same line.
    fn word_continuations(
        &mut self,
        items: &[Item],
        available: f32,
        first: Option<&FirstLineFonts>,
    ) -> Vec<Continuation> {
        let tree = self.tree;
        let mut widths = vec![Continuation::default(); items.len()];
        let mut last = true;
        let mut following: Option<Continuation> = None;
        // At a discretionary break, the previous text can either use its
        // replacement glyphs or fit this much farther without breaking.
        let mut after_hyphen = None;
        for (index, &item) in items.iter().enumerate().rev() {
            match item {
                Item::Text(b, before) => {
                    let text = text_of(tree, b);
                    let style = first.and_then(|f| f.styles.get(&b)).unwrap_or(&tree.get(b).style);
                    let ch = self.font_info(style).ch;
                    let segments = first
                        .and_then(|f| f.segments.get(&b))
                        .unwrap_or_else(|| &self.segments[&b].0);
                    let continuation = &mut widths[index];
                    *continuation = following.unwrap_or_default();
                    if let Some((hyphen, width)) =
                        segments.last().and_then(|s| s.hyphen.as_ref()).zip(after_hyphen.take())
                    {
                        continuation.hyphen_fit = hyphen.run.width.min(width);
                        continuation.unhyphenated = width;
                    }
                    // A hanging closing mark still paints at its full advance. Discount
                    // it only when fitting the final word, including across inline edges.
                    if last
                        && tree.get(b).style.hanging_punctuation.last
                        && let Some((offset, c)) = text.char_indices().next_back()
                        && closing_mark(c)
                        && let Some(segment) = segments.last()
                    {
                        continuation.width -= segment
                            .whole
                            .glyphs
                            .iter()
                            .filter(|g| segment.whole.start + g.cluster as usize == offset)
                            .map(|g| g.advance)
                            .sum::<f32>();
                        following = Some(*continuation);
                    }
                    last = false;
                    let Some(first) = segments.first() else {
                        following = None;
                        continue;
                    };
                    let ordinary = first.parts.iter().skip(1).position(|part| part.regular);
                    let head = if let Some(pos) = ordinary {
                        let head = &first.parts[..=pos];
                        let width = head.iter().map(|p| p.before + p.width).sum::<f32>() - head[pos].trailing;
                        Continuation::default().after(width)
                    } else if !wraps(&tree.get(b).style) {
                        // CSS Text §3: without wrapping the text is one unbreakable piece.
                        unwrapped_rest(text, segments, *continuation, ch).after_piece(&first.whole, text, ch)
                    } else if style.word_break == WordBreak::AutoPhrase && first.hyphen.is_some() {
                        Continuation::default().after(first.whole.fit() + unhyphenated_tail(segments, *continuation))
                    } else if segments.len() == 1 {
                        let piece = &first.whole;
                        let next = Continuation {
                            width: continuation.width + continuation.hyphen_fit,
                            hyphen_fit: 0.,
                            ..*continuation
                        };
                        // White space hangs where nothing follows it, a tab too.
                        if following.is_none() && piece.trailing != 0. {
                            next.after(piece.before + piece.width - piece.trailing)
                        } else {
                            next.after_piece(piece, text, ch)
                        }
                    } else {
                        Continuation::default().after(first.whole.fit() + first.hyphen_fit)
                    };
                    after_hyphen = (before == Boundary::Hyphen).then_some(head.width);
                    following = (!before.ordinary()).then_some(head);
                }
                Item::Start(b) => {
                    let edge = inline_edges(tree.get(b), available).0;
                    following = following.map(|next| next.after(edge));
                    if let Some(width) = &mut after_hyphen {
                        *width += edge;
                    }
                }
                Item::End(b) => {
                    // Closing edges travel with the preceding word or
                    // atomic box. A negative end margin can keep it on
                    // the line even if its ink extends past the edge.
                    // A zero-width closing edge leaves a preceding space
                    // hanging when there is no following word.
                    let edge = inline_edges(tree.get(b), available).1;
                    if edge != 0. {
                        following = Some(following.unwrap_or_default().after(edge));
                    }
                }
                Item::Atomic { .. } => {
                    last = false;
                    widths[index] = following.take().unwrap_or_default();
                    after_hyphen = None;
                }
                Item::Break(_) => {
                    last = false;
                    following = None;
                    after_hyphen = None;
                }
                Item::Placeholder(_) | Item::Float(_) => {}
            }
        }
        widths
    }

    /// [`atomic_baseline`], or in a column what puts the baseline of the box's own column on that
    /// of the text: the middle, or the alphabetic one of sideways text (css-writing-modes-4 §4.4).
    fn atomic_baseline(&mut self, fragment: &BoxFragment, block: &Arc<ComputedValues>) -> f32 {
        use WritingMode::{SidewaysLr, SidewaysRl, VerticalLr, VerticalRl};
        let mode = block.writing_mode;
        if !self.vertical_line {
            return atomic_baseline(fragment);
        }
        let alphabetic = block.text_orientation == TextOrientation::Sideways || matches!(mode, SidewaysLr | SidewaysRl);
        // The box lies along the line here: what crosses it is the width of its contents.
        let width = fragment.margin_box().height;
        let clips = fragment.style.overflow_x.clips();
        let own = (!clips).then(|| column_baseline(fragment, false, alphabetic)).flatten();
        let from_left = own.map(|x| fragment.content.y + x).unwrap_or(match (alphabetic, mode) {
            (false, _) => width / 2.,
            (true, SidewaysLr) => width,
            (true, _) => 0.,
        });
        // `vertical_column` mirrors the columns that follow one another from the right.
        let across = if matches!(mode, VerticalRl | SidewaysRl) {
            width - from_left
        } else {
            from_left
        };
        // The baseline of the text itself, after its glyphs are turned.
        let font = self.font_info(block);
        let turned = match (alphabetic, mode) {
            (false, _) => (font.ascent - font.descent) / 2.,
            (true, VerticalLr) => font.ascent - font.descent,
            (true, _) => 0.,
        };
        across + turned
    }

    /// CSS 2.2 §10.8.1. Each top/bottom-aligned subtree has its own baseline.
    /// Measure it independently of the parent, including baseline-relative
    /// descendants, then anchor the entire subtree to the completed line.
    fn alignment(
        &mut self,
        block: &Arc<ComputedValues>,
        open: &[BoxId],
        spec: &LineSpec,
        atomics: &[Option<BoxFragment>],
    ) -> (f32, f32, Vec<f32>) {
        struct Extent {
            above: f32,
            below: f32,
            bottom: bool,
        }
        // Writing Modes 4 §7.5: bottom is line-under. In vertical-lr
        // it faces the start of our unturned line box (physical left).
        let under_at_start = self.vertical_line && block.writing_mode == WritingMode::VerticalLr;
        let bottom = |align| (align == VerticalAlign::Bottom) ^ under_at_start;
        let tree = self.tree;
        let (above, below) = self.line_parts(block);
        let mut groups = vec![Extent {
            above,
            below,
            bottom: false,
        }];
        // CSS Pseudo 4 §2.1: the contents of the first line stand in an inline box of its own,
        // which `vertical-align` can align with the line box.
        if let Some(align @ (VerticalAlign::Top | VerticalAlign::Bottom)) = spec.first_align {
            groups.push(Extent {
                above,
                below,
                bottom: bottom(align),
            });
        }
        let content = groups.len() - 1;
        let mut parents = vec![(content, 0.0, block)];
        let mut positions = Vec::with_capacity(open.len() + spec.pieces.len());
        for piece in open
            .iter()
            .copied()
            .map(Piece::Start)
            .chain(spec.pieces.iter().copied())
        {
            let &(parent, offset, parent_style) = parents.last().unwrap();
            let (style, above, below) = match piece {
                Piece::Start(b) => {
                    let style = spec.style(tree, b);
                    let (a, b) = self.line_parts(style);
                    (style, a, b)
                }
                Piece::Atomic(i, _) => {
                    let fragment = atomics[i].as_ref().unwrap();
                    let height = fragment.margin_box().height;
                    let baseline = self.atomic_baseline(fragment, block);
                    (&fragment.style, baseline, height - baseline)
                }
                Piece::End(_) | Piece::Placeholder(_) => {
                    if matches!(piece, Piece::End(_)) {
                        parents.pop();
                    }
                    positions.push((parent, offset));
                    continue;
                }
                Piece::Text { id, segment, part, .. } => {
                    // Text shares its parent's style. Its shift is already included.
                    let style = spec.style(tree, id);
                    let (mut a, mut b) = self.line_parts(style);
                    // CSS Inline 3 §5.1, layout bounds: with normal line height
                    // each fallback face contributes its own ascent and descent.
                    if style.line_height == ComputedLineHeight::Normal {
                        let primary = self.text.match_font(&font_query(style));
                        let segments = spec.segments(self, id).clone();
                        let s = &segments[segment];
                        let run = part.map_or(&s.whole, |p| &s.parts[p]);
                        for group in run.glyphs.chunk_by(|x, y| x.font == y.font && x.size == y.size) {
                            let g = &group[0];

                            if primary != Some(g.font)
                                && let Some(scale) = self.text.face(g.font).map(|f| f.overrides.scale)
                                && scale > 0.
                                && let Some(metrics) = self.text.metrics(g.font)
                            {
                                // Shaping and metrics both include the face scale.
                                let size = g.size / scale;
                                a = a.max((metrics.ascent * size).round());
                                b = b.max((metrics.descent * size).round());
                            }
                        }
                    }
                    let mut extra = spec.ruby.get(&id).map_or([0., 0.], |rt| rt.extent);
                    let has_mark = match &style.text_emphasis_style {
                        EmphasisStyle::None => false,
                        EmphasisStyle::Mark(s) => !s.is_empty(),
                        EmphasisStyle::Auto { .. } => true,
                    };
                    if has_mark {
                        let s = &spec.segments(self, id)[segment];
                        let run = part.map_or(&s.whole, |p| &s.parts[p]);
                        if text_of(tree, id)[run.start..run.end].chars().any(takes_emphasis) {
                            let font = self.font_info(style);
                            extra[emphasis_below(style) as usize] += (font.ascent + font.descent) * 0.5;
                        }
                    }
                    if self.vertical_line && style.writing_mode == WritingMode::VerticalLr {
                        extra.swap(0, 1);
                    }
                    if extra != [0., 0.] {
                        let font = self.font_info(style);
                        if extra[0] > 0. {
                            a = a.max(font.ascent + extra[0]);
                        }
                        if extra[1] > 0. {
                            b = b.max(font.descent + extra[1]);
                        }
                    }
                    groups[parent].above = groups[parent].above.max(a - offset);
                    groups[parent].below = groups[parent].below.max(b + offset);
                    positions.push((parent, offset));
                    continue;
                }
            };
            let (group, dy) = match style.vertical_align {
                VerticalAlign::Top | VerticalAlign::Bottom => {
                    groups.push(Extent {
                        above,
                        below,
                        bottom: bottom(style.vertical_align),
                    });
                    (groups.len() - 1, 0.0)
                }
                align => {
                    let dy = offset
                        + match align {
                            VerticalAlign::Length(length) => {
                                let (a, b) = self.line_parts(style);
                                -length.resolve(Some(a + b))
                            }
                            VerticalAlign::TextTop => above - self.font_info(parent_style).ascent,
                            VerticalAlign::TextBottom => self.font_info(parent_style).descent - below,
                            // Half the x-height of the parent's font above the baseline.
                            VerticalAlign::Middle => {
                                (above - below) * 0.5 - self.font_info(parent_style).x_height * 0.5
                            }
                            // CSS2 §10.8.1 leaves the shift to the UA: a third of the parent's
                            // em up for super, a fifth down for sub (as Blink and WebKit).
                            VerticalAlign::Super => -(parent_style.font_size / 3. + 1.),
                            VerticalAlign::Sub => parent_style.font_size / 5. + 1.,
                            _ => 0.0,
                        };
                    groups[parent].above = groups[parent].above.max(above - dy);
                    groups[parent].below = groups[parent].below.max(below + dy);
                    (parent, dy)
                }
            };
            if matches!(piece, Piece::Start(_)) {
                parents.push((group, dy, style));
            }
            positions.push((group, dy));
        }
        // Neither edge of the line box has a place yet when a top- or bottom-aligned subtree is
        // taller than the rest. A top-aligned one then grows the line box below the baseline of
        // the rest, a bottom-aligned one above it (as browsers do; CSS 2.2 leaves it open).
        for bottom in [false, true] {
            let tallest = groups[1..]
                .iter()
                .filter(|g| g.bottom == bottom)
                .map(|g| g.above + g.below)
                .fold(0., f32::max);
            let rest = &mut groups[0];
            if bottom {
                rest.above = rest.above.max(tallest - rest.below);
            } else {
                rest.below = rest.below.max(tallest - rest.above);
            }
        }
        let height = groups[0].above + groups[0].below;
        let baseline = |index: usize| {
            let g: &Extent = &groups[index];
            if g.bottom { height - g.below } else { g.above }
        };
        let baselines = positions
            .into_iter()
            .map(|(index, shift)| baseline(index) + shift)
            .collect();
        (baseline(content), height, baselines)
    }

    fn decoration(
        &mut self,
        style: &Arc<ComputedValues>,
        metrics: &Arc<ComputedValues>,
        dy: f32,
    ) -> Option<lhtml_css::properties::TextDecoration> {
        use lhtml_css::properties::{DecorationThickness, TextDecoration, UnderlinePosition};
        let line = style.text_decoration_line;
        if !(line.underline || line.overline || line.line_through) {
            return None;
        }
        let font = self.font_info(metrics);
        let basis = Some(metrics.font_size);
        let explicit = match style.text_decoration_thickness {
            DecorationThickness::Length(l) => Some(l.resolve(basis).floor()),
            _ => None,
        };
        let thickness = explicit.unwrap_or(font.underline_thickness).max(1.);
        let strike_thickness = explicit.unwrap_or(font.strikeout_thickness).max(1.);
        let offset = style.text_underline_offset.resolve(basis).map(f32::round);
        let underline = match style.text_underline_position {
            UnderlinePosition::Under | UnderlinePosition::UnderLeft | UnderlinePosition::UnderRight => {
                font.descent + offset.unwrap_or_default()
            }
            _ => offset.unwrap_or(font.underline_offset),
        };
        Some(TextDecoration {
            inset: style.text_decoration_inset.clone(),
            clone_per_line: style.box_decoration_clone,
            rtl: style.direction == CssDirection::Rtl,
            trim: [0.; 2],
            inset_padding: 0.,
            phase: 0.,
            line_width: 0.,
            line,
            style: style.text_decoration_style,
            color: style.resolve_color(style.text_decoration_color),
            thickness,
            strike_thickness,
            underline: dy + underline,
            // The overline grows away from the em box. A strike grows
            // equally on either side of the decorating font's strike axis.
            overline: dy - font.ascent - thickness,
            strike: dy - font.strikeout_offset - strike_thickness * 0.5,
        })
    }

    /// Word separators between content in the final tab field. Expanding
    /// earlier fields would move tab stops. Count across inline boundaries.
    fn justification_spaces(&self, spec: &LineSpec, characters: bool) -> Range<usize> {
        let tree = self.tree;
        let mut spaces = 0..0;
        let mut count = 0;
        let mut content = false;
        for piece in &spec.pieces {
            match *piece {
                Piece::Atomic(..) => {
                    content = true;
                    spaces.end = count;
                }
                Piece::Text { id, segment, part, .. } => {
                    let s = &spec.segments(self, id)[segment];
                    let run = part.map_or(&s.whole, |p| &s.parts[p]);
                    let text = &text_of(tree, id)[run.start..run.end];
                    if characters {
                        for cluster in run.glyphs.chunk_by(|a, b| a.cluster == b.cluster) {
                            let c = text.get(cluster[0].cluster as usize..).and_then(|s| s.chars().next());
                            if c == Some('\t') {
                                spaces = count + 1..count + 1;
                            } else if !c.is_some_and(hanging_space) {
                                spaces.end = count;
                            }
                            count += 1;
                        }
                        continue;
                    }
                    for ch in text.chars() {
                        match ch {
                            '\t' => {
                                content = false;
                                spaces = count..count;
                            }
                            ch if word_separator(ch) => {
                                count += 1;
                                if !content {
                                    spaces.start = count;
                                }
                            }
                            _ => {
                                content = true;
                                spaces.end = count;
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        spaces
    }

    /// Places one line's pieces: the line's height from the strut and everything on it,
    /// its content aligned, inline boxes' fragments before what they hold.
    #[allow(clippy::too_many_arguments)]
    fn build_line(
        &mut self,
        bidi: &ParagraphLevels,
        block_style: &Arc<ComputedValues>,
        spec: &LineSpec,
        open: &mut Vec<BoxId>,
        atomics: &mut [Option<BoxFragment>],
        cb_width: f32,
        first_color: Option<lhtml_css::Rgba>,
        at_clamp: bool,
    ) -> (LineFragment, LineText) {
        let tree = self.tree;
        let (baseline, height, baselines) = self.alignment(block_style, open, spec, atomics);
        let block_baseline = baseline;
        let mut positions = baselines.into_iter();
        // CSS Text §4.1.2. An inline end tag does not preserve collapsed
        // line-end whitespace. Keep the source run intact, but exclude
        // that advance from alignment and from the enclosing decorations.
        let first = spec
            .pieces
            .iter()
            .position(|p| matches!(p, Piece::Text { .. } | Piece::Atomic(..)));
        // CSS 2 §§9.2.1.1, 9.4.2, 10.6.4: a hypothetical in-flow
        // block splits its inline ancestors. The preceding fragment
        // generates a line even if its decorated edges sum to zero.
        let first_in_flow = spec.pieces.iter().position(|piece| {
            matches!(piece, Piece::Text { .. } | Piece::Atomic(..)) || decorated_edge(piece, tree, cb_width)
        });
        let last = spec
            .pieces
            .iter()
            .rposition(|p| matches!(p, Piece::Text { .. } | Piece::Atomic(..)));
        let collapsed = match last.map(|i| &spec.pieces[i]) {
            Some(Piece::Text { id, segment, part, .. }) if collapses_spaces(tree.get(*id).style.white_space) => {
                let s = &spec.segments(self, *id)[*segment];
                part.map_or(&s.whole, |p| &s.parts[p])
                    .collapsed_width(text_of(tree, *id))
            }
            _ => 0.,
        };
        // Preserved pre-wrap spaces only hang conditionally on a forced
        // or final line. On a soft wrap the entire suffix hangs.
        let preserved = matches!(last.map(|i| &spec.pieces[i]), Some(Piece::Text { id, .. })
            if tree.get(*id).style.white_space == WhiteSpace::Preserve);
        let rtl = block_style.direction == CssDirection::Rtl;
        let hanging = if preserved && (spec.final_line || spec.forced.is_some()) && spec.width < spec.band.width {
            0.
        } else {
            spec.trailing.max(collapsed)
        };
        let free = spec.band.width - (spec.width - hanging);
        let align = if spec.final_line || spec.forced.is_some() {
            block_style.last_line_alignment()
        } else {
            block_style.text_align
        };
        let characters = block_style.text_justify == "inter-character";
        let spaces = if align == TextAlign::Justify && block_style.text_justify != "none" && free > 0. {
            self.justification_spaces(spec, characters)
        } else {
            0..0
        };
        let expansion = if spaces.is_empty() {
            0.
        } else {
            // A soft-wrapped clamp line is justified with its marker.
            let reserve = if at_clamp && !spec.final_line && spec.forced.is_none() {
                block_style
                    .block_ellipsis
                    .as_deref()
                    .filter(|m| !m.is_empty())
                    .map_or(0., |marker| {
                        self.shape_ellipsis(block_style, marker, block_style.direction).1.width
                    })
            } else {
                0.
            };
            (free - reserve).max(0.) / spaces.len() as f32
        };
        let mut space_index = 0;
        let mut x = match align {
            TextAlign::Right => free.max(0.),
            TextAlign::End if !rtl => free.max(0.),
            TextAlign::Start | TextAlign::Justify if rtl && spaces.is_empty() => free,
            TextAlign::Center => free.max(0.) / 2.,
            _ => 0.,
        };
        if !rtl {
            x += spec.indent;
        }
        let line_start = x;
        let content_width = spec.width - collapsed - spec.indent + if expansion > 0. { free } else { 0. };
        // Position pieces in physical order. For an RTL inline the left
        // edge belongs to its *last* line. Resolve that before placing its
        // contents, without repeatedly scanning nested spans for their ends.
        let line_origin = x - spec.indent;
        let rtl_ends: std::collections::HashSet<_> = spec
            .pieces
            .iter()
            .filter_map(|p| match *p {
                Piece::End(b) if tree.get(b).style.direction == CssDirection::Rtl => Some(b),
                _ => None,
            })
            .collect();
        let left_edge = |id, starts| {
            let b = tree.get(id);
            match b.style.direction {
                CssDirection::Rtl if rtl_ends.contains(&id) => inline_edges(b, cb_width).1,
                CssDirection::Ltr if starts => inline_edges(b, cb_width).0,
                _ => 0.,
            }
        };
        let right_edge = |id, starts, ends| {
            let b = tree.get(id);
            match b.style.direction {
                CssDirection::Rtl if starts => inline_edges(b, cb_width).0,
                CssDirection::Ltr if ends => inline_edges(b, cb_width).1,
                _ => 0.,
            }
        };
        let mut children: Vec<Fragment> = Vec::new();
        // inline boxes open on this line: the box, its fragment's index, its start, and
        // whether it starts on this line
        let mut stack: Vec<(BoxId, usize, f32, bool, f32)> = Vec::new();
        // Text shares its containing box's style. Carry the line's color
        // through inheriting inlines only, including reopened fragments.
        let mut color_barrier = None;
        let enter = |id, depth, barrier: &mut Option<usize>| {
            if first_color.is_some() && barrier.is_none() && !tree.get(id).style.inherits_color {
                *barrier = Some(depth);
            }
        };
        let paint = |style: &mut Arc<ComputedValues>, color: Option<lhtml_css::Rgba>| {
            if let Some(color) = color {
                Arc::make_mut(style).color = color;
            }
        };
        let mut offsets = LineText {
            hanging: if rtl && preserved { hanging } else { 0. },
            ..LineText::default()
        };
        for &b in open.iter() {
            let baseline = positions.next().unwrap();
            children.push(Fragment::Box(self.inline_fragment(
                (b, spec.style(tree, b)),
                x,
                x,
                (false, false),
                baseline,
                cb_width,
            )));
            enter(b, stack.len(), &mut color_barrier);
            stack.push((b, children.len() - 1, x, false, baseline));
            x += left_edge(b, false);
        }
        // the text fragment being extended: its box, its index, its text's start in the box
        let mut last_text: Option<(BoxId, usize, usize)> = None;
        let mut gaps = spec.gaps.iter().peekable();
        let mut pending_gap = 0.;
        let mut previous_text = None;
        for (index, (piece, baseline)) in spec.pieces.iter().zip(positions).enumerate() {
            if gaps.peek().is_some_and(|(at, _)| *at == index) {
                pending_gap = gaps.next().unwrap().1;
                x += pending_gap;
            }
            match *piece {
                Piece::Start(b) => {
                    children.push(Fragment::Box(self.inline_fragment(
                        (b, spec.style(tree, b)),
                        x,
                        x,
                        (true, false),
                        baseline,
                        cb_width,
                    )));
                    enter(b, stack.len(), &mut color_barrier);
                    stack.push((b, children.len() - 1, x, true, baseline));
                    x += left_edge(b, true);
                    last_text = None;
                }
                Piece::End(b) => {
                    if let Some(at) = stack.iter().rposition(|entry| entry.0 == b) {
                        let (b, index, start, starts_here, baseline) = stack.remove(at);
                        x += right_edge(b, starts_here, true);
                        let mut piece = self.inline_fragment(
                            (b, spec.style(tree, b)),
                            start,
                            x,
                            (starts_here, true),
                            baseline,
                            cb_width,
                        );
                        if color_barrier.is_none() {
                            paint(&mut piece.style, first_color);
                        } else if color_barrier == Some(at) {
                            color_barrier = None;
                        }
                        crate::positioned::finish_inline(&mut children, index, piece);
                    }
                    last_text = None;
                }
                Piece::Text { id, segment, part, gap } => {
                    x += gap;
                    let segments = spec.segments(self, id).clone();
                    let cached = &segments[segment];
                    let segment = part.map_or(&cached.whole, |index| &cached.parts[index]);
                    let ch = self.font_info(spec.style(tree, id)).ch;
                    let styled = spec.style(tree, id);
                    let mut segment = segment.at(text_of(tree, id), x - line_origin, ch);
                    if gap != 0. {
                        offsets.autospace.insert(bidi.starts[&id] + segment.start, gap);
                    }
                    let text = &text_of(tree, id)[segment.start..segment.end];
                    if expansion > 0. && (characters || text.contains(word_separator)) {
                        // Keep cached shaping intact. Bidi placement uses advances
                        // while unreordered lines use the glyph positions directly.
                        let run = segment.to_mut();
                        let extra = space_clusters(&mut run.glyphs, text, characters, || {
                            let expand = spaces.contains(&space_index);
                            space_index += 1;
                            if expand { expansion } else { 0. }
                        });
                        run.width += extra;
                    }

                    match last_text {
                        Some((box_id, index, text_start)) if box_id == id => {
                            if let Fragment::Text(fragment) = &mut children[index] {
                                let dx = x - fragment.rect.x;
                                let cluster_offset = (segment.start - text_start) as u32;
                                fragment.glyphs.extend(segment.glyphs.iter().map(|g| ShapedGlyph {
                                    x: g.x + dx,
                                    cluster: g.cluster + cluster_offset,
                                    ..*g
                                }));
                                fragment.text.push_str(text);
                                fragment.rect.width = x + segment.width - fragment.rect.x;
                            }
                        }
                        _ => {
                            let b = tree.get(id);
                            let font = self.font_info(styled);
                            let mut style = styled.clone();
                            if color_barrier.is_none() {
                                paint(&mut style, first_color);
                            }
                            // Anonymous blocks have only inherited properties. The text's
                            // own style still links to the decorating block(s).
                            let mut layers: Vec<_> = std::iter::successors(b.style.decoration_block.as_ref(), |s| {
                                s.decoration_block.as_ref()
                            })
                            .filter_map(|owner| self.decoration(owner, block_style, block_baseline - baseline))
                            .collect();
                            layers.reverse();
                            // Direct text can share a display: contents element's style.
                            // It carries ancestor layers but has no decorating box of its own.
                            if stack.is_empty()
                                && b.style.display != lhtml_css::properties::Display::Contents
                                && let Some(d) = self.decoration(&b.style, block_style, block_baseline - baseline)
                            {
                                layers.push(d);
                            }
                            for d in &mut layers {
                                d.phase = x - line_start;
                                d.line_width = content_width;
                            }
                            layers.extend(
                                stack
                                    .iter()
                                    .map(|&(id, _, start, _, y)| (id, &tree.get(id).style, start, y))
                                    .filter_map(|(id, owner, start, y)| {
                                        let metrics = if spec.fitted { spec.style(tree, id) } else { owner };
                                        let mut d = self.decoration(owner, metrics, y - baseline)?;
                                        d.phase = x - start;
                                        if d.inset.is_some() {
                                            let p = padding(owner, cb_width);
                                            d.inset_padding = p.left + p.right;
                                        }
                                        Some(d)
                                    }),
                            );
                            if !layers.is_empty() {
                                let decorated = Arc::make_mut(&mut style);
                                decorated.text_decorations = layers.into();
                                decorated.decoration_start = first == Some(index);
                            }
                            // A continuous decoration spans the measured letter gap.
                            // Keep that advance outside the inline's own background.
                            if pending_gap != 0.
                                && !style.text_decorations.is_empty()
                                && let Some(Fragment::Text(prev)) = previous_text.and_then(|i| children.get_mut(i))
                                && prev
                                    .style
                                    .text_decorations
                                    .iter()
                                    .map(|d| (d.line, d.color, d.style))
                                    .eq(style.text_decorations.iter().map(|d| (d.line, d.color, d.style)))
                            {
                                Arc::make_mut(&mut prev.style).decoration_trim -= pending_gap;
                            }
                            previous_text = Some(children.len());
                            children.push(Fragment::Text(TextFragment {
                                node: b.node,
                                style,
                                rect: Rect::new(x, baseline - font.ascent, segment.width, font.ascent + font.descent),
                                baseline,
                                font_size: font.size,
                                emphasis: None,
                                glyphs: segment.glyphs.clone(),
                                text: text.to_string(),
                            }));
                            offsets.starts.push(bidi.starts[&id] + segment.start);
                            last_text = Some((id, children.len() - 1, segment.start));
                        }
                    }
                    pending_gap = 0.;
                    x += segment.width;
                    if spec.hyphen == Some(index)
                        && let Some(hyphen) = &cached.hyphen
                        && let Some(Fragment::Text(t)) = children.last_mut()
                    {
                        t.append_hyphen(hyphen, x - t.rect.x);
                        x += hyphen.run.width;
                    }
                    if let Some(rt) = spec.ruby.get(&id)
                        && segment.end == text_of(tree, id).len()
                        && let Some(Fragment::Text(t)) = children.last_mut()
                    {
                        let extra = (rt.width - t.rect.width).max(0.);
                        t.rect.x += extra * 0.5;
                        x += extra;
                    }
                    if last == Some(index) {
                        if let Some(Fragment::Text(t)) = children.last_mut()
                            && !t.style.text_decorations.is_empty()
                        {
                            let decorated = Arc::make_mut(&mut t.style);
                            decorated.decoration_end = true;
                            decorated.decoration_trim += collapsed;
                        }
                        x -= collapsed;
                    }
                }
                Piece::Placeholder(id) => {
                    // A hypothetical block starts at the containing block's edge,
                    // even when its placeholder follows text on this line.
                    let (static_x, static_y) = if tree.get(id).style.inline_before_blockification {
                        // CSS Position 3 §3.5.2: the hypothetical inline
                        // follows its predecessors from the line's start.
                        // The placement cursor above always grows to the right.
                        let offset = x - line_start;
                        (if rtl { line_start + content_width - offset } else { x }, 0.)
                    } else if first_in_flow.is_some_and(|i| i < index) {
                        // A normal-flow block would end the current line, even
                        // when negative margins cancel the cursor's advance.
                        (0., height)
                    } else {
                        (0., 0.)
                    };
                    children.push(Fragment::Box(self.placeholder(id, static_x, static_y)));
                    last_text = None;
                }
                Piece::Atomic(i, id) => {
                    previous_text = None;
                    pending_gap = 0.;
                    offsets.starts.push(bidi.starts[&id]);
                    if let Some(mut fragment) = atomics[i].take() {
                        let margin_box = fragment.margin_box();
                        fragment.content.x += x;
                        fragment.content.y += baseline - self.atomic_baseline(&fragment, block_style);
                        x += margin_box.width;
                        children.push(Fragment::Box(fragment));
                    }
                    last_text = None;
                }
            }
        }
        // inline boxes still open go on to the next line
        *open = stack.iter().map(|entry| entry.0).collect();
        for (at, (b, index, start, starts_here, baseline)) in stack.into_iter().enumerate().rev() {
            x += right_edge(b, starts_here, false);
            let mut piece = self.inline_fragment(
                (b, spec.style(tree, b)),
                start,
                x,
                (starts_here, false),
                baseline,
                cb_width,
            );
            if color_barrier.is_none_or(|depth| at < depth) {
                paint(&mut piece.style, first_color);
            }
            crate::positioned::finish_inline(&mut children, index, piece);
        }

        let mut ink = std::collections::HashMap::new();
        for child in &mut children {
            if let Fragment::Text(t) = child
                && t.style.text_decoration_skip_ink
                && !t.style.text_decorations.is_empty()
            {
                // Sample each distinct glyph at a bounded size. Retain only
                // its vertical ink extent, independent of the text colour.
                let bounds = t
                    .glyphs
                    .iter()
                    .map(|g| {
                        let key = (g.font, g.glyph_id);
                        if ink.len() >= 256 && !ink.contains_key(&key) {
                            return (0., 0.);
                        }
                        let (top, bottom) = *ink
                            .entry(key)
                            .or_insert_with(|| self.text.ink_extent(g.font, g.glyph_id).unwrap_or_default());
                        (g.y + top * t.font_size, g.y + bottom * t.font_size)
                    })
                    .collect();
                Arc::make_mut(&mut t.style).decoration_ink = bounds;
            }
        }
        (
            LineFragment {
                rect: Rect { height, ..spec.band },
                forced_break: spec.forced.is_some(),
                cleared: 0.,
                baseline,
                children,
                direction: block_style.direction,
            },
            offsets,
        )
    }

    /// One line's piece of an inline box, from `start` to `end` on the line; its start and
    /// end edges only where the box starts and ends (`ends`).
    fn inline_fragment(
        &mut self,
        (id, style): (BoxId, &Arc<ComputedValues>),
        start: f32,
        end: f32,
        ends: (bool, bool),
        baseline: f32,
        cb_width: f32,
    ) -> BoxFragment {
        let b = self.tree.get(id);
        let style = style.clone();
        let [mut padding, mut border, mut margin] = inline_box_edges(&style, cb_width);
        let (first, last) = b.inline_ends();
        let (left, right) = match style.direction {
            CssDirection::Ltr => (first && ends.0, last && ends.1),
            CssDirection::Rtl => (last && ends.1, first && ends.0),
        };
        if !left {
            (padding.left, border.left, margin.left) = (0.0, 0.0, 0.0);
        }
        if !right {
            (padding.right, border.right, margin.right) = (0.0, 0.0, 0.0);
        }
        let font = self.font_info(&style);
        let x = start + margin.left + border.left + padding.left;
        let width = (end - (margin.right + border.right + padding.right) - x).max(0.0);
        BoxFragment {
            kind: FragmentKind::Inline,
            node: b.node,
            style,
            content: Rect::new(x, baseline - font.ascent, width, font.ascent + font.descent),
            padding,
            border,
            margin,
            children: Default::default(),
            image: None,
            scrollable_overflow: None,
            scroll_offset: (0., 0.),
            scroll_origin: (0., 0.),
            border_gap: None,
            flex_baselines: [None; 2],
        }
    }

    /// Inline content's min-content width (its widest unbreakable piece) and max-content
    /// width (its widest line when only forced breaks break it).
    pub(crate) fn inline_intrinsic_widths(&mut self, id: BoxId) -> (f32, f32) {
        let (min, max, _) = self.inline_run_widths(id, 0.);
        (min, max)
    }

    /// The intrinsic widths of lines whose first one stands beside `floats` of this width, and the
    /// width that the last one reaches.
    pub(crate) fn inline_run_widths(&mut self, id: BoxId, floats: f32) -> (f32, f32, f32) {
        let tree = self.tree;
        let (items, ruby) = inline_items(tree, id);
        let (mut min, mut max) = (0.0f32, 0.0f32);
        // The float is placed separately, so collect() omits it. Reserve
        // its outer width on the first line and allow wrapping beside it.
        let (cap_min, cap_max) = tree
            .drop_caps
            .get(&id)
            .map_or((0., 0.), |&cap| self.outer_intrinsic_widths(cap));
        min = min.max(cap_min);
        let bidi = (Tracking::needed(tree, id, &items) || ParagraphLevels::turn_glyphs(tree, id, &items))
            .then(|| ParagraphLevels::new(tree, id, &items));
        self.join_texts(id, &items, &ruby, bidi.as_ref());
        let (first_indent, forced_indent, rest_indent) = self.indents(&tree.get(id).style, &items, None, bidi.as_ref());
        let (mut line, mut unbreakable, mut hang) = (floats + cap_max + first_indent, first_indent, 0.0f32);
        // Max-content has no soft wraps. Preserved spaces count even
        // when they would hang at a min-content soft break.
        let mut collapsed = 0.;
        // Charge an opening edge to its first unbreakable segment, after
        // any break opportunity between it and the preceding content.
        let mut opening = 0.;
        // CSS Text 4, overflow-wrap: a hyphen restored solely to avoid
        // overflow is unavailable for min-content, including across spans.
        let mut hyphen_width = Some(0.);
        let mut autospace = Autospace::default();
        // CSS 2.2 §16.1: the indent stands before the first box of the line, whatever that box
        // is. No line can break between the two.
        let mut indented = first_indent != 0.;
        for item in items {
            if matches!(item, Item::Atomic { .. } | Item::Break(_)) {
                autospace = Autospace::default();
            }
            match item {
                Item::Start(b) => {
                    let edge = inline_edges(tree.get(b), 0.0).0;
                    line += edge;
                    opening += edge;
                }
                Item::End(b) => {
                    let edge = inline_edges(tree.get(b), 0.0).1;
                    line += edge;
                    unbreakable += std::mem::take(&mut opening) + edge;
                }
                Item::Break(_) => {
                    indented = forced_indent != 0.;
                    hyphen_width = Some(0.);
                    max = max.max(line - collapsed);
                    collapsed = 0.;
                    min = min.max(unbreakable + std::mem::take(&mut opening) - hang);
                    (line, unbreakable, hang) = (forced_indent, forced_indent, 0.0);
                }
                Item::Placeholder(_) => {}
                // CSS 2.2 §10.3.5. Without soft wraps the float stands beside its line.
                Item::Float(b) => {
                    let (float_min, float_max) = self.outer_intrinsic_widths(b);
                    min = min.max(float_min);
                    line += float_max;
                }
                Item::Atomic { id: b, wrap_before } => {
                    hyphen_width = Some(0.);
                    let (atomic_min, atomic_max) = self.outer_intrinsic_widths(b);
                    let first = std::mem::take(&mut indented);
                    if wrap_before && !first {
                        min = min.max(unbreakable - hang);
                        unbreakable = rest_indent;
                    }
                    let gap = bidi.as_ref().map_or(0., |levels| levels.atomic_gap(b));
                    if !wrap_before {
                        unbreakable += gap;
                    }
                    line += gap + atomic_max;
                    collapsed = 0.;
                    unbreakable += std::mem::take(&mut opening) + atomic_min;
                    hang = 0.0;
                }
                Item::Text(b, before) => {
                    let style = &tree.get(b).style;
                    let wrap = wraps(style);
                    let emergency_min = effective_overflow_wrap(style) == OverflowWrap::Anywhere;
                    indented &= text_of(tree, b).is_empty();
                    if let Some(ids) = ruby.get(&b) {
                        let segments = self.segments(b, &tree.get(id).style, bidi.as_ref());
                        let before_gap = segments.first().map_or(0., |s| s.whole.before);
                        let base = segments.iter().map(|s| s.whole.width + s.whole.before).sum::<f32>() - before_gap;
                        let width = base.max(self.measure_ruby(ids).width);
                        let gap = before_gap + autospace.before(text_of(tree, b), style);
                        if before != Boundary::None
                            && let Some(marker) = hyphen_width
                        {
                            let marker = if before == Boundary::Hyphen { marker } else { 0. };
                            min = min.max(unbreakable - hang + marker);
                            unbreakable = rest_indent;
                        } else {
                            unbreakable += gap;
                        }
                        unbreakable += std::mem::take(&mut opening) + width;
                        line += gap + width;
                        hang = 0.;
                        hyphen_width = Some(0.);
                        collapsed = 0.;
                        continue;
                    }
                    let ch = self.font_info(style).ch;
                    for (i, segment) in self.segments(b, &tree.get(id).style, bidi.as_ref()).iter().enumerate() {
                        let may_break = hyphen_width.is_some()
                            && if i == 0 {
                                before.ordinary() || before == Boundary::Emergency(OverflowWrap::Anywhere)
                            } else {
                                wrap && segment.whole.regular
                            };
                        if may_break {
                            let marker = if i != 0 || before == Boundary::Hyphen {
                                hyphen_width.unwrap_or_default()
                            } else {
                                0.
                            };
                            min = min.max(unbreakable - hang + marker);
                            unbreakable = rest_indent;
                        }
                        unbreakable += std::mem::take(&mut opening);
                        let whole = segment.whole.at(text_of(tree, b), line + segment.whole.before, ch);
                        let gap = whole.before + autospace.before(&text_of(tree, b)[whole.start..whole.end], style);
                        line += gap;
                        if !may_break {
                            unbreakable += gap;
                        }
                        if segment.parts.is_empty()
                            || (style.line_break != LineBreak::Anywhere
                                && style.word_break != WordBreak::BreakAll
                                && !emergency_min)
                        {
                            unbreakable += segment.whole.at(text_of(tree, b), unbreakable, ch).width;
                        } else {
                            for (j, part) in segment.parts.iter().enumerate() {
                                if j != 0 && (part.regular || emergency_min) {
                                    min = min.max(unbreakable - hang);
                                    unbreakable = rest_indent;
                                } else if j != 0 {
                                    unbreakable += part.before;
                                }
                                unbreakable += part.width;
                                hang = part.trailing;
                            }
                        }
                        line += whole.width;
                        collapsed = if collapses_spaces(style.white_space) {
                            whole.hanging_width(collapsed + gap)
                        } else {
                            0.
                        };
                        hang = whole.hanging_width(hang + if may_break { 0. } else { gap });
                        hyphen_width = match &segment.hyphen {
                            Some(_) if style.word_break == WordBreak::AutoPhrase => None,
                            Some(h) => Some(h.run.width),
                            None => Some(0.),
                        };
                    }
                }
            }
        }
        max = max.max(line - collapsed);
        // Measure a word at the next break, after any closing inline
        // margins. A negative end margin can reduce its contribution.
        min = min.max(unbreakable - hang);
        (min, max.max(min), line - collapsed)
    }
}

/// The direction of a paragraph with `unicode-bidi: plaintext`, unless it has no strong character:
/// then its lines keep that of the paragraph before it, or of the block (css-text-3 #bidi-linebox).
fn strong_direction(tree: &BoxTree, paragraph: &[Item]) -> Option<CssDirection> {
    let strong = paragraph.iter().find_map(|item| match item {
        Item::Text(id, _) => lhtml_text::unicode::paragraph_direction(text_of(tree, *id)),
        _ => None,
    })?;
    Some(match strong {
        Direction::Rtl => CssDirection::Rtl,
        Direction::Ltr => CssDirection::Ltr,
    })
}

// A logical boundary travels with its adjacent runs through UAX #9 L2.
// A gap reverses with them exactly when BOTH sides reverse. This also
// identifies the visual neighbours of a split inline before soft wrapping.
fn spaced_order(levels: &[u8], tabs: Vec<usize>) -> Vec<usize> {
    let mut slots = Vec::with_capacity(levels.len() * 2);
    for (i, &level) in levels.iter().enumerate() {
        if i != 0 {
            slots.push(level.min(levels[i - 1]));
        }
        slots.push(level);
    }
    if tabs.is_empty() {
        return reorder_line(&slots);
    }
    // A tab and its two adjoining boundaries stay fixed.
    let mut order: Vec<_> = (0..slots.len()).collect();
    let mut start = 0;
    for end in tabs.into_iter().map(|i| (2 * i).saturating_sub(1)).chain([slots.len()]) {
        if start < end {
            for (at, i) in reorder_line(&slots[start..end]).into_iter().enumerate() {
                order[start + at] = start + i;
            }
        }
        start = end + 3;
    }
    order
}

#[derive(Default)]
struct Tracking {
    // Only leaf and direction changes need an entry. Inside a directional
    // run the shaper has already used that text's own letter-spacing.
    before: HashMap<usize, f32>,
}

impl Tracking {
    fn gap(&self, base: usize, text: &str, byte: usize, previous: Option<usize>, spacing: f32) -> f32 {
        self.before.get(&(base + byte)).copied().unwrap_or_else(|| {
            if previous.is_some_and(|start| lhtml_text::unicode::suppress_tracking(text, start..byte)) {
                0.
            } else {
                spacing
            }
        })
    }

    fn needed(tree: &BoxTree, root: BoxId, items: &[Item]) -> bool {
        tree.get(root).style.letter_spacing != 0.
            || items.iter().any(
                |item| matches!(*item, Item::Start(b) | Item::Text(b, _) if tree.get(b).style.letter_spacing != 0.),
            )
    }

    fn new(tree: &BoxTree, root: BoxId, items: &[Item], bidi: &ParagraphLevels) -> Self {
        let mut spacing = Self::default();
        if !Self::needed(tree, root, items) {
            return spacing;
        }
        let mut parents = HashMap::new();
        let mut stack = vec![root];
        for paragraph in items.split(|item| matches!(item, Item::Break(_))) {
            let mut runs = Vec::new();
            let mut levels = Vec::new();
            let mut tabs = Vec::new();
            for item in paragraph {
                match *item {
                    Item::Start(b) => {
                        parents.insert(b, (stack.len(), *stack.last().unwrap()));
                        stack.push(b);
                    }
                    Item::End(_) => {
                        stack.pop();
                    }
                    Item::Atomic { id, .. } => {
                        parents.insert(id, (stack.len(), *stack.last().unwrap()));
                        let byte = bidi.starts[&id];
                        runs.push((id, byte, true, false));
                        levels.push(bidi.levels[byte]);
                    }
                    Item::Text(id, _) => {
                        parents.insert(id, (stack.len(), *stack.last().unwrap()));
                        let mut previous = None;
                        for (i, c) in text_of(tree, id).char_indices() {
                            if c == SOFT_HYPHEN || c != '\t' && lhtml_text::unicode::zero_width_control(c) {
                                continue;
                            }
                            let byte = bidi.starts[&id] + i;
                            let level = bidi.levels[byte];
                            let cursive = lhtml_text::unicode::cursive_letter(c);
                            if c == '\t' {
                                tabs.push(runs.len());
                            } else if previous == Some((level, cursive)) {
                                continue;
                            }
                            runs.push((id, byte, false, cursive));
                            levels.push(level);
                            previous = (c != '\t').then_some((level, cursive));
                        }
                    }
                    _ => {}
                }
            }
            if let Some(&(_, byte, _, _)) = runs.first() {
                spacing.before.insert(byte, 0.);
            }
            let order = spaced_order(&levels, tabs.clone());
            for i in (1..order.len()).step_by(2) {
                let (mut left, _, atom, cursive) = runs[order[i - 1] / 2];
                let (mut right, _, other_atom, _) = runs[order[i + 1] / 2];
                let mut gap = 0.;
                if !(cursive || atom && other_atom || tabs.binary_search(&(order[i - 1] / 2)).is_ok()) {
                    while left != right {
                        let depth = |b| parents.get(&b).map_or(0, |(d, _)| *d);
                        if depth(left) >= depth(right) {
                            left = parents[&left].1;
                        } else {
                            right = parents[&right].1;
                        }
                    }
                    gap = tree.get(left).style.letter_spacing;
                }
                let byte = runs[order[i].div_ceil(2)].1;
                spacing.before.insert(byte, gap);
            }
        }
        spacing
    }
}

// Resolve the complete logical stream before wrapping. Inline edges and
// positioned containers have geometry but no character in this stream.
struct ParagraphLevels {
    tracking: Tracking,
    starts: std::collections::HashMap<BoxId, usize>,
    levels: Vec<u8>,
    /// Where each paragraph starts in the stream, and its embedding level.
    bases: Vec<(usize, u8)>,
    /// Where the isolate controls sit in the stream, in order.
    isolates: Vec<usize>,
}
impl ParagraphLevels {
    /// The level that parts the characters before and after `gap`: an isolate's initiator
    /// and its end keep the level around it (UAX #9 X5a, X6a), so rule L2 cannot reverse
    /// neighbours of a higher level together across them.
    fn isolate_level(&self, gap: std::ops::Range<usize>) -> Option<u8> {
        let first = self.isolates.partition_point(|&at| at < gap.start);
        self.isolates[first..]
            .iter()
            .take_while(|&&at| at < gap.end)
            .map(|&at| self.levels[at])
            .min()
    }

    /// Whether the levels can decide which of two mirrored characters is drawn. What is shaped to
    /// measure the text is drawn later.
    fn turn_glyphs(tree: &BoxTree, root: BoxId, items: &[Item]) -> bool {
        let rtl = |id| tree.get(id).style.direction == CssDirection::Rtl;
        let turned = rtl(root)
            || items.iter().any(|item| match *item {
                Item::Start(id) => rtl(id),
                Item::Text(id, _) => !text_of(tree, id).is_ascii(),
                _ => false,
            });
        turned
            && items
                .iter()
                .any(|item| matches!(*item, Item::Text(id, _) if text_of(tree, id).contains(is_mirrored)))
    }

    /// The embedding level of the paragraph that holds the place `at`.
    fn base_level(&self, at: usize) -> u8 {
        let next = self.bases.partition_point(|&(start, _)| start <= at);
        next.checked_sub(1).map_or(0, |i| self.bases[i].1)
    }

    fn atomic_gap(&self, id: BoxId) -> f32 {
        self.tracking.before.get(&self.starts[&id]).copied().unwrap_or(0.)
    }

    fn new(tree: &BoxTree, root: BoxId, items: &[Item]) -> Self {
        let style = &tree.get(root).style;
        let control = |b, start| {
            let s = &tree.get(b).style;
            let rtl = s.direction == CssDirection::Rtl;
            match (s.unicode_bidi, start) {
                (UnicodeBidi::Embed, true) => {
                    if rtl {
                        "\u{202b}"
                    } else {
                        "\u{202a}"
                    }
                }
                (UnicodeBidi::Override, true) => {
                    if rtl {
                        "\u{202e}"
                    } else {
                        "\u{202d}"
                    }
                }
                (UnicodeBidi::Embed | UnicodeBidi::Override, false) => "\u{202c}",
                (UnicodeBidi::Isolate, true) => {
                    if rtl {
                        "\u{2067}"
                    } else {
                        "\u{2066}"
                    }
                }
                (UnicodeBidi::Isolate, false) => "\u{2069}",
                // FSI isolates the overridden text from surrounding neutrals.
                (UnicodeBidi::IsolateOverride, true) => {
                    if rtl {
                        "\u{2068}\u{202e}"
                    } else {
                        "\u{2068}\u{202d}"
                    }
                }
                (UnicodeBidi::IsolateOverride, false) => "\u{202c}\u{2069}",
                _ => "",
            }
        };

        let mut starts = std::collections::HashMap::new();
        let mut levels = Vec::new();
        let mut bases = Vec::new();
        let mut isolates = Vec::new();
        let mut open = Vec::new();
        // Of a plaintext paragraph P2 and P3 find it, left to right if no character is strong.
        let base = match style.direction {
            _ if style.unicode_bidi == UnicodeBidi::Plaintext => None,
            CssDirection::Rtl => Some(Direction::Rtl),
            CssDirection::Ltr => Some(Direction::Ltr),
        };
        for paragraph in items.split(|i| matches!(i, Item::Break(b) if ends_paragraph(tree, *b))) {
            let mut text = String::new();
            let rtl = style.direction == CssDirection::Rtl;
            if matches!(style.unicode_bidi, UnicodeBidi::Override | UnicodeBidi::IsolateOverride) {
                text.push(if rtl { '\u{202e}' } else { '\u{202d}' });
            }
            let mut push = |text: &mut String, control: &str| {
                if control.contains(['\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}']) {
                    // an override's end comes before its isolate's
                    isolates.push(levels.len() + text.len() + control.find('\u{2069}').unwrap_or(0));
                }
                text.push_str(control);
            };
            for &id in &open {
                push(&mut text, control(id, true));
            }
            for &item in paragraph {
                match item {
                    Item::Start(id) => {
                        open.push(id);
                        push(&mut text, control(id, true));
                    }
                    Item::End(id) => {
                        open.pop();
                        push(&mut text, control(id, false));
                    }
                    Item::Text(id, _) => {
                        starts.insert(id, levels.len() + text.len());
                        text.push_str(text_of(tree, id));
                    }
                    Item::Break(_) => text.push('\u{2028}'),
                    Item::Atomic { id, .. } => {
                        starts.insert(id, levels.len() + text.len());
                        text.push('\u{fffc}');
                    }
                    _ => {}
                }
            }
            let direction = base.or_else(|| lhtml_text::unicode::paragraph_direction(&text));
            bases.push((levels.len(), u8::from(direction == Some(Direction::Rtl))));
            for run in bidi_runs(&text, base) {
                levels.resize(levels.len() + run.range.len(), run.level);
            }
        }
        let mut bidi = Self {
            starts,
            levels,
            bases,
            isolates,
            tracking: Tracking::default(),
        };
        bidi.tracking = Tracking::new(tree, root, items, &bidi);
        bidi
    }
}

// Keep the original DOM and paint order, carrying each local origin through
// relatively positioned ancestors. Reorder whole clusters, including atoms.
fn inline_leaves<'a>(children: &'a mut [Fragment], origin: f32, out: &mut Vec<(&'a mut Fragment, f32)>) {
    for child in children {
        if matches!(child, Fragment::Text(_))
            || matches!(child,Fragment::Box(b) if matches!(b.kind,FragmentKind::InlineBlock|FragmentKind::Replaced))
        {
            out.push((child, origin));
        } else if let Fragment::Box(b) = child
            && b.kind == FragmentKind::Inline
            && !b.children.is_empty()
        {
            inline_leaves(Arc::make_mut(&mut b.children).as_mut_slice(), origin + b.content.x, out);
        }
    }
}

// Resolve levels paragraph-wide, but keep each measured tab stop fixed.
fn field_order(levels: &[u8], tabs: Vec<usize>) -> Vec<usize> {
    if tabs.is_empty() {
        return reorder_line(levels);
    }
    let mut order = Vec::with_capacity(levels.len());
    let mut start = 0;
    for tab in tabs {
        order.extend(reorder_line(&levels[start..tab]).into_iter().map(|i| start + i));
        order.push(tab);
        start = tab + 1;
    }
    order.extend(reorder_line(&levels[start..]).into_iter().map(|i| start + i));
    order
}

/// Where one line's texts and atomic inlines come from.
#[derive(Default)]
struct LineText {
    /// Their start in the paragraph's stream, in order.
    starts: Vec<usize>,
    /// The space `text-autospace` puts before a character on this line, by its place there.
    autospace: HashMap<usize, f32>,
    /// How much white space hangs out of a right-to-left line at its left end.
    hanging: f32,
}

fn place_line(children: &mut [Fragment], line: &LineText, bidi: &ParagraphLevels, continuation: bool) {
    let levels = &bidi.levels;
    let base = line.starts.first().map_or(0, |&start| bidi.base_level(start));
    // Neutral text goes from left to right and hangs on the right, also in a line of the other
    // direction, which only aligns it.
    let hanging = if base == 1 { line.hanging } else { 0. };
    let mut leaves = Vec::new();
    inline_leaves(children, 0., &mut leaves);
    // UAX #9 L1: white space at the end of the line has the paragraph's level, whatever is
    // around it. It can span several text leaves, including isolated tabs. Collapsible space is
    // gone there (CSS Text §4.1.2): what the source run keeps of it stays behind the text.
    let gone = |t: &TextFragment| collapses_spaces(t.style.white_space);
    let body = leaves
        .iter()
        .rposition(|(item, _)| match item {
            Fragment::Text(t) if hangs_at_line_end(&t.style) => !t.text.trim_end_matches([' ', '\t']).is_empty(),
            _ => true,
        })
        .map_or(0, |i| i + 1);
    let mut tabs = Vec::new();
    let mut clusters = Vec::new();
    let mut previous = None;
    let mut gaps = Vec::new();
    let tracked = !bidi.tracking.before.is_empty() || !line.autospace.is_empty();
    let mut tracking = Vec::new();
    let mut start = 0.;
    let mut following = None;
    for (i, ((item, origin), &offset)) in leaves.iter().zip(&line.starts).enumerate() {
        let rect = match item {
            Fragment::Text(t) => t.rect,
            Fragment::Box(b) => b.margin_box(),
            _ => unreachable!(),
        };
        let left = origin + rect.x;
        gaps.push(left - previous.unwrap_or(left));
        if i == 0 {
            start = left - hanging;
        }
        previous = Some(left + rect.width);
        if let Some(end) = following
            && let Some(level) = bidi.isolate_level(end..offset)
        {
            clusters.push((level, usize::MAX, Vec::new()));
            tracking.push(0.);
        }
        following = Some(
            offset
                + match item {
                    Fragment::Text(t) => t.text.len(),
                    _ => '\u{fffc}'.len_utf8(),
                },
        );
        match item {
            Fragment::Text(t) => {
                let end = if i >= body {
                    0
                } else if i + 1 == body && hangs_at_line_end(&t.style) {
                    t.text.trim_end_matches([' ', '\t']).len()
                } else {
                    t.text.len()
                };
                let mut indices: Vec<_> = (0..t.glyphs.len())
                    .filter(|&j| (t.glyphs[j].cluster as usize) < end || !gone(t))
                    .collect();
                indices.sort_by_key(|&j| t.glyphs[j].cluster);
                let mut previous_byte = None;
                for group in indices.chunk_by(|&a, &b| t.glyphs[a].cluster == t.glyphs[b].cluster) {
                    let byte = t.glyphs[group[0]].cluster as usize;
                    let level = if byte < end {
                        levels.get(offset + byte).copied().unwrap_or(0)
                    } else {
                        base
                    };
                    if byte < end && t.text.as_bytes().get(byte) == Some(&b'\t') {
                        tabs.push(clusters.len());
                    }
                    if tracked {
                        if t.text
                            .get(byte..)
                            .and_then(|s| s.chars().next())
                            .is_some_and(|c| c != '\t' && lhtml_text::unicode::zero_width_control(c))
                        {
                            continue;
                        }
                        let gap = bidi
                            .tracking
                            .gap(offset, &t.text, byte, previous_byte, t.style.letter_spacing);
                        let space = line.autospace.get(&(offset + byte)).copied().unwrap_or(0.);
                        tracking.push(gap + space);
                        if previous_byte.is_none() && i > 0 {
                            // The space stands inside the text after marks that belong to the letter
                            // before it, and have their glyph there.
                            gaps[i] -= if byte == 0 { gap + space } else { gap };
                        }
                        previous_byte = Some(byte);
                    }
                    clusters.push((level, i, group.to_vec()));
                }
            }
            Fragment::Box(_) => {
                if tracked {
                    let gap = bidi.tracking.before.get(&offset).copied().unwrap_or(0.);
                    tracking.push(gap);
                    if i > 0 {
                        gaps[i] -= gap;
                    }
                }
                clusters.push((levels[offset], i, Vec::new()));
            }
            _ => unreachable!(),
        }
    }
    // CSS Text 3 §4.1.1–2: collapse before wrapping, then trim the line
    // edges. A soft wrap can split a reversed run. Keep its separator
    // against the following outer run, otherwise L2 moves the only
    // surviving advance to the leading edge where it would be trimmed.
    if continuation
        && let Some(end) = clusters.iter().position(|c| c.0 == base)
        && let Some((level, i, glyphs)) = clusters[..end].iter_mut().rev().find(|(_, i, group)| {
            !matches!(leaves.get(*i), Some((Fragment::Text(t), _)) if group.iter().all(|&g| t.glyphs[g].advance == 0.))
        })
        && *level % 2 != base
        && let Some((Fragment::Text(t), _)) = leaves.get(*i)
        && gone(t)
        && let Some(&first) = glyphs.first()
        && t.text.as_bytes().get(t.glyphs[first].cluster as usize) == Some(&b' ')
    {
        *level = base;
    }
    let runs: Vec<_> = clusters.iter().map(|c| c.0).collect();
    if runs.iter().all(|&l| l == 0) {
        return;
    }
    let mut x = start;
    let mut lefts = vec![f32::INFINITY; leaves.len()];
    let order = if tracked {
        spaced_order(&runs, tabs)
    } else {
        field_order(&runs, tabs)
    };
    for mut index in order {
        if tracked {
            if index % 2 == 1 {
                x += tracking[index.div_ceil(2)];
                continue;
            }
            index /= 2;
        }
        let (level, i, group) = &clusters[index];
        let Some((item, origin)) = leaves.get_mut(*i) else {
            continue;
        };
        // A physical left edge precedes the visually leftmost cluster.
        x += std::mem::take(&mut gaps[*i]);
        match item {
            Fragment::Text(t) => {
                lefts[*i] = lefts[*i].min(x - *origin);
                // The first glyph that moves the pen stands on it. What is attached to that
                // glyph, before or after it, keeps its offset.
                let base = group.iter().position(|&j| t.glyphs[j].advance != 0.).unwrap_or(0);
                let mut pen = t.glyphs[group[base]].x;
                // Spacing comes after a word separator and its marks: on the left from right to
                // left, where the shaper's order left it on the right.
                let byte = t.glyphs[group[0]].cluster as usize;
                let spaced = t.text.get(byte..).is_some_and(|s| s.starts_with(word_separator));
                let lead = if level % 2 == 1 && spaced && base + 1 < group.len() {
                    t.glyphs[group[group.len() - 1]].advance
                } else {
                    0.
                };
                for &j in group {
                    let g = &mut t.glyphs[j];
                    g.x = x - *origin - t.rect.x + lead + (g.x - pen);
                    x += g.advance;
                    pen += g.advance;
                }
            }
            Fragment::Box(b) => {
                let r = b.margin_box();
                b.content.x += x - *origin - r.x;
                x += r.width;
            }
            _ => unreachable!(),
        }
    }
    for ((item, _), left) in leaves.into_iter().zip(lefts) {
        if let Fragment::Text(t) = item
            && left.is_finite()
        {
            set_left(t, left);
        }
    }
}

/// Moves the left edge of a text without moving its glyphs or the waves under them.
fn set_left(t: &mut TextFragment, left: f32) {
    let shift = left - t.rect.x;
    for g in &mut t.glyphs {
        g.x -= shift;
    }
    t.rect.x = left;
    if shift != 0. && !t.style.text_decorations.is_empty() {
        for d in Arc::make_mut(&mut Arc::make_mut(&mut t.style).text_decorations) {
            d.phase += shift;
        }
    }
}

/// A placeholder-only line preserves tree order but cannot separate margins
/// or supply an inline-block baseline. A real line can have zero height too.
pub(crate) fn is_placeholder_line(line: &LineFragment) -> bool {
    line.rect.height == 0.0 && line.baseline == 0.0 && holds_only_placeholders(line)
}

/// Whether there is something out of flow on the line and nothing else.
pub(crate) fn holds_only_placeholders(line: &LineFragment) -> bool {
    fn only_placeholders(children: &[Fragment], found: &mut bool) -> bool {
        children.iter().all(|child| match child {
            Fragment::Box(b) if b.style.position.is_absolute() => {
                *found = true;
                true
            }
            Fragment::Box(b) if b.kind == FragmentKind::Inline => only_placeholders(&b.children, found),
            _ => false,
        })
    }
    let mut found = false;
    only_placeholders(&line.children, &mut found) && found
}

/// Baselines relative to the fragment origin, synthesized at the border edge.
pub(crate) fn flex_baseline(b: &BoxFragment, last: bool) -> f32 {
    natural_flex_baseline(b, last).unwrap_or_else(|| b.border_box().bottom())
}

pub(crate) fn natural_flex_baseline(b: &BoxFragment, last: bool) -> Option<f32> {
    // Flex containers and columns of grid lanes know the items that give their baselines.
    let own = b.flex_baselines[usize::from(last)];
    if own.is_some() || crate::box_tree::uses_flex_layout(&b.style) {
        return own.map(|y| b.content.y + y);
    }
    // Columns have no baseline across the block axis of a horizontal container.
    if b.style.writing_mode != WritingMode::HorizontalTb {
        return None;
    }
    let line = |child: &Fragment| match child {
        Fragment::Line(l) if !is_placeholder_line(l) => Some(l.rect.y + l.baseline),
        Fragment::Box(b) if !b.style.position.is_absolute() && b.style.float == lhtml_css::properties::Float::None => {
            natural_flex_baseline(b, last)
        }
        _ => None,
    };
    // A rendered legend precedes the fieldset's anonymous content box.
    let children = &b.children[usize::from(b.border_gap.is_some()).min(b.children.len())..];
    let y = if last {
        children.iter().rev().find_map(line)
    } else {
        children.iter().find_map(line)
    };
    y.map(|y| b.content.y + y)
}

/// The baseline of the column that gives a vertical box its own, in its content box: the last
/// one of a block, the first one of a grid or a flex container.
pub(crate) fn column_baseline(b: &BoxFragment, first: bool, alphabetic: bool) -> Option<f32> {
    if b.style.writing_mode == WritingMode::HorizontalTb {
        return None;
    }
    use lhtml_css::properties::Display::{Flex, Grid, InlineFlex, InlineGrid};
    let first = first || matches!(b.style.display, Flex | Grid | InlineFlex | InlineGrid);
    let column = |child: &Fragment| match child {
        Fragment::Line(line) if !is_placeholder_line(line) => {
            Some(crate::flow::vertical::column_baseline(line, alphabetic))
        }
        Fragment::Box(b) if !b.style.position.is_absolute() => {
            column_baseline(b, first, alphabetic).map(|x| b.content.x + x)
        }
        _ => None,
    };
    if first {
        b.children.iter().find_map(column)
    } else {
        b.children.iter().rev().find_map(column)
    }
}

/// CSS 2.2 §10.8.1. An inline-block exports the baseline of its last
/// in-flow line box if block-axis overflow is visible. Clipping only
/// the inline ends of a line leaves its baseline intact. Otherwise, as for replaced
/// elements, use the bottom margin edge (not for a button). An inline-table exports the
/// baseline of its first row.
fn atomic_baseline(fragment: &BoxFragment) -> f32 {
    use lhtml_css::properties::Display;
    // CSS Align 3 §9.1: a column cannot export a horizontal line
    // baseline. An atomic inline synthesizes at its under margin edge.
    if fragment.style.writing_mode != WritingMode::HorizontalTb {
        return fragment.margin_box().height;
    }
    match fragment.style.display {
        Display::InlineFlex | Display::InlineGrid => {
            return natural_flex_baseline(fragment, false).unwrap_or_else(|| fragment.margin_box().height);
        }
        Display::InlineTable if fragment.children.iter().any(|f| matches!(f, Fragment::Line(_))) => {
            // Direct inline content represents a single anonymous cell when
            // there are no grid fragments. Its first line is the row baseline.
            return flex_baseline(fragment, false);
        }
        Display::InlineTable => {
            if let Some(y) = crate::flow::first_table_row_baseline(&fragment.children) {
                return fragment.content.y + y;
            }
        }
        _ => {}
    }
    // HTML §15.5.3: a button takes its baseline from its anonymous content
    // box, which does not clip, even when the button itself scrolls. A text
    // field's one line is its baseline in the same way.
    if fragment.style.overflow_y.clips() && !fragment.style.button_layout && !fragment.style.text_field {
        return fragment.margin_box().height;
    }
    // Whether `s` lays its children out in block flow (not as flex, grid or
    // table parts, whose items keep their own baselines).
    let flows = |s: &lhtml_css::ComputedValues| {
        matches!(
            s.display,
            Display::Block | Display::InlineBlock | Display::FlowRoot | Display::ListItem
        )
    };
    fn last_line(children: &[Fragment], flow: bool, flows: &dyn Fn(&lhtml_css::ComputedValues) -> bool) -> Option<f32> {
        children.iter().rev().find_map(|child| match child {
            Fragment::Line(line) if is_placeholder_line(line) => None,
            Fragment::Line(line) => Some(line.rect.y + line.baseline),
            Fragment::Box(b)
                if b.style.position.is_absolute() || b.style.float != lhtml_css::properties::Float::None =>
            {
                None
            }
            // A block child that clips its block axis gives its bottom margin
            // edge in place of its lines, as the inline-block itself would.
            Fragment::Box(b) if flow && b.style.overflow_y.clips() => Some(b.margin_box().bottom()),
            Fragment::Box(b) if b.style.writing_mode != WritingMode::HorizontalTb => None,
            Fragment::Box(b) => last_line(&b.children, flows(&b.style), flows).map(|y| b.content.y + y),
            Fragment::Text(_) => None,
        })
    }
    last_line(&fragment.children, flows(&fragment.style), &flows)
        .map_or_else(|| fragment.margin_box().height, |y| fragment.content.y + y)
}

/// The inline boxes still open after a line that is dropped.
fn carried_over(open: &[BoxId], spec: &LineSpec) -> Vec<BoxId> {
    let mut open = open.to_vec();
    for piece in &spec.pieces {
        match *piece {
            Piece::Start(b) => open.push(b),
            Piece::End(b) => {
                if let Some(at) = open.iter().rposition(|&o| o == b) {
                    open.remove(at);
                }
            }
            _ => {}
        }
    }
    open
}
