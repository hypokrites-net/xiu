//! The page's own form controls (HTML §4.10): their state, kept here and not in the DOM
//! (value, checkedness, selectedness, dirty flags), what each shows inside its box
//! (§15.5) and the states selectors match.
use lhtml_css::selectors::{FormStates, PseudoClass};
use lhtml_css::values::Rgba;
use lhtml_dom::{Document, NodeData, NodeId};
use lhtml_layout::{ControlContent, Mark};
use std::collections::HashMap;

/// What kind of control an element is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A one-line text field (text, search, email, password, number, url, tel).
    Text {
        password: bool,
        number: bool,
    },
    Checkbox,
    Radio,
    Range,
    Color,
    /// An `input` button (submit, reset, button) or a `button` element.
    Button {
        submit: bool,
        element: bool,
    },
    Hidden,
    Select {
        list: bool,
        multiple: bool,
    },
    Textarea,
    /// Image, file and temporal inputs have a static display only.
    Other,
}

#[derive(Clone, Copy, Debug)]
enum SelectRow {
    Option(usize),
    Group(NodeId),
    Separator(NodeId),
}

#[derive(Clone, Debug)]
pub(crate) struct Control {
    pub kind: Kind,
    pub value: String,
    pub dirty_value: bool,
    pub checked: bool,
    pub dirty_checked: bool,
    /// The caret, in characters from the value's start.
    pub caret: usize,
    /// A select's options in tree order, each with its selectedness.
    pub options: Vec<(NodeId, bool)>,
    /// The option last picked, by its index: where a list box's keys move from.
    active: Option<usize>,
    rows: Vec<SelectRow>,
    pub dirty_selected: bool,
    pub form: Option<NodeId>,
    pub name: String,
    /// The accessible name: never the value (a password's stays private).
    pub label: String,
    /// Disabled by its own attribute or a fieldset's (§4.10.18.5).
    pub disabled: bool,
}

/// The document's form controls, in tree order.
#[derive(Clone, Debug, Default)]
pub(crate) struct Forms {
    has_standalone_states: bool,
    pub order: Vec<NodeId>,
    pub controls: HashMap<NodeId, Control>,
    /// The drop-down select whose list is open, and its highlighted option.
    pub open: Option<(NodeId, usize)>,
    /// The options that are disabled (their own attribute or their optgroup's).
    pub disabled_options: std::collections::HashSet<NodeId>,
    /// The list boxes whose active option is still to be scrolled into view: after a
    /// change of their selection, and until the first input after a load.
    pub reveal: Vec<NodeId>,
    /// The first and the last option a page key can reach in the focused list box.
    pub page: Option<(usize, usize)>,
}

/// Collapses ASCII white space runs and strips the ends (§2.3 "strip and collapse").
fn collapse(text: &str) -> String {
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn kind_of(doc: &Document, n: NodeId) -> Option<Kind> {
    if doc.is_html_element(n, "select") {
        let multiple = doc.attr(n, "multiple").is_some();
        return Some(Kind::Select {
            list: !lhtml_css::ua::is_select_dropdown(doc, n),
            multiple,
        });
    }
    if doc.is_html_element(n, "textarea") {
        return Some(Kind::Textarea);
    }
    if doc.is_html_element(n, "button") {
        // A select's button is inert. Its content belongs to the select.
        if doc.parent(n).is_some_and(|p| doc.is_html_element(p, "select")) {
            return None;
        }
        let kind = doc.attr(n, "type").unwrap_or("submit").trim().to_ascii_lowercase();
        return Some(Kind::Button {
            submit: !matches!(kind.as_str(), "reset" | "button"),
            element: true,
        });
    }
    if !doc.is_html_element(n, "input") {
        return None;
    }
    let kind = doc.attr(n, "type").unwrap_or("text").trim().to_ascii_lowercase();
    Some(match kind.as_str() {
        "checkbox" => Kind::Checkbox,
        "radio" => Kind::Radio,
        "range" => Kind::Range,
        "color" => Kind::Color,
        "hidden" => Kind::Hidden,
        "submit" => Kind::Button {
            submit: true,
            element: false,
        },
        "reset" | "button" => Kind::Button {
            submit: false,
            element: false,
        },
        "image" | "file" | "date" | "month" | "week" | "time" | "datetime-local" => Kind::Other,
        "password" => Kind::Text {
            password: true,
            number: false,
        },
        "number" => Kind::Text {
            password: false,
            number: true,
        },
        _ => Kind::Text {
            password: false,
            number: false,
        },
    })
}

/// A range's minimum, maximum and step (§4.10.5.1.14: 0, 100, 1 by default).
fn range_bounds(doc: &Document, n: NodeId) -> (f64, f64, f64) {
    let number = |name: &str| doc.attr(n, name).and_then(finite_number);
    let min = number("min").unwrap_or(0.);
    let max = number("max").unwrap_or(100.).max(min);
    let step = number("step").filter(|s| *s > 0.).unwrap_or(1.);
    (min, max, step)
}

fn range_base(doc: &Document, n: NodeId) -> f64 {
    doc.attr(n, "min")
        .and_then(finite_number)
        .or_else(|| doc.attr(n, "value").and_then(finite_number))
        .unwrap_or(0.)
}

/// Avoid dropping a decimal endpoint just below an integer step count
/// (e.g. 0.3 / 0.1). Apply the same tolerance to ticks and thumb bounds.
fn step_count(value: f64, base: f64, step: f64) -> f64 {
    let count = (value - base) / step;
    let nearest = count.round();
    if (count - nearest).abs() <= 1e-9 {
        nearest
    } else {
        count
    }
}

/// Like the thumb, ticks occupy a cell of the track, never extra columns.
fn range_track(doc: &Document, n: NodeId, value: &str) -> String {
    let (min, max, step) = range_bounds(doc, n);
    let mut cells = ['─'; 15];
    let last = cells.len() - 1;
    let position = |v: f64| {
        let fraction = if max == min {
            0.
        } else if (max - min).is_finite() {
            (v - min) / (max - min)
        } else {
            (v / 2. - min / 2.) / (max / 2. - min / 2.)
        };
        ((fraction * last as f64).round() as usize).min(last)
    };
    if let Some(id) = doc.attr(n, "list").filter(|id| !id.is_empty())
        && let Some(list) = doc
            .descendants(NodeId::DOCUMENT)
            .find(|&e| doc.attr(e, "id") == Some(id))
        && doc.is_html_element(list, "datalist")
    {
        let any = doc.attr(n, "step").is_some_and(|s| s.eq_ignore_ascii_case("any"));
        let base = range_base(doc, n);
        for o in doc.descendants(list).filter(|&o| doc.is_html_element(o, "option")) {
            if !option_disabled(doc, o)
                && let Some(v) = finite_number(&option_value(doc, o))
                && (min..=max).contains(&v)
                && (any || step_count(v, base, step).fract() == 0.)
            {
                cells[position(v)] = '┬';
            }
        }
    }
    cells[position(value.parse().unwrap_or(min))] = '●';
    cells.into_iter().collect()
}

fn finite_number(s: &str) -> Option<f64> {
    s.trim_ascii().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A fixed-length track, with a distinct indeterminate state when value is absent.
fn progress_track(doc: &Document, n: NodeId) -> String {
    let Some(value) = doc.attr(n, "value") else {
        return "░░░▓▓▓▓░░░".into();
    };
    let max = doc
        .attr(n, "max")
        .and_then(finite_number)
        .filter(|m| *m > 0.)
        .unwrap_or(1.);
    let fraction = finite_number(value).unwrap_or(0.).clamp(0., max) / max;
    let filled = (fraction * 10.).round() as usize;
    format!("{}{}", "█".repeat(filled), "░".repeat(10 - filled))
}

fn format_number(v: f64) -> String {
    let mut s = format!("{v}");
    if s == "-0" {
        s = "0".into();
    }
    s
}

/// The value sanitization algorithm of each type (§4.10.5.1).
fn sanitize(doc: &Document, n: NodeId, kind: Kind, value: &str) -> String {
    match kind {
        Kind::Text { number: true, .. } => {
            let v = value.trim();
            if v.parse::<f64>().is_ok_and(f64::is_finite) && !v.ends_with('.') && !v.starts_with('+') {
                v.to_owned()
            } else {
                String::new()
            }
        }
        Kind::Text { .. } => {
            let stripped: String = value.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
            if doc
                .attr(n, "type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("email"))
            {
                stripped.trim_matches(|c: char| c.is_ascii_whitespace()).to_owned()
            } else {
                stripped
            }
        }
        Kind::Range => {
            let (min, max, step) = range_bounds(doc, n);
            let default = min.midpoint(max);
            let v = finite_number(value).unwrap_or(default).clamp(min, max);
            if doc.attr(n, "step").is_some_and(|s| s.eq_ignore_ascii_case("any")) {
                return format_number(v);
            }
            let base = range_base(doc, n);
            let steps = step_count(v, base, step);
            let low = step_count(min, base, step).ceil();
            let high = step_count(max, base, step).floor();
            if low > high || !steps.is_finite() {
                return format_number(v);
            }
            // Choose the higher allowed value when equidistant.
            let nearest = (steps + 0.5).floor();
            format_number((base + nearest.clamp(low, high) * step).clamp(min, max))
        }
        Kind::Color => {
            let v = value.trim();
            if v.len() == 7 && v.starts_with('#') && v[1..].chars().all(|c| c.is_ascii_hexdigit()) {
                v.to_ascii_lowercase()
            } else {
                "#000000".into()
            }
        }
        _ => value.to_owned(),
    }
}

/// Empty temporal fields reserve the same digit slots as a populated field.
/// Use an ISO display in the absence of platform locale and picker services.
fn static_input(doc: &Document, n: NodeId, value: &str) -> String {
    let kind = doc.attr(n, "type").unwrap_or("").trim().to_ascii_lowercase();
    let (mask, valid) = match kind.as_str() {
        "image" => return doc.attr(n, "alt").filter(|a| !a.is_empty()).unwrap_or("Submit").into(),
        "file" => {
            return if doc.attr(n, "multiple").is_some() {
                "Choose Files  No files chosen".into()
            } else {
                "Choose File  No file chosen".into()
            };
        }
        "time" => ("hh:mm", valid_time(value)),
        "datetime-local" => (
            "yyyy-mm-dd hh:mm",
            value
                .split_once(['T', ' '])
                .is_some_and(|(d, t)| valid_calendar("date", d) && valid_time(t)),
        ),
        "month" => ("yyyy-mm", valid_calendar("month", value)),
        "week" => ("yyyy-Www", valid_calendar("week", value)),
        _ => ("yyyy-mm-dd", valid_calendar("date", value)),
    };
    if valid { value.replace('T', " ") } else { mask.into() }
}

fn pair(s: &str) -> Option<u32> {
    (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn valid_time(s: &str) -> bool {
    let mut fields = s.split(':');
    if !fields.next().and_then(pair).is_some_and(|h| h < 24) || !fields.next().and_then(pair).is_some_and(|m| m < 60) {
        return false;
    }
    let Some(seconds) = fields.next() else { return true };
    let (seconds, fraction) = seconds.split_once('.').unwrap_or((seconds, "0"));
    fields.next().is_none()
        && pair(seconds).is_some_and(|s| s < 60)
        && (1..=3).contains(&fraction.len())
        && fraction.bytes().all(|b| b.is_ascii_digit())
}

fn valid_calendar(kind: &str, s: &str) -> bool {
    let Some((year, rest)) = s.split_once('-') else {
        return false;
    };
    if year.len() < 4 || !year.bytes().all(|b| b.is_ascii_digit()) || year.bytes().all(|b| b == b'0') {
        return false;
    }
    // Gregorian weekdays and leap years repeat every 400 years.
    let y = year.bytes().fold(0u32, |a, d| (10 * a + u32::from(d - b'0')) % 400) + 400;
    let leap = y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    if kind == "week" {
        let prev = y - 1;
        let jan1 = (prev + prev / 4 - prev / 100 + prev / 400) % 7; // Monday = 0
        let weeks = if jan1 == 3 || (jan1 == 2 && leap) { 53 } else { 52 };
        return rest
            .strip_prefix('W')
            .and_then(pair)
            .is_some_and(|w| (1..=weeks).contains(&w));
    }
    if kind == "month" {
        return matches!(pair(rest), Some(1..=12));
    }
    let Some((month, day)) = rest.split_once('-') else {
        return false;
    };
    let days = match pair(month) {
        Some(2) => 28 + u32::from(leap),
        Some(4 | 6 | 9 | 11) => 30,
        Some(1..=12) => 31,
        _ => return false,
    };
    pair(day).is_some_and(|d| (1..=days).contains(&d))
}

fn parse_color(value: &str) -> Option<Rgba> {
    let hex = |i: usize| u8::from_str_radix(value.get(i..i + 2)?, 16).ok();
    Some(Rgba {
        r: hex(1)?,
        g: hex(3)?,
        b: hex(5)?,
        a: 255,
    })
}

fn first_element(doc: &Document, parent: NodeId, tag: &str) -> Option<NodeId> {
    doc.children(parent)
        .find(|&n| doc.is_element(n))
        .filter(|&n| doc.is_html_element(n, tag))
}

/// Substitute the live selection for the parser's initial selectedcontent copy.
fn widget_text(doc: &Document, root: NodeId, mut selection: Option<&str>) -> String {
    let mut out = String::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if let Some(t) = doc.text(n) {
            out.push_str(t);
        } else if doc.is_html_element(n, "selectedcontent")
            && let Some(text) = selection.take()
        {
            out.push_str(text);
        } else if !doc.is_html_element(n, "script") && !doc.is_html_element(n, "style") {
            let start = stack.len();
            stack.extend(doc.children(n));
            stack[start..].reverse();
        }
    }
    collapse(&out)
}

/// Only fallback option text collapses whitespace. A nonempty label is literal.
pub(crate) fn option_label(doc: &Document, option: NodeId) -> String {
    match doc.attr(option, "label").filter(|l| !l.is_empty()) {
        Some(label) => label.to_owned(),
        None => widget_text(doc, option, None),
    }
}

pub(crate) fn option_value(doc: &Document, option: NodeId) -> String {
    match doc.attr(option, "value") {
        Some(v) => v.to_owned(),
        None => widget_text(doc, option, None),
    }
}

/// Flatten wrappers in tree order. Keep headings and separators out of the
/// option indices used for keyboard navigation, selectedness and submission.
fn select_rows(doc: &Document, select: NodeId, options: &mut Vec<(NodeId, bool)>) -> Vec<SelectRow> {
    let mut rows = Vec::new();
    let mut pending = Vec::new();
    if let Some(first) = doc.first_child(select) {
        pending.push(first);
    }
    while let Some(n) = pending.pop() {
        if let Some(next) = doc.next_sibling(n) {
            pending.push(next);
        }
        if doc.is_html_element(n, "option") {
            rows.push(SelectRow::Option(options.len()));
            options.push((n, doc.attr(n, "selected").is_some()));
        } else if doc.is_html_element(n, "hr") {
            rows.push(SelectRow::Separator(n));
        } else if !["select", "datalist", "button"]
            .iter()
            .any(|name| doc.is_html_element(n, name))
        {
            if doc.is_html_element(n, "optgroup") {
                rows.push(SelectRow::Group(n));
            }
            if let Some(child) = doc.first_child(n) {
                pending.push(child);
            }
        }
    }
    rows
}

/// An option is disabled by its own attribute or its optgroup's (§4.10.10).
pub(crate) fn option_disabled(doc: &Document, option: NodeId) -> bool {
    doc.attr(option, "disabled").is_some()
        || doc
            .ancestors(option)
            .find(|&p| {
                ["optgroup", "select", "datalist", "option"]
                    .iter()
                    .any(|name| doc.is_html_element(p, name))
            })
            .is_some_and(|p| doc.is_html_element(p, "optgroup") && doc.attr(p, "disabled").is_some())
}

/// The form owner (§4.10.18.3): the `form` attribute's form by ID, else the nearest
/// ancestor form.
fn form_owner(doc: &Document, n: NodeId) -> Option<NodeId> {
    if let Some(id) = doc.attr(n, "form") {
        return doc
            .descendants(NodeId::DOCUMENT)
            .find(|&f| doc.attr(f, "id") == Some(id))
            .filter(|&f| doc.is_html_element(f, "form"));
    }
    doc.ancestors(n).find(|&a| doc.is_html_element(a, "form"))
}

/// Disabled (§4.10.18.5): its own attribute, or inside a disabled fieldset but not in
/// that fieldset's first legend.
pub(crate) fn disabled(doc: &Document, n: NodeId) -> bool {
    if doc.attr(n, "disabled").is_some() {
        return true;
    }
    let mut child = n;
    for a in doc.ancestors(n) {
        if doc.is_html_element(a, "fieldset") && doc.attr(a, "disabled").is_some() {
            let legend = doc.children(a).find(|&c| doc.is_html_element(c, "legend"));
            if legend != Some(child) {
                return true;
            }
        }
        child = a;
    }
    false
}

/// A label's text without what its controls show (their options, a textarea's value).
fn label_text(doc: &Document, label: NodeId) -> String {
    let mut out = String::new();
    let mut stack: Vec<NodeId> = doc.children(label).collect();
    stack.reverse();
    while let Some(n) = stack.pop() {
        match doc.data(n) {
            NodeData::Text(t) => out.push_str(t),
            NodeData::Element(_) if !labelable(doc, n) => {
                let start = stack.len();
                stack.extend(doc.children(n));
                stack[start..].reverse();
            }
            _ => {}
        }
    }
    collapse(&out)
}

/// A link's accessible name: its `aria-label`, or its text with that of its images.
pub(crate) fn link_name(doc: &Document, link: NodeId) -> String {
    let given = |key| doc.attr(link, key).map(collapse).filter(|s| !s.is_empty());
    if let Some(label) = given("aria-label") {
        return label;
    }
    let mut out = String::new();
    for n in doc.descendants(link) {
        if let Some(text) = doc.text(n) {
            out.push_str(text);
        } else if doc.is_html_element(n, "img") {
            out.push_str(&format!(" {} ", doc.attr(n, "alt").unwrap_or_default()));
        } else if doc.is_html_element(n, "br") {
            out.push(' ');
        }
    }
    let text = collapse(&out);
    if text.is_empty() {
        given("title").unwrap_or_default()
    } else {
        text
    }
}

/// The labels of a control (§4.10.4): `label for` its ID, and an ancestor label without
/// `for`.
pub(crate) fn labels(doc: &Document, n: NodeId) -> Vec<NodeId> {
    let id = doc.attr(n, "id").filter(|s| !s.is_empty());
    doc.descendants(NodeId::DOCUMENT)
        .filter(|&l| doc.is_html_element(l, "label"))
        .filter(|&l| labeled_control(doc, l) == Some(n) || (id.is_some() && doc.attr(l, "for") == id))
        .collect()
}

fn labelable(doc: &Document, n: NodeId) -> bool {
    doc.is_html_element(n, "meter")
        || doc.is_html_element(n, "progress")
        || doc.is_html_element(n, "output")
        || kind_of(doc, n).is_some_and(|k| k != Kind::Hidden)
}

/// A label's labeled control (§4.10.4): the element its `for` names, else its first
/// labelable descendant.
pub(crate) fn labeled_control(doc: &Document, label: NodeId) -> Option<NodeId> {
    if let Some(id) = doc.attr(label, "for") {
        return doc
            .descendants(NodeId::DOCUMENT)
            .find(|&e| doc.attr(e, "id") == Some(id))
            .filter(|&e| labelable(doc, e));
    }
    doc.descendants(label).find(|&e| labelable(doc, e))
}

fn button_label(doc: &Document, n: NodeId, submit: bool) -> &str {
    doc.attr(n, "value").unwrap_or_else(|| {
        if submit {
            "Submit"
        } else if doc
            .attr(n, "type")
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("reset"))
        {
            "Reset"
        } else {
            ""
        }
    })
}

fn accessible_name(doc: &Document, n: NodeId, kind: Kind) -> String {
    if let Some(l) = doc.attr(n, "aria-label").map(collapse).filter(|s| !s.is_empty()) {
        return l;
    }
    let from_labels = labels(doc, n)
        .into_iter()
        .map(|l| label_text(doc, l))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !from_labels.is_empty() {
        return from_labels;
    }
    match kind {
        Kind::Button { element: true, .. } => return widget_text(doc, n, None),
        Kind::Button { element: false, submit } => return button_label(doc, n, submit).into(),
        _ => {}
    }
    doc.attr(n, "placeholder")
        .or(doc.attr(n, "title"))
        .map(collapse)
        .unwrap_or_default()
}

impl Forms {
    pub(crate) fn is_empty(&self) -> bool {
        self.order.is_empty() && !self.has_standalone_states
    }

    /// A text field's caret, in characters of what it shows (none while the placeholder
    /// shows: the caret is then at the start).
    pub(crate) fn caret(&self, n: NodeId) -> Option<usize> {
        let c = self.controls.get(&n)?;
        matches!(c.kind, Kind::Text { .. } | Kind::Textarea)
            .then(|| c.value.chars().take(c.caret).filter(|ch| *ch != '\n').count())
    }

    /// Whether `n` is a select shown as a list box (`multiple` or `size` over 1).
    pub(crate) fn list_box(&self, n: NodeId) -> bool {
        self.controls
            .get(&n)
            .is_some_and(|c| matches!(c.kind, Kind::Select { list: true, .. }))
    }

    /// The option a list box's keys move from: the last one picked, or else the first
    /// selected one.
    pub(crate) fn active_option(&self, n: NodeId) -> Option<usize> {
        let c = self.controls.get(&n)?;
        c.active.or_else(|| c.options.iter().position(|o| o.1))
    }

    pub(crate) fn discover(doc: &Document) -> Forms {
        let mut forms = Forms::default();
        for n in doc.descendants(NodeId::DOCUMENT) {
            let Some(kind) = kind_of(doc, n) else {
                forms.has_standalone_states |= doc.is_html_element(n, "fieldset")
                    || doc.is_html_element(n, "optgroup")
                    || doc.is_html_element(n, "option");
                continue;
            };
            let value = match kind {
                Kind::Textarea => normalize_newlines(&doc.text_content(n)),
                _ => doc.attr(n, "value").unwrap_or("").to_owned(),
            };
            let value = sanitize(doc, n, kind, &value);
            let mut options = Vec::new();
            let rows = if let Kind::Select { .. } = kind {
                let rows = select_rows(doc, n, &mut options);
                forms
                    .disabled_options
                    .extend(options.iter().map(|o| o.0).filter(|&o| option_disabled(doc, o)));
                rows
            } else {
                Vec::new()
            };
            forms.controls.insert(
                n,
                Control {
                    kind,
                    caret: value.chars().count(),
                    value,
                    dirty_value: false,
                    checked: doc.attr(n, "checked").is_some(),
                    dirty_checked: false,
                    options,
                    active: None,
                    rows,
                    dirty_selected: false,
                    form: form_owner(doc, n),
                    name: doc.attr(n, "name").unwrap_or("").to_owned(),
                    label: accessible_name(doc, n, kind),
                    disabled: disabled(doc, n),
                },
            );
            forms.order.push(n);
        }
        // a radio checked later in tree order unchecks the earlier ones of its group
        let checked: Vec<NodeId> = forms
            .order
            .iter()
            .copied()
            .filter(|n| forms.controls[n].kind == Kind::Radio && forms.controls[n].checked)
            .collect();
        for n in checked {
            forms.uncheck_group(n);
            forms.controls.get_mut(&n).unwrap().checked = true;
        }
        for i in 0..forms.order.len() {
            let n = forms.order[i];
            forms.ask_for_reset(doc, n);
        }
        forms.reveal = forms.order.iter().copied().filter(|&n| forms.list_box(n)).collect();
        forms
    }

    /// Gives the controls that `known` has too what the reader gave them there.
    pub(crate) fn keep(&mut self, doc: &Document, mut known: Forms) {
        self.reveal.retain(|n| !known.controls.contains_key(n));
        let mut picked = Vec::new();
        for (n, control) in &mut self.controls {
            let Some(old) = known.controls.remove(n).filter(|old| old.kind == control.kind) else {
                continue;
            };
            if old.dirty_value {
                control.value = sanitize(doc, *n, control.kind, &old.value);
                control.caret = old.caret.min(control.value.chars().count());
                control.dirty_value = true;
            }
            if old.dirty_checked {
                control.checked = old.checked;
                control.dirty_checked = true;
                if old.checked && old.kind == Kind::Radio {
                    picked.push(*n);
                }
            }
            if old.dirty_selected {
                for (option, selected) in &mut control.options {
                    if let Some(old) = old.options.iter().find(|old| old.0 == *option) {
                        *selected = old.1;
                    }
                }
                control.dirty_selected = true;
            }
            control.active = old.active.filter(|&index| index < control.options.len());
            if known
                .open
                .is_some_and(|(open, index)| open == *n && index < control.options.len())
            {
                self.open = known.open;
            }
        }
        for n in picked {
            self.uncheck_group(n);
        }
        for n in self.order.clone() {
            if self.controls[&n].dirty_selected {
                self.ask_for_reset(doc, n);
            }
        }
    }

    /// The other radios in `n`'s group (§4.10.5.1.16): same form owner, same non-empty
    /// name.
    pub(crate) fn group(&self, n: NodeId) -> Vec<NodeId> {
        let Some(c) = self.controls.get(&n) else {
            return Vec::new();
        };
        if c.kind != Kind::Radio || c.name.is_empty() {
            return Vec::new();
        }
        self.order
            .iter()
            .copied()
            .filter(|&o| {
                o != n && {
                    let other = &self.controls[&o];
                    other.kind == Kind::Radio && other.form == c.form && other.name == c.name
                }
            })
            .collect()
    }

    /// Unchecks the rest of `n`'s group; returns them.
    pub(crate) fn uncheck_group(&mut self, n: NodeId) -> Vec<NodeId> {
        let group = self.group(n);
        for o in &group {
            self.controls.get_mut(o).unwrap().checked = false;
        }
        group
    }

    /// The selectedness setting algorithm (§4.10.7): a drop-down keeps exactly one
    /// selected option (the first enabled when none is), a single select at most one (the
    /// last).
    pub(crate) fn ask_for_reset(&mut self, doc: &Document, n: NodeId) {
        let Some(c) = self.controls.get_mut(&n) else { return };
        let Kind::Select { list, multiple } = c.kind else {
            return;
        };
        if multiple {
            return;
        }
        if let Some(last) = c.options.iter().rposition(|o| o.1) {
            for (i, o) in c.options.iter_mut().enumerate() {
                o.1 = i == last;
            }
        } else if !list && let Some(first) = c.options.iter().position(|o| !option_disabled(doc, o.0)) {
            c.options[first].1 = true;
        }
    }

    /// What `n` shows inside its box (§15.5), or `None` for elements that keep their own
    /// children (a `button`) or are not controls.
    pub(crate) fn content(&self, doc: &Document, n: NodeId) -> Option<ControlContent> {
        if doc.is_html_element(n, "progress") {
            return Some(ControlContent {
                text: progress_track(doc, n),
                ..Default::default()
            });
        }
        let mut content = self.shown(doc, n)?;
        match self.controls.get(&n)?.kind {
            Kind::Checkbox => content.mark = Some(Mark::Square),
            Kind::Radio => content.mark = Some(Mark::Round),
            Kind::Text { .. } => content.one_line = true,
            Kind::Textarea => content.preserves_spaces = true,
            _ => {}
        }
        Some(content)
    }

    fn shown(&self, doc: &Document, n: NodeId) -> Option<ControlContent> {
        const BLANK: &str = "\u{a0}";
        let c = self.controls.get(&n)?;
        let shown = |s: String| if s.is_empty() { BLANK.to_owned() } else { s };
        Some(match c.kind {
            Kind::Text { password, .. } => {
                if c.value.is_empty()
                    && let Some(p) = doc.attr(n, "placeholder").filter(|p| !p.is_empty())
                {
                    return Some(ControlContent {
                        text: p.chars().filter(|c| !matches!(c, '\n' | '\r')).collect(),
                        color: Some(Rgba {
                            r: 117,
                            g: 117,
                            b: 117,
                            a: 255,
                        }),
                        ..Default::default()
                    });
                }
                let text = if password {
                    "\u{2022}".repeat(c.value.chars().count())
                } else {
                    c.value.clone()
                };
                ControlContent {
                    text: shown(text),
                    color: None,
                    ..Default::default()
                }
            }
            Kind::Textarea => {
                if c.value.is_empty()
                    && let Some(p) = doc.attr(n, "placeholder").filter(|p| !p.is_empty())
                {
                    return Some(ControlContent {
                        text: normalize_newlines(p),
                        color: Some(Rgba {
                            r: 117,
                            g: 117,
                            b: 117,
                            a: 255,
                        }),
                        ..Default::default()
                    });
                }
                ControlContent {
                    text: shown(c.value.clone()),
                    color: None,
                    ..Default::default()
                }
            }
            Kind::Checkbox => ControlContent {
                text: if c.checked { "\u{2713}" } else { BLANK }.into(),
                color: None,
                ..Default::default()
            },
            Kind::Radio => ControlContent {
                text: if c.checked { "\u{25cf}" } else { BLANK }.into(),
                color: None,
                ..Default::default()
            },
            Kind::Range => ControlContent {
                text: range_track(doc, n, &c.value),
                ..Default::default()
            },
            Kind::Color => ControlContent {
                text: "\u{2588}\u{2588}\u{2588}".into(),
                color: parse_color(&c.value),
                ..Default::default()
            },
            Kind::Button { element: false, submit } => ControlContent {
                text: shown(button_label(doc, n, submit).into()),
                color: None,
                ..Default::default()
            },
            Kind::Select { list: false, .. } if self.open.is_none_or(|o| o.0 != n) => {
                let selected = c.options.iter().find(|o| o.1).map(|o| o.0);
                let label = if let Some(button) = first_element(doc, n, "button") {
                    let text = selected.map(|o| widget_text(doc, o, None)).unwrap_or_default();
                    widget_text(doc, button, Some(&text))
                } else {
                    selected.map(|o| option_label(doc, o)).unwrap_or_default()
                };
                // §15.5.15: the box fits its widest option, whichever is selected.
                let sizers = if first_element(doc, n, "button").is_some() {
                    Vec::new()
                } else {
                    c.options
                        .iter()
                        .filter(|o| Some(o.0) != selected)
                        .map(|o| (o.0, format!("{} \u{25be}", option_label(doc, o.0))))
                        .collect()
                };
                ControlContent {
                    text: format!("{label} \u{25be}"),
                    base_select_label: Some(label),
                    sizers,
                    ..Default::default()
                }
            }
            // §15.5.15: a list box shows the boxes of its options.
            Kind::Select { list: true, .. } => ControlContent {
                list_box: true,
                ..Default::default()
            },
            Kind::Select { .. } => {
                let highlight = self.open.filter(|o| o.0 == n).map(|o| o.1);
                let shown_by: Vec<_> = c
                    .rows
                    .iter()
                    .map(|row| match *row {
                        SelectRow::Option(i) => c.options[i].0,
                        SelectRow::Group(n) | SelectRow::Separator(n) => n,
                    })
                    .collect();
                let text_lines: Vec<_> = c
                    .rows
                    .iter()
                    .map(|row| match *row {
                        SelectRow::Option(i) => {
                            let (option, selected) = c.options[i];
                            let mark = if highlight.map_or(selected, |h| h == i) {
                                "\u{25b8} "
                            } else {
                                "  "
                            };
                            format!("{mark}{}", option_label(doc, option))
                        }
                        SelectRow::Group(group) => shown(
                            first_element(doc, group, "legend")
                                .map(|legend| widget_text(doc, legend, None))
                                .unwrap_or_else(|| collapse(doc.attr(group, "label").unwrap_or(""))),
                        ),
                        SelectRow::Separator(_) => "────".into(),
                    })
                    .collect();
                // Option and group labels are one line each (collapsed), so the rows and
                // the lines of the text correspond.
                let lines = if text_lines.iter().any(|l| l.contains('\n')) {
                    Vec::new()
                } else {
                    shown_by
                };
                ControlContent {
                    text: shown(text_lines.join("\n")),
                    lines,
                    ..Default::default()
                }
            }
            Kind::Other => ControlContent {
                text: static_input(doc, n, &c.value),
                ..Default::default()
            },
            Kind::Button { element: true, .. } | Kind::Hidden => return None,
        })
    }

    /// What a control tells a reader, with its accessible name: never what is in a password field.
    pub(crate) fn reading(&self, doc: &Document, n: NodeId) -> Option<(ReadingKind, String)> {
        let told = |role, value| ReadingKind::Control {
            role,
            value,
            password: false,
        };
        if doc.is_html_element(n, "progress") {
            let value = doc.attr(n, "value").map(str::to_owned);
            return Some((told("progressbar", value), accessible_name(doc, n, Kind::Other)));
        }
        let c = self.controls.get(&n)?;
        let value = || Some(c.value.clone());
        let kind = match c.kind {
            Kind::Hidden => return None,
            Kind::Text { password: true, .. } => ReadingKind::Control {
                role: "textbox",
                value: None,
                password: true,
            },
            Kind::Other => {
                let button = doc.attr(n, "type").is_some_and(|t| {
                    let t = t.trim();
                    t.eq_ignore_ascii_case("file") || t.eq_ignore_ascii_case("image")
                });
                if button {
                    told("button", None)
                } else {
                    told("textbox", value())
                }
            }
            Kind::Select { .. } => {
                let picked = c.options.iter().filter(|o| o.1).map(|o| option_label(doc, o.0));
                told(role(c.kind)?, Some(picked.collect::<Vec<_>>().join("\n")))
            }
            Kind::Checkbox | Kind::Radio | Kind::Button { .. } => told(role(c.kind)?, None),
            Kind::Text { .. } | Kind::Textarea | Kind::Range | Kind::Color => told(role(c.kind)?, value()),
        };
        Some((kind, c.label.clone()))
    }

    /// A snapshot of every control's states for the cascade.
    pub(crate) fn states(&self, doc: &Document) -> States {
        let mut states = HashMap::new();
        for &n in &self.order {
            let c = &self.controls[&n];
            let mut s = 0u8;
            if c.disabled {
                s |= DISABLED;
            }
            if matches!(c.kind, Kind::Checkbox | Kind::Radio) && c.checked {
                s |= CHECKED;
            }
            if matches!(c.kind, Kind::Text { .. } | Kind::Textarea)
                && c.value.is_empty()
                && doc.attr(n, "placeholder").is_some_and(|p| !p.is_empty())
            {
                s |= PLACEHOLDER;
            }
            states.insert(n, s);
            for &(o, selected) in &c.options {
                let mut s = if selected { CHECKED } else { 0 };
                if option_disabled(doc, o) {
                    s |= DISABLED;
                }
                states.insert(o, s);
            }
        }
        // fieldsets and optgroups outside a select are disabled by their own attribute
        for n in doc.descendants(NodeId::DOCUMENT) {
            if (doc.is_html_element(n, "fieldset") || doc.is_html_element(n, "optgroup")) && !states.contains_key(&n) {
                let off = if doc.is_html_element(n, "fieldset") {
                    disabled(doc, n)
                } else {
                    doc.attr(n, "disabled").is_some()
                };
                states.insert(n, if off { DISABLED } else { 0 });
            } else if doc.is_html_element(n, "option") && !states.contains_key(&n) {
                states.insert(n, if option_disabled(doc, n) { DISABLED } else { 0 });
            }
        }
        States(states)
    }
}

const CHECKED: u8 = 1;
const DISABLED: u8 = 2;
const PLACEHOLDER: u8 = 4;

/// The controls' states as selectors see them.
#[derive(Debug, Default)]
pub(crate) struct States(HashMap<NodeId, u8>);

impl FormStates for States {
    fn has_state(&self, node: NodeId, state: &PseudoClass) -> Option<bool> {
        let s = *self.0.get(&node)?;
        Some(match state {
            PseudoClass::Checked => s & CHECKED != 0,
            PseudoClass::Disabled => s & DISABLED != 0,
            PseudoClass::Enabled => s & DISABLED == 0,
            PseudoClass::PlaceholderShown => s & PLACEHOLDER != 0,
            _ => return None,
        })
    }
}

/// The role each kind of control has in the accessible regions.
fn role(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Text { .. } | Kind::Textarea => "textbox",
        Kind::Checkbox => "checkbox",
        Kind::Radio => "radio",
        Kind::Range => "slider",
        Kind::Color | Kind::Button { .. } => "button",
        Kind::Select { list: false, .. } => "combobox",
        Kind::Select { list: true, .. } => "listbox",
        Kind::Hidden | Kind::Other => return None,
    })
}

use crate::ReadingKind;

use super::input::{Change, normalize_newlines};
use super::{Action, Elements, HostEvent, Key};

impl Elements {
    /// The caret of the focused text field, from the runs painted for it.
    pub(super) fn caret_rect(&self) -> Option<lhtml_layout::Rect> {
        let n = self.focus?;
        let mut left = self.forms.caret(n)?;
        let c = &self.forms.controls[&n];
        if c.value.is_empty() {
            left = 0;
        }
        let box_rect = self.hits.iter().find(|(h, ..)| *h == n).map(|(_, r, _)| *r)?;
        let Some(first) = self.runs.first() else {
            return Some(lhtml_layout::Rect::new(
                box_rect.x + 3.,
                box_rect.y + 2.,
                1.,
                (box_rect.height - 4.).max(1.),
            ));
        };
        for (r, text, glyphs) in &self.runs {
            let count = text.chars().count();
            if left <= count {
                let byte = text.char_indices().nth(left).map_or(text.len(), |(i, _)| i) as u32;
                let x = glyphs.iter().find(|g| g.0 >= byte).map_or(r.right(), |g| g.1);
                return Some(lhtml_layout::Rect::new(x, r.y, 1., r.height));
            }
            left -= count;
        }
        let (r, ..) = self.runs.last().unwrap_or(first);
        Some(lhtml_layout::Rect::new(r.right(), r.y, 1., r.height))
    }

    /// Each control becomes a part with its role and its value-less name.
    pub(super) fn add_form_parts(&mut self) {
        for n in self.forms.order.clone() {
            let c = &self.forms.controls[&n];
            let Some(role) = role(c.kind) else { continue };
            let label = c.label.clone();
            self.part(n, n, role, label, Action::Form);
            self.sync_part(n);
        }
    }

    /// The part's checked and expanded states from the control's.
    fn sync_part(&mut self, n: NodeId) {
        let (Some(c), Some(p)) = (self.forms.controls.get(&n), self.parts.get_mut(&n)) else {
            return;
        };
        p.selected = matches!(c.kind, Kind::Checkbox | Kind::Radio).then_some(c.checked);
        p.expanded =
            matches!(c.kind, Kind::Select { list: false, .. }).then_some(self.forms.open.is_some_and(|o| o.0 == n));
    }

    /// Whether a control is a Tab stop: enabled, and for a radio the checked one of its
    /// group (or the first when none is).
    pub(super) fn form_stop(&self, n: NodeId) -> bool {
        let Some(c) = self.forms.controls.get(&n) else {
            return false;
        };
        if c.disabled || role(c.kind).is_none() {
            return false;
        }
        if c.kind != Kind::Radio || c.checked {
            return true;
        }
        let group = self.forms.group(n);
        !group.iter().any(|o| self.forms.controls[o].checked)
            && group
                .iter()
                .all(|o| self.forms.order.iter().position(|x| x == o) > self.forms.order.iter().position(|x| *x == n))
    }

    /// The labeled control of the label `hit` is in, if any (§4.10.4).
    pub(super) fn label_target(&self, doc: &Document, hit: Option<NodeId>) -> Option<NodeId> {
        let hit = hit?;
        let label = std::iter::once(hit)
            .chain(doc.ancestors(hit))
            .find(|&a| doc.is_html_element(a, "label"))?;
        labeled_control(doc, label).filter(|c| self.parts.contains_key(c))
    }

    fn changed(&mut self, nodes: &[NodeId], change: &mut Change) {
        for &n in nodes {
            self.sync_part(n);
            change.dirty.push(n);
        }
    }

    /// Click, or Space on the focused control: a checkbox toggles, a radio is checked, a
    /// drop-down opens or closes, a submit button submits its form, a reset one resets it.
    pub(super) fn form_activate(&mut self, doc: &Document, n: NodeId, change: &mut Change) {
        let Some(c) = self.forms.controls.get_mut(&n) else {
            return;
        };
        if c.disabled {
            return;
        }
        match c.kind {
            Kind::Checkbox => {
                c.checked = !c.checked;
                c.dirty_checked = true;
                self.changed(&[n], change);
            }
            Kind::Radio => {
                if !c.checked {
                    c.checked = true;
                    c.dirty_checked = true;
                    let mut nodes = self.forms.uncheck_group(n);
                    nodes.push(n);
                    self.changed(&nodes, change);
                }
            }
            Kind::Select { list: false, .. } => {
                if self.forms.open.is_some_and(|o| o.0 == n) {
                    self.close_select(change);
                } else {
                    let highlight = c.options.iter().position(|o| o.1).unwrap_or(0);
                    self.close_select(change);
                    self.forms.open = Some((n, highlight));
                    self.changed(&[n], change);
                }
            }
            Kind::Button { submit: true, .. } => {
                let form = c.form;
                if let Some(form) = form {
                    change.event = self.submit(doc, form, Some(n));
                }
            }
            Kind::Button { submit: false, element } => {
                let _ = element;
                let reset = doc
                    .attr(n, "type")
                    .is_some_and(|t| t.trim().eq_ignore_ascii_case("reset"));
                if reset && let Some(form) = c.form {
                    self.reset(doc, form, change);
                }
            }
            _ => {}
        }
    }

    /// The reset algorithm (§4.10.21.7 "reset a form"): every control of the form back
    /// to its attributes, its dirty flags cleared.
    fn reset(&mut self, doc: &Document, form: NodeId, change: &mut Change) {
        let fresh = Forms::discover(doc);
        let nodes: Vec<NodeId> = self
            .forms
            .order
            .iter()
            .copied()
            .filter(|n| self.forms.controls[n].form == Some(form))
            .collect();
        for &n in &nodes {
            if let Some(c) = fresh.controls.get(&n) {
                self.forms.controls.insert(n, c.clone());
            }
            if self.forms.list_box(n) {
                self.forms.reveal.push(n);
            }
        }
        self.changed(&nodes, change);
    }

    /// Closes an open drop-down's list.
    pub(super) fn close_select(&mut self, change: &mut Change) {
        if let Some((n, _)) = self.forms.open.take() {
            self.changed(&[n], change);
        }
    }

    /// The option `hit` is in, in the list box `n`: picks it (a multiple select toggles it).
    pub(super) fn pick_hit(&mut self, doc: &Document, n: NodeId, hit: Option<NodeId>, change: &mut Change) {
        let options = &self.forms.controls[&n].options;
        let index = hit.and_then(|hit| {
            std::iter::once(hit)
                .chain(doc.ancestors(hit))
                .take_while(|&a| a != n)
                .find_map(|a| options.iter().position(|o| o.0 == a))
        });
        if let Some(index) = index {
            self.pick(n, index, true, change);
        }
    }

    /// The option line at `y` in an open drop-down: picks it and closes the drop-down.
    pub(super) fn pick_at(&mut self, n: NodeId, y: f32, change: &mut Change) {
        // A single row may have multiple text runs (for example bidi text).
        let mut last_y = None;
        let row = self
            .hits
            .iter()
            .filter(|(h, ..)| *h == n)
            .skip(1)
            .map(|(_, r, _)| r)
            .filter(|r| last_y.replace(r.y) != Some(r.y))
            .position(|r| y >= r.y && y < r.bottom());
        let Some(row) = row else {
            self.close_select(change);
            return;
        };
        if let Some(&SelectRow::Option(index)) = self.forms.controls[&n].rows.get(row) {
            self.pick(n, index, false, change);
        }
    }

    /// Selects an option, alone unless `toggle` and the select is `multiple`: then it is
    /// switched, the others kept.
    fn pick(&mut self, n: NodeId, index: usize, toggle: bool, change: &mut Change) {
        let Some(c) = self.forms.controls.get_mut(&n) else {
            return;
        };
        if c.disabled || index >= c.options.len() || self.forms.disabled_options.contains(&c.options[index].0) {
            return;
        }
        if toggle && matches!(c.kind, Kind::Select { multiple: true, .. }) {
            c.options[index].1 = !c.options[index].1;
        } else {
            for (i, o) in c.options.iter_mut().enumerate() {
                o.1 = i == index;
            }
        }
        c.dirty_selected = true;
        c.active = Some(index);
        self.forms.open = None;
        if self.forms.list_box(n) {
            self.forms.reveal.push(n);
        }
        self.changed(&[n], change);
    }

    /// Text typed into the focused text field, at the caret.
    pub(super) fn type_text(&mut self, text: &str, change: &mut Change) {
        let Some(n) = self.focus else { return };
        let Some(c) = self.forms.controls.get_mut(&n) else {
            return;
        };
        let multiline = c.kind == Kind::Textarea;
        if c.disabled || !(multiline || matches!(c.kind, Kind::Text { .. })) {
            return;
        }
        let text: String = text
            .chars()
            .filter(|ch| !ch.is_control() || (multiline && *ch == '\n'))
            .collect();
        if text.is_empty() {
            return;
        }
        let at = byte_at(&c.value, c.caret);
        c.value.insert_str(at, &text);
        c.caret += text.chars().count();
        c.dirty_value = true;
        self.changed(&[n], change);
    }

    /// A key on a focused form control.
    pub(super) fn form_key(&mut self, doc: &Document, n: NodeId, key: Key, change: &mut Change) {
        let Some(c) = self.forms.controls.get_mut(&n) else {
            return;
        };
        if c.disabled {
            return;
        }
        match c.kind {
            Kind::Text { .. } | Kind::Textarea => {
                let len = c.value.chars().count();
                match key {
                    Key::Left => c.caret = c.caret.saturating_sub(1),
                    Key::Right => c.caret = (c.caret + 1).min(len),
                    Key::Home => c.caret = 0,
                    Key::End => c.caret = len,
                    Key::Backspace if c.caret > 0 => {
                        let at = byte_at(&c.value, c.caret - 1);
                        c.value.remove(at);
                        c.caret -= 1;
                        c.dirty_value = true;
                    }
                    Key::Delete if c.caret < len => {
                        let at = byte_at(&c.value, c.caret);
                        c.value.remove(at);
                        c.dirty_value = true;
                    }
                    Key::Space => return self.type_text(" ", change),
                    Key::Enter if c.kind == Kind::Textarea => return self.type_text("\n", change),
                    // implicit submission (§4.10.21.2)
                    Key::Enter => {
                        if let Some(form) = c.form {
                            change.event = self.implicit_submission(doc, form);
                        }
                        return;
                    }
                    _ => return,
                }
                // the caret repaints with its control
                self.changed(&[n], change);
            }
            Kind::Radio if matches!(key, Key::Left | Key::Right | Key::Up | Key::Down) => {
                let mut group = self.forms.group(n);
                group.push(n);
                group.retain(|o| !self.forms.controls[o].disabled);
                group.sort_by_key(|o| self.forms.order.iter().position(|x| x == o));
                let Some(i) = group.iter().position(|o| *o == n) else {
                    return;
                };
                let next = if matches!(key, Key::Left | Key::Up) {
                    (i + group.len() - 1) % group.len()
                } else {
                    (i + 1) % group.len()
                };
                self.focus = Some(group[next]);
                self.form_activate(doc, group[next], change);
            }
            Kind::Range => {
                let (min, max, step) = range_bounds(doc, n);
                let v: f64 = c.value.parse().unwrap_or(min);
                let v = match key {
                    Key::Left | Key::Down => v - step,
                    Key::Right | Key::Up => v + step,
                    Key::Home => min,
                    Key::End => max,
                    _ => return,
                };
                c.value = sanitize(doc, n, Kind::Range, &format_number(v.clamp(min, max)));
                c.dirty_value = true;
                self.changed(&[n], change);
            }
            Kind::Select { list, .. } => {
                let open = self.forms.open.filter(|o| o.0 == n).map(|o| o.1);
                let selected = c.options.iter().position(|o| o.1);
                let current = open.or(if list { c.active.or(selected) } else { selected });
                let count = c.options.len();
                let enabled: Vec<usize> = (0..count)
                    .filter(|&i| !self.forms.disabled_options.contains(&c.options[i].0))
                    .collect();
                let moved = |forward: bool| -> Option<usize> {
                    match current {
                        None => enabled.first().copied(),
                        Some(i) if forward => enabled.iter().copied().find(|&e| e > i),
                        Some(i) => enabled.iter().rev().copied().find(|&e| e < i),
                    }
                };
                let target = match key {
                    Key::Up | Key::Left => moved(false),
                    Key::Down | Key::Right => moved(true),
                    Key::Home => enabled.first().copied(),
                    Key::End => enabled.last().copied(),
                    // a page keeps to the options it can show, but always moves
                    Key::PageUp | Key::PageDown if list => {
                        let forward = key == Key::PageDown;
                        let near = self.forms.page.zip(current).and_then(|((first, last), at)| {
                            if forward {
                                enabled.iter().rev().copied().find(|&e| e > at && e <= last)
                            } else {
                                enabled.iter().copied().find(|&e| e < at && e >= first)
                            }
                        });
                        near.or_else(|| moved(forward))
                    }
                    Key::Enter | Key::Space if open.is_some() => {
                        if let Some(i) = current {
                            self.pick(n, i, false, change);
                        }
                        return self.close_select(change);
                    }
                    Key::Escape => return self.close_select(change),
                    Key::Enter | Key::Space if !list => return self.form_activate(doc, n, change),
                    _ => return,
                };
                // at the list's end the active option stays, and comes back into view
                let Some(target) = target.or(current.filter(|_| list)) else {
                    return;
                };
                if open.is_some() {
                    self.forms.open = Some((n, target));
                    self.changed(&[n], change);
                } else {
                    self.pick(n, target, false, change);
                }
            }
            Kind::Checkbox | Kind::Radio | Kind::Color => {
                if key == Key::Space {
                    self.form_activate(doc, n, change);
                }
            }
            Kind::Button { .. } => {
                if matches!(key, Key::Space | Key::Enter) {
                    self.form_activate(doc, n, change);
                }
            }
            Kind::Hidden | Kind::Other => {}
        }
    }
}

/// The byte offset of the `chars`-th character.
fn byte_at(s: &str, chars: usize) -> usize {
    s.char_indices().nth(chars).map_or(s.len(), |(i, _)| i)
}

impl Elements {
    /// Implicit submission (§4.10.21.2): the form's default button (its first submit
    /// button) is activated; with none the form is submitted without a submitter.
    pub(super) fn implicit_submission(&self, doc: &Document, form: NodeId) -> Option<HostEvent> {
        let default = self.forms.order.iter().copied().find(|n| {
            let c = &self.forms.controls[n];
            c.form == Some(form) && matches!(c.kind, Kind::Button { submit: true, .. })
        });
        match default {
            Some(b) if self.forms.controls[&b].disabled => None,
            Some(b) => self.submit(doc, form, Some(b)),
            None => self.submit(doc, form, None),
        }
    }

    /// Form submission (§4.10.21.3): the entry list, encoded, for the host to send.
    pub(super) fn submit(&self, doc: &Document, form: NodeId, submitter: Option<NodeId>) -> Option<HostEvent> {
        let from_submitter = |name: &str| submitter.and_then(|s| doc.attr(s, name));
        let action = from_submitter("formaction").or(doc.attr(form, "action")).unwrap_or("");
        let action = if action.is_empty() {
            doc.url().clone()
        } else {
            doc.base_url().join(action).ok()?
        };
        let method = match from_submitter("formmethod")
            .or(doc.attr(form, "method"))
            .map(|m| m.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("post") => "post",
            Some("dialog") => return None,
            _ => "get",
        };
        let body = urlencode(&self.entry_list(doc, form, submitter));
        Some(HostEvent::Submit {
            action: action.to_string(),
            method: method.into(),
            body,
        })
    }

    /// Constructing the entry list (§4.10.21.4), in tree order: disabled controls,
    /// buttons other than the submitter, unchecked checkboxes and radios, and controls
    /// without a name are left out; newlines become CRLF (§4.10.21.6's conversion).
    pub(super) fn entry_list(&self, doc: &Document, form: NodeId, submitter: Option<NodeId>) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for &n in &self.forms.order {
            let c = &self.forms.controls[&n];
            if c.form != Some(form) || c.disabled || doc.ancestors(n).any(|a| doc.is_html_element(a, "datalist")) {
                continue;
            }
            if matches!(c.kind, Kind::Button { .. }) && Some(n) != submitter {
                continue;
            }
            if matches!(c.kind, Kind::Checkbox | Kind::Radio) && !c.checked {
                continue;
            }
            if c.kind == Kind::Other || c.name.is_empty() {
                continue;
            }
            match c.kind {
                Kind::Select { .. } => {
                    for &(o, selected) in &c.options {
                        if selected && !self.forms.disabled_options.contains(&o) {
                            out.push((c.name.clone(), option_value(doc, o)));
                        }
                    }
                }
                Kind::Checkbox | Kind::Radio => {
                    out.push((c.name.clone(), doc.attr(n, "value").unwrap_or("on").to_owned()));
                }
                Kind::Hidden if c.name.eq_ignore_ascii_case("_charset_") => {
                    out.push((c.name.clone(), "UTF-8".into()));
                }
                Kind::Button { element: true, .. } => {
                    out.push((c.name.clone(), doc.attr(n, "value").unwrap_or("").to_owned()));
                }
                _ => out.push((c.name.clone(), c.value.clone())),
            }
        }
        out.into_iter().map(|(n, v)| (crlf(&n), crlf(&v))).collect()
    }
}

/// Every CR not followed by LF and every LF not after CR becomes CRLF.
fn crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                out.push_str("\r\n");
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            '\n' => out.push_str("\r\n"),
            c => out.push(c),
        }
    }
    out
}

/// The `application/x-www-form-urlencoded` serializer (URL standard §5.2), UTF-8.
pub(crate) fn urlencode(entries: &[(String, String)]) -> String {
    fn encode(out: &mut String, s: &str) {
        for b in s.bytes() {
            match b {
                b' ' => out.push('+'),
                b'*' | b'-' | b'.' | b'_' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => out.push(b as char),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
    }
    let mut out = String::new();
    for (i, (name, value)) in entries.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        encode(&mut out, name);
        out.push('=');
        encode(&mut out, value);
    }
    out
}
