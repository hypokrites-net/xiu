//! Populate the button of a single-select from the final, script-free option tree.

use super::*;
use lhtml_dom::NodeData;

// A single select defaults to one row. Parse the HTML non-negative integer
// prefix only until it exceeds one, so even an arbitrarily large size fits.
fn has_multiple_rows(size: &str) -> bool {
    let value = size.trim_start_matches(is_space);
    let digits = value.strip_prefix('+').unwrap_or(value);
    let mut rows = 0;
    for digit in digits.bytes().take_while(u8::is_ascii_digit) {
        rows = 10 * rows + (digit - b'0');
        if rows > 1 {
            return true;
        }
    }
    false
}

impl TreeBuilder {
    pub(super) fn update_selectedcontent(&mut self) {
        // Find targets in tree order before creating any copies. Count a template's
        // contents as children of its host when computing the available depth.
        let mut pending = vec![(NodeId::DOCUMENT, 0)];
        let mut targets = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while let Some((node, depth)) = pending.pop() {
            if let Some(sibling) = self.doc.next_sibling(node) {
                pending.push((sibling, depth));
            }
            if let Some(child) = self.first_content_child(node) {
                pending.push((child, depth + 1));
            }
            if self.doc.is_html_element(node, "selectedcontent")
                && let Some(select) = self.select_for_button_content(node)
                && seen.insert(select)
            {
                targets.push((select, node, depth));
            }
        }
        for (select, target, depth) in targets.into_iter().rev() {
            if let Some(option) = self.selected_option(select)
                && !self.doc.is_inclusive_ancestor(option, target)
            {
                while let Some(child) = self.doc.first_child(target) {
                    self.doc.detach(child);
                }
                self.copy_option_children(option, target, depth);
                if self.limit_reached.is_some() {
                    break;
                }
            }
        }
    }

    fn first_content_child(&self, node: NodeId) -> Option<NodeId> {
        let parent = self.doc.element(node).and_then(|e| e.template_contents).unwrap_or(node);
        self.doc.first_child(parent)
    }

    fn select_for_button_content(&self, node: NodeId) -> Option<NodeId> {
        let button = self.doc.ancestors(node).find(|&n| {
            ["button", "option", "select", "selectedcontent"]
                .iter()
                .any(|name| self.doc.is_html_element(n, name))
        })?;
        let select = self.doc.parent(button)?;
        (self.doc.is_html_element(button, "button")
            && self.doc.is_html_element(select, "select")
            && self.doc.attr(select, "multiple").is_none()
            && self.doc.children(select).find(|&c| self.doc.is_element(c)) == Some(button))
        .then_some(select)
    }

    fn selected_option(&self, select: NodeId) -> Option<NodeId> {
        let mut first_enabled = None;
        let mut selected = None;
        // None outside a group, otherwise the containing optgroup's disabled state.
        let mut pending = vec![(self.doc.first_child(select)?, None)];
        while let Some((node, group_disabled)) = pending.pop() {
            if let Some(sibling) = self.doc.next_sibling(node) {
                pending.push((sibling, group_disabled));
            }
            if self.doc.is_html_element(node, "option") {
                if group_disabled != Some(true) && self.doc.attr(node, "disabled").is_none() {
                    first_enabled.get_or_insert(node);
                }
                if self.doc.attr(node, "selected").is_some() {
                    selected = Some(node);
                }
            } else if !self.doc.is_html_element(node, "select")
                && !self.doc.is_html_element(node, "datalist")
                && !self.doc.is_html_element(node, "selectedcontent")
                && let Some(child) = self.doc.first_child(node)
            {
                let disabled = if self.doc.is_html_element(node, "optgroup") {
                    if group_disabled.is_some() {
                        continue;
                    }
                    Some(self.doc.attr(node, "disabled").is_some())
                } else {
                    group_disabled
                };
                pending.push((child, disabled));
            }
        }
        let multiple_rows = self.doc.attr(select, "size").is_some_and(has_multiple_rows);
        selected.or(first_enabled.filter(|_| !multiple_rows))
    }

    fn copy_option_children(&mut self, option: NodeId, target: NodeId, depth: usize) {
        let Some(first) = self.doc.first_child(option) else {
            return;
        };
        let (parent, depth) = if depth > MAX_TREE_DEPTH {
            (self.doc.parent(target).unwrap(), depth - 1)
        } else {
            (target, depth)
        };
        let mut pending = vec![(first, parent, depth)];
        while let Some((source, parent, depth)) = pending.pop() {
            let (nodes, bytes) = match self.doc.data(source) {
                NodeData::Element(e) => (element_slots(&e.name), attribute_bytes(&e.attrs)),
                NodeData::ProcessingInstruction { target, data } => (1, target.len() + data.len()),
                NodeData::Text(s) | NodeData::Comment(s) => (1, s.len()),
                _ => continue,
            };
            if !self.fits(nodes, bytes) {
                return;
            }
            let copy = match self.doc.data(source) {
                NodeData::Element(e) => self.doc.create_element(e.name.clone(), e.attrs.clone()),
                NodeData::Text(s) => self.doc.create_text(s.clone()),
                NodeData::ProcessingInstruction { target, data } => {
                    self.doc.create_processing_instruction(target.clone(), data.clone())
                }
                NodeData::Comment(s) => self.doc.create_comment(s.clone()),
                _ => unreachable!(),
            };
            if let Some(sibling) = self.doc.next_sibling(source) {
                pending.push((sibling, parent, depth));
            }
            if let Some(contents) = self.doc.element(copy).and_then(|e| e.template_contents) {
                let host_depth = self.insert_template(copy, contents, parent, None, depth);
                if let Some(child) = self.first_content_child(source) {
                    pending.push((child, contents, host_depth));
                }
                continue;
            }
            self.doc.append_child(parent, copy);
            if let Some(child) = self.first_content_child(source) {
                if depth == MAX_TREE_DEPTH {
                    pending.push((child, parent, depth));
                } else {
                    pending.push((child, copy, depth + 1));
                }
            }
        }
    }
}
