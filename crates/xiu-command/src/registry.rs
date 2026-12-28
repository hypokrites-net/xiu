use std::collections::{BTreeMap, btree_map::Entry};

use crate::{Command, Help, Rating};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegisterError {
    InvalidName,
    DuplicateName,
    /// The one-line help is empty or spans lines.
    MissingHelp,
    /// The usage is empty, spans lines or does not begin with the command's name.
    InvalidUsage,
}

/// Only commands with the restricted Context can enter the window registry.
/// Registration takes their metadata directly from the command.
#[derive(Default)]
pub struct Registry(LocalRegistry<Registered>);

struct Registered {
    id: usize,
    command: Box<dyn Command>,
}

/// A host can reuse lookup and help for its local editor actions without exposing
/// those actions (e.g. closing the editor) through the command server's Context.
pub struct LocalRegistry<L> {
    commands: BTreeMap<&'static [&'static str], (Help, L)>,
}

impl<L> Default for LocalRegistry<L> {
    fn default() -> Self {
        Self {
            commands: BTreeMap::new(),
        }
    }
}

impl<L> LocalRegistry<L> {
    pub fn register_handler(&mut self, help: Help, handler: L) -> Result<(), RegisterError> {
        let path = help.name;
        if path.is_empty()
            || path
                .iter()
                .any(|word| word.is_empty() || word.contains(char::is_whitespace))
        {
            return Err(RegisterError::InvalidName);
        }
        if help.help.trim().is_empty() || help.help.contains('\n') {
            return Err(RegisterError::MissingHelp);
        }
        let named = help.usage == path.join(" ")
            || help
                .usage
                .strip_prefix(&path.join(" "))
                .is_some_and(|rest| rest.starts_with(' '));
        if !named || help.usage.contains('\n') {
            return Err(RegisterError::InvalidUsage);
        }
        match self.commands.entry(path) {
            Entry::Occupied(_) => Err(RegisterError::DuplicateName),
            Entry::Vacant(entry) => {
                entry.insert((help, handler));
                Ok(())
            }
        }
    }

    /// Resolve the longest registered prefix, leaving the rest of the arguments intact.
    pub fn lookup_handler<'a>(&self, args: &'a [String]) -> Option<(&L, &'a [String])> {
        let (path, (_, handler)) = self
            .commands
            .iter()
            .filter(|(path, _)| args.get(..path.len()).is_some_and(|words| words == **path))
            .max_by_key(|(path, _)| path.len())?;
        Some((handler, &args[path.len()..]))
    }

    pub fn help(&self) -> impl Iterator<Item = Help> + '_ {
        self.commands.values().map(|&(help, _)| help)
    }
}

impl Registry {
    pub fn register(&mut self, command: impl Command + 'static) -> Result<(), RegisterError> {
        self.0.register_handler(
            Help {
                name: command.name(),
                help: command.help(),
                usage: command.usage(),
                rating: command.rating(),
            },
            Registered {
                id: self.0.commands.len() + 1,
                command: Box::new(command),
            },
        )
    }

    pub fn lookup<'a>(&self, args: &'a [String]) -> Option<(&dyn Command, &'a [String])> {
        self.0
            .lookup_handler(args)
            .map(|(entry, rest)| (entry.command.as_ref(), rest))
    }

    /// One-based registration order, independent of alphabetical help order.
    /// Keep old IDs stable when a new command sorts before an old one.
    pub fn audit_id(&self, name: &'static [&'static str]) -> usize {
        self.0.commands.get(name).map_or(0, |(_, entry)| entry.id)
    }

    pub fn help(&self) -> impl Iterator<Item = Help> + '_ {
        self.0.help()
    }

    /// Embed the commands in a local registry while preserving their reviewed metadata.
    pub fn into_local<L>(self, wrap: impl Fn(Box<dyn Command>) -> L) -> LocalRegistry<L> {
        LocalRegistry {
            commands: self
                .0
                .commands
                .into_iter()
                .map(|(path, (help, entry))| (path, (help, wrap(entry.command))))
                .collect(),
        }
    }
}

/// Live, local choices for the prompt. No setting or session is read over the wire.
#[derive(Default)]
pub struct CompletionValues<'a> {
    pub tabs: usize,
    pub schemes: &'a [(String, String)],
    pub profiles: &'a [&'a str],
    pub layouts: &'a [&'a str],
}

impl Registry {
    pub fn complete(&self, line: &str, values: &CompletionValues<'_>) -> Vec<String> {
        complete(self.help(), line, values)
    }
}

/// Complete the word at the end of the supplied prefix. A trailing space
/// starts a new word. Restrict suggestions to this host's registered paths.
pub fn complete(
    entries: impl Iterator<Item = Help>,
    line: &str,
    values: &CompletionValues<'_>,
) -> Vec<String> {
    let mut words: Vec<_> = line.split_whitespace().collect();
    let prefix = if line.ends_with(char::is_whitespace) {
        ""
    } else {
        words.pop().unwrap_or_default()
    };
    let mut choices = Vec::new();
    let mut registered = false;
    let help = words.first() == Some(&"help");
    let arguments = if help { &words[1..] } else { &words[..] };
    for entry in entries {
        if words.starts_with(entry.name) {
            registered = true;
        }
        if let Some([next, ..]) = entry.name.strip_prefix(arguments) {
            choices.push(*next);
        }
    }
    if help && !registered {
        return Vec::new();
    }
    let mut tabs = false;
    if registered && !help {
        match words.as_slice() {
            ["overlay"] => choices.extend(["on", "off", "toggle"]),
            ["mystify" | "times" | "frames"] => choices.extend(["on", "off"]),
            ["scene"] => choices.push("reset"),
            ["row"] => choices.extend(crate::builtin::ROW_VERBS),
            ["opacity"] => choices.extend(crate::builtin::OPACITY_VERBS),
            ["right-click"] => choices.extend(["menu", "program"]),
            ["new-tabs"] => choices.extend(["page", "default"]),
            ["recent"] => choices.extend(["on", "off", "clear"]),
            ["opacity", "cells" | "blur"] => choices.extend(["on", "off"]),
            ["scheme", "set"] => {
                choices.push("none");
                choices.extend(values.schemes.iter().map(|(name, _)| name.as_str()));
            }
            ["tab"] => {
                choices.extend(crate::builtin::TAB_VERBS);
                tabs = true;
            }
            ["tab", "close" | "rename"] => tabs = true,
            ["keymap"] => choices.extend(["list", "set", "test"]),
            ["keymap", "set" | "test"] => choices.extend(values.layouts),
            ["profile", "show" | "set" | "delete"] => choices.extend(values.profiles),
            ["profile", "set", _] => choices.extend([
                "name",
                "url",
                "program",
                "args",
                "folder",
                "layout",
                "scheme",
                "scrollback",
                "bell",
                "default",
                "startup",
                "font",
                "size",
                "line-height",
                "letter-spacing",
                "padding",
                "opacity",
            ]),
            ["profile", "set", _, field] => match *field {
                "bell" => choices.extend(["on", "off"]),
                "default" => choices.push("on"),
                "scheme" => {
                    choices.extend(["-", "amber", "ice"]);
                    choices.extend(values.schemes.iter().map(|(name, _)| name.as_str()));
                }
                "layout" => choices.extend(values.layouts),
                "startup" => {
                    choices.push("-");
                    choices.extend(values.profiles);
                }
                "program" | "args" | "folder" | "font" | "size" | "opacity" => choices.push("-"),
                _ => {}
            },
            [name, rest @ ..] => {
                if let Some(cmd) = crate::local_commands().find(|cmd| cmd.help.name == [*name]) {
                    tabs = cmd.takes_tab() && rest.is_empty();
                    if tabs {
                        choices.push("console");
                    }
                    if let [n] = rest
                        && crate::builtin::terminal(n).is_some()
                    {
                        choices.extend(cmd.choices().iter().map(|(name, _)| *name));
                    }
                }
            }
            [] => {}
        }
    }
    let mut result: Vec<_> = choices
        .into_iter()
        .filter(|s| s.starts_with(prefix) && !s.contains(crate::unsafe_char))
        .map(str::to_owned)
        .collect();
    result.sort_unstable();
    result.dedup();
    if tabs {
        result.extend(
            (1..=values.tabs)
                .map(|n| n.to_string())
                .filter(|n| n.starts_with(prefix)),
        );
    }
    result
}

/// Facts supplied by the host after authenticating the connection. The admin bit describes
/// the window's session, independently of the caller's integrity. No window sets it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caller {
    pub account_matches: bool,
    pub same_session: bool,
    pub integrity_at_least_window: bool,
    pub window_session_is_admin: bool,
}

/// Decide admission before dispatching to either the UI thread or a worker.
pub fn check(rating: Rating, caller: Caller) -> bool {
    caller.account_matches
        && caller.integrity_at_least_window
        && match rating {
            Rating::Query => true,
            Rating::Act => caller.same_session,
            Rating::Log => caller.same_session && caller.window_session_is_admin,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LocalAction, TerminalAction, builtins, local_commands};

    #[test]
    fn completion_respects_registered_paths_and_the_current_argument() {
        let registry = builtins();
        let values = CompletionValues {
            schemes: &[
                ("ball".into(), String::new()),
                ("bad\nname".into(), String::new()),
            ],
            tabs: 3,
            profiles: &["dev", "default"],
            layouts: &["system", "german"],
        };
        for (prefix, expected) in [
            ("sch", &["scheme"][..]),
            ("scheme ", &["list", "set"]),
            ("help b", &["backend"]),
            ("help profile s", &["set", "show"]),
            ("help scheme set ", &[]),
            ("scheme set ", &["ball", "none"]),
            ("tab close ", &["1", "2", "3"]),
            ("tab re", &["rename"]),
            ("scene r", &["reset"]),
            ("overlay t", &["toggle"]),
            ("profile show de", &["default", "dev"]),
            (
                "profile set dev l",
                &["layout", "letter-spacing", "line-height"],
            ),
            ("profile set dev layout g", &["german"]),
            ("profile set dev bell ", &["off", "on"]),
            ("zoom 1 ", &[]),
        ] {
            assert_eq!(registry.complete(prefix, &values), expected, "{prefix}");
        }
        assert!(Registry::default().complete("times ", &values).is_empty());
    }

    #[test]
    fn local_commands_parse_only_their_own_shapes_and_never_enter_the_wire_registry() {
        use TerminalAction::*;
        let wire = builtins();
        let mut local = LocalRegistry::default();
        for cmd in local_commands() {
            assert_eq!(cmd.help.rating, Rating::Act);
            assert_eq!(wire.audit_id(cmd.help.name), 0);
            local.register_handler(cmd.help, cmd).unwrap();
        }
        let values = CompletionValues {
            tabs: 2,
            ..Default::default()
        };
        for (line, expected) in [
            ("zoom 2 in", Larger),
            ("zoom 1 out", Smaller),
            ("zoom 1 reset", Reset),
            ("scroll 1 page-up", PageUp),
            ("scroll 1 page-down", PageDown),
            ("scroll 1 top", Top),
            ("scroll 1 bottom", Bottom),
            ("scroll 1 up", Up),
            ("scroll 1 down", Down),
            ("osc52 1 on", Clipboard(true)),
            ("osc52 1 off", Clipboard(false)),
            ("find 1", Find),
            ("mark 1", Mark),
            ("copy 1", Copy),
            ("paste 1", Paste),
            ("clear-tab 1", Clear),
            ("select-all 1", SelectAll),
            (
                "open-link 1 https://example.test",
                OpenLink("https://example.test".into()),
            ),
            ("reveal-link 1 file:doc", RevealLink("file:doc".into())),
        ] {
            let args: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
            let (cmd, rest) = local.lookup_handler(&args).unwrap();
            assert_eq!(
                cmd.parse(rest),
                Ok(LocalAction::Terminal(args[1].parse().unwrap(), expected))
            );
            assert!(complete(local.help(), &format!("{} ", args[0]), &values).contains(&args[1]));
            if !cmd.choices().is_empty() {
                assert!(
                    complete(local.help(), &format!("{} 1 ", args[0]), &values).contains(&args[2])
                );
            }
        }
        // The console goes by its name and by the number 0.
        for name in ["console", "0"] {
            let words = ["zoom", name, "in"].map(str::to_owned);
            let (cmd, rest) = local.lookup_handler(&words).unwrap();
            assert_eq!(
                cmd.parse(rest),
                Ok(LocalAction::Terminal(crate::CONSOLE, Larger))
            );
        }
        assert_eq!(
            complete(local.help(), "copy ", &values),
            ["console", "1", "2"]
        );
        assert_eq!(
            complete(local.help(), "zoom console ", &values),
            ["in", "out", "reset"]
        );
        for line in [
            "preferences extra",
            "copy",
            "zoom -1 in",
            "zoom +1 out",
            "scroll 1 sideways",
            "mark 1 extra",
            "osc52 1 toggle",
            "open-link 1 a\u{202e}b",
        ] {
            let args: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
            let (cmd, rest) = local.lookup_handler(&args).unwrap();
            assert_eq!(cmd.parse(rest), Err(cmd.help.usage), "{line}");
        }
    }
}
