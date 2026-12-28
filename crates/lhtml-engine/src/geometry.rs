//! Where the laid-out page's nodes are, by the rules of CSSOM View: a node's boxes, its offset parent, its client and
//! scroll sizes, and scrolling a box or the page to a position or to an element.
//!
//! Lengths are CSS px and not rounded. Two coordinate systems are used. *Layout* coordinates start at the canvas's
//! origin and leave out every transform and scroll position. *Viewport* coordinates are where a box is seen: moved by
//! the scroll containers around it, by the page's own scroll position and by every transform.

use std::collections::HashMap;

use lhtml_css::properties::{Direction, Display, Float, Position, WritingMode};
use lhtml_display_list::{Sides, sticky_offset};
use lhtml_dom::{Document, NodeData, NodeId, QuirksMode};
use lhtml_layout::{Affine, BoxFragment, Fragment, FragmentKind, FragmentTree, Point, Rect};
use lhtml_text::TextSystem;

use crate::{DocumentSession, Engine, markers, on_engine_stack};

/// One box of a node: its only one, or its piece on one line or in one column.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeBox {
    /// In layout coordinates. A text has one rectangle, given three times.
    pub border: Rect,
    pub padding: Rect,
    pub content: Rect,
    /// The border box in viewport coordinates: the smallest upright rectangle around it.
    pub seen: Rect,
    pub kind: NodeBoxKind,
}

/// What a resolved value takes from an element's first box, in layout coordinates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placed {
    pub margin: lhtml_layout::Edges,
    /// The containing block: what percentages and insets count from.
    pub around: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeBoxKind {
    /// A block, an atomic inline or a replaced element.
    Box,
    /// A piece of an inline box.
    Inline,
    /// A block that splits the inline box it is in; the block has the same box of its own.
    Split,
    /// A piece of text.
    Text,
}

/// An element's scrolling area and where it is scrolled to. Positions are those of CSSOM View: zero is where the
/// contents start, so they run below zero where contents reach before that (right to left, reversed).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollBox {
    pub width: f32,
    pub height: f32,
    pub position: (f32, f32),
    pub least: (f32, f32),
    pub most: (f32, f32),
}

/// Where [`Engine::scroll_into_view`] puts an element in each scrollport, on one axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollAlign {
    Start,
    Center,
    End,
    /// The nearer edge, or nowhere when the element is in view.
    Nearest,
}

/// A scroll container on the way to a node.
#[derive(Clone, Copy, Debug)]
struct Frame {
    node: NodeId,
    parent: Option<usize>,
    /// Whether the page's own scroll position moves it.
    on_page: bool,
    /// Its scrollport in viewport coordinates.
    port: Rect,
    offset: (f32, f32),
    origin: (f32, f32),
    range: (f32, f32),
}

#[derive(Clone, Copy, Debug)]
struct Piece {
    shown: NodeBox,
    /// The scroll containers it is in: an index of [`Geometry::frames`].
    frame: Option<usize>,
    on_page: bool,
    /// Whether the box holds absolutely positioned descendants.
    holds: bool,
}

/// Every node's boxes, found in one walk and kept until the page is drawn again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Geometry {
    pieces: HashMap<NodeId, Vec<Piece>>,
    frames: Vec<Frame>,
    /// The scroll container each element is.
    own: HashMap<NodeId, usize>,
    placed: HashMap<NodeId, Placed>,
    /// Where texts that are no node of the document are seen: the element they were made for, their style's address
    /// (which tells `::before` from `::after`) and the place.
    generated: HashMap<NodeId, Vec<(usize, Rect)>>,
}

/// The place of a box's children on the way down.
#[derive(Clone, Copy)]
struct Space {
    /// The content box's origin in layout coordinates.
    laid: Point,
    /// The same as scrolled, before `map`.
    seen: Point,
    map: Affine,
    holder: Holder,
    absolute: Holder,
    fixed: Holder,
    /// What a sticky child keeps within, as `seen`.
    block: Rect,
    /// The containing blocks in layout coordinates: of a child in flow, of an absolutely
    /// positioned one and of a fixed one.
    around: [Rect; 3],
}

/// What a box is moved and held by: the scroll containers of its containing block's.
#[derive(Clone, Copy)]
struct Holder {
    scroll: (f32, f32),
    frame: Option<usize>,
    port: Option<Rect>,
    on_page: bool,
}

struct Walk<'a> {
    doc: &'a Document,
    styles: &'a lhtml_css::StyleMap,
    viewport: Rect,
    out: Geometry,
}

fn moved(p: Point, r: Rect) -> Point {
    Point {
        x: p.x + r.x,
        y: p.y + r.y,
    }
}

fn at(r: Rect, p: Point) -> Rect {
    r.translate(p.x, p.y)
}

impl Walk<'_> {
    fn list(&mut self, list: &[Fragment], space: Space, holder: Option<NodeId>) {
        for f in list {
            match f {
                Fragment::Box(b) => self.one(b, space, holder),
                Fragment::Line(l) => {
                    let space = Space {
                        laid: moved(space.laid, l.rect),
                        seen: moved(space.seen, l.rect),
                        ..space
                    };
                    self.list(&l.children, space, holder);
                }
                Fragment::Text(t) => {
                    if let Some(node) = t.node.filter(|&n| self.doc.text(n).is_some()) {
                        let laid = at(t.rect, space.laid);
                        self.add(
                            node,
                            NodeBox {
                                border: laid,
                                padding: laid,
                                content: laid,
                                seen: space.map.bounds(at(t.rect, space.seen)),
                                kind: NodeBoxKind::Text,
                            },
                            space.holder,
                            false,
                        );
                    } else if let Some(node) = t.node {
                        let seen = space.map.bounds(at(t.rect, space.seen));
                        let style = std::sync::Arc::as_ptr(&t.style) as usize;
                        self.out.generated.entry(node).or_default().push((style, seen));
                    }
                }
            }
        }
    }

    fn add(&mut self, node: NodeId, shown: NodeBox, holder: Holder, holds: bool) {
        self.out.pieces.entry(node).or_default().push(Piece {
            shown,
            frame: holder.frame,
            on_page: holder.on_page,
            holds,
        });
    }

    /// The inline boxes a block splits: the elements between it and the box around it.
    fn split(&mut self, node: NodeId, shown: NodeBox, holder: Holder, around: Option<NodeId>) {
        let mut up = self.doc.parent(node);
        while let Some(id) = up.filter(|&id| Some(id) != around && self.doc.is_element(id)) {
            let inline = self.styles.get(id).is_some_and(|s| s.display == Display::Inline);
            let empty = shown.border.width == 0. || shown.border.height == 0.;
            if inline && !empty {
                let shown = NodeBox {
                    kind: NodeBoxKind::Split,
                    ..shown
                };
                self.add(id, shown, holder, false);
            }
            up = self.doc.parent(id);
        }
    }

    fn one(&mut self, b: &BoxFragment, mut space: Space, around: Option<NodeId>) {
        // An absolutely positioned box moves with its containing block, past the scroll containers between them.
        let holder = match b.style.position {
            Position::Absolute => space.absolute,
            Position::Fixed => space.fixed,
            _ => space.holder,
        };
        space.seen.x += space.holder.scroll.0 - holder.scroll.0;
        space.seen.y += space.holder.scroll.1 - holder.scroll.1;
        space.holder = holder;
        if b.style.position == Position::Sticky {
            let shift = self.stuck(b, &space);
            space.laid = moved(space.laid, shift);
            space.seen = moved(space.seen, shift);
        }
        if let Some(own) = b.transform_at(space.seen.x, space.seen.y) {
            space.map = space.map.then(&own);
        }
        let drawn = b.kind != FragmentKind::AnonymousBlock;
        let holds = b.holds_absolute();
        if drawn && let Some(node) = b.node.filter(|&n| self.doc.is_element(n)) {
            let shown = |r: Rect, kind| NodeBox {
                border: at(r, space.laid),
                padding: at(b.padding_box(), space.laid),
                content: at(b.content, space.laid),
                seen: space.map.bounds(at(r, space.seen)),
                kind,
            };
            let kind = if b.kind == FragmentKind::Inline {
                NodeBoxKind::Inline
            } else {
                NodeBoxKind::Box
            };
            let whole = shown(b.border_box(), kind);
            self.add(node, whole, holder, holds);
            let block = match b.style.position {
                Position::Absolute => space.around[1],
                Position::Fixed => space.around[2],
                _ => space.around[0],
            };
            self.out.placed.entry(node).or_insert(Placed {
                margin: b.margin,
                around: block,
            });
            let in_flow = !b.style.position.is_absolute() && b.style.float == Float::None;
            if b.kind == FragmentKind::Block && in_flow {
                self.split(node, whole, holder, around);
            }
        }
        let mut inner = Space {
            laid: moved(space.laid, b.content),
            seen: moved(space.seen, b.content),
            ..space
        };
        if !b.passes_sticky() {
            inner.block = Rect::new(inner.seen.x, inner.seen.y, b.content.width, b.content.height);
        }
        // A frame's document scrolls by itself: its element has no scrolling box.
        if let Some(area) = b.scrollable_overflow.filter(|_| b.kind != FragmentKind::Replaced) {
            let port = at(b.padding_box(), space.seen);
            let range = b.scroll_range();
            let (offset, origin) = (b.scroll_offset, b.scroll_origin);
            if let Some(node) = b.node {
                self.out.own.insert(node, self.out.frames.len());
                inner.holder.frame = Some(self.out.frames.len());
                self.out.frames.push(Frame {
                    node,
                    parent: holder.frame,
                    on_page: holder.on_page,
                    port: space.map.bounds(port),
                    offset,
                    origin,
                    range: (range.width, range.height),
                });
            }
            inner.holder.port = Some(port);
            inner.laid.x -= origin.0;
            inner.laid.y -= origin.1;
            inner.seen.x -= offset.0;
            inner.seen.y -= offset.1;
            inner.holder.scroll.0 += offset.0 - origin.0;
            inner.holder.scroll.1 += offset.1 - origin.1;
            inner.block = Rect::new(
                inner.seen.x,
                inner.seen.y,
                b.content.width.max(area.right() - b.padding.right),
                b.content.height.max(area.bottom() - b.padding.bottom),
            );
        }
        // An inline box is no containing block of what is in flow in it.
        if b.kind != FragmentKind::Inline {
            inner.around[0] = at(b.content, space.laid);
        }
        if holds {
            inner.absolute = inner.holder;
            inner.around[1] = at(b.padding_box(), space.laid);
        }
        if b.style.contain.any || b.is_transform_root() {
            inner.fixed = inner.holder;
            inner.around[2] = at(b.padding_box(), space.laid);
        }
        self.list(&b.children, inner, b.node.or(around));
    }

    /// How far a sticky box is moved from its place, as painting moves it.
    fn stuck(&self, b: &BoxFragment, space: &Space) -> Rect {
        let rect = |r: Rect| lhtml_display_list::Rect::new(r.x, r.y, r.width, r.height);
        let port = space.holder.port.unwrap_or(self.viewport);
        let s = &b.style;
        let insets = Sides {
            top: s.top.resolve(Some(port.height)),
            right: s.right.resolve(Some(port.width)),
            bottom: s.bottom.resolve(Some(port.height)),
            left: s.left.resolve(Some(port.width)),
        };
        let border = at(b.border_box(), space.seen);
        let shift = sticky_offset(rect(border), &insets, rect(space.block), rect(port));
        Rect::new(shift.x, shift.y, 0., 0.)
    }
}

impl Geometry {
    /// Whether a node stays in place while the page scrolls. False for one that has no box.
    pub(crate) fn is_fixed(&self, node: NodeId) -> bool {
        self.pieces
            .get(&node)
            .and_then(|pieces| pieces.first())
            .is_some_and(|piece| !piece.on_page)
    }

    /// Where the text made for an element in `style` is seen, or all that is made for it when none has that style
    /// (a first line changes it).
    pub(crate) fn generated(&self, node: NodeId, style: *const lhtml_css::ComputedValues) -> Vec<Rect> {
        let all = self.generated.get(&node).map_or(&[][..], Vec::as_slice);
        let own: Vec<Rect> = all.iter().filter(|g| g.0 == style as usize).map(|g| g.1).collect();
        if own.is_empty() {
            all.iter().map(|g| g.1).collect()
        } else {
            own
        }
    }

    fn of(doc: &Document, styles: &lhtml_css::StyleMap, tree: &FragmentTree) -> Self {
        let mut walk = Walk {
            doc,
            styles,
            viewport: Rect::new(0., 0., tree.viewport.width, tree.viewport.height),
            out: Self::default(),
        };
        if let Some(root) = &tree.root {
            let holder = |scroll, on_page| Holder {
                scroll,
                frame: None,
                port: None,
                on_page,
            };
            let page = holder(tree.page_scroll, true);
            let space = Space {
                laid: Point::default(),
                seen: Point {
                    x: -tree.page_scroll.0,
                    y: -tree.page_scroll.1,
                },
                map: Affine::IDENTITY,
                holder: page,
                absolute: page,
                fixed: holder((0., 0.), false),
                block: Rect::default(),
                around: [walk.viewport; 3],
            };
            walk.one(root, space, None);
        }
        walk.out
    }
}

fn union(rects: impl Iterator<Item = Rect>) -> Option<Rect> {
    rects.reduce(|a, b| a.union(&b))
}

impl DocumentSession {
    pub(crate) fn geometry(&self) -> &Geometry {
        self.geometry
            .get_or_init(|| on_engine_stack(|| Geometry::of(&self.document, &self.styles, &self.fragments)))
    }

    fn pieces(&self, node: NodeId) -> &[Piece] {
        self.geometry().pieces.get(&node).map_or(&[], Vec::as_slice)
    }

    /// The boxes of an element or a text node in content order, one per line or fragment; none when it is not rendered.
    /// A block inside an inline box counts for both.
    pub fn node_boxes(&self, node: NodeId) -> Vec<NodeBox> {
        self.pieces(node).iter().map(|piece| piece.shown).collect()
    }

    /// Where each piece of a node is seen. The inline box a block splits has a piece before and one after the block,
    /// empty when nothing is there: layout makes no box for those.
    fn seen_pieces(&self, node: NodeId) -> Vec<Rect> {
        let pieces = self.pieces(node);
        let mut out: Vec<_> = pieces.iter().map(|piece| piece.shown.seen).collect();
        let rtl = self.styles.get(node).is_some_and(|s| s.direction == Direction::Rtl);
        let split = |piece: Option<&Piece>| {
            let shown = piece?.shown;
            let seen = shown.seen;
            let x = if rtl { seen.right() } else { seen.x };
            (shown.kind == NodeBoxKind::Split).then_some((x, seen.y, seen.bottom()))
        };
        if let Some((x, y, _)) = split(pieces.first()) {
            out.insert(0, Rect::new(x, y, 0., 0.));
        }
        if let Some((x, _, y)) = split(pieces.last()) {
            out.push(Rect::new(x, y, 0., 0.));
        }
        out
    }

    /// The rectangles of `getClientRects`: a node's border boxes in viewport coordinates. A table with captions has one
    /// for its grid and one for each caption.
    pub fn client_rects(&self, node: NodeId) -> Vec<Rect> {
        let ([whole], true) = (self.pieces(node), self.is_table(node)) else {
            return self.seen_pieces(node);
        };
        let captions: Vec<_> = self
            .document
            .children(node)
            .filter_map(|child| {
                let style = self.styles.get(child)?;
                let caption = style.display == Display::TableCaption;
                Some((self.pieces(child).first().filter(|_| caption)?, style.caption_bottom))
            })
            .collect();
        if captions.is_empty() {
            return self.seen_pieces(node);
        }
        // The table's box holds its captions above and below the grid.
        let laid = whole.shown.border;
        let (mut top, mut bottom) = (laid.y, laid.bottom());
        for (caption, below) in &captions {
            let rect = caption.shown.border;
            if *below {
                bottom = bottom.min(rect.y);
            } else {
                top = top.max(rect.bottom());
            }
        }
        // As the whole is seen, so is its part.
        let seen = whole.shown.seen;
        let scale = if laid.height > 0. {
            seen.height / laid.height
        } else {
            1.
        };
        let grid = Rect::new(
            seen.x,
            seen.y + (top - laid.y) * scale,
            seen.width,
            (bottom - top).max(0.) * scale,
        );
        std::iter::once(grid)
            .chain(captions.iter().map(|(caption, _)| caption.shown.seen))
            .collect()
    }

    /// The rectangle of `getBoundingClientRect`: around the client rects that have a width or a height, or the first
    /// when none has; zero without any.
    pub fn bounding_client_rect(&self, node: NodeId) -> Rect {
        let rects = self.pieces(node).iter().map(|piece| piece.shown.seen);
        union(rects.clone().filter(|r| r.width != 0. || r.height != 0.))
            .or_else(|| rects.clone().next())
            .unwrap_or_default()
    }

    /// The factor `zoom` gives an element's box: its own times those around it.
    pub fn effective_zoom(&self, node: NodeId) -> f32 {
        std::iter::successors(self.document.node_id(node.index()), |&id| self.around(id))
            .map(|id| self.own_zoom(id))
            .product()
    }

    pub(crate) fn placed(&self, node: NodeId) -> Option<Placed> {
        self.geometry().placed.get(&node).copied()
    }

    fn own_zoom(&self, node: NodeId) -> f32 {
        let zoom = self.styles.get(node).map_or(1., |s| s.zoom);
        if zoom.is_finite() && zoom > 0. { zoom } else { 1. }
    }

    /// The parent in the tree that is laid out: a shadow root's host for its children.
    fn around(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.document.parent(id)?;
        match self.document.data(parent) {
            NodeData::DocumentFragment => self.document.shadow_host(parent),
            _ => Some(parent),
        }
    }

    fn is_table(&self, node: NodeId) -> bool {
        self.styles
            .get(node)
            .is_some_and(|s| matches!(s.display, Display::Table | Display::InlineTable))
    }

    fn quirks(&self) -> bool {
        self.document.quirks_mode() == QuirksMode::Quirks
    }

    /// Whether the body scrolls by itself: neither its overflow nor the root's is the viewport's to take.
    fn body_scrolls(&self, body: NodeId) -> bool {
        let hides = |id: Option<NodeId>| {
            id.and_then(|id| self.styles.get(id))
                .is_some_and(|s| s.overflow_not_visible())
        };
        !self.pieces(body).is_empty() && hides(self.document.parent(body)) && hides(Some(body))
    }

    /// Whether an element stands for the viewport in the client and scroll sizes: the root, in quirks mode the body.
    fn is_page(&self, node: NodeId) -> bool {
        if self.quirks() {
            self.document.body() == Some(node) && !self.body_scrolls(node)
        } else {
            self.document.document_element() == Some(node)
        }
    }

    /// The element that scrolls the page: `document.scrollingElement`.
    pub fn scrolling_element(&self) -> Option<NodeId> {
        if self.quirks() {
            self.document.body().filter(|&body| !self.body_scrolls(body))
        } else {
            self.document.document_element()
        }
    }

    /// An element's offset parent: the nearest element around it that is positioned, holds absolutely positioned boxes,
    /// is the body, is zoomed otherwise, or is a table part around a box that is not positioned.
    pub fn offset_parent(&self, node: NodeId) -> Option<NodeId> {
        let doc = &self.document;
        let body = |id| doc.is_html_element(id, "body");
        if self.pieces(node).is_empty() || doc.document_element() == Some(node) || body(node) {
            return None;
        }
        let position = self.styles.get(node)?.position;
        let scope = |id| doc.ancestors(id).last().unwrap_or(id);
        let trees: Vec<_> = std::iter::successors(Some(scope(node)), |&top| doc.shadow_host(top).map(scope)).collect();
        let mut zoom = self.own_zoom(node);
        for id in std::iter::successors(self.around(node), |&id| self.around(id)) {
            if !doc.is_element(id) {
                break;
            }
            let holds = self.pieces(id).first().is_some_and(|piece| piece.holds);
            let zoomed = zoom != 1.;
            zoom *= self.own_zoom(id);
            // The viewport holds a fixed box, unless a transform or containment on the way does.
            let found = if position == Position::Fixed {
                holds && self.holds_fixed(id)
            } else {
                holds
                    || body(id)
                    || zoomed
                    || (position == Position::Static
                        && ["td", "th", "table"].iter().any(|t| doc.is_html_element(id, t)))
            };
            if found && trees.contains(&scope(id)) {
                return Some(id);
            }
        }
        None
    }

    fn holds_fixed(&self, id: NodeId) -> bool {
        self.styles
            .get(id)
            .is_some_and(|s| s.is_transformed() || s.will_change.transform || s.contain.any)
    }

    /// The box of the `offset*` attributes, not rounded: where an element's first box starts from its offset parent's
    /// padding edge, and the size around all its boxes. Transforms and scroll positions do not count.
    pub fn offset_box(&self, node: NodeId) -> Option<Rect> {
        let boxes = self.pieces(node);
        let first = boxes.first()?.shown.border;
        let whole = union(boxes.iter().map(|piece| piece.shown.border))?;
        let zoom = self.effective_zoom(node);
        let doc = &self.document;
        let (mut x, mut y) = (first.x, first.y);
        if doc.body() == Some(node) {
            (x, y) = (0., 0.);
        } else if let Some(parent) = self.offset_parent(node)
            && let Some(piece) = self.pieces(parent).first()
            // A body that holds nothing gives way to the canvas, as browsers have it.
            && (piece.holds || doc.body() != Some(parent))
        {
            // From an inline box's border edge, as browsers have it.
            let from = match piece.shown.kind {
                NodeBoxKind::Inline => piece.shown.border,
                _ => piece.shown.padding,
            };
            x -= from.x;
            y -= from.y;
        }
        Some(Rect::new(x / zoom, y / zoom, whole.width / zoom, whole.height / zoom))
    }

    /// The box of the `client*` attributes, not rounded: the border's left and top widths, and the padding box's size,
    /// or the viewport's for the element that stands for it. Zero without a box and for an inline one. A table's box is the
    /// wrapper around its grid and captions, whose size its border is part of.
    pub fn client_box(&self, node: NodeId) -> Rect {
        let own = self
            .pieces(node)
            .first()
            .map(|piece| piece.shown)
            .filter(|shown| shown.kind == NodeBoxKind::Box);
        let zoom = self.effective_zoom(node);
        let (mut x, mut y, mut width, mut height) = (0., 0., 0., 0.);
        if let Some(own) = own.filter(|_| self.is_table(node)) {
            (width, height) = (own.border.width / zoom, own.border.height / zoom);
        } else if let Some(own) = own {
            (x, y) = (
                (own.padding.x - own.border.x) / zoom,
                (own.padding.y - own.border.y) / zoom,
            );
            (width, height) = (own.padding.width / zoom, own.padding.height / zoom);
        }
        if self.is_page(node) {
            (width, height) = (self.viewport.width, self.viewport.height);
        }
        Rect::new(x, y, width, height)
    }

    /// The page's scrolling area: the viewport's.
    pub fn page_box(&self) -> ScrollBox {
        let tree = &self.fragments;
        let range = tree.page_range();
        ScrollBox {
            width: tree.scrollable.width,
            height: tree.scrollable.height,
            position: tree.page_scroll,
            least: (0., 0.),
            most: (range.width, range.height),
        }
    }

    /// The box of the `scroll*` attributes, not rounded: the page's for the element that stands for it. `None` without a
    /// box and for an inline one.
    pub fn scroll_box(&self, node: NodeId) -> Option<ScrollBox> {
        if self.is_page(node) {
            return Some(self.page_box());
        }
        let shown = self.pieces(node).first()?.shown;
        if shown.kind != NodeBoxKind::Box {
            return None;
        }
        let zoom = self.effective_zoom(node);
        let (area, frame) = match self.geometry().own.get(&node) {
            // In quirks mode the root's scroll position is the body's to tell.
            _ if self.document.document_element() == Some(node) => (self.overflow_area(node)?, None),
            Some(&index) => (self.overflow_area(node)?, Some(self.geometry().frames[index])),
            None if self.is_table(node) => ((shown.border.width, shown.border.height), None),
            None => (self.overflow_area(node)?, None),
        };
        let (mut position, mut least, mut most) = ((0., 0.), (0., 0.), (0., 0.));
        if let Some(f) = frame {
            position = ((f.offset.0 - f.origin.0) / zoom, (f.offset.1 - f.origin.1) / zoom);
            least = (-f.origin.0 / zoom, -f.origin.1 / zoom);
            most = ((f.range.0 - f.origin.0) / zoom, (f.range.1 - f.origin.1) / zoom);
        }
        Some(ScrollBox {
            width: area.0 / zoom,
            height: area.1 / zoom,
            position,
            least,
            most,
        })
    }

    /// The size of a box's scrollable overflow.
    fn overflow_area(&self, node: NodeId) -> Option<(f32, f32)> {
        fn find(list: &[Fragment], node: NodeId) -> Option<&BoxFragment> {
            list.iter().find_map(|f| match f {
                Fragment::Box(b) if b.node == Some(node) => Some(b),
                Fragment::Box(b) => find(&b.children, node),
                Fragment::Line(l) => find(&l.children, node),
                Fragment::Text(_) => None,
            })
        }
        on_engine_stack(|| {
            let root = self.fragments.root.as_ref()?;
            let mut own = if root.node == Some(node) {
                root
            } else {
                find(&root.children, node)?
            };
            // A fieldset's contents scroll in an anonymous box inside it.
            if own.scrollable_overflow.is_none()
                && own.style.fieldset_layout
                && let Some(Fragment::Box(port)) = own
                    .children
                    .iter()
                    .find(|f| matches!(f, Fragment::Box(b) if b.node == Some(node) && b.scrollable_overflow.is_some()))
            {
                own = port;
            }
            let area = crate::scroll::whole_area(own);
            Some((area.width, area.height))
        })
    }
}

impl<T: TextSystem + Send> Engine<T> {
    /// Scrolls the page so that `x`, `y` is at the viewport's corner, as far as it goes, and draws it so: the display
    /// list then starts at that corner. This is for a host that draws one viewport. One that moves the whole drawing
    /// itself leaves it at zero and tells [`Engine::set_scroll`]. Input positions and regions then count from it too. False when nothing
    /// moved.
    pub fn scroll_page(&mut self, session: &mut DocumentSession, x: f32, y: f32) -> bool {
        self.scroll_all(session, Some((x, y)), &[])
    }

    /// Scrolls an element to a position of its [`ScrollBox`], as far as it goes; the element that stands for the
    /// viewport scrolls the page. False when nothing moved.
    pub fn scroll_element(&mut self, session: &mut DocumentSession, node: NodeId, x: f32, y: f32) -> bool {
        if session.is_page(node) {
            return self.scroll_page(session, x, y);
        }
        let geometry = session.geometry();
        if session.document.document_element() == Some(node) {
            return false;
        }
        let Some(frame) = geometry.own.get(&node).map(|&index| geometry.frames[index]) else {
            return false;
        };
        let zoom = session.effective_zoom(node);
        // CSS zero is the scroll origin, which can be at the far edge. Keep a finite
        // request that overflows during zoom distinct from a non-finite input.
        let to_offset = |v: f32, origin: f32| {
            if v.is_finite() {
                (v * zoom + origin).clamp(f32::MIN, f32::MAX)
            } else {
                origin
            }
        };
        let offset = (to_offset(x, frame.origin.0), to_offset(y, frame.origin.1));
        self.scroll_all(session, None, &[(node, offset)])
    }

    fn scroll_all(
        &mut self,
        session: &mut DocumentSession,
        page: Option<(f32, f32)>,
        offsets: &[(NodeId, (f32, f32))],
    ) -> bool {
        let finite = |v: f32| if v.is_finite() { v } else { 0. };
        let clamp = |v: f32, most: f32| finite(v).clamp(0., most.max(0.));
        let mut any = false;
        if let Some((x, y)) = page {
            let range = session.fragments.page_range();
            let to = (clamp(x, range.width), clamp(y, range.height));
            any |= session.fragments.page_scroll != to;
            session.page_scroll = to;
        }
        for &(node, (x, y)) in offsets {
            let geometry = session.geometry();
            let Some(frame) = geometry.own.get(&node).map(|&index| geometry.frames[index]) else {
                continue;
            };
            let to = (clamp(x, frame.range.0), clamp(y, frame.range.1));
            any |= frame.offset != to;
            session.scroll_offsets.insert(node, to);
        }
        if any {
            on_engine_stack(|| {
                self.paint_session(session);
                // Which markers are current depends on the scroll positions.
                let scroll = markers::scroll_states(&session.document, &session.styles, &session.fragments);
                if scroll != session.states.scroll {
                    self.update_layout(session, &[]);
                }
            });
        }
        any
    }

    /// Scrolls every scroll container around an element, and the page, so that its border box is in view. `block` and
    /// `inline` are the axes of the element's own writing mode. False when nothing moved.
    pub fn scroll_into_view(
        &mut self,
        session: &mut DocumentSession,
        node: NodeId,
        block: ScrollAlign,
        inline: ScrollAlign,
    ) -> bool {
        let Some(&first) = session.pieces(node).first() else {
            return false;
        };
        let mut target = session.bounding_client_rect(node);
        let style = session.styles.get(node);
        let mode = style.map_or(WritingMode::HorizontalTb, |s| s.writing_mode);
        let rtl = style.is_some_and(|s| s.direction == Direction::Rtl) ^ (mode == WritingMode::SidewaysLr);
        let from_right = matches!(mode, WritingMode::VerticalRl | WritingMode::SidewaysRl);
        let flip = |align, flipped: bool| match align {
            ScrollAlign::Start if flipped => ScrollAlign::End,
            ScrollAlign::End if flipped => ScrollAlign::Start,
            other => other,
        };
        let (across, down) = if mode == WritingMode::HorizontalTb {
            (flip(inline, rtl), block)
        } else {
            (flip(block, from_right), flip(inline, rtl))
        };
        // How far to move so that `start..start + size` lies in `low..low + room` as asked.
        let by = |align, start: f32, size: f32, low: f32, room: f32| {
            let (to_start, to_end) = (start - low, start + size - low - room);
            match align {
                ScrollAlign::Start => to_start,
                ScrollAlign::End => to_end,
                ScrollAlign::Center => (to_start + to_end) / 2.,
                ScrollAlign::Nearest => match (to_start < 0., to_end > 0.) {
                    (true, true) | (false, false) => 0.,
                    (true, false) if size <= room => to_start,
                    (false, true) if size > room => to_start,
                    _ => to_end,
                },
            }
        };
        let mut offsets = Vec::new();
        let (mut frame, mut on_page) = (first.frame, first.on_page);
        while let Some(f) = frame.map(|index| session.geometry().frames[index]) {
            let wanted = (
                f.offset.0 + by(across, target.x, target.width, f.port.x, f.port.width),
                f.offset.1 + by(down, target.y, target.height, f.port.y, f.port.height),
            );
            let to = (
                wanted.0.clamp(0., f.range.0.max(0.)),
                wanted.1.clamp(0., f.range.1.max(0.)),
            );
            target = target.translate(f.offset.0 - to.0, f.offset.1 - to.1);
            offsets.push((f.node, to));
            (frame, on_page) = (f.parent, f.on_page);
        }
        let page = on_page.then(|| {
            let (x, y) = session.fragments.page_scroll;
            let (width, height) = (session.viewport.width, session.viewport.height);
            (
                x + by(across, target.x, target.width, 0., width),
                y + by(down, target.y, target.height, 0., height),
            )
        });
        self.scroll_all(session, page, &offsets)
    }
}
