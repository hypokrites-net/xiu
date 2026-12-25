//! CSS 2.2 §9.5. Exclusions live in the coordinates of one block
//! formatting context. Ordinary descendants share them through an origin
//! translation. Independent formatting contexts start with an empty list.

use lhtml_css::properties::{Clear, Direction, Display, Float, TextAlign};
use lhtml_css::values::ComputedLengthOrAuto;

use crate::box_tree::{BoxId, BoxKind, LayoutBox, wraps};
use crate::flow::{Layout, margins_auto_zero};
use crate::{BoxFragment, Edges, Fragment, FragmentKind, Point, Rect};

/// A float is not a line break (CSS 2.2 §9.5). Keep an unbreakable run
/// together in one anonymous block. Placement can then shorten its last
/// line if the float fits, or leave the float below the complete run.
pub(crate) fn defer_in_word(
    boxes: &[LayoutBox],
    children: Vec<BoxId>,
    parent: &lhtml_css::ComputedValues,
) -> Vec<BoxId> {
    // Look through inline boundaries, including the empty pieces generated
    // when a float is the first or last child of a span.
    fn scan(
        boxes: &[LayoutBox],
        id: BoxId,
        previous: &mut Option<BoxId>,
        check_breaks: bool,
        wrap_before: bool,
    ) -> bool {
        let b = &boxes[id.index()];
        if b.block_level || b.style.position.is_absolute() {
            *previous = None;
            return true;
        }
        match &b.kind {
            BoxKind::Inline | BoxKind::InlinePart { .. } => {
                // The common ancestor controls wrapping at each boundary.
                let before = *previous;
                let mut breaks = false;
                for &child in &b.children {
                    let wrap = if *previous == before {
                        wrap_before
                    } else {
                        wraps(&b.style)
                    };
                    breaks |= scan(boxes, child, previous, check_breaks && !breaks, wrap);
                }
                breaks
            }
            BoxKind::Text(text) if text.is_empty() => false,
            BoxKind::InlineBlock | BoxKind::Replaced(_) => {
                *previous = Some(id);
                wrap_before
            }
            BoxKind::Text(text) => {
                let Some(left) = previous.replace(id).filter(|_| check_breaks) else {
                    return false;
                };
                if !wrap_before && !wraps(&b.style) {
                    return false;
                }
                let prefix = match &boxes[left.index()].kind {
                    BoxKind::Text(t) => t.as_str(),
                    _ if wrap_before => return true,
                    _ => "",
                };
                let joined = [prefix, text].concat();
                lhtml_text::unicode::normal_opportunities(&joined)
                    .iter()
                    .any(|&(at, _)| {
                        at < joined.len()
                            && ((at == prefix.len() && wrap_before) || (at > prefix.len() && wraps(&b.style)))
                    })
            }
            _ => {
                *previous = None;
                true
            }
        }
    }

    let mut out = Vec::with_capacity(children.len());
    let mut pending = Vec::new();
    let mut previous = None;
    for child in children {
        if boxes[child.index()].is_float() && boxes[child.index()].block_level && previous.is_some() {
            pending.push(child);
            continue;
        }
        if scan(boxes, child, &mut previous, !pending.is_empty(), wraps(parent)) {
            out.append(&mut pending);
        }
        out.push(child);
    }
    out.append(&mut pending);
    out
}

#[derive(Default)]
pub(crate) struct Floats {
    pub(crate) origin: Point,
    /// First float moving with the adjoining ancestors, and the top
    /// margin already included in the provisional origin.
    pub(crate) adjoining: Option<(usize, f32)>,
    boxes: Vec<(Float, Rect)>,
}

impl Floats {
    pub(crate) fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.boxes.len()
    }

    /// A static inline position uses the start edge at its current height,
    /// without searching lower bands for room for the out-of-flow box.
    pub(crate) fn inline_start_shift(&self, y: f32, width: f32, rtl: bool) -> f32 {
        let start = if rtl { Float::Right } else { Float::Left };
        let top = self.origin.y + y;
        self.boxes
            .iter()
            .filter(|(side, r)| *side == start && r.y <= top && top < r.bottom() && r.width > 0.)
            .map(|(_, r)| {
                if rtl {
                    self.origin.x + width - r.x
                } else {
                    r.right() - self.origin.x
                }
            })
            .fold(0., f32::max)
    }

    pub(crate) fn translate_from(&mut self, index: usize, dx: f32, dy: f32) {
        for (_, rect) in &mut self.boxes[index..] {
            *rect = rect.translate(dx, dy);
        }
    }

    /// CSS 2.2 §9.5.2. Minimum local top below the requested floats.
    pub(crate) fn clear(&self, clear: Clear) -> f32 {
        self.clear_from(clear, 0)
    }

    pub(crate) fn clear_from(&self, clear: Clear, index: usize) -> f32 {
        if clear == Clear::None {
            return f32::NEG_INFINITY;
        }
        self.boxes[index..]
            .iter()
            .filter(|(side, _)| {
                matches!(
                    (clear, side),
                    (Clear::Both, _) | (Clear::Left, Float::Left) | (Clear::Right, Float::Right)
                )
            })
            .map(|(_, rect)| rect.bottom() - self.origin.y)
            .fold(f32::NEG_INFINITY, f32::max)
    }

    /// Find the highest interval wide enough, advancing only to a bottom
    /// edge of an obstructing float. An oversized item can overflow an empty
    /// interval. The result is relative to the current content box.
    pub(crate) fn band(&self, y: f32, height: f32, width: f32, min_width: f32) -> (f32, f32, f32) {
        self.find_band(y, height, 0.0..width, min_width, Float::None)
    }

    /// A fixed-width block avoids floats with its border box (§9.5).
    /// Measure the start margin from the containing block, so the float
    /// can occupy that margin. A positive end margin yields under §10.3.3.
    pub(crate) fn fixed_block_band(
        &self,
        y: f32,
        height: f32,
        width: f32,
        needed: f32,
        mut margin: Edges,
        direction: Direction,
    ) -> (f32, f32, f32) {
        match direction {
            Direction::Ltr => margin.right = margin.right.min(0.),
            Direction::Rtl => margin.left = margin.left.min(0.),
        }
        let bounds = margin.left..width - margin.right;
        let (dx, top, gap) = self.find_band(y, height, bounds, needed, Float::None);
        // block_width resolves the original margins within this interval.
        (dx, top, gap + margin.horizontal())
    }

    fn find_band(
        &self,
        y: f32,
        height: f32,
        bounds: std::ops::Range<f32>,
        needed: f32,
        side: Float,
    ) -> (f32, f32, f32) {
        let mut top = y + self.origin.y;
        let start = self.origin.x + bounds.start;
        let end = self.origin.x + bounds.end;
        let width = bounds.end - bounds.start;
        loop {
            // Keep actual float edges: an oversized float may extend outside
            // its container, but never through an opposite float (rules 3, 7).
            let mut left = f32::NEG_INFINITY;
            let mut right = f32::INFINITY;
            let mut next = f32::INFINITY;
            for (other, rect) in &self.boxes {
                // A zero-width edge can order later floats (rules 2-3).
                // A reversed margin box leaves no horizontal obstruction.
                if rect.bottom() <= top
                    || (rect.y > top && rect.y >= top + height)
                    || rect.width < 0.
                    || (side == Float::None && rect.width == 0.)
                {
                    continue;
                }
                if *other == Float::Left {
                    left = left.max(rect.right());
                } else {
                    right = right.min(rect.x);
                }
                next = next.min(rect.bottom());
            }
            let x = left.max(start);
            let limit = right.min(end);
            // Test the signed gap before clamping. Negative margins can
            // make a float fit even beyond the containing block's edge.
            let gap = limit - x;
            // Fractional widths accumulate rounding error across a row.
            let rounding = (width.abs() * 8. * f32::EPSILON).min(0.001);
            let fits_gap = gap + rounding >= needed;
            let fits = match side {
                Float::Left => fits_gap || (!left.is_finite() && start + needed <= right),
                Float::Right => fits_gap || (!right.is_finite() && end - needed >= left),
                Float::None => (x == start && limit == end && start + needed <= right) || (gap > 0. && fits_gap),
            };
            if fits || !next.is_finite() {
                let offset = if side == Float::Right { limit - needed } else { x };
                return (offset - start, top - self.origin.y, gap.max(0.));
            }
            top = next;
        }
    }

    /// CSS 2.2 §9.5.1. The margin box cannot rise above an earlier
    /// float, block, line, or the top of its containing block.
    pub(crate) fn place(&mut self, b: &mut BoxFragment, width: f32, cursor: f32, children: &mut [Fragment]) {
        let side = b.style.float;
        let size = b.margin_box();
        let earlier = self.boxes.last().map_or(0., |(_, r)| r.y - self.origin.y);
        let mut floor = earlier.max(0.).max(self.clear(b.style.clear));
        // A negative trailing margin can put the cursor above a block's
        // top. The last float already accounted for preceding siblings.
        for child in children.iter().rev() {
            if let Fragment::Box(prev) = child {
                if prev.style.float != Float::None {
                    break;
                }
                if !prev.style.position.is_absolute() {
                    floor = floor.max(preceding_top(prev));
                }
            }
        }
        let mut top = cursor.max(floor);
        let previous = children.iter_mut().rev().find(|c| {
            !matches!(c,
            Fragment::Box(prev) if prev.style.float != Float::None || prev.style.position.is_absolute())
        });
        if let Some(Fragment::Box(prev)) = previous
            && prev.kind == FragmentKind::AnonymousBlock
            && let Some(Fragment::Line(line)) = std::sync::Arc::make_mut(&mut prev.children).last_mut()
            && !line.forced_break
            && prev.content.y + line.rect.y >= floor
            && shorten_line(line, &prev.style, size, side)
        {
            top = prev.content.y + line.rect.y;
        }
        let (x, y, _) = self.find_band(top, size.height, 0.0..width, size.width, side);
        b.content = b.content.translate(x, y);
        self.record(b);
    }

    /// CSS 2.2 §9.5.1. Places a float met inside a line, not above the line's top (rule 6). If
    /// `content` of this width stands on the `line`, both must fit side by side there. Gives the
    /// band that is left to the line, or nothing if the float has to go below it.
    pub(crate) fn place_beside(
        &mut self,
        b: &mut BoxFragment,
        line: Rect,
        content: Option<f32>,
    ) -> Option<(f32, f32, f32)> {
        let side = b.style.float;
        let size = b.margin_box();
        let earlier = self.boxes.last().map_or(line.y, |(_, r)| r.y - self.origin.y);
        let top = line.y.max(earlier).max(self.clear(b.style.clear));
        let (x, y, _) = self.find_band(top, size.height, 0.0..line.width, size.width, side);
        let placed = b.content;
        b.content = b.content.translate(x, y);
        self.record(b);
        let needed = content.unwrap_or(0.);
        let band = self.band(line.y, line.height, line.width, needed);
        // A margin box without a height leaves no exclusion, but it too must fit beside the line.
        let room = band.2 - if size.height <= 0. { size.width } else { 0. };
        if content.is_some() && (y > line.y + 0.01 || band.1 > line.y + 0.01 || needed > room + 0.01) {
            self.boxes.pop();
            b.content = placed;
            return None;
        }
        Some(band)
    }

    pub(crate) fn truncate(&mut self, len: usize) {
        self.boxes.truncate(len);
    }

    pub(crate) fn record(&mut self, b: &BoxFragment) {
        self.boxes
            .push((b.style.float, b.margin_box().translate(self.origin.x, self.origin.y)));
    }
}

// The box builder keeps an inline containing floats as a block so that
// the floats have a place in the flow tree. When all its children float,
// there is no in-flow content to give the inline any advance of its own.
pub(crate) fn float_only_inline(b: &BoxFragment) -> bool {
    b.kind == FragmentKind::Block
        && b.style.display == Display::Inline
        && !b.children.is_empty()
        && b.children.iter().all(|f| {
            matches!(f, Fragment::Box(child) if child.style.float != Float::None && !child.style.position.is_absolute())
        })
}

impl Layout<'_> {
    /// Resolve the two coordinate systems before applying relative offsets.
    /// Floats use the block container, whereas absolute descendants of a
    /// positioned inline use its padding box (CSS 2.2 §10.1).
    pub(crate) fn position_inline_floats(
        &mut self,
        b: &mut BoxFragment,
        parent: &lhtml_css::ComputedValues,
        width: f32,
        cursor: f32,
        before: &mut [Fragment],
        floats: &mut Floats,
    ) {
        // Undo the provisional placement inside the wrapper. Reuse the
        // normal placement rules, including shortening a preceding line.
        let items = std::sync::Arc::make_mut(&mut b.children);
        for item in items.iter_mut() {
            let Fragment::Box(child) = item else { unreachable!() };
            let old = child.margin_box();
            child.content = child.content.translate(-old.x, -old.y);
            floats.place(child, width, cursor, before);
        }
        b.kind = FragmentKind::Inline;
        b.margin = margins_auto_zero(&b.style, width);
        let edges = b.margin.horizontal() + b.border.horizontal() + b.padding.horizontal();
        let (above, below) = self.line_parts(&b.style);
        let font = self.font_info(&b.style);
        let (x, y, gap) = floats.band(cursor, above + below, width, edges);
        let start = x + (gap - edges) * alignment_factor(parent);
        b.content = Rect::new(
            start + b.margin.left + b.border.left + b.padding.left,
            y + above - font.ascent,
            0.,
            font.ascent + font.descent,
        );
        for item in items {
            let Fragment::Box(child) = item else { unreachable!() };
            child.content = child.content.translate(-b.content.x, -b.content.y);
        }
    }
}

pub(crate) fn shares_float_context(b: &BoxFragment) -> bool {
    let style = &b.style;
    b.kind == FragmentKind::AnonymousBlock
        || (b.kind == FragmentKind::Block
            && matches!(style.display, Display::Block | Display::ListItem)
            && !style.is_scroll_container()
            && style.column_count.is_none()
            && matches!(style.column_width, ComputedLengthOrAuto::Auto))
}

// Rules 5-6 include descendants in the same formatting context. A fixed
// height or negative margin can leave their tops below the flow cursor.
fn preceding_top(b: &BoxFragment) -> f32 {
    let mut top = b.border_box().y;
    if !shares_float_context(b) {
        return top;
    }
    for child in b.children.iter().rev() {
        match child {
            Fragment::Line(line) => {
                top = top.max(b.content.y + line.rect.y);
                break;
            }
            Fragment::Box(prev) if prev.style.position.is_absolute() => continue,
            Fragment::Box(prev) if prev.style.float != Float::None => break,
            Fragment::Box(prev) => top = top.max(b.content.y + preceding_top(prev)),
            Fragment::Text(_) => {}
        }
    }
    top
}

fn alignment_factor(style: &lhtml_css::ComputedValues) -> f32 {
    let rtl = style.direction == Direction::Rtl;
    match style.text_align_last.unwrap_or(style.text_align) {
        TextAlign::Center => 0.5,
        TextAlign::Right => 1.,
        TextAlign::End if !rtl => 1.,
        TextAlign::Start | TextAlign::Justify if rtl => 1.,
        _ => 0.,
    }
}

fn shorten_line(line: &mut crate::LineFragment, style: &lhtml_css::ComputedValues, size: Rect, side: Float) -> bool {
    // Alignment consumes spare space, not content width. Reclaim
    // that space when shortening an already laid out final line.
    let factor = alignment_factor(style);
    let shrink = size.width.max(0.);
    let shift = shrink * factor;
    // Inline layout retains the source space in the last text
    // run even when its advance was excluded from alignment.
    let mut trailing = true;
    let fits = line.children.iter().rev().all(|child| {
        let rect = match child {
            Fragment::Box(b) if b.style.position.is_absolute() => return true,
            Fragment::Box(b) => {
                trailing &= b.kind == FragmentKind::Inline;
                b.margin_box()
            }
            Fragment::Text(t) => {
                let mut rect = t.rect;
                if trailing && crate::box_tree::collapses_spaces(t.style.white_space) {
                    let end = t.text.trim_end_matches(' ').len();
                    if end == 0 {
                        return true;
                    }
                    if end < t.text.len() {
                        for glyph in &t.glyphs {
                            if glyph.cluster as usize >= end {
                                rect.width -= glyph.advance;
                            }
                        }
                    }
                }
                trailing = false;
                rect
            }
            Fragment::Line(_) => return true,
        };
        (factor == 0. || rect.x >= shift) && rect.right() - shift <= line.rect.width - shrink
    });
    if !fits || size.width > line.rect.width {
        return false;
    }
    // Even a zero-height margin box must fit before it can rise to
    // the line top, but it leaves no exclusion there.
    if size.height <= 0. {
        return true;
    }
    line.rect.width -= shrink;
    if side == Float::Left {
        line.rect.x += shrink;
    }
    for child in &mut line.children {
        match child {
            Fragment::Box(b) => b.content.x -= shift,
            Fragment::Text(t) => t.rect.x -= shift,
            Fragment::Line(_) => {}
        }
    }
    true
}
