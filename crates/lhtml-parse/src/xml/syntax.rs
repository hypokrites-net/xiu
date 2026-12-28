//! XML 1.0 (Fifth Edition), lexical productions and prolog. All slices
//! borrow the decoded input. A delimiter inside a literal is never markup.

use super::{Error, Result};

pub(super) struct Doctype<'a> {
    pub name: &'a str,
    pub public_id: &'a str,
    pub system_id: &'a str,
}

fn space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

pub(super) fn character(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

// NameStartChar minus colon (Namespaces in XML, NCName).
fn initial(c: char) -> bool {
    matches!(c, 'a'..='z' | 'A'..='Z' | '_' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}'
        | '\u{f8}'..='\u{2ff}' | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}'
        | '\u{200c}'..='\u{200d}' | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}'
        | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}'
        | '\u{10000}'..='\u{effff}')
}

fn subsequent(c: char) -> bool {
    initial(c) || matches!(c, '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
}

#[derive(Clone, Copy)]
pub(super) struct Cursor<'a>(pub &'a str);

impl<'a> Cursor<'a> {
    pub fn take(&mut self, token: &str) -> bool {
        if let Some(rest) = self.0.strip_prefix(token) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    pub fn expect(&mut self, token: &str) -> Result<()> {
        self.take(token).then_some(()).ok_or(Error::Syntax)
    }

    pub fn skip(&mut self) -> bool {
        let before = self.0.len();
        self.0 = self.0.trim_start_matches(space);
        before != self.0.len()
    }

    fn required_space(&mut self) -> Result<()> {
        self.skip().then_some(()).ok_or(Error::Syntax)
    }

    pub fn until(&mut self, end: &str) -> Result<&'a str> {
        let found = self.0.split_once(end);
        let (data, rest) = found.ok_or(Error::Syntax)?;
        self.0 = rest;
        Ok(data)
    }

    fn ncname(&mut self) -> Result<()> {
        if !self.0.starts_with(initial) {
            return Err(Error::Syntax);
        }
        self.0 = self.0.trim_start_matches(subsequent);
        Ok(())
    }

    pub fn name(&mut self) -> Result<&'a str> {
        let start = self.0;
        self.ncname()?;
        if self.take(":") {
            self.ncname()?;
        }
        Ok(&start[..start.len() - self.0.len()])
    }

    fn quoted(&mut self) -> Result<&'a str> {
        if self.take("\"") {
            self.until("\"")
        } else {
            self.expect("'")?;
            self.until("'")
        }
    }

    pub fn value(&mut self) -> Result<&'a str> {
        self.skip();
        self.expect("=")?;
        self.skip();
        self.quoted()
    }

    pub fn declaration(&mut self) -> Result<Option<&'a str>> {
        if !self.0.strip_prefix("<?xml").is_some_and(|s| s.starts_with(space)) {
            return Ok(None);
        }
        self.take("<?xml");
        self.skip();
        self.expect("version")?;
        // XML 1.0 Fifth Edition [26] VersionNum permits any nonempty decimal minor version.
        let minor = self.value()?.strip_prefix("1.").ok_or(Error::Syntax)?;
        if minor.is_empty() || !minor.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Syntax);
        }
        let mut separated = self.skip();
        let mut encoding = None;
        if separated && self.take("encoding") {
            let label = self.value()?;
            if !label.starts_with(|c: char| c.is_ascii_alphabetic())
                || !label.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                return Err(Error::Syntax);
            }
            encoding = Some(label);
            separated = self.skip();
        }
        if separated && self.take("standalone") {
            if !matches!(self.value()?, "yes" | "no") {
                return Err(Error::Syntax);
            }
            self.skip();
        }
        self.expect("?>")?;
        Ok(encoding)
    }

    pub fn instruction(&mut self) -> Result<(&'a str, &'a str)> {
        let target = self.name()?;
        if target.eq_ignore_ascii_case("xml") || target.contains(':') {
            return Err(Error::Syntax);
        }
        if self.skip() {
            Ok((target, self.until("?>")?))
        } else {
            self.expect("?>")?;
            Ok((target, ""))
        }
    }

    pub fn comment(&mut self) -> Result<&'a str> {
        let comment = self.until("--")?;
        self.expect(">")?;
        Ok(comment)
    }

    pub fn doctype(&mut self) -> Result<Doctype<'a>> {
        self.required_space()?;
        let name = self.name()?;
        let mut public_id = "";
        let mut system_id = "";
        if self.skip() {
            if self.take("PUBLIC") {
                self.required_space()?;
                public_id = self.quoted()?;
                if !public_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" \r\n-'()+,./:=?;!*#@$_%".contains(&b))
                {
                    return Err(Error::Syntax);
                }
                self.required_space()?;
                system_id = self.quoted()?;
            } else if self.take("SYSTEM") {
                self.required_space()?;
                system_id = self.quoted()?;
            }
            self.skip();
        }
        // The external identifier is data only. Never process DTD declarations.
        if self.take("[") {
            loop {
                self.skip();
                if self.take("<!--") {
                    self.comment()?;
                } else if self.take("<?") {
                    self.instruction()?;
                } else {
                    self.expect("]")?;
                    break;
                }
            }
            self.skip();
        }
        self.expect(">")?;
        Ok(Doctype {
            name,
            public_id,
            system_id,
        })
    }
}
