//! CSS Flexbox 1 §9. Sizes are inner sizes until placement. Work in
//! logical line coordinates and reflect the two axes independently.
use super::*;
use crate::inline::{flex_baseline, natural_flex_baseline};
use lhtml_css::properties::{Alignment as A, FlexDirection as D, FlexWrap as W, TextOrientation};

// Per-layout only. Both the percentage bases and the forced content
// sizes matter. Shared child lists keep cache hits constant-time.
#[derive(PartialEq, Eq, Hash)]
pub(super) struct Constraints {
    id: BoxId,
    basis: u32,
    block_basis: Option<u32>,
    edge_basis: u32,
    indefinite: bool,
    stretch_basis: Option<u32>,
    width: Option<u32>,
    height: Option<u32>,
}

#[derive(Clone, Copy)]
struct FlexSpace {
    cb: ContainingBlock,
    edge_basis: f32,
}

impl FlexSpace {
    fn new(cb: ContainingBlock, container: &ComputedValues) -> Self {
        // Flexbox §4.2. Percentage edges use the container's inline size.
        // An indefinite inline size is cyclic during intrinsic measurement.
        let edge_basis = if container.writing_mode == WritingMode::HorizontalTb {
            cb.width
        } else {
            cb.height.unwrap_or_default()
        };
        Self { cb, edge_basis }
    }
}

struct Item {
    id: BoxId,
    base: f32,
    measured: f32,
    ratio_width: Option<f32>,
    /// The cross size measured in a line's share of a balanced container.
    balanced: Option<f32>,
    min: f32,
    max: f32,
    extra: f32,
    grow: f32,
    shrink: f32,
    target: f32,
    frozen: bool,
    violation: f32,
    align: A,
    baseline: Option<(usize, f32)>,
    auto: [bool; 4],
    fragment: Option<(BoxFragment, Rc<ItemCost>)>,
    strut: Option<f32>,
}
impl Item {
    fn hypothetical(&self) -> f32 {
        clamp(self.base, self.min, self.max)
    }
    fn factor(&self, grow: bool) -> f32 {
        if grow { self.grow } else { self.shrink }
    }
    fn weight(&self, grow: bool) -> f64 {
        if grow {
            f64::from(self.grow)
        } else {
            f64::from(self.shrink) * f64::from(self.base).max(0.)
        }
    }
}

// Use the greedy line count as a lower bound. For a fixed count, minimizing
// squared line lengths minimizes squared deviations from their common mean.
// Solve suffixes first so equal costs favor longer earlier lines.
fn balanced_breaks(
    style: &ComputedValues,
    sizes: impl ExactSizeIterator<Item = f32>,
    limit: f32,
    gap: f32,
) -> Option<Vec<bool>> {
    let n = sizes.len();
    if !matches!(style.used_flex_wrap(), W::Balance | W::BalanceReverse) || n < 2 {
        return None;
    }
    let sizes: Vec<_> = sizes.map(|s| s.max(0.)).collect();
    let mut breaks = vec![false; n];
    let collect = |width, breaks: &mut [bool]| {
        let mut count = 1;
        let mut used = sizes[0];
        for (split, &size) in breaks[1..].iter_mut().zip(&sizes[1..]) {
            *split = used + gap + size > width;
            if *split {
                count += 1;
                used = size;
            } else {
                used += gap + size;
            }
        }
        count
    };
    let count = collect(limit, &mut breaks);
    let lines = count.max(style.flex_line_count as usize).min(n);
    if lines == 1 || lines == n {
        breaks[1..].fill(lines == n);
        return Some(breaks);
    }
    // Bound the exact search below to 2048 candidates per item. For
    // larger problems minimize the longest line instead. For two lines
    // that gives the same optimum as squared error. Greedy line
    // count is monotone in the width, and nonnegative f32 bit patterns
    // are ordered, so this costs at most 31 passes regardless of n.
    if lines == 2 || n.saturating_mul(lines) > 2048 {
        let mut lo = 0;
        let mut hi = limit.max(0.).to_bits();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if collect(f32::from_bits(mid), &mut breaks) > lines {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut count = collect(f32::from_bits(hi), &mut breaks);
        for split in breaks.iter_mut().skip(1).rev() {
            if count == lines {
                break;
            }
            if !*split {
                *split = true;
                count += 1;
            }
        }
        return Some(breaks);
    }
    let mut next = vec![vec![0; n]; lines];
    let mut cost = vec![f64::INFINITY; n + 1];
    cost[n] = 0.;
    for (k, ends) in next.iter_mut().enumerate() {
        // Ascending starts leave all suffix costs from the previous round intact.
        for start in 0..n - k {
            let mut length = 0.;
            cost[start] = f64::INFINITY;
            for end in start..n - k {
                if end > start {
                    length += gap;
                }
                length += sizes[end];
                if end > start && length > limit {
                    break;
                }
                let candidate = f64::from(length).powi(2) + cost[end + 1];
                if candidate <= cost[start] {
                    cost[start] = candidate;
                    ends[start] = end + 1;
                }
            }
        }
        cost[n - k] = f64::INFINITY;
    }
    if cost[0].is_finite() {
        breaks.fill(false);
        let mut start = 0;
        for ends in next.iter().skip(1).rev() {
            start = ends[start];
            breaks[start] = true;
        }
    }
    Some(breaks)
}

pub(super) fn balances_unconstrained(s: &ComputedValues) -> bool {
    s.flex_line_count > 1 && matches!(s.used_flex_wrap(), W::Balance | W::BalanceReverse)
}

// Flexbox 2 §§9.3, 9.10.1.1. With a minimum line count, even unlimited
// main space can produce several lines. Size to the largest line sum,
// counting a gap only between items that stay on the same line.
pub(super) fn balanced_main_size(s: &ComputedValues, mut items: Vec<(i32, f32)>, gap: f32) -> f32 {
    items.sort_by_key(|&(order, _)| order);
    let breaks = balanced_breaks(s, items.iter().map(|&(_, size)| size), f32::INFINITY, gap);
    let mut longest = 0_f32;
    let mut used = 0.;
    for (i, (_, size)) in items.into_iter().enumerate() {
        if breaks.as_ref().is_some_and(|b| b[i]) {
            longest = longest.max(used);
            used = 0.;
        } else if i > 0 {
            used += gap;
        }
        used += size;
    }
    longest.max(used)
}

// CSS Align §8.1. Row-gap separates rows, column-gap separates columns,
// independently of the physical direction of the inline axis.
pub(super) fn axis_gaps(s: &ComputedValues, main: Option<f32>, cross: Option<f32>) -> (f32, f32) {
    let (along, between) = if s.flex_direction.row() {
        (s.column_gap, s.row_gap)
    } else {
        (s.row_gap, s.column_gap)
    };
    (
        along.resolve(main).unwrap_or_default(),
        between.resolve(cross).unwrap_or_default(),
    )
}

fn fit_orthogonal_inline(s: &ComputedValues) -> bool {
    s.writing_mode != WritingMode::HorizontalTb
        && s.flex_direction.row()
        && s.height.is_auto()
        && matches!(s.width, ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::FitContent))
        && size_needs_block_basis(s.column_gap)
}

fn visible(items: &[Item]) -> usize {
    items.iter().filter(|i| i.strut.is_none()).count()
}
fn gaps(gap: f32, n: usize) -> f32 {
    gap * n.saturating_sub(1) as f32
}

// Flexbox §9.9.3. The preferred main size and the content both contribute.
// An unavailable flex direction bounds the contribution at the flex base.
fn main_contribution(content: f32, preferred: Option<f32>, base: f32, limits: (f32, f32), t: &ComputedValues) -> f32 {
    let mut size = content.max(preferred.unwrap_or(content));
    if t.flex_grow == 0. {
        size = size.min(base);
    }
    if t.flex_shrink == 0. {
        size = size.max(base);
    }
    clamp(size, limits.0, limits.1)
}

fn remaining(items: &[Item], size: f32) -> f32 {
    size - items
        .iter()
        .map(|i| i.extra + if i.frozen { i.target } else { i.base })
        .sum::<f32>()
}

// §9.7. Freeze only violations in the direction of the total error.
// Charge every rescan, including adversarial one-at-a-time freezes.
fn resolve(items: &mut [Item], size: f32, budget: &mut Budget) {
    let grow = items.iter().map(|i| i.hypothetical() + i.extra).sum::<f32>() < size;
    for i in items.iter_mut() {
        i.target = i.hypothetical();
        i.frozen = i.factor(grow) == 0. || if grow { i.base > i.target } else { i.base < i.target };
    }
    let initial = remaining(items, size);
    while items.iter().any(|i| !i.frozen) {
        if !budget.take(items.len(), 0) {
            return;
        }
        let mut free = remaining(items, size);
        let mut factors = 0.;
        let mut weights = 0.;
        for i in items.iter().filter(|i| !i.frozen) {
            factors += i.factor(grow);
            weights += i.weight(grow);
        }
        if factors < 1. && (initial * factors).abs() < free.abs() {
            free = initial * factors;
        }
        let mut total = 0.;
        for i in items.iter_mut().filter(|i| !i.frozen) {
            let raw = i.base
                + if weights > 0. {
                    free * (i.weight(grow) / weights) as f32
                } else {
                    0.
                };
            i.target = clamp(raw, i.min, i.max);
            i.violation = i.target - raw;
            total += i.violation;
        }
        for i in items.iter_mut() {
            i.frozen |= total == 0.
                || !total.is_finite()
                || (i.violation > 0. && total > 0.)
                || (i.violation < 0. && total < 0.);
        }
    }
}

pub(super) fn distribute(a: A, free: f32, n: usize, reverse: bool, flip: bool) -> (f32, f32) {
    let count = n as f32;
    let a = match a {
        A::SafeCenter
        | A::SafeEnd
        | A::SafeFlexEnd
        | A::SafeFlexStart
        | A::SafeSelfEnd
        | A::SafeLeft
        | A::SafeRight
            if free < 0. =>
        {
            A::Start
        }
        A::SafeSelfEnd => A::SelfEnd,
        A::SafeLeft => A::Left,
        A::SafeRight => A::Right,
        A::SafeCenter => A::Center,
        A::SafeEnd => A::End,
        A::SafeFlexEnd => A::FlexEnd,
        A::SafeFlexStart => A::FlexStart,
        A::SpaceBetween if free < 0. => A::FlexStart,
        A::SpaceEvenly | A::SpaceAround if free < 0. => A::Start,
        _ => a,
    };
    match a {
        A::SpaceBetween if n > 1 && free > 0. => (0., free / (count - 1.)),
        A::SpaceAround if n > 0 && free > 0. => (free / count / 2., free / count),
        A::SpaceEvenly if free > 0. => (free / (count + 1.), free / (count + 1.)),
        A::Center => (free / 2., 0.),
        A::FlexEnd | A::LastBaseline => (free, 0.),
        A::End | A::SelfEnd if !reverse => (free, 0.),
        A::Start | A::SelfStart if reverse => (free, 0.),
        A::Right if !flip => (free, 0.),
        A::Left if flip => (free, 0.),
        _ => (0., 0.),
    }
}
fn reflect(pos: f32, size: f32, outer: f32, flip: bool) -> f32 {
    if flip { size - pos - outer } else { pos }
}

impl crate::fragment::FlexStaticAxis {
    pub(crate) fn alignment(self) -> (A, bool) {
        match self.align {
            A::SafeCenter => (A::Center, true),
            A::SafeEnd => (A::End, true),
            A::SafeFlexEnd => (A::FlexEnd, true),
            A::SafeFlexStart => (A::FlexStart, true),
            A::SafeSelfEnd => (A::SelfEnd, true),
            A::SafeLeft => (A::Left, true),
            A::SafeRight => (A::Right, true),
            a => (a, false),
        }
    }

    // The inset-modified containing block extends from the aligned static
    // edge, or symmetrically about the static center, to the containing block.
    pub(crate) fn static_area(self, extent: f32, start: f32, end: f32) -> (f32, f32) {
        let fraction = self.offset(1., 0.);
        if fraction == 0. {
            (0., end.max(0.))
        } else if fraction == 1. {
            (start.min(extent), extent)
        } else {
            let center = extent / 2.;
            let radius = (center - start).min(end - center).max(0.);
            (center - radius, center + radius)
        }
    }

    fn offset(self, extent: f32, size: f32) -> f32 {
        let free = extent - size;
        let offset = distribute(self.alignment().0, free, 1, self.reverse, self.flip).0;
        reflect(offset, free, 0., self.flip)
    }

    pub(crate) fn static_offset(self, extent: f32, size: f32, start: f32, end: f32) -> f32 {
        if self.alignment().1 {
            let (start, end) = self.static_area(extent, start, end);
            if size > end - start {
                return if self.flip ^ self.reverse { end - size } else { start };
            }
        }
        self.offset(extent, size)
    }
}

fn inline_reversed(style: &ComputedValues) -> bool {
    (style.direction == Direction::Rtl) ^ (style.writing_mode == WritingMode::SidewaysLr)
}

fn block_reversed(style: &ComputedValues) -> bool {
    matches!(style.writing_mode, WritingMode::VerticalRl | WritingMode::SidewaysRl)
}

// Resolve self-start/end against the item's own cross-axis direction.
// Start/end are container-relative, before the wrap-reverse reflection.
fn self_alignment(align: A, item: &ComputedValues, row: bool, cross_reversed: bool) -> A {
    let item_reversed = if row == (item.writing_mode == WritingMode::HorizontalTb) {
        block_reversed(item)
    } else {
        inline_reversed(item)
    };
    if item_reversed == cross_reversed {
        return align;
    }
    match align {
        A::SelfStart => A::End,
        A::SelfEnd | A::SafeSelfEnd => A::Start,
        _ => align,
    }
}

fn length_needs_block_basis(length: ComputedLength) -> bool {
    !matches!(length, ComputedLength::Px(_))
}

fn size_needs_block_basis(value: ComputedLengthOrAuto) -> bool {
    use ComputedLengthOrAuto::{FitContent, Length, Stretch};
    matches!(value, Length(length) | FitContent(length) | Stretch(length) if length_needs_block_basis(length))
}

fn max_needs_block_basis(value: ComputedLengthOrNone) -> bool {
    matches!(value, ComputedLengthOrNone::Length(length) if length_needs_block_basis(length))
}

/// A percentage block size that laid out as `auto` because `id`'s height was
/// indefinite. Stretching `id` makes that height definite (§9.8.1), and a flex
/// container that gains it passes a definite size on to stretched or flexed items.
fn indefinite_percentage_height(tree: &BoxTree, id: BoxId) -> bool {
    fn percent(style: &ComputedValues) -> bool {
        size_needs_block_basis(style.height)
            || size_needs_block_basis(style.min_height)
            || max_needs_block_basis(style.max_height)
    }
    // `parent` is about to have a definite height. A row item stretches to the
    // line; a column item is laid out at its flexed main size.
    fn gains_definite_height(parent: &ComputedValues, child: &ComputedValues) -> bool {
        if !matches!(parent.display, Display::Flex | Display::InlineFlex) {
            return false;
        }
        if horizontal_main(parent) {
            if !child.height.is_auto() || child.margin_top.is_auto() || child.margin_bottom.is_auto() {
                return false;
            }
            let align = match child.align_self {
                A::Auto => parent.align_items,
                align => align,
            };
            matches!(align, A::Stretch | A::Normal)
        } else {
            indefinite_column_item(child)
        }
    }
    fn walk(tree: &BoxTree, id: BoxId) -> bool {
        let parent = tree.get(id);
        for &child_id in &parent.children {
            let child = tree.get(child_id);
            if matches!(child.kind, BoxKind::Text(_) | BoxKind::LineBreak) || child.style.position.is_absolute() {
                continue;
            }
            // Positioning also needs the stretched height, including for
            // relative inlines that share this containing block.
            let style = &child.style;
            if style.position == lhtml_css::properties::Position::Relative
                && (size_needs_block_basis(style.top) || size_needs_block_basis(style.bottom))
            {
                return true;
            }
            // Inlines are not the percentage containing block.
            if matches!(child.kind, BoxKind::Inline | BoxKind::InlinePart { .. }) {
                if walk(tree, child_id) {
                    return true;
                }
                continue;
            }
            if percent(&child.style)
                || (matches!(parent.style.display, Display::Flex | Display::InlineFlex)
                    && !horizontal_main(&parent.style)
                    && size_needs_block_basis(child.style.flex_basis))
            {
                return true;
            }
            if child.is_float() || child.style.aspect_ratio.is_some() {
                continue;
            }
            if gains_definite_height(&parent.style, &child.style) && walk(tree, child_id) {
                return true;
            }
        }
        false
    }
    walk(tree, id)
}

// §9.8 tests the flex basis, even when it overrides a definite height.
fn indefinite_column_item(t: &ComputedValues) -> bool {
    let basis = if t.flex_basis.is_auto() { t.height } else { t.flex_basis };
    resolve_flex_basis(basis, None, t, 0., 0.).is_none() && t.aspect_ratio.is_none()
}

#[derive(Default)]
struct Line {
    start: usize,
    end: usize,
    cross: f32,
    // Largest distances to each margin edge for the first and last
    // baseline groups. Either distance can be negative.
    baselines: [Option<(f32, f32)>; 2],
}

impl Line {
    fn measure(&mut self, item: &Item, row: bool) {
        if let Some(h) = item.strut {
            self.cross = self.cross.max(h);
            return;
        }
        let (f, _) = item.fragment.as_ref().unwrap();
        let r = f.margin_box();
        let h = if row { r.height } else { r.width };
        if let Some((k, y)) = item.baseline {
            let (above, below) = self.baselines[k].get_or_insert((y, h - y));
            *above = above.max(y);
            *below = below.max(h - y);
            self.cross = self.cross.max(*above + *below);
        } else {
            self.cross = self.cross.max(h)
        }
    }
}

// Preserve the measured geometry and the cached fragment. Only the copy
// being placed needs to lose glyphs when earlier siblings used the budget.
fn limit_text(children: &mut Vec<Fragment>, left: &mut usize, cost: &mut ItemCost) {
    children.retain_mut(|child| {
        match child {
            Fragment::Box(b) => limit_text(Arc::make_mut(&mut b.children), left, cost),
            Fragment::Line(l) => limit_text(&mut l.children, left, cost),
            Fragment::Text(t) => {
                if t.glyphs.len() <= *left {
                    *left -= t.glyphs.len();
                    return true;
                }
                cost.truncated = true;
                if *left == 0 {
                    t.glyphs.clear();
                } else {
                    // Clusters are byte offsets in logical order. A visual
                    // prefix could split a cluster or take the end of RTL text.
                    let mut offsets: Vec<_> = t.glyphs.iter().map(|g| g.cluster).collect();
                    let cut = *offsets.select_nth_unstable(*left).1;
                    t.glyphs.retain(|g| g.cluster < cut);
                    t.text.truncate(cut as usize);
                    t.rect.width = t.glyphs.iter().map(|g| g.advance).sum();
                }
                // A split cluster ends the prefix even if some allowance remains.
                *left = 0;
                if t.glyphs.is_empty() {
                    cost.fragments -= 1;
                    if let Some(n) = t.node.and_then(|node| cost.counts.get_mut(&node)) {
                        *n -= 1;
                    }
                    return false;
                }
            }
        }
        true
    });
}

// Section 8.1. Baselines follow line placement, including wrap-reverse.
// The item index follows order-modified document order within that line.
fn line_baseline(children: &[Fragment], items: &[Item], row: bool, reverse: bool, last: bool) -> Option<f32> {
    let mut boxes = children.iter().filter_map(|f| match f {
        Fragment::Box(b) => Some(b),
        _ => None,
    });
    let edge_item = if last ^ reverse {
        boxes.clone().next_back()
    } else {
        boxes.clone().next()
    }?;
    let natural = |item: &BoxFragment, last| {
        (item.style.writing_mode == WritingMode::HorizontalTb)
            .then(|| natural_flex_baseline(item, last))
            .flatten()
    };
    if row {
        let group = usize::from(last);
        let pairs = boxes.clone().zip(items.iter().filter(|i| i.strut.is_none()));
        for group in [group, 1 - group] {
            if let Some((fragment, (_, offset))) = pairs
                .clone()
                .find_map(|(f, i)| i.baseline.filter(|&(k, _)| k == group).map(|baseline| (f, baseline)))
            {
                return Some(fragment.margin_box().y + offset);
            }
        }
        let real = if last {
            boxes.rev().find_map(|b| natural(b, true))
        } else {
            boxes.find_map(|b| natural(b, false))
        };
        if real.is_some() {
            return real;
        }
    } else if let Some(y) = natural(edge_item, last) {
        return Some(y);
    }
    Some(edge_item.border_box().bottom())
}

impl Layout<'_> {
    // Return the baseline group and its physical offset from the margin edge.
    fn item_baseline(&self, f: &BoxFragment, row: bool, align: A, central: bool) -> Option<(usize, f32)> {
        let last = match align {
            A::Baseline => false,
            A::LastBaseline => true,
            _ => return None,
        };
        let horizontal = f.style.writing_mode == WritingMode::HorizontalTb;
        let offset = if row {
            if horizontal {
                flex_baseline(f, last)
            } else {
                f.border_box().bottom()
            }
        } else if !horizontal && let Some(x) = super::vertical::edge_column_baseline(&f.children, last, !central) {
            f.content.x + x
        } else {
            // No parallel line. Synthesize at the center or line-under edge.
            let border = f.border_box();
            border.x + if central { border.width / 2. } else { 0. }
        };
        Some((usize::from(last), offset))
    }

    // Flexbox §§4.1, 6. Absolutely positioned children contribute no
    // flex items. Reserve the empty editor's caret line in the block
    // axis (Writing Modes §7.2), independent of the flex direction.
    pub(super) fn empty_flex_line(&mut self, b: &crate::LayoutBox) -> Option<f32> {
        if !b.style.editable
            || b.children
                .iter()
                .any(|&c| !self.tree.get(c).style.position.is_absolute())
        {
            return None;
        }
        let (above, below) = self.line_parts(&b.style);
        Some(above + below)
    }

    pub(super) fn intrinsic_flex_height(&self, id: BoxId) -> Option<f32> {
        if let Some(&Some(h)) = self.intrinsic_row_heights.get(&id) {
            return Some(h);
        }
        let (p, e) = self.table_edges(id, 0.);
        let (height, min, max) = block_heights(&self.tree.get(id).style, None, p.vertical() + e.vertical());
        height.map(|h| clamp(h, min, max))
    }

    pub(super) fn flex_contribution(&mut self, s: &ComputedValues, id: BoxId, height: Option<f32>) -> (f32, f32) {
        let t = &self.tree.get(id).style;
        let align = match t.align_self {
            A::Auto => s.align_items,
            a => a,
        };
        // §9.8: only a single line with definite cross size can supply
        // a stretch height before the main sizes have been resolved.
        let stretch = horizontal_main(s) && s.used_flex_wrap() == W::Nowrap && matches!(align, A::Stretch | A::Normal);
        let (min, max) = self.item_intrinsic_widths(id, height, stretch);
        if !horizontal_main(s) {
            return (min, max);
        }
        let (p, e) = self.table_edges(id, 0.);
        let edge = p.horizontal() + e.horizontal();
        let outer = edge + margins_auto_zero(t, 0.).horizontal();
        let preferred = resolve_size(t.width, None).map(|w| content_size(w, t, edge) + outer);
        let (small, large) = if preferred.is_some() && !matches!(self.tree.get(id).kind, BoxKind::Replaced(_)) {
            let (small, large) = self.intrinsic_widths(id);
            (small + outer, large + outer)
        } else {
            (min, max)
        };
        let basis = if t.flex_basis.is_auto() { t.width } else { t.flex_basis };
        let base = resolve_flex_basis(basis, None, t, edge, outer - edge).map(|w| w + outer);
        let upper = content_size(resolve_max(t.max_width, None), t, edge) + outer;
        let floor = resolve_size(t.min_width, None).map_or(outer, |w| content_size(w, t, edge) + outer);
        let lower = if t.min_width.is_auto() && !t.is_scroll_container() {
            small.min(preferred.unwrap_or(f32::INFINITY)).min(upper).max(floor)
        } else {
            floor
        };
        // §9.2: a content-dependent flex base is measured under the same
        // intrinsic constraint as its container.
        let min = main_contribution(small, preferred, base.unwrap_or(small), (lower, upper), t);
        let max = main_contribution(large, preferred, base.unwrap_or(large), (lower, upper), t);
        (min, max)
    }

    // Flexbox 1 §§5.1, 9.9.2. A vertical row has the same physical axes
    // as a horizontal writing mode's column. Sum the widest contribution
    // in each collected line, plus only the gaps between lines. Only
    // columns keep the single-line heuristic for min-content.
    pub(super) fn wrapped_cross_widths(&mut self, id: BoxId, mut single: (f32, f32)) -> (f32, f32) {
        let tree = self.tree;
        let b = tree.get(id);
        let s = &b.style;
        if s.flex_direction.row() && s.used_flex_wrap() == W::Nowrap {
            return single;
        }
        let (p, e) = self.table_edges(id, 0.);
        let edge = p.vertical() + e.vertical();
        let lower = resolve_size(s.min_height, None).map_or(0., |h| content_size(h, s, edge));
        let upper = content_size(resolve_max(s.max_height, None), s, edge);
        let basis = self.intrinsic_flex_height(id);
        // A definite block minimum can raise an auto inline contribution
        // before the column has a width to stretch its items against.
        let transferred_min = |t: &ComputedValues| {
            if t.position.is_absolute() {
                return None;
            }
            let p = padding(t, 0.);
            let e = border(t);
            let width = transferred_minimum(t, basis, p, e)?;
            Some(width + p.horizontal() + e.horizontal() + margins_auto_zero(t, 0.).horizontal())
        };
        for &child in &b.children {
            if let Some(w) = transferred_min(&tree.get(child).style) {
                single.1 = single.1.max(w);
            }
        }
        if s.used_flex_wrap() == W::Nowrap || b.children.len() < 2 {
            return single;
        }
        let fit_inline = basis.is_none() && fit_orthogonal_inline(s);
        let limit = basis.unwrap_or(upper.max(lower));
        if !limit.is_finite() && !balances_unconstrained(s) && !fit_inline {
            return single;
        }
        let mut items = Vec::new();
        for &child in &b.children {
            let t = &tree.get(child).style;
            if t.position.is_absolute() {
                continue;
            }
            let base = if t.flex_basis.is_auto() { t.height } else { t.flex_basis };
            if t.visibility == Visibility::Collapse {
                return single;
            }
            let (p, e) = self.table_edges(child, 0.);
            let edge = p.vertical() + e.vertical();
            let min = resolve_size(t.min_height, basis).map_or(0., |v| content_size(v, t, edge));
            let max = content_size(resolve_max(t.max_height, basis), t, edge);
            let (minimum, width) = self.flex_contribution(s, child, basis);
            let margin = margins_auto_zero(t, 0.);
            let h = if let Some(h) = resolve_flex_basis(base, basis, t, edge, margin.vertical()) {
                h.max(0.)
            } else {
                // Measure auto bases at max-content width to find the line
                // breaks before summing the widths of the individual columns.
                let inner = (width - p.horizontal() - e.horizontal() - margin.horizontal()).max(0.);
                let cb = ContainingBlock { width, height: basis };
                self.flex_item(child, FlexSpace::new(cb, s), Some(inner), None, true, None)
                    .0
                    .content
                    .height
            };
            let outer = clamp(h, min, max) + edge + margin.vertical();
            items.push((
                t.order,
                outer,
                minimum,
                transferred_min(t).map_or(width, |w| width.max(w)),
            ));
        }
        items.sort_by_key(|item| item.0);
        let (gap, gutter) = axis_gaps(s, basis, None);
        let (limit, gap) = if fit_inline {
            let sizes = items.iter().map(|item| item.1);
            let max_content = sizes.clone().sum::<f32>() + gaps(gap, items.len());
            let min_content = sizes.fold(0., f32::max);
            let limit = clamp(clamp(self.viewport_height, min_content, max_content), lower, upper);
            (limit, axis_gaps(s, Some(limit), None).0)
        } else {
            (limit, gap)
        };
        let breaks = balanced_breaks(s, items.iter().map(|item| item.1), limit, gap);
        let mut total = (0., 0.);
        let mut widest = (0_f32, 0_f32);
        let mut used = 0.;
        for (index, (_, height, minimum, width)) in items.into_iter().enumerate() {
            if index != 0 {
                if breaks.as_ref().map_or(used + gap + height > limit, |b| b[index]) {
                    total.0 += widest.0 + gutter;
                    total.1 += widest.1 + gutter;
                    used = 0.;
                    widest = (0., 0.);
                } else {
                    used += gap;
                }
            }
            used += height;
            widest.0 = widest.0.max(minimum);
            widest.1 = widest.1.max(width);
        }
        if s.flex_direction.row() {
            single.0 = single.0.max(total.0 + widest.0);
        }
        single.1 = single.1.max(total.1 + widest.1);
        single
    }

    // A fixed-layout table with a percentage width can use the available
    // main space for a content flex base. Keep the item's min-content
    // width independent of this estimate so it can still shrink.
    fn fixed_table_contribution(&self, item: &crate::LayoutBox, room: f32) -> f32 {
        let mut width = 0_f32;
        for &id in &item.children {
            let t = &self.tree.get(id).style;
            if t.display == Display::Table
                && !t.position.is_absolute()
                && t.table_layout == lhtml_css::properties::TableLayout::Fixed
                && size_needs_block_basis(t.width)
                && let Some(w) = resolve_size(t.width, Some(room))
            {
                let (p, e) = self.table_edges(id, room);
                let dx = p.horizontal() + e.horizontal();
                let max = resolve_max(t.max_width, Some(room));
                width = width.max(content_size(w.min(max), t, dx) + dx + margins_auto_zero(t, room).horizontal());
            }
        }
        width
    }

    fn flex_item(
        &mut self,
        id: BoxId,
        space: FlexSpace,
        width: Option<f32>,
        height: Option<f32>,
        column: bool,
        stretch_basis: Option<f32>,
    ) -> (BoxFragment, Rc<ItemCost>) {
        let FlexSpace { cb, edge_basis } = space;
        let t = &self.tree.get(id).style;
        // Flexbox §9.7 gives the grid its used target size. Grid §12.1 uses
        // that size for the final track layout, including free space for
        // alignment, even when the flex basis was measured as indefinite.
        let grid_with_target = height.is_some() && self.tree.get(id).uses_grid_layout();
        let indefinite = column && cb.height.is_none() && indefinite_column_item(t) && !grid_with_target;
        let key = Constraints {
            indefinite,
            stretch_basis: stretch_basis.map(f32::to_bits),
            id,
            basis: cb.width.to_bits(),
            block_basis: cb.height.map(f32::to_bits),
            edge_basis: edge_basis.to_bits(),
            width: width.map(f32::to_bits),
            height: height.map(f32::to_bits),
        };
        if let Some(f) = self.flex_items.get(&key) {
            return f.clone();
        }
        let basis = if indefinite {
            HeightBasis::Indefinite
        } else {
            stretch_basis.map_or(HeightBasis::Normal, HeightBasis::Stretch)
        };
        let saved = self.budget.begin_measurement();
        // An intrinsic cross size in a column depends on the post-flexing
        // main size, including when the item has no specified height.
        let intrinsic_height = height.filter(|_| column && !indefinite && width.is_none());
        let fragment = self.with_intrinsic_height(id, intrinsic_height, |layout| {
            let width = width.or_else(|| {
                let item = layout.tree.get(id);
                if matches!(item.kind, BoxKind::Replaced(_)) || item.style.aspect_ratio.is_none() {
                    return None;
                }
                let (padding, border) = layout.table_edges(id, edge_basis);
                if let Some(height) = height {
                    if !item.style.width.is_auto() {
                        return None;
                    }
                    let width = ratio_size(
                        &item.style,
                        height,
                        padding.vertical() + border.vertical(),
                        padding.horizontal() + border.horizontal(),
                        true,
                    )?;
                    return Some(if item.style.min_width.is_auto() && !item.style.is_scroll_container() {
                        width.max(layout.intrinsic_widths(id).0)
                    } else {
                        width
                    });
                }
                layout.ratio_width_with_minimum(id, &item.style, cb, padding, border)
            });
            layout.sized_atomic_with_margin_basis(id, cb, width, height, basis, edge_basis)
        });
        let f = (fragment, Rc::new(self.budget.end_measurement(saved)));
        self.flex_items.insert(key, f.clone());
        f
    }

    // Table layout adds captions outside the specified grid height. Use
    // the actual caption margin boxes at the item's resolved width, so
    // wrapping inside a caption also participates in flex sizing.
    fn flex_captions(&mut self, id: BoxId, space: FlexSpace, width: f32, column: bool) -> f32 {
        let table = self.tree.get(id);
        if !matches!(table.style.display, Display::Table | Display::InlineTable)
            || !table
                .children
                .iter()
                .any(|&c| self.tree.get(c).style.display == Display::TableCaption)
        {
            return 0.;
        }
        let (f, _) = self.flex_item(id, space, Some(width), None, column, None);
        f.children
            .iter()
            .filter_map(|child| match child {
                Fragment::Box(b) if b.style.display == Display::TableCaption => Some(b.margin_box().height),
                _ => None,
            })
            .sum()
    }

    pub(super) fn flex(
        &mut self,
        b: &crate::LayoutBox,
        cb: ContainingBlock,
        lower: f32,
        upper: f32,
        ratio_minimum: bool,
        stretch_basis: bool,
    ) -> Flow {
        let s = &b.style;
        let space = FlexSpace::new(cb, s);
        let edge_basis = space.edge_basis;
        // In the sizing and placement code "row" means a physical horizontal line.
        let row = horizontal_main(s);
        let inline_main = s.flex_direction.row();
        let justify = match s.justify_content {
            A::Left | A::Right | A::SafeLeft | A::SafeRight if !inline_main && !row => A::Start,
            a => a,
        };
        let reverse = matches!(s.flex_direction, D::RowReverse | D::ColumnReverse);
        let used_wrap = s.used_flex_wrap();
        let wrap = used_wrap != W::Nowrap;
        let natural_height = ratio_minimum || stretch_basis;
        let measure_wrapped_min = ratio_minimum && !row && wrap;
        let wrap_rev = matches!(used_wrap, W::WrapReverse | W::BalanceReverse);
        let inline_flip = inline_reversed(s);
        let block_flip = block_reversed(s);
        let flip = reverse ^ if inline_main { inline_flip } else { block_flip };
        let cross_reversed = if inline_main { block_flip } else { inline_flip };
        let cross_flip = wrap_rev ^ cross_reversed;
        let central = matches!(s.writing_mode, WritingMode::VerticalLr | WritingMode::VerticalRl)
            && s.text_orientation != TextOrientation::Sideways;
        let basis = if row { Some(cb.width) } else { cb.height };
        // Align §8.3. An intrinsic logical block size in an orthogonal
        // flex box includes the fixed parts of gaps only. Its inline size
        // is fit-content (Writing Modes §7.3) and can resolve inline gaps.
        let block_basis = (!matches!(s.width, ComputedLengthOrAuto::Intrinsic(_))
            || s.writing_mode == WritingMode::HorizontalTb)
            .then_some(cb.width);
        let gap_main = if row { block_basis } else { basis };
        let gap_cross = if row { cb.height } else { block_basis };
        let (gap, cgap) = axis_gaps(s, gap_main, gap_cross);
        let fit_inline = !row && wrap && basis.is_none() && fit_orthogonal_inline(s);
        let intrinsic_main = match s.height {
            ComputedLengthOrAuto::Intrinsic(kind @ (IntrinsicWidth::MinContent | IntrinsicWidth::MaxContent))
                if !row && basis.is_none() =>
            {
                Some(kind)
            }
            _ => None,
        };
        let mut intrinsic_sum = 0_f32;
        // Section 9.2. Collect bases before distributing any free space.
        let mut items = Vec::new();
        let mut wrapped_min = 0_f32;
        // Only reduce the available space for fit-content measurement.
        // Percentage widths and margins still resolve against the container.
        let line_space = balances_unconstrained(s)
            .then_some(if row { cb.height } else { Some(cb.width) })
            .flatten()
            .map(|cross| {
                let lines = (s.flex_line_count as usize)
                    .min(
                        b.children
                            .iter()
                            .filter(|&&id| !self.tree.get(id).style.position.is_absolute())
                            .count(),
                    )
                    .max(1);
                (cross - gaps(cgap, lines)).max(0.) / lines as f32
            });
        let mut absolute = Vec::new();
        let mut collapse = false;
        let tree = self.tree;
        for &id in &b.children {
            if !self.budget.take(1, 0) {
                break;
            }
            let child = tree.get(id);
            let t = &child.style;
            let align = match t.align_self {
                A::Auto => s.align_items,
                a => a,
            };
            let align = self_alignment(align, t, row, cross_reversed);
            if t.position.is_absolute() {
                absolute.push((id, align));
                continue;
            }
            collapse |= t.visibility == Visibility::Collapse;
            let m = margins_auto_zero(t, edge_basis);
            let (p, e) = self.table_edges(id, edge_basis);
            let dx = p.horizontal() + e.horizontal();
            let dy = p.vertical() + e.vertical();
            let (pref, min, max, edge, margin) = if row {
                (t.width, t.min_width, t.max_width, dx, m.horizontal())
            } else {
                (t.height, t.min_height, t.max_height, dy, m.vertical())
            };
            let specified = resolve_size(pref, basis).map(|x| content_size(x, t, edge));
            let basis_value = if t.flex_basis.is_auto() { pref } else { t.flex_basis };
            // The flex base can have a negative inner size for border-box.
            let definite = resolve_flex_basis(basis_value, basis, t, edge, margin);
            let stretch = !wrap && matches!(align, A::Stretch | A::Normal);
            let cross = if row {
                resolve_size(t.height, cb.height)
                    .map(|v| content_size(v, t, dy))
                    .or_else(|| {
                        cb.height
                            .filter(|_| {
                                stretch && t.height.is_auto() && !t.margin_top.is_auto() && !t.margin_bottom.is_auto()
                            })
                            .map(|h| (h - dy - m.vertical()).max(0.))
                    })
            } else {
                resolve_size(t.width, Some(cb.width))
                    .map(|v| content_size(v, t, dx))
                    .or_else(|| {
                        (stretch && t.width.is_auto() && !t.margin_left.is_auto() && !t.margin_right.is_auto())
                            .then_some((cb.width - dx - m.horizontal()).max(0.))
                    })
            };
            let transfer = cross.and_then(|v| {
                let (min, max, basis, from) = if row {
                    (t.min_height, t.max_height, cb.height, dy)
                } else {
                    (t.min_width, t.max_width, Some(cb.width), dx)
                };
                let v = clamp(
                    v,
                    resolve_size(min, basis).map_or(0., |x| content_size(x, t, from)),
                    content_size(resolve_max(max, basis), t, from),
                );
                if t.aspect_ratio.is_none_or(|r| r.auto)
                    && let BoxKind::Replaced(content) = &child.kind
                    && let Some(r) = replaced_ratio(content, t)
                {
                    return Some(if row { v * r } else { v / r });
                }
                ratio_size(t, v, from, edge, row)
            });
            let automatic = matches!(min, ComputedLengthOrAuto::Auto | ComputedLengthOrAuto::AutoMin(_))
                && !t.is_scroll_container();
            // Reserve the grid minimum during flexing, before the table
            // enforces it again in intrinsic_limits during final layout.
            let table = matches!(t.display, Display::Table | Display::InlineTable);
            let grid_minimum =
                table && (!row || t.table_layout == lhtml_css::properties::TableLayout::Auto || t.width.is_auto());
            // A specified main size caps the automatic minimum. If the
            // item cannot shrink below that cap, no content scan is needed.
            let can_shrink = t.flex_shrink > 0. && (basis.is_some() || upper.is_finite());
            let redundant = specified == Some(0.)
                || (!can_shrink && specified.zip(definite).is_some_and(|(cap, base)| base >= cap));
            let mut ratio_width = None;
            let mut balanced = None;
            let column_flow = super::vertical::sized_in_columns(tree, child);
            let mut captions = 0.;
            let (small, large) = if definite.is_some()
                && !grid_minimum
                && (!measure_wrapped_min || specified.is_some())
                && intrinsic_main.is_none()
                && (!automatic || redundant)
                && !matches!(min, ComputedLengthOrAuto::Intrinsic(_))
                && !matches!(max, ComputedLengthOrNone::Intrinsic(_))
            {
                (0., 0.)
            } else if let BoxKind::Replaced(content) = &child.kind {
                // Measure without main-axis constraints. They apply to the
                // hypothetical size, not to the flex base (section 9.2).
                let mut natural = (**t).clone();
                if row {
                    natural.width = ComputedLengthOrAuto::Auto;
                    natural.min_width = ComputedLengthOrAuto::Auto;
                    natural.max_width = ComputedLengthOrNone::None;
                } else {
                    natural.height = ComputedLengthOrAuto::Auto;
                    natural.min_height = ComputedLengthOrAuto::Auto;
                    natural.max_height = ComputedLengthOrNone::None;
                }
                let (w, h) = replaced_size(&natural, content, cb, p, e);
                // A definite stretch is also the preferred cross size for
                // intrinsic measurement of an image with a natural ratio.
                let size = transfer.unwrap_or(if row { w } else { h });
                (size, size)
            } else if row {
                let (_, min, max) = block_heights(t, cb.height, dy);
                let mut h = cross;
                if column_flow
                    && h.is_none()
                    && let Some(space) = line_space.or(cb.height)
                {
                    // The width of an orthogonal item follows from how far its columns reach.
                    let (low, high) = self.vertical_inline_sizes(id);
                    let fit = clamp(space - dy - m.vertical(), low, high);
                    if line_space.is_some() {
                        balanced = Some(clamp(fit, min, max));
                    }
                    h = Some(fit);
                }
                let h = h.map(|h| clamp(h, min, max));
                let (small, mut large) = self.with_intrinsic_height(id, h, |layout| layout.intrinsic_widths(id));
                if definite.is_none()
                    && matches!(t.display, Display::Block | Display::FlowRoot)
                    && !t.contain.size
                    && !t.contain.inline_size
                {
                    let room = (cb.width - edge - margin).max(0.);
                    large = large.max(self.fixed_table_contribution(child, room));
                }
                (small, large)
            } else if column_flow {
                self.vertical_inline_sizes(id)
            } else {
                let outer = dx + m.horizontal();
                let width = cross.unwrap_or_else(|| {
                    self.preferred_width(id, cb.width, line_space.unwrap_or(cb.width) - outer, outer)
                });
                let width = clamp(
                    width,
                    resolve_size(t.min_width, Some(cb.width)).map_or(0., |x| content_size(x, t, dx)),
                    content_size(resolve_max(t.max_width, Some(cb.width)), t, dx),
                );
                if line_space.is_some() && t.width.is_auto() {
                    balanced = Some(width);
                }
                // Cache scalar contributions across ancestor reflows. The item
                // cache also retains reusable layouts at their measured size.

                // A transferred height gives descendants a percentage basis
                // even in an auto-height column. Its cap can depend on cb.height.
                let ratio = automatic
                    && t.height.is_auto()
                    && t.aspect_ratio.is_some()
                    && !matches!(t.max_height, ComputedLengthOrNone::Intrinsic(_));
                if ratio {
                    ratio_width = Some(width);
                }
                let atomic = ratio
                    || (t.height.is_auto()
                        && t.min_height.is_auto()
                        && t.aspect_ratio.is_none()
                        && matches!(t.max_height, ComputedLengthOrNone::None));
                let key = if atomic {
                    // fit-content limits depend on available room even at a forced width.
                    HeightKey::Atomic {
                        id,
                        width: width.to_bits(),
                        basis: cb.width.to_bits(),
                        block_basis: if ratio { cb.height.map(f32::to_bits) } else { None },
                    }
                } else {
                    HeightKey::Contents(id, width.to_bits())
                };
                let h = if let Some(&h) = self.content_heights.get(&key) {
                    h
                } else {
                    if !natural_height && !self.budget.take(1, 0) {
                        break;
                    }
                    let h = if atomic {
                        self.flex_item(id, space, Some(width), None, true, None)
                            .0
                            .content
                            .height
                    } else {
                        let saved = self.budget.begin_measurement();
                        // Measure the grid without the table height constraints.
                        // They clamp the hypothetical size, not the flex base.
                        let grid = if table {
                            self.table_contents(id, (Edges::ZERO, Edges::ZERO), width, None, 0., f32::INFINITY)
                                .map(|(h, _)| h)
                        } else {
                            None
                        };
                        let h = grid.unwrap_or_else(|| {
                            self.independent_contents(id, ContainingBlock { width, height: None }).1
                        });
                        self.budget.end_measurement(saved);
                        h
                    };
                    self.content_heights.insert(key, h);
                    h
                };
                // Captions occupy space but do not grow or shrink with the grid.
                captions = self.flex_captions(id, space, width, true);
                let grid = (h - captions).max(0.);
                (grid, grid)
            };
            let intrinsic = |kind| match kind {
                IntrinsicWidth::MinContent => small,
                IntrinsicWidth::MaxContent => large,
                IntrinsicWidth::FitContent => clamp(basis.unwrap_or(large) - edge - margin, small, large),
            };
            let base = match basis_value {
                // Flexbox §9.2 and Sizing 4 §3.2. The fit-content argument
                // replaces available space. The ratio shortcut is for a
                // content basis, so it cannot replace this preferred size.
                ComputedLengthOrAuto::FitContent(room) => resolve_size(ComputedLengthOrAuto::Length(room), basis)
                    .map_or(large, |room| clamp(room - edge - margin, small, large)),
                ComputedLengthOrAuto::Intrinsic(kind) => definite.or(transfer).unwrap_or_else(|| intrinsic(kind)),
                _ => definite.or(transfer).unwrap_or(large),
            };
            let max = match max {
                ComputedLengthOrNone::Intrinsic(v) => intrinsic(v),
                _ => content_size(resolve_max(max, basis), t, edge),
            };
            let floor = resolve_size(min, basis).map_or(0., |x| content_size(x, t, edge));
            let min = if let ComputedLengthOrAuto::Intrinsic(v) = min {
                intrinsic(v)
            } else if automatic {
                small
                    .max(transfer.unwrap_or_default())
                    .min(specified.unwrap_or(f32::INFINITY))
                    .min(max)
                    .max(floor)
            } else {
                floor
            };
            let min = if grid_minimum { min.max(small) } else { min };
            if let Some(kind) = intrinsic_main
                && t.visibility != Visibility::Collapse
            {
                // Flexbox §9.9.1. An intrinsic main size comes from the
                // contributions, not the hypothetical sizes used for auto.
                let content = intrinsic(kind);
                let constraint_base = if basis_value.is_auto() { content } else { base };
                let outer =
                    main_contribution(content, specified, constraint_base, (min, max), t) + edge + margin + captions;
                if wrap && kind == IntrinsicWidth::MinContent {
                    intrinsic_sum = intrinsic_sum.max(outer);
                } else {
                    intrinsic_sum += outer;
                }
            }
            if measure_wrapped_min {
                // Flexbox §9.9.1.3. Each item can occupy its own line.
                if t.visibility != Visibility::Collapse {
                    let mut contribution = specified.unwrap_or(small.max(transfer.unwrap_or_default()));
                    if t.flex_grow == 0. {
                        contribution = contribution.min(base);
                    }
                    if t.flex_shrink == 0. {
                        contribution = contribution.max(base);
                    }
                    wrapped_min = wrapped_min.max(clamp(contribution, min, max) + edge + margin + captions);
                }
            }
            let mut auto = [
                t.margin_left.is_auto(),
                t.margin_right.is_auto(),
                t.margin_top.is_auto(),
                t.margin_bottom.is_auto(),
            ];
            if !row {
                auto.rotate_left(2)
            }
            if flip {
                auto.swap(0, 1)
            }
            if cross_flip {
                auto.swap(2, 3)
            }
            items.push(Item {
                id,
                base,
                measured: large,
                ratio_width,
                balanced,
                min,
                max,
                extra: edge + margin + captions,
                grow: t.flex_grow,
                shrink: t.flex_shrink,
                target: base,
                frozen: false,
                violation: 0.,
                align,
                baseline: None,
                auto,
                fragment: None,
                strut: None,
            });
        }

        items.sort_by_key(|i| tree.get(i.id).style.order);
        let mut children = Vec::new();
        let mut height = cb.height.unwrap_or(lower);
        let mut flex_baselines = [None; 2];
        // Section 4.4. The first pass records line struts for collapsed items.
        let mut prior = HashMap::new();
        for pass in 0..=usize::from(collapse) {
            if !self.budget.take(items.len(), 0) {
                break;
            }
            // The percentage basis stays fixed when the automatic minimum
            // grows the column. Reuse the contributions collected above.
            let mut main = if let Some(size) = basis.filter(|_| row || !natural_height) {
                size
            } else {
                let natural = if measure_wrapped_min {
                    wrapped_min
                } else if let Some(kind) = intrinsic_main {
                    if wrap && kind == IntrinsicWidth::MinContent {
                        intrinsic_sum
                    } else {
                        intrinsic_sum + gaps(gap, visible(&items))
                    }
                } else {
                    items.iter().map(|i| i.hypothetical() + i.extra).sum::<f32>() + gaps(gap, visible(&items))
                };
                clamp(natural, basis.unwrap_or(lower), upper)
            };
            let gap = if fit_inline {
                let min_content = items.iter().map(|i| i.hypothetical() + i.extra).fold(0., f32::max);
                main = clamp(clamp(self.viewport_height, min_content, main), lower, upper);
                axis_gaps(s, Some(main), None).0
            } else {
                gap
            };
            // Section 9.3. Wrap using hypothetical outer sizes, before flexing.
            let breaks = if pass == 0 {
                balanced_breaks(s, items.iter().map(|i| i.hypothetical() + i.extra), main, gap)
            } else {
                None
            };
            let mut lines = Vec::new();
            let mut line = Line::default();
            let mut used = 0.;
            let mut longest = 0_f32;
            let mut occupied = false;
            for (j, i) in items.iter().enumerate() {
                if i.strut.is_some() {
                    line.end = j + 1;
                    continue;
                }
                let outer = i.hypothetical() + i.extra;
                if wrap && occupied && breaks.as_ref().map_or(used + gap + outer > main, |b| b[j]) {
                    longest = longest.max(used);
                    lines.push(line);
                    line = Line {
                        start: j,
                        ..Line::default()
                    };
                    occupied = false;
                    used = 0.;
                }
                if occupied {
                    used += gap
                }
                occupied = true;
                used += outer;
                line.end = j + 1;
            }
            lines.push(line);
            // max-height limits line collection. An auto-height column
            // packs against the tallest collected line, including gaps.
            if !row && wrap && basis.is_none() && !fit_inline && lines.len() > 1 {
                main = clamp(longest.max(used), lower, upper);
            }
            for l in &mut lines {
                let slice = &mut items[l.start..l.end];
                // Only lines that lost items, rewrapped or resized need another pass.
                if pass == 1
                    && let Some(old) = prior.remove(&(l.start, l.end, main.to_bits()))
                {
                    *l = old;
                    continue;
                }
                resolve(slice, main - gaps(gap, visible(slice)), &mut self.budget);
                for i in slice.iter_mut() {
                    if i.strut.is_none() {
                        let t = &tree.get(i.id).style;
                        let margin = margins_auto_zero(t, edge_basis);
                        let stretch = !wrap && matches!(i.align, A::Stretch | A::Normal) && !i.auto[2] && !i.auto[3];
                        // A definite single line can stretch on the first layout. This
                        // also avoids a second subtree traversal at each nesting level.
                        let (p, e) = self.table_edges(i.id, edge_basis);
                        let dx = p.horizontal() + e.horizontal();
                        let dy = p.vertical() + e.vertical();
                        let (width, height) = if row {
                            let h = if !natural_height && t.height.is_auto() {
                                cb.height.filter(|_| stretch).map(|h| {
                                    let captions = self.flex_captions(i.id, space, i.target, false);
                                    (h - margin.vertical() - dy - captions).max(0.)
                                })
                            } else {
                                None
                            };
                            (Some(i.target), i.balanced.or(h))
                        } else {
                            let w = if t.width.is_auto() {
                                stretch.then_some((cb.width - margin.horizontal() - dx).max(0.))
                            } else {
                                None
                            };
                            (i.balanced.or(w), Some(i.target))
                        };
                        // Reuse the measured layout when flexing preserves its
                        // natural size, including its original ratio basis.
                        let basis = if t.flex_basis.is_auto() { t.height } else { t.flex_basis };
                        let natural = !row
                            && !super::vertical::flow_box(tree, tree.get(i.id))
                            && (i.ratio_width.is_some() || cb.height.is_none() && t.aspect_ratio.is_none())
                            && resolve_flex_basis(basis, cb.height, t, 0., 0.).is_none()
                            && t.height.is_auto()
                            && i.target == i.measured
                            && !matches!(tree.get(i.id).kind, BoxKind::Replaced(_));
                        let (width, height) = if natural {
                            (i.ratio_width.or(width), None)
                        } else {
                            (width, height)
                        };
                        // Resolve percentages against the initial single-line
                        // stretch size while still measuring natural content.
                        let stretch_basis = (natural_height && row && stretch && t.height.is_auto())
                            .then(|| (cb.height.unwrap() - margin.vertical() - dy).max(0.));
                        let (f, cost) = self.flex_item(i.id, space, width, height, !row, stretch_basis);
                        if !i.auto[2] && !i.auto[3] {
                            i.baseline = self.item_baseline(&f, row, i.align, central).map(|(group, offset)| {
                                // CSS Align 3 §9.2: vertical lines share the
                                // edge their block flow and preference face,
                                // independent of the order along the main axis.
                                let opposite = !row
                                    && t.writing_mode != WritingMode::HorizontalTb
                                    && block_reversed(t) != cross_reversed;
                                (group ^ usize::from(opposite), offset)
                            });
                        }
                        i.fragment = Some((f, cost));
                    }
                    l.measure(i, row);
                }
            }
            // Section 9.4. Align lines only after applying the container constraints.
            let natural = lines.iter().map(|l| l.cross).sum::<f32>() + gaps(cgap, lines.len());
            let cross = if row {
                if natural_height {
                    natural.max(cb.height.unwrap()).min(upper)
                } else {
                    cb.height.unwrap_or_else(|| clamp(natural, lower, upper))
                }
            } else {
                cb.width
            };
            height = if row { cross } else { main };
            let free = cross - natural;
            let stretch = matches!(s.align_content, A::Stretch | A::Normal) && free > 0.;
            let count = lines.len();
            let (offset, between) = if wrap {
                distribute(s.align_content, free, count, wrap_rev, cross_flip)
            } else {
                (0., 0.)
            };
            // Give each remaining line its share of leftover stretch, in f64,
            // so reverse placement still meets the far cross edge.
            let mut leftover = if stretch { f64::from(free) } else { 0. };
            let mut remaining_lines = count;
            let mut packed = 0_f64;
            'lines: for (line_index, l) in lines.into_iter().enumerate() {
                let extra = if stretch && remaining_lines > 0 {
                    let share = leftover / remaining_lines as f64;
                    leftover -= share;
                    remaining_lines -= 1;
                    share
                } else {
                    0.
                };
                let line_offset = f64::from(offset) + line_index as f64 * f64::from(between) + packed;
                let extent = if !wrap {
                    f64::from(cross)
                } else if stretch && line_index + 1 == count {
                    // Close on the remaining edge so reverse placement has no leftover.
                    (f64::from(cross) - line_offset).max(f64::from(l.cross))
                } else {
                    f64::from(l.cross) + extra
                };
                packed += extent + f64::from(cgap);
                let line_offset = line_offset as f32;
                let extent = extent as f32;
                let slice = &mut items[l.start..l.end];
                if collapse && pass == 0 {
                    if !slice
                        .iter()
                        .any(|i| tree.get(i.id).style.visibility == Visibility::Collapse)
                    {
                        prior.insert((l.start, l.end, main.to_bits()), l);
                        continue;
                    }
                    for i in slice {
                        if tree.get(i.id).style.visibility == Visibility::Collapse {
                            i.strut = Some(extent);
                            i.base = 0.;
                            i.min = 0.;
                            i.max = 0.;
                            i.extra = 0.;
                            i.grow = 0.;
                            i.shrink = 0.;
                            i.auto = [false; 4];
                        }
                    }
                    continue;
                }
                let free = remaining(slice, main - gaps(gap, visible(slice)));
                // Section 9.5. Positive space goes to auto margins before alignment.
                let autos = slice
                    .iter()
                    .map(|i| usize::from(i.auto[0]) + usize::from(i.auto[1]))
                    .sum::<usize>();
                let share = free.max(0.) / autos.max(1) as f32;
                let (cursor, between_items) =
                    distribute(justify, free - share * autos as f32, visible(slice), reverse, flip);
                let mut cursor = f64::from(cursor);
                let between_items = f64::from(between_items);
                let share = f64::from(share);
                let first_child = children.len();
                for (index, i) in slice.iter_mut().filter(|i| i.strut.is_none()).enumerate() {
                    let (mut f, mut cost) = i.fragment.take().unwrap();
                    let r = f.margin_box();
                    let mut outer = if row { r.height } else { r.width };
                    let t = &tree.get(i.id).style;
                    let cross_auto = if row { t.height.is_auto() } else { t.width.is_auto() };
                    // An auto width that did not stretch is fit-content in
                    // the final line. Keep the already flexed height and
                    // the container's original basis for percentage edges.
                    if !row
                        && wrap
                        && cross_auto
                        && (!matches!(i.align, A::Stretch | A::Normal) || i.auto[2] || i.auto[3])
                        && t.aspect_ratio.is_none()
                        && !matches!(tree.get(i.id).kind, BoxKind::Replaced(_))
                        && extent > outer
                    {
                        let width = self.shrink_to_fit(i.id, extent - outer + f.content.width);
                        if width > f.content.width && self.budget.take(1, 0) {
                            (f, cost) = self.flex_item(i.id, space, Some(width), Some(i.target), true, None);
                            outer = f.margin_box().width;
                        }
                    }
                    let shift = if i.auto[2] || i.auto[3] {
                        if i.auto[2] {
                            (extent - outer).max(0.) / if i.auto[3] { 2. } else { 1. }
                        } else {
                            0.
                        }
                    } else if matches!(i.align, A::Stretch | A::Normal) && cross_auto {
                        let old = if row { f.content.height } else { f.content.width };
                        let target = (extent - outer + old).max(0.);
                        // §9.4 step 11. The natural height can already equal
                        // the target while descendants still use a smaller basis.
                        let ratio = if row {
                            ratio_size(
                                t,
                                f.content.width,
                                f.padding.horizontal() + f.border.horizontal(),
                                f.padding.vertical() + f.border.vertical(),
                                false,
                            )
                        } else {
                            None
                        };
                        let basis_changed = row
                            && (cb.height.is_some_and(|h| wrap || h != extent) || ratio.is_some_and(|h| h != target));
                        // §9.8.1. An auto-height row measured percentages as auto.
                        // The stretched size is definite even when this item set
                        // the line (target == old). Ratio and definite containers
                        // already resolved those percentages above.
                        let percentage_basis = target == old
                            && row
                            && cb.height.is_none()
                            && !natural_height
                            && ratio.is_none()
                            && indefinite_percentage_height(tree, i.id);
                        if (wrap || row && (natural_height || cb.height.is_none()))
                            && (target != old || basis_changed || percentage_basis)
                            && self.budget.take(1, 0)
                        {
                            let (w, h) = if row {
                                let captions = self.flex_captions(i.id, space, i.target, false);
                                (i.target, (target - captions).max(0.))
                            } else {
                                (target, i.target)
                            };
                            (f, cost) = self.flex_item(i.id, space, Some(w), Some(h), !row, None);
                            outer = if row {
                                f.margin_box().height
                            } else {
                                f.margin_box().width
                            };
                        }
                        0.
                    } else if let Some((k, position)) = i.baseline {
                        let (above, below) = l.baselines[k].unwrap();
                        let from_end = if row && !inline_main { inline_flip } else { cross_flip };
                        let end = if !row && above + below > extent {
                            // Baseline fallback is safe for the group (§4.2).
                            cross_reversed
                        } else {
                            (k == 1) ^ from_end
                        };
                        let baseline = if end { extent - below } else { above };
                        reflect(baseline - position, extent, outer, cross_flip)
                    } else {
                        distribute(i.align, extent - outer, 1, wrap_rev, cross_flip).0
                    };
                    if cost.glyphs > self.budget.glyphs {
                        let mut left = self.budget.glyphs;
                        let partial = Rc::make_mut(&mut cost);
                        // Intrinsic work may have consumed glyphs without
                        // emitting text. Charge up to the remaining allowance.
                        partial.glyphs = left;
                        limit_text(Arc::make_mut(&mut f.children), &mut left, partial);
                    }
                    if i.auto[0] {
                        cursor += share
                    }
                    let x = reflect(
                        (cursor + index as f64 * between_items) as f32,
                        main,
                        i.target + i.extra,
                        flip,
                    );
                    let y = reflect(line_offset + shift, cross, outer, cross_flip);
                    f.content.x += if row { x } else { y };
                    f.content.y += if row { y } else { x };
                    cursor += f64::from(i.target + i.extra + gap);
                    if i.auto[1] {
                        cursor += share
                    }
                    if !self.budget.commit_measurement(&cost) {
                        break 'lines;
                    }
                    children.push(Fragment::Box(f));
                }
                if s.writing_mode == WritingMode::HorizontalTb {
                    for (group, baseline) in flex_baselines.iter_mut().enumerate() {
                        let last = group == 1;
                        if line_index == if last ^ wrap_rev { count - 1 } else { 0 } {
                            *baseline = line_baseline(&children[first_child..], slice, row, reverse, last);
                        }
                    }
                }
            }
        }
        if s.writing_mode == WritingMode::HorizontalTb
            && cb.height.is_none()
            && let Some(line) = self.empty_flex_line(b)
        {
            height = clamp(line, lower, upper);
        }
        for (id, align) in absolute {
            use crate::fragment::FlexStaticAxis;

            let main = FlexStaticAxis {
                align: match justify {
                    A::SpaceAround | A::SpaceEvenly => A::Center,
                    a => a,
                },
                reverse,
                flip,
            };
            let cross = FlexStaticAxis {
                align,
                reverse: wrap_rev,
                flip: cross_flip,
            };
            let mut f = self.placeholder(id, 0., 0.);
            f.kind = FragmentKind::FlexPlaceholder(id, if row { [main, cross] } else { [cross, main] });
            f.content.width = cb.width;
            f.content.height = height;
            children.push(Fragment::Box(f));
        }
        Flow {
            flex_baselines,
            children,
            content_height: height,
            margins: CollapsedBlockMargins::default(),
        }
    }
}
