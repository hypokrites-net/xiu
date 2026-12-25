//! The only IME details written to the log.

use std::fmt;

pub enum ImeDescription {
    Enabled,
    Preedit { bytes: usize, cursor: bool },
    Commit { bytes: usize },
    Disabled,
}

impl ImeDescription {
    pub fn preedit(text: &str, cursor: Option<(usize, usize)>) -> Self {
        Self::Preedit {
            bytes: text.len(),
            cursor: cursor.is_some(),
        }
    }

    pub fn commit(text: &str) -> Self {
        Self::Commit { bytes: text.len() }
    }
}

impl fmt::Display for ImeDescription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Enabled => f.write_str("Enabled"),
            Self::Preedit { bytes, cursor } => write!(f, "Preedit({bytes}, cursor={cursor})"),
            Self::Commit { bytes } => write!(f, "Commit({bytes})"),
            Self::Disabled => f.write_str("Disabled"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ImeDescription as Ime;

    #[test]
    fn records_contain_only_the_kind_byte_length_and_cursor_presence() {
        assert_eq!(Ime::Enabled.to_string(), "Enabled");
        assert_eq!(
            Ime::preedit("", None).to_string(),
            "Preedit(0, cursor=false)"
        );
        assert_eq!(
            Ime::preedit("修iu", Some((3, 4))).to_string(),
            "Preedit(5, cursor=true)"
        );
        assert_eq!(Ime::commit("修iu").to_string(), "Commit(5)");
        assert_eq!(Ime::Disabled.to_string(), "Disabled");
    }
}
