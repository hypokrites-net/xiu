//! The licence rule, on a crate's licence expression (SPDX, and Cargo's older `MIT/Apache-2.0`): what is not on
//! the list is refused, so copyleft, share-alike, font and non-commercial licences are too. An OR needs one side
//! from the list; an AND needs both.

/// The licences it takes: the `allow` list of `deny.toml`.
pub const TAKEN: [&str; 12] = [
    "MIT",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "0BSD",
    "Unlicense",
    "BSL-1.0",
    "CC0-1.0",
    "Unicode-3.0",
];

/// The licence a crate is taken under: the first side of each OR that the list has.
pub fn taken(expression: &str) -> Result<String, String> {
    let spaced = expression
        .replace('(', " ( ")
        .replace(')', " ) ")
        .replace('/', " OR ");
    let mut words = Words {
        words: spaced.split_whitespace().collect(),
        next: 0,
        depth: 0,
    };
    let found = words.any()?;
    if words.next < words.words.len() {
        return Err(format!("{:?} is unexpected", words.words[words.next]));
    }
    found
}

struct Words<'a> {
    words: Vec<&'a str>,
    next: usize,
    depth: usize,
}

/// The outer error is an expression that cannot be read, the inner one a licence that is not taken.
type Read = Result<Result<String, String>, String>;

impl<'a> Words<'a> {
    fn eat(&mut self, word: &str) -> bool {
        let is = self.words.get(self.next) == Some(&word);
        self.next += usize::from(is);
        is
    }

    fn any(&mut self) -> Read {
        let mut found = self.all()?;
        while self.eat("OR") {
            let other = self.all()?;
            found = match (found, other) {
                (Err(a), Err(b)) => Err(format!("{a}; {b}")),
                (Err(_), Ok(b)) => Ok(b),
                (a, _) => a,
            };
        }
        Ok(found)
    }

    fn all(&mut self) -> Read {
        let mut found = self.one()?;
        while self.eat("AND") {
            let other = self.one()?;
            found = found.and_then(|a| other.map(|b| format!("{a} AND {b}")));
        }
        Ok(found)
    }

    fn one(&mut self) -> Read {
        if self.eat("(") {
            self.depth += 1;
            if self.depth > 16 {
                return Err("too many brackets".into());
            }
            let found = self.any()?;
            self.depth -= 1;
            return if self.eat(")") {
                Ok(found)
            } else {
                Err("a bracket is open".into())
            };
        }
        let Some(&word) = self.words.get(self.next) else {
            return Err("it ends early".into());
        };
        if [")", "OR", "AND", "WITH"].contains(&word) {
            return Err(format!("{word:?} is unexpected"));
        }
        self.next += 1;
        let mut name = word.to_owned();
        if self.eat("WITH") {
            let Some(exception) = self.words.get(self.next) else {
                return Err("it ends early".into());
            };
            self.next += 1;
            name = format!("{name} WITH {exception}");
        }
        Ok(if TAKEN.contains(&name.as_str()) {
            Ok(name)
        } else {
            Err(format!("{name} is not a licence that is taken"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_the_one_cargo_deny_reads() {
        let deny = include_str!("../../../deny.toml");
        let (_, list) = deny.split_once("allow = [").unwrap();
        let (list, _) = list.split_once(']').unwrap();
        let theirs: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
        assert_eq!(theirs, TAKEN);
    }

    #[test]
    fn an_or_takes_a_free_side_and_an_and_needs_both() {
        for (expression, name) in [
            ("MIT", "MIT"),
            ("MIT/Apache-2.0", "MIT"),
            ("GPL-2.0-only OR Apache-2.0", "Apache-2.0"),
            ("(MIT OR Apache-2.0) AND Unicode-3.0", "MIT AND Unicode-3.0"),
            (
                "Apache-2.0 WITH LLVM-exception OR MIT",
                "Apache-2.0 WITH LLVM-exception",
            ),
            // AND binds closer than OR
            ("MIT OR GPL-3.0 AND ISC", "MIT"),
        ] {
            assert_eq!(taken(expression).as_deref(), Ok(name), "{expression}");
        }
        for bad in [
            "GPL-3.0-only",
            "LGPL-2.1",
            "MPL-2.0",
            "CC-BY-SA-4.0",
            "OFL-1.1",
            "CC-BY-NC-4.0",
            "MIT AND MPL-2.0",
            "(GPL-2.0 OR MPL-2.0) AND MIT",
            "Apache-2.0 WITH Other",
            "MIT+",
            "mit",
            "LicenseRef-Own",
            "GPL-3.0 AND MIT OR MPL-2.0",
            "",
            "MIT OR",
            "(MIT",
            "MIT)",
            "OR MIT",
            "MIT MIT",
            "MIT WITH",
        ] {
            assert!(taken(bad).is_err(), "{bad}");
        }
        assert!(taken(&"(".repeat(5000)).is_err());
        let why = "OFL-1.1 is not a licence that is taken";
        assert_eq!(taken("MIT AND OFL-1.1").unwrap_err(), why);
    }
}
