//! List marker text and ordinals (CSS Lists 3).
//!
//! Box construction uses the CSS list-item counter when present, falling
//! back to the ordinal from the item's HTML list owner.

use lhtml_css::{counters::counter_text, properties::ListStyleType};

/// Reserve at least one em for a symbolic bullet, aligned to the outside
/// of that cell. Numbers and images use their actual width.
pub(crate) fn outside_gap(kind: ListStyleType, em: f32, width: f32, image: bool) -> f32 {
    use ListStyleType::{Circle, Disc, Square};
    let extra = if !image && matches!(kind, Disc | Circle | Square) {
        (em - width).max(0.)
    } else {
        0.
    };
    em * 0.25 + extra
}

/// The marker text for one list item: a bullet, a number, a letter or a roman
/// numeral, with the trailing period the engine draws. `None` and `Other` have
/// no marker.
pub fn marker_text(kind: ListStyleType, ordinal: i32) -> String {
    use ListStyleType::*;
    let mut text = counter_text(kind, ordinal);
    if matches!(
        kind,
        Decimal
            | DecimalLeadingZero
            | LowerGreek
            | Armenian
            | Georgian
            | LowerAlpha
            | UpperAlpha
            | LowerRoman
            | UpperRoman
    ) {
        text.push('.');
    }
    text
}

/// The ordinal of each list item: `start` (1 when absent) for the first, then
/// one more than the previous, unless the item's own `value` resets the count.
pub fn ordinals(start: Option<i32>, values: &[Option<i32>]) -> Vec<i32> {
    let mut next = start.unwrap_or(1);
    let mut out = Vec::with_capacity(values.len());
    for value in values {
        let current = value.unwrap_or(next);
        out.push(current);
        next = current.saturating_add(1);
    }
    out
}
