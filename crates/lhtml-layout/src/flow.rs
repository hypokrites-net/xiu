//! Block layout: the normal flow of block-level boxes (CSS 2.1 9.4.1), their widths and
//! heights (10.3.3, 10.6.3, min and max sizes by 10.4 and 10.7, `box-sizing`), margin
//! collapsing (8.3.1), replaced elements' used sizes (10.3.2, 10.6.2), and the entry point.

use lhtml_dom::NodeId;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use lhtml_css::ComputedValues;
use lhtml_css::properties::{BoxSizing, Clear, Direction, Display, Visibility, WritingMode};
use lhtml_css::values::{ComputedLength, ComputedLengthOrAuto, ComputedLengthOrNone, IntrinsicWidth};
use lhtml_text::TextSystem;

use crate::box_tree::{BoxId, BoxKind, BoxTree, ImageInfo, ReplacedContent, horizontal_main, uses_flex_layout};
use crate::fragment::{BoxFragment, Fragment, FragmentKind, FragmentTree, UsedTracks};
use crate::inline::{FontInfo, Segment};
use crate::{Edges, MAX_FRAGMENTS, MAX_FRAGMENTS_PER_NODE, MAX_LAYOUT_GLYPHS, Rect, Size};

mod bidi;
mod columns;
mod flex;
pub(crate) mod grid;
mod multicol;
mod table;
pub(crate) mod vertical;

pub(crate) use table::{clear_table_wrapper_overflow, first_table_row_baseline};

/// The viewport (the initial containing block), in CSS px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub width: f32,
    pub height: f32,
}

/// Lays out a box tree in a viewport, measuring text with `text`.
pub fn layout(tree: &BoxTree, viewport: Viewport, text: &mut dyn TextSystem) -> FragmentTree {
    layout_changed(tree, viewport, text, &mut BlockMeasurements::default(), None)
}

#[derive(Clone, Debug, Default)]
pub struct BlockMeasurements {
    // Even after the last float disappears, the previous sibling lines
    // may still reflect it. Only reuse between two normal-flow layouts.
    independent: bool,
    measured: HashMap<NodeId, Measurement>,
    /// Number of maximal unaffected blocks reused on the last update.
    pub reused: usize,
}

#[derive(Clone, Copy, Debug)]
struct Measurement {
    cb: ContainingBlock,
    direction: Direction,
    root: bool,
    margins: CollapsedBlockMargins,
    y: f32,
    child_fragments: usize,
    glyphs: usize,
}

/// One allowance for the entire layout, including atomic inlines, floats,
/// positioned descendants and fragments brought forward from a prior layout.
#[derive(Clone)]
pub(crate) struct Budget {
    delta: Option<HashMap<NodeId, usize>>,
    fragments: usize,
    glyphs: usize,
    cached_glyphs: usize,
    per_node: usize,
    counts: HashMap<NodeId, usize>,
    pub(crate) truncated: bool,
    drop_cap_truncated: bool,
}

#[derive(Clone)]
pub(crate) struct ItemCost {
    fragments: usize,
    glyphs: usize,
    counts: HashMap<NodeId, usize>,
    truncated: bool,
    drop_cap_truncated: bool,
}

impl Budget {
    pub(crate) fn new(per_node: usize, fragments: usize, glyphs: usize) -> Self {
        Self {
            delta: None,
            fragments,
            per_node,
            glyphs,
            cached_glyphs: 2 * glyphs,
            counts: HashMap::new(),
            truncated: false,
            drop_cap_truncated: false,
        }
    }

    // Keep speculative item costs separate until flex sizing decides
    // whether the fragment survives. Shaped segments stay cached either way.
    pub(crate) fn begin_measurement(&mut self) -> Self {
        let mut local = Self::new(self.per_node, self.fragments, self.glyphs);
        local.cached_glyphs = self.cached_glyphs;
        // Move the live counts so nested work sees all prior usage. Only
        // journal this item's increments, independent of the prefix size.
        local.counts = std::mem::take(&mut self.counts);
        local.delta = Some(HashMap::new());
        std::mem::replace(self, local)
    }

    pub(crate) fn end_measurement(&mut self, mut saved: Self) -> ItemCost {
        saved.cached_glyphs = self.cached_glyphs;
        saved.counts = std::mem::take(&mut self.counts);
        let counts = self.delta.take().unwrap();
        for (node, count) in &counts {
            *saved.counts.get_mut(node).unwrap() -= count;
        }
        let local = std::mem::replace(self, saved);
        ItemCost {
            fragments: self.fragments - local.fragments,
            glyphs: self.glyphs - local.glyphs,
            counts,
            truncated: local.truncated,
            drop_cap_truncated: local.drop_cap_truncated,
        }
    }

    fn commit_measurement(&mut self, cost: &ItemCost) -> bool {
        // A sibling may have committed since measurement. Check the whole
        // delta before changing any allowance, including an enclosing journal.
        if cost
            .counts
            .iter()
            .any(|(node, n)| *n > self.per_node - self.counts.get(node).copied().unwrap_or(0))
        {
            self.truncated = true;
            return false;
        }
        if !self.take(cost.fragments, cost.glyphs) {
            return false;
        }
        self.truncated |= cost.truncated;
        self.drop_cap_truncated |= cost.drop_cap_truncated;
        for (&node, &count) in &cost.counts {
            self.record_node(node, count);
        }
        true
    }

    fn record_node(&mut self, node: NodeId, count: usize) {
        *self.counts.entry(node).or_default() += count;
        if let Some(delta) = &mut self.delta {
            *delta.entry(node).or_default() += count;
        }
    }

    pub(crate) fn take(&mut self, fragments: usize, glyphs: usize) -> bool {
        if fragments > self.fragments || glyphs > self.glyphs {
            self.truncated = true;
            return false;
        }
        self.fragments -= fragments;
        self.glyphs -= glyphs;
        true
    }

    pub(crate) fn take_node(&mut self, node: Option<NodeId>, count: usize) -> bool {
        let Some(node) = node else { return true };
        let used = self.counts.entry(node).or_default();
        if count > self.per_node - *used {
            self.truncated = true;
            return false;
        }
        self.record_node(node, count);
        true
    }

    pub(crate) fn cache(&mut self, glyphs: usize) -> bool {
        if glyphs > self.cached_glyphs {
            self.truncated = true;
            return false;
        }
        self.cached_glyphs -= glyphs;
        true
    }
}

/// Reflow a changed branch. Unchanged block fragments are moved intact, then placed
/// using their saved collapsed margins. Ancestors still resolve heights and sibling positions.
/// The dirty set includes the changed nodes, their descendants and their ancestors.
pub fn layout_changed(
    tree: &BoxTree,
    viewport: Viewport,
    text: &mut dyn TextSystem,
    measurements: &mut BlockMeasurements,
    previous: Option<(&mut FragmentTree, &HashSet<NodeId>)>,
) -> FragmentTree {
    layout_with_budget(
        tree,
        viewport,
        text,
        measurements,
        previous,
        Budget::new(MAX_FRAGMENTS_PER_NODE, MAX_FRAGMENTS, MAX_LAYOUT_GLYPHS),
    )
}

pub(crate) fn layout_with_budget(
    tree: &BoxTree,
    viewport: Viewport,
    text: &mut dyn TextSystem,
    measurements: &mut BlockMeasurements,
    previous: Option<(&mut FragmentTree, &HashSet<NodeId>)>,
    budget: Budget,
) -> FragmentTree {
    let resolved = crate::resolve_from_font(tree, text);
    let tree = resolved.as_ref().unwrap_or(tree);
    let mut reusable = HashMap::new();
    let mut grids = HashMap::new();
    measurements.reused = 0;
    // Reusable fragments already include their final offsets. Replaying the
    // positioning pass on them would translate unchanged descendants twice.
    let positioned = tree.has_positioned_boxes();
    let floating = tree.has_floats();
    let independent = !positioned && !floating;
    let was_independent = std::mem::replace(&mut measurements.independent, independent);
    if let Some((old, dirty)) =
        previous.filter(|(old, _)| independent && was_independent && !old.truncated && !tree.truncated)
    {
        // A grid in a block that stays as it was is not laid out again.
        grids = std::mem::take(&mut old.grids);
        grids.retain(|node, _| !dirty.contains(node));
        let mut stack: Vec<_> = old.root.take().into_iter().collect();
        while let Some(fragment) = stack.pop() {
            if let Some(node) = fragment.node
                && !dirty.contains(&node)
                && measurements.measured.contains_key(&node)
            {
                reusable.insert(node, fragment);
            } else {
                stack.extend(
                    Arc::unwrap_or_clone(fragment.children)
                        .into_iter()
                        .filter_map(|child| match child {
                            Fragment::Box(child) => Some(child),
                            _ => None,
                        }),
                );
            }
        }
    } else {
        measurements.measured.clear();
    }
    // a viewport is a length like any other: finite, from 0 to lhtml_css::MAX_LENGTH
    let size = Size {
        width: lhtml_css::clamp_length(viewport.width).max(0.0),
        height: lhtml_css::clamp_length(viewport.height).max(0.0),
    };
    let mut result = FragmentTree {
        truncated: tree.truncated,
        drop_cap_truncated: false,
        root: None,
        viewport: size,
        scroll_bars_hidden: false,
        scrollable: size,
        page_scroll: (0., 0.),
        canvas_background: lhtml_css::Rgba::TRANSPARENT,
        canvas_background_node: None,
        columns: Vec::new(),
        grids: HashMap::new(),
    };
    let Some(root) = tree.root() else {
        return result;
    };
    let mut cx = Layout {
        budget,
        measurements,
        reusable,
        tree,
        text,
        intrinsic: HashMap::new(),
        vertical_intrinsic: HashMap::new(),
        intrinsic_row_heights: HashMap::new(),
        content_heights: HashMap::new(),
        subgrid: None,
        row_lines: HashMap::new(),
        flex_items: HashMap::new(),
        segments: HashMap::new(),
        joined: HashMap::new(),
        first_line_fonts: HashMap::new(),
        fonts: HashMap::new(),
        fitted_styles: HashMap::new(),
        floats: crate::float::Floats::default(),
        line_floats: Vec::new(),
        float_layouts: HashMap::new(),
        floating,
        text_overflow_host: None,
        block_clamp: None,
        auto_clamps: HashMap::new(),
        balance_deferred: false,
        spanning: None,
        within: 0,
        noted: Default::default(),
        columns: HashMap::new(),
        grid_areas: HashMap::new(),
        grids,
        vertical_line: false,
        viewport_height: size.height,
    };
    let icb = ContainingBlock {
        width: size.width,
        height: Some(size.height),
    };
    if !cx.budget.take(1, 0) {
        result.truncated = true;
        return result;
    }
    let (mut fragment, margins) = if tree.get(root).style.position.is_absolute() {
        (cx.placeholder(root, 0., 0.), CollapsedBlockMargins::default())
    } else if tree.get(root).is_float() {
        // A floated root shrinks to fit and goes to its side of the initial
        // containing block, the only float there (CSS 2.2 §9.5.1).
        let mut fragment = cx.atomic(root, icb);
        fragment.kind = FragmentKind::Block;
        let margin_box = fragment.margin_box();
        let x = match tree.get(root).style.float {
            lhtml_css::properties::Float::Right => icb.width - margin_box.width,
            _ => 0.,
        };
        fragment.content = fragment.content.translate(x - margin_box.x, -margin_box.y);
        (fragment, CollapsedBlockMargins::default())
    } else {
        cx.block_level(root, icb, true, icb.width, tree.get(root).style.direction)
    };
    // Release speculative ownership before positioning mutates the final tree.
    cx.flex_items.clear();
    // the root's margins collapse with nothing: its border box sits below its top margin
    fragment.content.y += margins.start.solve();
    if positioned {
        cx.position_root(&mut fragment, size);
    }
    // the root's overflow goes to the viewport, or the body's when the root's is visible
    let viewport_node = if tree.get(root).style.overflow_not_visible() {
        tree.get(root).node
    } else {
        tree.body().and_then(|b| tree.get(b).node)
    };
    crate::fragment::record_scrollable_overflow(&mut fragment, viewport_node);
    let content = crate::fragment::content_extent(&fragment, true, false);
    // a transformed root counts where it is drawn, which the contents' extent holds
    let (right, bottom) = match fragment.transform_at(0., 0.) {
        Some(_) => (0., 0.),
        None => (fragment.margin_box().right(), fragment.margin_box().bottom()),
    };
    // positions are sums of clamped lengths: finite, though they may pass MAX_LENGTH
    result.scrollable = Size {
        width: lhtml_css::clamp_length(size.width.max(right).max(content.width)),
        height: lhtml_css::clamp_length(size.height.max(bottom).max(content.height)),
    };
    // the canvas takes the root's background, or the body's when the root's is transparent
    let root_box = tree.get(root);
    let root_background = root_box.style.resolve_color(root_box.style.background_color);
    if root_background.a > 0 || root_box.style.background_image.is_some() {
        result.canvas_background = root_background;
        result.canvas_background_node = root_box.node;
    } else if let Some(body) = tree.body() {
        let body = tree.get(body);
        result.canvas_background = body.style.resolve_color(body.style.background_color);
        result.canvas_background_node = body.node;
    }
    result.root = Some(fragment);
    result.columns = cx
        .columns
        .into_iter()
        .map(|(node, (n, pitch))| (node, n, pitch))
        .collect();
    result.columns.sort_by_key(|c| c.0);
    result.grids = cx.grids;
    result.truncated |= cx.budget.truncated;
    result.drop_cap_truncated = cx.budget.drop_cap_truncated;
    result
}

/// The union of every fragment's border box (or line, or text), from an origin: walked with
/// a stack of its own rather than by recursion.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum HeightKey {
    Contents(BoxId, u32),
    Atomic {
        id: BoxId,
        width: u32,
        basis: u32,
        block_basis: Option<u32>,
    },
}

/// One layout run's state: the tree, the text system and what has been measured.
pub(crate) struct Layout<'a> {
    pub(crate) budget: Budget,
    measurements: &'a mut BlockMeasurements,
    reusable: HashMap<NodeId, BoxFragment>,
    pub(crate) floats: crate::float::Floats,
    /// The floats among the lines that inline layout gave last, each with the index of the line
    /// it comes before.
    pub(crate) line_floats: Vec<(usize, BoxFragment)>,
    /// Floats of the paragraphs being balanced or fitted, and atomic inlines of the latter, laid
    /// out once for every attempt.
    pub(crate) float_layouts: HashMap<BoxId, BoxFragment>,
    floating: bool,
    pub(crate) tree: &'a BoxTree,
    pub(crate) text: &'a mut dyn TextSystem,
    subgrid: Option<(BoxId, grid::Subgrid)>,
    /// The lines each row subgrid has from its parent, for its widths.
    row_lines: HashMap<BoxId, Rc<grid::Lines>>,
    flex_items: HashMap<flex::Constraints, (BoxFragment, Rc<ItemCost>)>,
    content_heights: HashMap<HeightKey, f32>,
    intrinsic: HashMap<(BoxId, Option<u32>), (f32, f32)>,
    vertical_intrinsic: HashMap<BoxId, (f32, f32)>,
    // During grid and flex measurement, affected ancestors bypass the width cache.
    // Store the containing height for replaced descendants and lane auto-repeat,
    // and the content height for nested flex containers.
    intrinsic_row_heights: HashMap<BoxId, Option<f32>>,
    /// Each text box's shaped segments (they do not depend on the available width).
    pub(crate) segments: HashMap<BoxId, (Rc<Vec<Segment>>, bool)>,
    /// What the text beside a text box does to its shaping, until its segments are shaped.
    pub(crate) joined: HashMap<BoxId, crate::inline::Joined>,
    pub(crate) first_line_fonts: HashMap<BoxId, Rc<crate::inline::FirstLineFonts>>,
    /// Font metrics by style (the tree keeps every style alive while it runs).
    pub(crate) fonts: HashMap<usize, FontInfo>,
    /// Styles that `text-fit` has scaled, by the style's address and the factor's bits.
    pub(crate) fitted_styles: HashMap<(usize, u32), Arc<ComputedValues>>,
    /// The block container whose `text-overflow` and `overflow` apply to the lines of the
    /// anonymous block being laid out (css-overflow-3 §5.1); taken on entry to each box.
    text_overflow_host: Option<BoxId>,
    // Scoped to one in-flow child so atomic and intrinsic layouts cannot
    // consume an ancestor's lines.
    block_clamp: Option<BlockClamp>,
    /// Line counts chosen for `line-clamp: auto` boxes (css-overflow-4 §4.3), by box.
    auto_clamps: HashMap<BoxId, i32>,
    /// Balanced lines waited for a `line-clamp: auto` container's clamp.
    pub(crate) balance_deferred: bool,
    /// The content box of the multi-column container in whose block formatting context the
    /// layout is: what a spanner spans.
    spanning: Option<ContainingBlock>,
    /// How many multi-column containers are around, and what they have to know of their contents.
    within: usize,
    noted: columns::Noted,
    /// Each multi-column container's column count and pitch, as last laid out.
    pub(crate) columns: HashMap<NodeId, (usize, f32)>,
    /// Each grid container's columns and rows, as last laid out.
    pub(crate) grids: HashMap<NodeId, [Option<UsedTracks>; 2]>,
    /// Positioned descendants' grid areas relative to their containing padding box.
    pub(crate) grid_areas: HashMap<BoxId, Rect>,
    pub(crate) vertical_line: bool,
    viewport_height: f32,
}

#[derive(Clone, Copy)]
struct BlockClamp {
    target: BoxId,
    remaining: i32,
    skipped: bool,
    boxes: bool,
    /// The box with the clamp, and whether content follows `target` in it.
    owner: BoxId,
    follows: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ContainingBlock {
    pub(crate) width: f32,
    /// `None` when it depends on the content (percentage heights inside are `auto`).
    pub(crate) height: Option<f32>,
}

/// Margins that collapse together: the largest positive one plus the most negative one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct CollapsedMargin {
    max_positive: f32,
    min_negative: f32,
}

impl CollapsedMargin {
    pub(crate) fn new(margin: f32) -> CollapsedMargin {
        CollapsedMargin {
            max_positive: margin.max(0.0),
            min_negative: margin.min(0.0),
        }
    }

    pub(crate) fn adjoin(&mut self, other: CollapsedMargin) {
        self.max_positive = self.max_positive.max(other.max_positive);
        self.min_negative = self.min_negative.min(other.min_negative);
    }

    pub(crate) fn solve(&self) -> f32 {
        self.max_positive + self.min_negative
    }
}

/// A block-level box's margins after collapsing with its children's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct CollapsedBlockMargins {
    /// Its top and bottom margins adjoin (an empty box): they collapse through it.
    pub(crate) collapsed_through: bool,
    pub(crate) start: CollapsedMargin,
    pub(crate) end: CollapsedMargin,
}

/// What laying out a block container's contents gives.
struct Flow {
    flex_baselines: [Option<f32>; 2],
    children: Vec<Fragment>,
    content_height: f32,
    margins: CollapsedBlockMargins,
}

/// Placing block-level children and lines one after another, collapsing margins.
struct Placement {
    /// Nothing in flow yet separates the next child's top margin from the parent's.
    collapses_with_parent_start: bool,
    start: CollapsedMargin,
    current: CollapsedMargin,
    // CSS 2.2 §8.3.1. A margin chain containing a cleared, self-collapsing
    // block can adjoin later siblings but not the parent's bottom margin.
    current_has_clearance: bool,
    first_local_float: usize,
    parent_margin: f32,
    position: f32,
}

impl Placement {
    // A collapsing top margin can move the parent past an outside float.
    // Floats inside the parent move with it and still require clearance.
    fn clearance_floor(&self, floor: f32, local: f32, margin: CollapsedMargin) -> f32 {
        if self.collapses_with_parent_start && floor > local {
            let mut start = self.start;
            start.adjoin(CollapsedMargin::new(self.parent_margin));
            // Earlier empty siblings still move the parent if clearance
            // separates this child's margin from the adjoining chain.
            let shift = start.solve() - self.parent_margin;
            start.adjoin(margin);
            // If a local float forces clearance, the child's margin can
            // no longer lift the parent past an external float.
            if local <= 0. && start.solve() - self.parent_margin >= floor {
                return local;
            }
            return (floor - shift).max(local);
        }
        floor
    }

    fn place_block(&mut self, fragment: &mut BoxFragment, margins: CollapsedBlockMargins) {
        let height = fragment.border_box().height;
        if self.collapses_with_parent_start {
            self.start.adjoin(margins.start);
            if margins.collapsed_through {
                self.start.adjoin(margins.end);
                fragment.content.y += self.position;
                return;
            }
            self.collapses_with_parent_start = false;
        } else {
            self.current.adjoin(margins.start);
        }
        let top = self.position + self.current.solve();
        fragment.content.y += top;
        if margins.collapsed_through {
            self.position += height;
            self.current.adjoin(margins.end);
            return;
        }
        self.position = top + height;
        self.current = margins.end;
        self.current_has_clearance = false;
    }

    fn next_top(&self, margin: CollapsedMargin) -> f32 {
        let mut current = self.current;
        if !self.collapses_with_parent_start {
            current.adjoin(margin);
        }
        self.position + current.solve()
    }

    // CSS 2.2 §9.5.2. Use the hypothetical top after adjoining margins.
    // Clearance separates the box from previous margins and the parent's start.
    fn clear_to(&mut self, floor: f32, margin: CollapsedMargin) {
        if self.next_top(margin) < floor {
            self.collapses_with_parent_start = false;
            self.current = CollapsedMargin::default();
            self.current_has_clearance = true;
            self.position = floor - margin.solve();
        }
    }

    fn finish(mut self, children: Vec<Fragment>) -> Flow {
        if self.current_has_clearance {
            self.position += self.current.solve();
            self.current = CollapsedMargin::default();
        }
        Flow {
            flex_baselines: [None; 2],
            children,
            content_height: self.position,
            margins: CollapsedBlockMargins {
                collapsed_through: self.collapses_with_parent_start,
                start: self.start,
                end: self.current,
            },
        }
    }
}

/// A size property's used value: `None` for `auto`, or a percentage of an unknown basis.
pub(crate) fn resolve_size(value: ComputedLengthOrAuto, basis: Option<f32>) -> Option<f32> {
    match value {
        ComputedLengthOrAuto::Auto
        | ComputedLengthOrAuto::Intrinsic(_)
        | ComputedLengthOrAuto::FitContent(_)
        | ComputedLengthOrAuto::Stretch(_) => None,
        ComputedLengthOrAuto::Length(ComputedLength::Px(px)) | ComputedLengthOrAuto::AutoMin(px) => Some(px),
        // Percentages, including those in calc(), require a definite basis.
        ComputedLengthOrAuto::Length(length) => basis.map(|b| length.resolve(Some(b))),
    }
}

/// The content-box flex base size a definite `flex-basis` gives an item with `edge` of padding and
/// border and `margin` around that. `stretch()` is the room for all of it, whatever `box-sizing` says.
/// The size can be negative under `box-sizing: border-box`.
pub(crate) fn resolve_flex_basis(
    value: ComputedLengthOrAuto,
    basis: Option<f32>,
    style: &ComputedValues,
    edge: f32,
    margin: f32,
) -> Option<f32> {
    if let ComputedLengthOrAuto::Stretch(room) = value {
        let room = resolve_size(ComputedLengthOrAuto::Length(room), basis)?;
        return Some((room - edge - margin).max(0.));
    }
    resolve_size(value, basis).map(|size| match style.box_sizing {
        BoxSizing::ContentBox => size,
        BoxSizing::BorderBox => size - edge,
    })
}

pub(crate) fn resolve_max(value: ComputedLengthOrNone, basis: Option<f32>) -> f32 {
    match value {
        ComputedLengthOrNone::None | ComputedLengthOrNone::Intrinsic(_) => f32::INFINITY,
        ComputedLengthOrNone::Length(ComputedLength::Px(px)) => px,
        ComputedLengthOrNone::Length(length) => basis.map_or(f32::INFINITY, |b| length.resolve(Some(b))),
    }
}

/// The content-box size a `width` or `height` value means under `box-sizing`.
pub(crate) fn content_size(value: f32, style: &ComputedValues, padding_border: f32) -> f32 {
    match style.box_sizing {
        BoxSizing::ContentBox => value,
        BoxSizing::BorderBox => (value - padding_border).max(0.0),
    }
}

/// `min` wins over `max` (CSS 2.1 10.4).
fn clamp(value: f32, min: f32, max: f32) -> f32 {
    value.min(max).max(min)
}

pub(crate) fn padding(style: &ComputedValues, cb_width: f32) -> Edges {
    let basis = Some(cb_width);
    Edges {
        top: style.padding_top.resolve(basis).max(0.0),
        right: style.padding_right.resolve(basis).max(0.0),
        bottom: style.padding_bottom.resolve(basis).max(0.0),
        left: style.padding_left.resolve(basis).max(0.0),
    }
}

pub(crate) fn border(style: &ComputedValues) -> Edges {
    Edges {
        top: style.border_top_width,
        right: style.border_right_width,
        bottom: style.border_bottom_width,
        left: style.border_left_width,
    }
}

/// Margins with `auto` as zero (vertical margins, and inline-level boxes' horizontal ones).
pub(crate) fn margins_auto_zero(style: &ComputedValues, cb_width: f32) -> Edges {
    let basis = Some(cb_width);
    Edges {
        top: style.margin_top.resolve(basis).unwrap_or(0.0),
        right: style.margin_right.resolve(basis).unwrap_or(0.0),
        bottom: style.margin_bottom.resolve(basis).unwrap_or(0.0),
        left: style.margin_left.resolve(basis).unwrap_or(0.0),
    }
}

/// The used width and horizontal margins of a block-level box in normal flow (CSS 2.1
/// 10.3.3, applied again for `max-width` and `min-width` by 10.4). `width` is the content
/// width asked for (`None` for `auto`).
fn block_width(
    style: &ComputedValues,
    cb_width: f32,
    available: f32,
    padding_border: f32,
    width: Option<f32>,
    direction: Direction,
) -> (f32, f32, f32) {
    let basis = Some(cb_width);
    // The containing block's direction chooses the edge that gives way,
    // even when the child establishes the opposite inline direction.
    let (start, end) = match direction {
        Direction::Ltr => (style.margin_left, style.margin_right),
        Direction::Rtl => (style.margin_right, style.margin_left),
    };
    let (start, end) = (start.resolve(basis), end.resolve(basis));
    let solve = |width: Option<f32>| -> (f32, f32, f32) {
        match width {
            None => {
                let (a, b) = (start.unwrap_or(0.0), end.unwrap_or(0.0));
                let room = available - a - b - padding_border;
                (room.max(0.0), a, b + room.min(0.0))
            }
            Some(w) => {
                let rest = available - w - padding_border;
                match (start, end) {
                    (None, None) if rest >= 0.0 => (w, rest / 2.0, rest / 2.0),
                    (None, Some(b)) if rest >= b => (w, rest - b, b),
                    // With negative free space, automatic margins first
                    // become zero and the inline-end margin absorbs the rest.
                    (None, _) => (w, 0.0, rest),
                    (Some(a), _) => (w, a, rest - a),
                }
            }
        }
    };
    let min = resolve_size(style.min_width, basis).map_or(0.0, |m| content_size(m, style, padding_border));
    let max = resolve_max(style.max_width, basis);
    let max = if max.is_finite() {
        content_size(max, style, padding_border)
    } else {
        max
    };
    let mut used = solve(width);
    if used.0 > max {
        used = solve(Some(max));
    }
    if used.0 < min {
        used = solve(Some(min));
    }
    match direction {
        Direction::Ltr => used,
        Direction::Rtl => (used.0, used.2, used.1),
    }
}

// CSS Sizing 4: specified ratios relate the dimensions selected by
// box-sizing. Layout otherwise works in content dimensions.
pub(crate) fn ratio_size(style: &ComputedValues, size: f32, from: f32, to: f32, to_width: bool) -> Option<f32> {
    let ratio = style.aspect_ratio?.ratio;
    let size = if style.box_sizing == BoxSizing::BorderBox {
        size + from
    } else {
        size
    };
    let result = if to_width { size * ratio } else { size / ratio };
    Some(content_size(lhtml_css::clamp_length(result), style, to))
}

// Resolve all three properties against the same containing block before
// applying box-sizing. Intrinsic limits still require a content measurement.
fn block_heights(style: &ComputedValues, basis: Option<f32>, vertical: f32) -> (Option<f32>, f32, f32) {
    let to_content = |h| content_size(h, style, vertical);
    (
        resolve_size(style.height, basis).map(to_content),
        resolve_size(style.min_height, basis).map_or(0., to_content),
        to_content(resolve_max(style.max_height, basis)),
    )
}

fn ratio_width(style: &ComputedValues, cb: ContainingBlock, padding: Edges, border: Edges) -> Option<f32> {
    if !(style.width.is_auto() || matches!(style.width, ComputedLengthOrAuto::Intrinsic(_)))
        || style.aspect_ratio.is_none()
    {
        return None;
    }
    let dy = padding.vertical() + border.vertical();
    let dx = padding.horizontal() + border.horizontal();
    let (height, min, max) = block_heights(style, cb.height, dy);
    ratio_size(style, clamp(height?, min, max), dy, dx, true)
}

/// CSS Sizing 4 §4.1: what the minimum height asks of an automatic width through the ratio.
fn transferred_minimum(style: &ComputedValues, height: Option<f32>, padding: Edges, border: Edges) -> Option<f32> {
    if !style.width.is_auto() || style.aspect_ratio.is_none() {
        return None;
    }
    let dy = padding.vertical() + border.vertical();
    let dx = padding.horizontal() + border.horizontal();
    let min = content_size(resolve_size(style.min_height, height)?, style, dy);
    let max = content_size(resolve_max(style.max_width, None), style, dx);
    Some(ratio_size(style, min, dy, dx, true)?.min(max))
}

pub(crate) fn line_limit(style: &ComputedValues) -> Option<i32> {
    use lhtml_css::properties::ClampContinue;
    match style.clamp_continue {
        ClampContinue::Auto => None,
        _ if multicol::is_multicol(style) => None,
        ClampContinue::WebkitLegacy if !style.webkit_box_vertical => None,
        _ => style.max_lines.count,
    }
}

/// The clamp a `line-clamp: auto` container lays out with while it finds its clamp point.
pub(crate) const CLAMP_PROBE: i32 = i32::MAX;

/// `continue: collapse` under `max-lines: auto` (`line-clamp: auto`) clamps at the
/// last line that fits the box's height (css-overflow-4 §4.3).
pub(crate) fn auto_clamp(style: &ComputedValues) -> bool {
    style.clamp_continue == lhtml_css::properties::ClampContinue::Collapse
        && (style.max_lines.auto || style.max_lines.count.is_none())
        && !multicol::is_multicol(style)
}

// A block between the clamp container and a clamp point, in the terms `cut_blocks` uses.
struct ClampFrame {
    top: f32,
    min: f32,
    max: f32,
    fixed: Option<f32>,
    edge: f32,
    margin: f32,
}

// The bottom (with trailing margins) the clamp container's content would reach if
// clamped at a point ending at `bottom` in the innermost frame (mirrors `cut_blocks`).
fn clamped_bottom(frames: &[ClampFrame], mut bottom: f32, mut end: CollapsedMargin) -> f32 {
    for f in frames.iter().rev() {
        let mut next = CollapsedMargin::new(f.margin);
        let height = match f.fixed {
            Some(height) => height,
            None => {
                if f.edge == 0. {
                    if f.min <= 0. || bottom.min(f.max) >= f.min {
                        next.adjoin(end);
                    }
                } else {
                    bottom += end.solve();
                }
                clamp(bottom, f.min, f.max)
            }
        };
        bottom = f.top + height + f.edge;
        end = next;
    }
    bottom + end.solve()
}

/// Whether the box's height does not depend on what is in it.
fn definite_height(style: &ComputedValues, cb_height: Option<f32>) -> bool {
    resolve_size(style.height, cb_height).is_some() || style.aspect_ratio.is_some() || style.contain.size
}

/// Block alignment (including button labels) uses only spare space. Flex and grid perform
/// their own content distribution. A floated button is blockified to flow-root and still
/// centres its label. So does a one-line text field, whatever its display and
/// `align-content` say. A line taller than the field sticks out evenly on both sides, into the
/// padding first: what overflowed at the end alone would be cut off sooner.
pub(crate) fn centre_content(style: &ComputedValues, room: f32, children: &mut [Fragment]) {
    use lhtml_css::properties::Alignment as A;
    if style.writing_mode != WritingMode::HorizontalTb {
        return;
    }
    let dy = if style.text_field {
        room / 2.
    } else if matches!(
        style.display,
        Display::Block | Display::InlineBlock | Display::FlowRoot | Display::ListItem
    ) {
        // CSS Align 3 §5.1.1: distribute the contents of a block as
        // one subject. Its line baselines travel with that subject.
        match style.align_content {
            A::Center | A::SafeCenter => room.max(0.) / 2.,
            A::End | A::SafeEnd | A::FlowEnd | A::FlexEnd | A::SafeFlexEnd => room.max(0.),
            _ => return,
        }
    } else {
        return;
    };
    for child in children {
        match child {
            Fragment::Box(b) if !b.style.position.is_absolute() => b.content.y += dy,
            Fragment::Line(l) => l.rect.y += dy,
            _ => {}
        }
    }
}

/// Whether the box's margins collapse through it.
fn collapsed_through(item: &Fragment) -> bool {
    matches!(item, Fragment::Box(b)
        if b.kind == FragmentKind::Block && b.border_box().height == 0. && !independent(&b.style))
}

/// Where a line or box ends, and the margin after it. The margins of a box they collapse
/// through join the one after what is `before` it (CSS 2.2 §8.3.1).
fn item_end(item: &Fragment, before: f32) -> (f32, CollapsedMargin) {
    match item {
        Fragment::Line(l) => (l.rect.bottom(), CollapsedMargin::default()),
        Fragment::Box(b) => {
            let own = CollapsedMargin::new(b.margin.bottom);
            let border = b.border_box();
            if border.y > before && collapsed_through(item) {
                let mut end = CollapsedMargin::new(border.y - before);
                end.adjoin(own);
                return (before, end);
            }
            (border.bottom(), own)
        }
        Fragment::Text(_) => Default::default(),
    }
}

/// What the first piece of the inline box of `node` holds.
fn inline_piece(items: &mut [Fragment], node: NodeId) -> Option<&mut Vec<Fragment>> {
    items.iter_mut().find_map(|item| match item {
        Fragment::Line(l) => inline_piece(&mut l.children, node),
        Fragment::Box(b) if b.kind == FragmentKind::Inline => {
            let own = b.node == Some(node);
            if !own && b.children.is_empty() {
                return None;
            }
            let inside = Arc::make_mut(&mut b.children);
            if own { Some(inside) } else { inline_piece(inside, node) }
        }
        _ => None,
    })
}

fn in_flow(item: &Fragment) -> bool {
    !matches!(item, Fragment::Box(b) if b.style.float != lhtml_css::properties::Float::None)
}

/// Whether a line is the last thing in flow in `item`.
fn ends_in_line(item: &Fragment) -> bool {
    match item {
        Fragment::Line(_) => true,
        Fragment::Box(b) if !b.contains_floats() => b
            .children
            .iter()
            .rfind(|item| in_flow(item) && !ignored_for_clamp(item))
            .is_some_and(ends_in_line),
        _ => false,
    }
}

/// The points a clamp could stop after (in clamp order: lines, and for `line-clamp: auto`
/// boxes without a point inside too), and the last that is within the bounds.
struct ClampPoints {
    limit: f32,
    max_lines: i32,
    lines: i32,
    total: i32,
    fit: i32,
}

impl ClampPoints {
    fn add(&mut self, frames: &[ClampFrame], (bottom, end): (f32, CollapsedMargin)) {
        self.total += 1;
        if self.lines <= self.max_lines && clamped_bottom(frames, bottom, end) <= self.limit + 0.01 {
            self.fit = self.total;
        }
    }

    fn visit(&mut self, items: &[Fragment], frames: &mut Vec<ClampFrame>, cb_height: Option<f32>) {
        let mut before = 0.;
        for item in items {
            if ignored_for_clamp(item) || !in_flow(item) {
                continue;
            }
            let end = item_end(item, before);
            before = end.0;
            let total = self.total;
            match item {
                Fragment::Line(_) => self.lines += 1,
                Fragment::Box(b)
                    if matches!(b.kind, FragmentKind::Block | FragmentKind::AnonymousBlock)
                        && !independent(&b.style) =>
                {
                    let style = &b.style;
                    let vertical = b.padding.vertical() + b.border.vertical();
                    let definite = definite_height(style, cb_height);
                    frames.push(ClampFrame {
                        top: b.content.y,
                        min: resolve_size(style.min_height, cb_height).map_or(0., |h| content_size(h, style, vertical)),
                        max: content_size(resolve_max(style.max_height, cb_height), style, vertical),
                        fixed: definite.then_some(b.content.height),
                        edge: b.padding.bottom + b.border.bottom,
                        margin: b.margin.bottom,
                    });
                    self.visit(&b.children, frames, definite.then_some(b.content.height));
                    frames.pop();
                }
                _ => {}
            }
            if self.total == total {
                self.add(frames, end);
            }
        }
    }
}

// An inset on each axis makes the discarded static position irrelevant.
fn survives_clamp(style: &ComputedValues, absolute_cb_survives: bool) -> bool {
    (absolute_cb_survives || style.position == lhtml_css::properties::Position::Fixed)
        && (!style.left.is_auto() || !style.right.is_auto())
        && (!style.top.is_auto() || !style.bottom.is_auto())
}

/// A box that is cut off by a clamp still makes one group of its descendants that are not
/// (css-color-4 §3.3): `kept` in an anonymous block that carries the opacity of its `style`.
fn opacity_group(style: &ComputedValues, kept: Vec<Fragment>) -> Fragment {
    let mut group = crate::box_tree::anonymous_style(style);
    group.opacity = style.opacity;
    Fragment::Box(BoxFragment {
        kind: FragmentKind::AnonymousBlock,
        node: None,
        style: Arc::new(group),
        content: Rect::default(),
        padding: Edges::default(),
        border: Edges::default(),
        margin: Edges::default(),
        children: kept.into(),
        image: None,
        scrollable_overflow: None,
        scroll_offset: (0., 0.),
        scroll_origin: (0., 0.),
        border_gap: None,
        flex_baselines: [None; 2],
    })
}

// Empty split-inline tails and collapsible whitespace may produce no line.
// Skip anonymous blocks early only when they have definite in-flow content.
fn has_clamp_content(tree: &BoxTree, id: BoxId) -> bool {
    let b = tree.get(id);
    if b.style.position.is_absolute() {
        return false;
    }
    match &b.kind {
        BoxKind::AnonymousBlock | BoxKind::Inline | BoxKind::InlinePart { .. } => {
            b.children.iter().any(|&child| has_clamp_content(tree, child))
        }
        BoxKind::Text(text) => !text.trim().is_empty(),
        _ => true,
    }
}

fn ignored_for_clamp(item: &Fragment) -> bool {
    match item {
        Fragment::Box(b) => {
            b.style.position.is_absolute()
                || (b.kind == FragmentKind::AnonymousBlock && b.children.iter().all(ignored_for_clamp))
        }
        Fragment::Line(l) => crate::inline::is_placeholder_line(l),
        Fragment::Text(_) => false,
    }
}

// Locate the last visible line before making any cached fragments writable.
// An independent formatting context is atomic for the surrounding clamp.
// With `boxes` (`line-clamp: auto`), a box without a clamp point inside is one itself.
fn clamp_path(items: &[Fragment], remaining: &mut i32, more: bool, path: &mut Vec<usize>, boxes: bool) -> bool {
    let Some(last) = items.iter().rposition(|item| !ignored_for_clamp(item)) else {
        return false;
    };
    for (i, item) in items.iter().enumerate() {
        if ignored_for_clamp(item) {
            continue;
        }
        let follows = more || i < last;
        let before = *remaining;
        match item {
            Fragment::Line(_) => {
                *remaining -= 1;
                if *remaining == 0 {
                    path.push(i);
                    return follows;
                }
            }
            Fragment::Box(b)
                if matches!(b.kind, FragmentKind::Block | FragmentKind::AnonymousBlock)
                    && b.style.float == lhtml_css::properties::Float::None
                    && !independent(&b.style)
                    && clamp_path(&b.children, remaining, follows, path, boxes) =>
            {
                path.push(i);
                return true;
            }
            Fragment::Box(b)
                if boxes && b.style.float == lhtml_css::properties::Float::None && *remaining == before =>
            {
                *remaining -= 1;
                if *remaining == 0 {
                    path.push(i);
                    return follows;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether a box with this style is a `line-clamp` container.
pub(crate) fn clamps(style: &ComputedValues) -> bool {
    line_limit(style).is_some() || auto_clamp(style)
}

pub(crate) fn independent(style: &ComputedValues) -> bool {
    style.is_scroll_container()
        || multicol::is_multicol(style)
        || clamps(style)
        || style.fieldset_layout
        || matches!(
            style.display,
            Display::FlowRoot
                | Display::Table
                | Display::TableCell
                | Display::TableCaption
                | Display::Flex
                | Display::Grid
        )
}

#[derive(Clone, Copy)]
enum HeightBasis {
    Normal,
    Indefinite,
    Stretch(f32),
}

impl Layout<'_> {
    /// The line count a box clamps at: its `max-lines`, or the count chosen for `line-clamp: auto`.
    pub(crate) fn clamp_limit(&self, id: BoxId, style: &ComputedValues) -> Option<i32> {
        self.auto_clamps.get(&id).copied().or_else(|| line_limit(style))
    }

    /// The clamp this block's lines count toward, its own or an ancestor's: the lines
    /// left, the box with the clamp, and whether content follows the block in it.
    pub(crate) fn clamp_for(&self, id: BoxId, style: &ComputedValues) -> Option<(i32, BoxId, bool)> {
        self.clamp_limit(id, style).map(|n| (n, id, false)).or_else(|| {
            self.block_clamp
                .filter(|c| c.target == id)
                .map(|c| (c.remaining, c.owner, c.follows))
        })
    }

    fn ratio_width_with_minimum(
        &mut self,
        id: BoxId,
        style: &ComputedValues,
        cb: ContainingBlock,
        padding: Edges,
        border: Edges,
    ) -> Option<f32> {
        let width = ratio_width(style, cb, padding, border)?;
        let width = if style.min_width.is_auto() && !style.is_scroll_container() {
            width.max(self.intrinsic_widths(id).0)
        } else {
            width
        };
        Some(width)
    }

    // Resolve intrinsic limits before the ordinary width equation so
    // that auto margins and the over-constrained edge use the clamped size.
    fn intrinsic_limits(
        &mut self,
        id: BoxId,
        style: &mut Arc<ComputedValues>,
        room: f32,
        edge: f32,
        basis: Option<f32>,
    ) {
        let table = matches!(style.display, Display::Table | Display::InlineTable);
        if !table
            && !matches!(style.min_width, ComputedLengthOrAuto::Intrinsic(_))
            && !matches!(style.max_width, ComputedLengthOrNone::Intrinsic(_))
        {
            return;
        }
        let (min, max) = self.intrinsic_widths(id);
        let extra = if style.box_sizing == BoxSizing::BorderBox {
            edge
        } else {
            0.
        };
        let length = |kind| {
            ComputedLength::Px(
                extra
                    + match kind {
                        IntrinsicWidth::MinContent => min,
                        IntrinsicWidth::MaxContent => max,
                        IntrinsicWidth::FitContent => clamp(room, min, max),
                    },
            )
        };
        let style = Arc::make_mut(style);
        if let ComputedLengthOrAuto::Intrinsic(k) = style.min_width {
            style.min_width = ComputedLengthOrAuto::Length(length(k));
        }
        if let ComputedLengthOrNone::Intrinsic(k) = style.max_width {
            style.max_width = ComputedLengthOrNone::Length(length(k));
        }
        // Tables cannot shrink below the grid's minimum, even under a
        // definite width or max-width. Keep larger author minima.
        if table
            && let Some(min) = self.table_min_width(id, edge)
            && min + extra > resolve_size(style.min_width, basis).unwrap_or(0.)
        {
            style.min_width = ComputedLengthOrAuto::Length(ComputedLength::Px(min + extra));
        }
    }

    /// Lays out a block-level box in its containing block. The fragment's border box top is
    /// at y = 0 (the caller places it); its x is final.
    pub(crate) fn block_level(
        &mut self,
        id: BoxId,
        cb: ContainingBlock,
        bfc_root: bool,
        available: f32,
        direction: Direction,
    ) -> (BoxFragment, CollapsedBlockMargins) {
        let node = self.tree.get(id).node;
        if let Some(node) = node
            && let Some(mut fragment) = self.reusable.remove(&node)
            && let Some(old) = self.measurements.measured.get(&node)
            && old.cb == cb
            && old.direction == direction
            && old.root == bfc_root
            // A reused subtree owns disjoint nodes. Its node counts still
            // fit, but earlier siblings may have spent its document budget.
            && old.child_fragments <= self.budget.fragments
            && old.glyphs <= self.budget.glyphs
        {
            self.budget.take(old.child_fragments, old.glyphs);
            fragment.content.y = old.y;
            self.measurements.reused += 1;
            return (fragment, old.margins);
        }
        let (fragments, glyphs) = (self.budget.fragments, self.budget.glyphs);
        let (fragment, margins) = self.measure_block(id, cb, bfc_root, available, direction);
        if let Some(node) = node {
            self.measurements.measured.insert(
                node,
                Measurement {
                    cb,
                    direction,
                    root: bfc_root,
                    margins,
                    y: fragment.content.y,
                    child_fragments: fragments - self.budget.fragments,
                    glyphs: glyphs - self.budget.glyphs,
                },
            );
        }
        (fragment, margins)
    }

    fn measure_block(
        &mut self,
        id: BoxId,
        cb: ContainingBlock,
        bfc_root: bool,
        available: f32,
        direction: Direction,
    ) -> (BoxFragment, CollapsedBlockMargins) {
        let b = self.tree.get(id);
        let style = b.style.clone();
        let vertical_grid = vertical::vertical_grid(b);
        if vertical_grid || vertical::flow_box(self.tree, b) && !style.fieldset_layout {
            let mut fragment = if vertical_grid && style.width.is_auto() && style.grid_columns.auto_repeat.is_some() {
                // The box tree retains the normal block stretch for automatic repeats.
                let (padding, border) = self.table_edges(id, cb.width);
                let (width, _, _) = block_width(
                    &style,
                    cb.width,
                    available,
                    padding.horizontal() + border.horizontal(),
                    None,
                    direction,
                );
                self.vertical_box(
                    id,
                    cb,
                    vertical::InlineSize::Item {
                        margin_basis: cb.width,
                        block_basis: Some(cb.width),
                        width: Some(width),
                        height: None,
                    },
                )
            } else {
                self.vertical_box(id, cb, vertical::InlineSize::Shrink(cb.width))
            };
            let (_, left, right) = block_width(
                &style,
                cb.width,
                available,
                fragment.padding.horizontal() + fragment.border.horizontal(),
                Some(fragment.content.width),
                direction,
            );
            if b.node.is_some() {
                fragment.kind = FragmentKind::Block;
            } else {
                fragment.kind = FragmentKind::AnonymousBlock;
            }
            fragment.content.x += left - fragment.margin.left;
            fragment.content.y -= fragment.margin.top;
            fragment.margin.left = left;
            fragment.margin.right = right;
            let margins = CollapsedBlockMargins {
                start: CollapsedMargin::new(fragment.margin.top),
                end: CollapsedMargin::new(fragment.margin.bottom),
                collapsed_through: false,
            };
            return (fragment, margins);
        }
        if style.fieldset_layout && vertical::flow_box(self.tree, b) {
            let mut fragment = self.vertical_box(id, cb, vertical::InlineSize::Shrink(cb.width));
            let width = fragment.border_box().width;
            let rest = available - width - fragment.margin.horizontal();
            if direction == Direction::Rtl {
                fragment.content.x += rest;
                fragment.margin.left += rest;
            } else {
                fragment.margin.right += rest;
            }
            fragment.kind = FragmentKind::Block;
            fragment.content.y -= fragment.margin.top;
            let margins = CollapsedBlockMargins {
                start: CollapsedMargin::new(fragment.margin.top),
                end: CollapsedMargin::new(fragment.margin.bottom),
                collapsed_through: false,
            };
            return (fragment, margins);
        }
        if let BoxKind::Replaced(content) = &b.kind {
            return self.block_level_replaced(id, &style, content, cb, available, direction);
        }
        let (padding, border) = self.table_edges(id, cb.width);
        let horizontal = padding.horizontal() + border.horizontal();
        let mut style = style;
        let room = available - horizontal - margins_auto_zero(&style, cb.width).horizontal();
        self.intrinsic_limits(id, &mut style, room, horizontal, Some(cb.width));
        let specified = self
            .table_width(id, resolve_size(style.width, Some(cb.width)))
            .map(|w| content_size(w, &style, horizontal))
            .or_else(|| self.ratio_width_with_minimum(id, &style, cb, padding, border))
            .or_else(|| {
                // Shared intrinsic width for floats (§10.3.5) and the outer
                // auto table wrapper (§17.5.2.2).
                (style.display == Display::Table
                    || style.text_control_width.is_some()
                    || matches!(
                        style.width,
                        ComputedLengthOrAuto::Intrinsic(_) | ComputedLengthOrAuto::FitContent(_)
                    ))
                .then(|| {
                    let margin = margins_auto_zero(&style, cb.width);
                    let (height, min, max) = block_heights(&style, cb.height, padding.vertical() + border.vertical());
                    self.with_intrinsic_height(id, height.map(|h| clamp(h, min, max)), |layout| {
                        layout.preferred_width(id, cb.width, room, margin.horizontal() + horizontal)
                    })
                })
            });
        let (width, margin_left, margin_right) =
            block_width(&style, cb.width, available, horizontal, specified, direction);
        let margin_top = style.margin_top.resolve(Some(cb.width)).unwrap_or(0.0);
        let margin_bottom = style.margin_bottom.resolve(Some(cb.width)).unwrap_or(0.0);
        // flow-root, and the containers with a layout of their own, start a new
        // block formatting context
        let legend = self.rendered_legend(id, width, border.top, style.direction);
        let establishes_bfc = bfc_root || independent(&style) || legend.is_some();
        let (content_height, children, mut margins, flex_baselines) = self.block_container(
            id,
            &mut style,
            width,
            cb.height,
            padding,
            border,
            margin_top,
            margin_bottom,
            establishes_bfc,
            HeightBasis::Normal,
        );
        let mut fragment = BoxFragment {
            kind: if b.node.is_none() {
                FragmentKind::AnonymousBlock
            } else {
                FragmentKind::Block
            },
            node: b.node,
            style,
            content: Rect::new(
                margin_left + border.left + padding.left,
                border.top + padding.top,
                width,
                content_height,
            ),
            padding,
            border,
            margin: Edges {
                top: margin_top,
                right: margin_right,
                bottom: margin_bottom,
                left: margin_left,
            },
            children: children.into(),
            image: None,
            scrollable_overflow: None,
            scroll_offset: (0., 0.),
            scroll_origin: (0., 0.),
            border_gap: None,
            flex_baselines,
        };
        if let Some(legend) = legend {
            legend.place(&mut fragment);
            margins.collapsed_through = false;
        }
        wrap_fieldset_content(&mut fragment);
        (fragment, margins)
    }

    /// HTML §15.3.13: lays out a fieldset's rendered legend in its content box's width,
    /// shrunk to fit (the box tree made its auto width `fit-content`), its inline
    /// position from its margins like any block's, and places it in the block-start
    /// border: its border box centred over that border, or the border centred on it when
    /// the legend is the taller.
    pub(crate) fn rendered_legend(
        &mut self,
        id: BoxId,
        width: f32,
        border: f32,
        direction: Direction,
    ) -> Option<RenderedLegend> {
        let &legend = self.tree.legends.get(&id)?;
        let cb = ContainingBlock { width, height: None };
        let (fragment, _) = self.block_level(legend, cb, true, width, direction);
        let height = fragment.border_box().height;
        let margin_height = height + fragment.margin.vertical();
        let space = border.max(margin_height);
        // Center whichever border box fits inside the space reserved by the
        // border and margins. Keep the full border within that reserved space.
        let centered_top = (border - height) / 2. - fragment.margin.top;
        let top = fragment.margin.top + centered_top.clamp(0., (border - margin_height).max(0.));
        let offset = (top + (height - border) / 2.).clamp(0., space - border);
        Some(RenderedLegend {
            fragment,
            top,
            offset,
            space,
        })
    }

    fn intrinsic_block_height(&mut self, id: BoxId, width: f32) -> Option<f32> {
        let key = HeightKey::Contents(id, width.to_bits());
        if let Some(&h) = self.content_heights.get(&key) {
            return Some(h);
        }
        if !self.budget.take(1, 0) {
            return None;
        }
        let cb = ContainingBlock { width, height: None };
        let saved = self.block_clamp.take();
        let h = self.independent_contents(id, cb).1;
        self.block_clamp = saved;
        self.content_heights.insert(key, h);
        Some(h)
    }

    /// A block container's height and contents, and its margins after collapsing (CSS 2.1
    /// 8.3.1 and 10.6.3).
    #[allow(clippy::too_many_arguments)]
    fn block_container(
        &mut self,
        id: BoxId,
        style: &mut Arc<ComputedValues>,
        width: f32,
        cb_height: Option<f32>,
        padding: Edges,
        border: Edges,
        margin_top: f32,
        margin_bottom: f32,
        establishes_bfc: bool,
        basis: HeightBasis,
    ) -> (f32, Vec<Fragment>, CollapsedBlockMargins, [Option<f32>; 2]) {
        let vertical = padding.vertical() + border.vertical();
        let (specified, mut min_height, mut max_height) = block_heights(style, cb_height, vertical);
        let height = specified.or_else(|| {
            ratio_size(
                style,
                width,
                padding.horizontal() + border.horizontal(),
                vertical,
                false,
            )
        });
        let flex = uses_flex_layout(style);
        let ratio_minimum = specified.is_none()
            && height.is_some()
            && style.min_height.is_auto()
            && !style.is_scroll_container()
            && !matches!(style.display, Display::Table | Display::InlineTable);
        if (matches!(style.min_height, ComputedLengthOrAuto::Intrinsic(_))
            || matches!(style.max_height, ComputedLengthOrNone::Intrinsic(_)))
            && let Some(natural) = self.intrinsic_block_height(id, width)
        {
            if matches!(style.max_height, ComputedLengthOrNone::Intrinsic(_)) {
                max_height = natural;
            }
            if matches!(style.min_height, ComputedLengthOrAuto::Intrinsic(_)) {
                min_height = natural;
            }
        }
        if let Some((used, children)) =
            self.table_contents(id, (padding, border), width, height, min_height, max_height)
        {
            clear_table_wrapper_overflow(style);
            let margins = CollapsedBlockMargins {
                start: CollapsedMargin::new(margin_top),
                end: CollapsedMargin::new(margin_bottom),
                collapsed_through: false,
            };
            return (used, children, margins, [None; 2]);
        }
        let start_collapses = !establishes_bfc && padding.top == 0.0 && border.top == 0.0;
        // Descendant percentages retain the ratio basis even if the automatic
        // minimum grows the box (percentage-resolution-004).
        let contained_height = style.contain.size.then(|| {
            style
                .contain_intrinsic_height
                .unwrap_or_else(|| grid::empty_grid_extent(self.tree.get(id), true))
        });
        let mut children_cb = ContainingBlock {
            width,
            height: height.or(contained_height).map(|h| clamp(h, min_height, max_height)),
        };
        // CSS 2.2 §9.2.1.1. An anonymous wrapper sizes to its lines but
        // is skipped when finding the containing block for percentages.
        if matches!(self.tree.get(id).kind, BoxKind::AnonymousBlock) {
            children_cb.height = cb_height;
        }
        // The single-line stretch size is definite for percentages, but
        // the item still contributes its natural height to the outer line.
        let stretch = height.is_none() && matches!(basis, HeightBasis::Stretch(_));
        if let HeightBasis::Stretch(h) = basis
            && height.is_none()
        {
            children_cb.height = Some(clamp(h, min_height, max_height));
        }
        let (flow, float_bottom) = if flex {
            let flow = self.flex(
                self.tree.get(id),
                children_cb,
                min_height,
                max_height,
                ratio_minimum,
                stretch,
            );
            if ratio_minimum {
                min_height = flow.content_height;
            }
            (flow, 0.)
        } else {
            // Flexbox 9.8: an indefinite basis can leave percentages auto
            // even though the used height is needed for flex alignment.
            if matches!(basis, HeightBasis::Indefinite) {
                children_cb.height = None;
            }
            let flow_once = |layout: &mut Self| {
                let layout_contents =
                    |layout: &mut Self| layout.flow_in_context(id, children_cb, establishes_bfc, start_collapses);
                if grid::lane_tolerance_uses_containing_height(style) && children_cb.height.is_none() {
                    layout.with_intrinsic_height(id, cb_height, layout_contents)
                } else {
                    layout_contents(layout)
                }
            };
            let (flow, bottom) = if auto_clamp(style) && style.writing_mode == WritingMode::HorizontalTb {
                self.auto_clamped(
                    id,
                    clamp(height.unwrap_or(f32::INFINITY), min_height, max_height),
                    flow_once,
                    |(flow, _), points| points.visit(&flow.children, &mut Vec::new(), children_cb.height),
                )
            } else {
                flow_once(self)
            };
            if ratio_minimum {
                // CSS Sizing 4 §5.2 and CSS 2.2 §10.6.3. Count complete
                // lines and only the end margin that stays inside the box.
                let end = if start_collapses && flow.margins.collapsed_through {
                    0.
                } else {
                    flow.margins.end.solve()
                };
                min_height = (flow.content_height + end).max(bottom).min(max_height);
            }
            (flow, bottom)
        };
        let mut margins = CollapsedBlockMargins {
            collapsed_through: false,
            start: CollapsedMargin::new(margin_top),
            end: CollapsedMargin::new(margin_bottom),
        };
        let mut content_height = flow.content_height;
        let mut flow_end = flow.margins.end;
        if start_collapses {
            margins.start.adjoin(flow.margins.start);
            if flow.margins.collapsed_through {
                margins.start.adjoin(flow_end);
                flow_end = CollapsedMargin::default();
            }
        }
        // CSS 2.2 §§8.3.1 and 10.7. Determine the tentative auto height
        // without an adjoining child margin. A binding minimum separates
        // the edges, but that margin cannot then enlarge the minimum.
        let adjoining = !establishes_bfc && padding.bottom == 0.0 && border.bottom == 0.0 && height.is_none();
        if adjoining {
            // Intrinsic height keywords are content-dependent, but unlike
            // auto, a binding maximum separates their last child's margin.
            let capped = matches!(style.height, ComputedLengthOrAuto::Intrinsic(_)) && content_height > max_height;
            if !capped && (min_height <= 0. || content_height.min(max_height) >= min_height) {
                margins.end.adjoin(flow_end);
            }
        } else {
            content_height += flow_end.solve();
        }
        let natural = contained_height.unwrap_or_else(|| content_height.max(float_bottom));
        let used_height = clamp(height.unwrap_or(natural), min_height, max_height);
        margins.collapsed_through = !establishes_bfc
            && flow.margins.collapsed_through
            && vertical == 0.0
            // A cap of zero cannot turn a positive computed height
            // into an adjoining pair of margins (§8.3.1).
            && height.is_none_or(|h| h == 0.)
            && used_height == 0.0
            && min_height <= 0.0;
        let mut children = flow.children;
        let spare = used_height - content_height.max(float_bottom);
        if style.writing_mode != WritingMode::HorizontalTb
            && vertical::GridAxes(style.writing_mode).direction(style.direction) == Direction::Rtl
            && vertical::horizontal_control_contents(self.tree, self.tree.get(id))
        {
            // A horizontal widget value still starts at the control's inline-start edge.
            for child in &mut children {
                match child {
                    Fragment::Line(line) => line.rect.y += spare,
                    Fragment::Box(b) if !b.style.position.is_absolute() => b.content.y += spare,
                    _ => {}
                }
            }
        } else {
            centre_content(style, spare, &mut children);
        }
        (used_height, children, margins, flow.flex_baselines)
    }

    /// css-overflow-4 §5.3: a `line-clamp: auto` container ends at the last clamp point within
    /// `limit`, the most its block size can be. `lay` lays out its contents and `points` finds
    /// their clamp points.
    fn auto_clamped<T>(
        &mut self,
        id: BoxId,
        limit: f32,
        mut lay: impl FnMut(&mut Self) -> T,
        points: impl Fn(&T, &mut ClampPoints),
    ) -> T {
        let max_lines = self.tree.get(id).style.max_lines.count.unwrap_or(i32::MAX);
        // A first layout with a clamp past every line finds the clamp
        // point; balanced lines wait for it.
        let deferred = std::mem::take(&mut self.balance_deferred);
        self.auto_clamps.insert(id, CLAMP_PROBE);
        let mut laid = lay(self);
        let mut kept = i32::MAX;
        for _ in 0..3 {
            let mut found = ClampPoints {
                limit,
                max_lines,
                lines: 0,
                total: 0,
                fit: 0,
            };
            points(&laid, &mut found);
            let balance = std::mem::take(&mut self.balance_deferred);
            if !(found.fit < found.total || balance) || found.fit >= kept {
                break;
            }
            kept = found.fit;
            self.auto_clamps.insert(id, kept);
            laid = lay(self);
        }
        self.auto_clamps.remove(&id);
        self.balance_deferred = deferred;
        laid
    }

    /// CSS 2.2 §10.6.7. Only a BFC root encloses the floats in its
    /// context, including floats inside ordinary block descendants.
    fn flow_in_context(&mut self, id: BoxId, cb: ContainingBlock, independent: bool, collapse: bool) -> (Flow, f32) {
        let spanning = self.spanning;
        if independent || columns::holds_spanners(&self.tree.get(id).style) {
            self.spanning = None;
        }
        if !independent {
            let flow = self.contents(id, cb, collapse);
            self.spanning = spanning;
            return (flow, 0.);
        }
        let outer = std::mem::take(&mut self.floats);
        let flow = self.contents(id, cb, false);
        self.spanning = spanning;
        // A clamp isolates its floats but they do not extend its auto
        // height, even when all the lines fit. A multicol's floats went to its
        // columns, whose height already holds them.
        let bottom = if self.clamp_limit(id, &self.tree.get(id).style).is_some()
            || multicol::has_horizontal_columns(&self.tree.get(id).style)
        {
            0.
        } else {
            self.floats.clear(Clear::Both).max(0.)
        };
        self.floats = outer;
        (flow, bottom)
    }

    /// Lays out a block container's children: block-level boxes one under another, or its
    /// inline content in lines.
    fn contents(&mut self, id: BoxId, cb: ContainingBlock, start_collapses: bool) -> Flow {
        if multicol::has_horizontal_columns(&self.tree.get(id).style) {
            return self.multicol(id, cb);
        }
        self.single_column(id, cb, start_collapses)
    }

    /// Treat the first formatted line as an inline around the baseline-aligned
    /// content. Only after wrapping do we know which fragments belong to it.
    /// Aligned with the line box it has been placed with the line's other subtrees.
    fn align_first_line(
        &mut self,
        block: &Arc<ComputedValues>,
        first: &Arc<ComputedValues>,
        lines: &mut [crate::fragment::LineFragment],
    ) {
        use lhtml_css::properties::VerticalAlign::{Bottom, Length, Top};
        let Length(length) = first.vertical_align else {
            return;
        };
        let Some(index) = lines.iter().position(|l| !crate::inline::is_placeholder_line(l)) else {
            return;
        };
        let line = &mut lines[index];
        let (above, below) = self.line_parts(block);
        // Top and bottom descendants have independent alignment groups. The
        // pseudo's own background, like the text, follows its baseline.
        let anchor = |child: &Fragment| {
            let style = match child {
                Fragment::Box(b) => &b.style,
                Fragment::Text(t) => &t.style,
                Fragment::Line(_) => return None,
            };
            if Arc::ptr_eq(style, first) || !style.display.is_inline_level() {
                return None;
            }
            match style.vertical_align {
                a @ (Top | Bottom) => Some(a),
                _ => None,
            }
        };
        let mut bottom = line.baseline + below;
        for child in &line.children {
            if anchor(child).is_some() {
                continue;
            }
            bottom = bottom.max(match child {
                Fragment::Text(t) => t.baseline + self.line_parts(&t.style).1,
                Fragment::Box(b) if b.kind == FragmentKind::Inline => {
                    b.content.y + self.font_info(&b.style).ascent + self.line_parts(&b.style).1
                }
                Fragment::Box(b) => b.margin_box().bottom(),
                Fragment::Line(_) => continue,
            });
        }
        let (a, b) = self.line_parts(first);
        let raise = length.resolve(Some(a + b));
        let baseline = above.max(line.baseline + raise);
        let dy = baseline - line.baseline - raise;
        line.baseline = baseline;
        let growth = (bottom + dy).max(line.baseline + below).max(line.rect.height) - line.rect.height;
        line.rect.height += growth;
        for child in &mut line.children {
            let shift = match anchor(child) {
                Some(Top) => 0.,
                Some(Bottom) => growth,
                _ => dy,
            };
            match child {
                Fragment::Text(t) => {
                    t.baseline += shift;
                    t.rect.y += shift;
                }
                Fragment::Box(b) => b.content.y += shift,
                Fragment::Line(_) => {}
            }
        }
        for next in &mut lines[index + 1..] {
            next.rect.y += growth;
        }
    }

    /// [`Layout::contents`] in one column.
    fn single_column(&mut self, id: BoxId, cb: ContainingBlock, start_collapses: bool) -> Flow {
        let (first_local_float, parent_margin) = self.floats.adjoining.unwrap_or((self.floats.len(), 0.));
        let mut placement = Placement {
            collapses_with_parent_start: start_collapses,
            start: CollapsedMargin::default(),
            current: CollapsedMargin::default(),
            current_has_clearance: false,
            first_local_float,
            parent_margin,
            position: 0.0,
        };
        // only this box's own anonymous lines take the host, not anything nested deeper
        let host = self.text_overflow_host.take();
        let tree = self.tree;
        let b = tree.get(id);
        let mut children = Vec::new();
        if uses_flex_layout(&b.style) {
            return self.flex(b, cb, 0., f32::INFINITY, false, false);
        }
        if b.uses_grid_layout() {
            return self.grid(id, b, cb);
        }
        let block_children = b.children.iter().all(|&c| tree.get(c).block_level);
        let limit = self.clamp_limit(id, &b.style);
        let inherited = self.block_clamp.filter(|c| c.target == id);
        let mut clamp = limit
            .map(|remaining| BlockClamp {
                target: id,
                remaining,
                skipped: false,
                boxes: self.auto_clamps.contains_key(&id),
                owner: id,
                follows: false,
            })
            .or(inherited);
        let legend = tree.legends.get(&id).copied();
        if block_children {
            // The last child whose content is in flow, when a clamp counts them.
            let last = clamp.and_then(|_| {
                b.children
                    .iter()
                    .rposition(|&c| !tree.get(c).is_float() && has_clamp_content(tree, c))
            });
            for (index, &child) in b.children.iter().enumerate() {
                if Some(child) == legend {
                    continue;
                }
                let next = tree.get(child);
                if let Some(state) = &mut clamp
                    && state.remaining == 0
                    && !next.style.position.is_absolute()
                    && (state.skipped || has_clamp_content(tree, child))
                    // A clamp after the last box in flow is after its parent: the floats
                    // between them are before it.
                    && !(state.boxes
                        && !state.skipped
                        && next.is_float()
                        && last < Some(index)
                        && children
                            .iter()
                            .rfind(|c| in_flow(c) && !ignored_for_clamp(c))
                            .is_some_and(|c| !ends_in_line(c)))
                {
                    state.skipped = true;
                    if !tree.has_positioned_boxes() {
                        break;
                    }
                    self.positioned_in_skipped_block(child, &mut children);
                    continue;
                }
                // A placeholder is replaced in place by the positioning pass.
                if !self.budget.take(1, 0) {
                    break;
                }
                if tree.get(child).style.position.is_absolute() {
                    // An absolutely positioned flex child has its own static
                    // position, independent of preceding items.
                    let y = if matches!(b.style.display, Display::Flex | Display::InlineFlex) {
                        0.
                    } else {
                        placement.position + placement.current.solve()
                    };
                    // An otherwise empty list item still establishes its first
                    // line for the marker, including baseline and float avoidance.
                    if b.style.display == Display::ListItem
                        && tree.get(child).is_outside_marker()
                        && b.children.len() == 1
                    {
                        if !self.budget.take(1, 0) {
                            break;
                        }
                        let (above, below) = self.line_parts(&b.style);
                        let height = above + below;
                        let (x, y, width) = self.floats.band(y, height, cb.width, 0.);
                        placement.collapses_with_parent_start = false;
                        placement.position = y + height;
                        children.push(Fragment::Line(crate::LineFragment {
                            rect: Rect::new(x, y, width, height),
                            baseline: above,
                            forced_break: false,
                            cleared: 0.,
                            children: vec![Fragment::Box(self.placeholder(child, 0., 0.))],
                            direction: b.style.direction,
                        }));
                    } else {
                        children.push(Fragment::Box(self.placeholder(child, 0., y)));
                    }
                    continue;
                }
                if tree.get(child).is_float() {
                    // Like an inline-block, a float has auto margins of zero,
                    // shrink-to-fit width and an independent formatting context.
                    let mut fragment = self.atomic(child, cb);
                    if fragment.kind == FragmentKind::InlineBlock {
                        fragment.kind = FragmentKind::Block;
                    }
                    self.floats.place(
                        &mut fragment,
                        cb.width,
                        placement.next_top(CollapsedMargin::default()),
                        &mut children,
                    );
                    children.push(Fragment::Box(fragment));
                    continue;
                }
                let saved = self.block_clamp.take();
                if let Some(state) = clamp
                    && state.remaining > 0
                    && matches!(next.kind, BoxKind::Block | BoxKind::AnonymousBlock)
                    && !independent(&next.style)
                {
                    self.block_clamp = Some(BlockClamp {
                        target: child,
                        follows: state.follows || last > Some(index),
                        ..state
                    });
                }
                // an anonymous child's lines follow this container (or this one's host)
                if tree.get(child).node.is_none() {
                    self.text_overflow_host = if b.node.is_none() { host } else { Some(id) };
                }
                let spanning = self
                    .spanning
                    .filter(|_| next.style.column_span == lhtml_css::properties::ColumnSpan::All);
                let fragment = if let Some(cb) = spanning {
                    let floats = std::mem::take(&mut self.floats);
                    let (mut fragment, margins) = self.block_level(child, cb, true, cb.width, b.style.direction);
                    self.floats = floats;
                    // The columns before it hold their floats, so it stands below them.
                    let floor = self.floats.clear(Clear::Both);
                    if floor.is_finite() {
                        placement.clear_to(floor, margins.start);
                    }
                    placement.place_block(&mut fragment, margins);
                    fragment
                } else if self.floating {
                    self.flow_child(child, cb, &mut placement, b.style.direction)
                } else {
                    let (mut fragment, margins) = self.block_level(child, cb, false, cb.width, b.style.direction);
                    placement.place_block(&mut fragment, margins);
                    fragment
                };
                self.text_overflow_host = None;
                let nested = std::mem::replace(&mut self.block_clamp, saved);
                children.push(Fragment::Box(fragment));
                if let Some(state) = &mut clamp
                    && state.remaining > 0
                {
                    if let Some(child) = nested.filter(|c| c.remaining < state.remaining) {
                        state.remaining = child.remaining;
                        state.skipped |= child.skipped;
                    } else {
                        // Inline, cached and separately clamped children supply
                        // their line count through their finished fragments.
                        clamp_path(
                            &children[children.len() - 1..],
                            &mut state.remaining,
                            false,
                            &mut Vec::new(),
                            state.boxes,
                        );
                    }
                }
            }
        } else {
            if let Some(&cap) = tree.drop_caps.get(&id) {
                if !self.budget.take(1, 0) {
                    self.budget.drop_cap_truncated = true;
                    return placement.finish(children);
                }
                let earlier = std::mem::take(&mut self.budget.truncated);
                let mut fragment = self.atomic(cap, cb);
                self.budget.drop_cap_truncated |= self.budget.truncated;
                self.budget.truncated |= earlier;
                fragment.kind = FragmentKind::Block;
                self.floats.place(&mut fragment, cb.width, 0., &mut children);
                children.push(Fragment::Box(fragment));
            }
            let mut lines = self.inline_content(id, cb);
            bidi::place_inlines(tree, id, &mut lines, &mut self.budget);
            if let Some(first) = tree.first_lines.get(&id) {
                self.align_first_line(&b.style, first, &mut lines);
            }
            let own = self.tree.get(id);
            let style = match host {
                Some(host) if own.node.is_none() => &self.tree.get(host).style,
                _ => &own.style,
            };
            if let Some(marker) = style.text_overflow.marker()
                && style.overflow_x.clips()
                && style.writing_mode == WritingMode::HorizontalTb
            {
                let marker: Arc<str> = Arc::from(marker);
                let block = style.clone();
                let first_line = self.tree.first_lines.get(&id).cloned();
                self.ellipsize(&mut lines, cb.width, &block, first_line.as_ref(), &marker);
            }
            for item in self.with_line_floats(lines) {
                let Fragment::Line(mut line) = item else {
                    children.push(item);
                    continue;
                };
                // CSS Text §4.1.2: inline layout keeps the source run for a
                // collapsed line-end space. A standalone run (e.g. after an
                // inline-block) must not extend the scrollable area.
                if let Some(Fragment::Text(text)) = line.children.last_mut()
                    && text.text == " "
                    && crate::box_tree::collapses_spaces(text.style.white_space)
                {
                    text.rect.width = 0.;
                }
                if !crate::inline::is_placeholder_line(&line) {
                    placement.collapses_with_parent_start = false;
                    placement.position = line.rect.bottom();
                }
                children.push(Fragment::Line(line));
            }
        }
        let mut flow = placement.finish(children);
        let skipped = clamp.is_some_and(|c| c.skipped);
        if inherited.is_some() {
            self.block_clamp = clamp;
        }
        if block_children && let Some(mut remaining) = limit {
            let mut path = Vec::new();
            if clamp_path(
                &flow.children,
                &mut remaining,
                skipped,
                &mut path,
                self.auto_clamps.contains_key(&id),
            ) {
                (flow.content_height, flow.margins.end) =
                    self.cut_blocks(&mut flow.children, &mut path, cb, &b.style, &b.style);
            }
        }
        if !block_children && tree.has_positioned_boxes() && limit.is_some() && !self.budget.truncated {
            self.keep_positioned_after_clamp(id, &mut flow.children);
        }
        flow
    }

    // Preserve inset descendants without laying out the discarded subtree.
    fn positioned_in_skipped_block(&mut self, id: BoxId, children: &mut Vec<Fragment>) {
        use lhtml_css::properties::Position;
        enum Step {
            Visit(BoxId, bool),
            Leave(BoxId),
        }
        // What is kept so far of each box around the current one that has an opacity.
        let mut groups: Vec<Vec<Fragment>> = Vec::new();
        let mut pending = vec![Step::Visit(id, true)];
        while let Some(step) = pending.pop() {
            let kept = match step {
                Step::Visit(child, absolute) => {
                    let b = self.tree.get(child);
                    if b.style.position.is_absolute() {
                        if !survives_clamp(&b.style, absolute) || !self.budget.take(1, 0) {
                            continue;
                        }
                        Fragment::Box(self.placeholder(child, 0., 0.))
                    } else {
                        if !b.style.is_transformed() {
                            if b.style.opacity < 1. {
                                groups.push(Vec::new());
                                pending.push(Step::Leave(child));
                            }
                            let absolute = absolute && b.style.position == Position::Static;
                            pending.extend(b.children.iter().rev().map(|&c| Step::Visit(c, absolute)));
                        }
                        continue;
                    }
                }
                Step::Leave(id) => {
                    let kept = groups.pop().unwrap_or_default();
                    if kept.is_empty() || !self.budget.take(1, 0) {
                        continue;
                    }
                    opacity_group(&self.tree.get(id).style, kept)
                }
            };
            groups.last_mut().unwrap_or(&mut *children).push(kept);
        }
    }

    // A discarded line can own the placeholder for a box whose
    // containing block survives the clamp. With both axes inset, its layout
    // doesn't depend on the discarded static position.
    fn keep_positioned_after_clamp(&mut self, id: BoxId, children: &mut Vec<Fragment>) {
        use lhtml_css::properties::Position;
        let mut retained = HashSet::new();
        let mut kept_floats = HashSet::new();
        let mut pieces = HashSet::new();
        let mut fragments = vec![children.as_slice()];
        while let Some(items) = fragments.pop() {
            for item in items {
                match item {
                    Fragment::Line(l) => fragments.push(&l.children),
                    Fragment::Box(b) => match b.kind {
                        FragmentKind::Placeholder(child)
                        | FragmentKind::FlexPlaceholder(child, ..)
                        | FragmentKind::GridPlaceholder(child, ..) => {
                            retained.insert(child);
                        }
                        _ => {
                            if b.style.float != lhtml_css::properties::Float::None {
                                kept_floats.extend(b.node);
                            } else if b.kind == FragmentKind::Inline {
                                pieces.extend(b.node);
                            }
                            fragments.push(&b.children);
                        }
                    },
                    Fragment::Text(_) => {}
                }
            }
        }
        let tree = self.tree;
        // The placeholders of what an inline box contains or makes one group with go into its
        // piece while one is kept. Of a box that is gone a positioned one takes with it what it
        // contains, and the opacity of any other still applies.
        #[derive(Clone, Copy)]
        struct Place {
            piece: Option<NodeId>,
            absolute: bool,
        }
        enum Step {
            Visit(BoxId, Place),
            Leave(BoxId, Place),
        }
        let mut groups: Vec<Vec<Fragment>> = Vec::new();
        let mut pending = Vec::new();
        let steps = |parent: BoxId, place: Place, pending: &mut Vec<Step>| {
            let children = &tree.get(parent).children;
            pending.extend(children.iter().rev().map(|&c| Step::Visit(c, place)));
        };
        let place = Place {
            piece: None,
            absolute: true,
        };
        steps(id, place, &mut pending);
        while let Some(step) = pending.pop() {
            let (kept, place) = match step {
                Step::Visit(child, place) => {
                    let b = tree.get(child);
                    let style = &b.style;
                    if b.is_float() {
                        // a float that went with its line leaves what it does not contain
                        if b.node.is_some_and(|node| !kept_floats.contains(&node)) {
                            let mut kept = Vec::new();
                            self.positioned_in_skipped_block(child, &mut kept);
                            let into = groups.last_mut().unwrap_or(&mut *children);
                            into.extend(kept);
                        }
                        continue;
                    }
                    if !style.position.is_absolute() {
                        if !style.is_transformed() && matches!(b.kind, BoxKind::Inline | BoxKind::InlinePart { .. }) {
                            let positioned = style.position != Position::Static;
                            let place = if b.node.is_some_and(|node| pieces.contains(&node)) {
                                Place {
                                    piece: if positioned || style.opacity < 1. {
                                        b.node
                                    } else {
                                        place.piece
                                    },
                                    ..place
                                }
                            } else {
                                if style.opacity < 1. {
                                    groups.push(Vec::new());
                                    pending.push(Step::Leave(child, place));
                                }
                                Place {
                                    absolute: place.absolute && !positioned,
                                    ..place
                                }
                            };
                            steps(child, place, &mut pending);
                        }
                        continue;
                    }
                    if !survives_clamp(style, place.absolute) || retained.contains(&child) || !self.budget.take(1, 0) {
                        continue;
                    }
                    (Fragment::Box(self.placeholder(child, 0., 0.)), place)
                }
                Step::Leave(id, place) => {
                    let kept = groups.pop().unwrap_or_default();
                    if kept.is_empty() || !self.budget.take(1, 0) {
                        continue;
                    }
                    (opacity_group(&tree.get(id).style, kept), place)
                }
            };
            let into = match (groups.last_mut(), place.piece) {
                (Some(group), _) => group,
                (None, Some(node)) => match inline_piece(children, node) {
                    Some(piece) => piece,
                    None => continue,
                },
                (None, None) => &mut *children,
            };
            into.push(kept);
        }
    }

    fn cut_blocks(
        &mut self,
        items: &mut Vec<Fragment>,
        path: &mut Vec<usize>,
        cb: ContainingBlock,
        container: &Arc<ComputedValues>,
        owner: &ComputedValues,
    ) -> (f32, CollapsedMargin) {
        let cut = path.pop().unwrap();
        // Hoist only placeholders whose containing block survives. In particular
        // a discarded relative block traps absolute descendants, but not fixed ones.
        fn collect(item: &Fragment, absolute: bool, kept: &mut Vec<Fragment>) {
            use lhtml_css::properties::Position;
            match item {
                Fragment::Line(line) => {
                    for child in &line.children {
                        collect(child, absolute, kept);
                    }
                }
                Fragment::Box(b) if b.style.position.is_absolute() => {
                    if survives_clamp(&b.style, absolute) {
                        kept.push(item.clone());
                    }
                }
                Fragment::Box(b) if !b.style.is_transformed() => {
                    let mut group = Vec::new();
                    let faded = b.style.opacity < 1.;
                    let into = if faded { &mut group } else { &mut *kept };
                    for child in b.children.iter() {
                        collect(child, absolute && b.style.position == Position::Static, into);
                    }
                    if !group.is_empty() {
                        kept.push(opacity_group(&b.style, group));
                    }
                }
                _ => {}
            }
        }
        let mut kept = Vec::new();
        let before = items[..cut]
            .iter()
            .rfind(|item| in_flow(item) && !ignored_for_clamp(item) && !collapsed_through(item))
            .map_or(0., |item| item_end(item, 0.).0);
        let end = item_end(&items[cut], before);
        let floats = path.is_empty()
            && matches!(items[cut], Fragment::Box(_))
            && items[cut + 1..]
                .iter()
                .all(|item| !in_flow(item) || ignored_for_clamp(item));
        for item in items.drain(cut + 1..) {
            if floats || ignored_for_clamp(&item) {
                kept.push(item);
            } else if self.tree.has_positioned_boxes() {
                collect(&item, true, &mut kept);
            }
        }
        items.extend(kept);
        let result = self.cut_item(items, cut, path, cb, container, owner, end);
        let (kept, after) = items.split_at_mut(cut + 1);
        crate::inline::drop_orphans(
            kept.iter().filter_map(|item| match item {
                Fragment::Line(l) => Some(l),
                _ => None,
            }),
            after.iter_mut().filter_map(|item| match item {
                Fragment::Line(l) => Some(l),
                _ => None,
            }),
        );
        items.retain(|item| !matches!(item, Fragment::Line(l) if l.rect.height == 0. && l.children.is_empty()));
        result
    }

    /// Cuts the last kept item, and gives where it now ends.
    #[allow(clippy::too_many_arguments)]
    fn cut_item(
        &mut self,
        items: &mut [Fragment],
        cut: usize,
        path: &mut Vec<usize>,
        cb: ContainingBlock,
        container: &Arc<ComputedValues>,
        owner: &ComputedValues,
        end: (f32, CollapsedMargin),
    ) -> (f32, CollapsedMargin) {
        match &mut items[cut] {
            Fragment::Line(line) => {
                // The clamp supplies the string, but the line's block supplies
                // the font, color, alignment and inline direction.
                // Untested optimisation: clamp_marker ignores a missing marker, so this only skips a style copy.
                if owner.block_ellipsis.is_some() {
                    let mut style = container.clone();
                    if style.block_ellipsis != owner.block_ellipsis {
                        Arc::make_mut(&mut style).block_ellipsis = owner.block_ellipsis.clone();
                    }
                    self.clamp_marker(line, cb.width, &style, container.direction);
                }
                (line.rect.bottom(), CollapsedMargin::default())
            }
            // A clamp after a box keeps it whole.
            Fragment::Box(_) if path.is_empty() => end,
            Fragment::Box(b) => {
                // This subtree now depends on earlier siblings' line counts.
                if let Some(node) = b.node {
                    self.measurements.measured.remove(&node);
                }
                let mut style = b.style.clone();
                if b.node.is_none() && crate::inline::text_overflow_cuts(container) {
                    // an anonymous block's lines are the container's
                    let style = Arc::make_mut(&mut style);
                    style.text_overflow = container.text_overflow.clone();
                    style.overflow_x = container.overflow_x;
                }
                let style = &style;
                let vertical = b.padding.vertical() + b.border.vertical();
                let definite = definite_height(style, cb.height);
                let child_cb = ContainingBlock {
                    width: b.content.width,
                    height: definite.then_some(b.content.height),
                };
                let (mut height, child_end) =
                    self.cut_blocks(Arc::make_mut(&mut b.children), path, child_cb, style, owner);
                // Rebuild the trailing margin chain using only retained boxes.
                // A bottom border or padding keeps the child's margin inside.
                let mut end = CollapsedMargin::new(b.margin.bottom);
                if !definite {
                    let min =
                        resolve_size(style.min_height, cb.height).map_or(0., |h| content_size(h, style, vertical));
                    let max = content_size(resolve_max(style.max_height, cb.height), style, vertical);
                    if b.padding.bottom == 0. && b.border.bottom == 0. {
                        if min <= 0. || height.min(max) >= min {
                            end.adjoin(child_end);
                        }
                    } else {
                        height += child_end.solve();
                    }
                    b.content.height = clamp(height, min, max);
                }
                (b.border_box().bottom(), end)
            }
            Fragment::Text(_) => unreachable!(),
        }
    }

    fn flow_child(
        &mut self,
        id: BoxId,
        cb: ContainingBlock,
        placement: &mut Placement,
        direction: Direction,
    ) -> BoxFragment {
        let b = self.tree.get(id);
        let s = &b.style;
        let margin = margins_auto_zero(s, cb.width);
        let floor = self.floats.clear(s.clear);
        let local = if placement.collapses_with_parent_start && floor.is_finite() {
            self.floats.clear_from(s.clear, placement.first_local_float)
        } else {
            floor
        };
        let start = CollapsedMargin::new(margin.top);
        let initial_floor = placement.clearance_floor(floor, local, start);
        let top = placement.next_top(start).max(initial_floor);
        let pad = padding(s, cb.width);
        let edge = border(s);
        // A BFC root must not overlap another float's margin box. Preserve
        // definite widths, and fit auto widths in the remaining interval.
        let avoids = independent(s) || matches!(b.kind, BoxKind::Replaced(_));
        if !self.floats.is_empty() && avoids {
            let edges = pad.horizontal() + edge.horizontal();
            let (required, height, definite) = if let BoxKind::Replaced(content) = &b.kind {
                let (width, height) = replaced_size(s, content, cb, pad, edge);
                (width, height, true)
            } else {
                let basis = Some(cb.width);
                let limit = |v| content_size(v, s, edges);
                let width = resolve_size(s.width, basis)
                    .map(limit)
                    .or_else(|| ratio_width(s, cb, pad, edge));
                let min = resolve_size(s.min_width, basis).map_or(0., limit);
                let max = limit(resolve_max(s.max_width, basis));
                let (h, min_h, max_h) = block_heights(s, cb.height, pad.vertical() + edge.vertical());
                let height = clamp(h.unwrap_or(0.), min_h, max_h);
                // A table cannot shrink below its min-content width, so a gap
                // narrower than that moves it down; other blocks fit any gap.
                let table = s.display == Display::Table;
                let auto = || if table { self.intrinsic_widths(id).0 } else { 0. };
                (clamp(width.unwrap_or_else(auto), min, max), height, width.is_some())
            };
            let band = |floats: &crate::float::Floats, height| {
                if definite {
                    floats.fixed_block_band(top, height, cb.width, required + edges, margin, direction)
                } else {
                    floats.band(top, height, cb.width, required + edges + margin.horizontal())
                }
            };
            let mut height = height + pad.vertical() + edge.vertical();
            let (mut dx, mut y, mut available) = band(&self.floats, height);
            // Percentage bases remain the containing block. Only the room
            // for automatic widths and margins changes alongside a float.
            let (mut fragment, mut margins) = self.block_level(id, cb, false, available, direction);
            // Auto height can reach another float below the initial band.
            // Each retry must encounter a new exclusion and consume budget.
            while fragment.border_box().height > height {
                height = fragment.border_box().height;
                let previous = available;
                (dx, y, available) = band(&self.floats, height);
                if available == previous || !self.budget.take(1, 0) {
                    break;
                }
                (fragment, margins) = self.block_level(id, cb, false, available, direction);
            }
            fragment.content.x += dx;
            placement.clear_to(y, margins.start);
            placement.place_block(&mut fragment, margins);
            return fragment;
        }
        let origin = self.floats.origin;
        let index = self.floats.len();
        let x = margin.left + pad.left + edge.left;
        let y = top + pad.top + edge.top;
        self.floats.origin.x += x;
        self.floats.origin.y += y;
        let adjoining = self.floats.adjoining;
        self.floats.adjoining = Some(if placement.collapses_with_parent_start && top == placement.position {
            (placement.first_local_float, placement.parent_margin)
        } else {
            (index, top - placement.position)
        });
        let (mut fragment, margins) = self.block_level(id, cb, false, cb.width, direction);
        self.floats.adjoining = adjoining;
        self.floats.origin = origin;
        // Descendant margins can change the final origin. Carry their
        // floats with them for following siblings in this same context.
        let floor = placement.clearance_floor(floor, local, margins.start);
        placement.clear_to(floor, margins.start);
        placement.place_block(&mut fragment, margins);
        self.floats
            .translate_from(index, fragment.content.x - x, fragment.content.y - y);
        fragment
    }

    /// A block-level replaced element: its used size, centred by `auto` margins.
    fn block_level_replaced(
        &mut self,
        id: BoxId,
        style: &Arc<ComputedValues>,
        content: &ReplacedContent,
        cb: ContainingBlock,
        available: f32,
        direction: Direction,
    ) -> (BoxFragment, CollapsedBlockMargins) {
        let padding = padding(style, cb.width);
        let border = border(style);
        let (width, height) = replaced_size(style, content, cb, padding, border);
        let (_, margin_left, margin_right) = block_width(
            style,
            cb.width,
            available,
            padding.horizontal() + border.horizontal(),
            Some(width),
            direction,
        );
        let margin_top = style.margin_top.resolve(Some(cb.width)).unwrap_or(0.0);
        let margin_bottom = style.margin_bottom.resolve(Some(cb.width)).unwrap_or(0.0);
        let fragment = BoxFragment {
            kind: FragmentKind::Replaced,
            node: self.tree.get(id).node,
            style: style.clone(),
            content: Rect::new(
                margin_left + border.left + padding.left,
                border.top + padding.top,
                width,
                height,
            ),
            padding,
            border,
            margin: Edges {
                top: margin_top,
                right: margin_right,
                bottom: margin_bottom,
                left: margin_left,
            },
            children: Default::default(),
            image: content.image().cloned(),
            scrollable_overflow: None,
            scroll_offset: (0., 0.),
            scroll_origin: (0., 0.),
            border_gap: None,
            flex_baselines: [None; 2],
        };
        let margins = CollapsedBlockMargins {
            collapsed_through: false,
            start: CollapsedMargin::new(margin_top),
            end: CollapsedMargin::new(margin_bottom),
        };
        (fragment, margins)
    }

    /// An atomic inline (`inline-block`, or an inline-level replaced element) laid out on
    /// its own, its margin box's top left at the origin.
    pub(crate) fn atomic(&mut self, id: BoxId, cb: ContainingBlock) -> BoxFragment {
        let vertical_line = std::mem::take(&mut self.vertical_line);
        let physical_cb = if vertical_line {
            ContainingBlock {
                width: cb.height.unwrap_or(0.),
                height: Some(cb.width),
            }
        } else {
            cb
        };
        let mut fragment = if vertical_line && vertical::vertical_grid(self.tree.get(id)) {
            self.sized_atomic_with_margin_basis(id, physical_cb, None, None, HeightBasis::Normal, cb.width)
        } else if vertical::flow_box(self.tree, self.tree.get(id)) {
            self.vertical_box(id, physical_cb, vertical::InlineSize::Shrink(cb.width))
        } else {
            self.sized_atomic_with_margin_basis(id, physical_cb, None, None, HeightBasis::Normal, cb.width)
        };
        self.vertical_line = vertical_line;
        if vertical_line {
            vertical::transpose_box(&mut fragment);
        }
        fragment
    }
    fn sized_atomic(
        &mut self,
        id: BoxId,
        cb: ContainingBlock,
        forced_width: Option<f32>,
        forced_height: Option<f32>,
        basis: HeightBasis,
    ) -> BoxFragment {
        self.sized_atomic_with_margin_basis(id, cb, forced_width, forced_height, basis, cb.width)
    }

    fn sized_atomic_with_margin_basis(
        &mut self,
        id: BoxId,
        cb: ContainingBlock,
        forced_width: Option<f32>,
        forced_height: Option<f32>,
        basis: HeightBasis,
        margin_basis: f32,
    ) -> BoxFragment {
        let b = self.tree.get(id);
        if vertical::sized_in_columns(self.tree, b) {
            return self.vertical_box(
                id,
                cb,
                vertical::InlineSize::Item {
                    margin_basis,
                    block_basis: Some(cb.width),
                    width: forced_width,
                    height: forced_height,
                },
            );
        }
        let mut style = b.style.clone();
        let (padding, border) = self.table_edges(id, margin_basis);
        let margin = margins_auto_zero(&style, margin_basis);
        // The limits of a subgrid's size do not count where its parent's tracks give it.
        let subgridded = self.subgridded_sizes(id);
        if subgridded.0 {
            let s = Arc::make_mut(&mut style);
            s.min_width = ComputedLengthOrAuto::Auto;
            s.max_width = ComputedLengthOrNone::None;
        }
        if subgridded.1 {
            let s = Arc::make_mut(&mut style);
            s.min_height = ComputedLengthOrAuto::Auto;
            s.max_height = ComputedLengthOrNone::None;
        }
        // A flex target has already accounted for intrinsic minimums.
        // A smaller numeric maximum cannot override them on reflow.
        if forced_width.is_some() && matches!(style.min_width, ComputedLengthOrAuto::Intrinsic(_)) {
            Arc::make_mut(&mut style).max_width = ComputedLengthOrNone::None;
        }
        if self.within > 0
            && let Some(node) = b.node
        {
            let stretched = forced_height.is_some() && style.height.is_auto();
            if stretched != self.noted.stretched.contains(&node) {
                let known = Rc::make_mut(&mut self.noted.stretched);
                if stretched {
                    known.insert(node)
                } else {
                    known.remove(&node)
                };
            }
        }
        if let Some(h) = forced_height {
            if matches!(style.min_height, ComputedLengthOrAuto::Intrinsic(_)) {
                Arc::make_mut(&mut style).max_height = ComputedLengthOrNone::None;
            }
            let extra = if style.box_sizing == BoxSizing::BorderBox {
                padding.vertical() + border.vertical()
            } else {
                0.
            };
            Arc::make_mut(&mut style).height = ComputedLengthOrAuto::Length(ComputedLength::Px(h + extra));
        }
        if let BoxKind::Replaced(content) = &b.kind {
            if let Some(w) = forced_width {
                let extra = if style.box_sizing == BoxSizing::BorderBox {
                    padding.horizontal() + border.horizontal()
                } else {
                    0.
                };
                Arc::make_mut(&mut style).width = ComputedLengthOrAuto::Length(ComputedLength::Px(w + extra));
            }
            let (width, height) = replaced_size(&style, content, cb, padding, border);
            return BoxFragment {
                kind: FragmentKind::Replaced,
                node: b.node,
                style: style.clone(),
                content: Rect::new(
                    margin.left + border.left + padding.left,
                    margin.top + border.top + padding.top,
                    width,
                    height,
                ),
                padding,
                border,
                margin,
                children: Default::default(),
                image: content.image().cloned(),
                scrollable_overflow: None,
                scroll_offset: (0., 0.),
                scroll_origin: (0., 0.),
                border_gap: None,
                flex_baselines: [None; 2],
            };
        }
        let horizontal = padding.horizontal() + border.horizontal();
        self.intrinsic_limits(
            id,
            &mut style,
            cb.width - margin.horizontal() - horizontal,
            horizontal,
            Some(cb.width),
        );
        let width = if let Some(w) = forced_width {
            w
        } else if let Some(w) = ratio_width(&style, cb, padding, border) {
            w
        } else {
            match self.table_width(id, resolve_size(style.width, Some(cb.width))) {
                Some(w) => content_size(w, &style, horizontal),
                None => {
                    // CSS 2.1 §10.3.9: shrink to fit using the known height.
                    // A definite preferred height also gives descendants
                    // their percentage basis during this measurement.
                    let height = if grid::lane_repeat_transfers_min_height(&style)
                        || grid::lane_tolerance_uses_containing_height(&style)
                    {
                        cb.height
                    } else {
                        forced_height.or_else(|| {
                            let (height, min, max) =
                                block_heights(&style, cb.height, padding.vertical() + border.vertical());
                            height.map(|height| clamp(height, min, max))
                        })
                    };
                    let outer = margin.horizontal() + horizontal;
                    self.with_intrinsic_height(id, height, |layout| {
                        layout.preferred_width(id, cb.width, cb.width - outer, outer)
                    })
                    .max(transferred_minimum(&style, cb.height, padding, border).unwrap_or_default())
                }
            }
        };
        let min = resolve_size(style.min_width, Some(cb.width)).map_or(0.0, |m| content_size(m, &style, horizontal));
        let max = resolve_max(style.max_width, Some(cb.width));
        let max = if max.is_finite() {
            content_size(max, &style, horizontal)
        } else {
            max
        };
        let width = clamp(width, min, max);
        let legend = self.rendered_legend(id, width, border.top, style.direction);
        let (height, children, _, flex_baselines) = self.block_container(
            id,
            &mut style,
            width,
            cb.height,
            padding,
            border,
            margin.top,
            margin.bottom,
            true,
            basis,
        );
        let mut fragment = BoxFragment {
            kind: FragmentKind::InlineBlock,
            node: b.node,
            style,
            content: Rect::new(
                margin.left + border.left + padding.left,
                margin.top + border.top + padding.top,
                width,
                height,
            ),
            padding,
            border,
            margin,
            children: children.into(),
            image: None,
            scrollable_overflow: None,
            scroll_offset: (0., 0.),
            scroll_origin: (0., 0.),
            border_gap: None,
            flex_baselines,
        };
        if let Some(legend) = legend {
            legend.place(&mut fragment);
        }
        wrap_fieldset_content(&mut fragment);
        fragment
    }

    // Sizing 4 §3.2. fit-content() substitutes its argument for the
    // available margin-box space, even with border-box sizing.
    pub(crate) fn preferred_width(&mut self, id: BoxId, basis: f32, available: f32, outer: f32) -> f32 {
        let room = match self.tree.get(id).style.width {
            ComputedLengthOrAuto::FitContent(limit) => limit.resolve(Some(basis)) - outer,
            _ => available,
        };
        self.shrink_to_fit(id, room)
    }

    /// CSS 2.2 §§10.3.5, 10.3.7 and 10.3.9.
    pub(crate) fn shrink_to_fit(&mut self, id: BoxId, available: f32) -> f32 {
        let (min, max) = self.intrinsic_widths(id);
        match self.tree.get(id).style.width {
            ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::MinContent) => min,
            ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::MaxContent) => max,
            _ => min.max(available.max(0.)).min(max),
        }
    }

    pub(crate) fn independent_contents(&mut self, id: BoxId, cb: ContainingBlock) -> (Vec<Fragment>, f32) {
        let (flow, bottom) = self.flow_in_context(id, cb, true, false);
        (
            flow.children,
            (flow.content_height + flow.margins.end.solve()).max(bottom),
        )
    }

    /// A block container's min-content and max-content widths (its content box's), for
    /// shrink-to-fit.
    pub(crate) fn intrinsic_widths(&mut self, id: BoxId) -> (f32, f32) {
        // A nested flex container can be measured repeatedly while collecting
        // wrapped lines. Its own definite height identifies the whole subtree.
        let height = match self.intrinsic_row_heights.get(&id) {
            Some(None) => return self.measure_intrinsic(id),
            Some(Some(h)) => Some(h.to_bits()),
            None => None,
        };
        let key = (id, height);
        if let Some(&widths) = self.intrinsic.get(&key) {
            return widths;
        }
        let widths = self.measure_intrinsic(id);
        self.intrinsic.insert(key, widths);
        widths
    }
    fn measure_intrinsic(&mut self, id: BoxId) -> (f32, f32) {
        // css-contain-2 §3.1/§3.2: a size-contained box's widths are those of an empty box.
        let b = self.tree.get(id);
        let contain = b.style.contain;
        let columns = vertical::sized_in_columns(self.tree, b);
        if contain.size || contain.inline_size && !columns {
            let width = b
                .style
                .contain_intrinsic_width
                .unwrap_or_else(|| grid::empty_grid_extent(b, columns));
            return (width, width);
        }
        if let Some(width) = b.style.text_control_width {
            return (width, width);
        }
        if columns {
            let height = self.intrinsic_row_heights.get(&id).copied().flatten();
            let fragment = self.vertical_box(
                id,
                ContainingBlock {
                    width: 0.,
                    height: None,
                },
                vertical::InlineSize::Item {
                    margin_basis: 0.,
                    block_basis: None,
                    width: None,
                    height,
                },
            );
            let width = fragment.content.width;
            return (width, width);
        }
        if let Some(widths) = self.table_intrinsic_widths(id) {
            return widths;
        }
        let tree = self.tree;
        let b = tree.get(id);
        if let Some(widths) = self.intrinsic_track_widths(id) {
            return widths;
        }
        let columns = multicol::has_horizontal_columns(&b.style);
        if !b.children.iter().all(|&c| tree.get(c).block_level) {
            let widths = self.inline_intrinsic_widths(id);
            return if columns {
                multicol::intrinsic_widths(&b.style, widths)
            } else {
                widths
            };
        }
        let flex = uses_flex_layout(&b.style);
        if flex
            && b.style.writing_mode != WritingMode::HorizontalTb
            && let Some(line) = self.empty_flex_line(b)
        {
            return (line, line);
        }
        let intrinsic_row = flex && horizontal_main(&b.style);
        let flex_height = flex.then(|| self.intrinsic_flex_height(id)).flatten();
        // With a single implicit row and auto placement each item in
        // column flow contributes a separate column to shrink-to-fit.
        let intrinsic_columns = b.uses_grid_layout()
            && b.style.grid_flow.column
            && !b.style.grid_rows.subgrid
            && b.style.grid_rows.sizes.len() <= 1
            && b.style.grid_columns.sizes.is_empty()
            && b.style.grid_areas.rows == 0
            && b.children.iter().all(|&id| {
                let t = &tree.get(id).style;
                use lhtml_css::properties::GridLine::Auto;
                matches!(
                    (
                        &t.grid_column_start,
                        &t.grid_column_end,
                        &t.grid_row_start,
                        &t.grid_row_end
                    ),
                    (Auto, Auto, Auto, Auto)
                )
            });
        let mut widths = (0.0f32, 0.0f32);
        // A spanner is as wide as all the columns together (css-multicol-1 §6.1).
        let mut spanned = (0.0f32, 0.0f32);
        let mut balanced = (intrinsic_row && flex::balances_unconstrained(&b.style)).then(Vec::new);
        let flex_gap = if intrinsic_row {
            flex::axis_gaps(&b.style, None, None).0
        } else {
            0.
        };
        let mut gutter = 0.;
        let mut floats = 0.;
        for &child in &b.children {
            if tree.get(child).style.position.is_absolute() {
                continue;
            }
            // CSS 2.2 §10.3.5: without soft wraps, the floats before and after a run of inline
            // content stand beside its first and last line.
            let item = tree.get(child);
            if matches!(item.kind, BoxKind::AnonymousBlock)
                && !flex
                && !self.vertical_line
                && item.style.writing_mode == WritingMode::HorizontalTb
                && !item.children.iter().all(|&c| tree.get(c).block_level)
            {
                let (min, max, last) = self.inline_run_widths(child, floats);
                widths = (widths.0.max(min), widths.1.max(max));
                floats = last;
                continue;
            }
            let (min, max) = if flex {
                self.flex_contribution(&b.style, child, flex_height)
            } else if vertical::sized_in_columns(tree, tree.get(child)) {
                let (p, e) = self.table_edges(id, 0.);
                let (height, min, max) = block_heights(&b.style, None, p.vertical() + e.vertical());
                self.item_intrinsic_widths(child, height.map(|h| clamp(h, min, max)), false)
            } else {
                self.outer_intrinsic_widths(child)
            };
            if columns && item.style.column_span == lhtml_css::properties::ColumnSpan::All {
                spanned = (spanned.0.max(min), spanned.1.max(max));
                continue;
            }
            if intrinsic_columns {
                widths.0 += gutter + min;
                widths.1 += gutter + max;
                gutter = b.style.column_gap.resolve(None).unwrap_or_default();
                continue;
            }
            if intrinsic_row {
                // Section 9.9.3. Inflexible items cannot contribute a size on the
                // wrong side of their basis. Apply min/max after this constraint.
                let t = &tree.get(child).style;
                // Section 4.4: a collapsed item takes no main size, and no gap is
                // counted beside it
                if t.visibility == Visibility::Collapse {
                    continue;
                }
                let (p, e) = self.table_edges(child, 0.);
                let edge = p.horizontal() + e.horizontal();
                let outer = edge + margins_auto_zero(t, 0.).horizontal();
                let base = resolve_flex_basis(t.flex_basis, None, t, edge, outer - edge).map(|w| w.max(0.) + outer);
                let lower = resolve_size(t.min_width, None).map_or_else(
                    || {
                        if t.min_width.is_auto() && !t.is_scroll_container() {
                            min
                        } else {
                            outer
                        }
                    },
                    |w| {
                        let floor = content_size(w, t, edge) + outer;
                        if matches!(t.min_width, ComputedLengthOrAuto::AutoMin(_)) && !t.is_scroll_container() {
                            floor.max(min)
                        } else {
                            floor
                        }
                    },
                );
                let upper = content_size(resolve_max(t.max_width, None), t, edge) + outer;
                let contribution = |mut w: f32| {
                    let within = match t.flex_basis {
                        ComputedLengthOrAuto::FitContent(ComputedLength::Px(room)) => Some(clamp(room, min, max)),
                        _ => None,
                    };
                    if let Some(v) = base.or(within) {
                        if t.flex_grow == 0. {
                            w = w.min(v)
                        }
                        if t.flex_shrink == 0. {
                            w = w.max(v)
                        }
                    }
                    clamp(w, lower, upper)
                };
                let (min, max) = (contribution(min), contribution(max));
                widths.0 = if b.style.used_flex_wrap() == lhtml_css::properties::FlexWrap::Nowrap {
                    widths.0 + gutter + min
                } else {
                    widths.0.max(min)
                };
                if let Some(items) = &mut balanced {
                    items.push((t.order, max));
                } else {
                    widths.1 += gutter + max;
                }
                gutter = flex_gap;
                continue;
            }
            if tree.get(child).is_float() {
                if tree.get(child).style.clear != Clear::None {
                    floats = 0.;
                }
                floats += max;
            } else {
                floats = 0.;
            }
            widths = (widths.0.max(min), widths.1.max(max).max(floats));
        }
        if intrinsic_row {
            if let Some(items) = balanced {
                widths.1 = flex::balanced_main_size(&b.style, items, flex_gap);
            }
            widths.1 = widths.1.max(widths.0);
        } else if flex {
            widths = self.wrapped_cross_widths(id, widths);
        } else if columns {
            let (min, max) = multicol::intrinsic_widths(&b.style, widths);
            widths = (min.max(spanned.0), max.max(spanned.1));
        }
        widths
    }

    /// A box's intrinsic widths with its own padding, borders and margins (percentages and
    /// `auto` as zero).
    pub(crate) fn outer_intrinsic_widths(&mut self, id: BoxId) -> (f32, f32) {
        if self.vertical_line {
            return self.vertical_intrinsic_inline(id);
        }
        let b = self.tree.get(id);
        let style = b.style.clone();
        let (padding, border) = self.table_edges(id, 0.);
        let margin = margins_auto_zero(&style, 0.0);
        let horizontal = padding.horizontal() + border.horizontal();
        let outer = horizontal + margin.horizontal();
        if let BoxKind::Replaced(content) = &b.kind {
            let height = self.intrinsic_row_heights.get(&id).copied().flatten();
            return replaced_intrinsic_widths(&style, content, height, padding, border, outer);
        }
        let mut style = style;
        self.intrinsic_limits(id, &mut style, f32::INFINITY, horizontal, None);
        let (min, max) = match self.table_width(id, resolve_size(style.width, None)) {
            Some(w) => {
                let w = content_size(w, &style, horizontal);
                (w, w)
            }
            None => {
                let (min, max) = self.intrinsic_widths(id);
                let height = self.intrinsic_row_heights.get(&id).copied().flatten();
                let ratio = ratio_width(&style, ContainingBlock { width: 0., height }, padding, border);
                if let Some(width) = ratio {
                    let width = if style.min_width.is_auto() && !style.is_scroll_container() {
                        width.max(min)
                    } else {
                        width
                    };
                    (width, width)
                } else {
                    match style.width {
                        ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::MinContent) => (min, min),
                        ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::MaxContent) => (max, max),
                        ComputedLengthOrAuto::FitContent(ComputedLength::Px(room)) => {
                            let fit = clamp(room - outer, min, max);
                            (fit, fit)
                        }
                        _ => {
                            let least = transferred_minimum(&style, None, padding, border).unwrap_or_default();
                            (min.max(least), max.max(least))
                        }
                    }
                }
            }
        };
        // An intrinsic contribution includes definite child constraints.
        // Percentages still have no basis during this pass.
        let lower = resolve_size(style.min_width, None).map_or(0., |w| content_size(w, &style, horizontal));
        let upper = content_size(resolve_max(style.max_width, None), &style, horizontal);
        (clamp(min, lower, upper) + outer, clamp(max, lower, upper) + outer)
    }
}

/// Keep the fieldset's padding and border geometry for decoration, and give its
/// anonymous content box its own padding edge and painting order.
pub(crate) fn wrap_fieldset_content(fieldset: &mut BoxFragment) {
    use lhtml_css::properties::{Overflow, Position};

    let style = &fieldset.style;
    let has_legend = fieldset.border_gap.is_some();
    let scrollport = style.overflow_not_visible();
    if !style.fieldset_layout || !(has_legend || scrollport) {
        return;
    }
    let mut port = crate::box_tree::anonymous_style(style);
    port.display = match style.display {
        Display::Flex | Display::InlineFlex => Display::Flex,
        Display::Grid | Display::InlineGrid => Display::Grid,
        _ => Display::Block,
    };
    port.flex_direction = style.flex_direction;
    port.flex_wrap = style.used_flex_wrap();
    port.align_content = style.align_content;
    port.justify_content = style.justify_content;
    port.border_top_left_radius = style.border_top_left_radius;
    port.border_top_right_radius = style.border_top_right_radius;
    port.border_bottom_right_radius = style.border_bottom_right_radius;
    port.border_bottom_left_radius = style.border_bottom_left_radius;
    port.overflow_x = style.overflow_x;
    port.overflow_y = style.overflow_y;
    port.overflow_clip_margin = style.overflow_clip_margin;
    port.overscroll_behavior_x = style.overscroll_behavior_x;
    port.overscroll_behavior_y = style.overscroll_behavior_y;
    if scrollport {
        // The port must own the containing block's clip and scroll frame.
        if !style.filter.is_empty() || fieldset.is_transform_root() {
            port.will_change.transform = true;
        } else if style.position != Position::Static || style.contain.any {
            port.position = Position::Relative;
        }
    }

    let style = Arc::make_mut(&mut fieldset.style);
    style.overflow_x = Overflow::Visible;
    style.overflow_y = Overflow::Visible;
    let children = Arc::make_mut(&mut fieldset.children);
    let contents = children.split_off(usize::from(has_legend));
    children.push(Fragment::Box(BoxFragment {
        // Paint the unclipped contents together after legend floats, in the
        // in-flow atomic-box phase. Positioned descendants still paint later.
        kind: if scrollport {
            FragmentKind::AnonymousBlock
        } else {
            FragmentKind::InlineBlock
        },
        // Scrolling this anonymous box updates the fieldset element's offset.
        node: fieldset.node.filter(|_| scrollport),
        style: Arc::new(port),
        content: Rect::new(0., 0., fieldset.content.width, fieldset.content.height.max(0.)),
        padding: fieldset.padding,
        border: Edges::default(),
        margin: Edges::default(),
        children: contents.into(),
        image: None,
        scrollable_overflow: None,
        scroll_offset: (0., 0.),
        scroll_origin: (0., 0.),
        border_gap: None,
        flex_baselines: [None; 2],
    }));
}

/// A fieldset's rendered legend after layout (HTML §15.3.13), its block positions from
/// the fieldset's border box top.
pub(crate) struct RenderedLegend {
    fragment: BoxFragment,
    /// The legend's border box top.
    top: f32,
    /// Where the drawn block-start border starts.
    offset: f32,
    /// The fieldset's padding box top: the border, or the legend's margin box if lower.
    space: f32,
}

impl RenderedLegend {
    /// Moves a fieldset's content below its legend and makes the legend its first child.
    /// A fixed height is the height from the drawn border's top, so what the legend
    /// takes below the border comes out of the content box, which may overflow.
    pub(crate) fn place(self, fieldset: &mut BoxFragment) {
        let border = fieldset.border.top;
        let mut legend = self.fragment;
        legend.content.y += self.top - self.space - fieldset.padding.top;
        // the legend's inline extent across both it and the drawn border
        let hole = legend.border_box();
        let (top, bottom) = (
            self.top.min(self.offset),
            (self.top + hole.height).max(self.offset + border),
        );
        let hole = Rect::new(
            hole.x + fieldset.border.left + fieldset.padding.left,
            top,
            hole.width,
            bottom - top,
        );
        fieldset.content.y += self.space - border;
        fieldset.border.top = self.space;
        if !fieldset.style.height.is_auto() {
            // A zero-height box has no content extent below the reserved
            // legend space. The legend can extend outside its border box.
            let offset = if fieldset.content.height > 0. { self.offset } else { 0. };
            let below = self.space - offset - border;
            fieldset.content.height = (fieldset.content.height - below).max(0.) - below;
        }
        Arc::make_mut(&mut fieldset.children).insert(0, Fragment::Box(legend));
        fieldset.border_gap = Some(Box::new(crate::BorderGap {
            offset: self.offset,
            width: border,
            hole,
        }));
    }
}

/// A replaced element's used content size (CSS 2.2 §§10.3.2, 10.4 and 10.6.2).
pub(crate) fn replaced_size(
    style: &ComputedValues,
    content: &ReplacedContent,
    cb: ContainingBlock,
    padding: Edges,
    border: Edges,
) -> (f32, f32) {
    replaced_dimensions(style, content, Some(cb.width), cb.height, padding, border)
}

fn natural_ratio(image: &ImageInfo) -> Option<f32> {
    if let Some(svg) = image.svg {
        svg.ratio
    } else {
        (image.width > 0. && image.height > 0.).then_some(image.width / image.height)
    }
}

/// The view box of an image or a canvas; it has an area whenever there is one.
fn view_box(content: &ReplacedContent, style: &ComputedValues) -> Option<(f32, f32, f32, f32)> {
    match content {
        ReplacedContent::Canvas { width, height } => style.object_view_box.resolve((*width, *height)),
        _ => crate::fragment::object_view_box(content.image()?, style),
    }
}

fn replaced_ratio(content: &ReplacedContent, style: &ComputedValues) -> Option<f32> {
    if style.contain.size {
        // css-contain-2 §3.1: contained content has no natural ratio. The attributes of a
        // canvas give one all the same: they stand for `aspect-ratio` (HTML §15.4.3).
        if content.image().is_some() {
            return None;
        }
    } else if let Some((_, _, w, h)) = view_box(content, style) {
        return Some(w / h);
    }
    match content {
        ReplacedContent::Canvas { width, height } if *width > 0. && *height > 0. => Some(width / height),
        _ => content.image().and_then(natural_ratio),
    }
}

fn percentage_max(max: ComputedLengthOrNone) -> bool {
    matches!(max, ComputedLengthOrNone::Length(length) if !matches!(length, ComputedLength::Px(_)))
}

fn percentage_size(size: ComputedLengthOrAuto) -> bool {
    matches!(size, ComputedLengthOrAuto::Length(length) if !matches!(length, ComputedLength::Px(_)))
}

// CSS Sizing 3 §5.2.1. Treat cyclic percentages in a replaced width or
// max-width as auto/none for max-content and resolve them against zero
// for min-content. Both minima still apply, including ratio transfer.
fn replaced_intrinsic_widths(
    style: &ComputedValues,
    content: &ReplacedContent,
    height: Option<f32>,
    padding: Edges,
    border: Edges,
    outer: f32,
) -> (f32, f32) {
    let width = replaced_dimensions(style, content, None, height, padding, border).0;
    if !percentage_size(style.width) && !percentage_max(style.max_width) {
        return (width + outer, width + outer);
    }
    let min = replaced_dimensions(style, content, Some(0.), height, padding, border).0;
    let dy = padding.vertical() + border.vertical();
    let dx = padding.horizontal() + border.horizontal();
    let transferred = resolve_size(style.min_height, Some(0.)).and_then(|h| {
        let h = content_size(h, style, dy);
        if style.aspect_ratio.is_none_or(|r| r.auto)
            && let Some(ratio) = replaced_ratio(content, style)
        {
            return Some(lhtml_css::clamp_length(h * ratio));
        }
        ratio_size(style, h, dy, dx, true)
    });
    let min = min.max(transferred.unwrap_or_default());
    (min + outer, width.max(min) + outer)
}

fn replaced_dimensions(
    style: &ComputedValues,
    content: &ReplacedContent,
    width_basis: Option<f32>,
    height_basis: Option<f32>,
    padding: Edges,
    border: Edges,
) -> (f32, f32) {
    // CSS Sizing 3 §3.3. Apply box-sizing to every definite constraint.
    // The replaced content's intrinsic ratio relates the two content dimensions.
    let x = |v| content_size(v, style, padding.horizontal() + border.horizontal());
    let y = |v| content_size(v, style, padding.vertical() + border.vertical());
    let min_w = resolve_size(style.min_width, width_basis).map_or(0., x);
    let max_w = x(resolve_max(style.max_width, width_basis)).max(min_w);
    let min_h = resolve_size(style.min_height, height_basis).map_or(0., y);
    let max_h = y(resolve_max(style.max_height, height_basis)).max(min_h);
    let width = resolve_size(style.width, width_basis).map(|v| clamp(x(v), min_w, max_w));
    let height = resolve_size(style.height, height_basis).map(|v| clamp(y(v), min_h, max_h));
    // Iframe defaults are independent used-size fallbacks. Keep auto intact
    // through flex sizing and only transfer a size for an explicit CSS ratio.
    let image = content.image();
    let (mut w, mut h) = match content {
        ReplacedContent::Iframe { zoom } => (300. * zoom, 150. * zoom),
        ReplacedContent::Canvas { width, height } => (*width, *height),
        ReplacedContent::Image(_) => image.map_or((0., 0.), |i| (i.width, i.height)),
    };
    // css-images-5 §5.4: a view box replaces the natural size, except with size
    // containment, which uses contain-intrinsic-size or 0.
    if style.contain.size {
        w = style.contain_intrinsic_width.unwrap_or(0.);
        h = style.contain_intrinsic_height.unwrap_or(0.);
    } else if let Some((_, _, vw, vh)) = view_box(content, style) {
        w = vw;
        h = vh;
    }
    // CSS 2.2 §10.3.2. With only a natural ratio, use the available
    // width before applying min/max constraints. Embedded documents
    // also fill that width when they have no natural ratio.
    if width.is_none()
        && height.is_none()
        && let Some(basis) = width_basis
        // Out-of-flow replaced boxes use the default object size (CSS2 §10.3.8).
        && !style.position.is_absolute()
        && let Some(image) = image
        && let Some(svg) = image.svg
        && (image.embedded_svg || svg.ratio.is_some())
        && svg.width.is_none()
        && svg.height.is_none()
    {
        w = (basis - margins_auto_zero(style, basis).horizontal() - padding.horizontal() - border.horizontal()).max(0.);
        h = svg.ratio.map_or(h, |r| w / r);
    }
    let natural = replaced_ratio(content, style);
    let specified = style.aspect_ratio.is_some_and(|r| !r.auto || natural.is_none());
    let dx = padding.horizontal() + border.horizontal();
    let dy = padding.vertical() + border.vertical();
    if specified {
        match (width, height) {
            (None, Some(v)) => w = ratio_size(style, v, dy, dx, true).unwrap(),
            (_, None) => h = ratio_size(style, width.unwrap_or(w), dx, dy, false).unwrap(),
            _ => {}
        }
    } else if matches!(content, ReplacedContent::Iframe { .. })
        || image.and_then(|i| i.svg).is_some_and(|svg| svg.ratio.is_none())
    {
        return (
            clamp(width.unwrap_or(w), min_w, max_w),
            clamp(height.unwrap_or(h), min_h, max_h),
        );
    }
    let (width, height) = match (width, height) {
        (Some(width), None) if !specified && style.contain.size => (width, natural.map_or(h, |r| width / r)),
        (None, Some(height)) if !specified && style.contain.size => (natural.map_or(w, |r| height * r), height),
        (Some(width), None) if !specified && w > 0. => (width, width * (h / w)),
        (None, Some(height)) if !specified && h > 0. => (height * (w / h), height),
        (None, None) if w > 0. && h > 0. => {
            // CSS 2.2 §10.4. Use a common scale where possible. When
            // one axis's minimum exceeds the scale allowed by the other's
            // maximum, the final clamp pins both to the opposing limits.
            let (x, y) = if specified && style.box_sizing == BoxSizing::BorderBox {
                (dx, dy)
            } else {
                (0., 0.)
            };
            let lower = ((min_w + x) / (w + x)).max((min_h + y) / (h + y));
            let upper = ((max_w + x) / (w + x)).min((max_h + y) / (h + y));
            let scale = clamp(1., lower, upper);
            ((w + x) * scale - x, (h + y) * scale - y)
        }
        _ => (width.unwrap_or(w), height.unwrap_or(h)),
    };
    (clamp(width, min_w, max_w), clamp(height, min_h, max_h))
}
