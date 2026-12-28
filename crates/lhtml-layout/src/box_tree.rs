//! The box tree: the boxes the styled document generates (CSS Display 3, CSS 2.1 9.2), with
//! white space processed (CSS Text 3, 4.1.1).

use std::fmt::Write as _;
use std::sync::Arc;

use lhtml_css::properties::{
    Alignment, BorderStyle, Clear, ComputedLineHeight, ContentVisibility, Direction, Display, Float, GridLine,
    GridTrack, GridTracks, ListStylePosition, ListStyleType, Overflow, Position, TrackBreadth, WhiteSpace, WritingMode,
};
use lhtml_css::values::{Color, ComputedLength, ComputedLengthOrAuto, FontUnitMetrics, IntrinsicWidth};
use lhtml_css::{ComputedValues, LonghandId, StyleMap};
use lhtml_dom::{Document, NodeData, NodeId};

use crate::{MAX_FRAGMENTS, MAX_FRAGMENTS_PER_NODE, MAX_LAYOUT_TEXT_BYTES};

mod case;
mod hyphenation;

/// A box's index in its [`BoxTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BoxId(pub u32);

impl BoxId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// What a replaced element shows, as the engine found it.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageInfo {
    /// The image's URL, resolved.
    pub url: String,
    pub media_type: Option<String>,
    /// SVG keeps missing dimensions distinct from the default object size.
    pub svg: Option<lhtml_image::svg::NaturalSize>,
    /// An SVG embedded as a document gets its default viewport from the containing block.
    pub embedded_svg: bool,
    /// An `<svg>` element in the document: its root may let content overflow its viewport.
    pub inline_svg: bool,
    /// EXIF orientation, 1 for untransformed pixels.
    pub orientation: u8,
    /// Default size in CSS px.
    pub width: f32,
    pub height: f32,
    /// The SHA-256 of the image's bytes, when the engine had them.
    pub fingerprint: Option<[u8; 32]>,
}

impl ImageInfo {
    fn oriented(mut self, style: &ComputedValues) -> Self {
        if !style.image_from_exif {
            self.orientation = 1;
        }
        if matches!(self.orientation, 5..=8) {
            std::mem::swap(&mut self.width, &mut self.height);
        }
        self
    }
}

/// The engine's answer to "what does this replaced element show, and how big is it?".
pub trait IntrinsicSizes {
    /// The image `element` shows (an `img`'s current request), or `None` when it shows
    /// none: no source, not fetched, not an image.
    fn image(&self, element: NodeId) -> Option<ImageInfo>;
    fn marker_image(&self, _slot: usize) -> Option<ImageInfo> {
        None
    }
    /// What a form control (`input`, `select`, `textarea`) shows inside its box (HTML
    /// §15.5), or `None` when `element` is not one: the engine owns the controls' state.
    fn control(&self, _element: NodeId) -> Option<ControlContent> {
        None
    }
}

/// A form control's inside: text laid out as the control's own (anonymous) text, so the
/// box is sized and painted as any inline-block, and author CSS still applies to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlContent {
    /// What the control shows: its value, placeholder, mark or selected option's label.
    pub text: String,
    /// An inert image before the label and its inline-end gap in CSS pixels.
    pub icon: Option<(ImageInfo, f32)>,
    /// A closed drop-down. Its text is the selected label, before any indicator.
    pub closed_select: bool,
    /// The text's colour instead of the control's (a colour input's swatch).
    pub color: Option<lhtml_css::values::Rgba>,
    /// A checkbox's or radio button's mark: the text sits in a frame of its own that fills
    /// the control's box; a switch's (its thumb) is a square on the track.
    pub mark: Option<Mark>,
    /// A one-line text field: its text's line height is at least `normal` (§15.5.15).
    pub one_line: bool,
    /// A focused text editor keeps the underlying run available to its caret.
    pub editing: bool,
    /// A textarea: its text always keeps its spaces and newlines (§15.5.16).
    pub preserves_spaces: bool,
    /// Texts the control is as wide as but does not show: a drop-down box's other
    /// options (§15.5.15: its intrinsic width fits the widest option, not only the
    /// selected one). Each is laid out in a hidden line of no height, with the option
    /// it comes from: an option that is not rendered (`display: none`) sizes nothing.
    pub sizers: Vec<(NodeId, String)>,
    /// An open drop-down's rows: the element each line of `text` shows (an option, an
    /// optgroup or a separator). A row whose element is `display: none` is not rendered
    /// (§15.5.15); empty for every other control.
    pub lines: Vec<NodeId>,
    /// A `select` shown as a list box (§15.5.15): it has no text of its own, its inside
    /// is the boxes of its children (options, option groups and what else it holds).
    pub list_box: bool,
}

/// The frame of a checkbox's or radio button's mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Square,
    Round,
}

/// A hidden block of no height that holds a text a control is sized to (see
/// [`ControlContent::sizers`]): it counts in the control's intrinsic widths only.
#[inline(never)]
fn sizer_style(control: &ComputedValues) -> Arc<ComputedValues> {
    use lhtml_css::values::{ComputedLength, ComputedLengthOrAuto};
    let mut s = anonymous_style(control);
    s.display = Display::Block;
    s.height = ComputedLengthOrAuto::Length(ComputedLength::Px(0.));
    s.visibility = lhtml_css::properties::Visibility::Hidden;
    s.finish();
    Arc::new(s)
}

/// A list box's own box (§15.5.15): a block container of its options, whatever inner
/// display the author gives it, whose white space between options collapses (the UA
/// sheet's `pre` is for the texts of one-line widgets). Options past its rows are reached
/// by scrolling, unless the author sets another `overflow`.
#[inline(never)]
fn list_box_style(style: &mut ComputedValues) {
    style.display = if style.display.is_inline_level() {
        Display::InlineBlock
    } else {
        Display::Block
    };
    style.column_count = None;
    style.column_width = lhtml_css::values::ComputedLengthOrAuto::Auto;
    style.white_space = WhiteSpace::Collapse;
    if style.overflow_x == Overflow::Visible && style.overflow_y == Overflow::Visible {
        // Block layout stacks the rows downwards in every writing mode.
        (style.overflow_x, style.overflow_y) = (Overflow::Hidden, Overflow::Auto);
    }
}

/// HTML's rules for parsing non-negative integers (§2.3.4.2): what follows the digits is
/// ignored. A number too large for any use here is `u32::MAX`.
fn leading_integer(value: &str) -> Option<u32> {
    let value = value.trim_ascii_start();
    let value = value.strip_prefix('+').unwrap_or(value);
    let digits = &value[..value.bytes().take_while(u8::is_ascii_digit).count()];
    (!digits.is_empty()).then(|| digits.parse().unwrap_or(u32::MAX))
}

/// The frame a mark is drawn in: a 1px border around white, aligned to the line's top. It is
/// as large as the control's inside, and the mark as large as fits (11px in the natural 13px).
/// Where the size is known only to layout (a percentage, a stretched item), the mark keeps
/// 11px, centred.
/// Kept out of line: the box builder recurses, and a style is large.
#[inline(never)]
fn mark_frame(control: &ComputedValues, mark: Mark, switch: bool) -> Arc<ComputedValues> {
    use lhtml_css::properties::{Alignment, BorderStyle, BoxSizing, ComputedCornerRadius, VerticalAlign};
    use lhtml_css::values::{Color, ComputedLength, ComputedLengthOrAuto, Rgba};
    let mut s = anonymous_style(control);
    s.display = Display::InlineBlock;
    s.box_sizing = BoxSizing::BorderBox;
    s.align_content = Alignment::Center;
    let edges = match control.box_sizing {
        BoxSizing::BorderBox => {
            let (border, padding) = (crate::flow::border(control), crate::flow::padding(control, 0.));
            [
                border.horizontal() + padding.horizontal(),
                border.vertical() + padding.vertical(),
            ]
        }
        BoxSizing::ContentBox => [0.; 2],
    };
    let px = |size: &ComputedLengthOrAuto, edges: f32| match size {
        ComputedLengthOrAuto::Length(ComputedLength::Px(v)) => Some((v - edges).max(0.)),
        _ => None,
    };
    let side = match (px(&control.width, edges[0]), px(&control.height, edges[1])) {
        (Some(w), Some(h)) => Some(w.min(h)),
        _ => None,
    };
    s.font_size = side.map_or(11., |side| (side - 2.).max(0.));
    s.line_height = ComputedLineHeight::Px(s.font_size);
    let length = |length| ComputedLengthOrAuto::Length(length);
    (s.width, s.height) = if switch {
        let side = length(ComputedLength::Px(side.unwrap_or(13.)));
        (side, side)
    } else {
        let fill = length(ComputedLength::Percent(1.));
        (fill, fill)
    };
    s.vertical_align = VerticalAlign::Top;
    let gray = Color::Rgba(Rgba {
        r: 0x76,
        g: 0x76,
        b: 0x76,
        a: 255,
    });
    s.border_top_width = 1.;
    s.border_right_width = 1.;
    s.border_bottom_width = 1.;
    s.border_left_width = 1.;
    s.border_top_style = BorderStyle::Solid;
    s.border_right_style = BorderStyle::Solid;
    s.border_bottom_style = BorderStyle::Solid;
    s.border_left_style = BorderStyle::Solid;
    s.border_top_color = gray;
    s.border_right_color = gray;
    s.border_bottom_color = gray;
    s.border_left_color = gray;
    s.background_color = Color::Rgba(Rgba {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    });
    if mark == Mark::Round {
        let half = ComputedCornerRadius(ComputedLength::Percent(50.), ComputedLength::Percent(50.));
        s.border_top_left_radius = half;
        s.border_top_right_radius = half;
        s.border_bottom_left_radius = half;
        s.border_bottom_right_radius = half;
    }
    s.finish();
    Arc::new(s)
}

/// No images at all.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoImages;

impl IntrinsicSizes for NoImages {
    fn image(&self, _element: NodeId) -> Option<ImageInfo> {
        None
    }
}

/// Content used for sizing and painting a replaced box.
#[derive(Clone, Debug, PartialEq)]
pub enum ReplacedContent {
    Image(Option<ImageInfo>),
    /// Intrinsic dimensions of an HTML canvas with no drawing.
    Canvas {
        width: f32,
        height: f32,
    },
    /// The default object size scales with effective zoom.
    Iframe {
        zoom: f32,
    },
}

impl ReplacedContent {
    pub fn image(&self) -> Option<&ImageInfo> {
        match self {
            Self::Image(image) => image.as_ref(),
            Self::Canvas { .. } | Self::Iframe { .. } => None,
        }
    }
}

/// What kind of box.
#[derive(Clone, Debug, PartialEq)]
pub enum BoxKind {
    /// A block container: the root, `block`, `list-item`, `flow-root`, and tables, flex and grid
    /// containers, whose style says how they are laid out.
    Block,
    /// A block wrapping inline-level boxes that sit next to block-level ones (CSS 2.1
    /// 9.2.1.1).
    AnonymousBlock,
    /// An inline box (`display: inline`, not replaced).
    Inline,
    /// A piece of an inline split around in-flow blocks (§9.2.1.1).
    /// Only the first and last pieces keep the corresponding inline edges.
    InlinePart { first: bool, last: bool },
    /// An inline-level block container (`inline-block`, `inline-table`, `inline-flex` and
    /// `inline-grid`).
    InlineBlock,
    /// A replaced element and what it shows.
    Replaced(ReplacedContent),
    /// Text, its white space processed.
    Text(String),
    /// A forced line break (`br`, or a preserved newline).
    LineBreak,
}

/// One box.
#[derive(Clone, Debug)]
pub struct LayoutBox {
    pub kind: BoxKind,
    /// The node that generated it (`None` for anonymous boxes).
    pub node: Option<NodeId>,
    /// Its style: a text box's is its parent element's, an anonymous box's inherits.
    pub style: Arc<ComputedValues>,
    /// Whether it takes part in a block formatting context (otherwise it sits in lines).
    pub block_level: bool,
    pub children: Vec<BoxId>,
}

pub(crate) fn uses_flex_layout(s: &ComputedValues) -> bool {
    matches!(s.display, Display::Flex | Display::InlineFlex) && !s.text_field
}

/// The flex solver sizes physical widths and heights. Rows follow the inline axis.
pub(crate) fn horizontal_main(s: &ComputedValues) -> bool {
    s.flex_direction.row() == (s.writing_mode == WritingMode::HorizontalTb)
}

impl LayoutBox {
    fn missing_table_parent(&self, parent: Display) -> Option<Display> {
        use Display::{
            InlineTable, Table, TableCaption, TableCell, TableColumn, TableColumnGroup, TableFooterGroup,
            TableHeaderGroup, TableRow, TableRowGroup,
        };
        if !matches!(self.kind, BoxKind::Block) || self.is_float() || self.style.position.is_absolute() {
            return None;
        }
        match self.style.display {
            Display::Block
                if matches!(
                    parent,
                    Table | InlineTable | TableRowGroup | TableHeaderGroup | TableFooterGroup | TableRow
                ) =>
            {
                Some(TableCell)
            }
            TableCell if parent != TableRow => Some(TableRow),
            TableRow if !matches!(parent, TableRowGroup | TableHeaderGroup | TableFooterGroup) => Some(TableRowGroup),
            TableColumn if parent == TableColumnGroup => None,
            TableCaption | TableColumn | TableColumnGroup | TableRowGroup | TableHeaderGroup | TableFooterGroup
                if !matches!(parent, Table | InlineTable) =>
            {
                Some(Table)
            }
            _ => None,
        }
    }

    /// Positioned generated pseudos are also anonymous, but always carry content.
    pub(crate) fn is_outside_marker(&self) -> bool {
        self.node.is_none() && self.style.position == Position::Absolute && self.style.content.is_none()
    }

    pub(crate) fn uses_grid_layout(&self) -> bool {
        matches!(self.style.display, Display::Grid | Display::InlineGrid) && !self.style.text_field
    }

    pub(crate) fn inline_ends(&self) -> (bool, bool) {
        match self.kind {
            BoxKind::InlinePart { first, last } => (first, last),
            _ => (true, true),
        }
    }

    /// CSS 2.2 §9.7. Absolute positioning takes precedence over floating.
    /// Text and breaks share a parent's style but never float on their own.
    pub(crate) fn is_float(&self) -> bool {
        self.style.float != Float::None
            && !self.style.position.is_absolute()
            && !matches!(self.kind, BoxKind::Text(_) | BoxKind::LineBreak)
    }
}

/// The boxes of a document.
#[derive(Clone, Debug, Default)]
pub struct BoxTree {
    boxes: Vec<LayoutBox>,
    has_typography: bool,
    has_generated_state: bool,
    /// Scroll buttons or marker groups: boxes of an element that stand beside its own.
    has_scroll_controls: bool,
    pub(crate) drop_caps: std::collections::HashMap<BoxId, BoxId>,
    pub(crate) first_lines: std::collections::HashMap<BoxId, Arc<ComputedValues>>,
    /// Originating elements of the anonymous `::details-content` boxes.
    details_slots: std::collections::HashMap<BoxId, NodeId>,
    /// Each fieldset's rendered legend (HTML §15.3.13): laid out in the fieldset's
    /// block-start border, not in its anonymous content box.
    pub(crate) legends: std::collections::HashMap<BoxId, BoxId>,
    /// HTML table spans (columns, rows). A zero row span runs to the end
    /// of the section. Keyed by node, so compaction does not move it.
    pub(crate) spans: std::collections::HashMap<NodeId, (usize, usize)>,
    root: Option<BoxId>,
    body: Option<BoxId>,
    /// The body's cascaded style when its overflow went to the viewport: its box holds a
    /// copy with visible overflow (css-overflow-3 §3.3).
    propagated: Option<Arc<ComputedValues>>,
    pub(crate) truncated: bool,
    /// Some box has an effective zoom other than 1: its style is a scaled copy, so styles
    /// can neither be swapped by identity nor subtrees rebuilt on their own.
    zoomed: bool,
}

/// A paint-only restyle's replacement for one style: the new `Arc` for an old one.
pub type StyleSwap<'a> = &'a dyn Fn(&Arc<ComputedValues>) -> Option<Arc<ComputedValues>>;

impl BoxTree {
    /// A copy with every `font-size-adjust: from-font` replaced by its number (CSS Fonts 5
    /// §2.6), or `None` when no box uses it. An inherited keyword takes the parent box's
    /// number; a declared one is computed from the box's own face with `aspect`, so its
    /// own used size stays its computed size.
    pub(crate) fn resolve_from_font(
        &self,
        mut aspect: impl FnMut(&ComputedValues, lhtml_css::properties::FontSizeAdjustMetric) -> f32,
    ) -> Option<BoxTree> {
        use lhtml_css::properties::FontSizeAdjust;
        let from_font = |s: &ComputedValues| match s.font_size_adjust {
            FontSizeAdjust::FromFont(m) => Some((m, false)),
            FontSizeAdjust::FromFontInherited(m) => Some((m, true)),
            _ => None,
        };
        if !self.boxes.iter().any(|b| from_font(&b.style).is_some())
            && !self.first_lines.values().any(|s| from_font(s).is_some())
        {
            return None;
        }
        let mut out = self.clone();
        let mut resolve = |style: &Arc<ComputedValues>, parent: Option<f32>| {
            let (metric, inherited) = from_font(style)?;
            let ratio = match parent {
                Some(ratio) if inherited => ratio,
                _ => aspect(style, metric),
            };
            let mut copy = (**style).clone();
            copy.font_size_adjust = metric.with(ratio);
            Some((Arc::new(copy), ratio))
        };
        // Parents come before children; the stack holds (box, the parent's number).
        let mut stack: Vec<(BoxId, Option<f32>)> = self.root.into_iter().map(|r| (r, None)).collect();
        while let Some((id, parent)) = stack.pop() {
            let original = &self.boxes[id.index()].style;
            // A text box shares its element's style, so resolves to the same number.
            let mine = resolve(original, parent);
            if let Some((style, _)) = &mine {
                out.boxes[id.index()].style = style.clone();
            }
            let ratio = mine.map(|(_, r)| r);
            if let Some(line) = self.first_lines.get(&id)
                && let Some((style, _)) = resolve(line, ratio)
            {
                out.first_lines.insert(id, style);
            }
            for &child in self.boxes[id.index()].children.iter().rev() {
                stack.push((child, ratio));
            }
        }
        Some(out)
    }

    /// Replaces styles in place, keeping every box: for a restyle that changed only values
    /// painting reads (colours, backgrounds, radii, opacity, visibility).
    /// Returns the pairs a fragment tree also needs: a body copy's old and new styles.
    pub fn swap_styles(&mut self, swap: StyleSwap<'_>) -> Vec<(Arc<ComputedValues>, Arc<ComputedValues>)> {
        let mut extra = Vec::new();
        if let (Some(body), Some(original)) = (self.body, &self.propagated)
            && let Some(new) = swap(original)
        {
            let copy = Arc::new(visible_overflow(&new));
            extra.push((
                std::mem::replace(&mut self.boxes[body.index()].style, copy.clone()),
                copy,
            ));
            self.propagated = Some(new);
        }
        for b in &mut self.boxes {
            if let Some(new) = swap(&b.style) {
                b.style = new;
            }
        }
        for style in self.first_lines.values_mut() {
            if let Some(new) = swap(style) {
                *style = new;
            }
        }
        extra
    }

    /// Whether some box is zoomed (CSS `zoom` other than 1 on it or an ancestor): its
    /// styles are scaled copies of the cascade's, so a paint-only restyle cannot swap
    /// them by identity and the tree must be built again.
    pub fn zoomed(&self) -> bool {
        self.zoomed
    }

    /// Whether `text-fit` can have scaled text: its fragments then hold copies of the styles
    /// too, and a paint-only restyle needs a new layout.
    pub fn fits_text(&self) -> bool {
        self.boxes.iter().any(|b| b.style.text_fit.is_some())
    }

    /// Scales each box's style by its effective zoom: its own `zoom` times its parent
    /// box's (anonymous, text and pseudo boxes take the parent's).
    fn apply_zoom(&mut self) {
        let Some(root) = self.root else {
            return;
        };
        if !self.boxes.iter().any(|b| crate::zoom::factor(b.style.zoom) != 1.0) {
            return;
        }
        self.zoomed = true;
        let mut stack = vec![(root, 1.0f32, None)];
        while let Some((id, parent, parent_node)) = stack.pop() {
            let b = &mut self.boxes[id.index()];
            // a text box, a line break and a pseudo box share their element's style or
            // node: the element's own zoom is already in `parent`
            let own =
                b.node.is_some() && b.node != parent_node && !matches!(b.kind, BoxKind::Text(_) | BoxKind::LineBreak);
            let z = if own {
                parent * crate::zoom::factor(b.style.zoom)
            } else {
                parent
            };
            let node = b.node.or(parent_node);
            if z != 1.0 {
                crate::zoom::scale(Arc::make_mut(&mut b.style), z);
                if let BoxKind::Replaced(content) = &mut b.kind {
                    match content {
                        ReplacedContent::Image(Some(image)) => crate::zoom::image(image, z),
                        ReplacedContent::Canvas { width, height } => {
                            *width *= z;
                            *height *= z;
                        }
                        ReplacedContent::Iframe { zoom } => *zoom = z,
                        ReplacedContent::Image(None) => {}
                    }
                }
                if let Some(first) = self.first_lines.get_mut(&id) {
                    crate::zoom::scale(Arc::make_mut(first), z);
                }
                if self.body == Some(id)
                    && let Some(p) = &mut self.propagated
                {
                    crate::zoom::scale(Arc::make_mut(p), z);
                }
            }
            stack.extend(self.boxes[id.index()].children.iter().map(|&c| (c, z, node)));
        }
    }

    /// Formatting contexts whose placement cannot be faithfully rendered.
    pub fn unsupported_layout(&self) -> Option<&'static str> {
        None
    }
    /// Replace the children of a block container or atomic inline. These start a new
    /// inline formatting context, so whitespace on either side is independent. Return
    /// false if an outer display change requires rebuilding the enclosing context.
    pub fn rebuild_contents(
        &mut self,
        doc: &Document,
        styles: &StyleMap,
        images: &dyn IntrinsicSizes,
        node: NodeId,
    ) -> bool {
        self.rebuild_contents_with_metrics(doc, styles, images, node, |_| FontUnitMetrics::default())
    }

    pub fn rebuild_contents_with_metrics(
        &mut self,
        doc: &Document,
        styles: &StyleMap,
        images: &dyn IntrinsicSizes,
        node: NodeId,
        mut metrics: impl FnMut(&ComputedValues) -> FontUnitMetrics,
    ) -> bool {
        // a control's inside is the engine's, not its DOM children
        // a rendered legend is keyed by box ids that compaction would move
        if self.truncated
            || self.zoomed
            || !self.legends.is_empty()
            || self.has_typography
            || self.has_generated_state
            || self.has_scroll_controls
            || images.control(node).is_some()
        {
            return false;
        }
        let Some(style) = styles.get(node).cloned() else {
            return false;
        };
        // Generated text uses the originating element for its fragment
        // budget. Only the element's own box can own the rebuilt subtree.
        let Some(index) = self
            .boxes
            .iter()
            .position(|b| b.node == Some(node) && !matches!(b.kind, BoxKind::Text(_) | BoxKind::LineBreak))
        else {
            return false;
        };
        let owner = &self.boxes[index];
        if !matches!(owner.kind, BoxKind::Block | BoxKind::InlineBlock)
            || owner.style.display != style.display
            || owner.style.position.is_absolute() != style.position.is_absolute()
            || owner.style.float != style.float
            || owner.style.white_space_trim != style.white_space_trim
            || style.display == Display::Inline
        {
            return false;
        }
        // A partial builder cannot reconstruct ordinals owned outside this subtree.
        if doc
            .descendants(node)
            .chain(std::iter::once(node))
            .any(|n| styles.get(n).is_some_and(|s| s.display == Display::ListItem))
        {
            return false;
        }
        let old_len = self.boxes.len();
        let text_bytes: usize = self
            .boxes
            .iter()
            .map(|b| match &b.kind {
                BoxKind::Text(t) => t.len(),
                _ => 0,
            })
            .sum();
        let mut builder = Builder {
            doc,
            styles,
            images,
            metrics: &mut metrics,
            text_left: MAX_LAYOUT_TEXT_BYTES - text_bytes,
            has_word_separators: false,
            has_auto_hyphens: false,
            has_scroll_controls: false,
            truncated: false,
            boxes: std::mem::take(&mut self.boxes),
            space: SpaceState::new(true),
            depth: doc.ancestors(node).filter(|n| doc.is_element(*n)).count(),
            counters: Default::default(),
            quote_depth: None,
            list_ordinals: std::collections::HashMap::new(),
            legends: std::collections::HashMap::new(),
            spans: std::collections::HashMap::new(),
            details_slots: std::collections::HashMap::new(),
        };
        let children = builder.children_of(node, &style);
        let children = builder.wrap_inline_runs(children, &style);
        let own_controls = styles.scroll_marker_group(node).is_some() || styles.scroll_buttons(node).next().is_some();
        if builder.truncated
            || builder.counters.used()
            || builder.quote_depth.is_some()
            || !builder.legends.is_empty()
            || builder.has_scroll_controls
            || own_controls
        {
            // The old and new branch shared the allowance. Retry as a full
            // build so the replaced branch does not reduce the final budget.
            builder.boxes.truncate(old_len);
            self.boxes = builder.boxes;
            return false;
        }
        builder.boxes[index].children = children;
        builder.boxes[index].style = table_box_style(style);
        self.spans.extend(std::mem::take(&mut builder.spans));

        // Compact the arena after replacement, moving unaffected boxes intact. Keeping
        // abandoned text and child vectors here would grow the session on every click.
        let mut live = vec![false; builder.boxes.len()];
        let mut pending: Vec<_> = self.root.into_iter().collect();
        while let Some(id) = pending.pop() {
            live[id.index()] = true;
            pending.extend(&builder.boxes[id.index()].children);
        }
        let mut ids = vec![BoxId(0); live.len()];
        for (i, b) in builder.boxes.into_iter().enumerate() {
            if live[i] {
                ids[i] = BoxId(self.boxes.len() as u32);
                self.boxes.push(b);
            }
        }
        for b in &mut self.boxes {
            for id in &mut b.children {
                *id = ids[id.index()];
            }
        }
        self.root = self.root.map(|id| ids[id.index()]);
        self.body = self.body.filter(|id| live[id.index()]).map(|id| ids[id.index()]);
        self.details_slots = self
            .details_slots
            .drain()
            .chain(builder.details_slots)
            .filter(|(id, _)| live[id.index()])
            .map(|(id, node)| (ids[id.index()], node))
            .collect();
        self.apply_typography(doc, styles, metrics);
        true
    }

    // Resolve the first formatted line after anonymous blocks and generated
    // content exist. Out-of-flow boxes do not consume the parent's first letter.
    fn apply_typography(
        &mut self,
        doc: &Document,
        styles: &StyleMap,
        metrics: impl FnMut(&ComputedValues) -> FontUnitMetrics,
    ) {
        // Resolve in box order so the shared substitution budget is deterministic.
        let mut letters = std::collections::BTreeMap::new();
        let Some(root) = self.root else { return };
        let mut float_colors = std::collections::HashMap::new();
        let mut pending = vec![(root, 1, None)];
        while let Some((id, depth, inherited)) = pending.pop() {
            let color = float_colors.remove(&id).or(inherited);
            let color = color.filter(|_| self.get(id).style.inherits_color);
            if let Some(color) = color {
                Arc::make_mut(&mut self.boxes[id.index()].style).color = color;
                self.has_typography = true;
            }
            let owner = self.get(id);
            pending.extend(owner.children.iter().map(|&c| (c, depth + 1, color)));
            let Some(node) = owner.node.or_else(|| self.details_slots.get(&id).copied()) else {
                continue;
            };
            let display = owner.style.display;
            if !matches!(owner.kind, BoxKind::Block | BoxKind::InlineBlock)
                || !matches!(
                    display,
                    Display::Block
                        | Display::InlineBlock
                        | Display::ListItem
                        | Display::FlowRoot
                        | Display::TableCell
                        | Display::TableCaption
                )
            {
                continue;
            }
            let in_details_content = owner.node.is_none();
            let (line, letter) = if in_details_content {
                let Some(slot) = styles.details_content(node) else {
                    continue;
                };
                (slot.first_line.as_ref(), slot.has_first_letter())
            } else {
                (styles.first_line(node), styles.has_first_letter(node))
            };
            if line.is_none() && !letter {
                continue;
            }
            // CSS Pseudo 4 §2.1. A block's first formatted line can occur in
            // its first in-flow block child. The line pseudo styles that line
            // inside the child. An inline's own color still applies to its descendants.
            let mut block = id;
            let mut line_font = line.cloned();
            let mut scan = vec![(id, 0, depth, true)];
            let mut started = false;
            let mut selection = FirstLetter::default();
            let mut pieces = Vec::new();
            let mut confirmed = None;
            while let Some((parent, index, d, inherits)) = scan.pop() {
                let Some(&child) = self.get(parent).children.get(index) else {
                    continue;
                };
                let b = self.get(child);
                scan.push((parent, index + 1, d, inherits));
                // CSS Pseudo 4 §2.1.3: a float is outside the line, but
                // its in-flow inline parent inherits the line's color. This
                // includes an inline wrapped as a block to place its floats.
                // Pass the inherited color down in the existing tree walk.
                if b.is_float()
                    && !started
                    && inherits
                    && self.get(parent).style.display == Display::Inline
                    && self.get(parent).style.inherits_color
                    && let Some(line) = line.filter(|s| !s.inherits_color)
                {
                    float_colors.insert(child, line.color);
                }
                if b.is_float()
                    || (b.style.position.is_absolute() && !matches!(b.kind, BoxKind::Text(_) | BoxKind::LineBreak))
                {
                    continue;
                }
                match &b.kind {
                    BoxKind::Block | BoxKind::AnonymousBlock => {
                        if started || matches!(b.style.display, Display::Grid | Display::Flex | Display::Table) {
                            break;
                        }
                        if let Some(first) = &mut line_font {
                            *first = b
                                .style
                                .with_first_line_font(&self.get(block).style, first, b.kind == BoxKind::Block)
                                .map_or_else(|| b.style.clone(), Arc::new);
                        }
                        block = child;
                        scan.clear();
                        scan.push((child, 0, d + 1, inherits));
                    }
                    BoxKind::Inline | BoxKind::InlinePart { .. } => {
                        scan.push((child, 0, d + 1, inherits && b.style.inherits_color));
                    }
                    _ => {
                        if !started && let Some(mut style) = line_font.take() {
                            if block != id
                                && let Some(line) = line
                            {
                                let style = Arc::make_mut(&mut style);
                                style.color = line.color;
                                style.background_color = line.background_color;
                                style.vertical_align = line.vertical_align;
                                style.inherits_color = line.inherits_color;
                            }
                            self.first_lines.insert(block, style);
                        }
                        started = true;
                        if !letter || d + 2 > MAX_BOX_DEPTH {
                            break;
                        }
                        let BoxKind::Text(text) = &self.boxes[child.index()].kind else {
                            break;
                        };
                        let (end, more) = selection.consume(text);
                        // A following thin space belongs only if punctuation
                        // follows it, possibly in a different text run.
                        pieces.push((
                            child,
                            LetterPiece {
                                parent,
                                index,
                                owner: node,
                                in_details_content,
                                block,
                                inherits_line_color: inherits,
                                end: text.len(),
                            },
                        ));
                        if end > 0 {
                            confirmed = Some((pieces.len(), end));
                        }
                        if !more {
                            break;
                        }
                    }
                }
            }
            if selection.found
                && let Some((len, end)) = confirmed
            {
                pieces.truncate(len);
                pieces[len - 1].1.end = end;
                letters.extend(pieces);
            }
        }
        self.has_typography |= !letters.is_empty() || !self.first_lines.is_empty();
        let mut resolve = styles.letter_resolver_with_details_content(doc, metrics);
        let mut moved = std::collections::HashMap::new();
        for (
            id,
            LetterPiece {
                parent,
                index,
                owner,
                in_details_content,
                block,
                inherits_line_color,
                end,
            },
        ) in letters
        {
            if self.boxes.len() + 2 > MAX_FRAGMENTS {
                self.truncated = true;
                break;
            }
            let b = &mut self.boxes[id.index()];
            let BoxKind::Text(text) = &mut b.kind else { continue };
            let Some(mut style) = resolve(owner, in_details_content, &b.style) else {
                continue;
            };
            // Floats form their own lines, outside the inline color stack.
            if style.float != Float::None
                && style.inherits_color
                && inherits_line_color
                && let Some(line) = self.first_lines.get(&block).filter(|s| !s.inherits_color)
            {
                Arc::make_mut(&mut style).color = line.color;
            }
            let rest = text.split_off(end);
            let original = std::mem::replace(&mut b.style, style.clone());
            let node = b.node;
            let wrapper = BoxId(self.boxes.len() as u32);
            // A drop cap belongs to the inline ancestry but is placed by
            // the surrounding formatting context before it breaks lines.
            if style.float != Float::None
                && let Some(&cap) = self.drop_caps.get(&block)
            {
                // Keep split punctuation and the letter in a single float.
                self.boxes[cap.index()].children.push(id);
                moved.insert(id, parent);
            } else {
                let kind = if style.float != Float::None {
                    self.drop_caps.insert(block, wrapper);
                    BoxKind::Block
                } else {
                    BoxKind::Inline
                };
                self.boxes.push(LayoutBox {
                    kind,
                    node: None,
                    style,
                    block_level: false,
                    children: vec![id],
                });
                self.boxes[parent.index()].children[index] = wrapper;
            }
            if !rest.is_empty() {
                let tail = BoxId(self.boxes.len() as u32);
                self.boxes.push(LayoutBox {
                    kind: BoxKind::Text(rest),
                    node,
                    style: original,
                    block_level: false,
                    children: Vec::new(),
                });
                self.boxes[parent.index()].children.insert(index + 1, tail);
            }
        }
        // Detach in one pass so many adjacent punctuation nodes stay linear.
        if !moved.is_empty() {
            for (i, b) in self.boxes.iter_mut().enumerate() {
                b.children.retain(|id| moved.get(id) != Some(&BoxId(i as u32)));
            }
        }
    }

    /// The root element's box (`None` when the root is `display: none` or missing).
    pub fn root(&self) -> Option<BoxId> {
        self.root
    }

    /// The `body` element's box when it is the root's child: its background can become the
    /// canvas's.
    pub fn body(&self) -> Option<BoxId> {
        self.body
    }

    pub fn get(&self, id: BoxId) -> &LayoutBox {
        &self.boxes[id.index()]
    }

    pub fn len(&self) -> usize {
        self.boxes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }

    pub(crate) fn has_positioned_boxes(&self) -> bool {
        self.boxes.iter().any(|b| b.style.position != Position::Static)
    }

    pub(crate) fn has_floats(&self) -> bool {
        self.boxes.iter().any(LayoutBox::is_float)
    }

    /// The tree as indented text, one box per line (for tests and diagnostics), walked with a
    /// stack of its own rather than by recursion.
    pub fn dump(&self, doc: &Document) -> String {
        let mut out = String::new();
        let mut stack: Vec<(BoxId, usize)> = self.root.map(|root| (root, 0)).into_iter().collect();
        while let Some((id, depth)) = stack.pop() {
            self.dump_box(doc, id, depth, &mut out);
            stack.extend(self.get(id).children.iter().rev().map(|&child| (child, depth + 1)));
        }
        out
    }

    fn dump_box(&self, doc: &Document, id: BoxId, depth: usize, out: &mut String) {
        let b = self.get(id);
        let name = b
            .node
            .and_then(|n| doc.local_name(n))
            .map(|n| format!(" <{n}>"))
            .unwrap_or_default();
        let level = if b.block_level { "block-level" } else { "inline-level" };
        let _ = match &b.kind {
            BoxKind::Text(text) => writeln!(out, "{:indent$}Text {text:?}", "", indent = depth * 2),
            BoxKind::Replaced(image) => writeln!(
                out,
                "{:indent$}Replaced{name} {level} {}",
                "",
                image.image().map_or("(nothing)", |i| i.url.as_str()),
                indent = depth * 2
            ),
            kind => writeln!(out, "{:indent$}{kind:?}{name} {level}", "", indent = depth * 2),
        };
    }

    /// How deep the boxes nest: the root alone is 1.
    pub fn depth(&self) -> usize {
        let mut deepest = 0;
        let mut stack: Vec<(BoxId, usize)> = self.root.map(|root| (root, 1)).into_iter().collect();
        while let Some((id, depth)) = stack.pop() {
            deepest = deepest.max(depth);
            stack.extend(self.get(id).children.iter().map(|&child| (child, depth + 1)));
        }
        deepest
    }
}

/// The deepest the box tree builder follows elements: an element nested deeper than this
/// below the root gets no box of its own, and what it holds (text, line breaks, images) is
/// laid out inline where it would have been. The parser never nests deeper
/// (`lhtml_parse::MAX_TREE_DEPTH`, 512), so this is for trees built otherwise. Layout and
/// paint walk the box tree by recursion, so this limit is what keeps them inside the stack
/// the engine gives them (`lhtml-engine`'s `ENGINE_STACK_SIZE`).
pub const MAX_BOX_DEPTH: usize = 512;

/// Builds the box tree of a styled document. `images` says what replaced elements show.
pub fn build_box_tree(doc: &Document, styles: &StyleMap, images: &dyn IntrinsicSizes) -> BoxTree {
    build_box_tree_with_metrics(doc, styles, images, |_| FontUnitMetrics::default())
}

/// Resolve deferred first-letter declarations with the same face metrics as the cascade.
pub fn build_box_tree_with_metrics(
    doc: &Document,
    styles: &StyleMap,
    images: &dyn IntrinsicSizes,
    mut metrics: impl FnMut(&ComputedValues) -> FontUnitMetrics,
) -> BoxTree {
    let mut builder = Builder {
        doc,
        styles,
        images,
        metrics: &mut metrics,
        text_left: MAX_LAYOUT_TEXT_BYTES,
        has_word_separators: false,
        has_auto_hyphens: false,
        has_scroll_controls: false,
        truncated: false,
        boxes: Vec::new(),
        space: SpaceState::new(true),
        depth: 0,
        counters: Default::default(),
        quote_depth: None,
        list_ordinals: std::collections::HashMap::new(),
        legends: std::collections::HashMap::new(),
        spans: std::collections::HashMap::new(),
        details_slots: std::collections::HashMap::new(),
    };
    let mut tree = BoxTree::default();
    let Some(root) = doc.document_element() else {
        return tree;
    };
    let Some(style) = styles.get(root).cloned() else {
        return tree;
    };
    if style.display == Display::None {
        return tree;
    }
    let style = blockify(style, false);
    builder.counters.apply(0, &style, crate::MAX_LAYOUT_TEXT_BYTES);
    // the root element is always a block container (CSS Display 3, 2.7)
    let id = builder.push(LayoutBox {
        kind: BoxKind::Block,
        node: Some(root),
        style: style.clone(),
        block_level: true,
        children: Vec::new(),
    });
    builder.space = SpaceState::new(true);
    let mut children = builder.children_of(root, &style);
    // css-overflow-5 §2, §3.1: the root's buttons and marker group belong to the
    // viewport's scroller; they stand inside the root box, the group first or last.
    builder.scroll_buttons(root, false, &mut children);
    builder.scroll_marker_group(root, &style, 0, false, &mut children);
    let children = builder.wrap_inline_runs(children, &style);
    let body = doc.body().and_then(|body| {
        children
            .iter()
            .copied()
            .find(|&c| builder.boxes[c.index()].node == Some(body))
    });
    // css-overflow-3 §3.3: with the root's overflow visible, the body's goes to the
    // viewport and the body's own used overflow is visible; not from or past layout or
    // paint containment (css-contain-2 §3.2, §3.4)
    if let Some(b) = body
        && !style.overflow_not_visible()
        && !style.contain.any
        && !builder.boxes[b.index()].style.contain.any
        && builder.boxes[b.index()].style.overflow_not_visible()
    {
        let body_style = &mut builder.boxes[b.index()].style;
        let copy = Arc::new(visible_overflow(body_style));
        tree.propagated = Some(std::mem::replace(body_style, copy));
    }
    builder.boxes[id.index()].children = children;
    tree.boxes = builder.boxes;
    tree.truncated = builder.truncated;
    tree.legends = builder.legends;
    tree.spans = builder.spans;
    tree.details_slots = builder.details_slots;
    tree.has_scroll_controls = builder.has_scroll_controls;
    tree.has_generated_state = builder.counters.used() || builder.quote_depth.is_some();
    tree.root = Some(id);
    tree.body = body;
    tree.apply_typography(doc, styles, metrics);
    tree.apply_zoom();
    tree
}

fn is_disclosure(kind: ListStyleType) -> bool {
    matches!(kind, ListStyleType::DisclosureClosed | ListStyleType::DisclosureOpen)
}

struct LetterPiece {
    parent: BoxId,
    index: usize,
    owner: NodeId,
    in_details_content: bool,
    block: BoxId,
    inherits_line_color: bool,
    end: usize,
}

// State retained while visiting an element's descendants. Siblings stay in the DOM,
// so the work stack grows with bounded depth, independent of sibling count.
struct ChildFrame {
    element: NodeId,
    style: Arc<ComputedValues>,
    items: bool,
    next: Option<NodeId>,
    frameset: Option<Frameset>,
    summary_only: bool,
    /// HTML 15.3.13: a details' `::details-content`, still to come or being visited.
    slot: Slot,
    generated_left: usize,
    out: Vec<BoxId>,
    /// The white space context where the element started, before its own content.
    entry_space: SpaceState,
}

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    None,
    /// The details' children other than its summary follow in a slot box.
    Pending(Option<NodeId>),
    /// The slot box itself, skipping the details' summary.
    Inside(Option<NodeId>),
}

// A collapsed segment break can straddle multiple inline boxes. Keep
// the tentative separator in its original box until its right neighbor
// determines whether it survives.
#[derive(Clone, Copy)]
struct SpaceState {
    after_space: bool,
    /// The next letter begins a word, though it may follow punctuation.
    word_start: bool,
    left: Option<char>,
    /// Box and byte offset after width conversion, before any trailing controls.
    separator: Option<(BoxId, usize)>,
    pending_break: bool,
}

impl SpaceState {
    fn new(after_space: bool) -> Self {
        Self {
            after_space,
            word_start: after_space,
            left: None,
            separator: None,
            pending_break: false,
        }
    }

    // CSS Text 3 §§4.1.1, 4.1.3. Resolve a collapsible segment break
    // when its right context arrives, even across inline boxes. Default
    // ignorables stay in the text for shaping and bidi, but cannot mask
    // either neighbor. ZWSP itself explicitly removes a segment break.
    fn collapse(&mut self, text: &str, boxes: &mut [LayoutBox]) -> String {
        let mut current = String::new();
        let mut local = None;
        for c in text.chars() {
            if ignores_for_break(c) {
                // Only bidi formatting controls are transparent to ordinary
                // space collapsing (§4.1.1). Keep a pending newline's
                // location until we know its right context.
                if !bidi_control(c) {
                    self.after_space = false;
                    if !self.pending_break {
                        local = None;
                        self.separator = None;
                    }
                }
                current.push(c);
                continue;
            }
            let whitespace = matches!(c, ' ' | '\t' | '\r' | '\n');
            if whitespace && !self.after_space {
                local = Some(current.len());
                current.push(' ');
                self.after_space = true;
                self.pending_break = false;
                self.separator = None;
            }
            self.pending_break |= c == '\n';
            // After ZWSP the decision is already final, even if an atomic
            // inline follows and there will be no right text neighbor.
            if self.pending_break && removes_break(self.left, (!whitespace).then_some(c)) {
                if let Some(at) = local.take() {
                    // Only the intervening controls move, at most once each.
                    current.remove(at);
                } else {
                    self.discard_separator(boxes);
                }
                self.pending_break = false;
            }
            if !whitespace {
                local = None;
                self.separator = None;
                self.left = Some(c);
                self.pending_break = false;
                self.after_space = false;
                current.push(c);
            }
        }
        current
    }

    fn discard_separator(&mut self, boxes: &mut [LayoutBox]) {
        if let Some((id, at)) = self.separator.take()
            && let BoxKind::Text(t) = &mut boxes[id.index()].kind
            && t.get(at..).is_some_and(|tail| tail.starts_with([' ', '\u{3000}']))
        {
            t.remove(at);
        }
    }
}

fn bidi_control(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn ignores_for_break(c: char) -> bool {
    use icu_properties::{CodePointSetData, props::DefaultIgnorableCodePoint};
    !c.is_ascii() && c != '\u{200b}' && CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
}

enum Container {
    Contents,
    Inline,
    Block { after_space: SpaceState },
}

struct Builder<'a> {
    has_scroll_controls: bool,
    counters: lhtml_css::counters::Counters,
    // Even balanced quotes can depend on earlier siblings during a rebuild.
    quote_depth: Option<usize>,
    doc: &'a Document,
    styles: &'a StyleMap,
    images: &'a dyn IntrinsicSizes,
    metrics: &'a mut dyn FnMut(&ComputedValues) -> FontUnitMetrics,
    boxes: Vec<LayoutBox>,
    text_left: usize,
    has_word_separators: bool,
    has_auto_hyphens: bool,
    truncated: bool,
    /// Whitespace context shared by adjacent in-flow inline boxes.
    space: SpaceState,
    /// How many elements' children are being built, one inside another.
    depth: usize,
    /// The next ordinal of each list's items, keyed by the list element.
    list_ordinals: std::collections::HashMap<NodeId, i32>,
    /// Rendered legends found so far, by their fieldset's box.
    legends: std::collections::HashMap<BoxId, BoxId>,
    spans: std::collections::HashMap<NodeId, (usize, usize)>,
    details_slots: std::collections::HashMap<BoxId, NodeId>,
}

// CSS Pseudo 4, first letters and associated punctuation. A prefix
// remains provisional until a letter, number or symbol is found.
#[derive(Default)]
struct FirstLetter {
    prefix: bool,
    found: bool,
}

impl FirstLetter {
    fn consume(&mut self, text: &str) -> (usize, bool) {
        use icu_properties::{CodePointMapData, props::GeneralCategory as G};
        use unicode_segmentation::UnicodeSegmentation;
        let category = CodePointMapData::<G>::new();
        let mut end = 0;
        for (i, g) in text.grapheme_indices(true) {
            let c = g.chars().next().unwrap();
            match category.get(c) {
                G::OpenPunctuation | G::DashPunctuation if self.found => return (end, false),
                G::OpenPunctuation
                | G::DashPunctuation
                | G::ConnectorPunctuation
                | G::ClosePunctuation
                | G::InitialPunctuation
                | G::FinalPunctuation
                | G::OtherPunctuation => self.prefix = true,
                // CSS Pseudo 4, First Letters and Associated Punctuation.
                // Word separators are allowed only in the prefix. A suffix
                // space stays provisional until a following punctuation mark.
                G::SpaceSeparator if c != '\u{3000}' => {
                    if self.found && !matches!(c, ' ' | '\u{a0}') {
                        continue;
                    }
                    if self.found || !self.prefix {
                        return (end, false);
                    }
                }
                G::UppercaseLetter
                | G::LowercaseLetter
                | G::TitlecaseLetter
                | G::ModifierLetter
                | G::OtherLetter
                | G::DecimalNumber
                | G::LetterNumber
                | G::OtherNumber
                | G::MathSymbol
                | G::CurrencySymbol
                | G::ModifierSymbol
                | G::OtherSymbol
                    if !self.found =>
                {
                    self.found = true
                }
                _ => return (end, false),
            }
            end = i + g.len();
        }
        (end, true)
    }
}

/// HTML §4.9. Parse a non-negative integer, clamping even on overflow.
fn table_span(value: Option<&str>, min: usize, max: usize) -> usize {
    let value = value.unwrap_or("").trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let value = value.strip_prefix('+').unwrap_or(value);
    let digits = value.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        1
    } else {
        value[..digits].parse::<usize>().unwrap_or(max).clamp(min, max)
    }
}

// HTML meter ranges. The middle band includes both boundaries.
fn meter_fill(doc: &Document, node: NodeId, parent: &ComputedValues) -> ComputedValues {
    use lhtml_css::values::{Color, ComputedLength, ComputedLengthOrAuto, Rgba};
    let number = |name| {
        doc.attr(node, name)?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    };
    let min = number("min").unwrap_or(0.);
    let max = number("max").unwrap_or(1.).max(min);
    let value = number("value").unwrap_or(0.).clamp(min, max);
    let low = number("low").unwrap_or(min).clamp(min, max);
    let high = number("high").unwrap_or(max).clamp(low, max);
    let optimum = number("optimum").unwrap_or(min.midpoint(max)).clamp(min, max);
    let band = |v: f64| {
        if v < low {
            0_i32
        } else if v > high {
            2
        } else {
            1
        }
    };
    let (r, g, b) = match band(value).abs_diff(band(optimum)) {
        0 => (0, 128, 0),
        1 => (224, 160, 0),
        _ => (192, 32, 32),
    };
    // Halve the operands first if the range would overflow.
    let fraction = if max == min {
        0.
    } else if (max - min).is_finite() {
        (value - min) / (max - min)
    } else {
        (value / 2. - min / 2.) / (max / 2. - min / 2.)
    };
    let mut fill = anonymous_style(parent);
    fill.background_color = Color::Rgba(Rgba { r, g, b, a: 255 });
    // Generated boxes, unlike anonymous wrappers, paint their own background.
    fill.content = Some(lhtml_css::properties::Content::Items(Arc::default()));
    fill.width = ComputedLengthOrAuto::Length(ComputedLength::Percent(fraction as f32));
    fill.height = ComputedLengthOrAuto::Length(ComputedLength::Percent(1.));
    fill
}

/// HTML lists of dimensions, capped at the number of tracks the grid supports.
fn frame_dimensions(attr: &str) -> Vec<TrackBreadth> {
    use lhtml_css::properties::MAX_GRID_TRACKS;
    attr.strip_suffix(',')
        .unwrap_or(attr)
        .split(',')
        .take(MAX_GRID_TRACKS)
        .map(|token| {
            let token = token.trim_ascii();
            if token.is_empty() {
                return TrackBreadth::Fr(1.);
            }
            let digits = token.bytes().take_while(u8::is_ascii_digit).count();
            let (whole, mut rest) = token.split_at(digits);
            let mut value = whole.parse::<f64>().unwrap_or(0.);
            if let Some(fraction) = rest.strip_prefix('.') {
                let end = fraction
                    .bytes()
                    .take_while(|b| b.is_ascii_digit() || b.is_ascii_whitespace())
                    .count();
                let mut place = 0.1;
                for digit in fraction[..end].bytes().filter(u8::is_ascii_digit) {
                    value += f64::from(digit - b'0') * place;
                    place *= 0.1;
                }
                rest = &fraction[end..];
            }
            let value = value.min(f64::from(u32::MAX)) as f32;
            match rest.trim_ascii_start().as_bytes().first() {
                Some(b'*') if value == 0. => TrackBreadth::Fr(1.),
                Some(b'*') => TrackBreadth::Fr(value),
                Some(b'%') => TrackBreadth::Length(ComputedLength::Percent(value / 100.)),
                _ => TrackBreadth::Length(ComputedLength::Px(value)),
            }
        })
        .collect()
}

fn frame_tracks(attr: Option<&str>, extent: f32, spacing: f32) -> (GridTracks, ComputedLengthOrAuto) {
    let sizes = frame_dimensions(attr.unwrap_or("*"));
    let gaps = sizes.len().saturating_sub(1) as f32;
    let gap = spacing.min(extent / gaps.max(1.));
    let extent = f64::from((extent - gaps * gap).max(0.));
    // Allocate fixed tracks first, then percentages, then split the remainder by
    // star weight (HTML §15.6). Use the cell size as the basis in a nested grid.
    let (mut pixels, mut percent, mut stars) = (0., 0., 0.);
    for track in &sizes {
        match track {
            TrackBreadth::Length(ComputedLength::Px(n)) => pixels += f64::from(*n),
            TrackBreadth::Length(ComputedLength::Percent(n)) => percent += f64::from(*n),
            TrackBreadth::Fr(n) => stars += f64::from(*n),
            _ => unreachable!(),
        }
    }
    let fixed_scale = if pixels > extent { extent / pixels } else { 1. };
    let after_fixed = (extent - pixels).max(0.);
    let percentage_scale = if extent * percent > after_fixed {
        after_fixed / percent
    } else {
        extent
    };
    let after_percent = (after_fixed - extent * percent).max(0.);
    let sizes = sizes.into_iter().map(|track| {
        GridTrack::px(match track {
            TrackBreadth::Length(ComputedLength::Px(n)) => f64::from(n) * fixed_scale,
            TrackBreadth::Length(ComputedLength::Percent(n)) => f64::from(n) * percentage_scale,
            TrackBreadth::Fr(n) => f64::from(n) / stars * after_percent,
            _ => unreachable!(),
        } as f32)
    });
    (
        GridTracks {
            sizes: sizes.collect(),
            ..Default::default()
        },
        frame_length(gap),
    )
}

fn frame_length(px: f32) -> ComputedLengthOrAuto {
    ComputedLengthOrAuto::Length(ComputedLength::Px(px))
}

#[derive(Clone, Copy)]
struct FrameBorder {
    enabled: bool,
    width: f32,
    spacing: f32,
    color: Color,
}

impl FrameBorder {
    fn for_element(doc: &Document, node: NodeId, inherited: Option<Self>) -> Self {
        let parent = inherited.unwrap_or(Self {
            enabled: true,
            width: 1.,
            spacing: 6.,
            color: Color::Rgba(lhtml_css::Rgba::from_rgb_u32(0x808080)),
        });
        let pixels = |name| {
            let val = doc.attr(node, name)?.trim_ascii_start();
            let digits = val.bytes().take_while(u8::is_ascii_digit).count();
            val[..digits].parse::<f32>().ok().map(|px| px.min(u16::MAX.into()))
        };
        let width = pixels("border");
        let enabled = doc.attr(node, "frameborder").map_or_else(
            || width.map_or(parent.enabled, |width| width > 0.),
            |s| s.starts_with(['1', 'y', 'Y']),
        );
        Self {
            enabled,
            width: width.unwrap_or(parent.width),
            spacing: pixels("framespacing").unwrap_or(parent.spacing),
            color: doc
                .attr(node, "bordercolor")
                .and_then(lhtml_css::hints::parse_legacy_color)
                .map_or(parent.color, Color::Rgba),
        }
    }

    fn apply(self, style: &mut ComputedValues, size: crate::Size) {
        if self.enabled {
            let width = self.width.min(size.width.min(size.height) * 0.5);
            style.border_top_width = width;
            style.border_right_width = width;
            style.border_bottom_width = width;
            style.border_left_width = width;
            style.border_top_style = BorderStyle::Solid;
            style.border_right_style = BorderStyle::Solid;
            style.border_bottom_style = BorderStyle::Solid;
            style.border_left_style = BorderStyle::Solid;
            style.border_top_color = self.color;
            style.border_right_color = self.color;
            style.border_bottom_color = self.color;
            style.border_left_color = self.color;
        }
    }
}

struct Frameset {
    next: usize,
    border: FrameBorder,
}

struct FrameCell {
    size: crate::Size,
    column: i32,
    row: i32,
    inherited_border: FrameBorder,
}

impl Frameset {
    fn next_cell(&mut self, grid: &ComputedValues) -> Option<FrameCell> {
        let columns = &grid.grid_columns.sizes;
        let column = self.next % columns.len();
        let row = self.next / columns.len();
        self.next += 1;
        let size = |track: &GridTrack| match track {
            GridTrack::MinMax(TrackBreadth::Length(ComputedLength::Px(size)), _) => *size,
            _ => unreachable!("frameset tracks have been converted to pixels"),
        };
        let (width, height) = (size(&columns[column]), size(grid.grid_rows.sizes.get(row)?));
        Some(FrameCell {
            size: crate::Size { width, height },
            column: column as i32 + 1,
            row: row as i32 + 1,
            inherited_border: self.border,
        })
    }
}

// CSS Display 3 §2.7. Preserve the inner formatting context. A flex
// or grid item's float has no effect on placement or painting.
fn blockify(mut style: Arc<ComputedValues>, item: bool) -> Arc<ComputedValues> {
    let display = match style.display {
        Display::Inline => Display::Block,
        // Flex and grid lay out each item in an independent formatting
        // context already. Use block layout including content alignment.
        Display::InlineBlock if item => Display::Block,
        Display::InlineBlock => Display::FlowRoot,
        // Blockification precedes anonymous table fixup (CSS Display §2.7).
        Display::TableRowGroup
        | Display::TableHeaderGroup
        | Display::TableFooterGroup
        | Display::TableRow
        | Display::TableCell
        | Display::TableColumn
        | Display::TableColumnGroup
        | Display::TableCaption
            if item || (style.float != Float::None && !style.position.is_absolute()) =>
        {
            Display::Block
        }
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        Display::InlineTable => Display::Table,
        other => other,
    };
    if display != style.display {
        Arc::make_mut(&mut style).inline_before_blockification = style.display.is_inline_level();
        Arc::make_mut(&mut style).display = display;
    }
    if item && style.z_index.is_some() {
        Arc::make_mut(&mut style).stacking_item = true;
    }
    if item && style.float != Float::None {
        Arc::make_mut(&mut style).float = Float::None;
    }
    style
}

fn image_button_alt(doc: &Document, node: NodeId) -> Option<&str> {
    if doc.is_html_element(node, "input") && doc.attr(node, "type")?.eq_ignore_ascii_case("image") {
        doc.attr(node, "alt").filter(|alt| !alt.is_empty())
    } else {
        None
    }
}

impl Builder<'_> {
    // Ancestors other than the root are pushed after their children.
    // Keep space for them so stopping mid-subtree leaves a connected tree.
    fn room(&self) -> usize {
        MAX_FRAGMENTS.saturating_sub(self.boxes.len() + self.depth.saturating_sub(1))
    }

    fn push(&mut self, b: LayoutBox) -> BoxId {
        debug_assert!(self.boxes.len() < MAX_FRAGMENTS);
        self.boxes.push(b);
        BoxId((self.boxes.len() - 1) as u32)
    }

    fn children_of(&mut self, element: NodeId, style: &Arc<ComputedValues>) -> Vec<BoxId> {
        let mut frame = self.begin_children(element, style.clone(), None);
        let mut parents = Vec::new();
        loop {
            if let Some(child) = frame.next {
                if self.room() == 0 {
                    self.truncated = true;
                    frame.next = None;
                    continue;
                }
                frame.next = if frame.summary_only {
                    None
                } else {
                    self.doc.composed_next_sibling(child)
                };
                if frame.slot == Slot::Inside(Some(child)) {
                    continue;
                }
                let cell = if let Some(frameset) = &mut frame.frameset {
                    if !self.doc.is_html_element(child, "frameset") && !self.doc.is_html_element(child, "frame") {
                        continue;
                    }
                    let Some(cell) = frameset.next_cell(&frame.style) else {
                        frame.next = None;
                        continue;
                    };
                    Some(cell)
                } else {
                    None
                };
                match self.doc.data(child) {
                    NodeData::Text(text) => {
                        self.text(child, text, &frame.style, &mut frame.out, MAX_FRAGMENTS_PER_NODE)
                    }
                    NodeData::Element(_) if self.depth >= MAX_BOX_DEPTH => self.flattened(child, &mut frame.out),
                    NodeData::Element(_) => {
                        let start = frame.out.len();
                        if let Some((nested, container)) = self.begin_element(child, frame.items, cell, &mut frame.out)
                        {
                            parents.push((frame, container, start));
                            frame = nested;
                        } else {
                            self.after_element(&frame, start);
                        }
                    }
                    _ => {}
                }
                continue;
            }

            if let Slot::Pending(summary) = frame.slot {
                frame.slot = Slot::None;
                let start = frame.out.len();
                if let Some((nested, container)) = self.begin_slot(frame.element, summary, frame.items) {
                    parents.push((frame, container, start));
                    frame = nested;
                }
                continue;
            }
            let after = if frame.frameset.is_some() || frame.style.content_visibility == ContentVisibility::Hidden {
                None
            } else if matches!(frame.slot, Slot::Inside(_)) {
                self.styles.details_content(frame.element).and_then(|c| c.after.clone())
            } else {
                self.styles.after(frame.element).cloned()
            };
            if let Some(after) = after {
                self.generated(
                    frame.element,
                    after,
                    frame.items,
                    &mut frame.generated_left,
                    &mut frame.out,
                );
            }
            self.counters.leave(self.depth);
            self.depth -= 1;
            let Some((mut parent, container, start)) = parents.pop() else {
                return self.wrap_table_parts(frame.out, frame.element, &frame.style);
            };
            if matches!(frame.slot, Slot::Inside(_)) {
                self.finish_slot(frame, container, &mut parent.out);
            } else {
                self.finish_element(frame, container, parent.items, &mut parent.out);
            }
            self.after_element(&parent, start);
            frame = parent;
        }
    }

    fn after_element(&mut self, frame: &ChildFrame, start: usize) {
        // An anonymous inline-table ends like an atomic inline.
        if frame.style.display == Display::Inline
            && frame.out.len() > start
            && frame.out.last().is_some_and(|id| {
                self.boxes[id.index()]
                    .missing_table_parent(frame.style.display)
                    .is_some()
            })
        {
            self.space = SpaceState::new(false);
        }
    }

    /// CSS 2 §17.2.1. Repair the flattened sibling list before an inline
    /// can split around its (temporarily block-level) table parts.
    fn wrap_table_parts(&mut self, mut children: Vec<BoxId>, element: NodeId, parent: &ComputedValues) -> Vec<BoxId> {
        let doc = self.doc;
        let styles = self.styles;
        let direct_child = |node: NodeId| {
            let mut cursor = doc.parent(node);
            while let Some(parent) = cursor {
                if parent == element {
                    return true;
                }
                if !styles.get(parent).is_some_and(|s| s.display == Display::Contents) {
                    return false;
                }
                cursor = doc.parent(parent);
            }
            false
        };
        for wrapper in [
            Display::TableCell,
            Display::TableRow,
            Display::TableRowGroup,
            Display::Table,
        ] {
            let wraps_row_content = wrapper == Display::TableCell && parent.display == Display::TableRow;
            let needs = |b: &LayoutBox| {
                // Splitting an inline promotes its blocks into this sibling list.
                // Only a block generated by a direct child (skipping display:contents)
                // needs an anonymous cell.
                let improper_row_child = wraps_row_content
                    && matches!(b.kind, BoxKind::Block)
                    && b.style.display != Display::TableCell
                    && !b.is_float()
                    && !b.style.position.is_absolute();
                (improper_row_child || b.missing_table_parent(parent.display) == Some(wrapper))
                    && (wrapper != Display::TableCell
                        || b.node.is_some_and(direct_child)
                        || (b.node.is_none() && b.style.content.is_some()))
            };
            if !children.iter().any(|id| needs(&self.boxes[id.index()])) {
                continue;
            }
            // §17.2.1: one anonymous cell holds a block together with the inline content beside
            // it, for neither is a proper child of the table or row.
            let shares = |b: &LayoutBox| {
                wrapper == Display::TableCell && !b.block_level && !b.is_float() && !b.style.position.is_absolute()
            };
            let mut style = anonymous_style(parent);
            let atomic = wrapper == Display::Table && parent.display == Display::Inline;
            style.display = if atomic { Display::InlineTable } else { wrapper };
            let style = Arc::new(style);
            let mut out = Vec::new();
            let mut i = 0;
            while i < children.len() {
                let beside = children[i..]
                    .iter()
                    .take_while(|id| shares(&self.boxes[id.index()]))
                    .count();
                if !children
                    .get(i + beside)
                    .is_some_and(|id| needs(&self.boxes[id.index()]))
                {
                    let end = (i + beside.max(1)).min(children.len());
                    out.extend_from_slice(&children[i..end]);
                    i = end;
                    continue;
                }
                if self.boxes.len() + self.depth >= MAX_FRAGMENTS {
                    self.truncated = true;
                    out.extend_from_slice(&children[i..]);
                    break;
                }
                let mut parts = Vec::new();
                let mut end = i;
                while let Some(id) = children.get(end) {
                    let b = &self.boxes[id.index()];
                    if needs(b) || shares(b) {
                        parts.push(*id);
                        i = end + 1;
                    } else if !matches!(&b.kind, BoxKind::Text(t) if t.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r')))
                    {
                        break;
                    }
                    // Discard whitespace only between members of this run.
                    end += 1;
                }
                // CSS Tables 3 §2.2.1. Wrap consecutive non-cell children
                // of a row together before supplying missing parents for
                // any internal table parts they contain. The new parent
                // is a cell, so this can re-enter fixup only once.
                if wraps_row_content {
                    parts = self.wrap_table_parts(parts, element, &style);
                }
                if parts.iter().any(|id| !self.boxes[id.index()].block_level) {
                    parts = self.wrap_inline_runs(parts, &style);
                }

                out.push(self.push(LayoutBox {
                    kind: if atomic { BoxKind::InlineBlock } else { BoxKind::Block },
                    node: None,
                    style: style.clone(),
                    block_level: !atomic,
                    children: parts,
                }));
            }
            children = out;
        }
        children
    }

    fn begin_children(
        &mut self,
        element: NodeId,
        style: Arc<ComputedValues>,
        inherited_items: Option<bool>,
    ) -> ChildFrame {
        // Only display:contents passes its parent's flex/grid context through.
        let items = inherited_items.unwrap_or(matches!(
            style.display,
            Display::Grid | Display::InlineGrid | Display::Flex | Display::InlineFlex
        ));
        let mut out = Vec::new();
        let entry_space = self.space;
        self.depth += 1;
        let mut generated_left = MAX_FRAGMENTS_PER_NODE;
        // css-contain-2 §4: skipped contents, including generated children, make no boxes.
        if style.content_visibility == ContentVisibility::Hidden {
            return ChildFrame {
                element,
                style,
                items,
                frameset: None,
                summary_only: false,
                slot: Slot::None,
                generated_left,
                out,
                entry_space,
                next: None,
            };
        }
        self.marker(element, &style, &mut out);
        if !(style.display == Display::Grid && self.doc.is_html_element(element, "frameset"))
            && let Some(before) = self.styles.before(element).cloned()
        {
            self.generated(element, before, items, &mut generated_left, &mut out);
        }
        let mut first = self.doc.composed_first_child(element);
        // HTML's phrasing-content rendering rules give wbr the same soft
        // wrap opportunity as U+200B, including CSS word-space transformation.
        if self.doc.is_html_element(element, "wbr") {
            generated_left -= self.word_break(element, &style, &mut out, generated_left);
        }
        // HTML §4.10.10, §15.5.15: in a select, a non-empty `label` is shown instead of
        // the option's contents, and an option group shows its label.
        if self.doc.is_html_element(element, "option")
            && self.in_select(element)
            && let Some(label) = self.doc.attr(element, "label").filter(|label| !label.is_empty())
        {
            let start = out.len();
            self.text(element, label, &style, &mut out, generated_left);
            generated_left -= out.len() - start;
            first = None;
        } else if self.doc.is_html_element(element, "optgroup") && self.in_select(element) {
            self.group_label(element, &style, &mut out);
        }
        // A successful image replacement already finished in push_leaf. Lay out
        // its fallback as ordinary text between the element's pseudo-elements.
        if style.display != Display::Contents
            && let Some(alt) = image_button_alt(self.doc, element)
        {
            let start = out.len();
            self.text(element, alt, &style, &mut out, generated_left);
            generated_left -= out.len() - start;
        }
        // HTML 15.3.13: a details shows its summary (or a default one) and, only while
        // open, the rest of its contents
        let details = self.doc.is_html_element(element, "details");
        let summary = if details {
            self.doc.details_summary(element)
        } else {
            None
        };
        let open = details && self.doc.is_open(element);
        if details && summary.is_none() && self.room() > 2 {
            self.default_summary(element, &style, open, &mut out);
        }
        // The rest goes in the `::details-content` slot, skipped while its
        // `content-visibility` is hidden (closed, by default).
        let slot = self.styles.details_content(element).filter(|_| details);
        let shown = slot.map_or(open, |c| {
            c.style.display != Display::None && c.style.content_visibility != ContentVisibility::Hidden
        });
        let summary_only = details && (!open || slot.is_some());
        ChildFrame {
            element,
            style,
            items,
            frameset: None,
            summary_only,
            slot: if slot.is_some() && shown {
                Slot::Pending(summary)
            } else {
                Slot::None
            },
            generated_left,
            out,
            entry_space,
            next: if summary_only { summary } else { first },
        }
    }

    fn in_select(&self, node: NodeId) -> bool {
        self.doc.ancestors(node).any(|a| self.doc.is_html_element(a, "select"))
    }

    /// HTML §4.10.9: an optgroup's label is its first element child when that is a
    /// `legend` (laid out with its other children), else its `label` attribute, shown in
    /// a row of its own before the group's options.
    #[inline(never)]
    fn group_label(&mut self, group: NodeId, parent: &ComputedValues, out: &mut Vec<BoxId>) {
        let mut elements = self.doc.children(group).filter(|&n| self.doc.is_element(n));
        if elements.next().is_some_and(|n| self.doc.is_html_element(n, "legend")) {
            return;
        }
        if self.room() < 2 {
            self.truncated = true;
            return;
        }
        // An empty label still takes its row.
        let label = self.doc.attr(group, "label").unwrap_or("");
        let label = if label.trim_ascii().is_empty() { "\u{a0}" } else { label };
        let style = Arc::new(anonymous_style(parent));
        self.space = SpaceState::new(true);
        self.depth += 1;
        let mut children = Vec::new();
        self.text(group, label, &style, &mut children, MAX_FRAGMENTS_PER_NODE);
        self.depth -= 1;
        self.space = SpaceState::new(true);
        out.push(self.push(LayoutBox {
            kind: BoxKind::Block,
            node: None,
            style,
            block_level: true,
            children,
        }));
    }

    /// HTML 15.3.13: the `::details-content` box of `details`, holding its children
    /// other than `summary` between the slot's own `::before` and `::after`.
    fn begin_slot(&mut self, details: NodeId, summary: Option<NodeId>, item: bool) -> Option<(ChildFrame, Container)> {
        let content = self.styles.details_content(details)?;
        let before = content.before.clone();
        let mut style = content.style.clone();
        if self.room() < 2 || self.depth >= MAX_BOX_DEPTH {
            self.truncated = true;
            return None;
        }
        if item || style.position.is_absolute() || style.float != Float::None {
            style = blockify(style, item);
        }
        self.counters.apply(self.depth, &style, crate::MAX_LAYOUT_TEXT_BYTES);
        let container = match style.display {
            Display::Contents => Container::Contents,
            Display::Inline => Container::Inline,
            display => {
                let before = self.space;
                self.space = SpaceState::new(true);
                let out_of_flow = style.position.is_absolute() || style.float != Float::None;
                Container::Block {
                    after_space: if out_of_flow {
                        before
                    } else {
                        SpaceState::new(!display.is_inline_level())
                    },
                }
            }
        };
        // A pseudo-element, not an anonymous wrapper: paint draws its own decorations.
        if style.content.is_none() && !matches!(container, Container::Contents) {
            Arc::make_mut(&mut style).content = Some(lhtml_css::properties::Content::Text("".into()));
        }
        let items = matches!(
            style.display,
            Display::Grid | Display::InlineGrid | Display::Flex | Display::InlineFlex
        );
        let entry_space = self.space;
        self.depth += 1;
        let mut out = Vec::new();
        let mut generated_left = MAX_FRAGMENTS_PER_NODE;
        if let Some(before) = before {
            self.generated(details, before, items, &mut generated_left, &mut out);
        }
        let frame = ChildFrame {
            element: details,
            style,
            items,
            frameset: None,
            summary_only: false,
            slot: Slot::Inside(summary),
            generated_left,
            out,
            entry_space,
            next: self.doc.first_child(details),
        };
        Some((frame, container))
    }

    /// The slot's boxes are anonymous: they belong to no element of the document.
    fn finish_slot(&mut self, frame: ChildFrame, container: Container, out: &mut Vec<BoxId>) {
        let start = out.len();
        let details = frame.element;
        let contents = matches!(container, Container::Contents);
        self.finish_element_box(frame, container, out);
        if !contents {
            for id in &out[start..] {
                self.boxes[id.index()].node = None;
                self.details_slots.insert(*id, details);
            }
        }
    }

    fn control_style(&mut self, node: NodeId, style: &mut Arc<ComputedValues>, editing: bool) {
        if self.doc.is_html_element(node, "audio") {
            let bar = Arc::make_mut(style);
            if bar.display == Display::Inline {
                bar.display = Display::InlineBlock;
            }
            if bar.align_content == Alignment::Normal || bar.align_content == Alignment::Stretch {
                bar.align_content = Alignment::Center;
            }
            bar.white_space = WhiteSpace::Preserve;
            bar.overflow_x = Overflow::Clip;
            bar.overflow_y = Overflow::Clip;
        }
        if editing {
            Arc::make_mut(style).text_overflow = lhtml_css::properties::TextOverflow::Clip;
        }
        // Row counts describe the content area in lines, independent of the
        // number of options or the current value. Explicit CSS heights win.
        let rows = if self.doc.is_html_element(node, "textarea") {
            Some(("rows", 2))
        } else if self.doc.is_html_element(node, "select") {
            Some((
                "size",
                if self.doc.attr(node, "multiple").is_some() {
                    4
                } else {
                    1
                },
            ))
        } else {
            None
        };
        if style.height.is_auto()
            && let Some((attr, default)) = rows
        {
            use lhtml_css::values::{ComputedLength, ComputedLengthOrAuto, clamp_length};
            let count = self
                .doc
                .attr(node, attr)
                .and_then(leading_integer)
                .filter(|n| *n > 0)
                .unwrap_or(default)
                .min(10_000);
            // A dropdown already contains one line. Leave its height auto so
            // flex sizing measures that line with the actual font metrics.
            if default == 1 && count == 1 {
                return;
            }
            // A list box's rows are its options, each a line of its font (1lh).
            let line = if attr == "size" {
                let line = style.line_unit().to_px(|| (self.metrics)(style));
                line.max(if self.styles.in_base_list(node) { 24. } else { 0. })
            } else {
                style.line_height_px()
            };
            let mut height = line * count as f32;
            if style.box_sizing == lhtml_css::properties::BoxSizing::BorderBox {
                height += crate::flow::border(style).vertical() + crate::flow::padding(style, 0.).vertical();
            }
            Arc::make_mut(style).height = ComputedLengthOrAuto::Length(ComputedLength::Px(clamp_length(height)));
        }
    }

    /// A form control's inside (§15.5): its text, a mark in its own frame. Kept out of
    /// line: the box builder recurses, and its frames add up.
    #[inline(never)]
    fn control_children(&mut self, node: NodeId, style: &Arc<ComputedValues>, content: ControlContent) -> Vec<BoxId> {
        let mut content = content;
        if content.closed_select {
            // CSS UI's appearance:none suppresses the native indicator. Its
            // width counts in both the displayed label and the option sizers
            // only when appearance uses the native presentation.
            if self.styles.appearance_none(node) {
                if content.text.is_empty() {
                    content.text.push('\u{a0}');
                }
            } else {
                content.text.push_str(" \u{25be}");
                for (_, text) in &mut content.sizers {
                    text.push_str(" \u{25be}");
                }
            }
        }
        let hidden = |n: NodeId| self.styles.get(n).is_some_and(|s| s.display == Display::None);
        content.sizers.retain(|(n, _)| !hidden(*n));
        if !content.lines.is_empty() && content.lines.iter().any(|&n| hidden(n)) {
            let shown: Vec<&str> = content
                .text
                .split('\n')
                .zip(&content.lines)
                .filter(|(_, n)| !hidden(**n))
                .map(|(line, _)| line)
                .collect();
            content.text = if shown.is_empty() {
                "\u{a0}".to_owned()
            } else {
                shown.join("\n")
            };
        }
        let mut text_style = style.clone();
        // HTML §15.5.16 and CSS Writing Modes §3: textarea lines progress
        // from block-start in the field's writing mode, including when the
        // content box is empty and only end padding is visible. Single-line
        // widgets still draw their values in horizontal rows.
        if text_style.writing_mode != WritingMode::HorizontalTb && !self.doc.is_html_element(node, "textarea") {
            Arc::make_mut(&mut text_style).writing_mode = WritingMode::HorizontalTb;
        }
        if let Some(color) = content.color {
            // Only text fields and textareas supply a placeholder foreground.
            // Other controls use this override for their own paint (e.g. a swatch).
            Arc::make_mut(&mut text_style).color = if content.one_line || content.preserves_spaces {
                self.styles.placeholder_color(node).unwrap_or(color)
            } else {
                color
            };
        }
        if content.one_line
            && text_style.line_height != ComputedLineHeight::Normal
            && text_style.line_height_px() < text_style.font_size * 1.2
        {
            Arc::make_mut(&mut text_style).line_height = ComputedLineHeight::Normal;
        }
        if content.preserves_spaces && collapses_spaces(text_style.white_space) {
            Arc::make_mut(&mut text_style).white_space = WhiteSpace::Preserve;
        }
        self.space = SpaceState::new(true);
        let mut children = Vec::new();
        self.depth += 1;
        // Sizers first: of no height, they leave the shown text on the first line and
        // the box's baseline (its last line's) on it.
        if !content.sizers.is_empty() {
            let sizer = sizer_style(&text_style);
            let mut hidden = text_style.clone();
            Arc::make_mut(&mut hidden).visibility = lhtml_css::properties::Visibility::Hidden;
            for (_, text) in &content.sizers {
                let mut inside = Vec::new();
                self.space = SpaceState::new(true);
                self.text(node, text, &hidden, &mut inside, MAX_FRAGMENTS_PER_NODE);
                let inside = self.wrap_inline_runs(inside, &sizer);
                children.push(self.push(LayoutBox {
                    kind: BoxKind::Block,
                    node: None,
                    style: sizer.clone(),
                    block_level: true,
                    children: inside,
                }));
            }
        }
        self.space = SpaceState::new(true);
        if let Some((image, gap)) = content.icon {
            if self.room() == 0 {
                self.truncated = true;
                self.depth -= 1;
                return children;
            }
            let mut icon = anonymous_style(&text_style);
            icon.display = Display::InlineBlock;
            icon.vertical_align = lhtml_css::properties::VerticalAlign::Middle;
            let margin = ComputedLengthOrAuto::Length(ComputedLength::Px(gap));
            match icon.direction {
                Direction::Ltr => icon.margin_right = margin,
                Direction::Rtl => icon.margin_left = margin,
            }
            icon.finish();
            children.push(self.push(LayoutBox {
                kind: BoxKind::Replaced(ReplacedContent::Image(Some(image))),
                node: None,
                style: Arc::new(icon),
                block_level: false,
                children: Vec::new(),
            }));
            self.space = SpaceState::new(false);
        }
        if let Some(mark) = content.mark {
            let frame = mark_frame(&text_style, mark, self.doc.attr(node, "switch").is_some());
            if !matches!(style.width, ComputedLengthOrAuto::Length(ComputedLength::Px(_))) {
                // the frame is a share of the width: it has none to give of its own
                let mut natural = sizer_style(&text_style);
                Arc::make_mut(&mut natural).width = ComputedLengthOrAuto::Length(ComputedLength::Px(13.));
                children.push(self.push(LayoutBox {
                    kind: BoxKind::Block,
                    node: None,
                    style: natural,
                    block_level: true,
                    children: Vec::new(),
                }));
            }
            let mut inside = Vec::new();
            let mark_style = Arc::make_mut(&mut text_style);
            (mark_style.font_size, mark_style.line_height) = (frame.font_size, frame.line_height);
            self.text(node, &content.text, &text_style, &mut inside, MAX_FRAGMENTS_PER_NODE);
            let inside = self.wrap_inline_runs(inside, &frame);
            children.push(self.push(LayoutBox {
                kind: BoxKind::InlineBlock,
                node: None,
                style: frame,
                block_level: false,
                children: inside,
            }));
        } else if self.doc.is_html_element(node, "input")
            && self
                .doc
                .attr(node, "type")
                .is_some_and(|ty| ty.eq_ignore_ascii_case("range"))
            && let Some((before, after)) = content.text.split_once('\u{25cf}')
        {
            // HTML's Range state lets the UA mark datalist suggestions on
            // the track. Give ticks their own contrast so they remain visible
            // even when the font uses the same fallback shape for both glyphs.
            let mut track = text_style.clone();
            Arc::make_mut(&mut track).color.a /= 2;
            let mut tick = text_style.clone();
            Arc::make_mut(&mut tick).color.a -= text_style.color.a / 4;
            for (part, style) in [(before, &track), ("\u{25cf}", &text_style), (after, &track)] {
                for segment in part.split_inclusive('\u{252c}') {
                    if let Some(track_cells) = segment.strip_suffix('\u{252c}') {
                        self.text(node, track_cells, &track, &mut children, MAX_FRAGMENTS_PER_NODE);
                        self.text(node, "\u{252c}", &tick, &mut children, MAX_FRAGMENTS_PER_NODE);
                    } else {
                        self.text(node, segment, style, &mut children, MAX_FRAGMENTS_PER_NODE);
                    }
                }
            }
        } else {
            self.text(node, &content.text, &text_style, &mut children, MAX_FRAGMENTS_PER_NODE);
        }
        self.depth -= 1;
        children
    }

    // HTML §4.10.17: selectedcontent holds a copy of the selected option's
    // children. When it alone supplies the button label, its inherited
    // text style applies to the live value, never to the picker icon or
    // to a button's surrounding text.
    fn selected_label_style(&self, node: NodeId) -> Option<&Arc<ComputedValues>> {
        let button = self.doc.children(node).find(|&n| self.doc.is_element(n))?;
        if !self.doc.is_html_element(button, "button") {
            return None;
        }
        let mut contents = self
            .doc
            .children(button)
            .filter(|&n| self.doc.is_element(n) || self.doc.text(n).is_some_and(|s| !s.trim_ascii().is_empty()));
        let label = contents.next()?;
        if contents.next().is_some() || !self.doc.is_html_element(label, "selectedcontent") {
            return None;
        }
        self.styles.get(label)
    }

    fn base_select_children(
        &mut self,
        node: NodeId,
        style: &Arc<ComputedValues>,
        content: ControlContent,
    ) -> Vec<BoxId> {
        let items = matches!(
            style.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        );
        let mut children = Vec::new();
        let mut pieces_left = MAX_FRAGMENTS_PER_NODE;
        self.space = SpaceState::new(true);
        self.depth += 1;
        if let Some(before) = self.styles.before(node).cloned() {
            self.generated(node, before, items, &mut pieces_left, &mut children);
        }
        let start = children.len();
        let label = self.selected_label_style(node).unwrap_or(style).clone();
        self.text(node, &content.text, &label, &mut children, pieces_left);
        pieces_left -= children.len() - start;
        for pseudo in [self.styles.after(node), self.styles.picker_icon(node)]
            .into_iter()
            .flatten()
        {
            self.generated(node, pseudo.clone(), items, &mut pieces_left, &mut children);
        }
        self.counters.leave(self.depth);
        self.depth -= 1;
        children
    }

    /// A list item's marker (CSS Lists 3, 3; HTML 15.3.13): the disclosure marker of a
    /// `summary`, or the marker text of a list item from its `list-style-type` and ordinal.
    /// An `inside` marker is the first inline text; an `outside` one is an out-of-flow block
    /// before the content, so it takes no inline space.
    fn marker(&mut self, owner: NodeId, style: &Arc<ComputedValues>, out: &mut Vec<BoxId>) {
        if style.display != Display::ListItem || self.doc.is_html_element(owner, "fieldset") {
            return;
        }

        let image = style
            .list_style_image
            .as_ref()
            .and_then(|(slots, density)| self.css_images(slots, *density, style));
        let disclosure = is_disclosure(style.list_style_type);
        let ordinal = if disclosure { 1 } else { self.list_ordinal(owner) };
        let ordinal = self.counters.list_item().unwrap_or(ordinal);
        let mut text = crate::marker::marker_text(style.list_style_type, ordinal);
        if image.is_none() && text.is_empty() {
            return;
        }
        let inside = disclosure || style.list_style_position == ListStylePosition::Inside;
        if self.room() == 0 {
            self.truncated = true;
            return;
        }
        // A marker inherits text properties, never the item's box decorations or sizing.
        if inside && image.is_none() {
            // Inside markers share the line's whitespace processing. Outside
            // markers get their gap from positioning instead.
            text.push(' ');
            self.text(owner, &text, style, out, MAX_FRAGMENTS_PER_NODE);
            return;
        }
        let mut s = anonymous_style(style);
        s.text_indent = ComputedValues::initial().text_indent;
        // A bullet is a single symbol with no inter-character spacing.
        if text.chars().count() == 1 {
            s.letter_spacing = 0.;
        }
        if !inside {
            s.position = Position::Absolute;
        }
        s.finish();
        let marker_style = Arc::new(s);
        if let Some(image) = image {
            out.push(self.push(LayoutBox {
                kind: BoxKind::Replaced(ReplacedContent::Image(Some(image))),
                node: None,
                style: marker_style,
                block_level: !inside,
                children: Vec::new(),
            }));
            if inside {
                self.space = SpaceState::new(false);
                self.text(owner, " ", style, out, MAX_FRAGMENTS_PER_NODE);
            }
        } else {
            let before = self.space;
            self.space = SpaceState::new(true);
            let mut children = Vec::new();
            self.depth += 1; // reserve the marker wrapper
            self.text(owner, &text, &marker_style, &mut children, MAX_FRAGMENTS_PER_NODE);
            self.depth -= 1;
            self.space = before;
            out.push(self.push(LayoutBox {
                kind: BoxKind::Block,
                node: None,
                style: marker_style,
                block_level: true,
                children,
            }));
        }
    }

    /// Whether list items inside `node` count from it: a list with a box, whose own
    /// `counter-reset: list-item` no other `counter-reset` of the page replaces.
    fn owns_items(&self, node: NodeId) -> bool {
        ["ol", "ul", "menu"]
            .iter()
            .any(|tag| self.doc.is_html_element(node, tag))
            && self.styles.get(node).is_some_and(|s| {
                let reset = &s.counter_reset;
                s.display != Display::Contents
                    && (reset.is_empty() || reset.iter().any(|counter| counter.name == "list-item"))
            })
    }

    /// How many items a list numbers, those of lists inside it left out.
    fn owned_items(&self, list: NodeId) -> i32 {
        let mut count = 0i32;
        let mut inside: Vec<NodeId> = self.doc.children(list).collect();
        while let Some(node) = inside.pop() {
            let Some(style) = self.styles.get(node).filter(|s| s.display != Display::None) else {
                continue;
            };
            if style.display == Display::ListItem && !is_disclosure(style.list_style_type) {
                count = count.saturating_add(1);
            }
            if !self.owns_items(node) {
                inside.extend(self.doc.children(node));
            }
        }
        count
    }

    /// HTML list ownership follows the nearest list with a box, even across
    /// intervening non-list wrappers. Otherwise use the nearest box parent.
    fn list_ordinal(&mut self, element: NodeId) -> i32 {
        let boxed = |&n: &NodeId| self.styles.get(n).is_some_and(|s| s.display != Display::Contents);
        let list = self.doc.ancestors(element).find(|&n| self.owns_items(n));
        let Some(owner) = list.or_else(|| self.doc.ancestors(element).find(boxed)) else {
            return 1;
        };
        let ordered = list.is_some() && self.doc.is_html_element(owner, "ol");
        let reversed = ordered && self.doc.attr(owner, "reversed").is_some();
        if !self.list_ordinals.contains_key(&owner) {
            let start = ordered.then(|| self.doc.attr(owner, "start")).flatten();
            let start = start.and_then(|v| v.trim().parse().ok());
            let first = start.unwrap_or_else(|| if reversed { self.owned_items(owner) } else { 1 });
            self.list_ordinals.insert(owner, first);
        }
        let next = self.list_ordinals.get_mut(&owner).unwrap();
        let ordinal = self
            .doc
            .is_html_element(element, "li")
            .then(|| self.doc.attr(element, "value"))
            .flatten()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(*next);
        *next = ordinal.saturating_add(if reversed { -1 } else { 1 });
        ordinal
    }

    /// The summary a details without one shows (HTML 15.3.13): "Details", with its marker.
    fn default_summary(&mut self, details: NodeId, parent: &Arc<ComputedValues>, open: bool, out: &mut Vec<BoxId>) {
        let mut style = anonymous_style(parent);
        style.display = Display::ListItem;
        style.list_style_type = if open {
            ListStyleType::DisclosureOpen
        } else {
            ListStyleType::DisclosureClosed
        };
        let style = Arc::new(style);
        self.space = SpaceState::new(true);
        self.depth += 1;
        let mut children = Vec::new();
        self.marker(details, &style, &mut children);
        self.text(details, "Details", &style, &mut children, MAX_FRAGMENTS_PER_NODE);
        self.depth -= 1;
        let children = self.wrap_inline_runs(children, &style);
        self.space = SpaceState::new(true);
        out.push(self.push(LayoutBox {
            kind: BoxKind::Block,
            node: None,
            style,
            block_level: true,
            children,
        }));
    }

    fn generated_text(
        &mut self,
        owner: NodeId,
        items: &[lhtml_css::properties::ContentItem],
        style: &ComputedValues,
        out: &mut String,
    ) {
        use lhtml_css::properties::ContentItem::*;
        for item in items {
            let remaining = self.text_left - out.len();
            let text: &str = match item {
                Text(text) => text,
                Attr(name, fallback) => {
                    let Some(element) = self.doc.element(owner) else {
                        continue;
                    };
                    if self.doc.content_type() == "text/html" && element.name.ns == lhtml_dom::Namespace::Html {
                        element.attr(&name.to_ascii_lowercase())
                    } else {
                        element.attr(name)
                    }
                    .or(fallback.as_deref())
                    .unwrap_or("")
                }
                Counter(expr) => {
                    out.push_str(&self.counters.render(expr, remaining));
                    continue;
                }
                OpenQuote | CloseQuote | NoOpenQuote | NoCloseQuote => {
                    let depth = self.quote_depth.get_or_insert(0);
                    let Some(text) = lhtml_css::counters::quote_text(depth, item, &style.quotes) else {
                        continue;
                    };
                    text
                }
            };
            if text.len() > remaining {
                let mut end = remaining;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                out.push_str(&text[..end]);
                self.truncated = true;
                break;
            }
            out.push_str(text);
        }
    }

    /// CSS 2.2 §12.1. A generated pseudo-element is a child in the box tree only.
    /// Keep static text in the ordinary whitespace, shaping and layout paths.
    fn generated(
        &mut self,
        owner: NodeId,
        style: Arc<ComputedValues>,
        item: bool,
        pieces_left: &mut usize,
        out: &mut Vec<BoxId>,
    ) {
        let style = if item || style.position.is_absolute() || style.float != Float::None {
            blockify(style, item)
        } else {
            style
        };
        use lhtml_css::properties::Content;
        if style.display == Display::None {
            return;
        }
        let Some(content) = &style.content else { return };
        self.counters.apply(self.depth, &style, crate::MAX_LAYOUT_TEXT_BYTES);
        let mut rendered = String::new();
        let mut images = Vec::new();
        let text: &str = match content {
            Content::Text(text) => text,
            Content::Items(items) => {
                let mut start = 0;
                for (at, slots, density) in self.styles.content_images(items) {
                    self.generated_text(owner, &items[start..at], &style, &mut rendered);
                    images.push((rendered.len(), slots, density));
                    start = at;
                }
                self.generated_text(owner, &items[start..], &style, &mut rendered);
                &rendered
            }
            Content::Image((slots, density)) => {
                images.push((0, slots.clone(), *density));
                ""
            }
        };
        // A generated image is an anonymous inline inside the pseudo-element.
        // An unavailable resource leaves the wrapper and its counter effects intact.
        let emit = |builder: &mut Self, out: &mut Vec<BoxId>, limit: usize| {
            let end = out.len() + limit;
            let mut start = 0;
            for (at, slots, density) in images {
                if start < at {
                    builder.text(owner, &text[start..at], &style, out, end - out.len());
                }
                start = at;
                if out.len() == end || builder.room() == 0 {
                    builder.truncated = true;
                    return;
                } else if let Some(image) = builder.css_images(&slots, density, &style) {
                    let mut inline = anonymous_style(&style);
                    inline.display = Display::Inline;
                    out.push(builder.push(LayoutBox {
                        kind: BoxKind::Replaced(ReplacedContent::Image(Some(image))),
                        node: None,
                        style: Arc::new(inline),
                        block_level: false,
                        children: Vec::new(),
                    }));
                    builder.space = SpaceState::new(false);
                }
            }
            if start < text.len() {
                builder.text(owner, &text[start..], &style, out, end - out.len());
            }
        };
        if style.display == Display::Contents {
            let start = out.len();
            let remaining = self.text_left.saturating_sub(text.len());
            emit(self, out, *pieces_left);
            *pieces_left -= out.len() - start;
            self.text_left = remaining;
            return;
        }
        let out_of_flow = style.position.is_absolute() || style.float != Float::None;
        let before = self.space;
        let kind = match style.display {
            Display::None | Display::TableColumn | Display::TableColumnGroup => return,
            _ if out_of_flow || item => BoxKind::Block,
            Display::Inline => BoxKind::Inline,
            d if d.is_inline_level() => BoxKind::InlineBlock,
            _ => BoxKind::Block,
        };
        if self.depth >= MAX_BOX_DEPTH || self.room() == 0 || *pieces_left == 0 {
            self.truncated = true;
            return;
        }
        let atomic = kind != BoxKind::Inline;
        let trim = style.white_space_trim;
        if trim.before && !out_of_flow && kind != BoxKind::Block && trims_white_space(&style) {
            self.discard_before();
        }
        if atomic {
            self.space = SpaceState::new(true);
        }
        // Reserve the wrapper while building its children. Charge repeated
        // matches even for source bytes that collapse to no visible text.
        self.depth += 1;
        *pieces_left -= 1;
        let remaining = self.text_left.saturating_sub(text.len());
        let mut children = Vec::new();
        if style.display == Display::ListItem && *pieces_left > 0 {
            self.marker(owner, &style, &mut children);
        }
        let remaining_pieces = pieces_left.saturating_sub(children.len());
        emit(self, &mut children, remaining_pieces);
        self.text_left = remaining;
        *pieces_left = pieces_left.saturating_sub(children.len());
        // A generated container has the same anonymous items as an element.
        let children = if atomic {
            self.wrap_inline_runs(children, &style)
        } else {
            children
        };
        self.depth -= 1;
        if atomic {
            self.space = if out_of_flow {
                before
            } else {
                SpaceState::new(kind == BoxKind::Block)
            };
        }
        let trims = trim.after && !out_of_flow && kind != BoxKind::Block && trims_white_space(&style);
        out.push(self.push(LayoutBox {
            block_level: kind == BoxKind::Block,
            kind,
            node: None,
            style,
            children,
        }));
        if trims {
            self.space.after_space = true;
            self.space.separator = None;
        }
    }

    /// css-text-4 §4.2 `discard-before`: drop the collapsible space that ends the
    /// text before the box. Only a space still pending at the end of the inline
    /// content is tracked, so an intervening atomic inline protects it.
    fn discard_before(&mut self) {
        self.space.discard_separator(&mut self.boxes);
    }

    /// The box's text, line breaks and atomic inlines in order, looking through
    /// nested inline boxes.
    fn inline_leaves(&self, children: &[BoxId], leaves: &mut Vec<BoxId>) {
        for &id in children {
            let b = &self.boxes[id.index()];
            match b.kind {
                BoxKind::Inline | BoxKind::InlinePart { .. } if !b.block_level => {
                    self.inline_leaves(&b.children, leaves)
                }
                _ => leaves.push(id),
            }
        }
    }

    /// css-text-4 §4.2 `discard-inner`. An inline box loses all white space at
    /// the start and end of its content, preserved or not. A block container
    /// loses it up to and including the last segment break before its first
    /// content, and from the first segment break after its last content.
    /// Returns whether any content remains.
    fn discard_inner(&mut self, children: &[BoxId], block: bool) -> bool {
        const WS: [char; 4] = [' ', '\t', '\n', '\r'];
        let mut leaves = Vec::new();
        self.inline_leaves(children, &mut leaves);
        // None: content, Some(true): a preserved segment break, Some(false): other white space.
        let class = |b: &LayoutBox, doc: &Document| match &b.kind {
            BoxKind::Text(t) if t.chars().all(|c| WS.contains(&c)) => Some(false),
            BoxKind::LineBreak if !b.node.is_some_and(|n| doc.is_html_element(n, "br")) => Some(true),
            _ => None,
        };
        let classes: Vec<_> = leaves
            .iter()
            .map(|id| class(&self.boxes[id.index()], self.doc))
            .collect();
        let first = classes.iter().position(Option::is_none);
        let last = classes.iter().rposition(Option::is_none);
        let (cut_start, cut_end) = match (first, last) {
            (Some(f), Some(l)) if block => (
                classes[..f].iter().rposition(|c| *c == Some(true)).map_or(0, |i| i + 1),
                classes[l..]
                    .iter()
                    .position(|c| *c == Some(true))
                    .map_or(leaves.len(), |i| l + i),
            ),
            (Some(f), Some(l)) => (f, l + 1),
            _ => (leaves.len(), leaves.len()),
        };
        for (i, id) in leaves.iter().enumerate() {
            if i < cut_start || i >= cut_end {
                self.boxes[id.index()].kind = BoxKind::Text(String::new());
            }
        }
        let (Some(f), Some(l)) = (first, last) else {
            return false;
        };
        if !block {
            if let BoxKind::Text(t) = &mut self.boxes[leaves[f].index()].kind {
                *t = t.trim_start_matches(WS).to_owned();
            }
            if let BoxKind::Text(t) = &mut self.boxes[leaves[l].index()].kind {
                t.truncate(t.trim_end_matches(WS).len());
            }
        }
        true
    }

    /// Past [`MAX_BOX_DEPTH`]: an element's subtree in tree order, with a stack rather than
    /// recursion, its text, line breaks and images added inline where the element would
    /// have been, and no boxes for the elements themselves (`display: none` still hides).
    fn flattened(&mut self, element: NodeId, out: &mut Vec<BoxId>) {
        let mut stack = vec![element];
        while let Some(node) = stack.pop() {
            if self.room() == 0 {
                self.truncated = true;
                break;
            }
            match self.doc.data(node) {
                NodeData::Text(text) => {
                    let Some(style) = self.doc.parent(node).and_then(|p| self.styles.get(p)).cloned() else {
                        continue;
                    };
                    self.text(node, text, &style, out, MAX_FRAGMENTS_PER_NODE);
                }
                NodeData::Element(_) => {
                    let Some(style) = self.styles.get(node).cloned() else {
                        continue;
                    };
                    if style.display == Display::None {
                        continue;
                    }
                    if self.doc.is_html_element(node, "wbr") {
                        self.word_break(node, &style, out, MAX_FRAGMENTS_PER_NODE);
                        continue;
                    }
                    let kind = if self.doc.is_html_element(node, "br") {
                        self.space = SpaceState::new(true);
                        BoxKind::LineBreak
                    } else if let Some(image) = self.replacement(node, &style) {
                        if style.float == Float::None && !style.position.is_absolute() {
                            self.space = SpaceState::new(false);
                        }
                        image
                    } else {
                        let start = stack.len();
                        stack.extend(self.doc.children(node));
                        stack[start..].reverse();
                        continue;
                    };
                    let floated = matches!(kind, BoxKind::Replaced(_))
                        && style.float != Float::None
                        && !style.position.is_absolute();
                    out.push(self.push(LayoutBox {
                        kind,
                        node: Some(node),
                        style,
                        block_level: floated,
                        children: Vec::new(),
                    }));
                }
                _ => {}
            }
        }
    }

    fn word_break(&mut self, node: NodeId, style: &Arc<ComputedValues>, out: &mut Vec<BoxId>, limit: usize) -> usize {
        let start = out.len();
        self.text(node, "\u{200b}", style, out, limit);
        if style.word_space_transform().separator.is_none() {
            // The opportunity supplies no document text in the reading order.
            for id in &out[start..] {
                self.boxes[id.index()].node = None;
            }
        }
        out.len() - start
    }

    fn text(&mut self, node: NodeId, text: &str, style: &Arc<ComputedValues>, out: &mut Vec<BoxId>, limit: usize) {
        let mut end = text.len().min(self.text_left);
        if end < text.len() {
            self.truncated = true;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
        }
        let limit = self.room().min(limit);
        let text = &text[..end];
        // Let the existing cross-node collapse state handle ordinary spaces
        // before full-width conversion makes them indistinguishable from U+3000.
        // Preserved and ideographic spaces need both neighbors (see below).
        let expanded;
        let text = if text.contains('\u{200b}')
            && let Some(separator) = style.word_space_transform().separator
        {
            if separator == ' ' && collapses_spaces(style.white_space) {
                expanded = text.replace('\u{200b}', " ");
                &expanded
            } else {
                self.has_word_separators = true;
                text
            }
        } else {
            text
        };
        let word_start = self.space.after_space || self.space.word_start;
        self.space.word_start = case::starts_word(text, word_start);
        let transformed = case::transform_case(text, style, word_start);
        for piece in process_white_space(
            &transformed,
            style.white_space,
            &mut self.space,
            &mut self.boxes,
            limit,
            &mut self.truncated,
        ) {
            let kind = match piece {
                Piece::Text(t) => {
                    let separator = collapses_spaces(style.white_space)
                        && (self.space.after_space || self.space.pending_break)
                        && t.trim_end_matches(ignores_for_break).ends_with(' ');
                    // Width conversion follows whitespace collapsing and case conversion.
                    let mut t = if style.text_transform.full_width || style.text_transform.full_size_kana {
                        t.chars()
                            .map(|mut c| {
                                if style.text_transform.full_width {
                                    c = full_width(c);
                                }
                                if style.text_transform.full_size_kana {
                                    c = full_size_kana(c);
                                }
                                c
                            })
                            .collect()
                    } else {
                        t
                    };
                    if t.len() > self.text_left {
                        self.truncated = true;
                        let mut end = self.text_left;
                        while !t.is_char_boundary(end) {
                            end -= 1;
                        }
                        t.truncate(end);
                    }
                    let spare = self.text_left - t.len();
                    hyphenation::explicit_hyphens(&mut t, style, spare);
                    if separator {
                        let space = if style.text_transform.full_width {
                            '\u{3000}'
                        } else {
                            ' '
                        };
                        self.space.separator = t
                            .trim_end_matches(ignores_for_break)
                            .strip_suffix(space)
                            .map(|prefix| (BoxId(self.boxes.len() as u32), prefix.len()));
                    }
                    self.has_auto_hyphens |= hyphenation::enabled(style);
                    self.text_left -= t.len();
                    BoxKind::Text(t)
                }
                Piece::Break => BoxKind::LineBreak,
            };
            out.push(self.push(LayoutBox {
                kind,
                node: Some(node),
                style: style.clone(),
                block_level: false,
                children: Vec::new(),
            }));
        }
    }

    fn css_images(&self, slots: &[usize], density: f32, style: &ComputedValues) -> Option<ImageInfo> {
        slots.iter().find_map(|&slot| self.css_image(slot, density, style))
    }

    fn css_image(&self, slot: usize, density: f32, style: &ComputedValues) -> Option<ImageInfo> {
        let mut img = self.images.marker_image(slot)?.oriented(style);
        img.width /= density;
        img.height /= density;
        (img.width.is_finite() && img.height.is_finite()).then_some(img)
    }

    fn replacement(&self, node: NodeId, style: &ComputedValues) -> Option<BoxKind> {
        if let Some(lhtml_css::properties::Content::Image((slots, density))) = &style.content
            && let Some(image) = self.css_images(slots, *density, style)
        {
            return Some(BoxKind::Replaced(ReplacedContent::Image(Some(image))));
        }
        if self.doc.is_html_element(node, "img") {
            Some(BoxKind::Replaced(ReplacedContent::Image(
                self.images.image(node).map(|image| image.oriented(style)),
            )))
        } else if self.doc.is_html_element(node, "input") {
            // Only image buttons have an image request. Preserve the normal
            // control fallback when that request hasn't succeeded.
            self.images
                .image(node)
                .map(|image| BoxKind::Replaced(ReplacedContent::Image(Some(image.oriented(style)))))
        } else if self.doc.is_html_element(node, "canvas") {
            let dimension =
                |name, fallback| self.doc.attr(node, name).and_then(leading_integer).unwrap_or(fallback) as f32;
            Some(BoxKind::Replaced(ReplacedContent::Canvas {
                width: dimension("width", 300),
                height: dimension("height", 150),
            }))
        } else if self.doc.is_html_element(node, "iframe") || self.doc.is_html_element(node, "frame") {
            Some(BoxKind::Replaced(ReplacedContent::Iframe { zoom: 1. }))
        } else if self
            .doc
            .element(node)
            .is_some_and(|e| e.name.ns == lhtml_dom::Namespace::Svg && e.name.local == "svg")
        {
            self.images
                .image(node)
                .map(|image| BoxKind::Replaced(ReplacedContent::Image(Some(image))))
        } else if ["object", "embed", "video"]
            .into_iter()
            .any(|tag| self.doc.is_html_element(node, tag))
        {
            let video = self.doc.is_html_element(node, "video");
            if let Some(mut image) = self.images.image(node) {
                image.embedded_svg = image.svg.is_some() && !video;
                Some(BoxKind::Replaced(ReplacedContent::Image(Some(image.oriented(style)))))
            } else {
                // A posterless video shares the iframe's 300x150 default object size.
                video.then_some(BoxKind::Replaced(ReplacedContent::Iframe { zoom: 1. }))
            }
        } else {
            None
        }
    }

    /// Image button alt text participates in normal flow. Without a label
    /// the widget still supplies its default submit caption.
    fn widget(&self, node: NodeId) -> Option<ControlContent> {
        // HTML §15.4, embedded content: audio with controls represents
        // the UA's playback interface, replacing its fallback children.
        // Show the idle play control and elapsed time on our static surface.
        if self.doc.is_html_element(node, "audio") && self.doc.attr(node, "controls").is_some() {
            return Some(ControlContent {
                text: "▶ 0:00".into(),
                ..Default::default()
            });
        }
        if image_button_alt(self.doc, node).is_some() {
            return None;
        }
        self.images
            .control(node)
            .filter(|content| content.mark.is_none() || !self.styles.appearance_none(node))
    }

    /// `line-clamp` applies to block containers' own lines (css-overflow-4 §4): a form
    /// control's inside and a fieldset's (anonymous content box, HTML §15.3.13) are not
    /// that element's lines, so the clamp has no effect there. A button's value is, and a
    /// list box is a block container of its options (§15.5.15).
    fn unclamped(&self, node: NodeId, style: Arc<ComputedValues>) -> Arc<ComputedValues> {
        if style.max_lines.count.is_none() && !crate::flow::auto_clamp(&style) {
            return style;
        }
        let control = self.doc.is_html_element(node, "fieldset")
            || (!style.button_layout && self.widget(node).is_some_and(|w| !w.list_box));
        if !control {
            return style;
        }
        let mut style = style;
        let s = Arc::make_mut(&mut style);
        s.max_lines = Default::default();
        s.clamp_continue = lhtml_css::properties::ClampContinue::Auto;
        style
    }

    // Keep lane resolution temporaries off the recursive element stack.
    fn resolve_grid_layout(style: Arc<ComputedValues>) -> Arc<ComputedValues> {
        let mut style = style;
        let rows = style.lanes_are_rows();
        // CSS Grid 2 §9.1: a grid forced to establish an independent formatting
        // context by containment uses a standalone track list in each subgrid axis.
        if (style.contain.any || style.container_type != 0) && (style.grid_columns.subgrid || style.grid_rows.subgrid) {
            let s = Arc::make_mut(&mut style);
            for tracks in [&mut s.grid_columns, &mut s.grid_rows] {
                if tracks.subgrid {
                    *tracks = Default::default();
                }
            }
        }
        if matches!(style.display, Display::GridLanes | Display::InlineGridLanes) {
            let s = Arc::make_mut(&mut style);
            let inline = s.display == Display::InlineGridLanes;
            // CSS Grid 3 sections 4.3 and 4.4: dense placement reuses
            // compatible skipped space. Retain grid-auto-flow: dense
            // for the earlier syntax.
            s.grid_flow.dense |= s.grid_lanes_dense;
            use lhtml_css::properties::Alignment;
            let across = if rows { &mut s.align_items } else { &mut s.justify_items };
            if *across == Alignment::Normal {
                *across = Alignment::Stretch;
            }
            // Only the grid axis establishes tracks. The other axis is
            // a continuous stack even if both templates were specified.
            if rows {
                s.grid_columns = Default::default();
                s.grid_auto_columns = Default::default();
            } else {
                s.grid_rows = Default::default();
                s.grid_auto_rows = Default::default();
            }
            s.grid_flow.column = rows;
            s.grid_flow.lanes = true;
            // CSS Grid 3 sections 2 and 3.2: subgrids share the grid
            // axis. Neither their names nor their baseline alignment
            // changes the outer display of the lanes container.
            s.display = if inline { Display::InlineGrid } else { Display::Grid };
        }
        style
    }

    fn push_leaf(&mut self, node: NodeId, item: bool, style: &Arc<ComputedValues>, out: &mut Vec<BoxId>) -> bool {
        let out_of_flow = style.position.is_absolute() || style.float != Float::None;
        let before = self.space;
        let inline_level = style.display.is_inline_level();
        // The default break acts as generated content. When an author supplies
        // ::before, walk the pseudo-elements in order like other inline content.
        if self.doc.is_html_element(node, "br")
            && !self
                .styles
                .before(node)
                .is_some_and(|s| s.display != Display::None && s.content.is_some())
        {
            self.space = SpaceState::new(true);
            out.push(self.push(LayoutBox {
                kind: BoxKind::LineBreak,
                node: Some(node),
                style: style.clone(),
                block_level: item,
                children: Vec::new(),
            }));
            // The default break still precedes ::after. Its resets are local
            // to this child level, while inherited increments survive.
            if let Some(after) = self.styles.after(node).cloned() {
                self.depth += 1;
                let mut pieces_left = MAX_FRAGMENTS_PER_NODE;
                self.generated(node, after, false, &mut pieces_left, out);
                self.counters.leave(self.depth);
                self.depth -= 1;
            }
            return true;
        }
        if let Some(mut kind) = self.replacement(node, style) {
            let mut children = Vec::new();
            let mut style = style.clone();
            // css-display-3 §2.4: a replaced element cannot be a part of a table. It is inline.
            let table_part = !out_of_flow
                && matches!(
                    style.display,
                    Display::TableCaption
                        | Display::TableCell
                        | Display::TableColumn
                        | Display::TableColumnGroup
                        | Display::TableFooterGroup
                        | Display::TableHeaderGroup
                        | Display::TableRow
                        | Display::TableRowGroup
                );
            if table_part {
                Arc::make_mut(&mut style).display = Display::Inline;
            }
            let inline_level = inline_level || table_part;
            if style.aspect_ratio.is_none() && self.doc.is_html_element(node, "video") {
                let dimension = |name| self.doc.attr(node, name)?.trim().parse::<u32>().ok();
                if let (Some(w), Some(h)) = (dimension("width"), dimension("height"))
                    && w > 0
                    && h > 0
                {
                    Arc::make_mut(&mut style).aspect_ratio = Some(lhtml_css::properties::PreferredRatio {
                        ratio: w as f32 / h as f32,
                        auto: true,
                    });
                }
            }
            // A broken HTML image with alternative text still has visible content.
            // Keep its own sizing and decorations around the fallback text.
            if matches!(kind, BoxKind::Replaced(ReplacedContent::Image(None)))
                && self.doc.is_html_element(node, "img")
                && let Some(alt) = self.doc.attr(node, "alt").filter(|alt| !alt.is_empty())
            {
                self.space = SpaceState::new(true);
                self.text(node, alt, &style, &mut children, MAX_FRAGMENTS_PER_NODE);
                children = self.wrap_inline_runs(children, &style);
                kind = if inline_level {
                    BoxKind::InlineBlock
                } else {
                    BoxKind::Block
                };
            }
            self.space = if out_of_flow {
                before
            } else {
                SpaceState::new(!inline_level)
            };
            out.push(self.push(LayoutBox {
                kind,
                node: Some(node),
                style,
                block_level: !inline_level,
                children,
            }));
            return true;
        }
        if self.doc.is_html_element(node, "meter") {
            let mut children = Vec::new();
            if !self.styles.appearance_none(node) && self.room() >= 2 {
                children.push(self.push(LayoutBox {
                    kind: BoxKind::Block,
                    node: None,
                    style: Arc::new(meter_fill(self.doc, node, style)),
                    block_level: true,
                    children: Vec::new(),
                }));
            }
            if !out_of_flow {
                self.space = SpaceState::new(!inline_level);
            }
            out.push(self.push(LayoutBox {
                kind: if inline_level {
                    BoxKind::InlineBlock
                } else {
                    BoxKind::Block
                },
                node: Some(node),
                style: style.clone(),
                block_level: !inline_level,
                children,
            }));
            return true;
        }
        if let Some(content) = self.widget(node).filter(|content| !content.list_box) {
            // §15.5: a widget is an inline-block (or block) holding only its own text
            // A widget's internal text is not a multi-column flow.
            let mut style = style.clone();
            if style.column_count.is_some() || !style.column_width.is_auto() {
                let widget = Arc::make_mut(&mut style);
                widget.column_count = None;
                widget.column_width = lhtml_css::values::ComputedLengthOrAuto::Auto;
            }
            let base_select = self.styles.base_select(node);
            if content.closed_select && !base_select {
                // HTML's drop-down rendering gives a non-base select a
                // single text line. Its outer display still places the box;
                // only a base select lays out its button contents as CSS items.
                let display = match style.display {
                    Display::Flex | Display::Grid => Display::Block,
                    Display::InlineFlex | Display::InlineGrid => Display::InlineBlock,
                    other => other,
                };
                if display != style.display {
                    Arc::make_mut(&mut style).display = display;
                }
            }
            self.control_style(node, &mut style, content.editing);
            let children = if base_select {
                self.base_select_children(node, &style, content)
            } else {
                self.control_children(node, &style, content)
            };
            let children = self.wrap_inline_runs(children, &style);
            self.space = if out_of_flow {
                before
            } else {
                SpaceState::new(!inline_level)
            };
            out.push(self.push(LayoutBox {
                kind: if inline_level {
                    BoxKind::InlineBlock
                } else {
                    BoxKind::Block
                },
                node: Some(node),
                style,
                block_level: !inline_level,
                children,
            }));
            return true;
        }
        false
    }

    fn begin_element(
        &mut self,
        node: NodeId,
        item: bool,
        cell: Option<FrameCell>,
        out: &mut Vec<BoxId>,
    ) -> Option<(ChildFrame, Container)> {
        let mut style = self.styles.get(node)?.clone();
        if style.display == Display::None {
            return None;
        }
        // A rendered wbr stays an inline break opportunity even with a
        // block-level display, a float or clearance.
        if self.doc.is_html_element(node, "wbr")
            && (style.display != Display::Inline || style.float != Float::None || style.clear != Clear::None)
        {
            let style = Arc::make_mut(&mut style);
            style.display = Display::Inline;
            style.float = Float::None;
            style.clear = Clear::None;
        }
        self.counters.apply(self.depth, &style, crate::MAX_LAYOUT_TEXT_BYTES);
        if style.display == Display::Contents {
            return Some((self.begin_children(node, style, Some(item)), Container::Contents));
        }
        let mut style = Self::resolve_grid_layout(style);
        let is_frameset = self.doc.is_html_element(node, "frameset");
        let border = if is_frameset || cell.is_some() {
            let s = Arc::make_mut(&mut style);
            let inherited = if let Some(cell) = cell {
                s.width = frame_length(cell.size.width);
                s.height = frame_length(cell.size.height);
                s.grid_column_start = GridLine::Line(cell.column, None);
                s.grid_column_end = GridLine::Auto;
                s.grid_row_start = GridLine::Line(cell.row, None);
                s.grid_row_end = GridLine::Auto;
                s.justify_self = Alignment::Start;
                s.align_self = Alignment::Start;
                Some(cell.inherited_border)
            } else {
                None
            };
            let border = FrameBorder::for_element(self.doc, node, inherited);
            let size = crate::Size {
                width: s.width.resolve(None).unwrap_or_default().max(0.),
                height: s.height.resolve(None).unwrap_or_default().max(0.),
            };
            // An empty frameset has no frames for its border to set apart: it draws nothing.
            let frame = |n| self.doc.is_html_element(n, "frame") || self.doc.is_html_element(n, "frameset");
            if !is_frameset || self.doc.children(node).any(frame) {
                border.apply(s, size);
            }
            if !is_frameset {
                // the frame scrolls its document unless `scrolling` says not to (HTML §15.6)
                let fixed = self.doc.attr(node, "scrolling").is_some_and(|v| {
                    ["no", "off", "noscroll"]
                        .iter()
                        .any(|no| v.trim_ascii().eq_ignore_ascii_case(no))
                });
                let overflow = if fixed { Overflow::Hidden } else { Overflow::Auto };
                (s.overflow_x, s.overflow_y) = (overflow, overflow);
            }
            Some((border, size))
        } else {
            None
        };
        let frameset = if is_frameset {
            let (border, size) = border.unwrap();
            let grid = Arc::make_mut(&mut style);
            grid.display = Display::Grid;
            grid.direction = Direction::Ltr;
            grid.writing_mode = WritingMode::HorizontalTb;
            grid.justify_content = Alignment::Start;
            grid.align_content = Alignment::Start;
            let spacing = if border.enabled { border.spacing } else { 0. };
            let edges = crate::flow::border(grid);
            let padding = crate::flow::padding(grid, size.width);
            let width = (size.width - edges.horizontal() - padding.horizontal()).max(0.);
            let height = (size.height - edges.vertical() - padding.vertical()).max(0.);
            (grid.grid_columns, grid.column_gap) = frame_tracks(self.doc.attr(node, "cols"), width, spacing);
            (grid.grid_rows, grid.row_gap) = frame_tracks(self.doc.attr(node, "rows"), height, spacing);
            Some(Frameset { next: 0, border })
        } else {
            None
        };
        if self.doc.is_html_element(node, "select") && self.widget(node).is_some_and(|content| content.list_box) {
            if !self.styles.in_base_list(node) {
                list_box_style(Arc::make_mut(&mut style));
            }
            self.control_style(node, &mut style, false);
        }
        let outer = style.display;
        let legend = self.is_rendered_legend(node, &style);
        // A blockified legend has no ruby formatting context. Its direct
        // annotation box becomes a separate block after the ruby base.
        let legend_annotation = style.display == Display::RubyText
            && self.doc.parent(node).is_some_and(|parent| {
                self.styles
                    .get(parent)
                    .is_some_and(|style| self.is_rendered_legend(parent, style))
            });
        let style = if legend_annotation
            || (legend
                && matches!(
                    style.display,
                    Display::TableRowGroup
                        | Display::TableHeaderGroup
                        | Display::TableFooterGroup
                        | Display::TableRow
                        | Display::TableCell
                        | Display::TableColumn
                        | Display::TableColumnGroup
                        | Display::TableCaption
                        | Display::RubyText
                )) {
            // Box fixup sees a block even when the authored display is layout-internal.
            let mut style = style;
            Arc::make_mut(&mut style).display = Display::Block;
            style
        } else if item || legend || style.position.is_absolute() || style.float != Float::None {
            blockify(style, item)
        } else {
            style
        };
        // HTML §15.3.13: a rendered legend is blockified and shrinks to fit
        let style = if legend && style.width.is_auto() {
            let mut style = style;
            Arc::make_mut(&mut style).width = ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::FitContent);
            style
        } else {
            style
        };
        let style = self.unclamped(node, style);
        let out_of_flow = style.position.is_absolute() || style.float != Float::None;
        let before = self.space;
        let inline_level = style.display.is_inline_level();
        if self.push_leaf(node, item, &style, out) {
            return None;
        }
        if style.white_space_trim.before && !out_of_flow && trims_white_space(&style) {
            self.discard_before();
        }
        let container = if outer == Display::Inline && inline_level {
            Container::Inline
        } else {
            // Start a new inline formatting context inside the block container.
            self.space = SpaceState::new(true);
            Container::Block {
                after_space: if out_of_flow {
                    before
                } else {
                    SpaceState::new(!inline_level)
                },
            }
        };
        let mut frame = self.begin_children(node, style, None);
        frame.frameset = frameset;
        Some((frame, container))
    }

    fn finish_element(&mut self, frame: ChildFrame, container: Container, items: bool, out: &mut Vec<BoxId>) {
        let (node, style) = (frame.element, frame.style.clone());
        let start = out.len();
        let contents = matches!(container, Container::Contents);
        self.finish_element_box(frame, container, out);
        self.scroll_buttons(node, items, out);
        if !contents {
            self.scroll_marker_group(node, &style, start, items, out);
        }
    }

    /// css-overflow-5 §2: an element's `::scroll-button()`s follow its box as
    /// siblings, block-start, inline-start, inline-end, block-end. Those of an element
    /// without a box (`display: contents`) follow its contents, where its box would end.
    fn scroll_buttons(&mut self, node: NodeId, items: bool, out: &mut Vec<BoxId>) {
        let buttons: Vec<_> = self.styles.scroll_buttons(node).cloned().collect();
        let mut left = MAX_FRAGMENTS_PER_NODE;
        for button in buttons {
            self.has_scroll_controls = true;
            self.generated(node, button, items, &mut left, out);
        }
    }

    /// css-overflow-5 §3.1: a scroll container whose `scroll-marker-group` is not
    /// `none` gets a `::scroll-marker-group` box as its sibling, just before or after
    /// its own box, holding the `::scroll-marker` of every element it scrolls, in tree
    /// order. Markers of elements inside a nested scroll container belong to that one,
    /// and so do none of an out-of-flow box whose containing block lies outside it.
    fn scroll_marker_group(
        &mut self,
        node: NodeId,
        scroller: &ComputedValues,
        start: usize,
        flex_item: bool,
        out: &mut Vec<BoxId>,
    ) {
        use lhtml_css::properties::ScrollMarkerGroup;
        let place = scroller.scroll_marker_group;
        let viewport = self.doc.parent(node) == Some(NodeId::DOCUMENT);
        if place == ScrollMarkerGroup::None || !(viewport || scroller.is_scroll_container()) {
            return;
        }
        let Some(mut style) = self.styles.scroll_marker_group(node).cloned() else {
            return;
        };
        // A pseudo-element, not an anonymous wrapper: paint draws its own decorations.
        if style.content.is_none() {
            Arc::make_mut(&mut style).content = Some(lhtml_css::properties::Content::Text("".into()));
        }
        // In flow the group always has size containment; out of flow it sizes to its
        // markers (scroll-marker-007, scroll-marker-group-016; csswg-drafts#11166).
        if !style.position.is_absolute() {
            Arc::make_mut(&mut style).contain.size = true;
        }
        // Blockified: the containment forced above (size in flow, layout always)
        // presumes a box it applies to, which a non-atomic inline is not
        // (scroll-marker-group-018: an inline group is no containing block).
        // A flex or grid item is blockified as an item, like the scroller beside it.
        style = blockify(style, flex_item);
        if matches!(style.display, Display::None | Display::Contents) || self.room() == 0 || self.depth >= MAX_BOX_DEPTH
        {
            return;
        }
        self.has_scroll_controls = true;
        let items = matches!(
            style.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        );
        self.space = SpaceState::new(true);
        self.depth += 1;
        let mut children = Vec::new();
        let mut left = MAX_FRAGMENTS_PER_NODE;
        // Whether the scroller or a box inside it contains absolute and fixed descendants.
        let contains = |s: &ComputedValues, (absolute, fixed): (bool, bool)| {
            let fixed = fixed || s.is_transformed() || s.contain.any;
            (absolute || fixed || s.position != Position::Static, fixed)
        };
        // css-multicol-2 §2.1: a multi-column scroller's column markers come first, one
        // per column layout made (the engine lays out again once it knows the count).
        if let Some(columns) = self.styles.column_markers(node).cloned() {
            for index in 0..columns.count.min(MAX_FRAGMENTS_PER_NODE) {
                self.generated(node, columns.style(index).clone(), items, &mut left, &mut children);
            }
        }
        let inside = contains(scroller, (false, false));
        let mut stack: Vec<(NodeId, (bool, bool))> = self.doc.children(node).map(|c| (c, inside)).collect();
        stack.reverse();
        while let Some((next, (absolute, fixed))) = stack.pop() {
            if left == 0 || self.room() == 0 {
                self.truncated = true;
                break;
            }
            let Some(own) = self.styles.get(next).cloned() else {
                continue;
            };
            if own.display == Display::None
                || (own.position == Position::Absolute && !absolute)
                || (own.position == Position::Fixed && !fixed)
            {
                continue;
            }
            if let Some(marker) = self.styles.scroll_marker(next).cloned() {
                self.generated(next, marker, items, &mut left, &mut children);
            }
            if !own.is_scroll_container() {
                let flags = contains(&own, (absolute, fixed));
                let at = stack.len();
                stack.extend(self.doc.children(next).map(|c| (c, flags)));
                stack[at..].reverse();
            }
        }
        // Inline-level markers beside block-level ones go in anonymous blocks
        // (scroll-marker-on-canvas), as a flex or grid group's runs do.
        let mixed = children.iter().any(|c| {
            let b = &self.boxes[c.index()];
            b.block_level && !b.style.position.is_absolute()
        });
        let children = if items || mixed {
            self.wrap_inline_runs(children, &style)
        } else {
            children
        };
        self.depth -= 1;
        self.space = SpaceState::new(true);
        let group = self.push(LayoutBox {
            block_level: true,
            kind: BoxKind::Block,
            node: None,
            style,
            children,
        });
        if place == ScrollMarkerGroup::Before {
            out.insert(start, group);
        } else {
            out.push(group);
        }
    }

    fn finish_element_box(&mut self, frame: ChildFrame, container: Container, out: &mut Vec<BoxId>) {
        let ChildFrame {
            element: node,
            style,
            out: children,
            entry_space,
            ..
        } = frame;
        if matches!(container, Container::Contents) {
            out.extend(children);
            return;
        }
        let trim = style.white_space_trim;
        if trim.inner && trims_white_space(&style) {
            let block = matches!(container, Container::Block { .. });
            let content = self.discard_inner(&children, block);
            if !block {
                // Trimmed content ends in a non-space; all-space content leaves the
                // white space context as it was before the box.
                self.space = if content { SpaceState::new(false) } else { entry_space };
            }
        }
        let start = out.len();
        self.finish_element_contents(node, style, children, container, out);
        if trim.after && out.len() > start && !self.boxes[out[out.len() - 1].index()].block_level {
            // css-text-4 §4.2: the collapsible white space after the box is discarded.
            self.space.after_space = true;
            self.space.separator = None;
        }
    }

    fn finish_element_contents(
        &mut self,
        node: NodeId,
        style: Arc<ComputedValues>,
        children: Vec<BoxId>,
        container: Container,
        out: &mut Vec<BoxId>,
    ) {
        let mut children = self.wrap_table_parts(children, node, &style);
        let Container::Block { after_space } = container else {
            // Keep the inline intact when its floats can follow its text.
            // Splitting it would let the parent's white-space reintroduce
            // a break inside a nowrap span. Positioned wrappers still
            // need their own containing block geometry.
            // CSS 2 §§9.2.1.1, 9.5, 10.1: floats alone cannot split
            // a static inline. Size them against the enclosing block
            // and leave the inline's own edges on the line.
            if style.position == Position::Static
                && style.writing_mode == WritingMode::HorizontalTb
                && children.iter().all(|c| self.boxes[c.index()].is_float())
            {
                for child in &children {
                    self.boxes[child.index()].block_level = false;
                }
            }
            let mut trailing = Vec::new();
            let inline_content = children.iter().any(|c| !self.boxes[c.index()].block_level);
            // CSS 2.2 §9.2.1.1: a relatively positioned inline splits like any other. Its offset
            // moves the blocks too.
            let relative = style.position == Position::Relative
                && children.iter().any(|c| {
                    let b = &self.boxes[c.index()];
                    b.block_level && !b.is_float() && !b.style.position.is_absolute()
                });
            let mixed = inline_content && (style.position == Position::Static || relative);
            if mixed {
                self.keep_floats_in_lines(&children, &style);
            }
            let is_float = |c: &BoxId| {
                let b = &self.boxes[c.index()];
                b.block_level && b.is_float()
            };
            if mixed && children.iter().any(is_float) {
                children = crate::float::defer_in_word(&self.boxes, children, &style);
                if let Some(last) = children.iter().rposition(|c| !is_float(c)) {
                    trailing = children.split_off(last + 1);
                }
            }
            if children.iter().any(|c| {
                let b = &self.boxes[c.index()];
                b.block_level && !b.style.position.is_absolute()
            }) {
                if mixed || (style.position == Position::Static && !children.iter().any(is_float)) {
                    self.split_inline(node, style, children, out);
                    out.extend(trailing);
                    return;
                }
                let children = self.wrap_inline_runs(children, &style);
                self.space = SpaceState::new(true);
                out.push(self.push(LayoutBox {
                    kind: BoxKind::Block,
                    node: Some(node),
                    style,
                    block_level: true,
                    children,
                }));
                return;
            }
            out.push(self.push(LayoutBox {
                kind: BoxKind::Inline,
                node: Some(node),
                style,
                block_level: false,
                children,
            }));
            out.extend(trailing);
            return;
        };
        let inline_level = style.display.is_inline_level();
        let legend = children.iter().copied().find(|c| {
            let b = &self.boxes[c.index()];
            b.block_level
                && b.node
                    .is_some_and(|n| self.doc.parent(n) == Some(node) && self.is_rendered_legend(n, &b.style))
        });
        let children = self.wrap_inline_runs(children, &style);
        self.orthogonal_fit_content(&style, &children);
        let kind = if inline_level {
            BoxKind::InlineBlock
        } else {
            BoxKind::Block
        };
        // after an atomic inline the line goes on; after a block a new one starts
        self.space = after_space;
        let id = self.push(LayoutBox {
            kind,
            node: Some(node),
            style: table_box_style(style),
            block_level: !inline_level,
            children,
        });
        if let Some(legend) = legend {
            self.legends.insert(id, legend);
        }
        if self.doc.is_html_element(node, "col") || self.doc.is_html_element(node, "colgroup") {
            self.spans
                .insert(node, (table_span(self.doc.attr(node, "span"), 1, 1000), 1));
        } else if self.doc.is_html_element(node, "td") || self.doc.is_html_element(node, "th") {
            let cols = table_span(self.doc.attr(node, "colspan"), 1, 1000);
            let rows = table_span(self.doc.attr(node, "rowspan"), 0, 65534);
            if (cols, rows) != (1, 1) {
                self.spans.insert(node, (cols, rows));
            }
        }
        out.push(id);
    }

    /// HTML §15.3.13: a fieldset's rendered legend is its first `legend` child, when that
    /// is neither floated nor absolutely positioned. Only a fieldset that is a block
    /// container (not a flex or grid container, nor `display: contents`) renders one.
    fn is_rendered_legend(&self, node: NodeId, style: &ComputedValues) -> bool {
        if !self.doc.is_html_element(node, "legend")
            || style.float != Float::None
            || style.position.is_absolute()
            || matches!(style.display, Display::None | Display::Contents)
        {
            return false;
        }
        let Some(parent) = self.doc.parent(node) else {
            return false;
        };
        self.doc.is_html_element(parent, "fieldset")
            && self.styles.get(parent).is_some_and(|p| {
                matches!(
                    p.display,
                    Display::Block | Display::FlowRoot | Display::InlineBlock | Display::ListItem
                )
            })
            && self.doc.children(parent).find(|&c| {
                self.doc.is_html_element(c, "legend")
                    && self
                        .styles
                        .get(c)
                        .is_some_and(|s| s.float == Float::None && !s.position.is_absolute())
            }) == Some(node)
    }

    /// CSS Writing Modes 3 §7.3: an in-flow box whose writing mode is orthogonal to its
    /// block container's does not stretch across it. A horizontal block in a vertical
    /// container sizes its auto inline size (its width) to fit-content; a vertical flex
    /// or grid container in a horizontal one sizes its auto block size (also its width)
    /// to its contents. The block layout here stays physical, so the auto width becomes
    /// `fit-content` in both cases.
    fn orthogonal_fit_content(&mut self, parent: &ComputedValues, children: &[BoxId]) {
        let grid = |s: &ComputedValues| matches!(s.display, Display::Grid | Display::InlineGrid);
        if uses_flex_layout(parent) || grid(parent) {
            return;
        }
        let vertical_parent = parent.writing_mode != WritingMode::HorizontalTb;
        for &c in children {
            let b = &mut self.boxes[c.index()];
            // A grid whose auto repetitions count tracks across the stretch size keeps it.
            let sized_grid = grid(&b.style) && b.style.grid_columns.auto_repeat.is_none();
            let fits = if vertical_parent {
                b.style.writing_mode == WritingMode::HorizontalTb && (!grid(&b.style) || sized_grid)
            } else {
                b.style.writing_mode != WritingMode::HorizontalTb && (!grid(&b.style) || sized_grid)
            };
            if fits
                && matches!(b.kind, BoxKind::Block)
                && b.node.is_some()
                && b.block_level
                && b.style.float == Float::None
                && !b.style.position.is_absolute()
                && b.style.width == ComputedLengthOrAuto::Auto
            {
                Arc::make_mut(&mut b.style).width = ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::FitContent);
            }
        }
    }

    /// CSS 2.2 §9.2.1.1. Hoist each block to the nearest block container.
    /// Nested inlines split in turn. Keep empty first and last pieces for
    /// their decorations, and share the computed style across every piece.
    fn split_inline(&mut self, node: NodeId, style: Arc<ComputedValues>, children: Vec<BoxId>, out: &mut Vec<BoxId>) {
        // §9.2.1.1: the translation of a relatively positioned inline also moves the blocks it
        // contains, and its opacity applies to them (css-color-4 §3.3). An anonymous block with
        // no edges carries both.
        let carrier = (style.position == Position::Relative || style.opacity < 1.).then(|| {
            let mut s = anonymous_style(&style);
            s.position = style.position;
            s.z_index = style.z_index;
            s.opacity = style.opacity;
            (s.top, s.right, s.bottom, s.left) = (style.top, style.right, style.bottom, style.left);
            Arc::new(s)
        });
        let mut first = true;
        let mut parts = 0;
        let mut run = Vec::new();
        for next in children.into_iter().map(Some).chain([None]) {
            if let Some(id) = next {
                let b = &self.boxes[id.index()];
                if !b.block_level || b.style.position.is_absolute() {
                    run.push(id);
                    continue;
                }
            }
            let last = next.is_none();
            if first || last || !run.is_empty() {
                if self.room() == 0 || parts == MAX_FRAGMENTS_PER_NODE {
                    self.truncated = true;
                    return;
                }
                parts += 1;
                out.push(self.push(LayoutBox {
                    kind: BoxKind::InlinePart { first, last },
                    node: Some(node),
                    style: style.clone(),
                    block_level: false,
                    children: std::mem::take(&mut run),
                }));
                first = false;
            }
            let Some(id) = next else { continue };
            let Some(carrier) = &carrier else {
                out.push(id);
                continue;
            };
            if self.room() == 0 {
                self.truncated = true;
                return;
            }
            out.push(self.push(LayoutBox {
                kind: BoxKind::AnonymousBlock,
                node: None,
                style: carrier.clone(),
                block_level: true,
                children: vec![id],
            }));
        }
    }

    /// Resolve explicit separators once the whole inline context is known.
    /// Empty inline boxes and their decorations do not interrupt adjacency
    /// to a forced break. Atomic inlines have their own context inside.
    fn expand_word_separators(&mut self, children: &[BoxId]) {
        let mut leaves = Vec::new();
        self.inline_leaves(children, &mut leaves);
        leaves.retain(|id| {
            let b = &self.boxes[id.index()];
            match &b.kind {
                BoxKind::Text(t) => !t.is_empty(),
                BoxKind::LineBreak => true,
                _ => !b.style.position.is_absolute() && !b.is_float(),
            }
        });
        let boundary = |b: &LayoutBox| b.block_level || matches!(b.kind, BoxKind::LineBreak);
        let mut start = true;
        for (i, id) in leaves.iter().enumerate() {
            let end = leaves.get(i + 1).is_none_or(|next| boundary(&self.boxes[next.index()]));
            let b = &mut self.boxes[id.index()];
            let BoxKind::Text(t) = &mut b.kind else {
                start = boundary(b);
                continue;
            };
            if t.contains('\u{200b}')
                && let Some(mut separator) = b.style.word_space_transform().separator
            {
                if start && t.starts_with('\u{200b}') {
                    t.remove(0);
                }
                if end && t.ends_with('\u{200b}') {
                    t.pop();
                }
                if b.style.text_transform.full_width {
                    separator = full_width(separator);
                }
                *t = t.replace('\u{200b}', separator.encode_utf8(&mut [0; 4]));
            }
            start = false;
        }
    }

    /// A block container's children: when block-level and inline-level boxes are mixed,
    /// each run of inline-level ones goes in an anonymous block, and runs of nothing but
    /// collapsible white space are dropped.
    fn wrap_inline_runs(&mut self, children: Vec<BoxId>, parent: &Arc<ComputedValues>) -> Vec<BoxId> {
        if self.has_word_separators {
            self.expand_word_separators(&children);
        }
        if self.has_auto_hyphens {
            self.hyphenate_inline_runs(&children);
        }
        let items = matches!(
            parent.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        );
        if !items {
            self.keep_floats_in_lines(&children, parent);
        }
        // Keep static positions between runs without splitting the line.
        // A section cannot host an inline formatting context. Its anonymous
        // block supplies the cell of an implicit row even for a lone run.
        if !items
            && !matches!(
                parent.display,
                Display::TableRowGroup | Display::TableHeaderGroup | Display::TableFooterGroup
            )
            && children.iter().any(|c| !self.boxes[c.index()].block_level)
            && !children.iter().any(|c| {
                let b = &self.boxes[c.index()];
                b.block_level && !b.style.position.is_absolute()
            })
        {
            for child in &children {
                self.boxes[child.index()].block_level = false;
            }
            return children;
        }
        let children = if !items && children.iter().any(|c| self.boxes[c.index()].is_float()) {
            crate::float::defer_in_word(&self.boxes, children, parent)
        } else {
            children
        };
        let mut wrapper = None;
        let mut out = Vec::new();
        let mut run: Vec<BoxId> = Vec::new();
        for child in children {
            let b = &self.boxes[child.index()];
            if b.block_level && (items || run.is_empty() || !b.style.position.is_absolute()) {
                self.flush_run(&mut run, parent, &mut out, &mut wrapper);
                out.push(child);
            } else {
                self.boxes[child.index()].block_level = false;
                run.push(child);
            }
        }
        self.flush_run(&mut run, parent, &mut out, &mut wrapper);
        out
    }

    /// CSS 2.2 §9.5: a float between pieces of inline content shares their line, so it belongs
    /// to their inline formatting context and splits neither the line nor the inline box around
    /// it. One before or after all the content of a run stays a child of the block.
    fn keep_floats_in_lines(&mut self, children: &[BoxId], parent: &ComputedValues) {
        if parent.writing_mode != WritingMode::HorizontalTb {
            return;
        }
        let holds = |b: &LayoutBox| {
            // an inline element with nothing but floats, wrapped to be placed as a block
            matches!(b.kind, BoxKind::Block)
                && b.style.display == Display::Inline
                && b.style.position == Position::Static
                && !b.is_float()
                && !b.children.is_empty()
                && b.children.iter().all(|c| self.boxes[c.index()].is_float())
        };
        let mut waiting: Vec<BoxId> = Vec::new();
        let mut kept = Vec::new();
        let mut content = false;
        for &child in children {
            let b = &self.boxes[child.index()];
            if b.style.position.is_absolute() {
                continue;
            }
            if b.block_level && (b.is_float() || holds(b)) {
                if content {
                    waiting.push(child);
                }
            } else if b.block_level {
                content = false;
                waiting.clear();
            } else if (!content || !waiting.is_empty()) && self.has_line_content(child) {
                content = true;
                kept.append(&mut waiting);
            }
        }
        for id in kept {
            let b = &mut self.boxes[id.index()];
            b.block_level = false;
            if !b.is_float() {
                b.kind = BoxKind::Inline;
            }
        }
    }

    /// Whether an inline-level box puts text, a line break or an atomic box on a line.
    fn has_line_content(&self, id: BoxId) -> bool {
        let b = &self.boxes[id.index()];
        if b.style.position.is_absolute() || b.is_float() {
            return false;
        }
        match &b.kind {
            BoxKind::Text(t) => {
                !t.chars().all(|c| c == ' ') || (!t.is_empty() && !collapses_spaces(b.style.white_space))
            }
            BoxKind::Inline | BoxKind::InlinePart { .. } => b.children.iter().any(|&c| self.has_line_content(c)),
            _ => true,
        }
    }

    /// An anonymous block holding only the empty start of a split inline has
    /// no line box (CSS 2.2 §9.4.2), hence no first formatted line either.
    fn lineless(&self, b: &LayoutBox) -> bool {
        matches!(b.kind, BoxKind::AnonymousBlock)
            && b.children.iter().all(|c| {
                let part = &self.boxes[c.index()];
                match &part.kind {
                    BoxKind::Text(text) => text.is_empty(),
                    BoxKind::InlinePart { .. } => {
                        part.children
                            .iter()
                            .all(|c| matches!(&self.boxes[c.index()].kind, BoxKind::Text(text) if text.is_empty()))
                            && crate::inline::inline_edges(part, 1.) == (0., 0.)
                    }
                    _ => false,
                }
            })
    }

    fn flush_run(
        &mut self,
        run: &mut Vec<BoxId>,
        parent: &Arc<ComputedValues>,
        out: &mut Vec<BoxId>,
        wrapper: &mut Option<Arc<ComputedValues>>,
    ) {
        if run.is_empty() {
            return;
        }
        let items = matches!(
            parent.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid
        );
        // §17.2.1 rules 1.3 and 1.4: white space around the parts of a table makes no cell, not
        // even when it is preserved.
        let table = matches!(
            parent.display,
            Display::Table
                | Display::InlineTable
                | Display::TableRowGroup
                | Display::TableHeaderGroup
                | Display::TableFooterGroup
                | Display::TableRow
        );
        let only_white_space = run.iter().all(|c| {
            let b = &self.boxes[c.index()];
            match &b.kind {
                BoxKind::Text(t) if table => t.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n')),
                BoxKind::LineBreak if table => !b.node.is_some_and(|n| self.doc.is_html_element(n, "br")),
                BoxKind::Text(t) if items => t.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n')),
                // Preserved newlines are inline pieces. Actual br items
                // already split the run at a block boundary.
                BoxKind::LineBreak if items => true,
                BoxKind::Text(t) => t.chars().all(|c| c == ' ') && collapses_spaces(b.style.white_space),
                _ => false,
            }
        });
        let children = std::mem::take(run);
        if only_white_space {
            return;
        }
        // The current block itself still needs its slot, too.
        if self.boxes.len() + self.depth >= MAX_FRAGMENTS {
            self.truncated = true;
            return;
        }
        // At most one copy of the parent's font list per wrapper style,
        // regardless of the number of alternating blocks and text runs.
        let style = wrapper.get_or_insert_with(|| {
            let mut style = anonymous_style(parent);
            // The wrapper's paragraphs still belong to the originating block.
            // Actual child blocks retain their own non-inherited unicode-bidi.
            if !items {
                style.unicode_bidi = parent.unicode_bidi;
            }
            Arc::new(style)
        });
        // CSS Text 3 §8.1: a block interrupting the inline content also
        // starts a new indentation group under each-line.
        if !items
            && !style.text_indent.each_line
            && style.text_indent != lhtml_css::properties::TextIndent::INITIAL
            && out.iter().any(|id| {
                let b = &self.boxes[id.index()];
                !b.style.position.is_absolute() && !b.is_float() && !self.lineless(b)
            })
        {
            Arc::make_mut(style).text_indent = lhtml_css::properties::TextIndent::INITIAL;
        }
        let style = style.clone();
        out.push(self.push(LayoutBox {
            kind: BoxKind::AnonymousBlock,
            node: None,
            style,
            block_level: true,
            children,
        }));
    }
}

/// CSS 2.2 §§8.3, 8.4, 10.3, 10.6 and 11.1.1. Filter inapplicable values on
/// internal table boxes only. Keep the cascaded style for inheritance,
/// and leave blockified elements alone (§9.7).
fn table_box_style(mut style: Arc<ComputedValues>) -> Arc<ComputedValues> {
    use Display::{
        TableCell, TableColumn, TableColumnGroup, TableFooterGroup, TableHeaderGroup, TableRow, TableRowGroup,
    };
    use LonghandId as L;
    if style.float != Float::None || style.position.is_absolute() {
        return style;
    }
    let dimensions: &[L] = match style.display {
        TableRow | TableRowGroup | TableHeaderGroup | TableFooterGroup => &[L::Width, L::MinWidth, L::MaxWidth],
        TableColumn | TableColumnGroup => &[L::Height, L::MinHeight, L::MaxHeight],
        TableCell => &[],
        _ => return style,
    };
    let s = Arc::make_mut(&mut style);
    if matches!(
        s.display,
        TableRow | TableRowGroup | TableHeaderGroup | TableFooterGroup
    ) {
        s.reset_property(L::OverflowX);
        s.reset_property(L::OverflowY);
    }
    for id in [L::MarginTop, L::MarginRight, L::MarginBottom, L::MarginLeft] {
        s.reset_property(id);
    }
    if s.display != TableCell {
        for id in [L::PaddingTop, L::PaddingRight, L::PaddingBottom, L::PaddingLeft] {
            s.reset_property(id);
        }
    }
    for &id in dimensions {
        s.reset_property(id);
    }
    style
}

/// An anonymous box's style: the parent's inherited properties, the rest initial.
/// A copy of `style` with visible overflow on both axes.
fn visible_overflow(style: &ComputedValues) -> ComputedValues {
    let mut copy = style.clone();
    copy.overflow_x = lhtml_css::properties::Overflow::Visible;
    copy.overflow_y = lhtml_css::properties::Overflow::Visible;
    copy
}

pub(crate) fn anonymous_style(parent: &ComputedValues) -> ComputedValues {
    let mut style = ComputedValues::initial();
    for &id in LonghandId::ALL {
        if id.inherited() {
            style.copy_property(parent, id);
        }
    }
    style.custom = parent.custom.clone();
    style.language = parent.language.clone();
    style.display = Display::Block;
    // CSS 2.2 §9.2.1.1. The initial 'none' border has zero used width.
    style.finish();
    style
}

/// Whether `white-space` collapses spaces and tabs.
/// css-text-4 §4.2: `white-space-trim` applies to inline boxes and block containers.
fn trims_white_space(style: &ComputedValues) -> bool {
    !matches!(
        style.display,
        Display::Flex
            | Display::InlineFlex
            | Display::Grid
            | Display::InlineGrid
            | Display::Table
            | Display::InlineTable
            | Display::None
            | Display::Contents
    )
}

pub(crate) fn collapses_spaces(white_space: WhiteSpace) -> bool {
    matches!(white_space, WhiteSpace::Collapse | WhiteSpace::PreserveBreaks)
}

/// Whether `white-space` lets lines wrap.
pub(crate) fn wraps(style: &ComputedValues) -> bool {
    style.text_wrap_mode
}

enum Piece {
    Text(String),
    Break,
}

// CSS Text 3 §4.1.3 leaves the choice between a space and no separator
// to the UA. East Asian punctuation supplies its own spacing even next
// to Latin text. Include U+3000 and the fullwidth tilde
// (a symbol rather than punctuation in Unicode).
pub(crate) fn removes_break(left: Option<char>, right: Option<char>) -> bool {
    use icu_properties::{
        CodePointMapData, CodePointSetData,
        props::{EastAsianWidth as Width, EmojiPresentation, GeneralCategory, GeneralCategoryGroup, Script},
    };
    if left == Some('\u{200b}') || right == Some('\u{200b}') {
        return true;
    }
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    let category = CodePointMapData::<GeneralCategory>::new();
    let east_asian = |c| {
        matches!(
            CodePointMapData::<Width>::new().get(c),
            Width::Wide | Width::Fullwidth | Width::Halfwidth
        ) && CodePointMapData::<Script>::new().get(c) != Script::Hangul
            // Halfwidth currency signs introduce amounts, not adjoining CJK text.
            && category.get(c) != GeneralCategory::CurrencySymbol
            // Wide emoji are pictures. Keep the space between them.
            && !CodePointSetData::new::<EmojiPresentation>().contains(c)
    };
    let punctuation =
        |c| matches!(c, '\u{3000}' | '\u{ff5e}') || GeneralCategoryGroup::Punctuation.contains(category.get(c));
    match (east_asian(left), east_asian(right)) {
        (true, true) => true,
        (true, false) => punctuation(left),
        (false, true) => punctuation(right),
        (false, false) => false,
    }
}

// Unicode <wide> decompositions in reverse and <narrow> in the forward direction.
fn full_width(c: char) -> char {
    let n = c as u32;
    match c {
        ' ' => '\u{3000}',
        '!'..='~' => char::from_u32(n + 0xfee0).unwrap(),
        '⦅' => '｟',
        '⦆' => '｠',
        '｡'..='ﾟ' => {
            const KANA: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソ\
                タチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン\u{3099}\u{309a}";
            KANA.chars().nth((n - 0xff61) as usize).unwrap()
        }
        '\u{ffa0}' => '\u{3164}',
        'ﾡ'..='ﾾ' => char::from_u32(n - 0xffa1 + 0x3131).unwrap(),
        // Halfwidth Hangul vowels occupy groups of six with two unassigned slots.
        '\u{ffc2}'..='\u{ffdc}' if (n - 0xffc2) % 8 < 6 => {
            let offset = n - 0xffc2;
            char::from_u32(0x314f + offset / 8 * 6 + offset % 8).unwrap()
        }
        '¢' => '￠',
        '£' => '￡',
        '¬' => '￢',
        '¯' => '￣',
        '¦' => '￤',
        '¥' => '￥',
        '₩' => '￦',
        '￨'..='￮' => "│←↑→↓■○".chars().nth((n - 0xffe8) as usize).unwrap(),
        _ => c,
    }
}

fn full_size_kana(c: char) -> char {
    const SMALL: &str = "ぁぃぅぇぉっゃゅょゎゕゖァィゥェォッャュョヮヵヶㇰㇱㇲㇳㇴㇵㇶㇷㇸㇹㇺㇻㇼㇽㇾㇿｧｨｩｪｫｬｭｮｯ\
        \u{1b132}\u{1b150}\u{1b151}\u{1b152}\u{1b155}\u{1b164}\u{1b165}\u{1b166}\u{1b167}";
    const LARGE: &str = "あいうえおつやゆよわかけアイウエオツヤユヨワカケクシストヌハヒフヘホムラリルレロｱｲｳｴｵﾔﾕﾖﾂ\
        こゐゑをコヰヱヲン";
    SMALL
        .chars()
        .position(|s| s == c)
        .and_then(|i| LARGE.chars().nth(i))
        .unwrap_or(c)
}

/// CSS Text phase I, carrying the space state across one inline formatting context.
fn process_white_space(
    text: &str,
    white_space: WhiteSpace,
    space: &mut SpaceState,
    boxes: &mut [LayoutBox],
    limit: usize,
    truncated: &mut bool,
) -> Vec<Piece> {
    let mut pieces = Vec::new();
    if limit == 0 || text.is_empty() {
        *truncated |= !text.is_empty();
        return pieces;
    }
    if white_space == WhiteSpace::Collapse {
        let collapsed = space.collapse(text, boxes);
        if !collapsed.is_empty() {
            pieces.push(Piece::Text(collapsed));
        }
        return pieces;
    }
    let forced =
        white_space == WhiteSpace::PreserveBreaks && text.trim_start_matches([' ', '\t']).starts_with(['\n', '\r']);
    if forced || space.pending_break && removes_break(space.left, text.chars().next()) {
        space.discard_separator(boxes);
        space.after_space = true;
    }
    space.left = text.chars().next_back();
    space.pending_break = false;
    space.separator = None;
    let after_space = &mut space.after_space;
    let mut current = String::new();
    let collapse = collapses_spaces(white_space);
    let keep_breaks = !matches!(white_space, WhiteSpace::Collapse | WhiteSpace::PreserveSpaces);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if pieces.len() == limit {
            *truncated = true;
            break;
        }
        // CSS Text treats an isolated CR as U+0020; CRLF is one segment break.
        let c = match c {
            '\r' if chars.peek() == Some(&'\n') => continue,
            '\r' => ' ',
            other => other,
        };
        // css-text-4 §3.1 `white-space-collapse: discard`: drop every white space
        // character, including tabs, segment breaks and other space separators.
        if white_space == WhiteSpace::Discard
            && matches!(
                c,
                ' ' | '\t'
                    | '\n'
                    | '\u{c}'
                    | '\u{1680}'
                    | '\u{2000}'..='\u{2006}'
                    | '\u{2008}'..='\u{200a}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{205f}'
                    | '\u{3000}'
            )
        {
            continue;
        }
        match c {
            '\t' | '\n' if white_space == WhiteSpace::PreserveSpaces => {
                current.push(' ');
                *after_space = false;
            }
            '\n' | '\u{2028}' | '\u{2029}' if keep_breaks => {
                if collapse {
                    // spaces before a preserved break are removed
                    while current.ends_with(' ') {
                        current.pop();
                    }
                }
                if !current.is_empty() {
                    pieces.push(Piece::Text(std::mem::take(&mut current)));
                    if pieces.len() == limit {
                        *truncated = true;
                        break;
                    }
                }
                // Unicode §5.8, UAX #9 P1: both separators force a line,
                // but only PS ends the paragraph. Keep LS as a separate
                // text box so bidi resolution can still see its WS class.
                pieces.push(if c == '\u{2028}' {
                    Piece::Text(c.to_string())
                } else {
                    Piece::Break
                });
                *after_space = true;
            }
            ' ' | '\t' if collapse => {
                if !*after_space {
                    current.push(' ');
                    *after_space = true;
                }
            }
            // CSS Text 3 §4.1.1: ignore bidi formatting characters for
            // space adjacency, but leave them in the stream for UAX #9.
            c if collapse && bidi_control(c) => {
                current.push(c);
            }
            c => {
                current.push(c);
                *after_space = false;
            }
        }
    }
    if !current.is_empty() {
        pieces.push(Piece::Text(current));
    }
    pieces
}
