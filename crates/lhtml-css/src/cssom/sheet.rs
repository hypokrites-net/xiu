//! Style sheets that can be changed (CSSOM §6): the rules of a sheet as a host's script sees
//! them, and the text of the sheet as it is now.
//!
//! What was not changed stays as its author said it, so a sheet's text means the same as before
//! also where the renderer knows more than this module.

use lhtml_dom::QuirksMode;

use super::block::{Block, Context};
use super::{media, selector};
use crate::selectors::{Namespaces, parse_namespaced, trim};
use crate::serialize::{write_ident, write_string, write_values};
use crate::stylesheet::{
    address, declared_namespace, keyframe_name, namespace, nest_selector, parse_keyframe_selectors,
};
use crate::syntax::{
    AtRule, BlockItem, BlockKind, ComponentValue, Declaration, QualifiedRule, Rule, Token, block_contents,
    declarations, parse_component_values, parse_stylesheet, rules,
};

/// A rule of a [`Sheet`]. It stays valid after the rule was deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RuleId(u32);

impl RuleId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuleKind {
    Style,
    Media,
    Supports,
    Container,
    LayerBlock,
    LayerStatement,
    Import,
    Namespace,
    FontFace,
    Keyframes,
    Keyframe,
    Page,
    /// Declarations after a rule nested in a style rule.
    NestedDeclarations,
    /// A rule known by its text only.
    Other,
}

impl RuleKind {
    /// Whether it has rules in it that can be inserted and deleted by their place.
    pub fn is_group(self) -> bool {
        use RuleKind::*;
        matches!(self, Style | Media | Supports | Container | LayerBlock)
    }

    /// What `@import` and `@namespace` may come after.
    fn leads(self) -> bool {
        matches!(self, RuleKind::Import | RuleKind::Namespace | RuleKind::LayerStatement)
    }
}

/// Why a sheet was not changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetError {
    Syntax,
    /// The place is past the end.
    Index,
    /// The rule cannot stand there.
    Hierarchy,
    /// `@namespace` cannot come or go once other rules are there.
    State,
}

#[derive(Clone, Debug)]
struct Entry {
    kind: RuleKind,
    parent: Option<RuleId>,
    attached: bool,
    /// The at-rule's name, as it was said.
    at: Option<String>,
    prelude: Vec<ComponentValue>,
    /// What stands before the block, in its one form: a selector list, a condition, a name.
    head: String,
    block: Option<Block>,
    /// The declarations, or all of the block of a rule known by its text only, as its author
    /// said them. Nothing once they were changed.
    said: Option<String>,
    children: Vec<RuleId>,
}

/// What an `@import` says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Import {
    pub href: String,
    /// The layer's name, empty for one without.
    pub layer: Option<String>,
    pub supports: Option<String>,
    pub media: Vec<String>,
}

/// A style sheet that can be read and changed rule by rule.
#[derive(Clone, Debug)]
pub struct Sheet {
    entries: Vec<Entry>,
    top: Vec<RuleId>,
    quirks: QuirksMode,
    names: Namespaces,
}

fn raw(values: &[ComponentValue]) -> String {
    let mut out = String::new();
    write_values(&mut out, values, true);
    out
}

fn plain(values: &[ComponentValue]) -> String {
    let mut out = String::new();
    write_values(&mut out, trim(values), false);
    out
}

fn raw_declarations(items: &[Declaration]) -> String {
    let mut out = String::new();
    for Declaration { name, value, important } in items {
        write_ident(&mut out, name);
        out.push(':');
        write_values(&mut out, value, true);
        out.push_str(if *important { "!important;" } else { ";" });
    }
    out
}

/// The only rule in the text.
fn one_rule(css: &str) -> Option<Rule> {
    let values = parse_component_values(css);
    let values = trim(&values);
    let at = matches!(values.first()?.token(), Some(Token::AtKeyword(_)));
    let ends = |v: &ComponentValue| {
        let semicolon = v.token() == Some(&Token::Semicolon);
        let brace = matches!(
            v,
            ComponentValue::Block {
                kind: BlockKind::Brace,
                ..
            }
        );
        brace || at && semicolon
    };
    match values.iter().position(ends) {
        Some(end) if end + 1 == values.len() => {}
        None if at => {}
        _ => return None,
    }
    rules(values, false).pop()
}

impl Sheet {
    pub fn parse(css: &str, quirks: QuirksMode) -> Sheet {
        let mut sheet = Sheet {
            entries: Vec::new(),
            top: Vec::new(),
            quirks,
            names: Namespaces::new(),
        };
        for rule in parse_stylesheet(css) {
            let Some(id) = sheet.read(&rule, None) else { continue };
            let kind = sheet.kind(id);
            let after = sheet.top.iter().map(|&id| sheet.kind(id));
            let late = match kind {
                RuleKind::Import => !{ after }.all(|kind| matches!(kind, RuleKind::Import | RuleKind::LayerStatement)),
                RuleKind::Namespace => !{ after }.all(RuleKind::leads),
                _ => false,
            };
            if late {
                continue;
            }
            sheet.attach(id, None);
            sheet.top.push(id);
            if kind == RuleKind::Namespace {
                sheet.find_names();
            }
        }
        sheet
    }

    fn entry(&self, id: RuleId) -> &Entry {
        &self.entries[id.index()]
    }

    fn entry_mut(&mut self, id: RuleId) -> &mut Entry {
        &mut self.entries[id.index()]
    }

    fn find_names(&mut self) {
        let mut names = Namespaces::new();
        for &id in &self.top {
            let entry = self.entry(id);
            if entry.kind == RuleKind::Namespace
                && let Some((prefix, uri)) = declared_namespace(&entry.prelude)
            {
                names.insert(prefix.into(), namespace(uri));
            }
        }
        self.names = names;
    }

    fn attach(&mut self, id: RuleId, parent: Option<RuleId>) {
        let entry = self.entry_mut(id);
        entry.attached = true;
        entry.parent = parent;
    }

    fn detach(&mut self, id: RuleId) {
        let entry = self.entry_mut(id);
        entry.attached = false;
        entry.parent = None;
    }

    fn add(&mut self, entry: Entry) -> RuleId {
        self.entries.push(entry);
        RuleId(self.entries.len() as u32 - 1)
    }

    /// The selector list of the style rule that a place is in, with its own nesting resolved.
    fn outer(&self, at: Option<RuleId>) -> Option<Vec<ComponentValue>> {
        let mut at = at?;
        while self.entry(at).kind != RuleKind::Style {
            at = self.entry(at).parent?;
        }
        let entry = self.entry(at);
        nest_selector(&entry.prelude, self.outer(entry.parent).as_deref())
    }

    /// The selector list in its one form, when a style rule in `parent` can have it.
    fn selectors(&self, prelude: &[ComponentValue], parent: Option<RuleId>) -> Option<String> {
        let outer = self.outer(parent);
        let resolved = nest_selector(prelude, outer.as_deref())?;
        parse_namespaced(&resolved, &self.names).ok()?;
        let mut text = selector::selector_list(prelude, &self.names);
        if outer.is_some() {
            // One that starts with a combinator starts at the rule around it.
            let parts = prelude.split(|v| v.token() == Some(&Token::Comma)).map(trim);
            let parts: Vec<String> = parts
                .map(|part| {
                    let one = selector::selector_list(part, &self.names);
                    match part.first().and_then(ComponentValue::token) {
                        Some(Token::Delim('>' | '+' | '~')) => format!("& {one}"),
                        _ => one,
                    }
                })
                .collect();
            text = parts.join(", ");
        }
        Some(text)
    }

    /// Takes a rule in, not yet at its place. `parent` is the rule it is to be in.
    fn read(&mut self, rule: &Rule, parent: Option<RuleId>) -> Option<RuleId> {
        let blank = |kind, at: Option<&AtRule>, prelude: &[ComponentValue], head| Entry {
            kind,
            parent,
            attached: false,
            at: at.map(|at| at.name.clone()),
            prelude: trim(prelude).to_vec(),
            head,
            block: None,
            said: None,
            children: Vec::new(),
        };
        let at = match rule {
            Rule::Qualified(QualifiedRule { prelude, block }) => {
                let head = self.selectors(prelude, parent)?;
                let id = self.add(blank(RuleKind::Style, None, prelude, head));
                let items = block_contents(block);
                let nested = |item: &BlockItem| matches!(item, BlockItem::Rule(_));
                let first = items.iter().position(nested).unwrap_or(items.len());
                self.set_declarations(id, &items[..first], Context::Style);
                self.read_items(id, &items[first..]);
                return Some(id);
            }
            Rule::At(at) => at,
        };
        let name = at.name.to_ascii_lowercase();
        let head = plain(&at.prelude);
        let nested = self.outer(parent).is_some();
        let (kind, head) = match (name.as_str(), &at.block) {
            ("charset", _) => return None,
            ("import", None) if parent.is_none() => {
                address(at.prelude.iter().find(|v| !v.is_whitespace())?)?;
                (RuleKind::Import, head)
            }
            ("namespace", None) if parent.is_none() => {
                declared_namespace(&at.prelude)?;
                (RuleKind::Namespace, head)
            }
            ("import" | "namespace", _) => return None,
            ("layer", None) if !nested && !head.is_empty() => (RuleKind::LayerStatement, head),
            ("media", Some(_)) => (RuleKind::Media, media::queries(&at.prelude).join(", ")),
            ("supports", Some(_)) => (RuleKind::Supports, head),
            ("container", Some(_)) => (RuleKind::Container, head),
            ("layer", Some(_)) => (RuleKind::LayerBlock, head),
            ("font-face", Some(_)) if !nested => (RuleKind::FontFace, head),
            ("page", Some(_)) if !nested => (RuleKind::Page, page_selectors(&at.prelude)?),
            ("keyframes" | "-webkit-keyframes", Some(_)) if !nested => {
                (RuleKind::Keyframes, keyframe_name(&at.prelude)?)
            }
            (_, None) => return None,
            _ => (RuleKind::Other, head),
        };
        let id = self.add(blank(kind, Some(at), &at.prelude, head));
        let Some(block) = &at.block else { return Some(id) };
        match kind {
            RuleKind::FontFace | RuleKind::Page => {
                let items: Vec<_> = declarations(block).into_iter().map(BlockItem::Declaration).collect();
                let page = kind == RuleKind::Page;
                self.set_declarations(id, &items, if page { Context::Page } else { Context::FontFace });
                if page {
                    // Its margin boxes are known by their text only.
                    self.entry_mut(id).said = Some(raw(block));
                }
            }
            RuleKind::Keyframes => {
                for rule in rules(block, false) {
                    if let Rule::Qualified(rule) = rule
                        && let Some(frame) = self.read_keyframe(&rule)
                    {
                        self.attach(frame, Some(id));
                        self.entry_mut(id).children.push(frame);
                    }
                }
            }
            RuleKind::Other => self.entry_mut(id).said = Some(raw(block)),
            _ if nested => self.read_items(id, &block_contents(block)),
            _ => {
                let inner: Vec<_> = rules(block, false).into_iter().map(BlockItem::Rule).collect();
                self.read_items(id, &inner);
            }
        }
        Some(id)
    }

    fn set_declarations(&mut self, id: RuleId, items: &[BlockItem], context: Context) {
        let items: Vec<Declaration> = items
            .iter()
            .filter_map(|item| match item {
                BlockItem::Declaration(declaration) => Some(declaration.clone()),
                BlockItem::Rule(_) => None,
            })
            .collect();
        let block = Block::from_declarations(&items, self.quirks, context);
        let entry = self.entry_mut(id);
        entry.block = Some(block);
        entry.said = Some(raw_declarations(&items));
    }

    /// The rules in a rule, and the declarations between them.
    fn read_items(&mut self, parent: RuleId, items: &[BlockItem]) {
        for run in items.chunk_by(|a, b| matches!((a, b), (BlockItem::Declaration(_), BlockItem::Declaration(_)))) {
            let id = match &run[0] {
                BlockItem::Rule(rule) => self.read(rule, Some(parent)),
                BlockItem::Declaration(_) => Some(self.nested_declarations(parent, run)),
            };
            if let Some(id) = id {
                self.attach(id, Some(parent));
                self.entry_mut(parent).children.push(id);
            }
        }
    }

    fn nested_declarations(&mut self, parent: RuleId, items: &[BlockItem]) -> RuleId {
        let id = self.add(Entry {
            kind: RuleKind::NestedDeclarations,
            parent: Some(parent),
            attached: false,
            at: None,
            prelude: Vec::new(),
            head: String::new(),
            block: None,
            said: None,
            children: Vec::new(),
        });
        self.set_declarations(id, items, Context::Style);
        id
    }

    fn read_keyframe(&mut self, rule: &QualifiedRule) -> Option<RuleId> {
        let head = keyframe_text(&rule.prelude)?;
        let id = self.add(Entry {
            kind: RuleKind::Keyframe,
            parent: None,
            attached: false,
            at: None,
            prelude: trim(&rule.prelude).to_vec(),
            head,
            block: None,
            said: None,
            children: Vec::new(),
        });
        let items: Vec<_> = declarations(&rule.block)
            .into_iter()
            .map(BlockItem::Declaration)
            .collect();
        self.set_declarations(id, &items, Context::Keyframe);
        Some(id)
    }

    // ---- reading ----

    /// The rules of the sheet, or of a rule in it.
    pub fn rules(&self, of: Option<RuleId>) -> &[RuleId] {
        of.map_or(&self.top, |id| &self.entry(id).children)
    }

    pub fn kind(&self, id: RuleId) -> RuleKind {
        self.entry(id).kind
    }

    /// The rule that it is in.
    pub fn parent(&self, id: RuleId) -> Option<RuleId> {
        self.entry(id).parent
    }

    /// Whether the rule is in the sheet, and not deleted alone or with one around it.
    pub fn contains(&self, id: RuleId) -> bool {
        let entry = self.entry(id);
        entry.attached && entry.parent.is_none_or(|parent| self.contains(parent))
    }

    /// What stands before the block: a style rule's selector list, the condition of a group, the
    /// name of keyframes, the key of one of them.
    pub fn head(&self, id: RuleId) -> &str {
        &self.entry(id).head
    }

    pub fn block(&self, id: RuleId) -> Option<&Block> {
        self.entry(id).block.as_ref()
    }

    pub fn import(&self, id: RuleId) -> Option<Import> {
        let entry = self.entry(id);
        if entry.kind != RuleKind::Import {
            return None;
        }
        let (first, mut rest) = trim(&entry.prelude).split_first()?;
        let mut import = Import {
            href: address(first)?.to_owned(),
            ..Import::default()
        };
        rest = trim(rest);
        match rest.first() {
            Some(ComponentValue::Token(Token::Ident(word))) if word.eq_ignore_ascii_case("layer") => {
                import.layer = Some(String::new());
                rest = trim(&rest[1..]);
            }
            Some(ComponentValue::Function { name, args }) if name.eq_ignore_ascii_case("layer") => {
                import.layer = Some(plain(args));
                rest = trim(&rest[1..]);
            }
            _ => {}
        }
        if let Some(ComponentValue::Function { name, args }) = rest.first()
            && name.eq_ignore_ascii_case("supports")
        {
            import.supports = Some(plain(args));
            rest = trim(&rest[1..]);
        }
        import.media = media::queries(rest);
        Some(import)
    }

    /// The prefix and the address of an `@namespace` rule.
    pub fn namespace(&self, id: RuleId) -> Option<(&str, &str)> {
        let entry = self.entry(id);
        let is = entry.kind == RuleKind::Namespace;
        declared_namespace(&entry.prelude).filter(|_| is)
    }

    /// The name, if there is one, and the query of an `@container` rule.
    pub fn container(&self, id: RuleId) -> (String, String) {
        let prelude = &self.entry(id).prelude;
        match prelude.first().and_then(ComponentValue::token) {
            Some(Token::Ident(name)) if !name.eq_ignore_ascii_case("not") => (name.clone(), plain(&prelude[1..])),
            _ => (String::new(), plain(prelude)),
        }
    }

    /// The rule as text (`cssText`).
    pub fn rule_text(&self, id: RuleId) -> String {
        let entry = self.entry(id);
        let head = &entry.head;
        let body = entry.block.as_ref().map(Block::text).unwrap_or_default();
        let declared = |head: &str| match body.as_str() {
            "" => format!("{head} {{ }}"),
            body => format!("{head} {{ {body} }}"),
        };
        let lines = |first: Option<&str>| {
            let mut out = String::from(" {\n");
            for line in first
                .map(str::to_owned)
                .into_iter()
                .chain(entry.children.iter().map(|&id| self.rule_text(id)))
            {
                out.push_str("  ");
                out.push_str(&line);
                out.push('\n');
            }
            out.push('}');
            out
        };
        let group = |name: &str| match head.as_str() {
            "" if entry.kind != RuleKind::Media => format!("@{name}{}", lines(None)),
            head => format!("@{name} {head}{}", lines(None)),
        };
        match entry.kind {
            RuleKind::Style if entry.children.is_empty() => declared(head),
            RuleKind::Style => format!("{head}{}", lines(Some(&*body).filter(|body| !body.is_empty()))),
            RuleKind::NestedDeclarations => body,
            RuleKind::Keyframe => declared(head),
            RuleKind::FontFace => declared("@font-face"),
            RuleKind::Page => declared(format!("@page {head}").trim_end()),
            RuleKind::Media => group("media"),
            RuleKind::Supports => group("supports"),
            RuleKind::Container => group("container"),
            RuleKind::LayerBlock => group("layer"),
            RuleKind::LayerStatement => format!("@layer {head};"),
            RuleKind::Keyframes => format!("@keyframes {}{}", name_text(head), lines(None)),
            RuleKind::Import => {
                let import = self.import(id).unwrap_or_default();
                let mut out = String::from("@import url(");
                write_string(&mut out, &import.href);
                out.push(')');
                match import.layer.as_deref() {
                    None => {}
                    Some("") => out.push_str(" layer"),
                    Some(name) => out.push_str(&format!(" layer({name})")),
                }
                if let Some(condition) = import.supports {
                    out.push_str(&format!(" supports({condition})"));
                }
                if !import.media.is_empty() {
                    out.push(' ');
                    out.push_str(&import.media.join(", "));
                }
                out + ";"
            }
            RuleKind::Namespace => {
                let (prefix, uri) = self.namespace(id).unwrap_or_default();
                let mut out = String::from("@namespace ");
                if !prefix.is_empty() {
                    write_ident(&mut out, prefix);
                    out.push(' ');
                }
                out.push_str("url(");
                write_string(&mut out, uri);
                out + ");"
            }
            RuleKind::Other => {
                let mut out = String::new();
                self.write(id, &mut out);
                out
            }
        }
    }

    /// The sheet as text that a renderer reads.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for &id in &self.top {
            self.write(id, &mut out);
            out.push('\n');
        }
        out
    }

    fn write(&self, id: RuleId, out: &mut String) {
        let entry = self.entry(id);
        if let Some(name) = &entry.at {
            out.push('@');
            write_ident(out, name);
            out.push(' ');
        }
        write_values(out, &entry.prelude, true);
        let bare = entry.kind == RuleKind::NestedDeclarations;
        if matches!(
            entry.kind,
            RuleKind::Import | RuleKind::Namespace | RuleKind::LayerStatement
        ) {
            out.push(';');
            return;
        }
        if !bare {
            out.push('{');
        }
        match (&entry.said, &entry.block) {
            (Some(said), _) => out.push_str(said),
            (None, Some(block)) => out.push_str(&block.text()),
            (None, None) => {}
        }
        for &child in &entry.children {
            self.write(child, out);
        }
        if !bare {
            out.push('}');
        }
    }

    // ---- changing ----

    /// Puts a rule at a place of the sheet, or of a group of rules in it.
    pub fn insert(&mut self, of: Option<RuleId>, css: &str, index: usize) -> Result<(), SheetError> {
        let siblings = self.rules(of);
        if index > siblings.len() {
            return Err(SheetError::Index);
        }
        let kinds: Vec<RuleKind> = siblings.iter().map(|&id| self.kind(id)).collect();
        let nested = self.outer(of).is_some();
        let rule = one_rule(css);
        let id = match &rule {
            None if nested => {
                let items: Vec<_> = declarations(&parse_component_values(css))
                    .into_iter()
                    .map(BlockItem::Declaration)
                    .collect();
                let parent = of.ok_or(SheetError::Syntax)?;
                let id = self.nested_declarations(parent, &items);
                if self.block(id).is_none_or(Block::is_empty) {
                    return Err(SheetError::Syntax);
                }
                id
            }
            None => return Err(SheetError::Syntax),
            Some(rule) => {
                if let Rule::At(at) = rule
                    && of.is_some()
                    && at.block.is_none()
                    && ["import", "namespace"]
                        .iter()
                        .any(|name| at.name.eq_ignore_ascii_case(name))
                {
                    return Err(SheetError::Hierarchy);
                }
                self.read(rule, of).ok_or(SheetError::Syntax)?
            }
        };
        let kind = self.kind(id);
        let (before, after) = kinds.split_at(index);
        let allowed = match kind {
            RuleKind::Import => before
                .iter()
                .all(|kind| matches!(kind, RuleKind::Import | RuleKind::LayerStatement)),
            RuleKind::Namespace => {
                before.iter().all(|kind| kind.leads())
                    && !after
                        .iter()
                        .any(|kind| matches!(kind, RuleKind::Import | RuleKind::LayerStatement))
            }
            RuleKind::LayerStatement => true,
            _ => !after
                .iter()
                .any(|kind| matches!(kind, RuleKind::Import | RuleKind::Namespace)),
        };
        if !allowed {
            return Err(SheetError::Hierarchy);
        }
        if kind == RuleKind::Namespace
            && !kinds
                .iter()
                .all(|kind| matches!(kind, RuleKind::Import | RuleKind::Namespace))
        {
            return Err(SheetError::State);
        }
        self.attach(id, of);
        self.siblings_mut(of).insert(index, id);
        if kind == RuleKind::Namespace {
            self.find_names();
        }
        Ok(())
    }

    fn siblings_mut(&mut self, of: Option<RuleId>) -> &mut Vec<RuleId> {
        match of {
            Some(id) => &mut self.entry_mut(id).children,
            None => &mut self.top,
        }
    }

    pub fn delete(&mut self, of: Option<RuleId>, index: usize) -> Result<(), SheetError> {
        let siblings = self.rules(of);
        let &id = siblings.get(index).ok_or(SheetError::Index)?;
        let named = self.kind(id) == RuleKind::Namespace;
        if named
            && !siblings
                .iter()
                .all(|&id| matches!(self.kind(id), RuleKind::Import | RuleKind::Namespace))
        {
            return Err(SheetError::State);
        }
        self.siblings_mut(of).remove(index);
        self.detach(id);
        if named {
            self.find_names();
        }
        Ok(())
    }

    /// Adds a block at the end of `@keyframes`. One that is invalid is not added.
    pub fn append_keyframe(&mut self, of: RuleId, css: &str) -> bool {
        let Some(Rule::Qualified(rule)) = one_rule(css) else {
            return false;
        };
        let frame = self
            .read_keyframe(&rule)
            .filter(|_| self.kind(of) == RuleKind::Keyframes);
        if let Some(id) = frame {
            self.attach(id, Some(of));
            self.entry_mut(of).children.push(id);
        }
        frame.is_some()
    }

    /// The place of the last block of `@keyframes` with this key.
    pub fn find_keyframe(&self, of: RuleId, key: &str) -> Option<usize> {
        let key = keyframe_text(&parse_component_values(key))?;
        self.rules(Some(of)).iter().rposition(|&id| self.head(id) == key)
    }

    /// Changes a style rule's selector list, the media of `@media`, the name of `@keyframes` or
    /// the key of one of its blocks. An invalid one changes nothing.
    pub fn set_head(&mut self, id: RuleId, css: &str) -> bool {
        let mut values = trim(&parse_component_values(css)).to_vec();
        let parent = self.parent(id);
        let head = match self.kind(id) {
            RuleKind::Style => self.selectors(&values, parent),
            RuleKind::Media => Some(media::queries(&values).join(", ")),
            RuleKind::Keyframe => keyframe_text(&values),
            RuleKind::Page => page_selectors(&values),
            RuleKind::Keyframes => {
                values = vec![ComponentValue::Token(Token::String(css.to_owned()))];
                Some(css.to_owned())
            }
            _ => None,
        };
        let Some(head) = head else { return false };
        let changed = self.entry(id).head != head;
        let entry = self.entry_mut(id);
        entry.head = head;
        entry.prelude = values;
        changed
    }

    /// Changes a rule's declarations. `change` says whether it did, which is also the answer.
    pub fn change_block(&mut self, id: RuleId, change: impl FnOnce(&mut Block) -> bool) -> bool {
        let entry = self.entry_mut(id);
        let changed = entry.block.as_mut().is_some_and(change);
        if changed {
            entry.said = None;
        }
        changed
    }
}

/// Whether the text is what a block of `@keyframes` can stand under.
pub fn is_keyframe_key(css: &str) -> bool {
    keyframe_text(&parse_component_values(css)).is_some()
}

fn keyframe_text(prelude: &[ComponentValue]) -> Option<String> {
    parse_keyframe_selectors(prelude)?;
    let keys = prelude
        .split(|v| v.token() == Some(&Token::Comma))
        .map(|key| match trim(key) {
            [ComponentValue::Token(Token::Ident(word))] if word.eq_ignore_ascii_case("from") => "0%".into(),
            [ComponentValue::Token(Token::Ident(_))] => "100%".into(),
            key => plain(key),
        });
    Some(keys.collect::<Vec<String>>().join(", "))
}

/// The selector list of `@page`: names, each with pseudo-classes of pages.
fn page_selectors(prelude: &[ComponentValue]) -> Option<String> {
    if trim(prelude).is_empty() {
        return Some(String::new());
    }
    let mut out = String::new();
    for part in prelude.split(|v| v.token() == Some(&Token::Comma)).map(trim) {
        if !out.is_empty() {
            out.push_str(", ");
        }
        let mut rest = part;
        if let [ComponentValue::Token(Token::Ident(name)), after @ ..] = rest {
            write_ident(&mut out, name);
            rest = after;
        }
        for pseudo in rest.chunks(2) {
            let [
                ComponentValue::Token(Token::Colon),
                ComponentValue::Token(Token::Ident(name)),
            ] = pseudo
            else {
                return None;
            };
            let name = name.to_ascii_lowercase();
            if !["first", "left", "right", "blank"].contains(&name.as_str()) {
                return None;
            }
            out.push(':');
            out.push_str(&name);
        }
        if part.is_empty() {
            return None;
        }
    }
    Some(out)
}

/// The name of `@keyframes`, as a string where the word would say something else.
fn name_text(name: &str) -> String {
    const WORDS: [&str; 8] = [
        "none",
        "initial",
        "inherit",
        "unset",
        "revert",
        "revert-layer",
        "revert-rule",
        "default",
    ];
    let mut out = String::new();
    if WORDS.iter().any(|word| name.eq_ignore_ascii_case(word)) || name.is_empty() {
        write_string(&mut out, name);
    } else {
        write_ident(&mut out, name);
    }
    out
}
