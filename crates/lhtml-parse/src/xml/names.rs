//! An undo log for prefix bindings. An element changes at most one entry
//! per declaration, irrespective of how many it inherited.

use std::collections::{HashMap, HashSet};

use lhtml_dom::{AttrName, Attribute, Namespace, QualName};

use super::{Error, Result};

// The reserved xml and xmlns bindings do not require declarations.
const XML: usize = 0;
const XMLNS: usize = 1;
const UNBOUND: usize = 2;
type Binding = (Namespace, usize);

#[derive(Default)]
pub(super) struct Names<'a> {
    active: HashMap<&'a str, Binding>,
    changes: Vec<(&'a str, Option<Binding>)>,
    // Number each distinct URI once. The duplicate attribute check hashes
    // small integers even when many short names share a very long URI.
    uris: HashMap<Namespace, usize>,
}

impl<'a> Names<'a> {
    pub fn mark(&self) -> usize {
        self.changes.len()
    }

    pub fn restore(&mut self, mark: usize) {
        while self.changes.len() > mark {
            let (prefix, old) = self.changes.pop().unwrap();
            if let Some(ns) = old {
                self.active.insert(prefix, ns);
            } else {
                self.active.remove(prefix);
            }
        }
    }

    fn declare(&mut self, prefix: &'a str, uri: &str) -> Result<()> {
        if prefix == "xmlns"
            || uri == Namespace::Xmlns.url()
            || (prefix == "xml") != (uri == Namespace::Xml.url())
            || (!prefix.is_empty() && uri.is_empty())
        {
            return Err(Error::Syntax);
        }
        let ns = Namespace::from_url(uri).unwrap_or_else(|| Namespace::Other(uri.into()));
        let next = self.uris.len() + UNBOUND + 1;
        let id = *self.uris.entry(ns.clone()).or_insert(next);
        let previous = self.active.insert(prefix, (ns, id));
        self.changes.push((prefix, previous));
        Ok(())
    }

    fn resolve(&self, prefix: &str) -> Result<Binding> {
        match prefix {
            "xml" => Ok((Namespace::Xml, XML)),
            "" => Ok(self.active.get("").cloned().unwrap_or((Namespace::None, UNBOUND))),
            _ => self.active.get(prefix).cloned().ok_or(Error::Syntax),
        }
    }

    pub fn expand(&mut self, name: &str, raw: Vec<(&'a str, String)>) -> Result<(QualName, Vec<Attribute>)> {
        // A declaration applies even to earlier attributes on this tag.
        for (key, value) in &raw {
            if *key == "xmlns" {
                self.declare("", value)?;
            } else if let Some(prefix) = key.strip_prefix("xmlns:") {
                self.declare(prefix, value)?;
            }
        }
        let (prefix, local) = name.split_once(':').unwrap_or(("", name));
        let element = QualName::new(self.resolve(prefix)?.0, local);
        let mut seen = HashSet::new();
        let mut attrs = Vec::with_capacity(raw.len());
        for (key, value) in raw {
            let (prefix, local) = key.split_once(':').map_or((None, key), |(p, l)| (Some(p), l));
            let ns = match prefix {
                None if key != "xmlns" => None,
                Some("xmlns") | None => Some((Namespace::Xmlns, XMLNS)),
                Some(p) => Some(self.resolve(p)?),
            };
            let index = ns.as_ref().map(|binding| binding.1);
            if !seen.insert((index, local)) {
                return Err(Error::Syntax);
            }
            attrs.push(Attribute {
                name: AttrName {
                    ns: ns.map(|binding| binding.0),
                    prefix: prefix.map(String::from),
                    local: local.into(),
                },
                value,
            });
        }
        Ok((element, attrs))
    }
}
