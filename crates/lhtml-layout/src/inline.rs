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
    NumericSpacing, OverflowWrap, TabSize, TextAlign, TextOrientation, UnicodeBidi, VerticalAlign, WhiteSpace,
    WordBreak, WritingMode,
};
use lhtml_text::unicode::{
    SOFT_HYPHEN, bidi_runs, break_all_opportunities, breakable_space, grapheme_boundaries, keep_all_opportunities,
    keep_hangul_opportunities, manual_opportunities, normal_opportunities, preserved_space_ends, reorder_line,
    script_runs, soft_hyphen_cluster_map,
};
use lhtml_text::{
    BreakOpportunity, Direction, FontFeature, FontQuery, Script, ShapeRequest, ShapedGlyph, ShapedRun, TABULAR_NUMS,
    TextSystem, pad_tabular_digits,
};

use crate::box_tree::{BoxId, BoxKind, BoxTree, LayoutBox, collapses_spaces, wraps};
use crate::flow::{Budget, ContainingBlock, Layout, border, margins_auto_zero, padding};
use crate::fragment::{BoxFragment, Fragment, FragmentKind, LineFragment, TextFragment};
use crate::{Rect, font_query};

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

#[derive(Clone, Copy, Default)]
struct Continuation {
    width: f32,
    hyphen_fit: f32,
}

#[derive(Clone, Debug)]
struct TextPiece {
    /// Byte offsets in the box's text.
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) width: f32,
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
    // A cached tab holds the stop interval. Resolve its advance only once
    // the preceding inlines and the actual line start are known.
    fn at<'a>(&'a self, text: &str, x: f32, em: f32) -> std::borrow::Cow<'a, Self> {
        if &text[self.start..self.end] != "\t" || self.width <= 0. {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut tab = self.clone();
        let mut advance = self.width - x.rem_euclid(self.width);
        if advance < em / 4. {
            advance += self.width;
        }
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
        if !text[self.start..self.end].ends_with(' ') {
            return 0.;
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
    Break(BoxId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Boundary {
    None,
    Emergency,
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
    previous: Option<(bool, f32)>,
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
        if !style.text_autospace || matches!(style.writing_mode, WritingMode::VerticalRl | WritingMode::VerticalLr) {
            return 0.;
        }
        let class = |c: char| {
            if matches!(
                CodePointMapData::<Script>::new().get(c),
                Script::Han | Script::Hiragana | Script::Katakana
            ) {
                Some(true)
            } else if Group::Letter
                .union(Group::Mark)
                .union(Group::DecimalNumber)
                .contains(CodePointMapData::<Gc>::new().get(c))
            {
                // Letters, marks and decimal digits that are not wide (css-text-4 §8.4.1).
                match CodePointMapData::<EastAsianWidth>::new().get(c) {
                    EastAsianWidth::Wide | EastAsianWidth::Fullwidth => None,
                    _ => Some(false),
                }
            } else {
                None
            }
        };
        // Accents and variation selectors belong to their base character.
        let accents = CodePointSetData::new::<Diacritic>();
        let skip = |c: char| accents.contains(c) || autospace_variation_selector(c);
        let last = text.chars().rev().find(|&c| !skip(c));
        self.previous = last.and_then(class).map(|ideograph| (ideograph, style.font_size));
        let first = text.chars().find(|&c| !skip(c)).and_then(class);
        match (previous, first) {
            (Some((true, size)), Some(false)) => size / 8.,
            (Some((false, _)), Some(true)) => style.font_size / 8.,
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

/// One line's pieces, before they are placed.
#[derive(Debug, Default)]
struct LineSpec {
    pieces: Vec<Piece>,
    ruby: HashMap<BoxId, Ruby>,
    /// The available band in the block, initially as tall as the strut.
    band: Rect,
    indent: f32,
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

    fn add_text(&mut self, piece: Piece, text: &TextPiece) {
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
                    if let Some(hyphen) = &cx.segments[&id].0[segment].hyphen {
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
            BoxKind::Text(_) => out.push(Item::Text(child, Boundary::None)),
            BoxKind::LineBreak => out.push(Item::Break(child)),
            _ if b.style.position.is_absolute() => out.push(Item::Placeholder(child)),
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
            Item::Placeholder(_) => continue,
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
    if b == Lb::ConditionalJapaneseStarter || matches!(right, '\u{301c}' | '\u{30a0}') {
        return style.word_break != WordBreak::KeepAll;
    }
    let wide = |c| {
        matches!(
            CodePointMapData::<Width>::new().get(c),
            Width::Wide | Width::Fullwidth | Width::Halfwidth
        )
    };
    style.line_break == LineBreak::Loose
        && (matches!(right, '\u{3005}' | '\u{303b}' | '\u{309d}'..='\u{309e}' | '\u{30fd}'..='\u{30fe}'
            | '\u{30fb}' | '\u{ff65}' | '\u{ff1a}' | '\u{ff1b}' | '\u{ff01}' | '\u{ff1f}')
            || a == Lb::Inseparable && b == Lb::Inseparable
            || b == Lb::PostfixNumeric && wide(right)
            || a == Lb::PrefixNumeric && wide(left))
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
    let opportunities = word_breaks(&joined, style);
    let soft_hyphen = left.ends_with(SOFT_HYPHEN);
    if (!soft_hyphen || left_style.hyphens != Hyphens::None)
        && !(style.word_break == WordBreak::BreakAll && between_prefixes(&joined, left.len()))
        && opportunities
            .binary_search_by_key(&left.len(), |&(offset, _)| offset)
            .is_ok()
    {
        if soft_hyphen && shows_hyphen(left_style) && wraps(left_style) {
            Boundary::Hyphen
        } else {
            Boundary::Ordinary
        }
    } else if effective_overflow_wrap(style) != OverflowWrap::Normal
        && grapheme_boundaries(&joined).binary_search(&left.len()).is_ok()
    {
        Boundary::Emergency
    } else {
        Boundary::None
    }
}

fn word_breaks(text: &str, style: &ComputedValues) -> Vec<(usize, BreakOpportunity)> {
    match style.word_break {
        WordBreak::Normal | WordBreak::BreakWord => normal_opportunities(text),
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
                for cluster in t.glyphs.chunk_by(|a, b| a.cluster == b.cluster) {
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
    block: &ComputedValues,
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
            Item::Placeholder(_) => {}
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
                width += cx.outer_intrinsic_widths(id).1;
                end = width + next.width;
            }
            Item::Text(b, before) => {
                if !boundary.get_or_insert(before).ordinary() {
                    return None;
                }
                let style = &tree.get(b).style;
                let text = text_of(tree, b);
                let segments = cx.segments(b, block);
                for segment in segments.iter() {
                    let whole = &segment.whole;
                    width += autospace.before(&text[whole.start..whole.end], style) + whole.width;
                }
                end = width + next.width - segments.last().map_or(0., |s| s.whole.trailing);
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

/// Logical advances. A block split can suppress an edge before line breaking.
pub(crate) fn inline_edges(b: &LayoutBox, cb_width: f32) -> (f32, f32) {
    let padding = padding(&b.style, cb_width);
    let border = border(&b.style);
    let margin = margins_auto_zero(&b.style, cb_width);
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
    let padding = padding(&b.style, width);
    let border = border(&b.style);
    let margin = margins_auto_zero(&b.style, width);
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

/// Intersect a line-break segment with the text box's script runs. Each request
/// has one script and language, while glyph clusters remain relative to the segment.
fn shape_segment(
    system: &mut dyn TextSystem,
    text: &str,
    range: Range<usize>,
    scripts: &[(Range<usize>, Script)],
    style: &ComputedValues,
    query: &FontQuery,
    size: f32,
) -> ShapedRun {
    let mut segment = ShapedRun::default();
    let spacing = style.word_spacing.resolve(Some(style.font_size));
    let tabular = style.font_variant_numeric.spacing == Some(NumericSpacing::TabularNums);
    let features: &[FontFeature] = if tabular { &[TABULAR_NUMS] } else { &[] };
    let first = scripts.partition_point(|(r, _)| r.end <= range.start);
    for (r, script) in &scripts[first..] {
        if r.start >= range.end {
            break;
        }
        let start = r.start.max(range.start);
        let source = &text[start..r.end.min(range.end)];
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
        let mut run = system.shape(&ShapeRequest {
            text: slice,
            font: query,
            size,
            direction: Direction::Ltr,
            script: Some(*script),
            language: style.language.as_deref(),
            features,
            letter_spacing: style.letter_spacing,
            size_adjust: crate::size_adjust(style),
        });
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
                            direction: Direction::Ltr,
                            script: Some(*script),
                            language: style.language.as_deref(),
                            features,
                            letter_spacing: style.letter_spacing,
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
        self.glyphs.extend(hyphen.run.glyphs.iter().map(|glyph| ShapedGlyph {
            cluster: start as u32,
            x: x + glyph.x,
            ..*glyph
        }));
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
        shape_segment(system, text, 0..text.len(), &script_runs(text), style, query, size)
    };
    if let Some(text) = &style.hyphenate_character {
        return Hyphen {
            run: shape(system, text),
            text: text.clone(),
        };
    }
    let mut text = "\u{2010}";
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
    run.width += space_words(&mut run.glyphs, text, || spacing);
}

/// Insert space after the entire shaped cluster so combining marks keep their
/// placement. The shaper has already applied letter spacing to its advances.
fn space_words(glyphs: &mut [ShapedGlyph], text: &str, mut next_spacing: impl FnMut() -> f32) -> f32 {
    let mut shift = 0.0;
    for cluster in glyphs.chunk_by_mut(|a, b| a.cluster == b.cluster) {
        for glyph in &mut *cluster {
            glyph.x += shift;
        }
        let last = cluster.last_mut().unwrap();
        let first_char = text.get(last.cluster as usize..).and_then(|s| s.chars().next());
        if first_char.is_some_and(word_separator) {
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

        let metrics = self
            .text
            .match_font(&font_query(style))
            .and_then(|font| self.text.metrics(font));
        let size = crate::used_font_size(style, metrics);
        let info = match metrics {
            Some(m) => FontInfo {
                size,
                ascent: m.ascent * size,
                descent: m.descent * size,
                line_gap: m.line_gap * size,
                underline_offset: m.underline_offset * size,
                underline_thickness: m.underline_thickness * size,
                strikeout_offset: m.strikeout_offset * size,
                strikeout_thickness: m.strikeout_thickness * size,
            },
            // no font at all: the fixed system's proportions
            None => FontInfo {
                size,
                ascent: 0.8 * size,
                descent: 0.2 * size,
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
    /// ascent and descent with half the leading on each side (CSS 2.1 10.8.1).
    pub(crate) fn line_parts(&mut self, style: &Arc<ComputedValues>) -> (f32, f32) {
        let font = self.font_info(style);
        let line_height = match style.line_height {
            ComputedLineHeight::Normal => font.ascent + font.descent + font.line_gap,
            ComputedLineHeight::Number(n) => lhtml_css::clamp_length(n * style.font_size),
            ComputedLineHeight::Px(px) => px,
        };
        let half_leading = (line_height - (font.ascent + font.descent)) / 2.0;
        (font.ascent + half_leading, font.descent + half_leading)
    }

    /// A text box's segments, shaped once per layout run.
    fn segments(&mut self, id: BoxId, block: &ComputedValues) -> Rc<Vec<Segment>> {
        if let Some((segments, truncated)) = self.segments.get(&id) {
            // The measurement that shaped this prefix may have been discarded.
            self.budget.truncated |= *truncated;
            return segments.clone();
        }
        let tree = self.tree;
        let text = text_of(tree, id);
        let style = tree.get(id).style.clone();
        let query = font_query(&style);
        let size = self.font_info(&style).size;
        let scripts = script_runs(text);
        // preserved spaces at a line's end hang except under break-spaces and pre
        let hangs = hangs_at_line_end(&style);
        let opportunities = if style.word_break == WordBreak::KeepAll && wraps(&style) {
            keep_all_opportunities(text)
        } else if style.word_break == WordBreak::KeepHangul && wraps(&style) {
            keep_hangul_opportunities(text)
        } else if style.word_break == WordBreak::Manual && wraps(&style) {
            manual_opportunities(text)
        } else {
            normal_opportunities(text)
        };
        let subdivisions = additional_breaks(text, &style);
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
        // Isolate tabs for position-dependent measurement. A cut before
        // a tab is not by itself a soft break.
        let break_spaces = style.white_space == WhiteSpace::BreakSpaces;
        if matches!(style.line_break, LineBreak::Normal | LineBreak::Loose) && wraps(&style) {
            for offset in grapheme_boundaries(text) {
                if let Some((a, b)) = text[..offset].chars().next_back().zip(text[offset..].chars().next())
                    && tailored_break(a, b, &style)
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
        let mut after_space = false;
        if break_spaces {
            ends.extend(preserved_space_ends(text));
        }
        ends.push(text.len());
        ends.sort_unstable();
        ends.dedup();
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
                            " ",
                            0..1,
                            &script_runs(" "),
                            block,
                            &font,
                            crate::used_font_size(block, metrics),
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
            } else {
                shape_segment(self.text, text, start..end, &scripts, &style, &query, size)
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
            let whole = TextPiece {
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
            let parts = split_at_breaks(&whole, &subdivisions[first..first + last], text, hangs, |range| {
                shape_segment(self.text, text, range, &scripts, &style, &query, size)
            });
            let hyphen = (wraps(&style) && shows_hyphen(&style) && slice.ends_with(SOFT_HYPHEN)).then(|| {
                let font = whole.glyphs.last().map(|g| g.font);
                hyphens
                    .entry(font)
                    .or_insert_with(|| Rc::new(shape_hyphen(self.text, &style, &query, size, font)))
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
                .then_some(segment.whole.width - segment.whole.trailing + segment.hyphen_fit);
        }
        let segments = Rc::new(segments);
        self.segments.insert(id, (segments.clone(), start < text.len()));
        segments
    }

    // Use the same start edge for breaking, intrinsic measurement and
    // positioning. A non-empty inline edge prevents punctuation hanging.
    fn indents(&mut self, style: &ComputedValues, items: &[Item], basis: Option<f32>) -> (f32, f32) {
        use icu_properties::{CodePointMapData, props::GeneralCategory as G};
        let (length, hanging) = style.text_indent;
        let amount = length.resolve(basis);
        let (mut first, rest) = if hanging { (0., amount) } else { (amount, 0.) };
        if style.hanging_punctuation.first {
            for item in items {
                match *item {
                    Item::Placeholder(_) => continue,
                    Item::Start(id) if inline_edges(self.tree.get(id), basis.unwrap_or(0.)).0 == 0. => continue,
                    Item::Text(id, _) => {
                        let Some(c) = text_of(self.tree, id).chars().next() else {
                            continue;
                        };
                        let opening = matches!(
                            CodePointMapData::<G>::new().get(c),
                            G::OpenPunctuation | G::InitialPunctuation | G::FinalPunctuation
                        ) || matches!(c, '"' | '\'' | '\u{3000}');
                        if opening && let Some(segment) = self.segments(id, style).first() {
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
        (first, rest)
    }

    /// Shape the reading as one run, independently of the base's
    /// decorations and shaping direction.
    fn ruby_text(&mut self, reading: BoxId) -> TextFragment {
        let b = self.tree.get(reading);
        let text = text_of(self.tree, reading);
        let size = self.font_info(&b.style).size;
        let run = self.text.shape(&ShapeRequest {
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
            size_adjust: crate::size_adjust(&b.style),
        });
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
        if !(style.text_wrap_balance && style.text_wrap_mode) || !self.floats.is_empty() {
            return self.inline_lines(id, cb, 0., true);
        }
        let clamp = self.clamp_for(id, style);
        if clamp.is_some_and(|(n, ..)| n >= crate::flow::CLAMP_PROBE / 2) {
            // A `line-clamp: auto` container is choosing its clamp: balance once it has.
            self.balance_deferred = true;
            return self.inline_lines(id, cb, 0., true);
        }
        // css-text-4 §6.1 `balance`, after the clamp (css-overflow-4 §4.3): the
        // narrowest wrap width that keeps the kept lines' content on as many lines,
        // with room for the marker.
        let budget = self.budget.clone();
        let mut marker_style = style.clone();
        if let Some((_, owner, _)) = clamp.filter(|&(_, owner, _)| owner != id) {
            Arc::make_mut(&mut marker_style).block_ellipsis = self.tree.get(owner).style.block_ellipsis.clone();
        }
        let reference = self.inline_lines(id, cb, 0., false);
        let lines = reference.iter().filter(|l| !is_placeholder_line(l)).count();
        let kept = clamp.map_or(lines, |(n, ..)| lines.min(n as usize));
        let content = |cx: &mut Self, mut lines: Vec<LineFragment>, squeeze: f32| {
            let count = lines.iter().filter(|l| !is_placeholder_line(l)).count();
            if let Some((n, _, follows)) = clamp
                && (count > n as usize || (count == n as usize && follows))
                && let Some(last) = lines
                    .iter_mut()
                    .filter(|l| !is_placeholder_line(l))
                    .nth((n as usize).saturating_sub(1))
            {
                let direction = last.direction;
                cx.clamp_marker(last, cb.width - squeeze, &marker_style, direction);
                // the marker, at the line's end, is no content that a wrap could keep
                if marker_style.block_ellipsis.as_deref().is_some_and(|m| !m.is_empty()) {
                    last.children.pop();
                }
            }
            kept_content(&lines, kept)
        };
        // Balancing never breaks inside a word that greedy wrapping kept whole.
        let narrowest = if effective_overflow_wrap(style) == OverflowWrap::Normal {
            0.
        } else {
            widest_word(&reference)
        };
        let target = content(self, reference, 0.);
        let (mut fits, mut over) = (0., (cb.width - narrowest).max(0.) + 0.01);
        if (2..=MAX_BALANCED_LINES).contains(&kept) && self.floats.is_empty() {
            while over - fits > 0.25 {
                let mid = (fits + over) / 2.;
                let lines = self.inline_lines(id, cb, mid, false);
                if content(self, lines, mid) == target {
                    fits = mid;
                } else {
                    over = mid;
                }
            }
        }
        self.budget = budget;
        self.inline_lines(id, cb, fits, true)
    }

    fn inline_lines(&mut self, id: BoxId, cb: ContainingBlock, squeeze: f32, clamp: bool) -> Vec<LineFragment> {
        let tree = self.tree;
        let (items, ruby) = inline_items(tree, id);
        let block_style = &tree.get(id).style;
        let continuations = self.word_continuations(&items, cb.width, block_style);
        let strut = if self.floats.is_empty() {
            0.0
        } else {
            let (above, below) = self.line_parts(block_style);
            above + below
        };
        let mut atomics = Vec::new();
        let mut open = Vec::new();
        let mut lines = Vec::new();
        let new_line = |y: f32| LineSpec {
            squeeze,
            ..LineSpec::new(y, cb.width, strut)
        };
        let mut line = new_line(0.);
        let (first_indent, rest_indent) = self.indents(block_style, &items, Some(cb.width));
        line.indent = first_indent;
        line.width = line.indent;
        // P2/P3 apply once per hard-break-delimited paragraph, including
        // when its first strong character is beyond the first soft wrap.
        let mut paragraphs = items.split(|i| matches!(i, Item::Break(_)));
        let mut next_direction = || {
            if block_style.unicode_bidi != UnicodeBidi::Plaintext {
                return block_style.direction;
            }
            let strong = paragraphs
                .next()
                .unwrap_or_default()
                .iter()
                .find_map(|item| match item {
                    Item::Text(id, _) => lhtml_text::unicode::paragraph_direction(text_of(tree, *id)),
                    _ => None,
                });
            if strong == Some(Direction::Rtl) {
                CssDirection::Rtl
            } else {
                CssDirection::Ltr
            }
        };
        let mut line_offsets = Vec::new();
        let mut readings = HashMap::new();
        let bidi = ParagraphLevels::new(tree, &items, block_style);
        let mut direction = next_direction();
        let mut clamp_direction = direction;
        let mut remaining = if clamp { self.clamp_limit(id, block_style) } else { None };
        let mut first_line = tree.first_lines.get(&id);
        let mut finish = |cx: &mut Self, spec: &mut LineSpec, atomics: &mut Vec<Option<BoxFragment>>| {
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
                *spec = new_line(spec.band.y);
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
            let line_style = if spec.forced.is_some() && !spec.has_content {
                first_line.unwrap_or(block_style)
            } else {
                block_style
            };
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
            if spec.forced.is_some() {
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
                    let font = cx.font_info(block_style);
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
                            scroll_thumb: None,
                            border_gap: None,
                            flex_baselines: [None; 2],
                        }),
                    );
                }
            }
            if let Some(id) = spec.forced {
                // A clearing br advances the next line below matching
                // floats, including when it is alone on the line.
                let floor = cx.floats.clear(tree.get(id).style.clear);
                fragment.rect.height = fragment.rect.height.max(floor - fragment.rect.y);
            }
            if empty {
                fragment.rect.height = 0.0;
                fragment.baseline = 0.0;
            }
            // Attach after bidi and clamping. A reading has no independent
            // advance or bidi level and must follow its base if reordered.
            for (base, reading) in spec.ruby.drain() {
                if let Some(node) = tree.get(base).node {
                    readings.insert(node, reading);
                }
            }
            *spec = new_line(fragment.rect.bottom());
            (spec.pieces, spec.width) = openings;
            spec.indent = rest_indent;
            spec.width += rest_indent;
            atomics.clear();
            line_offsets.push(offsets);
            lines.push(fragment);
            true
        };
        let mut autospace = Autospace::default();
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
                        && let Some((before, width)) =
                            avoided_width(self, &items[after..], &continuations[after..], b, cb.width, block_style)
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
                }
                Item::End(b) => {
                    line.pieces.push(Piece::End(b));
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
                Item::Atomic { id: b, wrap_before } => {
                    if !self.budget.take(1, 0) {
                        return lines;
                    }
                    let fragment = self.atomic(b, cb);
                    let margin = fragment.margin_box();
                    let advance = margin.width + continuations[item_index].width;
                    if wrap_before && line.has_content && !line.fits(advance) && !finish(self, &mut line, &mut atomics)
                    {
                        return lines;
                    }
                    line.start(self, advance, margin.height);
                    line.pieces.push(Piece::Atomic(atomics.len(), b));
                    atomics.push(Some(fragment));
                    line.has_content = true;
                    line.width += margin.width;
                    line.trailing = 0.0;
                }
                Item::Text(b, before) => {
                    let style = &tree.get(b).style;
                    let wrap = wraps(style);
                    let segments = self.segments(b, block_style);
                    if let Some(ids) = ruby.get(&b) {
                        let rt = self.measure_ruby(ids);
                        if rt
                            .levels
                            .iter()
                            .any(|r| !self.budget.take_node(r.node, 1) || !self.budget.take(1, r.glyphs.len()))
                        {
                            return lines;
                        }
                        let base = segments.iter().map(|s| s.whole.width).sum::<f32>();
                        let width = base.max(rt.width);
                        let gap = autospace.before(text_of(tree, b), style);
                        if line.has_content
                            && before != Boundary::None
                            && !line.fits(gap + width + continuations[item_index].width)
                        {
                            if before == Boundary::Hyphen {
                                line.end_with_hyphen(self);
                            }
                            if !finish(self, &mut line, &mut atomics) {
                                return lines;
                            }
                        }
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
                    for (i, segment) in segments.iter().enumerate() {
                        let may_break = if i == 0 {
                            before.ordinary()
                        } else {
                            wrap && segment.whole.regular
                        };
                        let whole = segment.whole.at(text_of(tree, b), line.width, style.font_size);
                        let gap = autospace.before(&text_of(tree, b)[whole.start..whole.end], style);
                        let width = whole.width - whole.trailing + gap;
                        let continuation = if i + 1 == segments.len() {
                            continuations[item_index]
                        } else {
                            Continuation::default()
                        };
                        let tail = continuation.width;
                        let fit_width = width + segment.hyphen_fit + continuation.hyphen_fit;
                        let has_regular_break = segment.parts.iter().skip(1).any(|part| part.regular);
                        // Only hanging spaces add nothing: they stay at the end of
                        // a line that already overflows instead of wrapping alone.
                        let ordinary_overflow =
                            may_break && !has_regular_break && fit_width + tail > 0. && !line.fits(fit_width + tail);
                        let emergency_overflow =
                            before == Boundary::Emergency && segment.parts.is_empty() && !line.fits(width);
                        if line.has_content && (ordinary_overflow || emergency_overflow) {
                            if ordinary_overflow && (i != 0 || before == Boundary::Hyphen) {
                                line.end_with_hyphen(self);
                            }
                            if !finish(self, &mut line, &mut atomics) {
                                return lines;
                            }
                        }
                        let first = segment.parts.first().map_or(fit_width + tail, |p| p.width - p.trailing);
                        line.start(self, first, 0.);
                        let piece = |part, gap| Piece::Text {
                            id: b,
                            segment: i,
                            part,
                            gap,
                        };
                        if segment.parts.is_empty() || line.fits(width + tail) {
                            let whole = segment.whole.at(text_of(tree, b), line.width, style.font_size);
                            let gap = if line.has_content { gap } else { 0. };
                            line.width += gap;
                            line.add_text(piece(None, gap), &whole);
                            continue;
                        }
                        let mut index = 0;
                        for group in regular_groups(&segment.parts) {
                            let width = group.iter().map(|p| p.width).sum::<f32>() - group[group.len() - 1].trailing;
                            let width = if index + group.len() == segment.parts.len() {
                                width + tail
                            } else {
                                width
                            };
                            if (index != 0 || may_break) && line.has_content && !line.fits(width) {
                                if index == 0 && (i != 0 || before == Boundary::Hyphen) {
                                    line.end_with_hyphen(self);
                                }
                                if !finish(self, &mut line, &mut atomics) {
                                    return lines;
                                }
                                line.start(self, group[0].width - group[0].trailing, 0.);
                            }
                            for part in group {
                                if line.has_content
                                    && !line.fits(part.width - part.trailing)
                                    && (index != 0 || before == Boundary::Emergency)
                                {
                                    if !finish(self, &mut line, &mut atomics) {
                                        return lines;
                                    }
                                    line.start(self, part.width - part.trailing, 0.);
                                }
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
        let reordered = bidi.levels.iter().any(|&level| level != 0);
        let mut first = 0;
        for paragraph in lines.split_inclusive_mut(|line| line.forced_break) {
            let offsets = &line_offsets[first..first + paragraph.len()];
            first += paragraph.len();
            if reordered && !place_wrapped(paragraph, offsets, &bidi, &mut self.budget) {
                for (line, offsets) in paragraph.iter_mut().zip(offsets) {
                    place_line(&mut line.children, offsets, &bidi);
                }
            }
        }
        if clamp {
            self.line_clamp(id, &mut lines, cb.width, clamp_direction);
        }
        resolve_decoration_insets(&mut lines);
        for line in &mut lines {
            self.annotate(&mut line.children, &mut readings);
        }
        lines
    }

    fn annotate(&mut self, children: &mut Vec<Fragment>, readings: &mut HashMap<lhtml_dom::NodeId, Ruby>) {
        let mut annotations = Vec::new();
        for child in children.iter_mut() {
            match child {
                Fragment::Text(t) => {
                    let mut extent = [0., 0.];
                    if let Some(ruby) = t.node.and_then(|node| readings.remove(&node)) {
                        let upright = t.upright_vertical();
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
                                t.rect.y
                                    + if under {
                                        -rt.font_size - *offset
                                    } else {
                                        t.font_size + *offset
                                    }
                            } else if under {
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
        use unicode_segmentation::UnicodeSegmentation;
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
                let offset = x + j as f32 * step + (step - style.letter_spacing - run.width) * 0.5;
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
    fn line_clamp(&mut self, id: BoxId, lines: &mut Vec<LineFragment>, width: f32, direction: CssDirection) {
        let style = &self.tree.get(id).style;
        let Some(max) = self.clamp_limit(id, style) else {
            return;
        };
        let mut kept = 0;
        let Some(cut) = lines.iter().position(|l| {
            if is_placeholder_line(l) {
                return false;
            }
            kept += 1;
            kept > max
        }) else {
            return;
        };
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
        // Forced breaks in a custom marker collapse even under white-space:pre.
        let forced = ['\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'];
        let marker = if marker.contains(forced) {
            let mut normalized = String::new();
            let mut in_break = false;
            for c in marker.chars() {
                let is_break = forced.contains(&c);
                if !in_break || !is_break {
                    normalized.push(if is_break { ' ' } else { c });
                }
                in_break = is_break;
            }
            Cow::Owned(normalized)
        } else {
            Cow::Borrowed(marker)
        };
        let size = self.font_info(style).size;
        let font = crate::font_query(style);
        let mut shape = |text: &str, direction| {
            self.text.shape(&ShapeRequest {
                text,
                font: &font,
                size,
                direction,
                script: None,
                language: style.language.as_deref(),
                features: &[],
                letter_spacing: style.letter_spacing,
                size_adjust: crate::size_adjust(style),
            })
        };
        // The marker is isolated in the line's direction (css-overflow-4 §5.1): its
        // bidi runs are shaped apart and drawn in visual order.
        let base = match direction {
            CssDirection::Rtl => Direction::Rtl,
            CssDirection::Ltr => Direction::Ltr,
        };
        let bidi = lhtml_text::unicode::bidi_runs(&marker, Some(base));
        if bidi.iter().all(|r| r.level == 0) {
            let run = shape(&marker, Direction::Ltr);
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
            let shaped = shape(&marker[piece.range.clone()], piece.direction());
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
    /// Horizontal lines only.
    /// On the first formatted line a `::first-line` style takes the block's place.
    pub(crate) fn ellipsize(
        &mut self,
        lines: &mut [LineFragment],
        width: f32,
        block: &Arc<ComputedValues>,
        first_line: Option<&Arc<ComputedValues>>,
        marker: &str,
    ) {
        let mut first_line = first_line;
        for line in lines {
            let style = if is_placeholder_line(line) {
                block
            } else {
                first_line.take().unwrap_or(block)
            };
            let direction = if is_placeholder_line(line) {
                block.direction
            } else {
                line.direction
            };
            let mut depths = unnest(&mut line.children);
            self.ellipsize_line(line, width, direction, None, (style, marker), &mut depths);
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
            // the text the cut falls in gives the ellipsis its style
            let crossing = line.children.iter().position(|c| match c {
                Fragment::Text(t) => t
                    .glyphs
                    .iter()
                    .any(|g| edge(t.rect.x + g.x, g.advance) > limit_line + 0.01),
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
                }
                if cut.is_none() {
                    if t.glyphs.is_empty() {
                        return false;
                    }
                    t.rect.width = t.glyphs.iter().map(|g| g.x + g.advance).fold(0., f32::max);
                    content = true;
                }
                for g in &t.glyphs {
                    end = end.max(edge(x + g.x, g.advance));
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
                || a.color != b.color)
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
    fn word_continuations(&mut self, items: &[Item], available: f32, block: &ComputedValues) -> Vec<Continuation> {
        let tree = self.tree;
        let mut widths = vec![Continuation::default(); items.len()];
        // Shape in document order, including when a font is first seen in a later span.
        for item in items {
            if let Item::Text(b, _) = item {
                self.segments(*b, block);
            }
        }
        let mut last = true;
        let mut following = None;
        // At a discretionary break, the previous text can either use its
        // replacement glyphs or fit this much farther without breaking.
        let mut after_hyphen = None;
        for (index, &item) in items.iter().enumerate().rev() {
            match item {
                Item::Text(b, before) => {
                    let segments = &self.segments[&b].0;
                    let continuation = &mut widths[index];
                    continuation.width = following.unwrap_or(0.0);
                    if let Some((hyphen, width)) =
                        segments.last().and_then(|s| s.hyphen.as_ref()).zip(after_hyphen.take())
                    {
                        continuation.hyphen_fit = hyphen.run.width.min(width);
                    }
                    // A hanging closing mark still paints at its full advance. Discount
                    // it only when fitting the final word, including across inline edges.
                    if last && tree.get(b).style.hanging_punctuation.last {
                        let text = text_of(tree, b);
                        if let Some((offset, c)) = text.char_indices().next_back()
                            && closing_mark(c)
                            && let Some(segment) = self.segments[&b].0.last()
                        {
                            continuation.width -= segment
                                .whole
                                .glyphs
                                .iter()
                                .filter(|g| segment.whole.start + g.cluster as usize == offset)
                                .map(|g| g.advance)
                                .sum::<f32>();
                            following = Some(continuation.width);
                        }
                    }
                    last = false;
                    let Some(first) = segments.first() else {
                        following = None;
                        continue;
                    };
                    let ordinary = first.parts.iter().skip(1).position(|part| part.regular);
                    let head = if let Some(pos) = ordinary {
                        let head = &first.parts[..=pos];
                        head.iter().map(|p| p.width).sum::<f32>() - head[pos].trailing
                    } else if segments.len() == 1 {
                        first.whole.width + continuation.width + continuation.hyphen_fit
                            - if following.is_none() { first.whole.trailing } else { 0. }
                    } else {
                        first.whole.width - first.whole.trailing + first.hyphen_fit
                    };
                    after_hyphen = (before == Boundary::Hyphen).then_some(head);
                    following = (!before.ordinary()).then_some(head);
                }
                Item::Start(b) => {
                    let edge = inline_edges(tree.get(b), available).0;
                    if let Some(width) = &mut following {
                        *width += edge;
                    }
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
                        *following.get_or_insert(0.) += edge;
                    }
                }
                Item::Atomic { .. } => {
                    last = false;
                    widths[index].width = following.take().unwrap_or(0.);
                    after_hyphen = None;
                }
                Item::Break(_) => {
                    last = false;
                    following = None;
                    after_hyphen = None;
                }
                Item::Placeholder(_) => {}
            }
        }
        widths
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
        let tree = self.tree;
        let (above, below) = self.line_parts(block);
        let mut groups = vec![Extent {
            above,
            below,
            bottom: false,
        }];
        let mut parents = vec![(0, 0.0, block)];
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
                    let style = &tree.get(b).style;
                    let (a, b) = self.line_parts(style);
                    (style, a, b)
                }
                Piece::Atomic(i, _) => {
                    let fragment = atomics[i].as_ref().unwrap();
                    let height = fragment.margin_box().height;
                    let baseline = atomic_baseline(fragment);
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
                    let style = &tree.get(id).style;
                    let (mut a, mut b) = self.line_parts(style);
                    let mut extra = spec.ruby.get(&id).map_or([0., 0.], |rt| rt.extent);
                    let has_mark = match &style.text_emphasis_style {
                        EmphasisStyle::None => false,
                        EmphasisStyle::Mark(s) => !s.is_empty(),
                        EmphasisStyle::Auto { .. } => true,
                    };
                    if has_mark {
                        let s = &self.segments[&id].0[segment];
                        let run = part.map_or(&s.whole, |p| &s.parts[p]);
                        if text_of(tree, id)[run.start..run.end].chars().any(takes_emphasis) {
                            let font = self.font_info(style);
                            extra[emphasis_below(style) as usize] += (font.ascent + font.descent) * 0.5;
                        }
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
                        bottom: style.vertical_align == VerticalAlign::Bottom,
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
                            // As for ex lengths, approximate the x-height by half an em.
                            VerticalAlign::Middle => (above - below) * 0.5 - parent_style.font_size * 0.25,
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
        let height = groups.iter().map(|g| g.above + g.below).fold(0.0, f32::max);
        let baselines = positions
            .into_iter()
            .map(|(index, shift)| {
                let g = &groups[index];
                (if g.bottom { height - g.below } else { g.above }) + shift
            })
            .collect();
        (groups[0].above, height, baselines)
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
    fn justification_spaces(&self, spec: &LineSpec) -> Range<usize> {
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
                    let s = &self.segments[&id].0[segment];
                    let run = part.map_or(&s.whole, |p| &s.parts[p]);
                    for ch in text_of(tree, id)[run.start..run.end].chars() {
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
    ) -> (LineFragment, Vec<usize>) {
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
        let last = spec
            .pieces
            .iter()
            .rposition(|p| matches!(p, Piece::Text { .. } | Piece::Atomic(..)));
        let collapsed = match last.map(|i| &spec.pieces[i]) {
            Some(Piece::Text { id, segment, part, .. }) if collapses_spaces(tree.get(*id).style.white_space) => {
                let s = &self.segments[id].0[*segment];
                part.map_or(&s.whole, |p| &s.parts[p])
                    .collapsed_width(text_of(tree, *id))
            }
            _ => 0.,
        };
        // Shaping puts tracking on the physical right of each cell. Its
        // final advance belongs to the visual edge, even in an RTL run.
        let spacing = |id| {
            let s = &tree.get(id).style;
            if collapses_spaces(s.white_space) {
                s.letter_spacing
            } else {
                0.
            }
        };
        let mut edge = last;
        if spec
            .pieces
            .iter()
            .any(|p| matches!(p,Piece::Text{id,..} if spacing(*id)!=0.))
        {
            let mut owners = Vec::new();
            let mut levels = Vec::new();
            for (i, p) in spec.pieces.iter().enumerate() {
                match *p {
                    Piece::Text { id, segment, part, .. } => {
                        let s = &self.segments[&id].0[segment];
                        let run = part.map_or(&s.whole, |p| &s.parts[p]);
                        let text = &text_of(tree, id)[run.start..run.end];
                        let visible = if Some(i) == last && hangs_at_line_end(&tree.get(id).style) {
                            text.trim_end_matches([' ', '\t'])
                        } else {
                            text
                        };
                        for (byte, ch) in visible.char_indices() {
                            // Only the last tab field can own the visual end.
                            if ch == '\t' {
                                owners.clear();
                                levels.clear();
                                continue;
                            }
                            owners.push(i);
                            levels.push(bidi.levels[bidi.starts[&id] + run.start + byte]);
                        }
                    }
                    Piece::Atomic(_, id) => {
                        owners.push(i);
                        levels.push(bidi.levels[bidi.starts[&id]]);
                    }
                    _ => {}
                }
            }
            edge = reorder_line(&levels).last().map(|&i| owners[i]);
        }
        let tracking = match edge.map(|i| spec.pieces[i]) {
            Some(Piece::Text { id, .. }) => spacing(id),
            _ => 0.,
        };
        let trim = collapsed + tracking;
        // Preserved pre-wrap spaces only hang conditionally on a forced
        // or final line. On a soft wrap the entire suffix hangs.
        let preserved = matches!(last.map(|i| &spec.pieces[i]), Some(Piece::Text { id, .. })
            if tree.get(*id).style.white_space == WhiteSpace::Preserve);
        // Bidi placement already excludes hanging suffixes from the
        // reordered body. Keep its right edge anchored in RTL.
        let rtl = block_style.direction == CssDirection::Rtl;
        let hanging = if !rtl
            && preserved
            && (spec.final_line || spec.forced.is_some())
            && spec.width - tracking < spec.band.width
        {
            0.
        } else {
            spec.trailing.max(collapsed)
        };
        let free = spec.band.width - (spec.width - tracking - hanging);
        let align = if spec.final_line || spec.forced.is_some() {
            block_style.text_align_last.unwrap_or(match block_style.text_align {
                TextAlign::Justify => TextAlign::Start,
                other => other,
            })
        } else {
            block_style.text_align
        };
        let spaces =
            if matches!(align, TextAlign::Justify | TextAlign::JustifyAll) && block_style.justify_words && free > 0. {
                self.justification_spaces(spec)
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
            TextAlign::Start | TextAlign::Justify | TextAlign::JustifyAll if rtl && spaces.is_empty() => free,
            TextAlign::Center => free.max(0.) / 2.,
            _ => 0.,
        };
        if !rtl {
            x += spec.indent;
        }
        let line_start = x;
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
        let mut offsets = Vec::new();
        for &b in open.iter() {
            let baseline = positions.next().unwrap();
            children.push(Fragment::Box(self.inline_fragment(
                b,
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
        for (index, (piece, baseline)) in spec.pieces.iter().zip(positions).enumerate() {
            match *piece {
                Piece::Start(b) => {
                    children.push(Fragment::Box(self.inline_fragment(
                        b,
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
                        let mut piece = self.inline_fragment(b, start, x, (starts_here, true), baseline, cb_width);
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
                    let segments = self.segments(id, block_style);
                    let cached = &segments[segment];
                    let segment = part.map_or(&cached.whole, |index| &cached.parts[index]);
                    let mut segment = segment.at(text_of(tree, id), x - line_origin, tree.get(id).style.font_size);
                    let text = &text_of(tree, id)[segment.start..segment.end];
                    if expansion > 0. && text.contains(word_separator) {
                        // Keep cached shaping intact. Bidi placement uses advances
                        // while unreordered lines use the glyph positions directly.
                        let run = segment.to_mut();
                        let extra = space_words(&mut run.glyphs, text, || {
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
                            let font = self.font_info(&b.style);
                            let mut style = b.style.clone();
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
                                d.line_width = spec.width - trim - spec.indent + if expansion > 0. { free } else { 0. };
                            }
                            layers.extend(
                                stack
                                    .iter()
                                    .map(|&(id, _, start, _, y)| (&tree.get(id).style, start, y))
                                    .filter_map(|(owner, start, y)| {
                                        let mut d = self.decoration(owner, owner, y - baseline)?;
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
                            offsets.push(bidi.starts[&id] + segment.start);
                            last_text = Some((id, children.len() - 1, segment.start));
                        }
                    }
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
                    if last == Some(index) || edge == Some(index) {
                        if let Some(Fragment::Text(t)) = children.last_mut()
                            && !t.style.text_decorations.is_empty()
                        {
                            let decorated = Arc::make_mut(&mut t.style);
                            decorated.decoration_end = last == Some(index);
                            if last == Some(index) {
                                decorated.decoration_trim += collapsed;
                            }
                            if edge == Some(index) {
                                decorated.decoration_trim += tracking;
                            }
                        }
                        if last == Some(index) {
                            x -= trim;
                        }
                    }
                }
                Piece::Placeholder(id) => {
                    // A hypothetical block starts at the containing block's edge,
                    // even when its placeholder follows text on this line.
                    let (static_x, static_y) = if tree.get(id).style.inline_before_blockification {
                        (x, 0.)
                    } else if first.is_some_and(|i| i < index) {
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
                    offsets.push(bidi.starts[&id]);
                    if let Some(mut fragment) = atomics[i].take() {
                        let margin_box = fragment.margin_box();
                        fragment.content.x += x;
                        fragment.content.y += baseline - atomic_baseline(&fragment);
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
            let mut piece = self.inline_fragment(b, start, x, (starts_here, false), baseline, cb_width);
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
        id: BoxId,
        start: f32,
        end: f32,
        ends: (bool, bool),
        baseline: f32,
        cb_width: f32,
    ) -> BoxFragment {
        let b = self.tree.get(id);
        let style = b.style.clone();
        let mut padding = padding(&style, cb_width);
        let mut border = border(&style);
        let mut margin = margins_auto_zero(&style, cb_width);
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
            scroll_thumb: None,
            border_gap: None,
            flex_baselines: [None; 2],
        }
    }

    /// Inline content's min-content width (its widest unbreakable piece) and max-content
    /// width (its widest line when only forced breaks break it).
    pub(crate) fn inline_intrinsic_widths(&mut self, id: BoxId) -> (f32, f32) {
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
        let (first_indent, rest_indent) = self.indents(&tree.get(id).style, &items, None);
        let (mut line, mut unbreakable, mut hang) = (cap_max + first_indent, first_indent, 0.0f32);
        // Max-content has no soft wraps. Preserved spaces count even
        // when they would hang at a min-content soft break.
        let mut collapsed = 0.;
        // Charge an opening edge to its first unbreakable segment, after
        // any break opportunity between it and the preceding content.
        let mut opening = 0.;
        let mut hyphen_width = 0.;
        let mut autospace = Autospace::default();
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
                    hyphen_width = 0.;
                    max = max.max(line - collapsed);
                    collapsed = 0.;
                    min = min.max(unbreakable + std::mem::take(&mut opening) - hang);
                    (line, unbreakable, hang) = (rest_indent, rest_indent, 0.0);
                }
                Item::Placeholder(_) => {}
                Item::Atomic { id: b, wrap_before } => {
                    hyphen_width = 0.;
                    let (atomic_min, atomic_max) = self.outer_intrinsic_widths(b);
                    if wrap_before {
                        min = min.max(unbreakable - hang);
                        unbreakable = rest_indent;
                    }
                    line += atomic_max;
                    collapsed = 0.;
                    unbreakable += std::mem::take(&mut opening) + atomic_min;
                    hang = 0.0;
                }
                Item::Text(b, before) => {
                    let style = &tree.get(b).style;
                    let wrap = wraps(style);
                    let emergency_min = effective_overflow_wrap(style) == OverflowWrap::Anywhere;
                    if let Some(ids) = ruby.get(&b) {
                        let base = self
                            .segments(b, &tree.get(id).style)
                            .iter()
                            .map(|s| s.whole.width)
                            .sum::<f32>();
                        let width = base.max(self.measure_ruby(ids).width);
                        let gap = autospace.before(text_of(tree, b), style);
                        if before != Boundary::None {
                            let marker = if before == Boundary::Hyphen { hyphen_width } else { 0. };
                            min = min.max(unbreakable - hang + marker);
                            unbreakable = rest_indent;
                        } else {
                            unbreakable += gap;
                        }
                        unbreakable += std::mem::take(&mut opening) + width;
                        line += gap + width;
                        hang = 0.;
                        hyphen_width = 0.;
                        collapsed = 0.;
                        continue;
                    }
                    for (i, segment) in self.segments(b, &tree.get(id).style).iter().enumerate() {
                        let may_break = if i == 0 {
                            before.ordinary() || before == Boundary::Emergency && emergency_min
                        } else {
                            wrap && segment.whole.regular
                        };
                        if may_break {
                            let marker = if i != 0 || before == Boundary::Hyphen {
                                hyphen_width
                            } else {
                                0.
                            };
                            min = min.max(unbreakable - hang + marker);
                            unbreakable = rest_indent;
                        }
                        unbreakable += std::mem::take(&mut opening);
                        let whole = segment.whole.at(text_of(tree, b), line, style.font_size);
                        let gap = autospace.before(&text_of(tree, b)[whole.start..whole.end], style);
                        line += gap;
                        if !may_break {
                            unbreakable += gap;
                        }
                        if segment.parts.is_empty()
                            || (style.line_break != LineBreak::Anywhere
                                && style.word_break != WordBreak::BreakAll
                                && !emergency_min)
                        {
                            unbreakable += segment.whole.at(text_of(tree, b), unbreakable, style.font_size).width;
                        } else {
                            for (j, part) in segment.parts.iter().enumerate() {
                                if j != 0 && (part.regular || emergency_min) {
                                    min = min.max(unbreakable - hang);
                                    unbreakable = rest_indent;
                                }
                                unbreakable += part.width;
                                hang = part.trailing;
                            }
                        }
                        line += whole.width;
                        collapsed = if collapses_spaces(style.white_space) {
                            whole.hanging_width(collapsed)
                        } else {
                            0.
                        };
                        hang = whole.hanging_width(hang);
                        hyphen_width = segment.hyphen.as_ref().map_or(0., |h| h.run.width);
                    }
                }
            }
        }
        max = max.max(line - collapsed);
        // Measure a word at the next break, after any closing inline
        // margins. A negative end margin can reduce its contribution.
        min = min.max(unbreakable - hang);
        (min, max.max(min))
    }
}

// Resolve the complete logical stream before wrapping. Inline edges and
// positioned containers have geometry but no character in this stream.
struct ParagraphLevels {
    starts: std::collections::HashMap<BoxId, usize>,
    levels: Vec<u8>,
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

    /// Whether the isolates in `gap` keep what is around it from being reversed together.
    fn parts(&self, gap: std::ops::Range<usize>) -> bool {
        let level = |at: Option<usize>| at.and_then(|at| self.levels.get(at).copied()).unwrap_or(0);
        let around = level(gap.start.checked_sub(1)).min(level(Some(gap.end)));
        self.isolate_level(gap).is_some_and(|l| l < around)
    }

    fn new(tree: &BoxTree, items: &[Item], style: &ComputedValues) -> Self {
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
        let mut isolates = Vec::new();
        let mut open = Vec::new();
        for paragraph in items.split(|i| matches!(i, Item::Break(_))) {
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
                    Item::Atomic { id, .. } => {
                        starts.insert(id, levels.len() + text.len());
                        text.push('\u{fffc}');
                    }
                    _ => {}
                }
            }
            let base = if style.unicode_bidi == UnicodeBidi::Plaintext {
                None
            } else if rtl {
                Some(Direction::Rtl)
            } else {
                Some(Direction::Ltr)
            };
            for run in bidi_runs(&text, base) {
                levels.resize(levels.len() + run.range.len(), run.level);
            }
        }
        Self {
            starts,
            levels,
            isolates,
        }
    }
}

// A mixed directional run can straddle a soft wrap. Use paragraph visual
// order when it preserves every measured line and break opportunity.
// Otherwise keep the breaker's geometry and apply L2 within each line.
// Never split a cluster or move a positioned or decorated box between lines.
fn place_wrapped(
    lines: &mut [LineFragment],
    offsets: &[Vec<usize>],
    bidi: &ParagraphLevels,
    budget: &mut Budget,
) -> bool {
    let levels = &bidi.levels;
    if lines.len() < 2 {
        return false;
    }
    let mut sources = Vec::new();
    let mut ranks = Vec::new();
    let mut slots = Vec::new();
    let mut metrics = None;
    let mut following = None;
    for (row, (line, starts)) in lines.iter().zip(offsets).enumerate() {
        let mut starts = starts.iter();
        let index = slots.len();
        let mut end = None;
        for child in &line.children {
            match child {
                Fragment::Box(b)
                    if b.kind == FragmentKind::Inline
                        && b.children.is_empty()
                        && b.margin_box().width == b.content.width
                        && b.style.position == lhtml_css::properties::Position::Static =>
                {
                    continue;
                }
                Fragment::Text(t) if t.style.text_decorations.is_empty() && collapses_spaces(t.style.white_space) => {
                    let Some(&base) = starts.next() else { return false };
                    if following.is_some_and(|end| bidi.parts(end..base)) {
                        return false;
                    }
                    following = Some(base + t.text.len());
                    let m = (line.baseline, t.baseline, t.rect.y, t.rect.height);
                    if metrics.replace(m).is_some_and(|old| old != m)
                        || end.is_some_and(|x: f32| (x - t.rect.x).abs() > FIT_EPSILON)
                    {
                        return false;
                    }
                    let mut x = t.rect.x;
                    let mut last = None;
                    for g in &t.glyphs {
                        if g.advance <= 0. || last.is_some_and(|c| c >= g.cluster) {
                            return false;
                        }
                        last = Some(g.cluster);
                        let byte = g.cluster as usize;
                        let Some(&level) = levels.get(base + byte) else {
                            return false;
                        };
                        ranks.push(level);
                        slots.push((row, x, g.advance));
                        sources.push((t, g, t.text.as_bytes().get(byte) == Some(&b' ')));
                        x += g.advance;
                    }
                    end = Some(x);
                }
                _ => return false,
            }
        }
        if index == slots.len() {
            return false;
        }
    }
    if ranks.iter().all(|&l| l == ranks[0]) {
        return false;
    }
    let order = reorder_line(&ranks);
    let mut destinations = vec![(0, 0.); slots.len()];
    let mut changed = false;
    for (i, &src) in order.iter().enumerate() {
        let (row, x, width) = slots[i];
        let (_, glyph, space) = sources[src];
        if (glyph.advance - width).abs() > FIT_EPSILON || (i + 1 < slots.len() && row != slots[i + 1].0 && !space) {
            return false;
        }
        destinations[src] = (row, x);
        changed |= slots[src].0 != row;
    }
    if !changed {
        return false;
    }
    let mut output: Vec<Vec<Fragment>> = vec![Vec::new(); lines.len()];
    let mut i = 0;
    while i < sources.len() {
        let (t, _, _) = sources[i];
        let row = destinations[i].0;
        let first = i;
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        while i < sources.len() && std::ptr::eq(t, sources[i].0) && destinations[i].0 == row {
            left = left.min(destinations[i].1);
            right = right.max(destinations[i].1 + sources[i].1.advance);
            i += 1;
        }
        let start = sources[first].1.cluster as usize;
        let end = if i < sources.len() && std::ptr::eq(t, sources[i].0) {
            sources[i].1.cluster as usize
        } else {
            t.text.len()
        };
        let Some(text) = t.text.get(start..end) else {
            return false;
        };
        if first > 0 && std::ptr::eq(t, sources[first - 1].0) && (!budget.take(1, 0) || !budget.take_node(t.node, 1)) {
            return false;
        }
        let glyphs = (first..i)
            .map(|j| ShapedGlyph {
                x: destinations[j].1 - left,
                cluster: sources[j].1.cluster - start as u32,
                ..*sources[j].1
            })
            .collect();
        output[row].push(Fragment::Text(TextFragment {
            node: t.node,
            style: t.style.clone(),
            rect: Rect {
                x: left,
                width: right - left,
                ..t.rect
            },
            baseline: t.baseline,
            font_size: t.font_size,
            emphasis: None,
            text: text.to_owned(),
            glyphs,
        }));
    }
    for (line, texts) in lines.iter_mut().zip(output) {
        line.children.retain(|c| !matches!(c, Fragment::Text(_)));
        line.children.extend(texts);
    }
    true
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

fn place_line(children: &mut [Fragment], offsets: &[usize], bidi: &ParagraphLevels) {
    let levels = &bidi.levels;
    let mut leaves = Vec::new();
    inline_leaves(children, 0., &mut leaves);
    // Preserved whitespace can span several text leaves, including isolated tabs.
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
    let mut start = 0.;
    let mut following = None;
    for (i, ((item, origin), &offset)) in leaves.iter().take(body).zip(offsets).enumerate() {
        let rect = match item {
            Fragment::Text(t) => t.rect,
            Fragment::Box(b) => b.margin_box(),
            _ => unreachable!(),
        };
        let left = origin + rect.x;
        gaps.push(left - previous.unwrap_or(left));
        if i == 0 {
            start = left;
        }
        previous = Some(left + rect.width);
        if let Some(end) = following
            && let Some(level) = bidi.isolate_level(end..offset)
        {
            clusters.push((level, usize::MAX, Vec::new()));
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
                let end = if i + 1 == body && hangs_at_line_end(&t.style) {
                    t.text.trim_end_matches([' ', '\t']).len()
                } else {
                    t.text.len()
                };
                let mut indices: Vec<_> = (0..t.glyphs.len())
                    .filter(|&j| (t.glyphs[j].cluster as usize) < end)
                    .collect();
                indices.sort_by_key(|&j| t.glyphs[j].cluster);
                for group in indices.chunk_by(|&a, &b| t.glyphs[a].cluster == t.glyphs[b].cluster) {
                    let byte = t.glyphs[group[0]].cluster as usize;
                    let level = levels.get(offset + byte).copied().unwrap_or(0);
                    if t.text.as_bytes().get(byte) == Some(&b'\t') {
                        tabs.push(clusters.len());
                    }
                    clusters.push((level, i, group.to_vec()));
                }
            }
            Fragment::Box(_) => clusters.push((levels[offset], i, Vec::new())),
            _ => unreachable!(),
        }
    }
    let runs: Vec<_> = clusters.iter().map(|c| c.0).collect();
    if runs.iter().all(|&l| l == 0) {
        return;
    }
    let mut x = start;
    let mut lefts = vec![f32::INFINITY; leaves.len()];
    for index in field_order(&runs, tabs) {
        let (_, i, group) = &clusters[index];
        let Some((item, origin)) = leaves.get_mut(*i) else {
            continue;
        };
        // A physical left edge precedes the visually leftmost cluster.
        x += std::mem::take(&mut gaps[*i]);
        match item {
            Fragment::Text(t) => {
                lefts[*i] = lefts[*i].min(x - *origin);
                for &j in group {
                    let g = &mut t.glyphs[j];
                    g.x = x - *origin - t.rect.x;
                    x += g.advance;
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
    }
}

/// A placeholder-only line preserves tree order but cannot separate margins
/// or supply an inline-block baseline. A real line can have zero height too.
pub(crate) fn is_placeholder_line(line: &LineFragment) -> bool {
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
    line.rect.height == 0.0 && line.baseline == 0.0 && only_placeholders(&line.children, &mut found) && found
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

/// CSS 2.2 §10.8.1. An inline-block exports the baseline of its last
/// in-flow line box if block-axis overflow is visible. Clipping only
/// the inline ends of a line leaves its baseline intact. Otherwise, as for replaced
/// elements, use the bottom margin edge (not for a button).
fn atomic_baseline(fragment: &BoxFragment) -> f32 {
    use lhtml_css::properties::Display;
    match fragment.style.display {
        Display::InlineFlex if fragment.style.writing_mode == lhtml_css::properties::WritingMode::HorizontalTb => {
            return natural_flex_baseline(fragment, false).unwrap_or_else(|| fragment.margin_box().height);
        }
        Display::InlineTable if fragment.children.iter().any(|f| matches!(f, Fragment::Line(_))) => {
            // Direct inline content represents a single anonymous cell when
            // there are no grid fragments. Its first line is the row baseline.
            return flex_baseline(fragment, false);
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
