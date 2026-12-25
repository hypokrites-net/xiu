//! Character references expand once, into data. There is no replacement
//! input stack, and no URL or declaration can supply an entity definition.

use super::syntax::character;
use super::{Error, Result, TreeLimit};

pub(super) const MAX_REFERENCES: usize = 1 << 20;

pub(super) struct Values {
    pub remaining: usize,
    pub references: usize,
    pub xhtml: bool,
}

impl Values {
    pub fn charge(&mut self, bytes: usize) -> Result<()> {
        self.remaining = self.remaining.checked_sub(bytes).ok_or(TreeLimit::TextBytes)?;
        Ok(())
    }

    pub fn decode(&mut self, mut raw: &str, attribute: bool) -> Result<String> {
        if (attribute && raw.contains('<')) || (!attribute && raw.contains("]]>")) {
            return Err(Error::Syntax);
        }
        let mut out = String::new();
        loop {
            let n = raw.find('&').unwrap_or(raw.len());
            let literal = &raw[..n];
            self.charge(literal.len())?;
            if attribute && literal.contains(['\t', '\n', '\r']) {
                out.extend(
                    literal
                        .chars()
                        .map(|c| if matches!(c, '\t' | '\n' | '\r') { ' ' } else { c }),
                );
            } else {
                out.push_str(literal);
            }
            if n == raw.len() {
                return Ok(out);
            }
            raw = &raw[n + 1..];
            self.references = self.references.checked_sub(1).ok_or(TreeLimit::References)?;
            let end = raw.find(';');
            let end = end.ok_or(Error::Syntax)?;
            let name = &raw[..end];
            if let Some(number) = name.strip_prefix('#') {
                let (digits, base) = number.strip_prefix('x').map_or((number, 10), |hex| (hex, 16));
                if digits.starts_with('+') {
                    return Err(Error::Syntax);
                }
                let c = u32::from_str_radix(digits, base)
                    .ok()
                    .and_then(char::from_u32)
                    .filter(|c| character(*c))
                    .ok_or(Error::Syntax)?;
                self.charge(c.len_utf8())?;
                out.push(c);
            } else {
                let replacement = match name {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "apos" => "'",
                    "quot" => "\"",
                    _ if self.xhtml => crate::entities::value(&raw[..=end]).ok_or(Error::Syntax)?,
                    _ => return Err(Error::Syntax),
                };
                self.charge(replacement.len())?;
                out.push_str(replacement);
            }
            raw = &raw[end + 1..];
        }
    }
}

// HTML §14.2, parsing XML documents. Use the existing local character table
// only for these public IDs. No legacy prefix match or omitted semicolon.
pub(super) fn local_subset(id: &str) -> bool {
    matches!(
        id,
        "-//W3C//DTD XHTML 1.0 Transitional//EN"
            | "-//W3C//DTD XHTML 1.1//EN"
            | "-//W3C//DTD XHTML 1.0 Strict//EN"
            | "-//W3C//DTD XHTML 1.0 Frameset//EN"
            | "-//W3C//DTD XHTML Basic 1.0//EN"
            | "-//W3C//DTD XHTML 1.1 plus MathML 2.0//EN"
            | "-//W3C//DTD XHTML 1.1 plus MathML 2.0 plus SVG 1.1//EN"
            | "-//W3C//DTD MathML 2.0//EN"
            | "-//WAPFORUM//DTD XHTML Mobile 1.0//EN"
            | "-//WAPFORUM//DTD XHTML Mobile 1.1//EN"
            | "-//WAPFORUM//DTD XHTML Mobile 1.2//EN"
    )
}
