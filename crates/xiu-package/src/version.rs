//! The public build: MAJOR.MINOR.SUB.REVISION, 1.0 or later, with an even SUB (an odd one is development).
//! Cargo knows three parts, so a build belongs to the Cargo version MAJOR.MINOR.SUB and REVISION stands in the
//! manifest alone. Each part fits 16 bits: Windows' version resource has no more.

use crate::{Refused, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u16; 4]);

impl Version {
    pub fn parse(text: &str) -> Result<Self> {
        let no = |why: &str| Err(Refused::one(format!("version {text:?}: {why}")));
        let words: Vec<&str> = text.split('.').collect();
        if words.len() != 4 {
            return no(
                "only a release is packaged, and it has four numbers, for example 1.0.0.417; an alpha or beta is given \
                 out as source",
            );
        }
        let mut parts = [0u16; 4];
        for (part, word) in parts.iter_mut().zip(words) {
            let plain = !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit());
            if !plain || (word.len() > 1 && word.starts_with('0')) {
                return no("each part is a plain number without leading zeros");
            }
            let Ok(number) = word.parse() else {
                return no("a part is above 65535");
            };
            *part = number;
        }
        if parts[0] == 0 {
            return no("public builds start at 1.0");
        }
        if parts[2] % 2 == 1 {
            return no("an odd SUB is a development build, not a release");
        }
        Ok(Self(parts))
    }

    /// The version in Cargo.toml of the source this build is made from.
    pub fn cargo(self) -> String {
        let [major, minor, sub, _] = self.0;
        format!("{major}.{minor}.{sub}")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [major, minor, sub, revision] = self.0;
        write!(f, "{major}.{minor}.{sub}.{revision}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_has_four_parts_an_even_sub_and_starts_at_one() {
        for good in ["1.0.0.0", "1.0.0.417", "1.3.2.1", "12.0.10.65535"] {
            assert_eq!(Version::parse(good).unwrap().to_string(), good);
        }
        for (bad, why) in [
            ("1.0.1.4", "odd SUB"),
            ("0.24.0.1", "start at 1.0"),
            ("1.0.0", "only a release is packaged"),
            ("1.0.0a", "only a release is packaged"),
            ("1.0.0-alpha", "an alpha or beta is given out as source"),
            ("1.0.0.0.0", "four numbers"),
            ("1.0.0.65536", "above 65535"),
            ("1.0.00.1", "leading zeros"),
            ("1.0.0.+1", "plain number"),
            ("1.0..1", "plain number"),
            ("1.0.0.1-rc", "plain number"),
            (" 1.0.0.1", "plain number"),
            ("", "four numbers"),
        ] {
            let error = Version::parse(bad).unwrap_err().to_string();
            assert!(error.contains(why), "{bad}: {error}");
        }
    }

    #[test]
    fn a_build_maps_to_cargo_and_orders_by_number() {
        let v = |t| Version::parse(t).unwrap();
        assert_eq!(v("1.2.4.99").cargo(), "1.2.4");
        assert!(v("1.0.0.10") > v("1.0.0.9"));
        assert!(v("1.0.2.0") > v("1.0.0.900"));
    }
}
