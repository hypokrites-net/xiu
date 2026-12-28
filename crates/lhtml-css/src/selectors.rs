//! Selectors Level 4: parsing, specificity, and matching through an [`Element`] interface.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::Arc;

use lhtml_dom::{Document, Namespace, NodeData, NodeId, QuirksMode};

use crate::syntax::{BlockKind, ComponentValue, Token};

/// How two compound selectors are related.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Combinator {
    /// `a b`
    Descendant,
    /// `a > b`
    Child,
    /// `a + b`
    NextSibling,
    /// `a ~ b`
    SubsequentSibling,
}

/// How an attribute selector compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AttrOperator {
    /// `[a]`
    Exists,
    /// `[a=v]`
    Equals,
    /// `[a~=v]`
    Includes,
    /// `[a|=v]`
    DashMatch,
    /// `[a^=v]`
    Prefix,
    /// `[a$=v]`
    Suffix,
    /// `[a*=v]`
    Substring,
}

/// The pseudo-classes the engine knows. Those that depend on input (`:hover`, `:focus`,
/// `:active`) ask the element's state, which Xiu supplies later; `:visited` never matches
/// (there is no history to leak).
#[derive(Clone, Debug, PartialEq)]
pub enum PseudoClass {
    Root,
    /// Bare :host or :host() with a single compound selector.
    Host(Option<Box<Selector>>),
    Empty,
    FirstChild,
    LastChild,
    OnlyChild,
    FirstOfType,
    LastOfType,
    OnlyOfType,
    /// `:nth-child(An+B)`
    Nth {
        a: i32,
        b: i32,
        reverse: bool,
        of_type: bool,
        filter: Vec<Selector>,
    },
    Lang(Vec<String>),
    Dir(bool),
    Has(Vec<(Combinator, Selector)>),
    Required(bool),
    Open,
    /// `:popover-open` (HTML §4.16.3): an element whose popover is shown. It takes an input or a
    /// script to show one and neither does so here, so it matches no element.
    PopoverOpen,
    Link,
    AnyLink,
    Visited,
    Hover,
    Active,
    Focus,
    FocusVisible,
    FocusWithin,
    /// `:target` (selectors-4 §8.2): the element the document URL's fragment names.
    Target,
    /// `:target-current` (css-overflow-5 §3.3): the active marker of a `scroll-target-group`.
    TargetCurrent,
    Checked,
    Disabled,
    Enabled,
    /// `:placeholder-shown`: an input or textarea showing its placeholder.
    PlaceholderShown,
    /// `:heading` / `:heading(1, 2, …)` (HTML §4.3.10, Selectors). `None` is any
    /// heading; `Some` is a bitmask of levels 1–9 (bit `n` is level `n`).
    Heading(Option<u16>),
    Not(Vec<Selector>),
    Is(Vec<Selector>),
    Where(Vec<Selector>),
}

impl PseudoClass {
    /// Whether it asks about the element's place in the tree and not only about the element. After
    /// `::part()` such a one is valid and never matches, as it would tell of the shadow tree
    /// (css-shadow-parts-1 §4).
    pub(crate) fn asks_the_tree(&self) -> bool {
        match self {
            Self::Root
            | Self::Host(_)
            | Self::Empty
            | Self::FirstChild
            | Self::LastChild
            | Self::OnlyChild
            | Self::FirstOfType
            | Self::LastOfType
            | Self::OnlyOfType
            | Self::Nth { .. }
            | Self::Has(_) => true,
            Self::Not(list) | Self::Is(list) | Self::Where(list) => list
                .iter()
                .flat_map(|s| s.compounds.iter().flatten())
                .any(|s| matches!(s, SimpleSelector::PseudoClass(class) if class.asks_the_tree())),
            _ => false,
        }
    }
}

/// One simple selector.
#[derive(Clone, Debug, PartialEq)]
pub enum SimpleSelector {
    Universal,
    Namespace(Option<Namespace>),
    /// A type selector, retaining the original case for XML documents.
    Type(String),
    Id(String),
    Class(String),
    Attribute {
        name: String,
        op: AttrOperator,
        value: String,
        namespace: Option<Namespace>,
        case_insensitive: Option<bool>,
    },
    PseudoClass(PseudoClass),
    /// `::before`, `::after`, `::marker`, ...: the selector then matches a box the element
    /// generates, not the element (generated content comes with a test that needs it).
    PseudoElement(String),
    /// The compound inside ::slotted(), matched against the assigned element.
    Slotted(Box<Selector>),
    /// `::part()` (css-shadow-parts-1 §4): the names, and the pseudo-classes after it as a compound
    /// of their own, matched against the part. The compound before it is matched against the host.
    Part(Vec<String>, Box<Selector>),
}

/// A selector's specificity: (IDs, classes and the like, types and the like).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Specificity(pub u32, pub u32, pub u32);

/// A complex selector: compound selectors joined by combinators, kept right to left as
/// matching walks them.
#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    /// The compounds, the rightmost (the subject) first.
    pub compounds: Vec<Vec<SimpleSelector>>,
    /// `combinators[i]` joins `compounds[i]` to `compounds[i + 1]` on its left.
    pub combinators: Vec<Combinator>,
    pub specificity: Specificity,
}

impl Selector {
    /// A mutation may change the match outside the edited subtree.
    pub fn crosses_subtree(&self) -> bool {
        self.combinators
            .iter()
            .any(|c| matches!(c, Combinator::NextSibling | Combinator::SubsequentSibling))
            || self.compounds.iter().flatten().any(|s| match s {
                // Inserting or removing a sibling can change even unfiltered positions.
                SimpleSelector::PseudoClass(
                    PseudoClass::Has(_)
                    | PseudoClass::Dir(_)
                    | PseudoClass::Nth { .. }
                    | PseudoClass::FirstChild
                    | PseudoClass::LastChild
                    | PseudoClass::OnlyChild
                    | PseudoClass::FirstOfType
                    | PseudoClass::LastOfType
                    | PseudoClass::OnlyOfType
                    | PseudoClass::Heading(_),
                ) => true,
                // A change to the slot or its ancestors can affect light children.
                SimpleSelector::Slotted(_) => true,
                SimpleSelector::PseudoClass(PseudoClass::Host(Some(s))) => s.crosses_subtree(),
                SimpleSelector::PseudoClass(PseudoClass::Not(v) | PseudoClass::Is(v) | PseudoClass::Where(v)) => {
                    v.iter().any(Self::crosses_subtree)
                }
                _ => false,
            })
    }
    pub(crate) fn slotted_argument(&self) -> Option<&Selector> {
        match self.compounds.first()?.as_slice() {
            [.., SimpleSelector::Slotted(arg), SimpleSelector::PseudoElement(_)] => Some(arg),
            _ => None,
        }
    }

    /// What `::part()` asks of the element, when the selector has one.
    pub(crate) fn part(&self) -> Option<(&[String], &Selector)> {
        self.compounds.first()?.iter().find_map(|s| match s {
            SimpleSelector::Part(names, classes) => Some((names.as_slice(), &**classes)),
            _ => None,
        })
    }

    /// Whether the selector matches a pseudo-element rather than an element.
    pub fn pseudo_element(&self) -> Option<&str> {
        self.compounds.first()?.iter().find_map(|s| match s {
            SimpleSelector::PseudoElement(name) => Some(name.as_str()),
            _ => None,
        })
    }
}

/// Why a selector list was not valid (the whole style rule is then dropped).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorError(pub String);

/// Parses a selector list (a style rule's prelude). Any invalid selector makes the whole
/// list invalid, as Selectors 4 says outside `:is()` and `:where()`.
pub fn parse_selector_list(prelude: &[ComponentValue]) -> Result<Vec<Selector>, SelectorError> {
    parse_namespaced(prelude, &Namespaces::new())
}
pub(crate) type Namespaces = std::collections::HashMap<String, Namespace>;
pub(crate) fn parse_namespaced(prelude: &[ComponentValue], ns: &Namespaces) -> Result<Vec<Selector>, SelectorError> {
    prelude
        .split(|v| matches!(v, ComponentValue::Token(Token::Comma)))
        .map(|v| parse_selector(v, ns, SelectorContext::TopLevel))
        .collect()
}

fn prefix(values: &[ComponentValue], ns: &Namespaces) -> Result<(Option<Namespace>, usize), SelectorError> {
    use ComponentValue::Token as T;
    match values {
        [T(Token::Delim('|')), T(Token::Ident(_) | Token::Delim('*')), ..] => Ok((Some(Namespace::None), 1)),
        [T(Token::Delim('*')), T(Token::Delim('|')), ..] => Ok((None, 2)),
        [
            T(Token::Ident(p)),
            T(Token::Delim('|')),
            T(Token::Ident(_) | Token::Delim('*')),
            ..,
        ] => Ok((
            Some(
                ns.get(p)
                    .ok_or_else(|| SelectorError("unknown namespace".into()))?
                    .clone(),
            ),
            2,
        )),
        _ => Ok((Some(Namespace::None), 0)),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum SelectorContext {
    TopLevel,
    Nested,
    InsideHas,
}

/// The `::scroll-button()` directions (css-overflow-5 §2.1).
pub const SCROLL_BUTTON_DIRECTIONS: [&str; 8] = [
    "block-start",
    "inline-start",
    "inline-end",
    "block-end",
    "up",
    "left",
    "right",
    "down",
];

fn parse_selector(
    values: &[ComponentValue],
    ns: &Namespaces,
    context: SelectorContext,
) -> Result<Selector, SelectorError> {
    let nested = context != SelectorContext::TopLevel;
    let error = |what: &str| Err(SelectorError(what.to_string()));
    let mut compounds: Vec<Vec<SimpleSelector>> = vec![Vec::new()];
    let mut combinators: Vec<Combinator> = Vec::new();
    let mut pending: Option<Combinator> = None;
    let mut i = 0;
    let at = |i: usize| values.get(i);
    while i < values.len() {
        let value = &values[i];
        let combinator = match value {
            ComponentValue::Token(Token::Whitespace) => Some(Combinator::Descendant),
            ComponentValue::Token(Token::Delim('>')) => Some(Combinator::Child),
            ComponentValue::Token(Token::Delim('+')) => Some(Combinator::NextSibling),
            ComponentValue::Token(Token::Delim('~')) => Some(Combinator::SubsequentSibling),
            _ => None,
        };
        if let Some(combinator) = combinator {
            // whitespace beside an explicit combinator is not a descendant combinator
            if combinator != Combinator::Descendant || pending.is_none() {
                pending = match (pending, combinator) {
                    (Some(c), Combinator::Descendant) => Some(c),
                    (Some(Combinator::Descendant) | None, c) => Some(c),
                    (Some(_), _) => return error("two combinators in a row"),
                };
            }
            i += 1;
            continue;
        }
        if let Some(combinator) = pending.take() {
            if compounds.last().is_some_and(|c| !c.is_empty()) {
                combinators.push(combinator);
                compounds.push(Vec::new());
            } else if combinator != Combinator::Descendant {
                return error("a selector that starts with a combinator");
            }
        }
        let compound = compounds.last_mut().unwrap();
        if compound.is_empty() {
            let (namespace, n) = prefix(&values[i..], ns)?;
            if n > 0 {
                compound.push(SimpleSelector::Namespace(namespace));
                i += n;
                if !matches!(at(i), Some(ComponentValue::Token(Token::Ident(_) | Token::Delim('*')))) {
                    return error("expected qualified name");
                }
            }
        } else if matches!(value, ComponentValue::Token(Token::Ident(_) | Token::Delim('*'))) {
            return error("misplaced type");
        }
        let simple = match &values[i] {
            ComponentValue::Token(Token::Ident(name)) => SimpleSelector::Type(name.clone()),
            ComponentValue::Token(Token::Delim('*')) => SimpleSelector::Universal,
            ComponentValue::Token(Token::Hash { value, id: true }) => SimpleSelector::Id(value.clone()),
            ComponentValue::Token(Token::Delim('.')) => match at(i + 1) {
                Some(ComponentValue::Token(Token::Ident(class))) => {
                    i += 1;
                    SimpleSelector::Class(class.clone())
                }
                _ => return error("a '.' without a class name"),
            },
            ComponentValue::Block {
                kind: BlockKind::Bracket,
                contents,
            } => attribute_selector(contents, ns)?,
            ComponentValue::Token(Token::Colon) => match at(i + 1) {
                Some(ComponentValue::Token(Token::Colon)) => match at(i + 2) {
                    Some(ComponentValue::Token(Token::Ident(name))) => {
                        i += 2;
                        let name = name.to_ascii_lowercase();
                        if !matches!(
                            name.as_str(),
                            "before"
                                | "after"
                                | "first-letter"
                                | "first-line"
                                | "marker"
                                | "scroll-marker"
                                | "scroll-marker-group"
                                | "column"
                                | "details-content"
                                | "selection"
                                | "placeholder"
                                | "backdrop"
                                | "file-selector-button"
                                | "picker-icon"
                                | "permission-icon"
                                | "interest-button"
                        ) {
                            return error("unknown pseudo-element");
                        }
                        // css-multicol-2 §2.1: `::column::scroll-marker`, one name for the pair.
                        if name == "scroll-marker"
                            && let Some(Some(SimpleSelector::PseudoElement(p))) =
                                compounds.last_mut().map(|c| c.last_mut())
                            && p == "column"
                        {
                            p.push_str("::scroll-marker");
                            i += 1;
                            continue;
                        }
                        // HTML 15.3.13: `::details-content` takes the tree-abiding pseudo-elements
                        // and the typographic ones of a block (css-pseudo-4 §2, §4).
                        if matches!(name.as_str(), "before" | "after" | "first-letter" | "first-line")
                            && let Some(Some(SimpleSelector::PseudoElement(p))) =
                                compounds.last_mut().map(|c| c.last_mut())
                            && p == "details-content"
                        {
                            p.push_str("::");
                            p.push_str(&name);
                            i += 1;
                            continue;
                        }
                        SimpleSelector::PseudoElement(name)
                    }
                    Some(ComponentValue::Function { name, args })
                        if !nested && name.eq_ignore_ascii_case("slotted") =>
                    {
                        let arg = parse_selector(trim(args), ns, SelectorContext::Nested)?;
                        if !arg.combinators.is_empty() {
                            return error("expected a compound selector in ::slotted()");
                        }
                        i += 2;
                        SimpleSelector::Slotted(Box::new(arg))
                    }
                    // css-shadow-parts-1 §4: `::part( <ident>+ )`
                    Some(ComponentValue::Function { name, args }) if !nested && name.eq_ignore_ascii_case("part") => {
                        let names: Option<Vec<String>> = args
                            .iter()
                            .filter(|v| !v.is_whitespace())
                            .map(|v| match v {
                                ComponentValue::Token(Token::Ident(name)) => Some(name.clone()),
                                _ => None,
                            })
                            .collect();
                        let Some(names) = names.filter(|names| !names.is_empty()) else {
                            return error("::part() without names");
                        };
                        i += 2;
                        let classes = Selector {
                            compounds: vec![Vec::new()],
                            combinators: Vec::new(),
                            specificity: Specificity::default(),
                        };
                        SimpleSelector::Part(names, Box::new(classes))
                    }
                    Some(ComponentValue::Function { name, args }) if name.eq_ignore_ascii_case("picker") => {
                        let mut words = args.iter().filter(|v| !v.is_whitespace());
                        if !matches!(
                            (words.next(), words.next()),
                            (Some(ComponentValue::Token(Token::Ident(kind))), None)
                                if kind.eq_ignore_ascii_case("select")
                        ) {
                            return error("expected ::picker(select)");
                        }
                        i += 2;
                        SimpleSelector::PseudoElement("picker(select)".to_owned())
                    }
                    // css-overflow-5 §2.1: `::scroll-button(<direction> | *)`
                    Some(ComponentValue::Function { name, args }) if name.eq_ignore_ascii_case("scroll-button") => {
                        i += 2;
                        let mut words = args
                            .iter()
                            .filter(|v| !matches!(v, ComponentValue::Token(Token::Whitespace)));
                        let direction = match (words.next(), words.next()) {
                            (Some(ComponentValue::Token(Token::Delim('*'))), None) => "*".to_string(),
                            (Some(ComponentValue::Token(Token::Ident(d))), None)
                                if SCROLL_BUTTON_DIRECTIONS.iter().any(|k| d.eq_ignore_ascii_case(k)) =>
                            {
                                d.to_ascii_lowercase()
                            }
                            _ => return error("a ::scroll-button() without a direction"),
                        };
                        SimpleSelector::PseudoElement(format!("scroll-button({direction})"))
                    }
                    _ => return error("'::' without a name"),
                },
                // A scroll button's state (css-overflow-5 §2.2) follows the pseudo-element:
                // kept in its name, the cascade picks it per button.
                // So does a scroll marker's `:target-current` (§3.3).
                Some(ComponentValue::Token(Token::Ident(name)))
                    if match compounds.last().and_then(|c| c.last()) {
                        Some(SimpleSelector::PseudoElement(p)) if p.starts_with("scroll-button(") => {
                            matches!(name.to_ascii_lowercase().as_str(), "enabled" | "disabled")
                        }
                        Some(SimpleSelector::PseudoElement(p))
                            if p == "scroll-marker" || p == "column::scroll-marker" =>
                        {
                            name.eq_ignore_ascii_case("target-current")
                        }
                        _ => false,
                    } =>
                {
                    let Some(Some(SimpleSelector::PseudoElement(p))) = compounds.last_mut().map(|c| c.last_mut())
                    else {
                        unreachable!()
                    };
                    p.push(':');
                    p.push_str(&name.to_ascii_lowercase());
                    i += 2;
                    continue;
                }
                Some(ComponentValue::Token(Token::Ident(name))) => {
                    i += 1;
                    pseudo_class(name)?
                }
                Some(ComponentValue::Function { name, args }) => {
                    i += 1;
                    let inner = if context == SelectorContext::InsideHas {
                        context
                    } else {
                        SelectorContext::Nested
                    };
                    functional_pseudo_class(name, args, ns, inner)?
                }
                _ => return error("':' without a name"),
            },
            _ => return error("an unexpected token in a selector"),
        };
        match compounds.last_mut().map(|c| (c.last_mut(), &simple)) {
            // Only pseudo-classes and a pseudo-element can follow a part.
            Some((Some(SimpleSelector::Part(_, classes)), SimpleSelector::PseudoClass(_))) => {
                classes.specificity = add(classes.specificity, &simple);
                classes.compounds[0].push(simple);
            }
            _ => compounds.last_mut().unwrap().push(simple),
        }
        i += 1;
    }
    if compounds.iter().any(Vec::is_empty) {
        return error("an empty compound selector");
    }
    if matches!(pending, Some(c) if c != Combinator::Descendant) {
        return error("a combinator at the end");
    }
    compounds.reverse();
    combinators.reverse();
    for (i, compound) in compounds.iter_mut().enumerate() {
        if compound.iter().enumerate().any(|(j, s)| {
            match s {
                SimpleSelector::PseudoElement(_) => nested || i != 0 || j + 1 != compound.len(),
                // Only the permission icon is supported after ::slotted().
                SimpleSelector::Slotted(_) => {
                    !matches!(&compound[j + 1..], [SimpleSelector::PseudoElement(p)] if p == "permission-icon")
                }
                SimpleSelector::Part(..) => {
                    i != 0 || !matches!(&compound[j + 1..], [] | [SimpleSelector::PseudoElement(_)])
                }
                _ => false,
            }
        }) {
            return error("misplaced pseudo-element");
        }
        if let Some(default) = ns.get("")
            && !matches!(compound.first(), Some(SimpleSelector::Namespace(_)))
            && !compound
                .iter()
                .all(|s| matches!(s, SimpleSelector::PseudoClass(PseudoClass::Host(_))))
            && (!nested
                || i != 0
                || matches!(
                    compound.first(),
                    Some(SimpleSelector::Universal | SimpleSelector::Type(_))
                ))
        {
            compound.insert(0, SimpleSelector::Namespace(Some(default.clone())));
        }
    }
    let specificity = compounds.iter().flatten().fold(Specificity::default(), add);
    Ok(Selector {
        compounds,
        combinators,
        specificity,
    })
}

fn add(s: Specificity, simple: &SimpleSelector) -> Specificity {
    let max_of = |list: &[Selector]| list.iter().map(|s| s.specificity).max().unwrap_or_default();
    let plus = |a: Specificity, b: Specificity| Specificity(a.0 + b.0, a.1 + b.1, a.2 + b.2);
    match simple {
        SimpleSelector::Namespace(_) | SimpleSelector::Universal => s,
        SimpleSelector::Type(_) => Specificity(s.0, s.1, s.2 + 1),
        // A scroll button's `:enabled` / `:disabled` counts as a pseudo-class, and each
        // pseudo-element of a chain (`::details-content::before`) as a type.
        SimpleSelector::PseudoElement(name) => {
            let chained = name.matches("::").count() as u32;
            let classes = name.matches(':').count() as u32 - 2 * chained;
            Specificity(s.0, s.1 + classes, s.2 + 1 + chained)
        }
        SimpleSelector::Slotted(arg) | SimpleSelector::Part(_, arg) => {
            plus(Specificity(s.0, s.1, s.2 + 1), arg.specificity)
        }
        SimpleSelector::Id(_) => Specificity(s.0 + 1, s.1, s.2),
        SimpleSelector::PseudoClass(PseudoClass::Where(_)) => s,
        SimpleSelector::PseudoClass(PseudoClass::Host(Some(arg))) => {
            plus(Specificity(s.0, s.1 + 1, s.2), arg.specificity)
        }
        SimpleSelector::PseudoClass(PseudoClass::Nth { filter, .. }) => {
            plus(Specificity(s.0, s.1 + 1, s.2), max_of(filter))
        }
        SimpleSelector::PseudoClass(PseudoClass::Has(list)) => {
            plus(s, list.iter().map(|(_, s)| s.specificity).max().unwrap_or_default())
        }
        SimpleSelector::PseudoClass(PseudoClass::Not(list) | PseudoClass::Is(list)) => plus(s, max_of(list)),
        SimpleSelector::Class(_) | SimpleSelector::Attribute { .. } | SimpleSelector::PseudoClass(_) => {
            Specificity(s.0, s.1 + 1, s.2)
        }
    }
}

fn attribute_selector(contents: &[ComponentValue], ns: &Namespaces) -> Result<SimpleSelector, SelectorError> {
    use ComponentValue::Token as T;
    let contents = trim(contents);
    let (namespace, n) = prefix(contents, ns)?;
    let [T(Token::Ident(name)), rest @ ..] = &contents[n..] else {
        return Err(SelectorError("an attribute selector without a name".into()));
    };
    let name = name.clone();
    if rest.is_empty() {
        return Ok(SimpleSelector::Attribute {
            name,
            op: AttrOperator::Exists,
            value: String::new(),
            namespace,
            case_insensitive: None,
        });
    }
    // Whitespace may surround the matcher, but cannot split its two delimiters.
    let (op, rest) = match trim(rest) {
        [T(Token::Delim('=')), rest @ ..] => (AttrOperator::Equals, rest),
        [T(Token::Delim(c)), T(Token::Delim('=')), rest @ ..] => (
            match c {
                '~' => AttrOperator::Includes,
                '|' => AttrOperator::DashMatch,
                '^' => AttrOperator::Prefix,
                '$' => AttrOperator::Suffix,
                '*' => AttrOperator::Substring,
                _ => return Err(SelectorError("an unknown attribute operator".into())),
            },
            rest,
        ),
        _ => return Err(SelectorError("an unknown attribute operator".into())),
    };
    let [T(Token::Ident(value) | Token::String(value)), rest @ ..] = trim(rest) else {
        return Err(SelectorError("an attribute selector without a value".into()));
    };
    let case_insensitive = match trim(rest) {
        [] => None,
        [T(Token::Ident(flag))] if flag.eq_ignore_ascii_case("i") => Some(true),
        [T(Token::Ident(flag))] if flag.eq_ignore_ascii_case("s") => Some(false),
        _ => return Err(SelectorError("an unknown attribute selector flag".into())),
    };
    Ok(SimpleSelector::Attribute {
        name,
        op,
        value: value.clone(),
        namespace,
        case_insensitive,
    })
}

fn pseudo_class(name: &str) -> Result<SimpleSelector, SelectorError> {
    let class = match name.to_ascii_lowercase().as_str() {
        "required" => PseudoClass::Required(true),
        "optional" => PseudoClass::Required(false),
        "open" => PseudoClass::Open,
        "popover-open" => PseudoClass::PopoverOpen,
        "root" | "scope" => PseudoClass::Root,
        "host" => PseudoClass::Host(None),
        "empty" => PseudoClass::Empty,
        "first-child" => PseudoClass::FirstChild,
        "last-child" => PseudoClass::LastChild,
        "only-child" => PseudoClass::OnlyChild,
        "first-of-type" => PseudoClass::FirstOfType,
        "last-of-type" => PseudoClass::LastOfType,
        "only-of-type" => PseudoClass::OnlyOfType,
        "link" => PseudoClass::Link,
        "any-link" => PseudoClass::AnyLink,
        "visited" => PseudoClass::Visited,
        "hover" => PseudoClass::Hover,
        "active" => PseudoClass::Active,
        "focus" => PseudoClass::Focus,
        "focus-visible" => PseudoClass::FocusVisible,
        "focus-within" => PseudoClass::FocusWithin,
        "target" => PseudoClass::Target,
        "target-current" => PseudoClass::TargetCurrent,
        "checked" => PseudoClass::Checked,
        "disabled" => PseudoClass::Disabled,
        "enabled" => PseudoClass::Enabled,
        "placeholder-shown" => PseudoClass::PlaceholderShown,
        "heading" => PseudoClass::Heading(None),
        // CSS 2's pseudo-elements may still be written with one colon
        legacy @ ("before" | "after" | "first-line" | "first-letter") => {
            return Ok(SimpleSelector::PseudoElement(legacy.to_string()));
        }
        other => return Err(SelectorError(format!("the pseudo-class :{other} is not known yet"))),
    };
    Ok(SimpleSelector::PseudoClass(class))
}

fn nested_list(
    args: &[ComponentValue],
    ns: &Namespaces,
    context: SelectorContext,
) -> Result<Vec<Selector>, SelectorError> {
    args.split(|v| matches!(v, ComponentValue::Token(Token::Comma)))
        .map(|v| parse_selector(v, ns, context))
        .collect()
}
fn functional_pseudo_class(
    name: &str,
    args: &[ComponentValue],
    ns: &Namespaces,
    context: SelectorContext,
) -> Result<SimpleSelector, SelectorError> {
    let name = name.to_ascii_lowercase();
    let class = match name.as_str() {
        "host" => {
            let arg = parse_selector(trim(args), ns, context)?;
            if !arg.combinators.is_empty() {
                return Err(SelectorError("expected a compound selector in :host()".into()));
            }
            PseudoClass::Host(Some(Box::new(arg)))
        }
        "not" => PseudoClass::Not(nested_list(args, ns, context)?),
        // :is() and :where() are forgiving: invalid selectors in them are dropped
        "is" | "where" => {
            let list: Vec<Selector> = trim(args)
                .split(|v| matches!(v, ComponentValue::Token(Token::Comma)))
                .filter_map(|s| parse_selector(trim(s), ns, context).ok())
                .collect();
            if name == "is" {
                PseudoClass::Is(list)
            } else {
                PseudoClass::Where(list)
            }
        }
        "has" => {
            // Reject here so an enclosing forgiving list can discard just this branch.
            if context == SelectorContext::InsideHas {
                return Err(SelectorError("nested :has".into()));
            }
            let mut list = Vec::new();
            for part in args.split(|v| matches!(v, ComponentValue::Token(Token::Comma))) {
                let part = trim(part);
                let (via, start) = match part.first().and_then(ComponentValue::token) {
                    Some(Token::Delim('>')) => (Combinator::Child, 1),
                    Some(Token::Delim('+')) => (Combinator::NextSibling, 1),
                    Some(Token::Delim('~')) => (Combinator::SubsequentSibling, 1),
                    _ => (Combinator::Descendant, 0),
                };
                let relative = parse_selector(&part[start..], ns, SelectorContext::InsideHas)?;
                list.push((via, relative));
            }
            PseudoClass::Has(list)
        }
        "lang" => {
            let mut ranges = Vec::new();
            for range in args.split(|v| matches!(v, ComponentValue::Token(Token::Comma))) {
                let [ComponentValue::Token(Token::Ident(s) | Token::String(s))] = trim(range) else {
                    return Err(SelectorError("invalid language range".into()));
                };
                if ranges.len() == MAX_LANG_RANGES {
                    return Err(SelectorError("too many language ranges".into()));
                }
                ranges.push(s.to_ascii_lowercase());
            }
            PseudoClass::Lang(ranges)
        }
        "dir" => match trim(args) {
            [ComponentValue::Token(Token::Ident(d))]
                if d.eq_ignore_ascii_case("ltr") || d.eq_ignore_ascii_case("rtl") =>
            {
                PseudoClass::Dir(d.eq_ignore_ascii_case("rtl"))
            }
            _ => return Err(SelectorError("invalid direction".into())),
        },
        "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
            let of_type = name.ends_with("type");
            let (formula, filter) = if !of_type
                && let Some(i) = args
                    .iter()
                    .position(|v| matches!(v.token(),Some(Token::Ident(s)) if s.eq_ignore_ascii_case("of")))
            {
                (&args[..i], nested_list(&args[i + 1..], ns, context)?)
            } else {
                (args, Vec::new())
            };
            let (a, b) = parse_an_plus_b(trim(formula)).ok_or_else(|| SelectorError("an invalid An+B".into()))?;
            PseudoClass::Nth {
                a,
                b,
                reverse: name.contains("last"),
                of_type,
                filter,
            }
        }
        "heading" => {
            let mut mask = 0u16;
            for part in args.split(|v| matches!(v, ComponentValue::Token(Token::Comma))) {
                let [
                    ComponentValue::Token(Token::Number {
                        value, integer: true, ..
                    }),
                ] = trim(part)
                else {
                    return Err(SelectorError("an invalid heading level".into()));
                };
                let level = *value as i32;
                if !(1..=9).contains(&level) || *value != f64::from(level) {
                    return Err(SelectorError("an invalid heading level".into()));
                }
                mask |= 1 << level;
            }
            if mask == 0 {
                return Err(SelectorError("an invalid heading level".into()));
            }
            PseudoClass::Heading(Some(mask))
        }
        other => return Err(SelectorError(format!("the pseudo-class :{other}() is not known yet"))),
    };
    Ok(SimpleSelector::PseudoClass(class))
}

pub(crate) fn trim(values: &[ComponentValue]) -> &[ComponentValue] {
    let start = values.iter().position(|v| !v.is_whitespace()).unwrap_or(values.len());
    let end = values.iter().rposition(|v| !v.is_whitespace()).map_or(start, |e| e + 1);
    &values[start..end.max(start)]
}

/// CSS Syntax's An+B for the common forms: `odd`, `even`, `B`, `An`, `An+B`, `-n+B`.
pub(crate) fn parse_an_plus_b(values: &[ComponentValue]) -> Option<(i32, i32)> {
    if matches!(values, [ComponentValue::Token(Token::Delim('+')), ws, ..] if ws.is_whitespace()) {
        return None;
    }
    use Token::*;
    let tokens = values
        .iter()
        .filter(|v| !v.is_whitespace())
        .map(ComponentValue::token)
        .collect::<Option<Vec<_>>>()?;
    let integer = |v: f64| (v >= i32::MIN as f64 && v <= i32::MAX as f64).then_some(v as i32);
    let (a, unit, tail) = match tokens.as_slice() {
        [
            Number {
                value, integer: true, ..
            },
        ] => return Some((0, integer(*value)?)),
        [Ident(s)] if s.eq_ignore_ascii_case("even") => return Some((2, 0)),
        [Ident(s)] if s.eq_ignore_ascii_case("odd") => return Some((2, 1)),
        [
            Dimension {
                value,
                integer: true,
                unit,
            },
            tail @ ..,
        ] => (integer(*value)?, unit.as_str(), tail),
        [Ident(s), tail @ ..] if s.starts_with('-') => (-1, &s[1..], tail),
        [Ident(s), tail @ ..] | [Delim('+'), Ident(s), tail @ ..] => (1, s.as_str(), tail),
        _ => return None,
    };
    let suffix = unit.strip_prefix(['n', 'N'])?;
    // A sign may be part of the integer token, a separate delimiter,
    // or the final '-' of the unit. Never accept two signs or none.
    let offset = |token: &Token, signed: bool, factor: f64| match token {
        Number {
            value,
            integer: true,
            signed: has_sign,
        } if *has_sign == signed => integer(factor * value),
        _ => None,
    };
    let b = match (suffix, tail) {
        ("", []) => 0,
        ("", [n]) => offset(n, true, 1.)?,
        ("-", [n]) | ("", [Delim('-'), n]) => offset(n, false, -1.)?,
        ("", [Delim('+'), n]) => offset(n, false, 1.)?,
        (s, []) if s.starts_with('-') => s.parse().ok()?,
        _ => return None,
    };
    Some((a, b))
}

/// What matching needs to know about an element: the interface the selectors match
/// through. [`DomElement`] implements it over `lhtml-dom`; a test, or another host, can implement
/// it over something else.
pub trait Element: Copy {
    /// A key unique to this element within the tree, stable for one match.
    /// Implementations without keys still have the same work limit.
    fn matching_key(&self) -> Option<usize> {
        None
    }
    fn local_name(&self) -> &str;
    fn namespace(&self) -> Namespace;
    /// XHTML uses the HTML namespace but XML's case-sensitive names.
    fn is_html_document(&self) -> bool {
        true
    }
    fn id(&self) -> Option<&str>;
    fn has_class(&self, class: &str, case_sensitive: bool) -> bool;
    /// A selector's attribute in no namespace, respecting document case rules.
    fn attr(&self, name: &str) -> Option<&str>;
    fn any_attr(&self, ns: Option<&Namespace>, name: &str, test: impl FnMut(&str) -> bool) -> bool {
        ns.is_none_or(|n| *n == Namespace::None) && self.attr(name).is_some_and(test)
    }
    fn auto_rtl(&self, _left: &mut usize) -> Option<bool> {
        Some(false)
    }
    fn document_language(&self, _left: &mut usize) -> Option<&str> {
        Some("")
    }
    fn first_child_element(&self) -> Option<Self> {
        None
    }
    fn first_shadow_child(&self) -> Option<Self> {
        None
    }
    fn shadow_parent(&self) -> Option<Self> {
        None
    }
    fn parent_element(&self) -> Option<Self>;
    fn prev_sibling_element(&self) -> Option<Self>;
    fn next_sibling_element(&self) -> Option<Self>;
    fn is_root(&self) -> bool;
    fn is_empty(&self) -> bool;
    /// An `a` or `area` with an `href` (`:link`, `:any-link`).
    fn is_link(&self) -> bool;
    /// Input state (`:hover`, `:active`, `:focus`, `:focus-visible`, `:focus-within`)
    /// from the session's [`ElementStates`], and form state (`:checked`, `:disabled`).
    fn has_state(&self, _state: &PseudoClass, _states: &ElementStates) -> bool {
        false
    }
    /// `:open` (Selectors 4, 14.2): an HTML `details` or `dialog` that is open. The
    /// attribute unless the element's document keeps a state of its own.
    fn is_open(&self) -> bool {
        self.namespace() == Namespace::Html
            && matches!(self.local_name(), "details" | "dialog")
            && self.attr("open").is_some()
    }
}

/// The user-interaction state one styling pass matches against (selectors-4 §9-10).
/// The host's session owns it and passes it in; nothing is global.
#[derive(Clone, Default)]
pub struct ElementStates {
    /// The element under the pointer: it and its ancestors match `:hover` (§10.1).
    pub hover: Option<NodeId>,
    /// The element being activated: it and its ancestors match `:active` (§10.2).
    pub active: Option<NodeId>,
    /// The focused element (`:focus`); its ancestors match `:focus-within` (§9.5).
    pub focus: Option<NodeId>,
    /// Whether the focus should be indicated (`:focus-visible`, §9.4).
    pub focus_visible: bool,
    /// The element the URL fragment names (`:target`, §8.2); only it matches.
    pub target: Option<NodeId>,
    /// Form controls' states (`:checked`, `:disabled`, `:placeholder-shown`, ...),
    /// which the engine keeps per element.
    pub forms: Option<Arc<dyn FormStates>>,
    /// What layout and the scroll positions decided (css-overflow-5 §3.3), set by the
    /// engine after a layout: the scroll markers that match `:target-current`.
    pub scroll: ScrollStates,
}

/// The scroll-marker state layout feeds back into styling.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScrollStates {
    /// Elements whose `::scroll-marker` is the active one of its group.
    pub current_markers: Vec<NodeId>,
    /// Anchors that are the active marker of their `scroll-target-group`.
    pub current_anchors: Vec<NodeId>,
    /// Multi-column scroll containers: how many columns layout made and which of them
    /// is the current one, for `::column::scroll-marker` (css-multicol-2 §2.1).
    pub columns: Vec<(NodeId, usize, usize)>,
}

impl ElementStates {
    /// The form states as the matcher's elements take them.
    pub fn form_states(&self) -> Option<&dyn FormStates> {
        self.forms.as_deref()
    }
}

impl PartialEq for ElementStates {
    fn eq(&self, other: &Self) -> bool {
        self.hover == other.hover
            && self.active == other.active
            && self.focus == other.focus
            && self.focus_visible == other.focus_visible
            && self.target == other.target
            && self.scroll == other.scroll
            && match (&self.forms, &other.forms) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

impl Eq for ElementStates {}

impl std::fmt::Debug for ElementStates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElementStates")
            .field("hover", &self.hover)
            .field("active", &self.active)
            .field("focus", &self.focus)
            .field("focus_visible", &self.focus_visible)
            .field("target", &self.target)
            .field("forms", &self.forms.is_some())
            .field("scroll", &self.scroll)
            .finish()
    }
}

/// Which user-interaction pseudo-classes a set of rules uses, so a state change
/// that no rule can see restyles nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StateUse {
    pub hover: bool,
    pub active: bool,
    /// `:focus` or `:focus-within`.
    pub focus: bool,
    pub focus_visible: bool,
    /// `:target`.
    pub target: bool,
}

impl StateUse {
    pub fn any(self) -> bool {
        self.hover || self.active || self.focus || self.focus_visible || self.target
    }

    pub(crate) fn add_selector(&mut self, selector: &Selector) {
        for simple in selector.compounds.iter().flatten() {
            match simple {
                SimpleSelector::PseudoClass(class) => self.add_class(class),
                SimpleSelector::Slotted(arg) | SimpleSelector::Part(_, arg) => self.add_selector(arg),
                _ => {}
            }
        }
    }

    /// Calls `f` with each selector that stands inside a pseudo-class or pseudo-element.
    fn each_inner<'a>(simple: &'a SimpleSelector, f: &mut dyn FnMut(&'a Selector)) {
        match simple {
            SimpleSelector::Slotted(arg) | SimpleSelector::Part(_, arg) => f(arg),
            SimpleSelector::PseudoClass(class) => match class {
                PseudoClass::Host(Some(arg)) => f(arg),
                PseudoClass::Is(list)
                | PseudoClass::Where(list)
                | PseudoClass::Not(list)
                | PseudoClass::Nth { filter: list, .. } => list.iter().for_each(f),
                PseudoClass::Has(list) => list.iter().for_each(|(_, s)| f(s)),
                _ => {}
            },
            _ => {}
        }
    }

    fn add_class(&mut self, class: &PseudoClass) {
        match class {
            PseudoClass::Hover => self.hover = true,
            PseudoClass::Active => self.active = true,
            PseudoClass::Focus | PseudoClass::FocusWithin => self.focus = true,
            PseudoClass::FocusVisible => self.focus_visible = true,
            PseudoClass::Target => self.target = true,
            PseudoClass::Host(Some(arg)) => self.add_selector(arg),
            PseudoClass::Is(list)
            | PseudoClass::Where(list)
            | PseudoClass::Not(list)
            | PseudoClass::Nth { filter: list, .. } => list.iter().for_each(|s| self.add_selector(s)),
            PseudoClass::Has(list) => list.iter().for_each(|(_, s)| self.add_selector(s)),
            _ => {}
        }
    }
}

/// Compounds with `:hover` or `:active` that are kept; with more of them every element counts.
const MAX_STATE_COMPOUNDS: usize = 1024;

/// Which elements the rules look at for `:hover` and `:active`. A page with one rule for the lines
/// of a chart is not styled anew when the pointer goes from one paragraph to the next.
///
/// Of each compound that holds the pseudo-class this has the names, IDs, classes and attributes
/// beside it. An element without them matches the compound in neither state, so no selector around
/// it can tell the states apart.
#[derive(Clone, Debug, Default)]
pub struct StateSubjects {
    hover: Vec<Selector>,
    active: Vec<Selector>,
}

impl StateSubjects {
    pub(crate) fn add_selector(&mut self, selector: &Selector) {
        self.add(selector, &[]);
    }

    /// `around` is what the element of the selector's subject also has to match.
    fn add(&mut self, selector: &Selector, around: &[SimpleSelector]) {
        for (index, compound) in selector.compounds.iter().enumerate() {
            let around = if index == 0 { around } else { &[] };
            let own = compound.iter().filter(|s| Self::is_plain(s));
            let plain: Vec<_> = around.iter().chain(own).cloned().collect();
            for simple in compound {
                let kept = match simple {
                    SimpleSelector::PseudoClass(PseudoClass::Hover) => &mut self.hover,
                    SimpleSelector::PseudoClass(PseudoClass::Active) => &mut self.active,
                    // these are asked of the same element
                    SimpleSelector::PseudoClass(
                        PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list),
                    ) => {
                        list.iter().for_each(|s| self.add(s, &plain));
                        continue;
                    }
                    _ => {
                        StateUse::each_inner(simple, &mut |inner| self.add(inner, &[]));
                        continue;
                    }
                };
                if kept.len() < MAX_STATE_COMPOUNDS && !kept.iter().any(|s| s.compounds[0] == plain) {
                    kept.push(Selector {
                        compounds: vec![plain.clone()],
                        combinators: Vec::new(),
                        specificity: Specificity::default(),
                    });
                }
            }
        }
    }

    /// Whether the document alone decides it, without the pointer, the focus or the state of a form.
    fn is_plain(simple: &SimpleSelector) -> bool {
        match simple {
            SimpleSelector::Type(_)
            | SimpleSelector::Id(_)
            | SimpleSelector::Class(_)
            | SimpleSelector::Attribute { .. } => true,
            SimpleSelector::PseudoClass(PseudoClass::Is(list) | PseudoClass::Where(list) | PseudoClass::Not(list)) => {
                list.iter()
                    .flat_map(|s| s.compounds.iter().flatten())
                    .all(Self::is_plain)
            }
            _ => false,
        }
    }

    /// Whether a rule may match otherwise when the pointer comes to `element` or leaves it.
    pub fn hover(&self, element: DomElement<'_>, cx: &MatchingContext) -> bool {
        Self::any(&self.hover, element, cx)
    }

    /// The same for a press.
    pub fn active(&self, element: DomElement<'_>, cx: &MatchingContext) -> bool {
        Self::any(&self.active, element, cx)
    }

    fn any(kept: &[Selector], element: DomElement<'_>, cx: &MatchingContext) -> bool {
        kept.len() >= MAX_STATE_COMPOUNDS
            || kept
                .iter()
                .any(|s| s.compounds[0].is_empty() || matches(s, element, cx))
    }
}

/// The states the document does not hold (form controls' checkedness, disabledness,
/// a shown placeholder): the engine keeps them and answers for each element.
pub trait FormStates: Send + Sync {
    /// Whether `node` is in `state`; `None` leaves the pseudo-class unmatched.
    fn has_state(&self, node: NodeId, state: &PseudoClass) -> Option<bool>;
}

/// An element of an `lhtml-dom` document, for matching.
#[derive(Clone, Copy)]
pub struct DomElement<'a> {
    pub doc: &'a Document,
    pub node: NodeId,
    /// The engine's element states, when it keeps any.
    pub states: Option<&'a dyn FormStates>,
}

impl std::fmt::Debug for DomElement<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DomElement").field("node", &self.node).finish()
    }
}

impl<'a> DomElement<'a> {
    fn element(&self) -> &'a lhtml_dom::Element {
        self.doc
            .element(self.node)
            .expect("a DomElement is made for element nodes only")
    }

    fn placeholder_shown(&self, forms: Option<&dyn FormStates>) -> bool {
        if self.namespace() != Namespace::Html || self.attr("placeholder").is_none() {
            return false;
        }
        // A type change can make the control ineligible even if a form
        // snapshot still describes its previous value.
        match self.local_name() {
            "textarea" => {}
            "input" => {
                let kind = self.attr("type").unwrap_or_default();
                if !is_text_input(kind) && !kind.eq_ignore_ascii_case("number") {
                    return false;
                }
            }
            _ => return false,
        }
        if let Some(forms) = forms {
            return forms
                .has_state(self.node, &PseudoClass::PlaceholderShown)
                .unwrap_or(false);
        }
        // Without a live snapshot use the initial value from the DOM.
        if self.local_name() == "textarea" {
            self.doc
                .children(self.node)
                .all(|n| self.doc.text(n).is_none_or(str::is_empty))
        } else {
            self.attr("value").is_none_or(str::is_empty)
        }
    }

    fn sibling(&self, next: bool) -> Option<Self> {
        let mut node = self.node;
        loop {
            node = if next {
                self.doc.next_sibling(node)?
            } else {
                self.doc.prev_sibling(node)?
            };
            if self.doc.is_element(node) {
                return Some(DomElement {
                    doc: self.doc,
                    node,
                    states: self.states,
                });
            }
        }
    }
}

// Missing and unrecognized input types both use the text state.
fn is_text_input(kind: &str) -> bool {
    ![
        "hidden",
        "date",
        "month",
        "week",
        "time",
        "datetime-local",
        "number",
        "range",
        "color",
        "checkbox",
        "radio",
        "file",
        "submit",
        "image",
        "reset",
        "button",
    ]
    .iter()
    .any(|t| kind.eq_ignore_ascii_case(t))
}

impl Element for DomElement<'_> {
    fn is_open(&self) -> bool {
        self.doc.is_open(self.node)
    }

    fn matching_key(&self) -> Option<usize> {
        Some(self.node.index())
    }

    fn local_name(&self) -> &str {
        &self.element().name.local
    }

    fn namespace(&self) -> Namespace {
        self.element().name.ns.clone()
    }

    fn is_html_document(&self) -> bool {
        self.doc.content_type() == "text/html"
    }

    fn id(&self) -> Option<&str> {
        self.element().id()
    }

    fn has_class(&self, class: &str, case_sensitive: bool) -> bool {
        self.element().classes().any(|c| {
            if case_sensitive {
                c == class
            } else {
                c.eq_ignore_ascii_case(class)
            }
        })
    }

    fn attr(&self, name: &str) -> Option<&str> {
        if !self.is_html_document() || self.namespace() != Namespace::Html {
            return self.element().attr(name);
        }
        // Fold only the selector as before, without allocating per match.
        self.element()
            .attrs
            .iter()
            .find(|a| {
                a.name.ns.is_none()
                    && a.name.local.len() == name.len()
                    && a.name.local.bytes().eq(name.bytes().map(|b| b.to_ascii_lowercase()))
            })
            .map(|a| a.value.as_str())
    }

    fn auto_rtl(&self, left: &mut usize) -> Option<bool> {
        use icu_properties::{CodePointMapData, props::BidiClass};
        let bidi = CodePointMapData::<BidiClass>::new();
        if self.doc.is_html_element(self.node, "input") {
            let kind = self.attr("type").unwrap_or_default();
            if !is_text_input(kind)
                && !["hidden", "submit", "reset", "button"]
                    .iter()
                    .any(|t| kind.eq_ignore_ascii_case(t))
            {
                return Some(false);
            }
            for c in self.attr("value").unwrap_or_default().chars() {
                *left = left.checked_sub(1)?;
                match bidi.get(c) {
                    BidiClass::LeftToRight => return Some(false),
                    BidiClass::RightToLeft | BidiClass::ArabicLetter => return Some(true),
                    _ => {}
                }
            }
            return Some(false);
        }
        let mut current = self.doc.first_child(self.node);
        while let Some(id) = current {
            *left = left.checked_sub(1)?;
            if let Some(text) = self.doc.text(id) {
                for c in text.chars() {
                    *left = left.checked_sub(1)?;
                    match bidi.get(c) {
                        BidiClass::LeftToRight => return Some(false),
                        BidiClass::RightToLeft | BidiClass::ArabicLetter => return Some(true),
                        _ => {}
                    }
                }
            }
            let isolated = self.doc.element(id).is_some_and(|e| {
                e.name.ns == Namespace::Html
                    && (matches!(e.name.local.as_str(), "bdi" | "style" | "script" | "textarea")
                        || e.attr("dir")
                            .is_some_and(|d| ["ltr", "rtl", "auto"].iter().any(|v| v.eq_ignore_ascii_case(d))))
            });
            if !isolated && let Some(child) = self.doc.first_child(id) {
                current = Some(child);
                continue;
            }
            let mut node = id;
            while self.doc.next_sibling(node).is_none() {
                let Some(parent) = self.doc.parent(node) else {
                    return Some(false);
                };
                if parent == self.node {
                    return Some(false);
                }
                node = parent;
            }
            current = self.doc.next_sibling(node);
        }
        Some(false)
    }
    fn document_language(&self, left: &mut usize) -> Option<&str> {
        let mut language = "";
        if let Some(head) = self.doc.head() {
            for node in self.doc.children(head) {
                *left = left.checked_sub(1)?;
                if self.doc.is_html_element(node, "meta")
                    && self
                        .doc
                        .attr(node, "http-equiv")
                        .is_some_and(|v| v.eq_ignore_ascii_case("content-language"))
                    && let Some(lang) = self.doc.attr(node, "content")
                {
                    charge(left, lang.len().div_ceil(8))?;
                    // Each applicable pragma replaces the previous default.
                    if !lang.contains(',')
                        && let Some(tag) = lang.split_ascii_whitespace().next()
                    {
                        language = tag;
                    }
                }
            }
        }
        Some(language)
    }
    fn first_child_element(&self) -> Option<Self> {
        self.doc
            .children(self.node)
            .find(|&n| self.doc.is_element(n))
            .map(|node| Self {
                doc: self.doc,
                node,
                states: self.states,
            })
    }
    fn first_shadow_child(&self) -> Option<Self> {
        Self {
            node: self.doc.shadow_root(self.node)?,
            ..*self
        }
        .first_child_element()
    }
    fn shadow_parent(&self) -> Option<Self> {
        let node = self.doc.shadow_host(self.node)?;
        Some(Self { node, ..*self })
    }
    fn any_attr(&self, ns: Option<&Namespace>, name: &str, test: impl FnMut(&str) -> bool) -> bool {
        let mut test = test;
        if ns == Some(&Namespace::None) {
            return self.attr(name).is_some_and(test);
        }
        self.element().attrs.iter().any(|a| {
            ns.is_none_or(|n| Some(n) == a.name.ns.as_ref())
                && (a.name.local == name
                    || (self.is_html_document()
                        && self.namespace() == Namespace::Html
                        && a.name.local.eq_ignore_ascii_case(name)))
                && test(&a.value)
        })
    }
    fn parent_element(&self) -> Option<Self> {
        let parent = self.doc.parent(self.node)?;
        self.doc.is_element(parent).then_some(DomElement {
            doc: self.doc,
            node: parent,
            states: self.states,
        })
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.sibling(false)
    }

    fn next_sibling_element(&self) -> Option<Self> {
        self.sibling(true)
    }

    fn is_root(&self) -> bool {
        self.doc.parent(self.node) == Some(NodeId::DOCUMENT)
    }

    fn is_empty(&self) -> bool {
        self.doc.children(self.node).all(|c| match self.doc.data(c) {
            NodeData::Element(_) => false,
            NodeData::Text(text) => text.is_empty(),
            _ => true,
        })
    }

    fn is_link(&self) -> bool {
        let e = self.element();
        (e.is_html("a") || e.is_html("area")) && e.attr("href").is_some()
    }

    fn has_state(&self, state: &PseudoClass, states: &ElementStates) -> bool {
        // the element is the target or one of its ancestors
        let in_chain = |target: Option<NodeId>| {
            let mut node = target;
            while let Some(n) = node {
                if n == self.node {
                    return true;
                }
                node = self.doc.parent(n);
            }
            false
        };
        // A snapshot can still name a focused node after its subtree is detached.
        let connected = || self.doc.is_inclusive_ancestor(NodeId::DOCUMENT, self.node);
        let forms = self.states.or_else(|| states.form_states());
        match state {
            PseudoClass::Hover => in_chain(states.hover),
            PseudoClass::Active => in_chain(states.active),
            PseudoClass::Focus => states.focus == Some(self.node) && connected(),
            PseudoClass::FocusVisible => states.focus_visible && states.focus == Some(self.node) && connected(),
            PseudoClass::FocusWithin => in_chain(states.focus) && connected(),
            PseudoClass::Target => states.target == Some(self.node),
            PseudoClass::TargetCurrent => states.scroll.current_anchors.contains(&self.node),
            PseudoClass::PlaceholderShown => self.placeholder_shown(forms),
            _ => forms.and_then(|s| s.has_state(self.node, state)).unwrap_or(false),
        }
    }
}

/// HTML §4.3.10: a heading's level is its rank plus `headingoffset` on it and
/// its ancestors, stopping at `headingreset`, and never above 9.
fn heading_matches<E: Element>(element: E, levels: Option<u16>, left: &mut usize) -> Option<bool> {
    if element.namespace() != Namespace::Html {
        return Some(false);
    }
    let rank = match element.local_name() {
        "h1" => 1u32,
        "h2" => 2,
        "h3" => 3,
        "h4" => 4,
        "h5" => 5,
        "h6" => 6,
        _ => return Some(false),
    };
    let offset = |value: &str| {
        let value = value.trim();
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return 0u32;
        }
        value.parse::<u32>().unwrap_or(u32::MAX)
    };
    let mut extra = element.attr("headingoffset").map(offset).unwrap_or(0);
    let mut current = element.parent_element();
    while let Some(e) = current {
        *left = left.checked_sub(1)?;
        if e.namespace() == Namespace::Html {
            if e.attr("headingreset").is_some() {
                break;
            }
            extra = extra.saturating_add(e.attr("headingoffset").map(offset).unwrap_or(0));
        }
        current = e.parent_element();
    }
    let level = rank.saturating_add(extra).min(9);
    Some(levels.is_none_or(|mask| mask & (1 << level) != 0))
}

/// What matching depends on beyond the element.
#[derive(Clone, Debug, Default)]
pub struct MatchingContext {
    /// In quirks mode, class and ID selectors match ASCII case-insensitively.
    pub quirks_mode: QuirksMode,
    /// Hover, active and focus, as the session last set them.
    pub states: ElementStates,
}

/// Simple tests and structural pseudo-class sibling visits, including nested selectors.
pub const MAX_SELECTOR_STEPS: usize = 1 << 16;
/// All selectors, rules and elements in one styling pass share this allowance.
///
/// It stands for about 2 s of matching on one core at the most. Measured in December 2026 on a
/// desktop PC with a release build, on 32,690 elements: sheets made to be slow reach it after 0.2 s
/// (`:nth-child(of)`), 1.3 s (long chains of `~` and of descendants) and 2 s (`:has()`), besides
/// 0.26 s that styling the page takes without them. With 300 ordinary rules that page takes 1.5
/// million steps, and one of ten times its size 15.3 million.
pub const MAX_CASCADE_STEPS: usize = 1 << 24;

/// Whether the selector matches the element (its pseudo-element, if it has one, aside).
/// An incomplete search at [`MAX_SELECTOR_STEPS`] does not match.
pub fn matches<E: Element>(selector: &Selector, element: E, cx: &MatchingContext) -> bool {
    let mut left = MAX_SELECTOR_STEPS;
    search(selector, element, &mut MatchState::new(cx.clone()), &mut left).unwrap_or(false)
}

const MAX_LANG_RANGES: usize = 64;

// Shared by nested selectors and all rules in a styling pass. A node's
// language attribute is immutable for the lifetime of the pass.
pub(crate) struct MatchState {
    pub(crate) shadow_host: Option<usize>,
    /// The search is for the host of a part whose names have been compared.
    pub(crate) part: bool,
    context: MatchingContext,
    languages: std::collections::HashMap<usize, LanguageSource>,
    document_language: Option<LanguageSource>,
}

impl MatchState {
    /// Whether a selector with `::part()` matches a part with these names, sorted, of `host`.
    pub(crate) fn match_part(
        &mut self,
        selector: &Selector,
        part: DomElement<'_>,
        host: NodeId,
        names: &[&str],
        left: &mut usize,
    ) -> Option<bool> {
        let Some((wanted, classes)) = selector.part() else {
            return Some(false);
        };
        charge(left, 1 + wanted.len())?;
        if !wanted.iter().all(|name| names.binary_search(&name.as_str()).is_ok()) {
            return Some(false);
        }
        for class in &classes.compounds[0] {
            charge(left, 1)?;
            if matches!(class, SimpleSelector::PseudoClass(class) if class.asks_the_tree())
                || !matches_simple(class, part, self, left)?
            {
                return Some(false);
            }
        }
        self.part = true;
        let found = search(selector, DomElement { node: host, ..part }, self, left);
        self.part = false;
        found
    }

    pub(crate) fn context(&self) -> &MatchingContext {
        &self.context
    }
}

enum LanguageSource {
    Missing,
    Declared(Option<LanguageTag>),
    // Preserve an incomplete match through :not(), without paying again.
    Exhausted,
}

impl LanguageSource {
    fn validate(tag: &str, left: &mut usize) -> Option<Self> {
        // Only an intrinsically oversized tag can poison future searches.
        if tag.len().div_ceil(8) > MAX_SELECTOR_STEPS {
            *left = 0;
            return Some(Self::Exhausted);
        }
        LanguageTag::validate(tag, left).map(Self::Declared)
    }

    fn lookup(e: impl Element, left: &mut usize) -> Option<Self> {
        let mut source = Some(Self::Missing);
        if !e.any_attr(Some(&Namespace::Xml), "lang", |tag| {
            source = Self::validate(tag, left);
            true
        }) && e.namespace() == Namespace::Html
            && let Some(tag) = e.attr("lang")
        {
            source = Self::validate(tag, left);
        }
        source
    }

    fn matches(&self, ranges: &[String], left: &mut usize) -> Option<bool> {
        match self {
            Self::Declared(tag) => LanguageTag::matches(tag.as_ref(), ranges, left),
            Self::Exhausted => None,
            Self::Missing => Some(false),
        }
    }
}

struct LanguageTag {
    canonical: String,
    subtags: usize,
}

impl LanguageTag {
    fn validate(tag: &str, left: &mut usize) -> Option<Option<Self>> {
        // Bound even an invalid, arbitrarily long first subtag.
        charge(left, tag.len().div_ceil(8))?;
        let mut subtags = 0;
        if !tag.is_empty() {
            for part in tag.split('-') {
                if part.is_empty() || part.len() > 8 || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Some(None);
                }
                subtags += 1;
            }
        }
        Some(Some(Self {
            canonical: tag.to_ascii_lowercase(),
            subtags: subtags.max(1),
        }))
    }

    fn matches(tag: Option<&Self>, ranges: &[String], left: &mut usize) -> Option<bool> {
        let Some(tag) = tag else { return Some(false) };
        for range in ranges {
            charge(left, tag.subtags + range.len().div_ceil(8))?;
            if language_matches(range, &tag.canonical) {
                return Some(true);
            }
        }
        Some(false)
    }
}

impl MatchState {
    pub(crate) fn new(context: MatchingContext) -> Self {
        Self {
            shadow_host: None,
            part: false,
            context,
            languages: Default::default(),
            document_language: None,
        }
    }
}

/// Something an element must have for a selector to match it, the least telling kind first.
/// Names that may be compared without case are in lower case.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum RuleKey<'a> {
    Type(Cow<'a, str>),
    Attribute(Cow<'a, str>),
    Class(Cow<'a, str>),
    Id(Cow<'a, str>),
}

impl RuleKey<'_> {
    fn rank(&self) -> u8 {
        match self {
            Self::Type(_) => 0,
            Self::Attribute(_) => 1,
            Self::Class(_) => 2,
            Self::Id(_) => 3,
        }
    }
}

fn lower_case(name: &str) -> Cow<'_, str> {
    if name.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(name.to_ascii_lowercase())
    } else {
        Cow::Borrowed(name)
    }
}

/// Keys of which an element has at least one if the compound matches it: those of the simple
/// selector that says most. `None` if the compound may match an element without any.
fn compound_keys(compound: &[SimpleSelector], quirks: bool) -> Option<Vec<RuleKey<'_>>> {
    let mut best = None;
    let mut best_worth = None;
    for simple in compound {
        let types = |names: &[&'static str]| names.iter().map(|n| RuleKey::Type(Cow::Borrowed(*n))).collect();
        let keys: Vec<RuleKey<'_>> = match simple {
            SimpleSelector::Id(id) if quirks => vec![RuleKey::Id(lower_case(id))],
            SimpleSelector::Id(id) => vec![RuleKey::Id(Cow::Borrowed(id))],
            SimpleSelector::Class(class) if quirks => vec![RuleKey::Class(lower_case(class))],
            SimpleSelector::Class(class) => vec![RuleKey::Class(Cow::Borrowed(class))],
            SimpleSelector::Attribute { name, .. } => vec![RuleKey::Attribute(lower_case(name))],
            SimpleSelector::Type(name) => vec![RuleKey::Type(lower_case(name))],
            SimpleSelector::PseudoClass(class) => match class {
                PseudoClass::Is(list) | PseudoClass::Where(list) => {
                    let each = list.iter().map(|s| compound_keys(s.compounds.first()?, quirks));
                    match each.collect::<Option<Vec<_>>>() {
                        Some(keys) => keys.concat(),
                        None => continue,
                    }
                }
                PseudoClass::Heading(_) => types(&["h1", "h2", "h3", "h4", "h5", "h6"]),
                PseudoClass::Link | PseudoClass::AnyLink => types(&["a", "area"]),
                // They match no element.
                PseudoClass::Visited | PseudoClass::PopoverOpen => Vec::new(),
                _ => continue,
            },
            _ => continue,
        };
        if keys.len() > MAX_KEYS {
            continue;
        }
        // A list is worth no more than its weakest key.
        let weakest = keys.iter().map(RuleKey::rank).min().unwrap_or(u8::MAX);
        let worth = Some((weakest, Reverse(keys.len())));
        if worth > best_worth {
            best = Some(keys);
            best_worth = worth;
        }
    }
    best
}

/// The keys an element has, each once, however often it repeats a class.
fn element_keys(element: &lhtml_dom::Element, quirks: bool) -> Vec<RuleKey<'_>> {
    let name = |name| {
        if quirks { lower_case(name) } else { Cow::Borrowed(name) }
    };
    let mut keys = vec![RuleKey::Type(lower_case(&element.name.local))];
    keys.extend(element.id().map(|id| RuleKey::Id(name(id))));
    keys.extend(element.classes().map(|class| RuleKey::Class(name(class))));
    let attributes = element.attrs.iter().map(|a| lower_case(&a.name.local));
    keys.extend(attributes.map(RuleKey::Attribute));
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// The keys of an element's ancestors, a bit for each. Two keys may share a bit, so it tells only
/// which keys no ancestor has. Bit 0 is always set.
#[derive(Clone, Copy)]
struct KeySet([u64; Self::BITS / 64]);

impl KeySet {
    const BITS: usize = 1024;

    /// The same in every run, so that a page always takes the same steps.
    fn bit(key: &RuleKey<'_>) -> u16 {
        let hash = BuildHasherDefault::<DefaultHasher>::default().hash_one(key);
        1 + (hash % (Self::BITS as u64 - 1)) as u16
    }

    fn has(&self, bit: u16) -> bool {
        self.0[usize::from(bit / 64)] >> (bit % 64) & 1 != 0
    }

    fn insert(&mut self, bit: u16) {
        self.0[usize::from(bit / 64)] |= 1 << (bit % 64);
    }
}

/// The ancestors of the element that a styling pass is at, the hosts of its shadow trees among
/// them, each with the keys that it and those above it have.
#[derive(Default)]
struct Ancestors {
    open: Vec<(NodeId, KeySet)>,
    /// The element before, which is the parent of the next one or has no children.
    last: Option<NodeId>,
}

impl Ancestors {
    /// Goes on to the next element in tree order. From any other place it starts anew.
    fn enter(&mut self, element: DomElement<'_>, quirks: bool) {
        let above = |e: DomElement<'_>| e.parent_element().or_else(|| e.shadow_parent()).map(|e| e.node);
        let at = |node| DomElement { node, ..element };
        let parent = above(element);
        let mut missing = Vec::new();
        if parent.is_some() && parent == self.last {
            missing.extend(parent);
        } else {
            while self.open.last().is_some_and(|(node, _)| Some(*node) != parent) {
                self.open.pop();
            }
            if self.open.is_empty() {
                missing.extend(std::iter::successors(parent, |&node| above(at(node))));
            }
        }
        for node in missing.into_iter().rev() {
            let mut keys = self.keys();
            for key in element_keys(at(node).element(), quirks) {
                keys.insert(KeySet::bit(&key));
            }
            self.open.push((node, keys));
        }
        self.last = Some(element.node);
    }

    fn keys(&self) -> KeySet {
        self.open.last().map_or_else(
            || {
                let mut none = KeySet([0; KeySet::BITS / 64]);
                none.insert(0);
                none
            },
            |(_, keys)| *keys,
        )
    }
}

/// A selector of a [`RuleIndex`].
struct IndexedSelector {
    /// Its rule in the sheet.
    rule: usize,
    /// Its place in the rule's list.
    place: usize,
    ancestors: AncestorBits,
}

/// Bits of the [`KeySet`] of an element's ancestors: without one of each group a selector cannot
/// match the element. Of a fixed size, as it is read more often than the selector.
type AncestorBits = [[u16; 6]; 3];

/// Selectors by their number in the index, for each sheet that has any here.
#[derive(Default)]
struct Bucket(Vec<(usize, Vec<usize>)>);

impl Bucket {
    /// Sheets and numbers come in order.
    fn push(&mut self, sheet: usize, number: usize) {
        match self.0.last_mut() {
            // `:is(.a, .a)` asks for the same thing twice.
            Some((last, numbers)) if *last == sheet => {
                if numbers.last() != Some(&number) {
                    numbers.push(number);
                }
            }
            _ => self.0.push((sheet, vec![number])),
        }
    }
}

/// The selectors of all rules, sorted by what they ask of the element, so that each element is
/// tried only against those that can match it. A sheet that many trees use is in it once.
pub(crate) struct RuleIndex<'a> {
    quirks: bool,
    selectors: Vec<IndexedSelector>,
    ancestors: Ancestors,
    keyed: HashMap<RuleKey<'a>, Bucket>,
    /// Selectors with `::part()`. What stands before it is asked of the host.
    parts: Bucket,
    /// Selectors without a key.
    others: Bucket,
    /// For each use of a sheet, its first rule in all the rules, and the sheet.
    uses: Vec<(usize, usize)>,
    /// For each sheet, the first rules of its uses that reach the element at hand.
    reached: Vec<Vec<usize>>,
}

impl<'a> RuleIndex<'a> {
    /// `uses` says where in `rules` the rules of each use of a sheet begin.
    pub(crate) fn new(rules: &[&'a [Selector]], uses: &[usize], quirks: bool) -> Self {
        let mut index = Self {
            quirks,
            selectors: Vec::new(),
            ancestors: Ancestors::default(),
            keyed: HashMap::new(),
            parts: Bucket::default(),
            others: Bucket::default(),
            uses: Vec::new(),
            reached: Vec::new(),
        };
        // A sheet is told by where its selectors are.
        let mut known: HashMap<*const [Selector], (usize, &[&[Selector]])> = HashMap::new();
        for (i, &start) in uses.iter().enumerate() {
            let own = &rules[start..uses.get(i + 1).copied().unwrap_or(rules.len())];
            let Some(&first) = own.first() else { continue };
            let known = known.entry(std::ptr::from_ref(first)).or_insert((usize::MAX, &[]));
            if known.1.len() != own.len() || !known.1.iter().zip(own).all(|(a, b)| std::ptr::eq(*a, *b)) {
                *known = (index.reached.len(), own);
                index.add_sheet(own);
            }
            index.uses.push((start, known.0));
        }
        index
    }

    fn add_sheet(&mut self, rules: &[&'a [Selector]]) {
        let sheet = self.reached.len();
        self.reached.push(Vec::new());
        for (rule, list) in rules.iter().enumerate() {
            for (place, selector) in list.iter().enumerate() {
                let number = self.selectors.len();
                self.selectors.push(IndexedSelector {
                    rule,
                    place,
                    ancestors: self.ancestor_bits(selector),
                });
                if selector.part().is_some() {
                    self.parts.push(sheet, number);
                    continue;
                }
                // The compound with `::slotted()` is asked of the slot, its argument of the element.
                let subject = selector.slotted_argument().unwrap_or(selector);
                let keys = subject.compounds.first().and_then(|c| compound_keys(c, self.quirks));
                let Some(keys) = keys else {
                    self.others.push(sheet, number);
                    continue;
                };
                for key in keys {
                    self.keyed.entry(key).or_default().push(sheet, number);
                }
            }
        }
    }

    /// The bits of the nearest ancestors that the selector names by few keys.
    fn ancestor_bits(&self, selector: &Selector) -> AncestorBits {
        let mut bits = AncestorBits::default();
        let most = bits[0].len();
        // The ancestors of a slot are not those of the element in it.
        if selector.slotted_argument().is_some() {
            return bits;
        }
        // A sibling is no ancestor, but what is above a sibling is above the element too.
        let above = selector.combinators.iter().zip(&selector.compounds[1..]);
        let keys = above
            .filter(|(via, _)| matches!(via, Combinator::Child | Combinator::Descendant))
            .filter_map(|(_, compound)| compound_keys(compound, self.quirks))
            .filter(|keys| (1..=most).contains(&keys.len()));
        for (group, keys) in bits.iter_mut().zip(keys) {
            // What is left over repeats the first.
            *group = std::array::from_fn(|i| KeySet::bit(keys.get(i).unwrap_or(&keys[0])));
        }
        bits
    }

    /// Puts the selectors that can match the element into `found`, in the order of the rules: the
    /// rule and the place in its list. `reaches` tells of the first rule of a sheet's use whether
    /// that use is for the element. Returns the steps that looking through the buckets counts for.
    pub(crate) fn find(
        &mut self,
        element: DomElement<'_>,
        is_part: bool,
        reaches: impl Fn(usize) -> bool,
        found: &mut Vec<(usize, usize)>,
    ) -> usize {
        self.ancestors.enter(element, self.quirks);
        let above = self.ancestors.keys();
        self.reached.iter_mut().for_each(Vec::clear);
        for &(start, sheet) in self.uses.iter().filter(|used| reaches(used.0)) {
            self.reached[sheet].push(start);
        }
        let keys = element_keys(element.element(), self.quirks);
        let keyed = keys.iter().filter_map(|key| self.keyed.get(key));
        let mut looked_at = self.uses.len();
        found.clear();
        for (sheet, numbers) in std::iter::once(&self.others)
            .chain(is_part.then_some(&self.parts))
            .chain(keyed)
            .flat_map(|bucket| &bucket.0)
        {
            let starts = &self.reached[*sheet];
            looked_at += 1 + numbers.len() * starts.len();
            if starts.is_empty() {
                continue;
            }
            for selector in numbers.iter().map(|&number| &self.selectors[number]) {
                let mut groups = selector.ancestors.iter();
                if groups.all(|group| group.iter().any(|&bit| above.has(bit))) {
                    found.extend(starts.iter().map(|start| (start + selector.rule, selector.place)));
                }
            }
        }
        found.sort();
        found.dedup();
        looked_at / LOOKS_PER_STEP
    }
}

/// One sheet's rules, sorted as the cascade sorts them, for a caller that matches on its own.
pub struct SelectorIndex<'a>(RuleIndex<'a>);

impl<'a> SelectorIndex<'a> {
    /// `rules` are the selector lists of the rules in their order.
    pub fn new(rules: &[&'a [Selector]], quirks: bool) -> Self {
        Self(RuleIndex::new(rules, &[0], quirks))
    }

    /// Puts the selectors that can match the element into `found`, in the order of the rules: the
    /// rule and the place in its list. Elements asked for in tree order take the least time.
    pub fn candidates(&mut self, element: DomElement<'_>, found: &mut Vec<(usize, usize)>) {
        self.0.find(element, false, |_| true, found);
    }
}

/// So many selectors looked at in a bucket take about the time of one step.
const LOOKS_PER_STEP: usize = 8;
/// A selector is in no more buckets than this, as an element that has all the keys comes upon it
/// in each. With a longer list every element is tried.
const MAX_KEYS: usize = 64;

fn charge(left: &mut usize, cost: usize) -> Option<()> {
    if cost > *left {
        *left = 0;
        return None;
    }
    *left -= cost;
    Some(())
}

// A disallowed selector on a featureless host must stay disallowed under
// negation. Exhausting the search budget remains a separate outcome (None).
#[derive(PartialEq)]
enum HostMatch {
    Disallowed,
    Allowed(bool),
}

fn match_host<E: Element>(
    compound: &[SimpleSelector],
    host: E,
    cx: &mut MatchState,
    left: &mut usize,
) -> Option<HostMatch> {
    use HostMatch::*;
    use PseudoClass::*;
    let mut qualified = false;
    let mut matched = true;
    for simple in compound {
        charge(left, 1)?;
        match simple {
            SimpleSelector::PseudoClass(Host(arg)) => {
                qualified = true;
                if let Some(arg) = arg {
                    // :host() tests its argument against the ordinary host.
                    let scope = cx.shadow_host.take();
                    let result = search(arg, host, cx, left);
                    cx.shadow_host = scope;
                    matched &= result?;
                }
            }
            SimpleSelector::PseudoClass(class @ (Is(list) | Where(list) | Not(list))) => {
                let mut valid = false;
                let mut any = false;
                for selector in list {
                    if let Allowed(hit) = match_host(&selector.compounds[0], host, cx, left)? {
                        valid = true;
                        if hit && selector.combinators.is_empty() {
                            any = true;
                            break;
                        }
                    }
                }
                if !valid {
                    return Some(Disallowed);
                }
                qualified = true;
                matched &= any != matches!(class, Not(_));
            }
            SimpleSelector::PseudoClass(Has(_)) => matched &= matches_simple(simple, host, cx, left)?,
            SimpleSelector::PseudoElement(_) => {}
            SimpleSelector::Part(..) => matched &= cx.part,
            _ => return Some(Disallowed),
        }
    }
    Some(if qualified { Allowed(matched) } else { Disallowed })
}

/// None means the search was incomplete. In particular, :not() cannot turn
/// an incomplete search into a successful match.
pub(crate) fn search<E: Element>(
    selector: &Selector,
    element: E,
    cx: &mut MatchState,
    left: &mut usize,
) -> Option<bool> {
    let scope = cx.shadow_host;
    let is_host = |e: E| scope.is_some() && e.matching_key() == scope;
    let mut compound_matches = |i: usize, e: E| {
        if is_host(e) {
            return Some(match_host(&selector.compounds[i], e, cx, left)? == HostMatch::Allowed(true));
        }
        // A step for the compound pays for its first test, and what needs no look at the element
        // is no test.
        *left = left.checked_sub(1)?;
        let mut paid = true;
        for simple in &selector.compounds[i] {
            let free = matches!(
                simple,
                SimpleSelector::Universal | SimpleSelector::Namespace(_) | SimpleSelector::PseudoElement(_)
            );
            if !free && !std::mem::take(&mut paid) {
                *left = left.checked_sub(1)?;
            }
            if !matches_simple(simple, e, cx, left)? {
                return Some(false);
            }
        }
        Some(true)
    };
    // The common case needs neither a work list nor a memo table.
    if !compound_matches(0, element)? {
        return Some(false);
    }
    let Some(&first) = selector.combinators.first() else {
        return Some(true);
    };
    let step = |e: E, via| {
        if is_host(e) {
            return None;
        }
        match via {
            Combinator::Child | Combinator::Descendant => e
                .parent_element()
                .or_else(|| scope.and_then(|_| e.shadow_parent().filter(|&p| is_host(p)))),
            Combinator::NextSibling | Combinator::SubsequentSibling => e.prev_sibling_element(),
        }
    };
    let mut pending = Vec::new();
    let mut seen = HashSet::new();
    if let Some(e) = step(element, first) {
        pending.push((1, e));
    }
    while let Some((i, e)) = pending.pop() {
        if let Some(key) = e.matching_key()
            && !seen.insert((i, key))
        {
            continue;
        }
        // A state has at most two edges. Advancing one candidate at a time
        // memoizes the rest of a descendant / sibling scan as well.
        let via = selector.combinators[i - 1];
        if matches!(via, Combinator::Descendant | Combinator::SubsequentSibling)
            && let Some(next) = step(e, via)
        {
            pending.push((i, next));
        }
        if !compound_matches(i, e)? {
            continue;
        }
        let Some(&via) = selector.combinators.get(i) else {
            return Some(true);
        };
        if let Some(next) = step(e, via) {
            pending.push((i + 1, next));
        }
    }
    Some(false)
}

fn matches_simple<E: Element>(
    simple: &SimpleSelector,
    element: E,
    cx: &mut MatchState,
    left: &mut usize,
) -> Option<bool> {
    let case_sensitive = cx.context.quirks_mode != QuirksMode::Quirks;
    // A step pays for a short value. Of long ones all bytes may have to be read.
    let mut read = 0;
    let matched = match simple {
        SimpleSelector::Namespace(ns) => ns.as_ref().is_none_or(|n| *n == element.namespace()),
        SimpleSelector::Universal | SimpleSelector::PseudoElement(_) => true,
        SimpleSelector::Part(..) => cx.part,
        // The cascade checked the argument before searching from the assigned slot.
        SimpleSelector::Slotted(_) => cx.shadow_host.is_some() && element.local_name() == "slot",
        SimpleSelector::Type(name) => {
            if element.is_html_document() && element.namespace() == Namespace::Html {
                element.local_name().eq_ignore_ascii_case(name)
            } else {
                element.local_name() == name
            }
        }
        SimpleSelector::Id(id) => element.id().is_some_and(|e| {
            if case_sensitive {
                e == id
            } else {
                e.eq_ignore_ascii_case(id)
            }
        }),
        SimpleSelector::Class(class) => {
            read = element.attr("class").map_or(0, str::len);
            element.has_class(class, case_sensitive)
        }
        SimpleSelector::Attribute {
            name,
            op,
            value,
            namespace,
            case_insensitive,
        } => element.any_attr(namespace.as_ref(), name, |actual| {
            if *op == AttrOperator::Exists {
                return true;
            }
            read += actual.len();
            let (actual, value) = if case_insensitive.unwrap_or_else(|| {
                element.is_html_document()
                    && element.namespace() == Namespace::Html
                    && matches!(
                        name.to_ascii_lowercase().as_str(),
                        "accept"
                            | "accept-charset"
                            | "align"
                            | "alink"
                            | "axis"
                            | "bgcolor"
                            | "charset"
                            | "checked"
                            | "clear"
                            | "codetype"
                            | "color"
                            | "compact"
                            | "declare"
                            | "defer"
                            | "dir"
                            | "direction"
                            | "disabled"
                            | "enctype"
                            | "face"
                            | "frame"
                            | "hreflang"
                            | "http-equiv"
                            | "lang"
                            | "language"
                            | "link"
                            | "media"
                            | "method"
                            | "multiple"
                            | "nohref"
                            | "noresize"
                            | "noshade"
                            | "nowrap"
                            | "readonly"
                            | "rel"
                            | "rev"
                            | "rules"
                            | "scope"
                            | "scrolling"
                            | "selected"
                            | "shape"
                            | "target"
                            | "text"
                            | "type"
                            | "valign"
                            | "valuetype"
                            | "vlink"
                    )
            }) {
                (lower_case(actual), lower_case(value))
            } else {
                (Cow::Borrowed(actual), Cow::Borrowed(value.as_str()))
            };
            let (actual, value) = (&*actual, &*value);
            match op {
                AttrOperator::Exists => true,
                AttrOperator::Equals => actual == value,
                AttrOperator::Includes => actual.split_ascii_whitespace().any(|w| w == value),
                AttrOperator::DashMatch => actual
                    .strip_prefix(value)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
                AttrOperator::Prefix => !value.is_empty() && actual.starts_with(value),
                AttrOperator::Suffix => !value.is_empty() && actual.ends_with(value),
                AttrOperator::Substring => !value.is_empty() && actual.contains(value),
            }
        }),
        SimpleSelector::PseudoClass(class) => matches_pseudo_class(class, element, cx, left)?,
    };
    charge(left, read / BYTES_PER_STEP)?;
    Some(matched)
}

/// So many bytes of an attribute's value are read in about the time of one step.
const BYTES_PER_STEP: usize = 256;

// RFC 4647 extended filtering. A singleton starts an extension and cannot be skipped.
fn language_matches(range: &str, tag: &str) -> bool {
    if tag.is_empty() || range.is_empty() {
        return tag == range;
    }
    let mut tags = tag.split('-');
    let mut ranges = range.split('-');
    let first = ranges.next().unwrap();
    let primary = tags.next().unwrap();
    if first != "*" && first != primary {
        return false;
    }
    for part in ranges.filter(|p| *p != "*") {
        loop {
            let Some(t) = tags.next() else { return false };
            if part == t {
                break;
            }
            if t.len() == 1 {
                return false;
            }
        }
    }
    true
}

// Walk relative selectors forward from their anchor. Queue one sibling at
// a time so the shared step allowance also bounds the pending work.
fn relative_match<E: Element>(
    anchor: E,
    via: Combinator,
    s: &Selector,
    cx: &mut MatchState,
    left: &mut usize,
) -> Option<bool> {
    use Combinator::*;
    let advance = |e: E, via| match via {
        Child | Descendant => e.first_child_element(),
        NextSibling | SubsequentSibling => e.next_sibling_element(),
    };
    let first = if cx.shadow_host.is_some() && anchor.matching_key() == cx.shadow_host {
        match via {
            Child | Descendant => anchor.first_shadow_child(),
            NextSibling | SubsequentSibling => None,
        }
    } else {
        advance(anchor, via)
    };
    let Some(first) = first else {
        return Some(false);
    };
    let mut stack = vec![(first, via, s.compounds.len() - 1)];
    let mut seen = HashSet::new();
    'scan: while let Some((e, via, i)) = stack.pop() {
        // Different prefixes can reach the same descendant or following
        // sibling. The rest of that scan depends only on the compound and node.
        if i < s.combinators.len()
            && matches!(via, Descendant | SubsequentSibling)
            && let Some(key) = e.matching_key()
            && !seen.insert((i, key))
        {
            continue;
        }
        if via != NextSibling
            && let Some(next) = e.next_sibling_element()
        {
            stack.push((next, via, i))
        }
        if via == Descendant
            && let Some(child) = e.first_child_element()
        {
            stack.push((child, via, i))
        }
        for simple in &s.compounds[i] {
            *left = left.checked_sub(1)?;
            if !matches_simple(simple, e, cx, left)? {
                continue 'scan;
            }
        }
        if i == 0 {
            return Some(true);
        }
        let next = s.combinators[i - 1];
        if let Some(candidate) = advance(e, next) {
            stack.push((candidate, next, i - 1))
        }
    }
    Some(false)
}
fn matches_pseudo_class<E: Element>(
    class: &PseudoClass,
    element: E,
    cx: &mut MatchState,
    left: &mut usize,
) -> Option<bool> {
    let same_type = |e: &E| e.local_name() == element.local_name() && e.namespace() == element.namespace();
    let count_before = |filter: &dyn Fn(&E) -> bool, left: &mut usize| {
        let mut n: i32 = 0;
        let mut s = element.prev_sibling_element();
        while let Some(e) = s {
            *left = left.checked_sub(1)?;
            if filter(&e) {
                n += 1;
            }
            s = e.prev_sibling_element();
        }
        Some(n)
    };
    let none_after = |filter: &dyn Fn(&E) -> bool, left: &mut usize| {
        let mut s = element.next_sibling_element();
        while let Some(e) = s {
            *left = left.checked_sub(1)?;
            if filter(&e) {
                return Some(false);
            }
            s = e.next_sibling_element();
        }
        Some(true)
    };
    Some(match class {
        PseudoClass::Root => element.is_root(),
        PseudoClass::Host(_) => false,
        PseudoClass::Empty => element.is_empty(),
        PseudoClass::FirstChild => element.prev_sibling_element().is_none(),
        PseudoClass::LastChild => element.next_sibling_element().is_none(),
        PseudoClass::OnlyChild => element.prev_sibling_element().is_none() && element.next_sibling_element().is_none(),
        PseudoClass::FirstOfType => count_before(&same_type, left)? == 0,
        PseudoClass::LastOfType => none_after(&same_type, left)?,
        PseudoClass::OnlyOfType => count_before(&same_type, left)? == 0 && none_after(&same_type, left)?,
        PseudoClass::Nth {
            a,
            b,
            reverse,
            of_type,
            filter,
        } => {
            let mut accepts = |e: E, left: &mut usize| {
                if *of_type {
                    return Some(same_type(&e));
                }
                for s in filter {
                    if search(s, e, cx, left)? {
                        return Some(true);
                    }
                }
                Some(filter.is_empty())
            };
            if !accepts(element, left)? {
                return Some(false);
            }
            let mut index = 1i64;
            let mut e = element;
            while let Some(next) = if *reverse {
                e.next_sibling_element()
            } else {
                e.prev_sibling_element()
            } {
                *left = left.checked_sub(1)?;
                index += i64::from(accepts(next, left)?);
                // For non-positive A, B is the largest possible index.
                if *a <= 0 && index > i64::from(*b) {
                    return Some(false);
                }
                e = next;
            }
            let delta = index - i64::from(*b);
            let a = i64::from(*a);
            delta == 0 || (a != 0 && delta % a == 0 && delta / a >= 0)
        }
        PseudoClass::Has(list) => {
            for (via, s) in list {
                if relative_match(element, *via, s, cx, left)? {
                    return Some(true);
                }
            }
            false
        }
        PseudoClass::Lang(ranges) => {
            let mut current = Some(element);
            while let Some(e) = current {
                *left = left.checked_sub(1)?;
                // Index both hits and misses once per node per style pass.
                let uncached;
                let source = if let Some(key) = e.matching_key() {
                    match cx.languages.entry(key) {
                        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert(LanguageSource::lookup(e, left)?)
                        }
                    }
                } else {
                    uncached = LanguageSource::lookup(e, left)?;
                    &uncached
                };
                if !matches!(source, LanguageSource::Missing) {
                    return source.matches(ranges, left);
                }
                current = e.parent_element();
            }
            if cx.document_language.is_none() {
                let tag = element.document_language(left)?;
                cx.document_language = Some(LanguageSource::validate(tag, left)?);
            }
            cx.document_language.as_ref()?.matches(ranges, left)?
        }
        PseudoClass::Dir(rtl) => {
            let mut current = Some(element);
            while let Some(e) = current {
                *left = left.checked_sub(1)?;
                if e.namespace() == Namespace::Html
                    && let Some(d) = e.attr("dir")
                    && (d.eq_ignore_ascii_case("rtl") || d.eq_ignore_ascii_case("ltr"))
                {
                    return Some(*rtl == d.eq_ignore_ascii_case("rtl"));
                }
                if e.namespace() == Namespace::Html
                    && (e.attr("dir").is_some_and(|s| s.eq_ignore_ascii_case("auto")) || e.local_name() == "bdi")
                {
                    return Some(*rtl == e.auto_rtl(left)?);
                }
                if e.namespace() == Namespace::Html
                    && e.local_name() == "input"
                    && e.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("tel"))
                {
                    return Some(!rtl);
                }
                current = e.parent_element();
            }
            !rtl
        }
        PseudoClass::Required(required) => {
            element.namespace() == Namespace::Html
                && match element.local_name() {
                    "textarea" | "select" => true,
                    "input" => !element.attr("type").is_some_and(|kind| {
                        ["hidden", "range", "color", "button", "image", "reset", "submit"]
                            .iter()
                            .any(|t| kind.eq_ignore_ascii_case(t))
                    }),
                    _ => false,
                }
                && element.attr("required").is_some() == *required
        }
        PseudoClass::Open => element.is_open(),
        PseudoClass::Heading(levels) => heading_matches(element, *levels, left)?,
        PseudoClass::Link | PseudoClass::AnyLink => element.is_link(),
        PseudoClass::Visited | PseudoClass::PopoverOpen => false,
        PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
            let negate = matches!(class, PseudoClass::Not(_));
            for selector in list {
                if search(selector, element, cx, left)? {
                    return Some(!negate);
                }
            }
            negate
        }
        state => element.has_state(state, &cx.context.states),
    })
}
