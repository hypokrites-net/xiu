//! Which builds are packaged: release candidates, MAJOR.MINOR.SUB with MINOR 1 or more and an even SUB (an odd one is
//! development). MINOR says what a version is: x.0 is an alpha and has the letter a, x.1 a beta with the letter b, and
//! x.2 or later a release without a letter. A fourth number, REVISION, counts the builds and may be left out.
//!
//! Cargo writes a beta as `1.1.0-beta` or `1.1.0-beta.12`, which are 1.1.0b and 1.1.0.12b here. A release is `1.2.0`
//! for Cargo, and its REVISION stands in the manifest alone. Each part fits 16 bits: Windows' version resource has no
//! more.

use crate::{Refused, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    parts: [u16; 3],
    revision: Option<u16>,
}

impl Version {
    pub fn parse(text: &str) -> Result<Self> {
        let no = |why: &str| Err(Refused::one(format!("version {text:?}: {why}")));
        let (numbers, letter) = match text.char_indices().next_back() {
            Some((end, letter @ ('a' | 'b'))) => (&text[..end], Some(letter)),
            _ => (text, None),
        };
        let words: Vec<&str> = numbers.split('.').collect();
        if !(3..=4).contains(&words.len()) {
            return no(
                "it has three or four numbers and the letter of a beta, for example 1.1.0b or 1.2.0.417",
            );
        }
        let mut all = [0u16; 4];
        for (part, word) in all.iter_mut().zip(&words) {
            let plain = !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit());
            if !plain || (word.len() > 1 && word.starts_with('0')) {
                return no("each part is a plain number without leading zeros");
            }
            let Ok(number) = word.parse() else {
                return no("a part is above 65535");
            };
            *part = number;
        }
        let [major, minor, sub, revision] = all;
        if major == 0 {
            return no("public builds start at 1.0");
        }
        if minor == 0 {
            return no(
                "x.0 is an alpha, which is given out as source; only release candidates are packaged, from x.1 on",
            );
        }
        if sub % 2 == 1 {
            return no("an odd SUB is a development build, not a release candidate");
        }
        match (minor, letter) {
            (1, Some('b')) | (2.., None) => {}
            (1, _) => return no("x.1 is a beta and has the letter b"),
            _ => return no("x.2 and later are releases and have no letter"),
        }
        Ok(Self {
            parts: [major, minor, sub],
            revision: (words.len() == 4).then_some(revision),
        })
    }

    fn is_beta(self) -> bool {
        self.parts[1] == 1
    }

    /// The version in Cargo.toml of the source this build is made from.
    pub fn cargo(self) -> String {
        let [major, minor, sub] = self.parts;
        let numbers = format!("{major}.{minor}.{sub}");
        match (self.is_beta(), self.revision) {
            (false, _) => numbers,
            (true, None) => numbers + "-beta",
            (true, Some(revision)) => format!("{numbers}-beta.{revision}"),
        }
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, sub] = self.parts;
        write!(f, "{major}.{minor}.{sub}")?;
        if let Some(revision) = self.revision {
            write!(f, ".{revision}")?;
        }
        f.write_str(if self.is_beta() { "b" } else { "" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_release_candidate_is_packaged() {
        for good in [
            "1.1.0b",
            "1.1.0.12b",
            "1.1.2b",
            "1.2.0",
            "1.2.0.417",
            "1.3.2.1",
            "2.1.0b",
            "12.10.10.65535",
        ] {
            assert_eq!(Version::parse(good).unwrap().to_string(), good);
        }
        for (bad, why) in [
            ("1.0.0", "x.0 is an alpha"),
            ("1.0.0a", "x.0 is an alpha"),
            ("1.0.0b", "x.0 is an alpha"),
            ("1.0.0.417", "only release candidates are packaged"),
            ("2.0.0", "x.0 is an alpha"),
            ("1.1.1b", "odd SUB"),
            ("1.2.1", "odd SUB"),
            ("1.2.3.4", "odd SUB"),
            ("1.1.0", "has the letter b"),
            ("1.1.0a", "has the letter b"),
            ("1.2.0b", "have no letter"),
            ("1.2.0.4a", "have no letter"),
            ("0.24.0.1", "start at 1.0"),
            ("1.2.0.0.0", "three or four numbers"),
            ("1.2", "three or four numbers"),
            ("1.2.0.65536", "above 65535"),
            ("1.2.00.1", "leading zeros"),
            ("1.2.0.+1", "plain number"),
            ("1.2..1", "plain number"),
            ("1.2.0.1-rc", "plain number"),
            ("1.1.0-beta", "plain number"),
            ("1.1.0.b", "plain number"),
            ("1.1.0bb", "plain number"),
            (" 1.2.0.1", "plain number"),
            ("", "three or four numbers"),
        ] {
            let error = Version::parse(bad).unwrap_err().to_string();
            assert!(error.contains(why), "{bad}: {error}");
        }
    }

    #[test]
    fn a_build_maps_to_cargo_and_orders_by_number() {
        let v = |t| Version::parse(t).unwrap();
        assert_eq!(v("1.2.4.99").cargo(), "1.2.4");
        assert_eq!(v("1.2.4").cargo(), "1.2.4");
        assert_eq!(v("1.1.0b").cargo(), "1.1.0-beta");
        assert_eq!(v("1.1.0.12b").cargo(), "1.1.0-beta.12");
        for (newer, older) in [
            ("1.2.0.10", "1.2.0.9"),
            ("1.2.2.0", "1.2.0.900"),
            ("1.2.0", "1.1.8.12b"),
            ("1.1.0.12b", "1.1.0b"),
        ] {
            assert!(v(newer) > v(older), "{newer} {older}");
        }
    }
}
