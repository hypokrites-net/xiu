//! What a page says to a screen reader. The engine has two lists: the regions of what can be used,
//! and the text, links and fields in reading order. This is one list of both, each thing once.
use super::input::Interactive;
use super::places::in_menu;
use super::*;
use lhtml_engine::{ReadingKind, display_list::Rect};
use std::collections::HashSet;

/// As much as a reader is told in one name.
const PART: usize = 1000;
/// More than anybody hears out, and what a tree can hold for every frame.
const MOST: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Piece {
    /// The regions of this node.
    Region {
        node: u32,
        /// What a field holds. Never of a password.
        value: Option<String>,
        password: bool,
    },
    /// A link in running text, which has no region.
    Link {
        node: u32,
        name: String,
        place: Rect,
    },
    /// A paragraph, or what is between two links of it.
    Text {
        node: u32,
        part: usize,
        text: String,
        place: Rect,
    },
}

/// Texts of one block that follow each other.
struct Paragraph {
    node: u32,
    block: u32,
    text: String,
    place: Rect,
}

impl Paragraph {
    fn end(self, out: &mut Vec<(u32, Piece)>) {
        let mut rest = self.text.trim();
        let mut part = 0;
        while !rest.is_empty() {
            let most = rest.char_indices().nth(PART).map_or(rest.len(), |(i, _)| i);
            let space = rest[..most].rfind(char::is_whitespace).filter(|&i| i > 0);
            let end = if most == rest.len() {
                most
            } else {
                space.unwrap_or(most)
            };
            out.push((
                self.node,
                Piece::Text {
                    node: self.node,
                    part,
                    text: rest[..end].trim_end().into(),
                    place: self.place,
                },
            ));
            rest = rest[end..].trim_start();
            part += 1;
        }
    }
}

fn around(a: Rect, b: Rect) -> Rect {
    let (left, top) = (a.x.min(b.x), a.y.min(b.y));
    let right = (a.x + a.width).max(b.x + b.width);
    let bottom = (a.y + a.height).max(b.y + b.height);
    Rect::new(left, top, right - left, bottom - top)
}

impl<T: TextSystem + GlyphRasterizer + Send> LocalPage<T> {
    pub(super) fn read_pieces(&self) -> Vec<Piece> {
        let doc = self.session.document();
        let regions = self.regions();
        // These show their name, so the text in them is said with it.
        let named: HashSet<u32> = regions
            .iter()
            .filter(|r| {
                matches!(
                    r.role.as_str(),
                    "button" | "tab" | "menuitem" | "link" | "img"
                )
            })
            .map(|r| r.node)
            .collect();
        let known: HashSet<u32> = regions.iter().map(|r| r.node).collect();
        let inside = |r: &lhtml_engine::Reading| {
            std::iter::once(r.node)
                .chain(doc.ancestors(r.node))
                .any(|n| named.contains(&(n.index() as u32)))
        };
        // A link whose only content is a region, such as an icon, is that region.
        let mut covered: HashSet<u32> = regions
            .iter()
            .filter_map(|r| self.link_of(r.node))
            .collect();
        for r in self.session.reading_order() {
            if let (ReadingKind::Text, Some(link)) = (&r.kind, r.link)
                && !inside(r)
            {
                covered.remove(&(link.index() as u32));
            }
        }
        let mut held = HashMap::new();
        let mut said: Vec<(u32, Piece)> = Vec::new();
        let mut open: Option<Paragraph> = None;
        for r in self.session.reading_order() {
            let node = r.node.index() as u32;
            let b = r.bounds;
            let place = self.seen(node, Rect::new(b.x, b.y, b.width, b.height));
            let block = r.block.index() as u32;
            let text = match &r.kind {
                ReadingKind::Text => {
                    if inside(r) || r.link.is_some() {
                        continue;
                    }
                    if let Some(p) = open.as_mut().filter(|p| p.block == block) {
                        p.text.push_str(&r.text);
                        p.place = around(p.place, place);
                        continue;
                    }
                    r.text.clone()
                }
                ReadingKind::Control {
                    value, password, ..
                } if known.contains(&node) => {
                    held.insert(node, (value.clone(), *password));
                    if let Some(p) = open.take() {
                        p.end(&mut said);
                    }
                    continue;
                }
                ReadingKind::Control {
                    value,
                    password: false,
                    ..
                } => [r.text.as_str(), value.as_deref().unwrap_or_default()].join(" "),
                ReadingKind::Link { .. } => {
                    if let Some(p) = open.take() {
                        p.end(&mut said);
                    }
                    if !known.contains(&node) && !covered.contains(&node) {
                        said.push((
                            node,
                            Piece::Link {
                                node,
                                name: r.text.clone(),
                                place,
                            },
                        ));
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(p) = open.take() {
                p.end(&mut said);
            }
            open = Some(Paragraph {
                node,
                block,
                text,
                place,
            });
            if said.len() > MOST {
                break;
            }
        }
        if let Some(p) = open {
            p.end(&mut said);
        }
        if said.len() > MOST {
            said.truncate(MOST);
            if let Some((_, Piece::Text { text, .. } | Piece::Link { name: text, .. })) =
                said.last_mut()
            {
                *text = "The rest of this page is too long to be read here.".into();
            }
        }
        self.merge(said, held)
    }

    /// Puts the regions between the texts, by where they are in the document.
    fn merge(
        &self,
        said: Vec<(u32, Piece)>,
        mut held: HashMap<u32, (Option<String>, bool)>,
    ) -> Vec<Piece> {
        let doc = self.session.document();
        let order: HashMap<u32, usize> = doc
            .document_element()
            .into_iter()
            .flat_map(|root| std::iter::once(root).chain(doc.descendants(root)))
            .enumerate()
            .map(|(i, n)| (n.index() as u32, i))
            .collect();
        let rank = |node: u32| order.get(&node).copied().unwrap_or(usize::MAX);
        let mut seen = HashSet::new();
        // Where one covers another the engine lists them as they are painted. An open menu is last.
        let mut regions: Vec<_> = self.regions().iter().collect();
        regions.sort_by_key(|r| (in_menu(r), rank(r.node)));
        let mut regions = regions
            .into_iter()
            .map(|r| r.node)
            .filter(|&n| seen.insert(n))
            .peekable();
        let mut out = Vec::new();
        let mut region = |node| {
            let (value, password) = held.remove(&node).unwrap_or_default();
            Piece::Region {
                node,
                value,
                password,
            }
        };
        for (node, piece) in said {
            while let Some(r) = regions.next_if(|&r| rank(r) <= rank(node)) {
                out.push(region(r));
            }
            out.push(piece);
        }
        out.extend(regions.map(region));
        out
    }
}
