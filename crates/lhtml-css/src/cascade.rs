//! The cascade (CSS Cascade 4): for each element, the declarations that apply from every
//! origin, sorted by origin and importance, specificity and order; the winners computed,
//! the rest inherited or initial.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use lhtml_dom::{Document, NodeId, QuirksMode};

use crate::animation::{HeldKeyframes, KeyframesByName, STILL};
use crate::hints::{HtmlPresentationalHints, PresentationalHints};
use crate::layers::{BELOW_LAYERS, SheetLayers, SheetUse, UNLAYERED, keyframes_in_effect};
use crate::media::MediaContext;
use crate::properties::{
    ComputeContext, ComputedValues, CssWideKeyword, Direction, FontSize, LonghandId, PropertyDeclaration, ShorthandId,
    SubstitutionBudget, keyword_pixels,
};
use crate::selectors::{
    DomElement, Element, ElementStates, FormStates, MAX_CASCADE_STEPS, MAX_SELECTOR_STEPS, MatchState, MatchingContext,
    PseudoClass, RuleIndex, Specificity, StateSubjects, StateUse, search,
};
use crate::stylesheet::{
    Appearance, CssRule, Importance, Origin, PaddingAxis, StyleRule, StyleSheet, parse_declaration, parse_padding_pair,
    parse_style_attribute,
};
use crate::syntax::{ComponentValue, Token};
use crate::ua::{base_select_style, is_select_dropdown, quirks_stylesheet, ua_stylesheet};
use crate::values::{FontUnitMetrics, LengthContext, RootFont, ValueParser};
use LonghandId as L;

/// Where a declaration ranks: origin and importance first (CSS Cascade 4, 6.1).
///
/// `context` counts the tree of the rule outwards from the element: [`INNER_TREE`], [`OWN_TREE`]
/// and on through the trees whose `::part()` rules reach it.
fn rank(origin: Origin, importance: Importance, context: u32) -> (u8, u32) {
    let origin_rank = match (origin, importance) {
        (Origin::UserAgent, Importance::Normal) => 0,
        (Origin::User, Importance::Normal) => 1,
        (Origin::Author, Importance::Normal) => 2,
        // 3 is for the animations.
        (Origin::Author, Importance::Important) => 4,
        (Origin::User, Importance::Important) => 5,
        (Origin::UserAgent, Importance::Important) => 6,
    };
    // Encapsulation breaks ties within an origin. Outer normal declarations
    // win and inner important declarations win, even against inline style.
    let context = match importance {
        Importance::Normal => context,
        Importance::Important => u32::MAX - context,
    };
    (origin_rank, context)
}

/// The context of the rules in the element's own shadow tree or in that of the slot it is in.
const INNER_TREE: u32 = 0;
/// The context of the rules in the tree the element is in, and of its style attribute.
const OWN_TREE: u32 = 1;

/// The names an element has as a part of one shadow host.
struct Part<'a> {
    host: NodeId,
    /// The tree the host is in.
    outer: Option<NodeId>,
    names: Vec<&'a str>,
}

impl Part<'_> {
    /// css-shadow-parts-1 §4: a rule styles the parts of the hosts in its own tree, and with
    /// `:host` those of the host of its tree.
    fn is_for(&self, tree_of_rule: Option<NodeId>) -> bool {
        self.outer == tree_of_rule || Some(self.host) == tree_of_rule
    }
}

/// The hosts an element is a part of, inside out: that of the tree it is in, by its `part`
/// attribute, and further ones as far as `exportparts` passes a name on (css-shadow-parts-1 §3).
fn parts(doc: &Document, node: NodeId) -> Vec<Part<'_>> {
    let mut parts = Vec::new();
    let Some(mut host) = doc.shadow_host(node) else {
        return parts;
    };
    let words = doc.attr(node, "part").unwrap_or_default().split_ascii_whitespace();
    let mut names: Vec<&str> = words.collect();
    names.sort_unstable();
    names.dedup();
    while !names.is_empty() {
        let outer = doc.shadow_host(host);
        // `a` passes a name on as it is, `a: b` as another one.
        let mut passed: Vec<&str> = match outer {
            None => Vec::new(),
            Some(_) => doc
                .attr(host, "exportparts")
                .unwrap_or_default()
                .split(',')
                .filter_map(|entry| {
                    let (inner, outer) = entry.split_once(':').unwrap_or((entry, entry));
                    names.binary_search(&inner.trim()).ok().map(|_| outer.trim())
                })
                .filter(|name| !name.is_empty())
                .collect(),
        };
        passed.sort_unstable();
        passed.dedup();
        parts.push(Part { host, outer, names });
        let Some(next) = outer else { break };
        (host, names) = (next, passed);
    }
    parts
}

/// Later layers win for normal declarations; earlier layers win for `!important`
/// (CSS Cascade 5 §4.4.1). Unlayered styles are after every layer.
fn layer_key(importance: Importance, layer: u32) -> u32 {
    match importance {
        Importance::Normal => layer,
        Importance::Important => u32::MAX - layer,
    }
}

/// Animations rank above every normal declaration and below every important one.
const ANIMATED: (u8, u32) = (3, 0);

/// The computed values of every element of a document, by node.
#[derive(Clone, Debug, Default)]
pub struct StyleMap {
    styles: Vec<Option<StyledElement>>,
    // Computation shares the declaration's item slice. Index by its identity,
    // since equal text lists can have different images or different base URLs.
    content_images: HashMap<usize, Arc<crate::stylesheet::ContentImages>>,
    substitutions: SubstitutionBudget,
    selectors_truncated: bool,
}

#[derive(Clone, Debug)]
struct StyledElement {
    style: Arc<ComputedValues>,
    appearance: ComputedAppearance,
    base_select: bool,
    base_list: bool,
    picker_icon: Option<Arc<ComputedValues>>,
    placeholder_color: Option<crate::Rgba>,
    permission_icon: Option<Arc<ComputedValues>>,
    before: Option<Arc<ComputedValues>>,
    first_line: Option<Arc<ComputedValues>>,
    first_letter: Option<Box<LetterRules>>,
    after: Option<Arc<ComputedValues>>,
    /// `::scroll-marker` (css-overflow-5 §3.2), if its `content` produces text or an image.
    scroll_marker: Option<Arc<ComputedValues>>,
    /// `::scroll-marker-group` (css-overflow-5 §3.1), if any rule matched it.
    scroll_marker_group: Option<Arc<ComputedValues>>,
    /// `::column::scroll-marker` (css-multicol-2 §2.1), if its `content` produces text or an image.
    column_markers: Option<Box<ColumnMarkers>>,
    /// `::interest-button` ([`interest_invoker`]), if its `content` produces text or an image.
    interest_button: Option<Arc<ComputedValues>>,
    /// `::scroll-button()` (css-overflow-5 §2), block-start, inline-start, inline-end,
    /// block-end, each if its `content` produces text or an image.
    scroll_buttons: Option<Box<[Option<Arc<ComputedValues>>; 4]>>,
    /// A details element's `::details-content` (HTML 15.3.13).
    details_content: Option<Box<DetailsContent>>,
    substitution_bytes: usize,
}

/// The values of a details element's `::details-content` slot and its pseudo-elements.
#[derive(Clone, Debug)]
pub struct DetailsContent {
    pub style: Arc<ComputedValues>,
    pub before: Option<Arc<ComputedValues>>,
    pub after: Option<Arc<ComputedValues>>,
    pub first_line: Option<Arc<ComputedValues>>,
    first_letter: Option<Box<LetterRules>>,
}

impl DetailsContent {
    pub fn has_first_letter(&self) -> bool {
        self.first_letter.is_some()
    }
}

/// A multi-column scroll container's column markers: the values every column's marker
/// takes, those of the current column's, and how many columns layout made.
#[derive(Clone, Debug)]
pub struct ColumnMarkers {
    pub every: Arc<ComputedValues>,
    pub current_style: Arc<ComputedValues>,
    pub count: usize,
    pub current: Option<usize>,
}

impl ColumnMarkers {
    /// The values of column `index`'s marker.
    pub fn style(&self, index: usize) -> &Arc<ComputedValues> {
        if self.current == Some(index) {
            &self.current_style
        } else {
            &self.every
        }
    }
}

// Keep shared blocks until layout knows which inline actually contains the letter.
#[derive(Clone, Debug)]
struct LetterRules {
    blocks: Vec<(
        Arc<crate::stylesheet::DeclarationBlock>,
        Origin,
        Specificity,
        u32,
        u32,
        u32,
    )>,
    media: MediaContext,
}

impl StyleMap {
    /// Images before each item of the winning list, in source order. The index
    /// may equal the item count for trailing images.
    pub fn content_images(
        &self,
        items: &[crate::properties::ContentItem],
    ) -> impl Iterator<Item = (usize, Arc<[usize]>, f32)> {
        self.content_images
            .get(&(items.as_ptr() as usize))
            .into_iter()
            .flat_map(|list| &list.images)
            .filter_map(|image| {
                let bound: Arc<[usize]> = image.slots.iter().filter_map(|slot| slot.get().copied()).collect();
                (!bound.is_empty()).then_some((image.at, bound, image.density))
            })
    }

    /// A selector search ran out of work since the last full restyle.
    pub fn selectors_truncated(&self) -> bool {
        self.selectors_truncated
    }

    /// An element's computed values (`None` for a node that is not an element).
    pub fn get(&self, node: NodeId) -> Option<&Arc<ComputedValues>> {
        self.styles.get(node.index())?.as_ref().map(|s| &s.style)
    }

    /// Drops the values of an element that left the document.
    pub fn forget(&mut self, node: NodeId) {
        if let Some(style) = self.styles.get_mut(node.index()).and_then(Option::take) {
            self.substitutions.remaining += style.substitution_bytes;
        }
    }

    pub fn permission_icon(&self, node: NodeId) -> Option<&ComputedValues> {
        self.styles.get(node.index())?.as_ref()?.permission_icon.as_deref()
    }

    /// The first generated child, if its `content` produces text or an image.
    pub fn before(&self, node: NodeId) -> Option<&Arc<ComputedValues>> {
        self.styles.get(node.index())?.as_ref()?.before.as_ref()
    }

    pub fn first_line(&self, node: NodeId) -> Option<&Arc<ComputedValues>> {
        self.styles.get(node.index())?.as_ref()?.first_line.as_ref()
    }
    pub fn has_first_letter(&self, node: NodeId) -> bool {
        self.styles
            .get(node.index())
            .and_then(Option::as_ref)
            .is_some_and(|s| s.first_letter.is_some())
    }

    /// One box-tree pass shares the document's remaining substitution allowance.
    pub fn letter_resolver<'a>(
        &'a self,
        doc: &'a Document,
        metrics: impl FnMut(&ComputedValues) -> FontUnitMetrics + 'a,
    ) -> impl FnMut(NodeId, &ComputedValues) -> Option<Arc<ComputedValues>> + 'a {
        let mut resolve = self.letter_resolver_with_details_content(doc, metrics);
        move |node, parent| resolve(node, false, parent)
    }

    /// Resolve first-letter rules of an element or its details slot with a shared budget.
    pub fn letter_resolver_with_details_content<'a>(
        &'a self,
        doc: &'a Document,
        metrics: impl FnMut(&ComputedValues) -> FontUnitMetrics + 'a,
    ) -> impl FnMut(NodeId, bool, &ComputedValues) -> Option<Arc<ComputedValues>> + 'a {
        let metrics = RefCell::new(metrics);
        let mut budget = self.substitutions.clone();
        let root = doc.document_element().and_then(|id| self.get(id));
        let root_units = OnceCell::new();
        move |node, in_details_content, parent| {
            let styled = self.styles.get(node.index())?.as_ref()?;
            let rules = if in_details_content {
                styled.details_content.as_ref()?.first_letter.as_ref()?
            } else {
                styled.first_letter.as_ref()?
            };
            let mut applicable = Vec::new();
            for (index, (block, origin, specificity, order, context, layer)) in rules.blocks.iter().enumerate() {
                for (position, (declaration, importance)) in block.declarations.iter().enumerate() {
                    applicable.push(Applicable {
                        declaration,
                        key: CascadeKey::new(
                            *origin,
                            *importance,
                            *context,
                            false,
                            *layer,
                            *specificity,
                            *order,
                            index,
                            position,
                        ),
                        padding_pair: block.pending_padding_pairs.get(&position).copied(),
                    });
                }
            }
            let root_metrics =
                || *root_units.get_or_init(|| root.map_or_else(Default::default, |s| metrics.borrow_mut()(s)));
            let mut style = Computation {
                doc,
                media: rules.media,
                source_heights: None,
                rules: &[],
                tree: None,
                held: None,
            }
            .compute(
                None,
                parent,
                root.map(|s| RootFont {
                    size: s.font_size,
                    line_height: s.line_unit(),
                    metrics: &root_metrics,
                }),
                &|s| metrics.borrow_mut()(s),
                &mut budget,
                applicable,
            );
            style.position = crate::properties::Position::Static;
            Some(Arc::new(style))
        }
    }

    /// The last generated child, if its `content` produces text or an image.
    pub fn after(&self, node: NodeId) -> Option<&Arc<ComputedValues>> {
        self.styles.get(node.index())?.as_ref()?.after.as_ref()
    }

    /// The element's `::scroll-marker`, if its `content` produces text or an image.
    pub fn scroll_marker(&self, node: NodeId) -> Option<&Arc<ComputedValues>> {
        self.styles.get(node.index())?.as_ref()?.scroll_marker.as_ref()
    }

    /// A details element's `::details-content` slot and its pseudo-elements.
    pub fn details_content(&self, node: NodeId) -> Option<&DetailsContent> {
        self.styles.get(node.index())?.as_ref()?.details_content.as_deref()
    }

    /// Whether this drop-down uses the base appearance.
    pub fn base_select(&self, node: NodeId) -> bool {
        self.styles
            .get(node.index())
            .and_then(Option::as_ref)
            .is_some_and(|s| s.base_select)
    }

    /// Whether this element is a base-appearance list box or inside one.
    pub fn in_base_list(&self, node: NodeId) -> bool {
        self.styles
            .get(node.index())
            .and_then(Option::as_ref)
            .is_some_and(|s| s.base_list)
    }

    /// Whether CSS suppresses the element's native appearance.
    pub fn appearance_none(&self, node: NodeId) -> bool {
        self.styles
            .get(node.index())
            .and_then(Option::as_ref)
            .is_some_and(|s| s.appearance == ComputedAppearance::None)
    }

    /// The generated icon of a base-appearance drop-down.
    pub fn picker_icon(&self, node: NodeId) -> Option<&Arc<ComputedValues>> {
        self.styles.get(node.index())?.as_ref()?.picker_icon.as_ref()
    }

    /// The authored placeholder foreground, if it overrides the widget default.
    pub fn placeholder_color(&self, node: NodeId) -> Option<crate::Rgba> {
        self.styles.get(node.index())?.as_ref()?.placeholder_color
    }

    /// The element's `::column::scroll-marker`s, if their `content` produces text or an image.
    pub fn column_markers(&self, node: NodeId) -> Option<&ColumnMarkers> {
        self.styles.get(node.index())?.as_ref()?.column_markers.as_deref()
    }

    /// The element's `::scroll-marker-group`, if any rule matched it. Layout
    /// generates it only for a scroll container whose `scroll-marker-group` is not `none`.
    pub fn scroll_marker_group(&self, node: NodeId) -> Option<&Arc<ComputedValues>> {
        self.styles.get(node.index())?.as_ref()?.scroll_marker_group.as_ref()
    }

    /// The generated buttons whose boxes follow the element's own as its siblings, in box order:
    /// its `::scroll-button()`s (block-start, inline-start, inline-end, block-end), then its
    /// `::interest-button`. Only those whose `content` produces text or an image.
    pub fn scroll_buttons(&self, node: NodeId) -> impl Iterator<Item = &Arc<ComputedValues>> {
        let buttons = self
            .styles
            .get(node.index())
            .and_then(|s| s.as_ref()?.scroll_buttons.as_deref());
        let scroll = buttons.into_iter().flatten().flatten();
        scroll.chain(self.interest_button(node))
    }

    /// The element's `::interest-button`, if its `content` produces text or an image.
    pub fn interest_button(&self, node: NodeId) -> Option<&Arc<ComputedValues>> {
        self.styles.get(node.index())?.as_ref()?.interest_button.as_ref()
    }

    /// How many elements have computed values.
    pub fn len(&self) -> usize {
        self.styles.iter().filter(|s| s.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The style sheets of one document and what styling it needs: the UA sheet (the built-in
/// one, and any the caller adds), the user's and the author's sheets, the presentational
/// hints, and the media.
pub struct Stylist {
    selector_steps: usize,
    user_agent: Vec<Arc<StyleSheet>>,
    user: Vec<Arc<StyleSheet>>,
    author: Vec<Arc<StyleSheet>>,
    author_hosts: Vec<Option<NodeId>>,
    /// The sheets each of them imports ([`SheetUse::imports`]).
    author_imports: Vec<Vec<(usize, usize)>>,
    inline_images: Arc<HashMap<String, usize>>,
    /// Whether pseudo-elements that make no box are styled too.
    absent: bool,
    source_heights: Arc<HashMap<String, f32>>,
    hints: Box<dyn PresentationalHints>,
    media: MediaContext,
    states: ElementStates,
    animation_time: Option<f32>,
}

impl Stylist {
    /// A stylist with the UA style sheet and the HTML standard's presentational hints.
    pub fn new(media: MediaContext) -> Stylist {
        Stylist {
            selector_steps: MAX_CASCADE_STEPS,
            user_agent: Vec::new(),
            user: Vec::new(),
            author: Vec::new(),
            author_hosts: Vec::new(),
            author_imports: Vec::new(),
            inline_images: Arc::default(),
            absent: false,
            source_heights: Arc::default(),
            hints: Box::new(HtmlPresentationalHints),
            media,
            states: ElementStates::default(),
            animation_time: None,
        }
    }

    /// Has animations that hold still at this time, in ms since the page was loaded, take part in
    /// the cascade ([`crate::animation`]). Without a time none does.
    pub fn set_animation_time(&mut self, now: f32) {
        self.animation_time = Some(now);
    }

    pub fn set_source_heights(&mut self, heights: Arc<HashMap<String, f32>>) {
        self.source_heights = heights;
    }

    /// Loader-approved style attribute image slots, relative to this document.
    /// Has every element's `::before`, `::after` and the like styled, also those that make no
    /// box: for telling a computed value, not for making boxes.
    pub fn style_absent_pseudo_elements(&mut self) {
        self.absent = true;
    }

    pub fn set_inline_images(&mut self, images: Arc<HashMap<String, usize>>) {
        self.inline_images = images;
    }

    /// Adds a style sheet in its origin's place, after those of its origin already added
    /// (document order for the author's; a host's UA sheet after the built-in one).
    pub fn add_stylesheet(&mut self, sheet: Arc<StyleSheet>) {
        self.add_scoped_stylesheet(sheet, None);
    }

    /// Tree scope belongs to the sheet's use, since a cached sheet may be
    /// linked from the document and from several different shadow trees.
    pub fn add_scoped_stylesheet(&mut self, sheet: Arc<StyleSheet>, host: Option<NodeId>) {
        self.add_importing_stylesheet(sheet, host, Vec::new());
    }

    /// Adds a sheet of which `@import`s loaded others. Those are added first, and `imports` says which import loaded
    /// which of [`Stylist::author_sheets`] ([`SheetUse::imports`]). They take their layer from the import.
    pub fn add_importing_stylesheet(
        &mut self,
        sheet: Arc<StyleSheet>,
        host: Option<NodeId>,
        imports: Vec<(usize, usize)>,
    ) {
        match sheet.origin {
            Origin::Author => {
                self.author.push(sheet);
                self.author_hosts.push(host);
                self.author_imports.push(imports);
            }
            Origin::User => self.user.push(sheet),
            Origin::UserAgent => self.user_agent.push(sheet),
        }
    }

    /// The author's sheets, for a list with `before` others before them.
    fn author_uses(&self, before: usize) -> impl Iterator<Item = SheetUse<'_>> {
        let places = self.author_hosts.iter().zip(&self.author_imports);
        self.author
            .iter()
            .zip(places)
            .map(move |(sheet, (&host, imports))| SheetUse {
                sheet,
                host,
                imports: imports
                    .iter()
                    .map(|&(number, place)| (number, before.saturating_add(place)))
                    .collect(),
            })
    }

    /// Replaces the presentational hints (a host can turn them off so).
    pub fn set_hints(&mut self, hints: Box<dyn PresentationalHints>) {
        self.hints = hints;
    }

    pub fn media(&self) -> &MediaContext {
        &self.media
    }

    /// Changes the media (a new viewport); the next styling uses it.
    pub fn set_media(&mut self, media: MediaContext) {
        self.media = media;
    }

    pub fn states(&self) -> &ElementStates {
        &self.states
    }

    /// Changes hover, active and focus (selectors-4 §9-10) and the engine's form states
    /// (`:checked`, `:disabled`, `:placeholder-shown`, ...); the next styling uses them.
    pub fn set_states(&mut self, states: ElementStates) {
        self.states = states;
    }

    /// Which interaction pseudo-classes the rules in effect under the current media use.
    pub fn state_use(&self) -> (StateUse, StateSubjects) {
        let mut used = StateUse::default();
        let mut subjects = StateSubjects::default();
        let sheets = std::iter::once(ua_stylesheet())
            .chain([quirks_stylesheet(), crate::ua::widget_stylesheet()])
            .chain(
                self.user_agent
                    .iter()
                    .chain(&self.user)
                    .chain(&self.author)
                    .map(|s| s.as_ref()),
            );
        for sheet in sheets {
            let mut effective = Vec::new();
            sheet.effective_rules(&self.media, &mut effective);
            for rule in effective {
                for s in &rule.selectors {
                    used.add_selector(s);
                    subjects.add_selector(s);
                }
            }
        }
        (used, subjects)
    }

    fn held_keyframes<'a>(&'a self, doc: &'a Document) -> HeldKeyframes<'a> {
        let keyframes = match self.animation_time {
            Some(_) => keyframes_in_effect(doc, &self.author_uses(0).collect::<Vec<_>>(), &self.media),
            None => KeyframesByName::new(doc, HashMap::new()),
        };
        HeldKeyframes::new(self.animation_time.unwrap_or(STILL), keyframes)
    }

    /// The author's style sheets, in order.
    pub fn author_sheets(&self) -> &[Arc<StyleSheet>] {
        &self.author
    }

    /// Computes the style of every element, parents before children.
    pub fn style_document(&self, doc: &Document) -> StyleMap {
        let mut map = StyleMap::default();
        self.style_subtree(doc, NodeId::DOCUMENT, &mut map);
        map
    }

    /// Recompute a branch against its already-styled parent, including new descendants.
    pub fn style_subtree(&self, doc: &Document, root: NodeId, map: &mut StyleMap) {
        self.style_subtree_with_metrics(doc, root, map, |_| FontUnitMetrics::default());
    }

    /// Style a branch (or the whole document) with the selected face's font-relative
    /// unit scales. The font provider is consulted only for declarations using ex/ch.
    pub fn style_subtree_with_metrics(
        &self,
        doc: &Document,
        root: NodeId,
        map: &mut StyleMap,
        metrics: impl FnMut(&ComputedValues) -> FontUnitMetrics,
    ) {
        let metrics = RefCell::new(metrics);
        let quirks_mode = doc.quirks_mode();
        let everywhere = |sheet| SheetUse {
            sheet,
            host: None,
            imports: Vec::new(),
        };
        let mut sheets = vec![everywhere(ua_stylesheet())];
        if quirks_mode == QuirksMode::Quirks {
            sheets.push(everywhere(quirks_stylesheet()));
        }
        sheets.extend(self.user_agent.iter().chain(&self.user).map(|s| everywhere(s)));
        let hints_position = sheets.len();
        sheets.extend(self.author_uses(hints_position));
        // Keep conditional UA rules together. Descendants know their list-box
        // context before matching, controls need their own computed appearance.
        let widgets = sheets.len();
        sheets.push(everywhere(crate::ua::widget_stylesheet()));
        if root == NodeId::DOCUMENT {
            map.content_images.clear();
            // A full pass also replaces nodes that are no longer in the traversal.
            for style in map.styles.drain(..).flatten() {
                map.substitutions.remaining += style.substitution_bytes;
            }
        }
        let layers = SheetLayers::new(&sheets, &self.media);
        let mut rules = Vec::new();
        // Where the rules of each sheet in `sheets` begin.
        let mut uses = Vec::new();
        let mut settings = Vec::new();
        let mut widget_start = 0;
        for (i, used) in sheets.iter().enumerate() {
            // hints come before every author sheet: their order index sits between the
            // user's sheets and the author's
            let order = match i {
                _ if i == widgets => {
                    widget_start = rules.len();
                    0
                }
                _ if i >= hints_position => i + 1,
                _ => i,
            };
            let order = u32::try_from(order).unwrap_or(u32::MAX);
            uses.push(rules.len());
            layers.rules(i, |rule, layer| {
                if let CssRule::FontSettings(values) = rule
                    && used.host.is_none()
                {
                    settings.push((rank(used.sheet.origin, Importance::Normal, OWN_TREE), layer, values));
                }
                if let CssRule::Style(rule) = rule {
                    for list in &rule.block.content_images {
                        map.content_images.insert(list.items.as_ptr() as usize, list.clone());
                    }
                    rules.push((rule, used.sheet.origin, order, used.host, layer));
                }
            });
        }
        let selectors: Vec<_> = rules.iter().map(|used| used.0.selectors.as_slice()).collect();
        let index = RuleIndex::new(&selectors, &uses, quirks_mode == QuirksMode::Quirks);
        let mut cx = Cascade {
            widget_start,
            doc,
            index,
            found: Vec::new(),
            twin: None,
            rules,
            inline_images: &self.inline_images,
            absent: self.absent,
            source_heights: &self.source_heights,
            hints: self.hints.as_ref(),
            states: self.states.form_states(),
            hints_order: u32::try_from(hints_position).unwrap_or(u32::MAX),
            media: self.media,
            matching: MatchState::new(MatchingContext {
                quirks_mode,
                states: self.states.clone(),
            }),
            remaining: self.selector_steps,
            truncated: false,
            held: RefCell::new(self.held_keyframes(doc)),
        };
        map.styles.resize(doc.len(), None);
        let mut initial = ComputedValues::initial();
        settings.sort_by_key(|&(origin, layer, _)| (origin, layer));
        for (_, _, values) in settings {
            Arc::make_mut(&mut initial.font_rules).merge(values);
        }
        let initial = Arc::new(initial);
        let mut root_style = doc.document_element().and_then(|n| map.get(n)).cloned();
        let root_units = OnceCell::new();
        // Each details' first summary inherits from the details. Cache the lookup
        // for this pass so several summary siblings share a single scan.
        let mut summaries = HashMap::new();
        // tree order from the document node: each element after its parent
        for node in std::iter::once(root).chain(doc.shadow_including_descendants(root)) {
            if !doc.is_element(node) {
                continue;
            }
            let parent = doc
                .inheritance_parent(node)
                .and_then(|p| {
                    if let Some(slot) = map.details_content(p)
                        && (!doc.is_html_element(node, "summary")
                            || *summaries.entry(p).or_insert_with(|| doc.details_summary(p)) != Some(node))
                    {
                        return Some(slot.style.clone());
                    }
                    map.get(p).cloned()
                })
                .unwrap_or_else(|| initial.clone());
            // A branch update may reuse its own allowance. Other branches
            // still hold their values and keep their charges.
            if let Some(previous) = map.styles[node.index()].take() {
                map.substitutions.remaining += previous.substitution_bytes;
            }
            let appearance = doc
                .inheritance_parent(node)
                .and_then(|p| map.styles[p.index()].as_ref())
                .map_or(ComputedAppearance::Auto, |s| s.appearance);
            // A list's UA selectors are scoped to its DOM tree, even for slotted children.
            let in_base_list = doc
                .parent(node)
                .and_then(|p| map.styles[p.index()].as_ref())
                .is_some_and(|p| p.base_list);
            let root_metrics = || {
                *root_units.get_or_init(|| {
                    root_style
                        .as_ref()
                        .map_or_else(Default::default, |s| metrics.borrow_mut()(s))
                })
            };
            let root_font = root_style.as_ref().map(|s| RootFont {
                size: s.font_size,
                line_height: s.line_unit(),
                metrics: &root_metrics,
            });
            let styled = cx.cascade(
                node,
                &parent,
                (appearance, in_base_list),
                root_font,
                &|s| metrics.borrow_mut()(s),
                &mut map.substitutions,
            );
            if doc.parent(node) == Some(NodeId::DOCUMENT) {
                root_style = Some(styled.style.clone());
            }
            map.styles[node.index()] = Some(styled);
        }
        map.selectors_truncated = cx.truncated || (root != NodeId::DOCUMENT && map.selectors_truncated);
    }
}

/// A rule with its origin, the order of its sheet, the host of its tree and its layer.
type MatchedRule<'a> = (&'a StyleRule, Origin, u32, Option<NodeId>, u32);

/// The last shape inside an SVG whose style can serve the next one, with all that decides it: the
/// parent's style, what the element takes from around it, and the declarations that apply.
struct Twin {
    parent: Arc<ComputedValues>,
    around: (ComputedAppearance, bool),
    declarations: Vec<CascadeKey>,
    styled: StyledElement,
}

/// One cascade run's state.
struct Cascade<'a> {
    inline_images: &'a HashMap<String, usize>,
    absent: bool,
    source_heights: &'a HashMap<String, f32>,
    doc: &'a Document,
    rules: Vec<MatchedRule<'a>>,
    index: RuleIndex<'a>,
    /// What the index found for the last element, kept for its allocation.
    found: Vec<(usize, usize)>,
    twin: Option<Twin>,
    widget_start: usize,
    hints: &'a dyn PresentationalHints,
    states: Option<&'a dyn FormStates>,
    hints_order: u32,
    media: MediaContext,
    matching: MatchState,
    remaining: usize,
    truncated: bool,
    held: RefCell<HeldKeyframes<'a>>,
}

/// A declaration that applies to the element, with what it ranks by: origin and
/// importance, whether it is the style attribute's, cascade layer, specificity, then
/// order (the sheet, the rule in all the rules, the declaration in its block).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CascadeKey {
    origin: (u8, u32),
    inline: bool,
    layer: u32,
    specificity: Specificity,
    order: u32,
    rule: usize,
    position: usize,
}

impl CascadeKey {
    #[allow(clippy::too_many_arguments)]
    fn new(
        origin: Origin,
        importance: Importance,
        context: u32,
        inline: bool,
        layer: u32,
        specificity: Specificity,
        order: u32,
        rule: usize,
        position: usize,
    ) -> CascadeKey {
        CascadeKey {
            origin: rank(origin, importance, context),
            inline,
            layer: layer_key(importance, layer),
            specificity,
            order,
            rule,
            position,
        }
    }
}

/// A rollback of the cascade (css-cascade-5 §7.3.4 and §7.3.5).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rollback {
    Origin,
    Layer,
}

impl CascadeKey {
    /// The normal level of this declaration's origin. The animations have their own.
    fn normal_origin(&self) -> u8 {
        self.origin.0.min(ANIMATED.0 * 2 - self.origin.0)
    }

    /// The normal level of this declaration's layer: origin, which tree it is of, whether it is a style
    /// attribute's, and the layer. [`rank`] and [`layer_key`] turn the last three around for an important one.
    fn normal_layer(&self) -> (u8, u32, bool, u32) {
        let important = self.origin.0 > ANIMATED.0;
        let layer = if important { u32::MAX - self.layer } else { self.layer };
        let context = if important {
            u32::MAX - self.origin.1
        } else {
            self.origin.1
        };
        (self.normal_origin(), context, self.inline, layer)
    }

    /// Whether a declaration below `from` in the cascade is still there once `from` is rolled back.
    /// What is between the important and the normal level of its origin or layer is left out with it.
    fn remains(&self, from: &CascadeKey, rollback: Rollback) -> bool {
        match rollback {
            Rollback::Origin => self.normal_origin() < from.normal_origin(),
            // A style attribute is above every layer on both levels, so an important one leaves the author's important
            // rules, and only the animations and its normal level are left out.
            Rollback::Layer => self.normal_layer() < from.normal_layer(),
        }
    }
}

#[derive(Clone)]
struct Applicable<'d, D = PropertyDeclaration> {
    declaration: &'d D,
    key: CascadeKey,
    padding_pair: Option<PaddingAxis>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ComputedAppearance {
    Auto,
    None,
    BaseSelect,
}

#[derive(Clone)]
struct ElementTarget<'d> {
    node: NodeId,
    rules: Vec<Applicable<'d, Appearance>>,
    appearance: ComputedAppearance,
    widget_rules: Vec<Applicable<'d>>,
}

fn resolve_appearance(
    mut rules: Vec<Applicable<'_, Appearance>>,
    inherited: ComputedAppearance,
    custom: &BTreeMap<String, Arc<Vec<crate::syntax::ComponentValue>>>,
    substitutions: &mut SubstitutionBudget,
) -> ComputedAppearance {
    rules.sort_by_key(|rule| rule.key);
    while let Some(rule) = rules.pop() {
        let value = match rule.declaration {
            Appearance::Variables(value) => substitutions
                .substitute(value, custom, 0)
                .and_then(|value| Appearance::parse(&value))
                .unwrap_or(Appearance::Auto),
            value => value.clone(),
        };
        match value {
            Appearance::None => return ComputedAppearance::None,
            Appearance::BaseSelect => return ComputedAppearance::BaseSelect,
            Appearance::Inherit => return inherited,
            Appearance::Revert => rules.retain(|below| below.key.remains(&rule.key, Rollback::Origin)),
            Appearance::RevertLayer => rules.retain(|below| below.key.remains(&rule.key, Rollback::Layer)),
            Appearance::Auto | Appearance::Variables(_) => return ComputedAppearance::Auto,
        }
    }
    ComputedAppearance::Auto
}

impl Cascade<'_> {
    fn cascade(
        &mut self,
        node: NodeId,
        parent: &Arc<ComputedValues>,
        (mut computed_appearance, in_base_list): (ComputedAppearance, bool),
        root_font: Option<RootFont<'_>>,
        metrics: &dyn Fn(&ComputedValues) -> FontUnitMetrics,
        substitutions: &mut SubstitutionBudget,
    ) -> StyledElement {
        let element = DomElement {
            doc: self.doc,
            node,
            states: self.states,
        };
        let mut hints = Vec::new();
        self.hints.hints(self.doc, node, &mut hints);
        let style_attribute = self.doc.attr(node, "style").map(|css| {
            let mut block = parse_style_attribute(css, self.doc.quirks_mode());
            for (decl, _) in &mut block.declarations {
                match decl {
                    PropertyDeclaration::BackgroundImage((image, _))
                    | PropertyDeclaration::ListStyleImage((image, _))
                    | PropertyDeclaration::Content(Some(crate::properties::Content::Image((image, _)))) => {
                        image.bind_slots(|url| {
                            self.inline_images
                                .get(url)
                                .copied()
                                .map(|index| Arc::new(std::sync::OnceLock::from(index)))
                        });
                    }
                    _ => {}
                }
            }
            block
        });

        // One selector search and one step allowance. A selector list can
        // match the element and either pseudo with different specificities.
        let mut targets: [Vec<Applicable<'_>>; 16] = Default::default();
        let mut appearance = Vec::new();
        let permission = self.doc.element(node).is_some_and(|e| {
            e.name.ns == lhtml_dom::Namespace::Html
                && matches!(
                    e.name.local.as_str(),
                    "geolocation" | "usermedia" | "camera" | "microphone" | "install"
                )
        });
        let invoker = interest_invoker(element, &self.matching.context().states);
        let scroll = &self.matching.context().states.scroll;
        // css-overflow-5 §3.3: the element's own marker is the active one of its group.
        let marker_current = scroll.current_markers.contains(&node);
        let columns = scroll.columns.iter().find(|c| c.0 == node).map(|c| (c.1, c.2));
        let mut letter_blocks = Vec::new();
        let mut slot_letter_blocks = Vec::new();
        // `::scroll-button()` rules: (rule index, direction, state, specificity).
        let mut button_rules: Vec<(usize, &str, Option<bool>, Specificity)> = Vec::new();

        let select = self.doc.is_html_element(node, "select");
        let list = select && !is_select_dropdown(self.doc, node);
        let widget = select || self.doc.is_html_element(node, "meter");
        let tree = self.doc.shadow_host(node);
        // Only an assigned light child inherits from a slot other than its DOM parent.
        let assigned = if permission {
            self.doc
                .inheritance_parent(node)
                .filter(|&slot| Some(slot) != self.doc.parent(node) && self.doc.is_html_element(slot, "slot"))
                .and_then(|slot| Some((self.doc.shadow_host(slot)?, slot)))
        } else {
            None
        };
        let parts = parts(self.doc, node);
        let mut found = std::mem::take(&mut self.found);
        found.clear();
        if self.remaining == 0 {
            self.truncated = true;
        } else {
            // The rules of one use of a sheet are of one tree, so its first one tells of all.
            let reaches = |start: usize| {
                let (_, origin, _, host, _) = self.rules[start];
                origin != Origin::Author
                    || tree == host
                    || host == Some(node)
                    || assigned.is_some_and(|(owner, _)| host == Some(owner))
                    || parts.iter().any(|part| part.is_for(host))
            };
            // What it finds pays for its search below.
            let steps = self.index.find(element, !parts.is_empty(), reaches, &mut found);
            self.remaining = self.remaining.saturating_sub(steps);
        }
        'rules: for selectors in found.chunk_by(|a, b| a.0 == b.0) {
            let index = selectors[0].0;
            if index >= self.widget_start && !widget && !in_base_list {
                break;
            }
            let (rule, origin, order, host, layer) = &self.rules[index];
            let slot = assigned.and_then(|(owner, slot)| (*host == Some(owner)).then_some(slot));
            // Otherwise it is here for a part.
            let reached = *origin != Origin::Author || tree == *host || *host == Some(node) || slot.is_some();
            self.matching.shadow_host = host.map(NodeId::index);
            let mut specificities = [None; 18];
            for &(_, place) in selectors {
                let selector = &rule.selectors[place];
                if self.remaining == 0 {
                    self.truncated = true;
                    break 'rules;
                }
                let allowance = self.remaining.min(MAX_SELECTOR_STEPS);
                let mut left = allowance;
                // Match the argument in the light tree, then the slot and its
                // ancestors in the sheet's tree, sharing one selector budget.
                let found = match (slot, selector.slotted_argument()) {
                    _ if selector.part().is_some() => {
                        let mut found = Some(false);
                        for part in parts.iter().filter(|part| part.is_for(*host)) {
                            found = self
                                .matching
                                .match_part(selector, element, part.host, &part.names, &mut left);
                            if found != Some(false) {
                                break;
                            }
                        }
                        found
                    }
                    _ if !reached => {
                        left -= 1;
                        Some(false)
                    }
                    (Some(node), Some(arg)) => {
                        self.matching.shadow_host = None;
                        let matches = search(arg, element, &mut self.matching, &mut left);
                        self.matching.shadow_host = host.map(NodeId::index);
                        if matches == Some(true) {
                            let slot = DomElement { node, ..element };
                            search(selector, slot, &mut self.matching, &mut left)
                        } else {
                            matches
                        }
                    }
                    (None, None) => search(selector, element, &mut self.matching, &mut left),
                    _ => {
                        left -= 1;
                        Some(false)
                    }
                };
                self.remaining -= allowance - left;
                match found {
                    None => self.truncated = true,
                    Some(true) => {
                        let target = match selector.pseudo_element() {
                            None => 0,
                            Some("before") => 1,
                            Some("after") => 2,
                            Some("first-letter") => 4,
                            Some("first-line") => 3,
                            Some("scroll-marker") => 5,
                            Some("scroll-marker:target-current") if marker_current => 5,
                            Some("scroll-marker-group") => 6,
                            // Every column's marker, and the current column's (7, 8).
                            Some("column::scroll-marker") => {
                                specificities[8] = specificities[8].max(Some(selector.specificity));
                                7
                            }
                            Some("column::scroll-marker:target-current") => 8,
                            Some("details-content") => 9,
                            Some("details-content::before") => 10,
                            Some("details-content::after") => 11,
                            Some("details-content::first-line") => 12,
                            Some("details-content::first-letter") => 13,
                            Some("picker-icon") => 14,
                            Some("permission-icon") if permission => 15,
                            Some("interest-button") if invoker => 16,
                            Some("placeholder") if self.doc.attr(node, "placeholder").is_some() => 17,
                            Some(name) if name.starts_with("scroll-button(") => {
                                let (name, state) = match name.split_once(':') {
                                    Some((name, "enabled")) => (name, Some(true)),
                                    Some((name, _)) => (name, Some(false)),
                                    None => (name, None),
                                };
                                let direction = &name["scroll-button(".len()..name.len() - 1];
                                button_rules.push((index, direction, state, selector.specificity));
                                continue;
                            }
                            _ => continue,
                        };
                        specificities[target] = specificities[target].max(Some(selector.specificity));
                    }
                    _ => {}
                }
            }

            let context = if *host == Some(node) || slot.is_some() {
                INNER_TREE
            } else if reached {
                OWN_TREE
            } else {
                let outwards = parts.iter().position(|part| part.outer == *host);
                OWN_TREE + 1 + outwards.map_or(0, |i| i as u32)
            };
            if let Some(specificity) = specificities[4] {
                letter_blocks.push((rule.block.clone(), *origin, specificity, *order, context, *layer));
            }
            if let Some(specificity) = specificities[13] {
                slot_letter_blocks.push((rule.block.clone(), *origin, specificity, *order, context, *layer));
            }
            if let Some(specificity) = specificities[0] {
                for (position, (declaration, importance)) in rule.block.appearance.iter().enumerate() {
                    appearance.push(Applicable {
                        declaration,
                        key: CascadeKey::new(
                            *origin,
                            *importance,
                            context,
                            false,
                            *layer,
                            specificity,
                            *order,
                            index,
                            position,
                        ),
                        padding_pair: None,
                    });
                }
            }
            // Both first-letter targets (4 and 13) keep blocks for layout above.
            let indices = [0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17];
            for (target, i) in targets.iter_mut().zip(indices) {
                let Some(specificity) = specificities[i] else { continue };
                for (position, (declaration, importance)) in rule.block.declarations.iter().enumerate() {
                    target.push(Applicable {
                        declaration,
                        key: CascadeKey::new(
                            *origin,
                            *importance,
                            context,
                            false,
                            *layer,
                            specificity,
                            *order,
                            index,
                            position,
                        ),
                        padding_pair: rule.block.pending_padding_pairs.get(&position).copied(),
                    });
                }
            }
        }
        self.found = found;
        // Pictures have thousands of shapes that no box is made for and that are styled alike:
        // one after the other shares a style, which is large. Elsewhere each element keeps its
        // own, by which its box is found when a style is swapped.
        let around = (computed_appearance, in_base_list);
        let alike = hints.is_empty()
            && style_attribute.is_none()
            && self.doc.attr(node, "contenteditable").is_none()
            && appearance.is_empty()
            && letter_blocks.is_empty()
            && button_rules.is_empty()
            && !invoker
            && targets[1..].iter().all(Vec::is_empty)
            && !targets[0].iter().any(|a| depends_on_element(a.declaration))
            && in_svg_picture(self.doc, node);
        let twin = alike.then(|| targets[0].iter().map(|a| a.key).collect::<Vec<_>>());
        if let (Some(declarations), Some(last)) = (&twin, &self.twin)
            && Arc::ptr_eq(&last.parent, parent)
            && last.around == around
            && last.declarations == *declarations
        {
            return last.styled.clone();
        }
        let [
            mut applicable,
            before,
            after,
            line,
            marker,
            group,
            column,
            column_current,
            slot,
            slot_before,
            slot_after,
            slot_line,
            picker,
            permission_icon,
            interest,
            placeholder,
        ] = targets;
        let widget_rules = if widget {
            let start = applicable.partition_point(|rule| rule.key.rule < self.widget_start);
            applicable.split_off(start)
        } else {
            Vec::new()
        };
        for (position, declaration) in hints.iter().enumerate() {
            applicable.push(Applicable {
                declaration,
                padding_pair: None,
                // below every rule of the author, also those of the element's own shadow tree
                // (css-cascade-5 §6.5)
                key: CascadeKey::new(
                    Origin::Author,
                    Importance::Normal,
                    INNER_TREE,
                    false,
                    BELOW_LAYERS,
                    Specificity::default(),
                    self.hints_order,
                    0,
                    position,
                ),
            });
        }
        if let Some(block) = &style_attribute {
            for (position, (declaration, importance)) in block.appearance.iter().enumerate() {
                appearance.push(Applicable {
                    declaration,
                    padding_pair: None,
                    key: CascadeKey::new(
                        Origin::Author,
                        *importance,
                        OWN_TREE,
                        true,
                        UNLAYERED,
                        Specificity::default(),
                        u32::MAX,
                        0,
                        position,
                    ),
                });
            }
            for (position, (declaration, importance)) in block.declarations.iter().enumerate() {
                applicable.push(Applicable {
                    declaration,
                    padding_pair: block.pending_padding_pairs.get(&position).copied(),
                    // a style attribute outranks every selector of its origin and importance
                    key: CascadeKey::new(
                        Origin::Author,
                        *importance,
                        OWN_TREE,
                        true,
                        UNLAYERED,
                        Specificity::default(),
                        u32::MAX,
                        0,
                        position,
                    ),
                });
            }
        }
        // Hints and the style attribute belong only to the element. Its
        // generated children inherit its computed values and share its
        // substitution charge, including on incremental restyles.
        let allowance = substitutions.remaining;
        let computation = Computation {
            doc: self.doc,
            media: self.media,
            source_heights: Some(self.source_heights),
            rules: &self.rules,
            tree,
            held: Some(&self.held),
        };
        let (mut style, appearance) = computation.compute_animated(
            Some(ElementTarget {
                node,
                rules: appearance,
                appearance: computed_appearance,
                widget_rules,
            }),
            parent,
            root_font,
            metrics,
            substitutions,
            applicable,
        );
        computed_appearance = appearance;
        let base = computed_appearance == ComputedAppearance::BaseSelect;
        let base_select = base && select && !list;
        let base_list = if select { base && list } else { in_base_list };
        // CSS Writing Modes §7.3. An orthogonal inline establishes its own formatting context.
        use crate::properties::{Display, WritingMode};
        if style.display == Display::Inline
            && (style.writing_mode == WritingMode::HorizontalTb) != (parent.writing_mode == WritingMode::HorizontalTb)
        {
            style.display = Display::InlineBlock;
        }
        propagate_decoration(parent, &mut style);
        if permission {
            // The control owns its label, including in a list or flex container.
            use crate::properties::{EmphasisStyle, FontStyle};
            if matches!(style.display, Display::Contents | Display::ListItem | Display::Inline) {
                style.display = Display::InlineBlock;
            }
            style.text_decorations = Default::default();
            style.text_decoration_line = Default::default();
            style.text_shadow.clear();
            style.text_emphasis_style = EmphasisStyle::None;
            style.text_fill_color = crate::Color::CurrentColor;
            style.font_weight = style.font_weight.max(200);
            if matches!(style.font_style, FontStyle::Oblique | FontStyle::ObliqueAngle(_)) {
                style.font_style = FontStyle::Normal;
            }
            let em = style.font_size;
            style.letter_spacing = style.letter_spacing.clamp(-0.05 * em, 0.2 * em);
            style.word_spacing =
                crate::values::ComputedLength::Px(style.word_spacing.resolve(Some(em)).clamp(0., 0.5 * em));
        }
        if let Some(input) = button_layout(self.doc, node) {
            button_style(parent, &mut style, input);
        }
        match input_widget(self.doc, node) {
            Some(InputWidget::TextField) => {
                use crate::properties::Overflow;
                style.text_field = true;
                // HTML §15.5: the single-line editor clips both the value
                // and its placeholder to the padding box. Keep this on the
                // shared field style so focus repaints retain the same clip.
                if style.overflow_x == Overflow::Clip && style.overflow_y == Overflow::Visible {
                    style.overflow_y = Overflow::Clip;
                }
            }
            Some(InputWidget::Mark) if computed_appearance != ComputedAppearance::None => mark_size(parent, &mut style),
            _ => {}
        }
        style.fieldset_layout = self.doc.is_html_element(node, "fieldset");
        // HTML §6.8.1. Missing and invalid contenteditable values inherit.
        style.editable = match self.doc.attr(node, "contenteditable") {
            Some(v) if v.eq_ignore_ascii_case("false") => false,
            Some(v) if v.is_empty() || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("plaintext-only") => {
                true
            }
            _ => parent.editable,
        };
        // css-contain-2 §4.1: `content-visibility: auto` turns on layout, style and
        // paint containment (size containment only while skipped, which is not modelled).
        if style.content_visibility == crate::properties::ContentVisibility::Auto {
            style.contain.any = true;
            style.contain.paint = true;
        }
        let style = Arc::new(style);
        let root_metrics = || metrics(&style);
        let root_font = if self.doc.parent(node) == Some(NodeId::DOCUMENT) {
            Some(RootFont {
                size: style.font_size,
                line_height: style.line_unit(),
                metrics: &root_metrics,
            })
        } else {
            root_font
        };
        let absent = self.absent;
        let mut generated_in = |around: &Arc<ComputedValues>, rules: Vec<Applicable<'_>>| {
            if !absent && !rules.iter().any(|a| a.declaration.id() == Some(LonghandId::Content)) {
                return None;
            }
            let mut child = computation.compute(None, &style, root_font, metrics, substitutions, rules);
            propagate_decoration(around, &mut child);
            (absent || child.content.is_some()).then(|| Arc::new(child))
        };
        // It inherits from the element, but stands beside it, where no line of the element reaches.
        let interest_button = if invoker { generated_in(parent, interest) } else { None };
        let mut generated = |rules| generated_in(&style, rules);
        let before = if permission { None } else { generated(before) };
        let after = if permission { None } else { generated(after) };
        let picker_icon = if base_select { generated(picker) } else { None };
        let scroll_marker = generated(marker);
        // css-multicol-2 §2.1: one marker per column, as many as layout made (one until
        // it has run), the current column's matching `:target-current`.
        let column_markers = generated(column).map(|every| {
            let (count, current) = columns.map_or((1, None), |(n, c)| (n, Some(c)));
            Box::new(ColumnMarkers {
                current_style: generated(column_current).unwrap_or_else(|| every.clone()),
                every,
                count,
                current,
            })
        });
        let scroll_buttons = (!button_rules.is_empty()).then(|| {
            Box::new(std::array::from_fn(|logical| {
                let direction = scroll_button_physical(&style, logical);
                let enabled = scroll_button_enabled(&style, logical);
                let mut rules = Vec::new();
                for &(index, name, state, _) in &button_rules {
                    if !(name == "*" || name == SCROLL_BUTTON_LOGICAL[logical] || name == direction)
                        || state.is_some_and(|s| s != enabled)
                    {
                        continue;
                    }
                    // The most specific of the rule's selectors that matched this button.
                    let specificity = button_rules
                        .iter()
                        .filter(|r| r.0 == index)
                        .filter(|r| r.1 == "*" || r.1 == SCROLL_BUTTON_LOGICAL[logical] || r.1 == direction)
                        .filter(|r| r.2.is_none_or(|s| s == enabled))
                        .map(|r| r.3)
                        .max()
                        .unwrap_or_default();
                    if rules.iter().any(|a: &Applicable<'_>| a.key.rule == index) {
                        continue;
                    }
                    let (rule, origin, order, host, layer) = &self.rules[index];
                    for (position, (declaration, importance)) in rule.block.declarations.iter().enumerate() {
                        rules.push(Applicable {
                            declaration,
                            key: CascadeKey::new(
                                *origin,
                                *importance,
                                if *host == Some(node) { INNER_TREE } else { OWN_TREE },
                                false,
                                *layer,
                                specificity,
                                *order,
                                index,
                                position,
                            ),
                            padding_pair: rule.block.pending_padding_pairs.get(&position).copied(),
                        });
                    }
                }
                generated(rules)
            }))
        });
        let first_letter = |blocks: Vec<_>| {
            (!blocks.is_empty()).then(|| {
                Box::new(LetterRules {
                    blocks,
                    media: self.media,
                })
            })
        };
        // HTML 15.3.13: only a details element has the slot, whatever rules matched.
        let details_content = self.doc.is_html_element(node, "details").then(|| {
            let mut slot = computation.compute(None, &style, root_font, metrics, substitutions, slot);
            propagate_decoration(&style, &mut slot);
            let slot = Arc::new(slot);
            let mut generated = |rules: Vec<Applicable<'_>>| {
                if !rules.iter().any(|a| a.declaration.id() == Some(LonghandId::Content)) {
                    return None;
                }
                let mut child = computation.compute(None, &slot, root_font, metrics, substitutions, rules);
                propagate_decoration(&slot, &mut child);
                child.content.is_some().then(|| Arc::new(child))
            };
            let before = generated(slot_before);
            let after = generated(slot_after);
            let first_line = (!slot_line.is_empty())
                .then(|| Arc::new(computation.compute(None, &slot, root_font, metrics, substitutions, slot_line)));
            Box::new(DetailsContent {
                style: slot,
                before,
                after,
                first_line,
                first_letter: first_letter(slot_letter_blocks),
            })
        });
        // Only a scroll container with a placement has a group (css-overflow-5 §3.1).
        // The root's goes to the viewport, which always scrolls.
        let viewport = self.doc.parent(node) == Some(NodeId::DOCUMENT);
        let has_group = (viewport || style.is_scroll_container())
            && style.scroll_marker_group != crate::properties::ScrollMarkerGroup::None;
        let scroll_marker_group = (has_group && !group.is_empty())
            .then(|| Arc::new(computation.compute(None, &style, root_font, metrics, substitutions, group)));
        let first_line = (!line.is_empty())
            .then(|| Arc::new(computation.compute(None, &style, root_font, metrics, substitutions, line)));
        let permission_icon = permission
            .then(|| Arc::new(computation.compute(None, &style, root_font, metrics, substitutions, permission_icon)));
        // CSS Pseudo §4.4: ::placeholder inherits from the field. Its
        // foreground cascades independently of the entered value, without
        // requiring generated content or changing the field's alignment.
        let placeholder_color = placeholder
            .iter()
            .any(|a| a.declaration.id() == Some(LonghandId::Color))
            .then(|| {
                computation
                    .compute(None, &style, root_font, metrics, substitutions, placeholder)
                    .color
            });
        let styled = StyledElement {
            style,
            appearance: computed_appearance,
            placeholder_color,
            base_select,
            base_list,
            permission_icon,
            interest_button,
            picker_icon,
            before,
            after,
            scroll_marker,
            scroll_marker_group,
            column_markers,
            scroll_buttons,
            details_content,
            first_letter: first_letter(letter_blocks),
            first_line,
            substitution_bytes: allowance - substitutions.remaining,
        };
        if let Some(declarations) = twin {
            self.twin = Some(Twin {
                parent: parent.clone(),
                around,
                declarations,
                // the first one is charged for the storage
                styled: StyledElement {
                    substitution_bytes: 0,
                    ..styled.clone()
                },
            });
        }
        styled
    }
}

/// Whether what the declaration gives may differ between two elements with the same parent:
/// `attr()` and `sibling-index()` are left in these until the element is known.
fn depends_on_element(declaration: &PropertyDeclaration) -> bool {
    matches!(declaration, PropertyDeclaration::WithVariables { .. })
        || matches!(
            declaration.id(),
            Some(L::BackgroundImage | L::MaskImage | L::Content | L::AnimationName)
        )
}

/// Whether the element is a part of an SVG picture, with no language of its own.
fn in_svg_picture(doc: &Document, node: NodeId) -> bool {
    let svg = |n: &NodeId| doc.element(*n).filter(|e| e.name.ns == lhtml_dom::Namespace::Svg);
    svg(&node).is_some_and(|e| e.attrs.iter().all(|a| a.name.local != "lang"))
        && doc
            .ancestors(node)
            .map_while(|n| svg(&n))
            .any(|e| e.name.local == "svg")
}

/// Whether the element may have an `::interest-button` (Open UI, Interest Invokers): a button that
/// is not disabled or a link, with `interestfor`. That names the element to show; whether there is
/// one is not looked at. The pseudo-element is for those who cannot hover over the invoker.
fn interest_invoker(element: DomElement<'_>, states: &ElementStates) -> bool {
    let DomElement { doc, node, .. } = element;
    doc.attr(node, "interestfor").is_some()
        && (element.is_link()
            || doc.is_html_element(node, "button") && !element.has_state(&PseudoClass::Disabled, states))
}

const SCROLL_BUTTON_LOGICAL: [&str; 4] = ["block-start", "inline-start", "inline-end", "block-end"];

/// The physical `::scroll-button()` direction a logical one maps to (css-overflow-5 §2.1).
fn scroll_button_physical(style: &ComputedValues, logical: usize) -> &'static str {
    use crate::properties::{Direction, WritingMode};
    let rtl = style.direction == Direction::Rtl;
    // (block-start, block-end, inline-start, inline-end) for ltr.
    let (bs, be, is, ie) = match style.writing_mode {
        WritingMode::HorizontalTb => ("up", "down", "left", "right"),
        WritingMode::VerticalRl | WritingMode::SidewaysRl => ("right", "left", "up", "down"),
        WritingMode::VerticalLr => ("left", "right", "up", "down"),
        WritingMode::SidewaysLr => ("left", "right", "down", "up"),
    };
    let (is, ie) = if rtl { (ie, is) } else { (is, ie) };
    [bs, is, ie, be][logical]
}

/// Whether a scroll button is `:enabled` (css-overflow-5 §2.2). The box tree is
/// built at the initial scroll position: nothing lies before it, and a scroll
/// container is taken to have more toward its ends.
fn scroll_button_enabled(style: &ComputedValues, logical: usize) -> bool {
    logical >= 2 && style.is_scroll_container()
}

/// HTML §15.5.3 button layout: `Some(true)` for an `input` button (type
/// button, submit or reset), `Some(false)` for a `button` element.
fn button_layout(doc: &Document, node: NodeId) -> Option<bool> {
    if doc.is_html_element(node, "button") {
        return Some(false);
    }
    let kind = doc
        .is_html_element(node, "input")
        .then(|| doc.attr(node, "type"))
        .flatten()?;
    let kind = kind.trim();
    ["button", "submit", "reset"]
        .iter()
        .any(|t| kind.eq_ignore_ascii_case(t))
        .then_some(true)
}

/// What an `input` that is not a button is drawn as, as far as its box depends on it.
enum InputWidget {
    /// One line of text (HTML §15.5.5 and the date and time fields of §15.5.6).
    TextField,
    /// A check box or a radio button (§15.5.10, §15.5.11).
    Mark,
}

fn input_widget(doc: &Document, node: NodeId) -> Option<InputWidget> {
    const OTHERS: [&str; 8] = ["button", "submit", "reset", "image", "file", "range", "color", "hidden"];
    if !doc.is_html_element(node, "input") {
        return None;
    }
    let kind = doc.attr(node, "type").unwrap_or("").trim();
    let is = |t: &&str| kind.eq_ignore_ascii_case(t);
    if ["checkbox", "radio"].iter().any(is) {
        return Some(InputWidget::Mark);
    }
    (!OTHERS.iter().any(is)).then_some(InputWidget::TextField)
}

/// Whether flex or grid may stretch the control: it is an item of theirs. Under `display:
/// contents` it may be one.
fn stretched_item(parent: &ComputedValues, style: &ComputedValues) -> bool {
    use crate::properties::Display;
    let container = matches!(
        parent.display,
        Display::Flex
            | Display::InlineFlex
            | Display::Grid
            | Display::InlineGrid
            | Display::GridLanes
            | Display::InlineGridLanes
            | Display::Contents
    );
    container && !style.position.is_absolute()
}

/// A check box or radio button with no size of its own is 13px each way: a block it stands
/// in does not stretch it, only flex and grid do. One that has a ratio and one size takes
/// the other from them.
fn mark_size(parent: &ComputedValues, style: &mut ComputedValues) {
    use crate::values::{ComputedLength, ComputedLengthOrAuto};
    if stretched_item(parent, style) {
        return;
    }
    let ratio = style.aspect_ratio.map(|r| r.ratio).filter(|r| *r > 0.);
    let px = |v: f32| ComputedLengthOrAuto::Length(ComputedLength::Px(crate::values::clamp_length(v)));
    let from = |size: &ComputedLengthOrAuto, factor: Option<f32>| match (size, factor) {
        (ComputedLengthOrAuto::Length(ComputedLength::Px(v)), Some(factor)) => px(v * factor),
        _ => px(13.),
    };
    if style.width.is_auto() {
        style.width = from(&style.height, ratio);
    }
    if style.height.is_auto() {
        style.height = from(&style.width, ratio.map(f32::recip));
    }
}

/// HTML §15.5.3: a button's contents sit in an anonymous button content box.
/// `inline` lays out as `inline-block`, though the button still takes the
/// decorations of the inline box it sits in (css-text-decor-3 §3; only the
/// nearest one: the others reach layout through its line, not its style). An
/// `input` button keeps that content box under flex and grid too (its value
/// is no item); a flex or grid `button` is that container itself. The
/// content box is centred in the block axis while `align-content` is
/// `normal` (or its initial `stretch`, which a block container treats alike).
/// An inline size of `auto` is the fit-content size, also where a block would
/// fill its container.
fn button_style(parent: &Arc<ComputedValues>, style: &mut ComputedValues, input: bool) {
    use crate::properties::{Alignment, Display, WritingMode};
    use crate::values::{ComputedLengthOrAuto, IntrinsicWidth};
    style.button_layout = true;
    style.display = match style.display {
        Display::Inline => {
            if parent.display == Display::Inline && parent.text_decoration_line != Default::default() {
                style.decoration_block = Some(parent.clone());
            }
            Display::InlineBlock
        }
        Display::InlineFlex | Display::InlineGrid | Display::InlineGridLanes if input => Display::InlineBlock,
        Display::Flex | Display::Grid | Display::GridLanes if input => Display::FlowRoot,
        other => other,
    };
    if matches!(
        style.display,
        Display::Block | Display::InlineBlock | Display::FlowRoot | Display::ListItem
    ) && matches!(style.align_content, Alignment::Normal | Alignment::Stretch)
    {
        style.align_content = Alignment::Center;
    }
    let fills = match style.display {
        Display::Block | Display::FlowRoot | Display::ListItem | Display::Flex | Display::Grid | Display::GridLanes => {
            true
        }
        // A positioned one is a block, whatever it is in a line.
        Display::InlineBlock | Display::InlineFlex | Display::InlineGrid | Display::InlineGridLanes => {
            style.position.is_absolute()
        }
        _ => false,
    };
    if fills && !stretched_item(parent, style) {
        let inline_size = if style.writing_mode == WritingMode::HorizontalTb {
            &mut style.width
        } else {
            &mut style.height
        };
        if inline_size.is_auto() {
            *inline_size = ComputedLengthOrAuto::Intrinsic(IntrinsicWidth::FitContent);
        }
    }
}

/// Track block origins through anonymous boxes. Open inline boxes are
/// handled in layout, except where a block interrupts the inline.
fn propagate_decoration(parent: &Arc<ComputedValues>, style: &mut ComputedValues) {
    use crate::properties::{Display, Float};
    // CSS Display 3 §2.7 and Text Decoration 3 §2: an in-flow flex
    // or grid item is blockified, even when authored as an atomic
    // inline. Its float is ignored. Absolute children are never items.
    let item = parent.display != Display::Contents && stretched_item(parent, style);
    let atomic = style.display.is_inline_level() && style.display != Display::Inline;
    if style.display != Display::Contents
        && (style.position.is_absolute() || !item && (style.float != Float::None || atomic))
    {
        return;
    }
    let block_origin = parent.display != Display::Inline
        || parent.position.is_absolute()
        || parent.float != Float::None
        || (!style.display.is_inline_level() && style.display != Display::Contents);
    style.decoration_block =
        if parent.display != Display::Contents && block_origin && parent.text_decoration_line != Default::default() {
            Some(parent.clone())
        } else {
            parent.decoration_block.clone()
        };
}

struct Computation<'a, 'k> {
    source_heights: Option<&'a HashMap<String, f32>>,
    doc: &'a Document,
    media: MediaContext,
    /// The rules that [`CascadeKey::rule`] counts, and the tree of the element.
    rules: &'a [MatchedRule<'a>],
    tree: Option<NodeId>,
    held: Option<&'a RefCell<HeldKeyframes<'k>>>,
}

const LOGICAL_PROPERTIES: [LonghandId; 28] = [
    L::InlineSize,
    L::BlockSize,
    L::MinInlineSize,
    L::MinBlockSize,
    L::MaxInlineSize,
    L::MaxBlockSize,
    L::ContainIntrinsicInlineSize,
    L::ContainIntrinsicBlockSize,
    L::MarginInlineStart,
    L::MarginInlineEnd,
    L::MarginBlockStart,
    L::MarginBlockEnd,
    L::PaddingInlineStart,
    L::PaddingInlineEnd,
    L::PaddingBlockStart,
    L::PaddingBlockEnd,
    L::BorderInlineStartWidth,
    L::BorderInlineEndWidth,
    L::BorderBlockStartWidth,
    L::BorderBlockEndWidth,
    L::BorderInlineStartStyle,
    L::BorderInlineEndStyle,
    L::BorderBlockStartStyle,
    L::BorderBlockEndStyle,
    L::BorderInlineStartColor,
    L::BorderInlineEndColor,
    L::BorderBlockStartColor,
    L::BorderBlockEndColor,
];

pub(crate) fn physical_id(id: LonghandId, style: &ComputedValues) -> LonghandId {
    use crate::properties::WritingMode as W;
    let vertical = style.writing_mode != W::HorizontalTb;
    let inline_reversed = (style.direction == Direction::Rtl) ^ (style.writing_mode == W::SidewaysLr);
    let inline_start = match (vertical, inline_reversed) {
        (false, false) => 3,
        (false, true) => 1,
        (true, false) => 0,
        (true, true) => 2,
    };
    let block_start = match style.writing_mode {
        W::HorizontalTb => 0,
        W::VerticalLr | W::SidewaysLr => 3,
        W::VerticalRl | W::SidewaysRl => 1,
    };
    // CSS Logical Properties §4.5 maps each border component before comparing
    // cascade priorities, including against physical longhands.
    let border_width = [
        L::BorderTopWidth,
        L::BorderRightWidth,
        L::BorderBottomWidth,
        L::BorderLeftWidth,
    ];
    let border_style = [
        L::BorderTopStyle,
        L::BorderRightStyle,
        L::BorderBottomStyle,
        L::BorderLeftStyle,
    ];
    let border_color = [
        L::BorderTopColor,
        L::BorderRightColor,
        L::BorderBottomColor,
        L::BorderLeftColor,
    ];
    let margin = [L::MarginTop, L::MarginRight, L::MarginBottom, L::MarginLeft];
    let padding = [L::PaddingTop, L::PaddingRight, L::PaddingBottom, L::PaddingLeft];
    match id {
        L::InlineSize if vertical => L::Height,
        L::BlockSize if vertical => L::Width,
        L::MinInlineSize if vertical => L::MinHeight,
        L::MinBlockSize if vertical => L::MinWidth,
        L::MaxInlineSize if vertical => L::MaxHeight,
        L::MaxBlockSize if vertical => L::MaxWidth,
        L::InlineSize => L::Width,
        L::BlockSize => L::Height,
        L::MinInlineSize => L::MinWidth,
        L::MinBlockSize => L::MinHeight,
        L::MaxInlineSize => L::MaxWidth,
        L::MaxBlockSize => L::MaxHeight,
        L::ContainIntrinsicInlineSize if vertical => L::ContainIntrinsicHeight,
        L::ContainIntrinsicBlockSize if vertical => L::ContainIntrinsicWidth,
        L::ContainIntrinsicInlineSize => L::ContainIntrinsicWidth,
        L::ContainIntrinsicBlockSize => L::ContainIntrinsicHeight,
        L::MarginInlineStart => margin[inline_start],
        L::MarginInlineEnd => margin[(inline_start + 2) % 4],
        L::MarginBlockStart => margin[block_start],
        L::MarginBlockEnd => margin[(block_start + 2) % 4],
        L::BorderInlineStartWidth => border_width[inline_start],
        L::BorderInlineEndWidth => border_width[(inline_start + 2) % 4],
        L::BorderBlockStartWidth => border_width[block_start],
        L::BorderBlockEndWidth => border_width[(block_start + 2) % 4],
        L::BorderInlineStartStyle => border_style[inline_start],
        L::BorderInlineEndStyle => border_style[(inline_start + 2) % 4],
        L::BorderBlockStartStyle => border_style[block_start],
        L::BorderBlockEndStyle => border_style[(block_start + 2) % 4],
        L::BorderInlineStartColor => border_color[inline_start],
        L::BorderInlineEndColor => border_color[(inline_start + 2) % 4],
        L::BorderBlockStartColor => border_color[block_start],
        L::BorderBlockEndColor => border_color[(block_start + 2) % 4],
        // CSS Logical Properties §4.4 maps padding using the element's own axes.
        L::PaddingBlockStart => padding[block_start],
        L::PaddingBlockEnd => padding[(block_start + 2) % 4],
        L::PaddingInlineStart => padding[inline_start],
        L::PaddingInlineEnd => padding[(inline_start + 2) % 4],
        _ => id,
    }
}

pub(crate) fn physical_declaration(id: LonghandId, declaration: PropertyDeclaration) -> PropertyDeclaration {
    use PropertyDeclaration as D;
    match declaration {
        D::InlineSize(v) | D::BlockSize(v) if id == L::Width => D::Width(v),
        D::InlineSize(v) | D::BlockSize(v) => D::Height(v),
        D::MinInlineSize(v) | D::MinBlockSize(v) if id == L::MinWidth => D::MinWidth(v),
        D::MinInlineSize(v) | D::MinBlockSize(v) => D::MinHeight(v),
        D::MaxInlineSize(v) | D::MaxBlockSize(v) if id == L::MaxWidth => D::MaxWidth(v),
        D::MaxInlineSize(v) | D::MaxBlockSize(v) => D::MaxHeight(v),
        D::ContainIntrinsicInlineSize(v) | D::ContainIntrinsicBlockSize(v) if id == L::ContainIntrinsicWidth => {
            D::ContainIntrinsicWidth(v)
        }
        D::ContainIntrinsicInlineSize(v) | D::ContainIntrinsicBlockSize(v) => D::ContainIntrinsicHeight(v),
        D::MarginInlineStart(v) | D::MarginInlineEnd(v) | D::MarginBlockStart(v) | D::MarginBlockEnd(v) => match id {
            L::MarginTop => D::MarginTop(v),
            L::MarginRight => D::MarginRight(v),
            L::MarginBottom => D::MarginBottom(v),
            _ => D::MarginLeft(v),
        },
        D::BorderInlineStartWidth(v)
        | D::BorderInlineEndWidth(v)
        | D::BorderBlockStartWidth(v)
        | D::BorderBlockEndWidth(v) => match id {
            L::BorderTopWidth => D::BorderTopWidth(v),
            L::BorderRightWidth => D::BorderRightWidth(v),
            L::BorderBottomWidth => D::BorderBottomWidth(v),
            _ => D::BorderLeftWidth(v),
        },
        D::BorderInlineStartStyle(v)
        | D::BorderInlineEndStyle(v)
        | D::BorderBlockStartStyle(v)
        | D::BorderBlockEndStyle(v) => match id {
            L::BorderTopStyle => D::BorderTopStyle(v),
            L::BorderRightStyle => D::BorderRightStyle(v),
            L::BorderBottomStyle => D::BorderBottomStyle(v),
            _ => D::BorderLeftStyle(v),
        },
        D::BorderInlineStartColor(v)
        | D::BorderInlineEndColor(v)
        | D::BorderBlockStartColor(v)
        | D::BorderBlockEndColor(v) => match id {
            L::BorderTopColor => D::BorderTopColor(v),
            L::BorderRightColor => D::BorderRightColor(v),
            L::BorderBottomColor => D::BorderBottomColor(v),
            _ => D::BorderLeftColor(v),
        },
        D::PaddingInlineStart(v) | D::PaddingInlineEnd(v) | D::PaddingBlockStart(v) | D::PaddingBlockEnd(v) => match id
        {
            L::PaddingTop => D::PaddingTop(v),
            L::PaddingRight => D::PaddingRight(v),
            L::PaddingBottom => D::PaddingBottom(v),
            _ => D::PaddingLeft(v),
        },
        D::CssWide(_, value) => D::CssWide(id, value),
        D::Written(declaration, value) => D::Written(Box::new(physical_declaration(id, *declaration)), value),
        other => other,
    }
}

// When the parent has an absolute keyword, use its neighbour in the
// parse_font_size scale. Off the scale, keep the normal relative factor.
fn relative_keyword(parent: &ComputedValues, size: FontSize) -> Option<FontSize> {
    const SCALE: [f32; 8] = [3. / 5., 3. / 4., 8. / 9., 1., 6. / 5., 3. / 2., 2., 3.];
    let step = match size {
        FontSize::Larger => 1,
        FontSize::Smaller => -1,
        _ => return None,
    };
    let pixels = parent.font_size_keyword?;
    let index = SCALE.iter().position(|&s| keyword_pixels(s) == pixels)?;
    SCALE
        .get(index.checked_add_signed(step)?)
        .copied()
        .map(FontSize::Keyword)
}

/// Substitute an integer attribute as a number only, never as arbitrary CSS.
fn integer_attr(args: &[ComponentValue], doc: &Document, node: NodeId) -> Option<Token> {
    let mut p = ValueParser::new(args);
    let Token::Ident(attr) = p.next_token()? else {
        return None;
    };
    let ComponentValue::Function { name, args } = p.next_value()? else {
        return None;
    };
    let mut ty = ValueParser::new(args);
    if !name.eq_ignore_ascii_case("type")
        || ty.next_token()? != &Token::Delim('<')
        || !ty.keyword("integer")
        || ty.next_token()? != &Token::Delim('>')
        || !ty.is_exhausted()
    {
        return None;
    }
    let fallback = if p.is_exhausted() {
        None
    } else {
        if p.next_token()? != &Token::Comma {
            return None;
        }
        let Token::Number {
            value, integer: true, ..
        } = p.next_token()?
        else {
            return None;
        };
        Some(p.is_exhausted().then_some(*value)?)
    };
    let value = doc
        .attr(node, attr)
        .and_then(|s| s.trim_ascii().parse::<i32>().ok())
        .map(f64::from)
        .or(fallback)?;
    Some(Token::Number {
        value,
        integer: true,
        signed: value < 0.,
    })
}

/// Resolve comparisons of lengths before the ordinary calc parser folds products.
fn size_functions(
    values: &mut [ComponentValue],
    doc: &Document,
    node: Option<NodeId>,
    cx: &LengthContext<'_>,
) -> Option<()> {
    for v in values {
        if let ComponentValue::Block { contents, .. } = v {
            size_functions(contents, doc, node, cx)?;
            continue;
        }
        let ComponentValue::Function { name, args } = v else {
            continue;
        };
        if name.eq_ignore_ascii_case("attr") {
            *v = ComponentValue::Token(integer_attr(args, doc, node?)?);
            continue;
        }
        size_functions(args, doc, node, cx)?;
        let max = name.eq_ignore_ascii_case("max");
        if max || name.eq_ignore_ascii_case("min") {
            let mut p = ValueParser::new(args);
            let mut px = p.length_sum()?.to_px(cx);
            while !p.is_exhausted() {
                if p.next_token()? != &Token::Comma {
                    return None;
                }
                let next = p.length_sum()?.to_px(cx);
                px = if max { px.max(next) } else { px.min(next) };
            }
            *v = ComponentValue::Token(Token::Dimension {
                value: px.into(),
                unit: "px".into(),
                integer: false,
            });
        }
    }
    Some(())
}

impl<'k> Computation<'_, 'k> {
    fn compute<'d>(
        &self,
        target: Option<ElementTarget<'d>>,
        parent: &ComputedValues,
        root_font: Option<RootFont<'_>>,
        metrics: &dyn Fn(&ComputedValues) -> FontUnitMetrics,
        substitutions: &mut SubstitutionBudget,
        applicable: Vec<Applicable<'d>>,
    ) -> ComputedValues
    where
        'k: 'd,
    {
        self.compute_animated(target, parent, root_font, metrics, substitutions, applicable)
            .0
    }

    /// The style, and again with what its animations that hold still add to it, and the element's
    /// `appearance`.
    fn compute_animated<'d>(
        &self,
        target: Option<ElementTarget<'d>>,
        parent: &ComputedValues,
        root_font: Option<RootFont<'_>>,
        metrics: &dyn Fn(&ComputedValues) -> FontUnitMetrics,
        substitutions: &mut SubstitutionBudget,
        mut applicable: Vec<Applicable<'d>>,
    ) -> (ComputedValues, ComputedAppearance)
    where
        'k: 'd,
    {
        let once = |target, substitutions: &mut SubstitutionBudget, applicable| {
            self.compute_once(target, parent, root_font, metrics, substitutions, applicable)
        };
        let animated = applicable
            .iter()
            .any(|a| a.declaration.id() == Some(LonghandId::AnimationName));
        let Some(held) = self.held.filter(|held| animated && !held.borrow().is_empty()) else {
            return once(target, substitutions, applicable);
        };
        let before = substitutions.clone();
        let computed = once(target.clone(), substitutions, applicable.clone());
        let held = held.borrow_mut().of(&computed.0);
        if held.is_empty() {
            return computed;
        }
        *substitutions = before;
        applicable.extend(
            held.into_iter()
                .enumerate()
                .map(|(position, (declaration, padding_pair))| Applicable {
                    declaration,
                    key: CascadeKey {
                        origin: ANIMATED,
                        inline: false,
                        layer: UNLAYERED,
                        specificity: Specificity::default(),
                        order: 0,
                        rule: 0,
                        position,
                    },
                    padding_pair,
                }),
        );
        once(target, substitutions, applicable)
    }

    fn compute_once<'d>(
        &self,
        target: Option<ElementTarget<'d>>,
        parent: &ComputedValues,
        root_font: Option<RootFont<'_>>,
        metrics: &dyn Fn(&ComputedValues) -> FontUnitMetrics,
        substitutions: &mut SubstitutionBudget,
        mut applicable: Vec<Applicable<'d>>,
    ) -> (ComputedValues, ComputedAppearance) {
        let node = target.as_ref().map(|target| target.node);
        applicable.sort_by_key(|a| a.key);

        // the winner of each longhand, and the custom properties this element declares, in
        // cascade order
        let mut winners = vec![None; LonghandId::ALL.len()];
        let mut declared = BTreeMap::new();
        for (order, a) in applicable.iter().enumerate() {
            match a.declaration {
                PropertyDeclaration::Custom(name, value) => {
                    declared.insert(name, value);
                }
                declaration => {
                    if let Some(id) = declaration.id() {
                        winners[id.index()] = Some(order);
                    }
                }
            }
        }
        // an element that declares none shares its parent's map (most elements: the map is
        // not copied per element); one that does copies it, adds its own, and substitutes
        // those that refer to others once all are known (a cycle or a missing reference
        // makes the property invalid: removed). The parent's values are substituted already.
        let custom = if declared.is_empty()
            || !substitutions.reserve_keys(parent.custom.keys().chain(declared.keys().copied()))
        {
            parent.custom.clone()
        } else {
            let mut custom: BTreeMap<String, Arc<Vec<crate::syntax::ComponentValue>>> = (*parent.custom).clone();
            use crate::stylesheet::{WORD_SPACE_TRANSFORM, WordSpaceTransform};
            let has_transform = declared.keys().any(|name| name.as_str() == WORD_SPACE_TRANSFORM);
            for (name, value) in &declared {
                custom.insert((*name).clone(), (*value).clone());
            }
            // Resolve against the same unmodified map. Borrow names and
            // collect the changes so we never clone a second map of keys.
            let pending: Vec<_> = declared
                .into_iter()
                .filter(|(_, value)| crate::properties::contains_var(value))
                .map(|(name, _)| (name, substitutions.substitute(&custom[name], &custom, 1)))
                .collect();
            for (name, resolved) in pending {
                if let Some(value) = resolved {
                    *custom.get_mut(name).unwrap() = Arc::new(value);
                } else {
                    custom.remove(name);
                }
            }
            // Explicit inheritance and values invalid after substitution both
            // use the parent's computed transform. 'initial' parses as 'none'.
            if has_transform
                && custom
                    .get(WORD_SPACE_TRANSFORM)
                    .and_then(|v| WordSpaceTransform::parse(v))
                    .is_none()
            {
                if let Some(inherited) = parent.custom.get(WORD_SPACE_TRANSFORM) {
                    custom.insert(WORD_SPACE_TRANSFORM.into(), inherited.clone());
                } else {
                    custom.remove(WORD_SPACE_TRANSFORM);
                }
            }
            Arc::new(custom)
        };

        // This block has the type selector specificity of the normal select UA rule
        // and follows it within the built-in sheet.
        let base_rule_index = usize::MAX;
        let unconditional = applicable.len();
        let mut appearance = ComputedAppearance::Auto;
        let base_select = target.is_some_and(|target| {
            appearance = resolve_appearance(target.rules, target.appearance, &custom, substitutions);
            let base = appearance == ComputedAppearance::BaseSelect;
            let enabled = if self.doc.is_html_element(target.node, "meter") {
                appearance != ComputedAppearance::None
            } else {
                base
            };
            if enabled {
                applicable.extend(target.widget_rules);
            }
            base && self.doc.is_html_element(target.node, "select")
        });
        let dropdown = base_select && node.is_some_and(|n| is_select_dropdown(self.doc, n));
        if base_select {
            let defaults = if dropdown {
                base_select_style()
            } else {
                crate::ua::base_list_style()
            };
            for (position, (declaration, importance)) in defaults.declarations.iter().enumerate() {
                applicable.push(Applicable {
                    declaration,
                    padding_pair: None,
                    key: CascadeKey::new(
                        Origin::UserAgent,
                        *importance,
                        OWN_TREE,
                        false,
                        UNLAYERED,
                        Specificity(0, 0, 1),
                        0,
                        base_rule_index,
                        position,
                    ),
                });
            }
        }
        if applicable.len() != unconditional {
            applicable.sort_by_key(|a| a.key);
            for (order, rule) in applicable.iter().enumerate() {
                if let Some(id) = rule.declaration.id() {
                    winners[id.index()] = Some(order);
                }
            }
        }

        let mut style = ComputedValues::initial();
        // An important rollback also removes the animation, even if it exposes a normal winner.
        let important = |id: L| winners[id.index()].is_some_and(|i| applicable[i].key.origin.0 > ANIMATED.0);
        style.important_opacity = important(L::Opacity);
        style.important_filter = important(L::Filter);
        style.important_backdrop_filter = important(L::BackdropFilter);
        for &id in LonghandId::ALL {
            if id.inherited() && (id != LonghandId::FontFamily || substitutions.reserve_families(&parent.font_family)) {
                style.copy_property(parent, id);
            }
        }
        style.custom = custom;
        style.font_rules = parent.font_rules.clone();
        // An inherited `from-font` is the parent's number, not this element's face's.
        if let crate::properties::FontSizeAdjust::FromFont(m) = style.font_size_adjust {
            style.font_size_adjust = crate::properties::FontSizeAdjust::FromFontInherited(m);
        }
        // A namespaced xml:lang takes precedence. An explicitly empty attribute
        // makes the language unknown, even when an ancestor declared one.
        let lang = node.and_then(|id| self.doc.element(id)).and_then(|e| {
            e.attrs
                .iter()
                .find(|a| a.name.ns == Some(lhtml_dom::Namespace::Xml) && a.name.local == "lang")
                .map(|a| a.value.as_str())
                .or_else(|| e.attr("lang"))
        });
        style.language = match lang {
            Some("") => None,
            Some(tag) => Some(Arc::from(tag)),
            None => parent.language.clone(),
        };
        let quirks_mode = self.doc.quirks_mode();
        let mut cx = ComputeContext {
            parent,
            lengths: LengthContext {
                font_metrics: &|| metrics(parent),
                font_size: parent.font_size,
                root_font: if node.is_some_and(|n| self.doc.parent(n) == Some(NodeId::DOCUMENT)) {
                    None
                } else {
                    root_font
                },
                line_height: parent.line_unit(),
                viewport_width: self.media.width,
                viewport_height: self.media.height,
            },
            quirks_mode,
            color_scheme: parent.color_scheme.used(self.media.color_scheme),
        };
        let units = OnceCell::new();
        let mut resolve = |id: L, winner: &mut Option<usize>, style: &ComputedValues, lengths: &LengthContext| {
            while let Some(order) = *winner {
                let rule = &applicable[order];
                let resolved = match (rule.declaration, rule.padding_pair) {
                    (PropertyDeclaration::WithVariables { id, value, .. }, Some(axis)) => {
                        let value = substitutions.substitute(value, &style.custom, 0)?;
                        parse_padding_pair(&value, quirks_mode, axis)
                            .ok()?
                            .into_iter()
                            .find(|declaration| declaration.id() == Some(*id))?
                    }
                    (PropertyDeclaration::WithVariables { id, shorthand, value }, None)
                        if *shorthand == Some(ShorthandId::Background)
                            || matches!(id, L::BackgroundImage | L::Content) =>
                    {
                        let value = substitutions.substitute(value, &style.custom, 0)?;
                        let name = shorthand.map_or_else(|| id.name(), ShorthandId::name);
                        parse_declaration(name, &value, quirks_mode)
                            .ok()?
                            .into_iter()
                            .find(|declaration| declaration.id() == Some(*id))?
                    }
                    (PropertyDeclaration::WithVariables { id, shorthand, value }, None)
                        if shorthand.is_none()
                            && matches!(
                                id,
                                L::Width
                                    | L::Height
                                    | L::MinWidth
                                    | L::MinHeight
                                    | L::MaxWidth
                                    | L::MaxHeight
                                    | L::InlineSize
                                    | L::BlockSize
                                    | L::MinInlineSize
                                    | L::MinBlockSize
                                    | L::MaxInlineSize
                                    | L::MaxBlockSize
                            ) =>
                    {
                        let mut values = substitutions.substitute(value, &style.custom, 0)?;
                        // Preserve percentage comparisons and CSS-wide keywords after var().
                        if let Ok(mut parsed) = parse_declaration(id.name(), &values, quirks_mode) {
                            parsed.pop()?
                        } else {
                            let lengths = LengthContext {
                                font_metrics: &|| *units.get_or_init(|| metrics(style)),
                                ..*lengths
                            };
                            size_functions(&mut values, self.doc, node, &lengths)?;
                            parse_declaration(id.name(), &values, quirks_mode).ok()?.pop()?
                        }
                    }
                    (PropertyDeclaration::WithVariables { id, shorthand, value }, None) => {
                        substitutions.resolve(*id, *shorthand, value, &style.custom, quirks_mode)?
                    }
                    (PropertyDeclaration::FontFamily(families), _) if !substitutions.reserve_families(families) => {
                        return None;
                    }
                    (other, _) => other.clone(),
                };
                // Substitution can itself yield a rollback.
                let rollback = match resolved {
                    PropertyDeclaration::CssWide(_, CssWideKeyword::Revert) => Rollback::Origin,
                    PropertyDeclaration::CssWide(_, CssWideKeyword::RevertLayer) => Rollback::Layer,
                    _ => return Some(resolved),
                };
                *winner = applicable[..order].iter().rposition(|a| {
                    a.key.remains(&rule.key, rollback)
                        && a.declaration
                            .id()
                            .is_some_and(|candidate| physical_id(candidate, style) == id)
                });
            }
            None
        };
        // Font properties first. A font-relative font-size uses the parent face and
        // size; other lengths use this element's selected face at its computed size.
        let early_properties = [
            LonghandId::Direction,
            LonghandId::WritingMode,
            LonghandId::ColorScheme,
            LonghandId::FontSize,
            LonghandId::FontSizeAdjust,
            LonghandId::FontFamily,
            LonghandId::FontWeight,
            LonghandId::FontStyle,
            LonghandId::FontStretch,
            LonghandId::FontVariationSettings,
            LonghandId::FontOpticalSizing,
        ];
        for id in early_properties {
            let mut winner = winners[id.index()].take();
            if let Some(mut declaration) = resolve(id, &mut winner, &style, &cx.lengths) {
                // The inherited font list was already budgeted above. A CSS-wide
                // keyword, even via var(), must not bypass a refused copy.
                if let PropertyDeclaration::CssWide(LonghandId::FontFamily, keyword) = &declaration
                    && *keyword != CssWideKeyword::Initial
                {
                    continue;
                }
                if let PropertyDeclaration::FontSize(size) = &mut declaration
                    && let Some(keyword) = relative_keyword(parent, *size)
                {
                    *size = keyword;
                }
                style.record_first_line_font(id, &declaration);
                style.apply(&declaration, &cx);
                if id == LonghandId::FontSizeAdjust
                    && let crate::properties::FontSizeAdjust::FromFont(m) = style.font_size_adjust
                    && !matches!(declaration, PropertyDeclaration::FontSizeAdjust(_))
                {
                    style.font_size_adjust = crate::properties::FontSizeAdjust::FromFontInherited(m);
                }
            }
        }
        // Generic fixed-pitch text has a separate medium size. Only
        // keyword sizes follow a family switch, never explicit lengths.
        if let Some(pixels) = style.font_size_keyword {
            use crate::properties::{FontFamily, GenericFamily};
            let mono = matches!(
                style.font_family.first(),
                Some(FontFamily::Generic(GenericFamily::Monospace))
            );
            // At medium, 0.8em gives the fixed renderer's 5/8-em cell
            // the same advance as the proportional default's 1/2-em cell.
            style.font_size = pixels * if mono { 0.8 } else { 1. };
        }
        style.source_x_height = None;
        if let Some(heights) = self.source_heights
            && !heights.is_empty()
            && matches!(
                style.font_size_adjust,
                crate::properties::FontSizeAdjust::ExHeight(_)
                    | crate::properties::FontSizeAdjust::FromFont(crate::properties::FontSizeAdjustMetric::ExHeight)
                    | crate::properties::FontSizeAdjust::FromFontInherited(
                        crate::properties::FontSizeAdjustMetric::ExHeight
                    )
            )
            && let Some(crate::properties::FontFamily::Named(name)) = style.font_family.first()
            && name.len() <= 256
        {
            style.source_x_height = heights.get(&name.to_ascii_lowercase()).copied();
        }
        cx.lengths.font_size = style.font_size;
        cx.color_scheme = style.color_scheme.used(self.media.color_scheme);
        // `lh` (CSS Values 4 §6.1.1) needs the used line height: resolve it next,
        // against the parent's, then let every later length see this element's.
        let mut winner = winners[LonghandId::LineHeight.index()].take();
        if let Some(declaration) = resolve(LonghandId::LineHeight, &mut winner, &style, &cx.lengths) {
            style.record_first_line_font(LonghandId::LineHeight, &declaration);
            style.apply(&declaration, &cx);
        }
        cx.lengths.line_height = style.line_unit();
        // Flow-relative properties compete with the physical property in this writing mode.
        for logical in LOGICAL_PROPERTIES {
            let physical = physical_id(logical, &style);
            winners[physical.index()] = winners[physical.index()].max(winners[logical.index()].take());
        }
        for &id in LonghandId::ALL {
            let winner = &mut winners[id.index()];
            if winner.is_none() {
                continue;
            }
            match resolve(id, winner, &style, &cx.lengths) {
                Some(declaration) => {
                    let declaration = if declaration.id() == Some(id) {
                        declaration
                    } else {
                        physical_declaration(id, declaration)
                    };
                    style.apply_with_metrics(&declaration, &cx, &|s| *units.get_or_init(|| metrics(s)));
                    // An inherited name keeps the tree it was said in.
                    if let (PropertyDeclaration::AnimationName(_), Some(order)) = (&declaration, *winner) {
                        let key = &applicable[order].key;
                        style.animation_tree = if key.inline {
                            self.tree
                        } else {
                            self.rules.get(key.rule).and_then(|rule| rule.3)
                        };
                    }
                }
                // invalid at computed-value time: unset
                None => {
                    if id.inherited() {
                        style.copy_property(parent, id);
                    } else {
                        style.reset_property(id);
                    }
                }
            }
        }
        if let Some(e) = node.and_then(|n| self.doc.element(n))
            && e.name.ns == lhtml_dom::Namespace::Html
            && let Some(width) = crate::hints::text_control_width(e)
        {
            style.text_control_width = Some(width.to_px(&crate::values::LengthContext {
                font_metrics: &|| *units.get_or_init(|| metrics(&style)),
                ..cx.lengths
            }));
        }
        // HTML §15.3.8. A th centers text when its inherited alignment is
        // start. A cascaded alignment (including inherit) takes precedence.
        use crate::properties::TextAlign;
        if winners[L::TextAlign.index()].is_none()
            && parent.text_align == TextAlign::Start
            && node.is_some_and(|node| self.doc.is_html_element(node, "th"))
        {
            style.text_align = TextAlign::Center;
        }
        // The switch track is twice the mark's inline size. Use the resolved
        // writing mode to put this UA default on the appropriate physical axis.
        if let Some(node) = node
            && self.doc.is_html_element(node, "input")
            && self.doc.attr(node, "switch").is_some()
            && self
                .doc
                .attr(node, "type")
                .is_some_and(|t| t.eq_ignore_ascii_case("checkbox"))
        {
            use crate::properties::WritingMode;
            use crate::values::{ComputedLength, ComputedLengthOrAuto};
            let (axis, size) = if style.writing_mode == WritingMode::HorizontalTb {
                (L::Width, &mut style.width)
            } else {
                (L::Height, &mut style.height)
            };
            if winners[axis.index()].is_none() {
                *size = ComputedLengthOrAuto::Length(ComputedLength::Px(26.));
            }
        }
        if dropdown {
            use crate::properties::WritingMode;
            use crate::values::{ComputedLengthOrAuto, clamp_length};
            let block = if style.writing_mode == WritingMode::HorizontalTb {
                L::MinHeight
            } else {
                L::MinWidth
            };
            let ua_minimum = |id: L| winners[id.index()].is_some_and(|i| applicable[i].key.rule == base_rule_index);
            let minimum = |axis| {
                if axis != block {
                    return ComputedLengthOrAuto::AutoMin(24.);
                }
                let line = cx.lengths.line_height.to_px(|| metrics(&style));
                ComputedLengthOrAuto::AutoMin(clamp_length(line.max(24.)))
            };
            let [width, height] = [L::MinWidth, L::MinHeight].map(|id| ua_minimum(id).then(|| minimum(id)));
            if let Some(width) = width {
                style.min_width = width;
            }
            if let Some(height) = height {
                style.min_height = height;
            }
        }
        // In lanes, normal only stretches across tracks. Preserve the
        // distinction from explicit stretch until the lane axis is known.
        use crate::properties::{Alignment, Display};
        if matches!(style.display, Display::GridLanes | Display::InlineGridLanes) {
            if winners[L::AlignItems.index()].is_none() {
                style.align_items = Alignment::Normal;
            }
            if winners[L::JustifyItems.index()].is_none() {
                style.justify_items = Alignment::Normal;
            }
        }
        // A vertical legacy box flows its contents as a block does, which
        // -webkit-line-clamp needs; any other is a flex container.
        let legacy = matches!(style.display, Display::WebkitBox | Display::WebkitInlineBox);
        if legacy && !style.webkit_box_vertical {
            style.legacy_flex = true;
            style.align_items = style.webkit_box_align;
        }
        if parent.legacy_flex {
            style.align_self = Alignment::Auto;
        }
        style.display = match (style.display, style.webkit_box_vertical) {
            (Display::WebkitBox, true) => Display::Block,
            (Display::WebkitBox, false) => Display::Flex,
            (Display::WebkitInlineBox, true) => Display::InlineBlock,
            (Display::WebkitInlineBox, false) => Display::InlineFlex,
            (other, _) => other,
        };
        // Layout blockifies a fieldset's rendered legend and places its
        // direct ruby annotations in block flow. Those boxes use normal text
        // sizing unless a font size was explicitly supplied.
        let display = style.display;
        if display == Display::RubyText
            && node
                .and_then(|node| self.doc.parent(node).map(|parent| (node, parent)))
                .is_some_and(|(node, parent)| {
                    (self.doc.is_html_element(node, "legend") && self.doc.is_html_element(parent, "fieldset"))
                        || (self.doc.is_html_element(parent, "legend")
                            && self
                                .doc
                                .parent(parent)
                                .is_some_and(|node| self.doc.is_html_element(node, "fieldset")))
                })
        {
            style.display = Display::Block;
        }
        style.finish();
        style.display = display;
        style.within_transform = style.is_transformed() || parent.within_transform;
        for (i, id) in [L::BackgroundPositionX, L::BackgroundPositionY].into_iter().enumerate() {
            if winners[id.index()] > winners[L::BackgroundPosition.index()] {
                for pos in Arc::make_mut(&mut style.background_position.0) {
                    pos[i] = [style.background_position_x, style.background_position_y][i];
                }
            }
        }
        style.query_size = parent.query_size;
        for (i, size) in [parent.width, parent.height]
            .into_iter()
            .enumerate()
            .take(parent.container_type as usize)
        {
            style.query_size[i] = size.resolve(None);
        }
        use crate::properties::BackgroundSource;
        let mut layers = style.background_image.0.iter().chain(style.mask_image.0.iter());
        let line = if layers.any(|layer| matches!(layer, Some(BackgroundSource::ContextGradient(_)))) {
            style.line_unit().to_px(|| metrics(&style))
        } else {
            0.
        };
        // Inherited layers are already resolved and charged to the parent.
        for images in [&mut style.background_image, &mut style.mask_image] {
            let Some(layers) = Arc::get_mut(&mut images.0) else {
                continue;
            };
            for layer in layers {
                if let Some(BackgroundSource::ContextGradient(value)) = layer {
                    use crate::values::{GradientContext, ValueParser, parse_gradient, resolve_gradient_tokens};
                    // Charge tree walks to the document budget and share one index
                    // among all occurrences in the same gradient.
                    let index = std::cell::OnceCell::new();
                    let allowance = substitutions.remaining;
                    let visited = std::cell::Cell::new(0);
                    let sibling = || {
                        *index.get_or_init(|| {
                            1 + std::iter::successors(node, |&n| self.doc.prev_sibling(n))
                                .skip(1)
                                .take(allowance)
                                .inspect(|_| visited.set(visited.get() + 1))
                                .filter(|&n| self.doc.is_element(n))
                                .count()
                        })
                    };
                    let context = GradientContext {
                        color: style.color,
                        line,
                        container: [
                            style.query_size[0].unwrap_or(self.media.width),
                            style.query_size[1].unwrap_or(self.media.height),
                        ],
                        sibling: &sibling,
                    };
                    resolve_gradient_tokens(Arc::make_mut(value), Some(&context));
                    substitutions.remaining -= visited.get();
                    *layer = parse_gradient(&mut ValueParser::new(std::slice::from_ref(value.as_ref())))
                        .map(|g| BackgroundSource::Gradient(Arc::new(g.compute(&cx.lengths))));
                }
                if let Some(BackgroundSource::Gradient(g)) = layer {
                    let cost = size_of_val(g.as_ref()) + size_of_val(g.stops.as_slice());
                    if let Some(left) = substitutions.remaining.checked_sub(cost) {
                        substitutions.remaining = left;
                    } else {
                        *layer = None;
                    }
                }
            }
        }
        (style, appearance)
    }
}
