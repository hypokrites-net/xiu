//! Profile settings can be restored and launched at startup. Accept only
//! switches for the chosen starter, never a script, command or SSH option
//! that could replace the destination, authentication or host-key policy.

use super::Profile;

const INVALID: &str = "Use space-separated arguments and double quotes around names with spaces";

/// The words of a profile with a program.
const WORDS: usize = 32;

/// No expansion. Quotes enclose a whole argument, and two of them inside are one that belongs to
/// it. A backslash is a letter like any other, also before a quote.
pub(super) fn parse(value: &str) -> Result<Vec<String>, &'static str> {
    let mut rest = value.trim_matches(' ');
    if rest == "-" {
        return Ok(Vec::new());
    }
    let mut args = Vec::new();
    while !rest.is_empty() {
        let (arg, tail) = if let Some(mut quoted) = rest.strip_prefix('"') {
            let mut arg = String::new();
            loop {
                let (part, tail) = quoted.split_once('"').ok_or(INVALID)?;
                arg.push_str(part);
                match tail.strip_prefix('"') {
                    Some(more) => {
                        arg.push('"');
                        quoted = more;
                    }
                    None => break (arg, tail),
                }
            }
        } else {
            let (arg, tail) = rest.split_at(rest.find(' ').unwrap_or(rest.len()));
            if arg.contains('"') {
                return Err(INVALID);
            }
            (arg.to_owned(), tail)
        };
        if (!tail.is_empty() && !tail.starts_with(' ')) || args.len() == WORDS {
            return Err(INVALID);
        }
        args.push(arg);
        rest = tail.trim_start_matches(' ');
    }
    if args.is_empty() {
        return Err(INVALID);
    }
    Ok(args)
}

/// `text` as one word that [`parse`] reads back.
pub(super) fn word(text: &str) -> String {
    if text.is_empty() || text.contains([' ', '"']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.into()
    }
}

fn switches(args: &[String], allowed: &[&str]) -> bool {
    args.len() <= allowed.len()
        && args
            .iter()
            .enumerate()
            .all(|(i, arg)| allowed.contains(&arg.as_str()) && !args[..i].contains(arg))
}

fn wsl(args: &[String]) -> bool {
    let (mut distro, mut user) = (false, false);
    for pair in args.chunks(2) {
        let [option, name] = pair else {
            return false;
        };
        let distribution = match option.as_str() {
            "-d" | "--distribution" if !distro => {
                distro = true;
                true
            }
            "-u" | "--user" if !user => {
                user = true;
                false
            }
            _ => return false,
        };
        if name.is_empty()
            || name.len() > 128
            || name.starts_with('-')
            || name.trim() != name
            || !name.chars().all(|c| {
                c.is_alphanumeric() || matches!(c, '.' | '_' | '-') || (distribution && c == ' ')
            })
        {
            return false;
        }
    }
    true
}

impl Profile {
    /// Recheck at launch as well as on edit, URL change and restore.
    /// Only the resolver can produce the SSH port, option terminator and peer.
    pub fn validate_args(&self) -> Result<(), &'static str> {
        let args = &self.args;
        if args.is_empty() {
            return Ok(());
        }
        if !self.program.is_empty() {
            // They reach it as separate words, whatever they mean to it.
            return if args.len() <= WORDS && args.iter().all(|a| super::clean(a)) {
                Ok(())
            } else {
                Err(INVALID)
            };
        }
        match self.url.as_str() {
            "shell://" => {
                let allowed = [
                    "-NoLogo",
                    "-NoProfile",
                    "-NoExit",
                    "-i",
                    "-l",
                    "--login",
                    "--norc",
                    "--noprofile",
                ];
                if !switches(args, &allowed) {
                    return Err("Use shell startup switches only (help profile set)");
                }
            }
            "wsl://" => {
                if !wsl(args) {
                    return Err(
                        "Use -d or --distribution with a name and -u or --user with a user",
                    );
                }
            }
            url if url.starts_with("ssh://") => {
                if !switches(args, &["-4", "-6", "-C"])
                    || (args.iter().any(|a| a == "-4") && args.iter().any(|a| a == "-6"))
                {
                    return Err("SSH accepts -4 or -6 and optional -C");
                }
            }
            url if url.starts_with("telnet://") => {
                if crate::telnet::Choices::from_args(args).is_none() {
                    return Err(
                        "Telnet accepts --enter crlf, cr or lf, --echo on or off, and --text with a set of letters",
                    );
                }
            }
            _ => return Err("This session does not accept arguments"),
        }
        Ok(())
    }

    pub(crate) fn args_text(&self) -> String {
        if self.args.is_empty() {
            return "-".into();
        }
        if self.args == ["-"] {
            // Alone and bare it empties the setting.
            return "\"-\"".into();
        }
        self.args
            .iter()
            .map(|arg| word(arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}
