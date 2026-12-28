//! Cascade layers (css-cascade-5 §6.4): the order of the layers of each tree over all the style sheets in use, with
//! each imported sheet in the layer its `@import` puts it in.

use std::collections::{HashMap, HashSet};

use lhtml_dom::{Document, NodeId};

use crate::animation::KeyframesByName;
use crate::media::MediaContext;
use crate::stylesheet::{CssRule, ImportLayer, Keyframe, Origin, StyleSheet};

/// The layer of what is in no layer, the same in every tree.
pub(crate) const UNLAYERED: u32 = u32::MAX;

/// The number below every layer, for the presentational hints.
pub(crate) const BELOW_LAYERS: u32 = 0;

/// One use of a style sheet. A sheet may be used many times: linked and imported, or in several trees.
#[derive(Clone, Debug)]
pub struct SheetUse<'a> {
    pub sheet: &'a StyleSheet,
    /// The host of the shadow tree the sheet is for.
    pub host: Option<NodeId>,
    /// The sheets its `@import`s loaded: the number of the import among those of the sheet
    /// ([`StyleSheet::import_references`]) and where the loaded sheet stands among the uses. That is always before this
    /// one, as an imported sheet's rules come before its importer's own.
    pub imports: Vec<(usize, usize)>,
}

/// The `@keyframes` in effect by tree and name, of the author's sheets in their order. In each tree the last layer in
/// the order wins, those outside every layer win over all, and in one layer the last one written wins.
pub fn keyframes_in_effect<'a>(
    doc: &'a Document,
    sheets: &[SheetUse<'a>],
    media: &MediaContext,
) -> KeyframesByName<'a> {
    let layers = SheetLayers::new(sheets, media);
    let mut found: HashMap<_, (u32, &'a [Keyframe])> = HashMap::new();
    for (place, used) in sheets.iter().enumerate() {
        layers.rules(place, |rule, layer| {
            if let CssRule::Keyframes { name, frames } = rule {
                let entry = found.entry((used.host, name.as_str())).or_insert((layer, frames));
                if layer >= entry.0 {
                    *entry = (layer, frames);
                }
            }
        });
    }
    KeyframesByName::new(doc, found.into_iter().map(|(key, rule)| (key, rule.1)).collect())
}

/// The cascade layers of one origin and one tree (the document's or a shadow root's), in the order they are first
/// named. Trees do not share layers.
struct LayerTree {
    children: Vec<Vec<u32>>,
    named: HashMap<(u32, String), u32>,
    index: Vec<u32>,
}

impl LayerTree {
    fn new() -> LayerTree {
        LayerTree {
            children: vec![Vec::new()],
            named: HashMap::new(),
            index: Vec::new(),
        }
    }

    fn register(&mut self, mut parent: u32, path: &[String]) -> u32 {
        for name in path {
            let key = (parent, name.clone());
            parent = if let Some(&id) = self.named.get(&key) {
                id
            } else {
                let id = self.anonymous(parent);
                self.named.insert(key, id);
                id
            };
        }
        parent
    }

    fn anonymous(&mut self, parent: u32) -> u32 {
        let id = self.children.len() as u32;
        self.children.push(Vec::new());
        self.children[parent as usize].push(id);
        id
    }

    /// The layer of this name, if it has been named.
    fn find(&self, parent: u32, path: &[String]) -> Option<u32> {
        path.iter()
            .try_fold(parent, |parent, name| self.named.get(&(parent, name.clone())).copied())
    }

    /// A layer comes after the layers in it. A name may have any number of parts, so this does not recurse.
    fn number(&mut self) {
        self.index = vec![UNLAYERED; self.children.len()];
        let mut n = BELOW_LAYERS + 1;
        let mut open = vec![(0, 0)];
        while let Some((id, next)) = open.last_mut() {
            if let Some(&child) = self.children[*id as usize].get(*next) {
                *next += 1;
                open.push((child, 0));
            } else {
                if *id != 0 {
                    self.index[*id as usize] = n;
                    n += 1;
                }
                open.pop();
            }
        }
    }
}

/// Which layer each use of a sheet is in, and the order of the layers.
pub(crate) struct SheetLayers<'s, 'a> {
    sheets: &'s [SheetUse<'a>],
    media: &'s MediaContext,
    trees: Vec<LayerTree>,
    /// The tree of each use of a sheet, in `trees`.
    tree: Vec<usize>,
    /// The layer of each use of a sheet. `None` is an import that does not count.
    layer: Vec<Option<u32>>,
    /// The anonymous layers in each use of a sheet, in the order of its rules.
    anonymous: Vec<Vec<u32>>,
    /// The last use of a sheet in a layer of a tree. It wins every tie with the ones before.
    last: HashMap<(*const StyleSheet, usize, u32), usize>,
}

impl<'s, 'a> SheetLayers<'s, 'a> {
    pub fn new(sheets: &'s [SheetUse<'a>], media: &'s MediaContext) -> Self {
        let mut known: HashMap<(Origin, Option<NodeId>), usize> = HashMap::new();
        let mut trees = Vec::new();
        let tree = sheets.iter().map(|used| {
            *known.entry((used.sheet.origin, used.host)).or_insert_with(|| {
                trees.push(LayerTree::new());
                trees.len() - 1
            })
        });
        let tree = tree.collect();
        let mut layers = SheetLayers {
            sheets,
            media,
            trees,
            tree,
            layer: vec![None; sheets.len()],
            anonymous: vec![Vec::new(); sheets.len()],
            last: HashMap::new(),
        };
        let imported: HashSet<usize> = (0..sheets.len())
            .flat_map(|place| layers.imports(place).map(|(_, loaded)| loaded))
            .collect();
        let mut plain = HashSet::new();
        for place in 0..sheets.len() {
            if !imported.contains(&place) {
                layers.place(place, 0, &mut plain);
            }
        }
        for place in 0..sheets.len() {
            if let Some(key) = layers.key(place) {
                layers.last.insert(key, place);
            }
        }
        layers.trees.iter_mut().for_each(LayerTree::number);
        layers
    }

    fn key(&self, place: usize) -> Option<(*const StyleSheet, usize, u32)> {
        let sheet = std::ptr::from_ref(self.sheets.get(place)?.sheet);
        Some((sheet, self.tree[place], self.layer[place]?))
    }

    /// Only a real import of an earlier use in this tree can take it out of the top level.
    fn imports(&self, place: usize) -> impl Iterator<Item = (usize, usize)> + '_ {
        let used = &self.sheets[place];
        used.imports.iter().copied().filter(move |&(number, loaded)| {
            number < used.sheet.import_references.len() && loaded < place && self.tree[loaded] == self.tree[place]
        })
    }

    /// Puts a use of a sheet in a layer, and names the layers in it and in the sheets it imports. `plain` holds the
    /// sheets that have neither, which are looked through once.
    fn place(&mut self, place: usize, layer: u32, plain: &mut HashSet<*const StyleSheet>) {
        self.layer[place] = Some(layer);
        let sheet = self.sheets[place].sheet;
        if !plain.contains(&std::ptr::from_ref(sheet)) && !self.name(place, &sheet.rules, layer, &mut 0, plain) {
            plain.insert(sheet);
        }
    }

    /// Whether there is a layer or an import in `rules`. What stands in a media query that does not match gives its
    /// layers no place in the order, and neither does an `@import` with one (css-cascade-5 §2). An import whose sheet is
    /// missing does.
    fn name(
        &mut self,
        place: usize,
        rules: &'a [CssRule],
        parent: u32,
        import: &mut usize,
        plain: &mut HashSet<*const StyleSheet>,
    ) -> bool {
        let tree = self.tree[place];
        let mut found = false;
        for rule in rules {
            match rule {
                CssRule::Media { query, rules } => {
                    if crate::media::evaluate(query, self.media) {
                        found |= self.name(place, rules, parent, import, plain);
                    }
                }
                CssRule::Supports { rules } => found |= self.name(place, rules, parent, import, plain),
                CssRule::Layer { name, rules } => {
                    found = true;
                    let id = match name {
                        None => {
                            let id = self.trees[tree].anonymous(parent);
                            self.anonymous[place].push(id);
                            id
                        }
                        Some(path) => self.trees[tree].register(parent, path),
                    };
                    self.name(place, rules, id, import, plain);
                }
                CssRule::LayerStatement { names } => {
                    found = true;
                    for name in names {
                        self.trees[tree].register(parent, name);
                    }
                }
                CssRule::Import { layer, media, .. } => {
                    found = true;
                    let number = *import;
                    *import += 1;
                    if media
                        .as_ref()
                        .is_some_and(|query| !crate::media::evaluate(query, self.media))
                    {
                        continue;
                    }
                    let id = match layer {
                        None => parent,
                        Some(ImportLayer::Anonymous) => self.trees[tree].anonymous(parent),
                        Some(ImportLayer::Named(path)) => self.trees[tree].register(parent, path),
                    };
                    let imported = self.imports(place).find(|i| i.0 == number);
                    if let Some((_, loaded)) = imported {
                        self.place(loaded, id, plain);
                    }
                }
                CssRule::Style(_) | CssRule::FontSettings(_) | CssRule::Unsupported(_) | CssRule::Keyframes { .. } => {}
            }
        }
        found
    }

    /// Gives the style rules and `@keyframes` of one use of a sheet that apply, each with the number of its layer. What
    /// a later use of the sheet says again in the same layer is left out, so a sheet that is linked many times is not
    /// spread out for each link. A position outside the sheet list gives no rules.
    pub fn rules(&self, place: usize, mut out: impl FnMut(&'a CssRule, u32)) {
        let Some(key) = self.key(place) else { return };
        let repeated = self.last[&key] != place;
        if repeated && self.anonymous[place].is_empty() {
            return;
        }
        Walk {
            tree: &self.trees[self.tree[place]],
            media: self.media,
            anonymous: self.anonymous[place].iter(),
            out: &mut out,
        }
        .rules(&self.sheets[place].sheet.rules, key.2, !repeated);
    }
}

struct Walk<'w, F> {
    tree: &'w LayerTree,
    media: &'w MediaContext,
    anonymous: std::slice::Iter<'w, u32>,
    out: &'w mut F,
}

impl<F> Walk<'_, F> {
    fn rules<'a>(&mut self, rules: &'a [CssRule], layer: u32, counts: bool)
    where
        F: FnMut(&'a CssRule, u32),
    {
        for rule in rules {
            match rule {
                CssRule::Style(_) | CssRule::FontSettings(_) | CssRule::Keyframes { .. } if counts => {
                    (self.out)(rule, self.tree.index[layer as usize]);
                }
                CssRule::Media { query, rules } => {
                    if crate::media::evaluate(query, self.media) {
                        self.rules(rules, layer, counts);
                    }
                }
                CssRule::Supports { rules } => self.rules(rules, layer, counts),
                CssRule::Layer { name: None, rules } => {
                    // each use of the sheet has its own, so what is in it is said once
                    if let Some(&id) = self.anonymous.next() {
                        self.rules(rules, id, true);
                    }
                }
                CssRule::Layer {
                    name: Some(path),
                    rules,
                } => {
                    if let Some(id) = self.tree.find(layer, path) {
                        self.rules(rules, id, counts);
                    }
                }
                _ => {}
            }
        }
    }
}
