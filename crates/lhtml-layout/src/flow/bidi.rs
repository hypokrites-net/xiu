//! CSS 2 §8.6. Bidi order can separate an inline's contents into several
//! pieces even on one line. Its physical edges belong to the outermost pieces.

use super::{BoxId, BoxKind, BoxTree, Budget, Fragment, FragmentKind, HashMap, NodeId};
use crate::{LineFragment, box_tree::collapses_spaces};
use std::ops::Range;
use std::sync::Arc;

pub(super) fn place_inlines(tree: &BoxTree, id: BoxId, lines: &mut [LineFragment], budget: &mut Budget) {
    let mut parents = None;
    for line in lines {
        let children = &mut line.children;
        if !children
            .iter()
            .any(|f| matches!(f, Fragment::Box(b) if b.kind == FragmentKind::Inline))
        {
            continue;
        }
        // The line builder retains DOM order. Even within one leaf, an
        // override can move a collapsible space to the edge of a line.
        let mut previous = f32::NEG_INFINITY;
        let mut crossed = false;
        for child in &*children {
            if let Fragment::Text(t) = child {
                for g in &t.glyphs {
                    let x = t.rect.x + g.x;
                    crossed |= x < previous;
                    previous = x;
                }
            }
        }
        if crossed {
            let parents = parents.get_or_insert_with(|| inline_parents(tree, id));
            place_line(children, parents, budget, tree.get(id).style.letter_spacing);
        }
    }
}

// Static inline fragments and their text are siblings in paint order.
// Recover their actual nesting once for the entire formatting context.
fn inline_parents(tree: &BoxTree, root: BoxId) -> HashMap<NodeId, Option<NodeId>> {
    let mut parents = HashMap::new();
    let mut stack = vec![(root, None)];
    while let Some((id, parent)) = stack.pop() {
        for &child in &tree.get(id).children {
            let b = tree.get(child);
            if let Some(node) = b.node {
                parents.insert(node, parent);
            }
            if matches!(b.kind, BoxKind::Inline | BoxKind::InlinePart { .. }) {
                stack.push((child, b.node));
            }
        }
    }
    parents
}

struct Cluster {
    x: f32,
    advance: f32,
    child: usize,
    glyphs: Range<usize>,
    space: bool,
    cursive: bool,
}

#[derive(Default)]
struct Piece {
    clusters: Range<usize>,
    left: f32,
    right: f32,
}

fn place_line(
    children: &mut Vec<Fragment>,
    parents: &HashMap<NodeId, Option<NodeId>>,
    budget: &mut Budget,
    spacing: f32,
) -> Option<()> {
    let mut owners = Vec::new();
    let mut boxes = HashMap::new();
    let mut clusters = Vec::new();
    let mut origin = None;
    let mut prefix = 0.;
    for (i, child) in children.iter().enumerate() {
        let node = match child {
            Fragment::Box(b) if b.kind == FragmentKind::Inline && b.children.is_empty() => {
                // The box is still in logical position, including alignment and indent.
                // Overlapping advances do not uniquely determine visual order.
                if b.margin.left < 0. || b.margin.right < 0. {
                    return None;
                }
                let gap = if clusters.last().is_some_and(|c: &Cluster| !c.cursive) {
                    spacing
                } else {
                    0.
                };
                origin.get_or_insert(b.margin_box().x - prefix - gap);
                b.node?
            }
            Fragment::Text(t) if t.emphasis.is_none() && t.style.text_autospace == Default::default() => {
                prefix += t.rect.width;
                let mut start = 0;
                for group in t.glyphs.chunk_by(|a, b| a.cluster == b.cluster) {
                    let end = start + group.len();
                    let advance: f32 = group.iter().map(|g| g.advance).sum();
                    let g = group[0];
                    let x = t.rect.x + g.x;
                    if !x.is_finite() || !advance.is_finite() || advance < 0. {
                        return None;
                    }
                    // Controls cannot split a border. Keep combining glyphs
                    // with their base even when they have no advance.
                    if advance > 0. {
                        clusters.push(Cluster {
                            x,
                            advance,
                            child: i,
                            glyphs: start..end,
                            cursive: t
                                .text
                                .get(g.cluster as usize..)
                                .is_some_and(|s| s.starts_with(lhtml_text::unicode::cursive_letter)),
                            space: collapses_spaces(t.style.white_space)
                                && t.text.as_bytes().get(g.cluster as usize) == Some(&b' '),
                        });
                    }
                    start = end;
                }
                match t.node {
                    Some(node) => node,
                    // the marker of a clamp stands after all inline boxes
                    None if i + 1 == children.len() => {
                        owners.push(None);
                        continue;
                    }
                    None => return None,
                }
            }
            // Positioned subtrees and atomic inlines have independent origins.
            _ => return None,
        };
        owners.push(match parents.get(&node)? {
            Some(parent) => Some(*boxes.get(parent)?),
            None => None,
        });
        if matches!(child, Fragment::Box(_)) && boxes.insert(node, i).is_some() {
            return None;
        }
    }

    // Use the resolved order, without running bidi again on a line in isolation.
    clusters.sort_by(|a, b| a.x.total_cmp(&b.x));
    // Collapsed spaces stay in the source run, but cannot open a
    // new fragment or extend an edge after visual reordering.
    let first = clusters.iter().position(|c| !c.space)?;
    let last = clusters.iter().rposition(|c| !c.space)?;
    let clusters = &clusters[first..=last];
    let origin = origin?;

    // A later slice can exceed a limit or leave an inline without an anchor.
    // Keep the limit diagnostic, but only charge pieces we actually emit.
    let saved = budget.begin_measurement();
    let pieces = visual_pieces(children, &owners, clusters, budget);
    let cost = budget.end_measurement(saved);
    let Some(mut pieces) = pieces else {
        budget.truncated |= cost.truncated;
        return None;
    };
    if !budget.commit_measurement(&cost) {
        return None;
    }
    let edges = place_clusters(children, clusters, &mut pieces, origin, spacing);
    emit_pieces(children, pieces, &edges);
    Some(())
}

fn visual_pieces(
    children: &[Fragment],
    owners: &[Option<usize>],
    clusters: &[Cluster],
    budget: &mut Budget,
) -> Option<Vec<Vec<Piece>>> {
    let mut pieces: Vec<Vec<Piece>> = (0..children.len()).map(|_| Vec::new()).collect();
    let mut start = 0;
    for run in clusters.chunk_by(|a, b| a.child == b.child) {
        let end = start + run.len();
        let mut owner = owners[run[0].child];
        while let Some(i) = owner {
            let spans = &mut pieces[i];
            if let Some(last) = spans.last_mut().filter(|p| p.clusters.end == start) {
                last.clusters.end = end;
            } else {
                if !spans.is_empty() {
                    let Fragment::Box(b) = &children[i] else { unreachable!() };
                    if !budget.take(1, 0) || !budget.take_node(b.node, 1) {
                        return None;
                    }
                }
                spans.push(Piece {
                    clusters: start..end,
                    ..Piece::default()
                });
            }
            owner = owners[i];
        }
        start = end;
    }

    // An empty box has no cluster to anchor its edges to.
    if children
        .iter()
        .zip(&pieces)
        .any(|(child, spans)| matches!(child, Fragment::Box(_)) && spans.is_empty())
    {
        return None;
    }
    Some(pieces)
}

fn place_clusters(
    children: &mut [Fragment],
    clusters: &[Cluster],
    pieces: &mut [Vec<Piece>],
    mut x: f32,
    spacing: f32,
) -> Vec<(f32, f32)> {
    // Reserve each edge once. At a shared boundary outer boxes come
    // first, so the stored offsets include only their enclosing edges.
    let mut edges = vec![(0., 0.); clusters.len()];
    // Spacing sits outside the side edges. Each nested visual slice
    // owns only the gaps strictly inside it.
    let mut gaps = vec![spacing; clusters.len()];
    for (child, spans) in children.iter().zip(pieces) {
        if let Fragment::Box(b) = child {
            for span in spans.iter() {
                gaps[span.clusters.start + 1..span.clusters.end].fill(b.style.letter_spacing);
            }
            let first = spans.first_mut().unwrap();
            let left = &mut edges[first.clusters.start].0;
            *left += b.margin.left + b.border.left + b.padding.left;
            first.left = *left;
            let last = spans.last_mut().unwrap();
            let right = &mut edges[last.clusters.end - 1].1;
            *right += b.margin.right + b.border.right + b.padding.right;
            last.right = *right;
        }
    }

    // Without side edges, keep the exact placement (including spaces at
    // soft wraps) chosen by paragraph-wide reordering.
    if edges.iter().all(|&edge| edge == (0., 0.)) {
        return clusters.iter().map(|c| (c.x, c.x + c.advance)).collect();
    }

    // Turn the edge advances into physical bounds as the pen moves.
    let mut lefts = vec![f32::INFINITY; children.len()];
    for (index, (cluster, edge)) in clusters.iter().zip(&mut edges).enumerate() {
        if index != 0 && !clusters[index - 1].cursive {
            x += gaps[index];
        }
        let i = cluster.child;
        let Fragment::Text(t) = &mut children[i] else {
            unreachable!()
        };
        let start = x;
        x += edge.0;
        lefts[i] = lefts[i].min(x);
        let shift = x - cluster.x;
        for g in &mut t.glyphs[cluster.glyphs.clone()] {
            g.x += shift;
        }
        x += cluster.advance + edge.1;
        *edge = (start, x);
    }
    for (child, left) in children.iter_mut().zip(lefts) {
        if let Fragment::Text(t) = child
            && left.is_finite()
        {
            let shift = left - t.rect.x;
            if shift != 0. && !t.style.text_decorations.is_empty() {
                for d in Arc::make_mut(&mut Arc::make_mut(&mut t.style).text_decorations) {
                    d.phase += shift;
                }
            }
            t.rect.x = left;
            for g in &mut t.glyphs {
                g.x -= shift;
            }
        }
    }
    edges
}

// Keep paint and DOM order. Each slice replaces its original inline
// before the text leaves, and only the outside slices retain side edges.
fn emit_pieces(children: &mut Vec<Fragment>, pieces: Vec<Vec<Piece>>, edges: &[(f32, f32)]) {
    for (child, spans) in std::mem::take(children).into_iter().zip(pieces) {
        match child {
            Fragment::Box(b) => {
                let count = spans.len();
                for (index, span) in spans.into_iter().enumerate() {
                    let mut piece = b.clone();
                    if index != 0 {
                        (piece.margin.left, piece.border.left, piece.padding.left) = (0., 0., 0.);
                    }
                    if index + 1 != count {
                        (piece.margin.right, piece.border.right, piece.padding.right) = (0., 0., 0.);
                    }
                    piece.content.x = edges[span.clusters.start].0 + span.left;
                    piece.content.width = edges[span.clusters.end - 1].1 - span.right - piece.content.x;
                    children.push(Fragment::Box(piece));
                }
            }
            _ => children.push(child),
        }
    }
}
