//! Map the display copy back to the editable scalars. Prompt, selection
//! delimiters and the bar drawn for a caret have no offsets of their own.
use super::*;
use xiu_core::text::{cells, str_width, wrap};
use xiu_term::width::Widths;

struct Display {
    text: String,
    offsets: Vec<Option<usize>>,
    caret: usize,
}

impl Display {
    fn of(node: &Node, prefix: &str, bar: bool) -> Self {
        let line = node.line.as_ref().unwrap();
        let mut text = prefix.to_owned();
        let mut offsets = vec![None; prefix.chars().count()];
        let mut caret = 0;
        for (i, c) in node
            .value
            .as_deref()
            .unwrap_or_default()
            .chars()
            .map(Some)
            .chain([None])
            .enumerate()
        {
            let selected = !line.selection.is_empty();
            if selected && i == line.selection.end {
                text.push('⟧');
                offsets.push(None);
            }
            if i == line.caret {
                caret = text.len();
                if bar {
                    text.push('|');
                    offsets.push(None);
                }
            }
            if selected && i == line.selection.start {
                text.push('⟦');
                offsets.push(None);
            }
            if let Some(c) = c {
                text.push(c);
                offsets.push(Some(i));
            }
        }
        Self {
            text,
            offsets,
            caret,
        }
    }

    fn place(&self, node: &mut Node, start: usize, count: usize, area: Option<Area>) {
        let mut offsets = self.offsets[start..start + count].iter().flatten();
        if let (Some(&first), Some(area)) = (offsets.next(), area) {
            let last = offsets.next_back().copied().unwrap_or(first);
            node.glyphs.push((first..last + 1, area));
        }
    }
}

impl Frame {
    pub(super) fn input_places(&self, node: &mut Node, shell: &Shell) {
        let Some((_, grid)) = self.panel else { return };
        let display = Display::of(node, PROMPT, false);
        let wrapped = wrap(&display.text, grid.cols);
        let (first, shown, total) = shell.reach();
        let above = total.saturating_sub(wrapped.end.0 + 1);
        let mut start = 0;
        for glyph in wrapped.placed {
            let n = display.text[glyph.start..glyph.end].chars().count();
            if let Some(row) = (above + glyph.row)
                .checked_sub(first)
                .filter(|&r| r < shown)
            {
                display.place(node, start, n, self.cells(row, glyph.col, 1, glyph.width));
            }
            start += n;
        }
    }

    pub(super) fn address_places(&self, node: &mut Node, tab: Option<xiu_render::TabLabel<'_>>) {
        let mut rect = self.bars.address_rect();
        let w = self.cell.width.max(1);
        let remote = tab.as_ref().is_some_and(|s| s.url.starts_with("ssh://"));
        let pad = w.min(rect.width / 8);
        if !remote || rect.width - 2 * pad >= 8 * w {
            rect.x += pad;
            rect.width -= 2 * pad;
        }
        let mut reserve = 2;
        if let Some(tab) = tab {
            reserve = 3 + tab.state.len() + if remote { 7 } else { 0 };
            if remote {
                let prefix = if rect.width >= 8 * w { 7 * w } else { 6 * w };
                rect.x += prefix;
                rect.width = rect.width.saturating_sub(prefix);
            }
            let state = tab.state.len() as u32 * w;
            let warning = matches!(
                tab.state,
                "key changed" | "key refused" | "check key" | "SSH error"
            );
            let width = if rect.width >= state + if warning { 0 } else { 5 * w } {
                state
            } else {
                w
            };
            rect.width = rect.width.saturating_sub(width + w);
        }
        let columns = ((self.size.0 / w) as usize).saturating_sub(reserve);
        let label = if columns > 22 {
            16
        } else if columns > 6 {
            4
        } else {
            0
        };
        let prefix = label as u32 * w;
        rect.x += prefix;
        rect.width = rect.width.saturating_sub(prefix);
        self.label_places(node, rect, columns.saturating_sub(label + 1), usize::MAX);
    }

    pub(super) fn setting_places(&self, node: &mut Node, layout: &xiu_core::menu::Layout) {
        if layout.first_item != 0 {
            return;
        }
        let Some(mut rect) = layout.rows.first().copied() else {
            return;
        };
        let pad = self.cell.width.min(layout.panel.width / 8);
        rect.x += pad;
        rect.width = rect.width.saturating_sub(2 * pad);
        let columns = self.size.0 / self.cell.width.max(1);
        self.label_places(
            node,
            rect,
            columns.saturating_sub(4).clamp(1, 68) as usize - 1,
            usize::MAX,
        );
    }

    pub(super) fn find_places(&self, node: &mut Node) {
        let mut rect = find_band(self.size.0, self.cell, self.title, self.scale);
        let prefix = 5 * self.cell.width;
        rect.x += prefix;
        rect.width = rect.width.saturating_sub(prefix);
        self.label_places(node, rect, 20, 10);
    }

    fn label_places(&self, node: &mut Node, rect: Rect, left: usize, right: usize) {
        if rect.height < self.cell.height {
            return;
        }
        let display = Display::of(node, "", true);
        let width = str_width(&display.text[..display.caret]);
        let skip = width.saturating_sub(left);
        let widths = Widths::default();
        let mut start = 0;
        let mut x = rect.x;
        let y = rect.y + (rect.height - self.cell.height) / 2;
        for (col, label, _) in cells(&display.text) {
            let n = label.chars().count();
            if col >= skip {
                let span = widths.cluster_width(label) as u32 * self.cell.width;
                if x + span > rect.x + rect.width || col >= right.saturating_add(width + 1) {
                    break;
                }
                display.place(
                    node,
                    start,
                    n,
                    area(Rect {
                        x,
                        y,
                        width: span,
                        height: self.cell.height,
                    }),
                );
                x += span;
            }
            start += n;
        }
    }
}
