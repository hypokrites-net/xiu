//! Translate only ranges whose text survives. A terminal's row numbers outlive
//! the viewport. Within a row or a field, keep only an unambiguous unchanged part.
use super::super::tree::{RangeOp, Source, TextRange};
use super::*;
use xiu_term::access::Text;

fn byte(text: &str, at: usize) -> usize {
    text.char_indices().nth(at).map_or(text.len(), |(i, _)| i)
}

fn rebase(old: &str, new: &str, at: Range<usize>) -> Option<Range<usize>> {
    if at.start > at.end || at.end > old.chars().count() {
        return None;
    }
    if old == new {
        return Some(at);
    }
    let start = byte(old, at.start);
    let end = byte(old, at.end);
    let prefix = new.starts_with(&old[..end]);
    let suffix = new.ends_with(&old[start..]);
    if prefix && suffix {
        return None;
    }
    if at.is_empty() {
        if prefix && start > 0 {
            return Some(at);
        }
        if suffix && start < old.len() {
            let pos = new[..new.len() - (old.len() - start)].chars().count();
            return Some(pos..pos);
        }
        return None;
    }
    let needle = &old[start..end];
    let unique = |s: &str| s.find(needle).filter(|i| Some(*i) == s.rfind(needle));
    unique(old)?;
    let pos = new[..unique(new)?].chars().count();
    (prefix || suffix).then_some(pos..pos + at.len())
}

impl Passage<'_> {
    pub fn source(&self) -> Source {
        match &self.node.text {
            Some(s) => Source::Screen(s.clone()),
            None => Source::Field(self.text.into()),
        }
    }

    pub fn request(&self, at: Range<usize>, op: RangeOp) -> Option<TextRange> {
        if at.start > at.end
            || at.end > self.len
            || !self.node.allows.has(super::super::tree::Allows::RANGE)
        {
            return None;
        }
        if !matches!(op, RangeOp::Reveal { .. }) && !self.boundaries(&at) {
            return None;
        }
        let selected = &self.selection;
        match op {
            RangeOp::Add
                if !at.is_empty()
                    && !selected.is_empty()
                    && selected.as_slice() != std::slice::from_ref(&at) =>
            {
                return None;
            }
            RangeOp::Remove if selected.as_slice() != std::slice::from_ref(&at) => return None,
            RangeOp::Replace if selected.len() != 1 => return None,
            RangeOp::Reveal { .. }
                if self
                    .drawn
                    .is_none_or(|d| d.content.origin.is_none_or(|(_, alt)| alt)) =>
            {
                return None;
            }
            _ => {}
        }
        Some(TextRange {
            at,
            source: self.source(),
            op,
        })
    }

    fn boundaries(&self, at: &Range<usize>) -> bool {
        let boundary = |n| n == self.len || self.clusters().any(|(i, _)| i == n);
        boundary(at.start) && boundary(at.end)
    }
}

impl Source {
    pub fn field_range(&self, now: &str, at: Range<usize>) -> Option<Range<usize>> {
        let Self::Field(old) = self else { return None };
        rebase(old, now, at)
    }

    /// Compare only the affected absolute rows. Output elsewhere may have
    /// changed both the viewport and the scalar count before the selection.
    pub fn screen_range(&self, now: &Text, at: Range<usize>) -> Option<Range<usize>> {
        let Self::Screen(old) = self else { return None };
        let old = &old.content;
        let (top, alt) = old.origin?;
        let (first, other) = now.origin?;
        if alt != other
            || now.concealed
            || old.concealed
            || at.start > at.end
            || at.end > old.text.chars().count()
        {
            return None;
        }
        let rows: Vec<_> = old.row_starts().collect();
        let current: Vec<_> = now.row_starts().collect();
        let row = |offset| rows.partition_point(|&s| s <= offset).checked_sub(1);
        let a = row(at.start)?;
        let b = row(at.end.saturating_sub(1).max(at.start))?;
        let i = usize::try_from((top + a as u64).checked_sub(first)?).ok()?;
        let j = i.checked_add(b - a)?;
        current.get(j)?;
        let part = |text: &str, starts: &[usize], a: usize, b: usize| {
            byte(text, starts[a])..starts.get(b + 1).map_or(text.len(), |&n| byte(text, n))
        };
        let before = &old.text[part(&old.text, &rows, a, b)];
        let after = &now.text[part(&now.text, &current, i, j)];
        let moved = rebase(before, after, at.start - rows[a]..at.end - rows[a])?;
        Some(current[i] + moved.start..current[i] + moved.end)
    }
}

impl TextRange {
    pub fn bytes(&self, now: &str, selection: Range<usize>) -> Option<Range<usize>> {
        let at = self.source.field_range(now, self.at.clone())?;
        let range = byte(now, at.start)..byte(now, at.end);
        match self.op {
            RangeOp::Remove if range == selection => Some(range.end..range.end),
            RangeOp::Remove | RangeOp::Reveal { .. } => None,
            RangeOp::Add if !range.is_empty() && !selection.is_empty() && selection != range => {
                None
            }
            RangeOp::Replace if selection.is_empty() => None,
            _ => Some(range),
        }
    }
}
