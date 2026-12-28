//! What a page says, in reading order: its text, its links and its form controls with their values, for screen
//! readers and for copying or searching text. The accessible regions of the display list hold only what can be
//! operated.
//!
//! The order is that of the document, whatever floats, `order` and positions do to the places. Lists of this kind are
//! long, so they are made when a host asks, and kept until the page is drawn again.

use std::collections::{HashMap, HashSet};

use lhtml_css::properties::{Display, Visibility};
use lhtml_dom::{Document, NodeId};
use lhtml_layout::{BoxId, BoxKind, Rect};

use crate::elements::link_name;
use crate::geometry::Geometry;
use crate::{DocumentSession, on_engine_stack};

/// One piece of a page's content.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    /// The text node, the link or the control. Generated text (`::before`, a list item's marker) has its element.
    pub node: NodeId,
    pub kind: ReadingKind,
    /// A text as it is shown: with its spaces collapsed, its case changed and a newline where the author broke the
    /// line. A link's or a control's accessible name.
    pub text: String,
    /// Around all of `lines`.
    pub bounds: Rect,
    /// One rectangle for each line or box, where the display list draws it. What a scroll container clips is where it
    /// would be.
    pub lines: Vec<Rect>,
    /// The element whose lines it is in: texts and links with the same one are one paragraph.
    pub block: NodeId,
    /// The link around it.
    pub link: Option<NodeId>,
    /// Whether it stays in place while the page scrolls.
    pub fixed: bool,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ReadingKind {
    Text,
    /// An `a` with an `href`: the address it leads to. The texts in it follow.
    Link {
        href: String,
    },
    /// A form control. What it shows is here only: no text follows for it.
    Control {
        /// As in [`lhtml_display_list::AccessibleRegion`].
        role: &'static str,
        /// What a field holds: the text typed, the options picked (a line each), a slider's number. None for controls
        /// that hold nothing to read, and for a password.
        value: Option<String>,
        /// A password field: say that something is hidden, not what or how much.
        password: bool,
    },
}

struct Reader<'a> {
    session: &'a DocumentSession,
    geometry: &'a Geometry,
    out: Vec<Reading>,
    links: HashSet<NodeId>,
    /// What texts find of the elements around them, by parent.
    around: HashMap<NodeId, Around>,
}

#[derive(Clone, Copy)]
struct Around {
    hidden: bool,
    link: Option<NodeId>,
    block: NodeId,
}

fn is_link(doc: &Document, n: NodeId) -> bool {
    doc.is_html_element(n, "a") && doc.attr(n, "href").is_some()
}

impl Reader<'_> {
    /// What is around the contents of `element`, itself included.
    fn around(&mut self, element: NodeId) -> Around {
        let mut path = Vec::new();
        let mut at = Some(element);
        let mut found = Around {
            hidden: false,
            link: None,
            block: element,
        };
        while let Some(n) = at {
            if let Some(known) = self.around.get(&n) {
                found = *known;
                break;
            }
            path.push(n);
            at = self.session.document.parent(n);
        }
        let doc = &self.session.document;
        for n in path.into_iter().rev().filter(|&n| doc.is_element(n)) {
            found.hidden |= doc
                .attr(n, "aria-hidden")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
            if is_link(doc, n) {
                found.link = Some(n);
            }
            let style = self.session.styles.get(n);
            if style.is_some_and(|s| !matches!(s.display, Display::Inline | Display::Contents)) {
                found.block = n;
            }
            self.around.insert(n, found);
        }
        found
    }

    fn walk(&mut self, id: BoxId) {
        let session = self.session;
        let b = session.boxes.get(id);
        let shown = b.style.visibility == Visibility::Visible;
        let doc = &session.document;
        match (&b.kind, b.node) {
            (BoxKind::LineBreak, node) => {
                // Check the owner of the break, whether it's a <br>, preserved text or generated content.
                if shown && node.is_none_or(|n| !self.around(n).hidden) {
                    self.add_space("\n");
                }
            }
            (BoxKind::Text(text), Some(node)) if shown => self.text(node, text, std::sync::Arc::as_ptr(&b.style)),
            (_, Some(node)) if doc.is_element(node) => {
                if session.elements.forms.controls.contains_key(&node) || doc.is_html_element(node, "progress") {
                    if shown {
                        self.control(node);
                    }
                    return;
                }
                if shown {
                    let around = self.around(node);
                    self.link(around);
                }
            }
            _ => {}
        }
        for &child in &b.children {
            self.walk(child);
        }
    }

    /// The link that starts here, before what is in it.
    fn link(&mut self, around: Around) {
        let Some(node) = around.link.filter(|_| !around.hidden) else {
            return;
        };
        if !self.links.insert(node) {
            return;
        }
        let doc = &self.session.document;
        let written = doc.attr(node, "href").unwrap_or_default().trim();
        let href = doc
            .base_url()
            .join(written)
            .map_or_else(|_| written.to_owned(), String::from);
        let outside = doc.parent(node).map(|p| self.around(p));
        self.add(Reading {
            node,
            kind: ReadingKind::Link { href },
            text: link_name(&self.session.document, node),
            bounds: Rect::default(),
            lines: self.session.client_rects(node),
            block: around.block,
            link: outside.and_then(|o| o.link),
            fixed: self.geometry.is_fixed(node),
        });
    }

    fn text(&mut self, node: NodeId, text: &str, style: *const lhtml_css::ComputedValues) {
        let doc = &self.session.document;
        let generated = doc.is_element(node);
        let around = if generated { Some(node) } else { doc.parent(node) };
        let Some(around) = around.map(|n| self.around(n)).filter(|a| !a.hidden) else {
            return;
        };
        self.link(around);
        if text.trim().is_empty() {
            return self.add_space(text);
        }
        if let Some(last) = self.out.last_mut()
            && (last.node, &last.kind) == (node, &ReadingKind::Text)
            && !generated
        {
            // the rest of a text whose first letter has a box of its own
            last.text.push_str(text);
            return;
        }
        let lines = match generated {
            true => self.geometry.generated(node, style),
            false => self.session.client_rects(node),
        };
        self.add(Reading {
            node,
            kind: ReadingKind::Text,
            text: text.to_owned(),
            bounds: Rect::default(),
            lines,
            block: around.block,
            link: around.link,
            fixed: self.geometry.is_fixed(node),
        });
    }

    /// A break or a space of its own belongs to the text before it. Layout has collapsed the spaces.
    fn add_space(&mut self, space: &str) {
        if let Some(last) = self.out.last_mut().filter(|last| last.kind == ReadingKind::Text) {
            last.text.push_str(space);
        }
    }

    fn control(&mut self, node: NodeId) {
        let around = self.around(node);
        if around.hidden {
            return;
        }
        self.link(around);
        let session = self.session;
        let doc = &session.document;
        let Some((kind, text)) = session.elements.forms.reading(doc, node) else {
            return;
        };
        let block = doc.parent(node).map_or(node, |p| self.around(p).block);
        self.add(Reading {
            node,
            kind,
            text,
            bounds: Rect::default(),
            lines: session.client_rects(node),
            block,
            link: around.link,
            fixed: self.geometry.is_fixed(node),
        });
    }

    /// Adds what has a place on the page: a text that is clamped away has none.
    fn add(&mut self, mut reading: Reading) {
        reading.lines.retain(|r| r.width > 0. || r.height > 0.);
        match reading.lines.iter().copied().reduce(|a, b| a.union(&b)) {
            Some(bounds) => reading.bounds = bounds,
            // a link without a box of its own takes that of its texts
            None if matches!(reading.kind, ReadingKind::Link { .. }) => {}
            None => return,
        }
        self.out.push(reading);
    }
}

impl DocumentSession {
    /// The page's texts, links and form controls in reading order, with where each is drawn. What is not rendered,
    /// invisible or `aria-hidden` is left out, and so are the documents in frames.
    ///
    /// A password field is there without its value.
    pub fn reading_order(&self) -> &[Reading] {
        self.reading.get_or_init(|| {
            on_engine_stack(|| {
                let mut reader = Reader {
                    session: self,
                    geometry: self.geometry(),
                    out: Vec::new(),
                    links: HashSet::new(),
                    around: HashMap::new(),
                };
                if let Some(root) = self.boxes.root() {
                    reader.walk(root);
                }
                let mut out = reader.out;
                for at in 0..out.len() {
                    // the space that ends a paragraph is not drawn
                    let block = out[at].block;
                    if out[at].kind == ReadingKind::Text && out.get(at + 1).is_none_or(|next| next.block != block) {
                        let end = out[at].text.trim_end_matches(' ').len();
                        out[at].text.truncate(end);
                    }
                    if out[at].lines.is_empty() {
                        let link = Some(out[at].node);
                        let texts = out[at + 1..].iter().take_while(|r| r.link == link);
                        let lines: Vec<Rect> = texts.flat_map(|r| r.lines.iter().copied()).collect();
                        out[at].bounds = lines.iter().copied().reduce(|a, b| a.union(&b)).unwrap_or_default();
                        out[at].lines = lines;
                    }
                }
                out
            })
        })
    }
}
