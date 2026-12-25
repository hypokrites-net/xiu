//! Active formatting elements and the adoption agency (HTML 13.2.4.3 and 13.2.6.4.7).

use super::*;
use std::hash::BuildHasher;

impl TreeBuilder {
    /// Entries after the last marker belong to the current cell, caption, template or object.
    fn active_entries(&self) -> impl Iterator<Item = (usize, NodeId)> + '_ {
        self.formatting
            .iter()
            .enumerate()
            .rev()
            .map_while(|(pos, entry)| entry.map(|id| (pos, id)))
    }

    pub(super) fn clear_formatting(&mut self) {
        while let Some(Some(id)) = self.formatting.pop() {
            self.forget_formatting(id);
        }
    }

    // An order-independent fingerprint filters out all but potential fourth matches.
    // Attribute equality below still decides eviction, including on hash collisions.
    fn formatting_key(&self, id: NodeId) -> u64 {
        let e = self.doc.element(id).unwrap();
        let hasher = self.formatting_counts.hasher();
        let attrs = e
            .attrs
            .iter()
            .fold(0u64, |sum, attr| sum.wrapping_add(hasher.hash_one(attr)));
        hasher.hash_one((&e.name, e.attrs.len(), attrs))
    }

    fn forget_formatting(&mut self, id: NodeId) {
        let key = self.formatting_key(id);
        let count = self.formatting_counts.get_mut(&key).unwrap();
        *count -= 1;
        if *count == 0 {
            self.formatting_counts.remove(&key);
        }
    }

    fn remove_formatting(&mut self, pos: usize) {
        let id = self.formatting.remove(pos).unwrap();
        self.forget_formatting(id);
    }

    fn open_position(&self, id: NodeId) -> Option<usize> {
        self.open.position_of_html(id, &self.doc.element(id)?.name.local)
    }

    pub(super) fn reconstruct_formatting(&mut self) {
        let start = self
            .active_entries()
            .take_while(|&(_, id)| self.open_position(id).is_none())
            .last()
            .map(|(pos, _)| pos);
        if let Some(start) = start {
            for pos in start..self.formatting.len() {
                let old = self.formatting[pos].unwrap();
                let bytes = attribute_bytes(&self.doc.element(old).unwrap().attrs);
                if !self.can_fit(1, bytes) {
                    return;
                }
                let element = self.doc.element(old).unwrap();
                let Some(id) = self.insert_element(element.name.clone(), element.attrs.clone()) else {
                    return;
                };
                self.formatting[pos] = Some(id);
            }
        }
    }

    pub(super) fn start_formatting(&mut self, tag: Tag) {
        if tag.name == "a" {
            let existing = self.active_entries().find(|&(_, id)| self.doc.is_html_element(id, "a"));
            if let Some((_, old)) = existing {
                self.error("nested a");
                self.adopt_formatting("a");
                if let Some(pos) = self.formatting.iter().rposition(|&entry| entry == Some(old)) {
                    self.remove_formatting(pos);
                }
                if let Some(pos) = self.open_position(old) {
                    self.open.remove_at(pos, &self.doc);
                }
            }
        }
        self.reconstruct_formatting();
        if tag.name == "nobr" && self.in_scope(&["nobr"], Boundary::Default) {
            self.error("nested nobr");
            self.adopt_formatting("nobr");
            self.reconstruct_formatting();
        }
        let Some(id) = self.insert_html(tag) else { return };
        let key = self.formatting_key(id);
        if self.formatting_counts.get(&key).copied().unwrap_or(0) >= 3 {
            let new = self.doc.element(id).unwrap();
            // The fourth equivalent entry after the latest marker evicts the oldest.
            let oldest = self
                .active_entries()
                .filter(|&(_, other)| {
                    let old = self.doc.element(other).unwrap();
                    old.name == new.name
                        && old.attrs.len() == new.attrs.len()
                        && old.attrs.iter().all(|attr| new.attrs.contains(attr))
                })
                .nth(2)
                .map(|(pos, _)| pos);
            if let Some(pos) = oldest {
                self.remove_formatting(pos);
            }
        }
        *self.formatting_counts.entry(key).or_default() += 1;
        self.formatting.push(Some(id));
    }

    fn clone_formatting(&mut self, id: NodeId) -> NodeId {
        let e = self.doc.element(id).unwrap();
        self.doc.create_element(e.name.clone(), e.attrs.clone())
    }

    pub(super) fn logical_depth(&self, mut node: NodeId) -> Option<usize> {
        let mut depth = 0;
        while node != NodeId::DOCUMENT {
            if let Some(parent) = self.doc.parent(node) {
                depth += 1;
                node = parent;
            } else {
                // A template contents fragment contributes its host's depth.
                node = *self.template_hosts.get(&node)?;
            }
        }
        Some(depth)
    }

    fn adoption_depth_fits(&self, block: NodeId, parent: NodeId, wrappers: usize) -> bool {
        let limit = MAX_TREE_DEPTH + 1;
        if self.doc.len().saturating_add(wrappers + 1) <= limit {
            return true;
        }
        let Some(parent_depth) = self.logical_depth(parent) else {
            return false;
        };
        let block_depth = parent_depth + wrappers + 1;
        // The extra formatting clone will wrap all of the block's old children.
        if block_depth + 1 > limit {
            return false;
        }
        if self.logical_depth(block).is_some_and(|old| old > block_depth) {
            return true;
        }
        // Only a block whose children will move deeper needs a subtree check. Include
        // detached template contents in that check and walk siblings without recursion.
        let Some(child) = self.doc.first_child(block) else {
            return true;
        };
        let mut pending = vec![(child, block_depth + 2)];
        while let Some((node, depth)) = pending.pop() {
            if depth > limit {
                return false;
            }
            if let Some(next) = self.doc.next_sibling(node) {
                pending.push((next, depth));
            }
            let children = self.doc.element(node).and_then(|e| e.template_contents).unwrap_or(node);
            if let Some(child) = self.doc.first_child(children) {
                pending.push((child, depth + 1));
            }
        }
        true
    }

    pub(super) fn adopt_formatting(&mut self, name: &str) {
        if self.current_is(&[name]) && !self.active_entries().any(|(_, id)| Some(id) == self.current()) {
            self.open.pop(&self.doc);
            return;
        }
        for _ in 0..8 {
            let entry = self
                .active_entries()
                .find(|&(_, id)| self.doc.is_html_element(id, name));
            let Some((list_pos, formatting)) = entry else {
                self.any_other_end_tag(name);
                return;
            };
            let Some(stack_pos) = self.open_position(formatting) else {
                self.error("formatting element no longer open");
                self.remove_formatting(list_pos);
                return;
            };
            if Some(stack_pos)
                < self
                    .open
                    .last_boundary(Boundary::Default)
                    .max(self.open.last_html("select"))
            {
                self.error("formatting element outside scope");
                return;
            }
            if self.current() != Some(formatting) {
                self.error("formatting end tag closes elements left open");
            }
            let block_pos = self.open[stack_pos + 1..]
                .iter()
                .position(|&node| is_special(self.doc.element(node).unwrap()))
                .map(|offset| stack_pos + 1 + offset);
            let Some(block_pos) = block_pos else {
                self.open.truncate(stack_pos, &self.doc);
                self.remove_formatting(list_pos);
                return;
            };

            let block = self.open[block_pos];
            let common = self.open[stack_pos - 1];
            let (parent, before) = self.insertion_location(Some(common));
            // Only the first three nodes examined by the inner loop can be cloned.
            let mut wrappers = 0;
            let mut bytes = attribute_bytes(&self.doc.element(formatting).unwrap().attrs);
            for &id in self.open[stack_pos + 1..block_pos]
                .iter()
                .rev()
                .take(3)
                .filter(|&&id| self.formatting.iter().rev().any(|&entry| entry == Some(id)))
            {
                wrappers += 1;
                bytes += attribute_bytes(&self.doc.element(id).unwrap().attrs);
            }
            if !self.adoption_depth_fits(block, parent, wrappers) {
                self.open.remove_at(stack_pos, &self.doc);
                self.remove_formatting(list_pos);
                return;
            }
            // Reserve every clone before detaching the block or modifying either list.
            if !self.fits(wrappers + 1, bytes) {
                return;
            }
            let tail = self.open[block_pos + 1..].to_vec();
            let mut bookmark = list_pos;
            let mut last = block;
            let mut replacements = Vec::new();
            for (index, pos) in (stack_pos + 1..block_pos).rev().enumerate() {
                let id = self.open[pos];
                let Some(list) = self.formatting.iter().rposition(|&entry| entry == Some(id)) else {
                    continue;
                };
                if index >= 3 {
                    self.remove_formatting(list);
                    bookmark -= usize::from(list < bookmark);
                    continue;
                }
                let copy = self.clone_formatting(id);
                self.formatting[list] = Some(copy);
                if last == block {
                    bookmark = list + 1;
                }
                self.doc.append_child(copy, last);
                last = copy;
                replacements.push(copy);
            }
            self.doc.insert_before(parent, last, before);
            let copy = self.clone_formatting(formatting);
            self.doc.move_children(block, copy);
            self.doc.append_child(block, copy);

            let list = self
                .formatting
                .iter()
                .position(|&entry| entry == Some(formatting))
                .unwrap();
            self.formatting.remove(list);
            bookmark -= usize::from(list < bookmark);
            self.formatting.insert(bookmark, Some(copy));
            // Rebuild just the affected suffix so scope/name indices stay in sync.
            self.open.truncate(stack_pos, &self.doc);
            for id in replacements.into_iter().rev().chain([block, copy]).chain(tail) {
                self.open.push(id, &self.doc);
            }
        }
    }
}
