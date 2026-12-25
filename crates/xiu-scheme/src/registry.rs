//! The schemes this Xiu can draw: each plug-in adds its own ([`Registry::with`] its `register`),
//! in the order they are added; registration alone never starts a demo.

use crate::Scheme;

/// The longest name a scheme may have.
pub const MAX_NAME_CHARS: usize = 32;

/// `none` turns demos off. Other scheme names have 1 to [`MAX_NAME_CHARS`] lower-case ASCII letters, digits and
/// `-`, starting with a letter, so it is typed as it is listed.
pub fn valid_name(name: &str) -> bool {
    name != "none"
        && name.len() <= MAX_NAME_CHARS
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// One scheme a plug-in brings: its name and description (the same as the scheme's own), and how
/// to make one with a seed (its GPU work is made later, by [`Scheme::init`]).
#[derive(Clone, Copy)]
pub struct Entry {
    pub name: &'static str,
    pub description: &'static str,
    pub make: fn(seed: u64) -> Box<dyn Scheme>,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("name", &self.name)
            .field("description", &self.description)
            .finish_non_exhaustive()
    }
}

/// The schemes compiled into this Xiu, in the order they were added.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    entries: Vec<Entry>,
}

impl Registry {
    pub fn new() -> Self {
        Registry::default()
    }

    /// The registry with what `register` adds (a plug-in's `register`).
    pub fn with(mut self, register: impl FnOnce(&mut Registry)) -> Self {
        register(&mut self);
        self
    }

    /// Adds a scheme; whether it was added. A name that is not valid, or one already taken, is
    /// refused (the first one added keeps it), and the log says so.
    pub fn add(&mut self, entry: Entry) -> bool {
        if !valid_name(entry.name) {
            log::warn!(
                "a scheme called {:?} cannot be added: not a valid name",
                entry.name
            );
            return false;
        }
        if self.find(entry.name).is_some() {
            log::warn!("a second scheme called {} was not added", entry.name);
            return false;
        }
        self.entries.push(entry);
        true
    }

    /// The scheme called `name` and where it is in the list.
    pub fn find(&self, name: &str) -> Option<(usize, &Entry)> {
        self.entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.name == name)
    }

    /// Resolves a saved choice. An absent value or the explicit off value needs no warning.
    pub fn saved(&self, name: Option<&str>) -> Result<Option<&'static str>, &'static str> {
        match name {
            None | Some("none") => Ok(None),
            Some(name) if valid_name(name) => self
                .find(name)
                .map(|(_, entry)| Some(entry.name))
                .ok_or("not registered"),
            Some(_) => Err("invalid name"),
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Each scheme's name and description, in order.
    pub fn names(&self) -> Vec<(&'static str, &'static str)> {
        self.entries
            .iter()
            .map(|e| (e.name, e.description))
            .collect()
    }

    /// Demos are opt-in, regardless of registration order.
    pub fn default_name(&self) -> Option<&'static str> {
        None
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Gpu, Theme, Viewport};

    struct Quiet(&'static str);

    impl Scheme for Quiet {
        fn name(&self) -> &'static str {
            self.0
        }
        fn description(&self) -> &'static str {
            "draws nothing"
        }
        fn init(&mut self, _gpu: &Gpu<'_>, _theme: &Theme) {}
        fn resize(&mut self, _viewport: Viewport) {}
        fn update(&mut self, _dt: f64) {}
        fn prepare(&mut self, _gpu: &Gpu<'_>) {}
        fn draw(&self, _pass: &mut wgpu::RenderPass<'_>) {}
    }

    fn entry(name: &'static str) -> Entry {
        fn make(_seed: u64) -> Box<dyn Scheme> {
            Box::new(Quiet("quiet"))
        }
        Entry {
            name,
            description: "draws nothing",
            make,
        }
    }

    #[test]
    fn names_are_lower_case_words_that_can_be_typed() {
        for good in ["mystify", "a", "plasma-2", "x9-y"] {
            assert!(valid_name(good), "{good}");
        }
        let long = "a".repeat(MAX_NAME_CHARS + 1);
        for bad in [
            "",
            "none",
            "Mystify",
            "9lives",
            "-dash",
            "two words",
            "é",
            "a_b",
            long.as_str(),
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert!(valid_name(&"a".repeat(MAX_NAME_CHARS)));
    }

    #[test]
    fn schemes_are_kept_in_the_order_added_without_a_default() {
        let r = Registry::new().with(|r| {
            assert!(r.add(entry("mystify")));
            assert!(r.add(entry("plasma")));
        });
        assert_eq!(r.len(), 2);
        assert_eq!(r.default_name(), None);
        assert_eq!(
            r.names(),
            [("mystify", "draws nothing"), ("plasma", "draws nothing")]
        );
        assert_eq!(
            r.find("plasma").map(|(i, e)| (i, e.name)),
            Some((1, "plasma"))
        );
        assert!(r.find("nothing").is_none());
        assert_eq!(Registry::new().default_name(), None);
        assert!(Registry::new().is_empty());
    }

    #[test]
    fn a_taken_or_invalid_name_is_refused_and_the_first_kept() {
        let mut r = Registry::new();
        assert!(r.add(entry("mystify")));
        assert!(!r.add(Entry {
            description: "another",
            ..entry("mystify")
        }));
        assert!(!r.add(entry("Bad Name")));
        assert_eq!(r.names(), [("mystify", "draws nothing")]);
        // what the entry makes answers to the scheme's own name
        let made = (r.entries()[0].make)(1);
        assert_eq!(made.name(), "quiet");
        assert!(format!("{:?}", r.entries()[0]).contains("mystify"));
    }
}
