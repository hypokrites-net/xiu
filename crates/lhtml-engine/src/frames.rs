//! The documents of a frameset's `frame`s (HTML §15.6): each one a session of its own,
//! laid out for its frame's content box and drawn there.
//!
//! The painter draws a frame's document as an image item whose URL is a marker no page can
//! name; [`compose`] puts the document's own display list in its place, so clips, opacity,
//! visibility and painting order are the painter's. The frame's box is the document's scroll
//! container: offsets, the wheel and the keys work as for any other box.
//!
//! What frames can make a page keep is bounded by the page's own limits: one byte budget
//! ([`MAX_LOAD_BYTES`]) and one node budget ([`TreeLimits::max_nodes`]) for the page and all
//! its frames, at most [`MAX_FRAMES`] of them, [`MAX_FRAME_DEPTH`] deep, and a frame never
//! loads the document it is in, at any depth.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lhtml_css::properties::Overflow;
use lhtml_display_list::{
    Color, DisplayItem, DisplayList, ImageDescriptor, ImageIndex, MAX_DEPTH, MAX_FONTS, MAX_GLYPHS, MAX_IMAGES,
    MAX_ITEMS, MAX_LAYERS, MAX_POINTS, Point, Rect,
};
use lhtml_dom::{Document, NodeId};
use lhtml_layout::{BoxFragment, Fragment, FragmentTree, ImageInfo};
use lhtml_text::TextSystem;
use url::Url;

use super::{DocumentSession, Engine, MAX_LOAD_BYTES, TreeLimits, Viewport, scroll};

/// The most frame documents one page loads, those of nested framesets' documents included.
pub const MAX_FRAMES: usize = 256;
/// How deep frame documents nest.
pub const MAX_FRAME_DEPTH: usize = 8;

/// A frame and its loaded document.
#[derive(Clone, Debug)]
pub(crate) struct FrameDocument {
    pub node: NodeId,
    pub session: DocumentSession,
}

/// Where a document being loaded stands among the documents around it, and what is left of
/// the page's budgets.
#[derive(Clone, Debug)]
pub(crate) struct Nest {
    /// The documents around it, outermost first, their fragments left out.
    pub ancestors: Vec<Url>,
    pub budget: u64,
    pub frames: usize,
    pub nodes: usize,
    /// The frame's `marginwidth` and `marginheight`, as a style sheet.
    pub margins: String,
}

impl Nest {
    /// The page itself.
    pub fn page(limits: TreeLimits) -> Nest {
        Nest {
            ancestors: Vec::new(),
            budget: MAX_LOAD_BYTES,
            frames: MAX_FRAMES,
            nodes: limits.max_nodes,
            margins: String::new(),
        }
    }
}

/// HTML §15.3.3: the page margins a `body` without its own attributes takes from its frame.
pub(crate) fn margins(doc: &Document, frame: NodeId) -> String {
    let pixels = |name| {
        let value = doc.attr(frame, name)?.trim_ascii_start();
        let value = value.strip_prefix('+').unwrap_or(value);
        let digits = value.bytes().take_while(u8::is_ascii_digit).count();
        value[..digits].parse::<i32>().ok()
    };
    let mut css = String::new();
    if let Some(w) = pixels("marginwidth") {
        css += &format!("body{{margin-left:{w}px;margin-right:{w}px}}");
    }
    if let Some(h) = pixels("marginheight") {
        css += &format!("body{{margin-top:{h}px;margin-bottom:{h}px}}");
    }
    css
}

/// The marker image's URL: not a URL, so no image of the page has it.
fn marker(node: NodeId) -> String {
    format!("\0frame {}", node.index())
}

/// Calls `f` with each frame's box in the tree.
fn each_box(doc: &Document, tree: &mut FragmentTree, nodes: &[NodeId], f: &mut dyn FnMut(usize, &mut BoxFragment)) {
    fn walk(
        b: &mut BoxFragment,
        path: &HashSet<NodeId>,
        nodes: &HashMap<NodeId, usize>,
        f: &mut dyn FnMut(usize, &mut BoxFragment),
    ) {
        if let Some(&i) = b.node.and_then(|n| nodes.get(&n)) {
            return f(i, b);
        }
        let on_path = |c: &Fragment| match c {
            Fragment::Box(b) => b.node.is_none_or(|n| path.contains(&n)),
            Fragment::Line(_) => true,
            Fragment::Text(_) => false,
        };
        if !b.children.iter().any(on_path) {
            return;
        }
        for child in Arc::make_mut(&mut b.children).iter_mut().filter(|c| on_path(c)) {
            match child {
                Fragment::Box(b) => walk(b, path, nodes, f),
                Fragment::Line(l) => {
                    for c in &mut l.children {
                        if let Fragment::Box(b) = c {
                            walk(b, path, nodes, f);
                        }
                    }
                }
                Fragment::Text(_) => {}
            }
        }
    }
    let mut path: HashSet<_> = nodes.iter().copied().collect();
    for &n in nodes {
        path.extend(doc.ancestors(n));
    }
    let nodes = nodes.iter().enumerate().map(|(i, &n)| (n, i)).collect();
    if let Some(root) = tree.root.as_mut() {
        walk(root, &path, &nodes, f);
    }
}

/// The viewport a frame's document is laid out for: the frame's content box.
fn viewport(page: Viewport, b: &BoxFragment) -> Viewport {
    Viewport {
        width: b.content.width.max(0.),
        height: b.content.height.max(0.),
        honor_viewport_meta: false,
        ..page
    }
}

/// The viewports `nodes`' documents are laid out for (empty for a frame without a box).
pub(crate) fn viewports(session: &mut DocumentSession, nodes: &[NodeId]) -> Vec<Viewport> {
    let page = session.viewport;
    let none = Viewport {
        width: 0.,
        height: 0.,
        honor_viewport_meta: false,
        ..page
    };
    let mut out = vec![none; nodes.len()];
    each_box(&session.document, &mut session.fragments, nodes, &mut |i, b| {
        out[i] = viewport(page, b);
    });
    out
}

/// Whether the reader can scroll the document on each axis: its root's `overflow`, or its
/// body's when the root has none (css-overflow-3 §3.3).
fn scrolls(session: &DocumentSession) -> (bool, bool) {
    let doc = &session.document;
    let style = |n: Option<NodeId>| n.and_then(|n| session.styles.get(n));
    let Some(style) = style(doc.document_element())
        .filter(|s| s.overflow_not_visible())
        .or_else(|| style(doc.body()))
    else {
        return (true, true);
    };
    let user = |o| !matches!(o, Overflow::Hidden | Overflow::Clip);
    (user(style.overflow_x), user(style.overflow_y))
}

impl<T: TextSystem + Send> Engine<T> {
    /// After a layout: each frame's document is laid out for its frame's content box where
    /// that changed, and the frame's box takes its document's scrollable size.
    pub(crate) fn place_frames(&mut self, session: &mut DocumentSession) {
        if session.frames.is_empty() {
            return;
        }
        let page = session.viewport;
        let mut frames = std::mem::take(&mut session.frames);
        let nodes: Vec<_> = frames.iter().map(|f| f.node).collect();
        each_box(&session.document, &mut session.fragments, &nodes, &mut |i, b| {
            let inner = &mut frames[i].session;
            let size = self.set_viewport(inner, viewport(page, b)).document_size;
            let scrolls = scrolls(inner);
            let extent = |scrolls, size: f32, port: f32| if scrolls { size.max(port) } else { port };
            b.scrollable_overflow = Some(lhtml_layout::Rect::new(
                -b.padding.left,
                -b.padding.top,
                extent(scrolls.0, size.width, b.content.width) + b.padding.horizontal(),
                extent(scrolls.1, size.height, b.content.height) + b.padding.vertical(),
            ));
            b.image = Some(ImageInfo {
                url: marker(nodes[i]),
                width: b.content.width,
                height: b.content.height,
                svg: None,
                embedded_svg: false,
                inline_svg: false,
                orientation: 1,
                media_type: None,
                fingerprint: None,
            });
        });
        session.frames = frames;
    }

    /// Gives a wheel over a frame to the scroll containers inside its document, innermost
    /// first; `at` counts from the corner of the frame's content. Returns what is left for the frame itself, and whether its document's drawing
    /// changed.
    pub(crate) fn wheel_frame(
        &mut self,
        session: &mut DocumentSession,
        node: NodeId,
        at: (f32, f32),
        delta: (f32, f32),
    ) -> ((f32, f32), bool) {
        let Some(index) = session.frames.iter().position(|f| f.node == node) else {
            return (delta, false);
        };
        let offset = session.scroll_offset(node);
        let inner = &mut session.frames[index].session;
        let (chain, at) = inner.frames_at(at.0 + offset.0, at.1 + offset.1);
        let (left, nested) = match chain.last() {
            Some(last) => self.wheel_frame(inner, last.node, at, delta),
            None => return (delta, false),
        };
        let (moved, left) = scroll::scroll_chain(&chain, &mut inner.scroll_offsets, left.0, left.1);
        let changed = nested || !moved.is_empty();
        if changed {
            self.paint_session(inner);
        }
        (left, changed)
    }
}

/// What a list's items open at most, and how many glyphs they draw.
#[derive(Default)]
struct Extent {
    open: usize,
    points: usize,
    layers: Vec<bool>,
    depth: usize,
    max_layers: usize,
    glyphs: usize,
}

impl Extent {
    fn take(&mut self, item: &DisplayItem) {
        match item {
            DisplayItem::Text(run) => self.glyphs += run.glyphs.len(),
            DisplayItem::PushStackingContext { opacity, .. } => {
                self.layers.push(*opacity < 1.);
                self.max_layers = self.max_layers.max(self.open_layers());
                self.open += 1;
            }
            DisplayItem::PopStackingContext | DisplayItem::PopPolygonClip => {
                self.layers.pop();
                self.open = self.open.saturating_sub(1);
            }
            DisplayItem::PushPolygonClip { points, .. } => {
                self.points += points.len();
                self.layers.push(true);
                self.max_layers = self.max_layers.max(self.open_layers());
                self.open += 1;
            }
            DisplayItem::PushClip { .. }
            | DisplayItem::PushTransform { .. }
            | DisplayItem::PushScrollFrame { .. }
            | DisplayItem::PushSticky { .. }
            | DisplayItem::PushFixed { .. } => self.open += 1,
            DisplayItem::PopClip
            | DisplayItem::PopTransform
            | DisplayItem::PopScrollFrame
            | DisplayItem::PopSticky
            | DisplayItem::PopFixed => self.open = self.open.saturating_sub(1),
            DisplayItem::Rect { .. } | DisplayItem::Border { .. } | DisplayItem::Image { .. } => {}
        }
        self.depth = self.depth.max(self.open);
    }

    fn open_layers(&self) -> usize {
        self.layers.iter().filter(|&&l| l).count()
    }

    fn of(list: &DisplayList) -> Extent {
        let mut extent = Extent::default();
        for item in &list.items {
            extent.take(item);
        }
        extent
    }
}

/// How many scroll frame ids a document's list uses: its elements', then its frames'.
fn ids(session: &DocumentSession) -> u32 {
    session.frames.iter().fold(session.document.len() as u32, |sum, f| {
        sum.wrapping_add(ids(&f.session))
    })
}

/// `item` moved by (`dx`, `dy`), its scroll frame ids by `id`.
fn moved(mut item: DisplayItem, dx: f32, dy: f32, id: u32) -> DisplayItem {
    let shift = |r: &mut Rect| {
        r.x = lhtml_css::clamp_length(r.x + dx);
        r.y = lhtml_css::clamp_length(r.y + dy);
    };
    match &mut item {
        DisplayItem::Rect { rect, .. }
        | DisplayItem::Border { rect, .. }
        | DisplayItem::Image { rect, .. }
        | DisplayItem::PushClip { rect, .. }
        | DisplayItem::PushFixed { rect } => shift(rect),
        DisplayItem::Text(run) => {
            run.origin = Point {
                x: lhtml_css::clamp_length(run.origin.x + dx),
                y: lhtml_css::clamp_length(run.origin.y + dy),
            };
        }
        // the same map about the moved origin
        DisplayItem::PushTransform { matrix } => {
            let [a, b, c, d, e, f] = *matrix;
            matrix[4] = lhtml_css::clamp_length(e + dx - a * dx - c * dy);
            matrix[5] = lhtml_css::clamp_length(f + dy - b * dx - d * dy);
        }
        DisplayItem::PushScrollFrame { id: own, clip, .. } => {
            *own = own.wrapping_add(id);
            shift(clip);
        }
        DisplayItem::PushSticky {
            frame, rect, bounds, ..
        } => {
            *frame = frame.map(|f| f.wrapping_add(id));
            shift(rect);
            shift(bounds);
        }
        DisplayItem::PushPolygonClip { points, frame, .. } => {
            *frame = frame.map(|f| f.wrapping_add(id));
            for p in points {
                p.x = lhtml_css::clamp_length(p.x + dx);
                p.y = lhtml_css::clamp_length(p.y + dy);
            }
        }
        DisplayItem::PushStackingContext { .. }
        | DisplayItem::PopClip
        | DisplayItem::PopTransform
        | DisplayItem::PopStackingContext
        | DisplayItem::PopScrollFrame
        | DisplayItem::PopSticky
        | DisplayItem::PopPolygonClip
        | DisplayItem::PopFixed => {}
    }
    item
}

/// Puts each frame's document where the painter drew its marker. A document that would take
/// the list past a limit is left out whole; true when one was.
pub(crate) fn compose(session: &DocumentSession, list: &mut DisplayList) -> bool {
    type Key = (String, Option<String>, u32, u32, Option<[u8; 32]>);
    fn add(
        image: &ImageDescriptor,
        images: &mut Vec<ImageDescriptor>,
        known: &mut HashMap<Key, ImageIndex>,
    ) -> ImageIndex {
        let key = (
            image.url.clone(),
            image.media_type.clone(),
            image.width,
            image.height,
            image.fingerprint.map(|f| f.0),
        );
        *known.entry(key).or_insert_with(|| {
            images.push(image.clone());
            ImageIndex(images.len() as u32 - 1)
        })
    }
    if session.frames.is_empty() {
        return false;
    }
    let mut left_out = false;
    let markers: HashMap<_, _> = session
        .frames
        .iter()
        .enumerate()
        .map(|(i, f)| (marker(f.node), i))
        .collect();
    let mut base = session.document.len() as u32;
    let bases: Vec<_> = session
        .frames
        .iter()
        .map(|f| {
            let own = base;
            base = base.wrapping_add(ids(&f.session));
            own
        })
        .collect();
    let table = std::mem::take(&mut list.images);
    let mut known = HashMap::new();
    let mut images = Vec::new();
    // the page's own images first: they keep their places in the table
    let own: Vec<_> = table
        .iter()
        .map(|m| match markers.get(&m.url) {
            Some(&frame) => Err(frame),
            None => Ok(add(m, &mut images, &mut known)),
        })
        .collect();
    let items = std::mem::take(&mut list.items);
    let mut left = items.len();
    let mut drawn = Extent::default();
    for item in &items {
        drawn.take(item);
    }
    let (mut glyphs, mut points) = (drawn.glyphs, drawn.points);
    let mut around = Extent::default();
    let mut out = Vec::with_capacity(items.len());
    for mut item in items {
        left -= 1;
        around.take(&item);
        let DisplayItem::Image { image, rect, .. } = &mut item else {
            out.push(item);
            continue;
        };
        let frame = match own[image.0 as usize] {
            Ok(index) => {
                *image = index;
                out.push(item);
                continue;
            }
            Err(frame) => frame,
        };
        if rect.width <= 0. || rect.height <= 0. {
            continue;
        }
        let FrameDocument { node, session: inner } = &session.frames[frame];
        let document = &inner.rendered.display_list;
        let extent = Extent::of(document);
        // the clip, the background and the clip's end
        if out.len() + document.items.len() + 3 + left > MAX_ITEMS
            || glyphs + extent.glyphs > MAX_GLYPHS
            || points + extent.points > MAX_POINTS
            || around.open + 1 + extent.depth > MAX_DEPTH
            || around.open_layers() + extent.max_layers > MAX_LAYERS
            || list.fonts.len() + document.fonts.len() > MAX_FONTS
            || images.len() + document.images.len() > MAX_IMAGES
        {
            left_out = true;
            continue;
        }
        glyphs += extent.glyphs;
        points += extent.points;
        let fonts: Vec<_> = document.fonts.iter().map(|f| list.add_font(f.clone())).collect();
        let pictures: Vec<_> = document
            .images
            .iter()
            .map(|m| add(m, &mut images, &mut known))
            .collect();
        // a scrolled frame's box is a scroll frame of the list, which clips already
        let clipped = session.scroll_offset(*node) == (0., 0.);
        if clipped {
            out.push(DisplayItem::PushClip {
                rect: *rect,
                radii: None,
            });
        }
        if document.background.a > 0 {
            out.push(DisplayItem::Rect {
                rect: Rect::new(
                    rect.x,
                    rect.y,
                    document.size.width.max(rect.width),
                    document.size.height.max(rect.height),
                ),
                color: Color { ..document.background },
                radii: None,
            });
        }
        // What stays in place in the frame's window moves with the frame, when the page is scrolled.
        let mut held = Vec::new();
        let inside = document.items.iter().filter(|item| match item {
            DisplayItem::PushSticky { frame, .. } => {
                held.push(frame.is_none());
                frame.is_some()
            }
            DisplayItem::PushFixed { .. } => {
                held.push(true);
                false
            }
            DisplayItem::PopSticky | DisplayItem::PopFixed => !held.pop().unwrap_or(false),
            _ => true,
        });
        out.extend(inside.map(|item| {
            let mut item = moved(item.clone(), rect.x, rect.y, bases[frame]);
            match &mut item {
                DisplayItem::Text(run) => run.font = fonts[run.font.0 as usize],
                DisplayItem::Image { image, .. } => *image = pictures[image.0 as usize],
                _ => {}
            }
            item
        }));
        if clipped {
            out.push(DisplayItem::PopClip);
        }
    }
    list.items = out;
    list.images = images;
    list.version = list.least_version();
    left_out
}
