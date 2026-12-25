//! CSS counters: a pure resolver for the counter values visible to each element.
//!
//! The property registry stores `counter-reset`, `counter-set` and `counter-increment`
//! lists. This module walks a pre-order list of entries and applies CSS's scoping rule:
//! a reset creates a new counter instance visible to the element, its descendants and
//! following siblings; increments and sets change the nearest visible instance, creating
//! one at the element's depth when no counter is in scope.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::properties::{ContentItem, Counter, CounterExpression, ListStyleType};

/// The counter values visible to one element, after its own declarations apply.
pub type CounterValues = BTreeMap<String, i32>;

/// Every counter instance visible to one element, grouped by name.
///
/// Each vector is ordered from the outermost to the innermost instance, which
/// is the order `counters()` joins them in. A name with no instance in scope
/// is absent from the map; [`counter_value`] and [`format_counters`] treat
/// that as an implicit counter reset to 0.
pub type CounterScopes = BTreeMap<String, Vec<i32>>;

/// One element's counter declarations, in pre-order document sequence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CounterEntry<'a> {
    /// The element's tree depth. The caller must supply entries in pre-order.
    pub depth: usize,
    /// `counter-reset` entries.
    pub reset: &'a [Counter],
    /// `counter-set` entries.
    pub set: &'a [Counter],
    /// `counter-increment` entries.
    pub increment: &'a [Counter],
}

/// Keep only live instances during the box walk. A reset lasts through
/// following siblings, including the parent's ::after.
#[derive(Default)]
pub struct Counters {
    values: HashMap<String, Vec<(usize, i32)>>,
    created: Vec<(usize, Arc<str>)>,
    work: usize,
}

impl Counters {
    pub fn used(&self) -> bool {
        self.work != 0
    }

    /// Apply declarations before rendering the element or its generated content.
    pub fn apply(&mut self, depth: usize, style: &crate::ComputedValues, limit: usize) {
        self.enter(
            CounterEntry {
                depth,
                reset: &style.counter_reset,
                increment: &style.counter_increment,
                set: &style.counter_set,
            },
            style.display == crate::properties::Display::ListItem,
            limit,
        );
    }

    /// The nearest CSS list-item counter, or None to use the HTML ordinal.
    pub fn list_item(&self) -> Option<i32> {
        self.values.get("list-item")?.last().map(|&(_, value)| value)
    }

    fn enter(&mut self, entry: CounterEntry<'_>, mut implicit_list_item: bool, limit: usize) {
        let depth = entry.depth;
        enum Operation {
            Reset,
            Increment,
            Set,
        }
        use Operation::*;
        for (op, list) in [(Reset, entry.reset), (Increment, entry.increment), (Set, entry.set)] {
            for counter in list {
                // Bound repeated matches of large counter declarations.
                self.work = self.work.saturating_add(1 + counter.name.len());
                if self.work > limit {
                    return;
                }
                let name = counter.name.as_str();
                if matches!(op, Increment) && name == "list-item" {
                    implicit_list_item = false;
                }
                let reset = matches!(op, Reset);
                let stack = if let Some(values) = self.values.get_mut(name) {
                    values
                } else {
                    self.values.entry(name.to_owned()).or_default()
                };
                if stack.last().is_none_or(|(d, _)| reset && *d < depth) {
                    self.created.push((depth, Arc::from(name)));
                    stack.push((depth, 0));
                }
                let value = &mut stack.last_mut().unwrap().1;
                // Ignore an increment outside the supported range. Subsequent
                // operations still see the last representable value.
                *value = if matches!(op, Increment) {
                    value.checked_add(counter.value).unwrap_or(*value)
                } else {
                    counter.value
                };
            }
            // Increment an existing CSS counter before counter-set. Lists
            // without one retain HTML numbering, including start and value.
            if matches!(op, Increment)
                && implicit_list_item
                && let Some((_, value)) = self.values.get_mut("list-item").and_then(|stack| stack.last_mut())
            {
                *value = value.saturating_add(1);
            }
        }
    }

    /// Discard the instances created by a completed sibling group and its descendants.
    pub fn leave(&mut self, depth: usize) {
        while self.created.last().is_some_and(|(d, _)| *d >= depth) {
            let (_, name) = self.created.pop().unwrap();
            let stack = self.values.get_mut(name.as_ref()).unwrap();
            stack.pop();
            if stack.is_empty() {
                self.values.remove(name.as_ref());
            }
        }
    }

    pub fn render(&self, expr: &CounterExpression, limit: usize) -> String {
        let CounterExpression { name, separator, style } = expr;
        let mut values = self.values.get(name.as_str()).map_or(&[(0, 0)][..], Vec::as_slice);
        if separator.is_none() {
            values = &values[values.len() - 1..];
        }
        let mut out = String::new();
        for (index, &(_, value)) in values.iter().enumerate() {
            let number = counter_text(*style, value);
            let sep = if index == 0 {
                ""
            } else {
                separator.as_deref().unwrap_or("")
            };
            if out.len() + sep.len() + number.len() > limit {
                break;
            }
            out.push_str(sep);
            out.push_str(&number);
        }
        out
    }
}

/// Format a counter without the marker suffix.
pub fn counter_text(kind: ListStyleType, ordinal: i32) -> String {
    match kind {
        ListStyleType::None | ListStyleType::Other => String::new(),
        ListStyleType::Disc => "\u{2022}".to_string(),
        ListStyleType::Circle => "\u{25e6}".to_string(),
        ListStyleType::Square => "\u{25aa}".to_string(),
        ListStyleType::DisclosureOpen => "\u{25be}".to_string(),
        ListStyleType::DisclosureClosed => "\u{25b8}".to_string(),
        ListStyleType::Decimal => ordinal.to_string(),
        // The sign counts toward the two-character minimum width.
        ListStyleType::DecimalLeadingZero => format!("{ordinal:02}"),
        ListStyleType::LowerGreek => alpha(ordinal, "αβγδεζηθικλμνξοπρστυφχψω"),
        ListStyleType::Armenian => additive(ordinal, 9999, "ԱԲԳԴԵԶԷԸԹԺԻԼԽԾԿՀՁՂՃՄՅՆՇՈՉՊՋՌՍՎՏՐՑՒՓՔ"),
        ListStyleType::Georgian => additive(ordinal, 19999, "აბგდევზჱთიკლმნჲოპჟრსტჳფქღყშჩცძწჭხჴჯჰჵ"),
        ListStyleType::LowerAlpha => alpha(ordinal, "abcdefghijklmnopqrstuvwxyz"),
        ListStyleType::UpperAlpha => alpha(ordinal, "ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        ListStyleType::LowerRoman => roman(ordinal),
        ListStyleType::UpperRoman => roman(ordinal).to_ascii_uppercase(),
    }
}

/// Additive symbols in ascending order, nine per decimal place.
fn additive(ordinal: i32, max: i32, symbols: &str) -> String {
    if !(1..=max).contains(&ordinal) {
        return ordinal.to_string();
    }
    let mut out = String::new();
    for (place, power) in [1, 10, 100, 1000, 10000].into_iter().enumerate().rev() {
        let digit = (ordinal / power % 10) as usize;
        if digit != 0 {
            out.push(symbols.chars().nth(place * 9 + digit - 1).unwrap());
        }
    }
    out
}

/// Bijective numbering with decimal fallback for non-positive values.
fn alpha(ordinal: i32, alphabet: &str) -> String {
    if ordinal <= 0 {
        return ordinal.to_string();
    }
    let mut n = ordinal as usize;
    let radix = alphabet.chars().count();
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push(alphabet.chars().nth(n % radix).unwrap());
        n /= radix;
    }
    letters.into_iter().rev().collect()
}

/// Roman numerals for 1 to 3999; zero, negative and larger ordinals fall back
/// to decimal.
fn roman(ordinal: i32) -> String {
    if !(1..=3999).contains(&ordinal) {
        return ordinal.to_string();
    }
    const TABLE: &[(i32, &str)] = &[
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut n = ordinal;
    let mut out = String::new();
    for &(value, text) in TABLE {
        while n >= value {
            out.push_str(text);
            n -= value;
        }
    }
    out
}

/// Quote nesting follows document order, even for silent items and quotes: none.
/// The current element supplies both opening and closing pairs independently.
pub fn quote_text<'a>(depth: &mut usize, item: &ContentItem, pairs: &'a [(String, String)]) -> Option<&'a str> {
    use ContentItem::*;
    let level = match item {
        OpenQuote | NoOpenQuote => {
            let level = *depth;
            *depth = depth.saturating_add(1);
            level
        }
        CloseQuote | NoCloseQuote => {
            *depth = depth.checked_sub(1)?;
            *depth
        }
        _ => return None,
    };
    let pair = pairs.get(level).or_else(|| pairs.last())?;
    match item {
        OpenQuote => Some(&pair.0),
        CloseQuote => Some(&pair.1),
        _ => None,
    }
}

/// Resolve counters outermost first. At each entry, discard finished sibling
/// groups, then reset, increment and finally set the innermost instance.
pub fn resolve_counter_scopes(entries: &[CounterEntry<'_>]) -> Vec<CounterScopes> {
    let mut counters = Counters::default();
    let mut out = Vec::with_capacity(entries.len());
    for &entry in entries {
        if let Some(child_depth) = entry.depth.checked_add(1) {
            counters.leave(child_depth);
        }
        counters.enter(entry, false, usize::MAX);
        out.push(
            counters
                .values
                .iter()
                .map(|(name, stack)| (name.clone(), stack.iter().map(|&(_, value)| value).collect()))
                .collect(),
        );
    }
    out
}

/// Resolves the counter values for each entry in a pre-order list.
///
/// Declarations apply in the order reset, increment, set. A reset always creates a new
/// instance at the element's depth. A set updates the nearest visible instance, or creates
/// one when none exists. An increment updates the nearest visible instance, or creates one
/// with the increment as its value when none exists.
pub fn resolve_counters(entries: &[CounterEntry<'_>]) -> Vec<CounterValues> {
    let mut out = Vec::with_capacity(entries.len());
    for scopes in resolve_counter_scopes(entries) {
        let mut values = CounterValues::new();
        for (name, instances) in scopes {
            if let Some(value) = instances.last() {
                values.insert(name, *value);
            }
        }
        out.push(values);
    }
    out
}

/// The innermost visible value of `name`, or 0 when no counter of that name is
/// in scope (an implicit reset to 0).
pub fn counter_value(scopes: &CounterScopes, name: &str) -> i32 {
    scopes.get(name).and_then(|values| values.last()).copied().unwrap_or(0)
}

/// Formats `counters(name, separator)` for `name`: every visible instance,
/// outermost first, joined by `separator`, or `"0"` when no counter of that
/// name is in scope (an implicit reset to 0).
pub fn format_counters(scopes: &CounterScopes, name: &str, separator: &str) -> String {
    match scopes.get(name) {
        Some(values) if !values.is_empty() => values
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join(separator),
        _ => "0".to_owned(),
    }
}
