//! The edits made since a collection was last read or kept, each with the value it replaced.
//! Another window may have changed the kept collection meanwhile: an edit is made again there
//! only where that value still stands.

use super::{Offer, Profile, Profiles};
use xiu_command::ProfileRequest;

/// Edits remembered while they cannot be kept. Beyond it they are only good for a collection
/// that nobody else changed.
const LIMIT: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Edit {
    New(Box<Profile>),
    Delete(Box<Profile>, Vec<String>),
    Rename(String, String),
    /// Another session, program and arguments at once.
    Choose {
        name: String,
        before: Offer,
        after: Offer,
    },
    Set {
        name: String,
        field: String,
        before: String,
        after: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edits {
    list: Vec<Edit>,
    overflow: bool,
}

impl Edits {
    fn push(&mut self, edit: Edit) {
        if self.list.len() < LIMIT {
            self.list.push(edit);
        } else {
            self.overflow = true;
        }
    }

    pub(crate) fn append(&mut self, later: Edits) {
        self.overflow |= later.overflow;
        for edit in later.list {
            self.push(edit);
        }
    }
}

impl Profiles {
    /// What was changed since the last call.
    pub(crate) fn take_edits(&mut self) -> Edits {
        std::mem::take(&mut self.edits)
    }

    /// A copy that carries `edits` to the store.
    pub(crate) fn with_edits(&self, edits: Edits) -> Self {
        Self {
            edits,
            ..self.clone()
        }
    }

    /// Called on the changed collection, `before` being the one it was made from.
    pub(super) fn record(&mut self, request: ProfileRequest<'_>, before: &Profiles) {
        let edit = match request {
            ProfileRequest::New(name, _) => self.get(name).cloned().map(|p| Edit::New(p.into())),
            ProfileRequest::Delete(name) => before
                .get(name)
                .cloned()
                .map(|p| Edit::Delete(p.into(), before.extra(name).to_vec())),
            ProfileRequest::Set(old, "name", new) => Some(Edit::Rename(old.into(), new.into())),
            ProfileRequest::Set(name, field, _) => before
                .value(name, field)
                .zip(self.value(name, field))
                .map(|(before, after)| Edit::Set {
                    name: name.into(),
                    field: field.into(),
                    before,
                    after,
                }),
            ProfileRequest::List | ProfileRequest::Show(_) => None,
        };
        if let Some(edit) = edit {
            self.edits.push(edit);
        }
    }

    pub(super) fn record_choice(&mut self, name: &str, before: Offer) {
        if let Some(after) = self.get(name).map(Offer::of) {
            self.edits.push(Edit::Choose {
                name: name.into(),
                before,
                after,
            });
        }
    }

    fn extra(&self, name: &str) -> &[String] {
        self.extras
            .iter()
            .find(|(n, _)| n == name)
            .map_or(&[], |(_, extra)| extra)
    }

    /// A field as `set` takes it. The default and the startup tabs belong to the collection.
    fn value(&self, name: &str, field: &str) -> Option<String> {
        let or_none = |text: &str| if text.is_empty() { "-" } else { text }.to_owned();
        let p = self.get(name)?;
        Some(match field {
            "url" => p.url.clone(),
            "program" => or_none(&p.program),
            "args" => p.args_text(),
            "folder" => or_none(&p.folder),
            "layout" => p.layout.name().into(),
            "scheme" => or_none(&p.scheme),
            "scrollback" => p.scrollback.to_string(),
            "bell" => super::on_off(p.bell).into(),
            "font" => or_none(p.font.as_deref().unwrap_or_default()),
            "size" => or_none(&p.size.map(|n| n.to_string()).unwrap_or_default()),
            "line-height" => p.style.line_height.to_string(),
            "letter-spacing" => p.style.letter_spacing.to_string(),
            "padding" => p.style.padding.to_string(),
            "opacity" => or_none(&p.opacity.map(|n| n.to_string()).unwrap_or_default()),
            "default" => self.default.clone(),
            "startup" => or_none(&self.startup.join(",")),
            _ => return None,
        })
    }

    /// Makes `edits` again, each whole or not at all, and names those that no longer fit.
    pub(crate) fn replay(&mut self, edits: &Edits) -> Vec<String> {
        let mut unfit = Vec::new();
        // Names whose profile here is not the one that was edited there.
        let mut strangers: Vec<&str> = Vec::new();
        for edit in &edits.list {
            let (fits, what) = match edit {
                Edit::New(p) => {
                    let known = !strangers.contains(&p.name.as_str());
                    let fits = match self.get(&p.name) {
                        _ if !known => false,
                        // Made in both windows. Its settings are compared one by one below.
                        Some(same) => same.url == p.url,
                        None => self.attempt(|next| next.entries.push((**p).clone())),
                    };
                    if !fits {
                        strangers.push(&p.name);
                    }
                    (fits, format!("new profile {}", p.name))
                }
                Edit::Delete(p, extra) => {
                    let known = !strangers.contains(&p.name.as_str());
                    let fits = match self.get(&p.name) {
                        None => true,
                        Some(same) => {
                            known
                                && same == &**p
                                && self.extra(&p.name) == extra
                                && self.default != p.name
                                && !self.startup.contains(&p.name)
                                && self.attempt(|next| {
                                    next.entries.retain(|e| e.name != p.name);
                                    next.extras.retain(|(n, _)| *n != p.name);
                                })
                        }
                    };
                    // One that stays is not replaced by a later profile of its name either.
                    strangers.retain(|n| *n != p.name);
                    if !fits {
                        strangers.push(&p.name);
                    }
                    (fits, format!("deleting {}", p.name))
                }
                Edit::Rename(old, new) => {
                    let fits = !strangers.contains(&old.as_str())
                        && self.get(new).is_none()
                        && self.attempt_set(old, "name", new);
                    if !fits {
                        strangers.push(new);
                    }
                    (fits, format!("renaming {old} to {new}"))
                }
                Edit::Choose {
                    name,
                    before,
                    after,
                } => {
                    let fits = !strangers.contains(&name.as_str())
                        && self
                            .get(name)
                            .is_some_and(|now| before.is_of(now) || after.is_of(now))
                        && self.attempt(|next| {
                            if let Some(p) = next.entry(name) {
                                after.give(p);
                            }
                        });
                    (fits, format!("{name} program"))
                }
                Edit::Set {
                    name,
                    field,
                    before,
                    after,
                } => {
                    let fits = !strangers.contains(&name.as_str())
                        && self
                            .value(name, field)
                            .is_some_and(|now| now == *after || now == *before)
                        && self.attempt_set(
                            name,
                            field,
                            if field == "default" { "on" } else { after },
                        );
                    (fits, format!("{name} {field}"))
                }
            };
            if !fits && !unfit.contains(&what) {
                unfit.push(what);
            }
        }
        if edits.overflow {
            unfit.push("later changes".into());
        }
        unfit
    }

    fn attempt_set(&mut self, name: &str, field: &str, value: &str) -> bool {
        // The scheme was found among this window's own when it was chosen.
        let schemes = [(value.to_owned(), String::new())];
        let mut next = self.clone();
        next.set(name, field, value, &schemes).is_ok() && self.adopt(next)
    }

    fn attempt(&mut self, change: impl FnOnce(&mut Self)) -> bool {
        let mut next = self.clone();
        change(&mut next);
        self.adopt(next)
    }

    fn adopt(&mut self, next: Self) -> bool {
        let fits = next.entries.len() <= super::LIMIT && next.check().is_ok();
        if fits {
            *self = next;
        }
        fits
    }
}
