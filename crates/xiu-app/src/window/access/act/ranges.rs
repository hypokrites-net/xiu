use super::super::tree::{RangeOp, Source, TextRange};
use super::*;
use xiu_core::line::LineEditor;
use xiu_term::Term;

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(super) fn apply_range(&mut self, key: Key, keys: Keys, request: TextRange) -> bool {
        if !self.focused || self.surfaces.owner().is_some() {
            return false;
        }
        if let Key::Document(id) = key {
            if !self.shown()
                || self.keyboard.page.active()
                || self.surfaces.front != Front::Tab
                || self.surfaces.active_id() != id
                || self.html_visible()
            {
                return false;
            }
            let accepted = self.surfaces.tabs.as_ref().is_some_and(|tab| {
                tab.state.with(|s| {
                    let Some(motion) = terminal(&mut s.term, &request, s.scroll.anchor) else {
                        return false;
                    };
                    if let Some(motion) = motion {
                        s.scroll.apply(&s.term, motion);
                    }
                    true
                })
            });
            if accepted && !matches!(request.op, RangeOp::Reveal { .. }) {
                self.leave_mark();
                if !request.at.is_empty() && request.op != RangeOp::Remove {
                    self.publish_selection();
                }
            }
            return accepted;
        }
        if self.composing || self.key_owner(keys, false) != key {
            return false;
        }
        let select = |edit: &mut LineEditor| {
            request
                .bytes(edit.text(), edit.selection())
                .is_some_and(|bytes| edit.select_bytes(bytes))
        };
        match key {
            Key::Input => self.shell.as_mut().is_some_and(|shell| {
                request
                    .bytes(shell.input().0, shell.input_selection())
                    .is_some_and(|r| shell.select_input(r))
            }),
            Key::Address => self
                .surfaces
                .address
                .as_mut()
                .is_some_and(|a| a.spoken().0.is_some() && select(&mut a.edit)),
            Key::Find(_) => self
                .surfaces
                .find
                .as_mut()
                .is_some_and(|f| select(&mut f.edit)),
            Key::Editor(_) => self
                .shell
                .as_ref()
                .and_then(|shell| self.keyboard.page.line_editor(shell))
                .is_some_and(select),
            _ => false,
        }
    }
}

/// Check and act under the same lock as output. The viewport we read here
/// starts where the reader was looking, even after a wheel or a burst of output.
fn terminal(term: &mut Term, request: &TextRange, anchor: Option<u64>) -> Option<Option<Motion>> {
    let Source::Screen(snapshot) = &request.source else {
        return None;
    };
    let (old, alt) = snapshot.content.origin?;
    if term.alt_screen() != alt {
        return None;
    }
    let now = term.accessible(old);
    let (top, _) = now.origin?;
    let at = request.source.screen_range(&now, request.at.clone())?;
    let (row, _, _) = now.cell(at.start)?;
    let (end, _, _) = now.cell(at.end.saturating_sub(1).max(at.start))?;
    if let RangeOp::Reveal { top: align } = request.op {
        if alt {
            return None;
        }
        let live = term.line_of(0, 0);
        let from = anchor.unwrap_or(live).clamp(term.first_line(), live);
        let to = if align {
            top + row as u64
        } else {
            (top + end as u64 + 1).saturating_sub(term.rows() as u64)
        };
        let up = isize::try_from(i128::from(from) - i128::from(to)).ok()?;
        return Some(Some(Motion::Lines(up)));
    }
    let same = now.selection.as_slice() == std::slice::from_ref(&at);
    match request.op {
        RangeOp::Remove if !same => return None,
        RangeOp::Replace if now.selection.len() != 1 => return None,
        RangeOp::Add if !at.is_empty() && term.selection().is_some() && !same => return None,
        _ => {}
    }
    if at.is_empty() || request.op == RangeOp::Remove {
        term.clear_selection();
    } else {
        term.select_accessible(&now, at)?;
    }
    Some(None)
}
